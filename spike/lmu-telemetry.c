#define _GNU_SOURCE
#include "lmu-telemetry.h"

#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <string.h>
#include <errno.h>
#include <fcntl.h>
#include <unistd.h>
#include <dirent.h>
#include <time.h>
#include <math.h>
#include <sys/ioctl.h>
#include <linux/input.h>

/* LMU_Data layout, from the shipped SharedMemoryInterface header. */
#define LMU_MAP_SIZE       0x50000UL
#define TELEM_STRIDE       1888
#define TELEM_WHEEL_OFF    848
#define WHEEL_STRIDE       260
#define WHEEL_SURFACE_OFF  176
#define WHEEL_GRIP_OFF     112
#define WHEEL_LAT_OFF      48
#define WHEEL_LON_OFF      56
#define WHEEL_LOAD_OFF     104
#define TELEM_VEH_OFF      32
#define TELEM_TRACK_OFF    96

struct synth_fx {
    int id;
    int playing;
    int mag;
    int period;
};

static int g_enabled = 1;
static int g_mem_fd = -1;
static int g_pid = -1;
static unsigned long g_addr;
static size_t g_map_size;
static size_t g_telem_base;
static double g_last_tick;
/* When a fresh sample was last read. A mapping can be open and still stop
   producing samples; without this the sidecar never looked again. */
static double g_last_sample;
static double g_next_scan;
static double g_last_log;
static unsigned long g_reads, g_fail;
static double g_last_speed_kmh = -1.0;

static struct synth_fx g_road = { -1, 0, 0, 0 };
static struct synth_fx g_slide = { -1, 0, 0, 0 };

static double now_s(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec + ts.tv_nsec / 1e9;
}

static double rd(const unsigned char *b, size_t off) {
    double v;
    memcpy(&v, b + off, sizeof v);
    return v;
}

static int cstr_ok(const unsigned char *p, int max) {
    int n = 0;
    while (n < max && p[n]) {
        if (p[n] < 32 || p[n] > 126) return 0;
        n++;
    }
    return n >= 2 && n < max;
}

static void reset_lmu(void) {
    if (g_mem_fd >= 0) close(g_mem_fd);
    g_mem_fd = -1;
    g_pid = -1;
    g_addr = 0;
    g_map_size = 0;
    g_telem_base = 0;
}

static size_t find_telem_base(const unsigned char *buf, size_t len);

/* Set while the scan may also accept LMU's helper processes. */
static int g_want_helpers;

static int scan_lmu(void) {
    DIR *d = opendir("/proc");
    if (!d) return -1;
    struct dirent *de;
    while ((de = readdir(d))) {
        const char *name = de->d_name;
        if (!name[0] || strspn(name, "0123456789") != strlen(name)) continue;
        int pid = atoi(name);
        if (pid <= 0) continue;
        char path[128];
        snprintf(path, sizeof path, "/proc/%d/comm", pid);
        int cf = open(path, O_RDONLY | O_CLOEXEC);
        if (cf < 0) continue;
        char comm[64] = { 0 };
        ssize_t n = read(cf, comm, sizeof comm - 1);
        close(cf);
        int is_game = n > 0 && strncmp(comm, "Le Mans Ultimat", 15) == 0;
        int is_helper = n > 0 && g_want_helpers &&
                        strncmp(comm, "PluginsAdapter", 14) == 0;
        if (!is_game && !is_helper) continue;

        snprintf(path, sizeof path, "/proc/%d/maps", pid);
        FILE *mf = fopen(path, "r");
        if (!mf) continue;
        char line[512];
        while (fgets(line, sizeof line, mf)) {
            unsigned long a = 0, b = 0;
            char perms[8] = { 0 };
            if (sscanf(line, "%lx-%lx %7s", &a, &b, perms) != 3) continue;
            if (strcmp(perms, "rw-s") != 0 || b - a != LMU_MAP_SIZE) continue;

            snprintf(path, sizeof path, "/proc/%d/mem", pid);
            int mfd = open(path, O_RDONLY | O_CLOEXEC);
            if (mfd < 0) continue;
            uint32_t events[16];
            ssize_t got = pread(mfd, events, sizeof events, (off_t)a);
            int ok = got == (ssize_t)sizeof events;
            if (ok) {
                for (int i = 0; i < 16; i++) {
                    if (events[i] > 64 && events[i] != 0xffffffffU) {
                        ok = 0;
                        break;
                    }
                }
            }
            size_t base = 0;
            if (ok) {
                unsigned char *buf = malloc((size_t)(b - a));
                if (buf) {
                    ssize_t full = pread(mfd, buf, (size_t)(b - a), (off_t)a);
                    if (full == (ssize_t)(b - a))
                        base = find_telem_base(buf, (size_t)(b - a));
                    free(buf);
                }
            }
            if (!ok || base == 0) {
                close(mfd);
                continue;
            }
            fclose(mf);
            closedir(d);
            g_mem_fd = mfd;
            g_pid = pid;
            g_addr = a;
            g_map_size = (size_t)(b - a);
            g_telem_base = base;
            fprintf(stderr, "telemetry: LMU_Data pid=%d addr=0x%lx size=0x%lx"
                    " telem=+0x%zx\n", pid, a, b - a, base);
            return 0;
        }
        fclose(mf);
    }
    closedir(d);
    return -1;
}

/* The game maps LMU_Data itself, and so do its helpers (the plugin adapter).
   Taking whichever /proc entry came first meant the sidecar could latch onto a
   helper whose mapping never advances: `has` stays zero, every read returns "no
   sample", and auto-center sits at zero for the whole race while the game's
   own torque still arrives through the proxy. Always try the game first, its
   helpers second. */
static int find_lmu(void) {
    g_want_helpers = 0;
    if (scan_lmu() == 0) return 0;
    g_want_helpers = 1;
    return scan_lmu();
}

static size_t find_telem_base(const unsigned char *buf, size_t len) {
    for (size_t off = 0; off + TELEM_STRIDE + 160 < len; off += 4) {
        const unsigned char *track = buf + off + TELEM_TRACK_OFF;
        const unsigned char *veh = buf + off + TELEM_VEH_OFF;
        const unsigned char *next = buf + off + TELEM_STRIDE + TELEM_TRACK_OFF;
        if (!cstr_ok(track, 64) || !cstr_ok(veh, 64)) continue;
        if (!cstr_ok(next, 64) || strncmp((const char *)track, (const char *)next, 64) != 0) continue;
        double dt = rd(buf, off + 4);
        if (dt < 0.0001 || dt > 0.2) continue;
        return off;
    }
    return 0;
}

static int read_player(unsigned char *t) {
    if (g_mem_fd < 0) return 0;
    if (g_telem_base == 0) {
        unsigned char *buf = malloc(g_map_size);
        if (!buf) return 0;
        ssize_t n = pread(g_mem_fd, buf, g_map_size, (off_t)g_addr);
        if (n == (ssize_t)g_map_size) {
            size_t base = find_telem_base(buf, g_map_size);
            if (base) {
                g_telem_base = base;
                fprintf(stderr, "telemetry: telem array at +0x%zx\n", base);
            }
        }
        free(buf);
        if (!g_telem_base) {
            reset_lmu();
            return 0;
        }
    }

    unsigned char hdr[4];
    if (pread(g_mem_fd, hdr, sizeof hdr,
              (off_t)(g_addr + g_telem_base - 4)) != (ssize_t)sizeof hdr) {
        reset_lmu();
        return 0;
    }
    unsigned int active = hdr[0];
    unsigned int idx = hdr[1];
    unsigned int has = hdr[2];
    if (!has || active == 0 || idx >= active) return 0;

    off_t p = (off_t)(g_addr + g_telem_base + (size_t)idx * TELEM_STRIDE);
    if (pread(g_mem_fd, t, TELEM_STRIDE, p) != TELEM_STRIDE) {
        reset_lmu();
        return 0;
    }
    return 1;
}

int lmu_telemetry_read(struct lmu_telem_sample *out) {
    if (!out) return 0;
    memset(out, 0, sizeof *out);
    /* Scanning /proc/maps for the game is expensive; calling it from a 100 Hz
       control loop re-scanned on every iteration while LMU was still starting
       and starved that loop. Retry at most once a second. */
    double now = now_s();
    /* An open mapping that has produced nothing for a few seconds is a dead
       end, not a game without data: the process may have restarted, the map
       may have been replaced, or the wrong process was picked at startup (see
       find_lmu). Drop it and look again instead of reporting "no sample" for
       the rest of the session - that is what left telemetry dead and the
       auto-center at zero while FFB kept working. */
    if (g_mem_fd >= 0 && now - g_last_sample > 5.0 && now >= g_next_scan) {
        g_next_scan = now + 1.0;
        reset_lmu();
    }
    if (g_mem_fd < 0) {
        if (now < g_next_scan) return 0;
        g_next_scan = now + 1.0;
        if (find_lmu() < 0) return 0;
        g_last_sample = now;
    }

    unsigned char t[TELEM_STRIDE];
    if (!read_player(t)) return 0;
    g_last_sample = now;

    double vx = rd(t, 184), vy = rd(t, 192), vz = rd(t, 200);
    out->speed = sqrt(vx * vx + vy * vy + vz * vz);
    out->ax = rd(t, 208);
    out->ay = rd(t, 216);
    out->az = rd(t, 224);
    out->steer = rd(t, 404);
    out->shaft = rd(t, 452);

    int surface = 0;
    double grip = 0, lat = 0, lon = 0, load = 0;
    double front_lat = 0, front_lon = 0;
    for (int i = 0; i < 4; i++) {
        const unsigned char *w = t + TELEM_WHEEL_OFF + i * WHEEL_STRIDE;
        int s = w[WHEEL_SURFACE_OFF];
        if (s > surface) surface = s;
        if (i >= 2) {
            double g = rd(w, WHEEL_GRIP_OFF);
            double la = fabs(rd(w, WHEEL_LAT_OFF));
            double lo = fabs(rd(w, WHEEL_LON_OFF));
            double ld = rd(w, WHEEL_LOAD_OFF);
            if (g > grip) grip = g;
            if (la > lat) lat = la;
            if (lo > lon) lon = lo;
            if (ld > load) load = ld;
        } else {
            double la = fabs(rd(w, WHEEL_LAT_OFF));
            double lo = fabs(rd(w, WHEEL_LON_OFF));
            if (la > front_lat) front_lat = la;
            if (lo > front_lon) front_lon = lo;
        }
    }
    out->surface = surface;
    out->grip = grip;
    out->lat = lat;
    out->lon = lon;
    out->front_lat = front_lat;
    out->front_lon = front_lon;
    out->load = load;
    return 1;
}

static void synth_stop(int fd, struct synth_fx *fx) {
    if (!fx->playing || fx->id < 0) {
        fx->playing = 0;
        return;
    }
    struct input_event ev;
    memset(&ev, 0, sizeof ev);
    ev.type = EV_FF;
    ev.code = (uint16_t)fx->id;
    ev.value = 0;
    write(fd, &ev, sizeof ev);
    fx->playing = 0;
}

static void synth_apply(int fd, struct synth_fx *fx, int want,
                        double freq, int mag) {
    if (!want || mag < 120) {
        synth_stop(fd, fx);
        return;
    }
    if (freq < 5) freq = 5;
    if (freq > 90) freq = 90;
    int period = (int)(1000.0 / freq);
    if (period < 1) period = 1;
    if (period > 65535) period = 65535;
    if (mag > 32767) mag = 32767;

    /* The tick runs at 50 Hz; while the car is steady both the texture and its
       period repeat exactly, so skip the redundant driver upload. */
    if (fx->playing && fx->id >= 0 && fx->mag == mag && fx->period == period)
        return;

    struct ff_effect e;
    memset(&e, 0, sizeof e);
    e.type = FF_PERIODIC;
    e.id = (int16_t)fx->id;
    e.u.periodic.waveform = FF_SINE;
    e.u.periodic.period = (uint16_t)period;
    e.u.periodic.magnitude = (int16_t)mag;
    e.u.periodic.offset = 0;
    e.u.periodic.phase = 0;
    e.u.periodic.envelope.attack_length = 0;
    e.u.periodic.envelope.attack_level = 0;
    e.u.periodic.envelope.fade_length = 0;
    e.u.periodic.envelope.fade_level = 0;
    e.replay.length = 0;
    e.replay.delay = 0;

    if (ioctl(fd, EVIOCSFF, &e) < 0) {
        if (fx->id >= 0) {
            fx->id = -1;
            fx->playing = 0;
        }
        return;
    }
    fx->id = e.id;
    fx->mag = mag;
    fx->period = period;

    if (!fx->playing) {
        struct input_event ev;
        memset(&ev, 0, sizeof ev);
        ev.type = EV_FF;
        ev.code = (uint16_t)fx->id;
        ev.value = 1;
        if (write(fd, &ev, sizeof ev) == (ssize_t)sizeof ev) {
            fx->playing = 1;
            fprintf(stderr, "SYNTH start id=%d mag=%d period=%dms\n",
                    fx->id, mag, period);
        }
    }
}

void lmu_telemetry_init(void) {
    const char *e = getenv("TORQUE_SYNTH");
    g_enabled = !(e && strcmp(e, "0") == 0);
    g_last_tick = 0;
    g_next_scan = 0;
    g_last_log = 0;
    g_reads = 0;
    g_fail = 0;
    if (g_enabled) fprintf(stderr, "telemetry: synthesized surface/slip effects enabled\n");
}

void lmu_telemetry_tick(int fd) {
    if (!g_enabled) return;
    double now = now_s();
    if (now - g_last_tick < 0.02) return;
    g_last_tick = now;

    if (g_mem_fd < 0) {
        if (now < g_next_scan) return;
        g_next_scan = now + 1.0;
        if (find_lmu() < 0) return;
    }

    unsigned char t[TELEM_STRIDE];
    if (!read_player(t)) {
        g_fail++;
        g_last_speed_kmh = -1.0;
        synth_stop(fd, &g_road);
        synth_stop(fd, &g_slide);
        return;
    }
    g_reads++;

    double vx = rd(t, 184), vy = rd(t, 192), vz = rd(t, 200);
    double speed = sqrt(vx * vx + vy * vy + vz * vz) * 3.6;
    g_last_speed_kmh = speed;
    double ax = rd(t, 208);
    double steer = rd(t, 404);
    double shaft = rd(t, 452);

    int maxsev = 0;
    int surf = 0;
    double grip = 0, lat = 0;
    for (int i = 0; i < 4; i++) {
        const unsigned char *w = t + TELEM_WHEEL_OFF + i * WHEEL_STRIDE;
        int s = w[WHEEL_SURFACE_OFF];
        if (s > surf) surf = s;
        int sev = 0;
        if (s == 2 || s == 3 || s == 4) sev = 3;       /* grass/dirt/gravel */
        else if (s == 5 || s == 6) sev = 2;             /* rumble strip (6 on LMU) */
        else if (s == 1) sev = 1;                       /* wet */
        if (sev > maxsev) maxsev = sev;
        if (i >= 2) {
            double g = rd(w, WHEEL_GRIP_OFF);
            double l = fabs(rd(w, WHEEL_LAT_OFF));
            if (g > grip) grip = g;
            if (l > lat) lat = l;
        }
    }
    (void)ax;

    double slide = grip + fmin(lat / 12.0, 1.0) * 0.7;
    if (slide > 1.0) slide = 1.0;

    int road = 0;
    if (speed > 3.0) {
        /* Speed-scaled road texture. The old 250 + 6/unit curve peaked near
           1% of scale at motorway speed, which is why the wheel went silent on
           the road while the car was still accelerating. */
        double base = 700.0 + speed * 20.0;
        double mult = 1.0 + (maxsev == 3 ? 1.6 : maxsev == 2 ? 0.9 : maxsev == 1 ? 0.25 : 0.0);
        road = (int)(base * mult);
        if (maxsev == 3) road += 1200;
        else if (maxsev == 2) road += 600;
    }
    if (road > 9000) road = 9000;

    int slide_mag = (int)(slide * 6500.0);
    if (slide_mag > 8000) slide_mag = 8000;
    if (speed < 2.0) {
        road = 0;
        slide_mag = 0;
    }

    synth_apply(fd, &g_road, road, 28.0 + speed * 0.12, road);
    synth_apply(fd, &g_slide, slide_mag, 18.0, slide_mag);

    if (now - g_last_log > 2.0) {
        fprintf(stderr,
                "TELEM speed=%.1f surf=%d sev=%d grip=%.2f lat=%.1f steer=%.2f "
                "shaft=%.1f road=%d slide=%d reads=%lu fail=%lu\n",
                speed, surf, maxsev, grip, lat, steer, shaft,
                road, slide_mag, g_reads, g_fail);
        g_last_log = now;
    }
}

double lmu_telemetry_speed_kmh(void) {
    return g_last_speed_kmh;
}

void lmu_telemetry_shutdown(int fd) {
    if (fd >= 0) {
        synth_stop(fd, &g_road);
        synth_stop(fd, &g_slide);
        if (g_road.id >= 0) ioctl(fd, EVIOCRMFF, g_road.id);
        if (g_slide.id >= 0) ioctl(fd, EVIOCRMFF, g_slide.id);
    }
    g_road.id = -1;
    g_slide.id = -1;
    reset_lmu();
}
