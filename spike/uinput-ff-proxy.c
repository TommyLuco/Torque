#define _GNU_SOURCE
#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <string.h>
#include <errno.h>
#include <fcntl.h>
#include <unistd.h>
#include <signal.h>
#include <dirent.h>
#include <poll.h>
#include <time.h>
#include <sys/ioctl.h>
#include <linux/input.h>
#include <linux/uinput.h>
#include <math.h>
#include "lmu-telemetry.h"
#include "torque-tune.h"

#define MAX_EFFECTS 64
#define MAX_EVENTS 512

struct mapping {
    int virt_id;
    int phys_id;
    int playing;
    int want;
    int updates;
    double last_update;
    double dc;
    int dc_init;
    struct ff_effect effect;
    struct ff_effect out;
};

static volatile sig_atomic_t g_stop;
static volatile sig_atomic_t g_reload;
static int g_phys = -1, g_ui = -1;
static struct mapping g_map[MAX_EFFECTS];
static int g_nmap;
static unsigned long g_in_events, g_ff_uploads, g_ff_starts, g_ff_plays, g_ff_stops;
static int g_out_lo = 32767, g_out_hi;  /* |level| sent since the last stats line */
static int g_invert;
static double g_slew = 25000.0;
static double g_dc = 0.0;
/* Hardware-level switches that belong to the wheel profile, not to a slider:
   a driver that implements gain itself must keep it, and a driver that
   renders effects natively needs no speed compensation from the bridge. */
static int g_gain_owned_by_driver;
static int g_speed_comp = 1;
static char g_phys_path[256] = "/dev/input/event3";

static double now_s(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec + ts.tv_nsec / 1e9;
}

/* LMU re-uploads its torque on every physics tick. Logging each upload writes
 * megabytes to the log and costs a write() per update, so the default trace is
 * one representative line per second per category. TORQUE_VERBOSE=1 restores
 * the full stream for debugging. */
enum { LOG_UPLOAD, LOG_START, LOG_PLAY, LOG_STOP, LOG_HOLD, LOG_CATS };
static int g_verbose;
static double g_log_next[LOG_CATS];
static unsigned long g_log_skipped[LOG_CATS];

static int log_allowed(int cat) {
    if (g_verbose) return 1;
    double t = now_s();
    if (t < g_log_next[cat]) {
        g_log_skipped[cat]++;
        return 0;
    }
    g_log_next[cat] = t + 1.0;
    return 1;
}

static void log_suppressed(int cat) {
    if (!g_log_skipped[cat]) return;
    fprintf(stderr, "  (%lu similar lines suppressed; TORQUE_VERBOSE=1 shows all)\n",
            g_log_skipped[cat]);
    g_log_skipped[cat] = 0;
}
static void on_signal(int sig) { (void)sig; g_stop = 1; }
static void on_hup(int sig) { (void)sig; g_reload = 1; }
static int bit_set(const unsigned char *b, int bit) { return (b[bit / 8] >> (bit % 8)) & 1; }
static int get_bits(int fd, unsigned int type, unsigned char *buf, size_t len) {
    memset(buf, 0, len);
    return ioctl(fd, EVIOCGBIT(type, len), buf) >= 0;
}
static int list_events(int *arr, int max) {
    DIR *d = opendir("/sys/class/input");
    if (!d) return 0;
    int n = 0;
    struct dirent *e;
    while ((e = readdir(d)) && n < max) {
        if (strncmp(e->d_name, "event", 5) != 0) continue;
        char *end = NULL;
        long v = strtol(e->d_name + 5, &end, 10);
        if (end == e->d_name + 5 || *end) continue;
        arr[n++] = (int)v;
    }
    closedir(d);
    return n;
}
static int new_event(int *before, int nb, int *after, int na) {
    for (int i = 0; i < na; i++) {
        int seen = 0;
        for (int j = 0; j < nb; j++) if (after[i] == before[j]) { seen = 1; break; }
        if (!seen) return after[i];
    }
    return -1;
}
static struct mapping *find_virt(int id) {
    for (int i = 0; i < g_nmap; i++) if (g_map[i].virt_id == id) return &g_map[i];
    return NULL;
}
static void phys_start(const struct mapping *m) {
    struct input_event ev;
    memset(&ev, 0, sizeof ev);
    ev.type = EV_FF;
    ev.code = (uint16_t)m->phys_id;
    ev.value = 1;
    if (write(g_phys, &ev, sizeof ev) < 0)
        fprintf(stderr, "start phys effect %d: %s\n", m->phys_id, strerror(errno));
    else {
        g_ff_starts++;
        if (log_allowed(LOG_START)) {
            fprintf(stderr, "START phys=%d virt=%d type=0x%x\n", m->phys_id,
                    m->virt_id, m->effect.type);
            log_suppressed(LOG_START);
        }
    }
}
static double g_minforce = 0.0;
static double g_gamma = 1.0;
static double g_boost = 1.8;
static double g_knee = 1.0;
static double g_gain = 1.0;
static double g_speed_scale = 1.0;
static int g_game_gain = -1;
static unsigned long g_type_count[4];

/* Low-force lift and overall strength for the constant torque LMU sends.
 *
 * MINFORCE picks up anything under the rim's breakaway in the same direction,
 * GAMMA reshapes the curve and BOOST scales it. KNEE compresses the top of the
 * range instead of clipping it flat, so heavy cornering keeps building.
 * Periodic textures go through the same chain; LMU sends no ramp effects on
 * this build, so ramps are passed through unchanged. */
/* Master chain: gamma, low-force lift, boost and soft knee on a normalized
   0..1 magnitude. Shared by the constant torque and the texture channels. */
static double shape_mag(double a) {
    if (g_gamma > 0.0 && g_gamma != 1.0) a = pow(a, g_gamma);
    if (g_minforce > 0.0) {
        /* Low-force lift as a slope boost near zero: continuous, monotonic and
           exactly 1.0 at full scale, so it can never introduce a force of its
           own or change the sign of what LMU sends.

           Both earlier shapes put a step in the curve at small torque. A hard
           MINFORCE floor turned a few counts of straight-line torque into a
           steady MINFORCE * BOOST pull, which read as the wheel locking to one
           side. The dead-zone ramp that replaced it dropped anything under
           ~2.5% of scale to exactly zero: on a fast straight, where LMU's
           torque is a few hundred counts, minimal steering input produced no
           force at all, and the instant the torque cleared the band the output
           jumped to ~1400 counts. That is the light-then-snatch feel, and it is
           speed dependent only because LMU's counter-torque shrinks as speed
           rises and steering angle falls. */
        a *= 1.0 + g_minforce * (1.0 - a) * (1.0 - a);
    }
    if (g_boost > 0.0 && g_boost != 1.0) a *= g_boost;
    if (g_knee < 0.999 && a > g_knee) {
        double t = (a - g_knee) / (1.0 - g_knee);
        a = g_knee + (1.0 - g_knee) * (t / (1.0 + t));
    }
    if (a > 1.0) a = 1.0;
    return a;
}

/* Speed compensation for the game's torque.
 *
 * LMU's torque uses the whole range: near full scale pulling away from a
 * standstill and a few hundred counts on a fast straight. Passing that through
 * a fixed boost leaves the rim heavy at walking pace and weightless at
 * 160 km/h, which is the two-ended complaint from the seat. Measured on this
 * car: in=-28958 -> out=27285 at low speed against in=-1 -> out=1 at 150+.
 * So scale the master level by what the car is doing. Constants only: the
 * textures have their own gains. */
static double speed_gain(double kmh) {
    if (!g_speed_comp) return 1.0;        /* profile: game's torque is native */
    if (kmh < 0.0) return 1.0;            /* no telemetry: leave it alone */
    if (kmh <= 15.0) return 0.55;
    if (kmh <= 120.0)
        return 0.55 + (kmh - 15.0) / (120.0 - 15.0) * (1.0 - 0.55);
    if (kmh <= 220.0) return 1.0 + (kmh - 120.0) / (220.0 - 120.0) * 0.40;
    return 1.40;
}

static void shape_level(struct ff_effect *e) {
    if (e->type == FF_PERIODIC) {
        double pv = e->u.periodic.magnitude / 32767.0;
        if (pv > 1.0) pv = 1.0;
        if (pv < -1.0) pv = -1.0;
        if (fabs(pv) < 0.0005) return;
        double psign = pv < 0.0 ? -1.0 : 1.0;
        double pa = shape_mag(fabs(pv));
        if (pa > 1.0) pa = 1.0;
        e->u.periodic.magnitude = (int16_t)(psign * pa * 32767.0);
        return;
    }
    if (e->type != FF_CONSTANT) return;
    double v = e->u.constant.level / 32767.0;
    if (v > 1.0) v = 1.0;
    if (v < -1.0) v = -1.0;
    if (fabs(v) < 0.0005) return;
    double sign = v < 0.0 ? -1.0 : 1.0;
    double a = shape_mag(fabs(v)) * g_speed_scale;
    if (a > 1.0) a = 1.0;
    e->u.constant.level = (int16_t)(sign * a * 32767.0);
}

/* Assert the bridge's GAIN on the physical wheel. Called at startup and on
   every tuning reload, so the GAIN slider is a real master level. */
static void send_phys_gain(void) {
    if (g_gain_owned_by_driver) return;
    double g = g_gain;
    if (g < 0.0) g = 0.0;
    if (g > 1.0) g = 1.0;
    struct input_event ev;
    memset(&ev, 0, sizeof ev);
    ev.type = EV_FF;
    ev.code = FF_GAIN;
    ev.value = (int)(g * 65535.0);
    write(g_phys, &ev, sizeof ev);
}

static void invert_effect(struct ff_effect *e) {
    switch (e->type) {
    case FF_CONSTANT:
        e->u.constant.level = (int16_t)-e->u.constant.level;
        break;
    case FF_PERIODIC:
        e->direction = (uint16_t)(e->direction + 0x8000);
        e->u.periodic.offset = (int16_t)-e->u.periodic.offset;
        break;
    case FF_RAMP:
        e->u.ramp.start_level = (int16_t)-e->u.ramp.start_level;
        e->u.ramp.end_level = (int16_t)-e->u.ramp.end_level;
        break;
    case FF_SPRING:
    case FF_DAMPER:
    case FF_FRICTION:
    case FF_INERTIA:
        for (int i = 0; i < 2; i++) {
            int16_t l = e->u.condition[i].left_coeff;
            e->u.condition[i].left_coeff = e->u.condition[i].right_coeff;
            e->u.condition[i].right_coeff = l;
            uint16_t ls = e->u.condition[i].left_saturation;
            e->u.condition[i].left_saturation = e->u.condition[i].right_saturation;
            e->u.condition[i].right_saturation = ls;
        }
        break;
    default:
        break;
    }
}

static void apply_dc(struct mapping *m, struct ff_effect *e, double dt) {
    if (g_dc <= 0) return;
    if (e->type == FF_CONSTANT) {
        if (!m->dc_init) {
            m->dc = e->u.constant.level;
            m->dc_init = 1;
        }
        double target = e->u.constant.level;
        double a = dt / 0.8;
        if (a > 0.2) a = 0.2;
        m->dc += (target - m->dc) * a;
        double high = target - m->dc;
        double out = (1.0 - g_dc) * target + g_dc * high;
        if (out > 32767.0) out = 32767.0;
        if (out < -32767.0) out = -32767.0;
        e->u.constant.level = (int16_t)out;
    } else if (e->type == FF_PERIODIC) {
        /* A periodic effect's offset is a DC term; remove it so the vibration
           cannot leave a steady pull on the wheel. */
        e->u.periodic.offset = 0;
    }
}

/* One-pole settle towards the target, with the slew limit as a ceiling.
 *
 * LMU re-sends its torque every physics tick and the level steps between those
 * ticks. Passing each step straight to the wheel is what reads as a buzz at
 * racing speed and as a snap when the torque changes quickly, and it gets
 * worse the higher the gain. 18 ms is short enough that a deliberate change
 * still arrives while the car is turning in, and long enough to absorb the
 * per-tick quantisation. The SLEW slider still caps how fast a large change is
 * delivered; this only affects how the force arrives, never where it settles. */
#define TORQUE_SMOOTH_TAU 0.018

static int16_t approach16(int16_t current, int16_t target, double dt) {
    double diff = (double)target - (double)current;
    double eased = (double)current + diff * (1.0 - exp(-dt / TORQUE_SMOOTH_TAU));
    /* SLEW caps how hard the force BUILDS, and nothing else.
     *
     * It used to cap every change, including a release and a direction change.
     * Even at the slider's maximum of 60000 units/s that is 0.55 s to cross
     * full scale, while LMU re-sends its torque about 80 times a second - so
     * through a fast direction change the output spent the whole corner
     * travelling through zero instead of tracking the car. That is invisible in
     * a slow corner, where the torque never leaves the bottom of the range, and
     * it grows with speed until the rim is effectively dead at 130 km/h and up.
     *
     * A build-up is still limited, which is what the slider is for: no jolt, no
     * step. Anything that reduces the force or reverses it passes at the
     * one-pole rate above (~18 ms), because a release must never be delayed. */
    if (g_slew > 0.0 && eased * current >= 0.0 && fabs(eased) > fabs((double)current)) {
        double limit = g_slew * dt;
        if (limit < 1.0) limit = 1.0;
        if (eased - current > limit) eased = (double)current + limit;
        if (eased - current < -limit) eased = (double)current - limit;
    }
    if (eased > 32767.0) eased = 32767.0;
    if (eased < -32767.0) eased = -32767.0;
    return (int16_t)lround(eased);
}

static void smooth_effect(struct mapping *m, struct ff_effect *e, double dt) {
    if (dt <= 0) return;
    if (dt > 0.1) dt = 0.1;
    if (e->type == FF_CONSTANT)
        e->u.constant.level = approach16(m->out.u.constant.level, e->u.constant.level, dt);
    else if (e->type == FF_PERIODIC)
        e->u.periodic.magnitude = approach16(m->out.u.periodic.magnitude, e->u.periodic.magnitude, dt);
    else if (e->type == FF_RAMP) {
        e->u.ramp.start_level = approach16(m->out.u.ramp.start_level, e->u.ramp.start_level, dt);
        e->u.ramp.end_level = approach16(m->out.u.ramp.end_level, e->u.ramp.end_level, dt);
    }
}

static void phys_stop(const struct mapping *m);

static void expire_stale(double now) {
    for (int i = 0; i < g_nmap; i++) {
        struct mapping *m = &g_map[i];
        if (!m->playing || !m->want || m->updates < 3) continue;
        if (now - m->last_update <= 1.5) continue;
        phys_stop(m);
        m->playing = 0;
        if (log_allowed(LOG_HOLD)) {
            fprintf(stderr, "HOLD stop phys=%d virt=%d (no update for %.2fs)\n",
                    m->phys_id, m->virt_id, now - m->last_update);
            log_suppressed(LOG_HOLD);
        }
    }
}

static void phys_stop(const struct mapping *m) {
    struct input_event ev;
    memset(&ev, 0, sizeof ev);
    ev.type = EV_FF;
    ev.code = (uint16_t)m->phys_id;
    ev.value = 0;
    write(g_phys, &ev, sizeof ev);
}
static void stop_all(void) {
    for (int i = 0; i < g_nmap; i++) {
        if (g_map[i].playing) phys_stop(&g_map[i]);
        ioctl(g_phys, EVIOCRMFF, g_map[i].phys_id);
    }
    g_nmap = 0;
}
/* A profile may present a different identity than the physical wheel: games
   key their saved bindings to the DirectInput name, and a wheel the game has
   never seen may need to look like one it knows. */
static void hex_id_override(const char *env, uint16_t *field) {
    const char *value = getenv(env);
    if (!value || !*value) return;
    char *end = NULL;
    unsigned long parsed = strtoul(value, &end, 16);
    if (end == value || parsed > 0xffff) return;
    *field = (uint16_t)parsed;
}

static int create_virtual(void) {
    char phys_name[256] = {0};
    char name[256] = {0};
    struct input_id id;
    memset(&id, 0, sizeof id);
    if (ioctl(g_phys, EVIOCGNAME(sizeof phys_name), phys_name) < 0)
        strcpy(phys_name, "Torque Wheel");
    const char *virt_name = getenv("TORQUE_VIRT_NAME");
    snprintf(name, sizeof name, "%s",
             (virt_name && *virt_name) ? virt_name : phys_name);
    ioctl(g_phys, EVIOCGID, &id);
    hex_id_override("TORQUE_VIRT_VENDOR", &id.vendor);
    hex_id_override("TORQUE_VIRT_PRODUCT", &id.product);
    int max_effects = 0;
    ioctl(g_phys, EVIOCGEFFECTS, &max_effects);
    if (max_effects <= 0) max_effects = 16;
    if (max_effects > MAX_EFFECTS) max_effects = MAX_EFFECTS;

    unsigned char evbits[8], keybits[KEY_MAX / 8 + 1], absbits[ABS_MAX / 8 + 1];
    unsigned char relbits[REL_MAX / 8 + 1], mscbits[MSC_MAX / 8 + 1], ff_bits[FF_MAX / 8 + 1];
    get_bits(g_phys, 0, evbits, sizeof evbits);
    get_bits(g_phys, EV_KEY, keybits, sizeof keybits);
    get_bits(g_phys, EV_ABS, absbits, sizeof absbits);
    get_bits(g_phys, EV_REL, relbits, sizeof relbits);
    get_bits(g_phys, EV_MSC, mscbits, sizeof mscbits);
    get_bits(g_phys, EV_FF, ff_bits, sizeof ff_bits);

    int before[MAX_EVENTS];
    int nb = list_events(before, MAX_EVENTS);

    g_ui = open("/dev/uinput", O_RDWR | O_NONBLOCK | O_CLOEXEC);
    if (g_ui < 0) {
        fprintf(stderr, "open /dev/uinput: %s\n", strerror(errno));
        return -1;
    }

    ioctl(g_ui, UI_SET_EVBIT, EV_KEY);
    ioctl(g_ui, UI_SET_EVBIT, EV_ABS);
    ioctl(g_ui, UI_SET_EVBIT, EV_REL);
    ioctl(g_ui, UI_SET_EVBIT, EV_MSC);
    ioctl(g_ui, UI_SET_EVBIT, EV_FF);

    for (int code = 0; code <= KEY_MAX; code++)
        if (bit_set(keybits, code)) ioctl(g_ui, UI_SET_KEYBIT, code);
    for (int code = 0; code <= REL_MAX; code++)
        if (bit_set(relbits, code)) ioctl(g_ui, UI_SET_RELBIT, code);
    for (int code = 0; code <= MSC_MAX; code++)
        if (bit_set(mscbits, code)) ioctl(g_ui, UI_SET_MSCBIT, code);
    for (int code = 0; code <= ABS_MAX; code++) {
        if (!bit_set(absbits, code)) continue;
        struct input_absinfo ai;
        memset(&ai, 0, sizeof ai);
        if (ioctl(g_phys, EVIOCGABS(code), &ai) < 0) continue;
        struct uinput_abs_setup as;
        memset(&as, 0, sizeof as);
        as.code = (uint16_t)code;
        as.absinfo = ai;
        if (ioctl(g_ui, UI_ABS_SETUP, &as) < 0)
            fprintf(stderr, "UI_ABS_SETUP abs=%d: %s\n", code, strerror(errno));
    }
    int ff_count = 0;
    for (int code = 0; code <= FF_MAX; code++) {
        if (!bit_set(ff_bits, code)) continue;
        if (ioctl(g_ui, UI_SET_FFBIT, code) < 0)
            fprintf(stderr, "UI_SET_FFBIT ff=0x%x: %s\n", code, strerror(errno));
        else
            ff_count++;
    }

    struct uinput_setup setup;
    memset(&setup, 0, sizeof setup);
    setup.id = id;
    setup.ff_effects_max = (uint32_t)max_effects;
    size_t name_len = strlen(name);
    if (name_len > sizeof setup.name - 1) name_len = sizeof setup.name - 1;
    memcpy(setup.name, name, name_len);
    if (ioctl(g_ui, UI_DEV_SETUP, &setup) < 0) {
        fprintf(stderr, "UI_DEV_SETUP: %s\n", strerror(errno));
        return -1;
    }
    if (ioctl(g_ui, UI_DEV_CREATE) < 0) {
        fprintf(stderr, "UI_DEV_CREATE: %s\n", strerror(errno));
        return -1;
    }

    int virt_event = -1;
    for (int i = 0; i < 40 && virt_event < 0; i++) {
        usleep(50000);
        int after[MAX_EVENTS];
        int na = list_events(after, MAX_EVENTS);
        virt_event = new_event(before, nb, after, na);
    }
    if (virt_event < 0) {
        fprintf(stderr, "virtual event did not appear\n");
        return -1;
    }
    char ve[64];
    snprintf(ve, sizeof ve, "/dev/input/event%d", virt_event);
    /* Publish the paths this bridge actually uses. The launcher passed the
       wheel's hidraw/joystick nodes and the node this process opened, so the
       sandbox wrapper masks the right devices on any wheel. */
    const char *hidraw = getenv("TORQUE_PHYS_HIDRAW");
    const char *joy = getenv("TORQUE_PHYS_JS");
    const char *hide = getenv("TORQUE_PHYS_HIDE");
    const char *profile = getenv("TORQUE_PROFILE");
    FILE *f = fopen("/tmp/torque-uinput.env", "w");
    if (f) {
        fprintf(f, "PHYS_EVENT=%s\n", g_phys_path);
        fprintf(f, "PHYS_NAME=\"%s\"\n", phys_name);
        fprintf(f, "PHYS_HIDRAW=%s\n", (hidraw && *hidraw) ? hidraw : "");
        fprintf(f, "PHYS_JS=%s\n", (joy && *joy) ? joy : "");
        fprintf(f, "PHYS_HIDE=\"%s\"\n", (hide && *hide) ? hide : "");
        fprintf(f, "PROFILE=\"%s\"\n", (profile && *profile) ? profile : "");
        fprintf(f, "VIRT_EVENT=%s\n", ve);
        fprintf(f, "VIRT_NAME=\"%s\"\n", name);
        fclose(f);
    }
    fprintf(stderr, "virtual wheel: %s name='%s' ff_bits=%d max_effects=%d\n", ve, name, ff_count, max_effects);
    return 0;
}

static void normalise_direction(struct ff_effect *e) {
    if (e->direction == 0 &&
        (e->type == FF_CONSTANT || e->type == FF_PERIODIC || e->type == FF_RAMP))
        e->direction = 0x4000;
}

static void handle_uinput(const struct input_event *ev) {
    if (ev->type == EV_UINPUT) {
        if (ev->code == UI_FF_UPLOAD) {
            struct uinput_ff_upload up;
            memset(&up, 0, sizeof up);
            up.request_id = (uint32_t)ev->value;
            if (ioctl(g_ui, UI_BEGIN_FF_UPLOAD, &up) < 0) {
                fprintf(stderr, "UI_BEGIN_FF_UPLOAD: %s\n", strerror(errno));
                return;
            }
            struct mapping *m = find_virt(up.effect.id);
            struct ff_effect pe = up.effect;
            int ret = 0;
            if (m) {
                double now = now_s();
                double dt = now - m->last_update;
                normalise_direction(&pe);
                if (g_invert) invert_effect(&pe);
                apply_dc(m, &pe, dt);
                /* Shape the game's raw level, then slew towards it. Shaping
                   after the slew feeds the boosted output back in as the next
                   slew start, and at LMU's upload rate that ratchets up to the
                   soft-knee fixed point (~97% of full scale) from any torque:
                   the wheel then holds one direction. Order is the invariant. */
                shape_level(&pe);
                if (m->updates > 0) smooth_effect(m, &pe, dt);
                pe.id = (int16_t)m->phys_id;
                if (ioctl(g_phys, EVIOCSFF, &pe) < 0) {
                    ret = -1;
                } else {
                    /* Parameter update only. Restarting here re-triggers the
                       effect on every LMU physics tick and turns modulation
                       into a constant buzz. */
                    m->effect = up.effect;
                    m->out = pe;
                    m->last_update = now;
                    m->updates++;
                    if (m->want && !m->playing) {
                        phys_start(m);
                        m->playing = 1;
                    }
                }
            } else if (g_nmap < MAX_EFFECTS) {
                pe.id = -1;
                normalise_direction(&pe);
                if (g_invert) invert_effect(&pe);
                shape_level(&pe);
                if (pe.type == FF_CONSTANT && g_dc > 0) {
                    /* Only cancel the initial steady term when DC removal is on. */
                    pe.u.constant.level = 0;
                } else if (pe.type == FF_PERIODIC && g_dc > 0) {
                    pe.u.periodic.offset = 0;
                }
                if (ioctl(g_phys, EVIOCSFF, &pe) < 0) {
                    fprintf(stderr, "EVIOCSFF type=0x%x: %s\n", pe.type, strerror(errno));
                    ret = -1;
                } else {
                    struct mapping *nm = &g_map[g_nmap++];
                    nm->virt_id = up.effect.id;
                    nm->phys_id = pe.id;
                    nm->playing = 0;
                    nm->want = 1;
                    nm->updates = 0;
                    nm->last_update = now_s();
                    nm->dc = 0;
                    nm->dc_init = 0;
                    nm->effect = up.effect;
                    /* The first upload is sent as-is. LMU uploads its periodic
                       steering vibe once and then just plays it, so fading the
                       creation would mute it for good; smoothing starts with
                       the updates that follow. */
                    nm->out = pe;
                    phys_start(nm);
                    nm->playing = 1;
                }
            } else {
                ret = -1;
            }
            if (up.effect.type == FF_CONSTANT && ret == 0) {
                int sent = pe.u.constant.level;
                if (sent < 0) sent = -sent;
                if (sent < g_out_lo) g_out_lo = sent;
                if (sent > g_out_hi) g_out_hi = sent;
            }
            up.retval = ret;
            ioctl(g_ui, UI_END_FF_UPLOAD, &up);
            g_ff_uploads++;
            if (up.effect.type == FF_CONSTANT)
                g_type_count[0]++;
            else if (up.effect.type == FF_PERIODIC)
                g_type_count[1]++;
            else if (up.effect.type == FF_SPRING || up.effect.type == FF_DAMPER ||
                     up.effect.type == FF_FRICTION || up.effect.type == FF_INERTIA)
                g_type_count[2]++;
            else
                g_type_count[3]++;
            if (log_allowed(LOG_UPLOAD)) {
                int phys_id = m ? m->phys_id :
                    (ret == 0 && g_nmap > 0 ? g_map[g_nmap - 1].phys_id : -1);
                fprintf(stderr, "UPLOAD virt=%d type=0x%x ret=%d phys=%d",
                        up.effect.id, up.effect.type, ret, phys_id);
                if (up.effect.type == FF_CONSTANT)
                    fprintf(stderr, " in=%d out=%d", up.effect.u.constant.level,
                            pe.u.constant.level);
                else if (up.effect.type == FF_PERIODIC)
                    fprintf(stderr, " in=%d out=%d", up.effect.u.periodic.magnitude,
                            pe.u.periodic.magnitude);
                fputc('\n', stderr);
                log_suppressed(LOG_UPLOAD);
            }
        } else if (ev->code == UI_FF_ERASE) {
            struct uinput_ff_erase er;
            memset(&er, 0, sizeof er);
            er.request_id = (uint32_t)ev->value;
            if (ioctl(g_ui, UI_BEGIN_FF_ERASE, &er) < 0) {
                fprintf(stderr, "UI_BEGIN_FF_ERASE: %s\n", strerror(errno));
                return;
            }
            struct mapping *m = find_virt((int)er.effect_id);
            if (m) {
                phys_stop(m);
                ioctl(g_phys, EVIOCRMFF, m->phys_id);
                *m = g_map[--g_nmap];
            }
            er.retval = 0;
            ioctl(g_ui, UI_END_FF_ERASE, &er);
        }
    } else if (ev->type == EV_FF) {
        struct mapping *m = find_virt((int)ev->code);
        if (m) {
            struct input_event pe;
            memset(&pe, 0, sizeof pe);
            pe.type = EV_FF;
            pe.code = (uint16_t)m->phys_id;
            pe.value = ev->value;
            write(g_phys, &pe, sizeof pe);
            m->want = ev->value != 0;
            m->playing = m->want;
            if (ev->value) {
                g_ff_plays++;
                if (log_allowed(LOG_PLAY)) {
                    fprintf(stderr, "PLAY virt=%d phys=%d\n", m->virt_id, m->phys_id);
                    log_suppressed(LOG_PLAY);
                }
            } else {
                g_ff_stops++;
                if (log_allowed(LOG_STOP)) {
                    fprintf(stderr, "STOP virt=%d phys=%d\n", m->virt_id, m->phys_id);
                    log_suppressed(LOG_STOP);
                }
            }
        } else if (ev->code == FF_GAIN) {
            /* The wheel has one device-wide gain. Normally the tuning file's
               GAIN owns it: forwarding the game's value would scale its torque
               and every texture this bridge synthesizes alike. When the
               profile says the driver owns gain, the game's value is the right
               one and is passed through. */
            g_game_gain = ev->value;
            if (g_gain_owned_by_driver) {
                struct input_event pe;
                memset(&pe, 0, sizeof pe);
                pe.type = EV_FF;
                pe.code = FF_GAIN;
                pe.value = ev->value;
                write(g_phys, &pe, sizeof pe);
            }
        } else if (ev->code == FF_AUTOCENTER) {
            struct input_event pe;
            memset(&pe, 0, sizeof pe);
            pe.type = EV_FF;
            pe.code = ev->code;
            pe.value = ev->value;
            write(g_phys, &pe, sizeof pe);
        }
    }
}
static void apply_tune(void);

static void loop(void) {
    struct pollfd pfds[2] = { { g_phys, POLLIN, 0 }, { g_ui, POLLIN, 0 } };
    double last = now_s();
    while (!g_stop) {
        if (g_reload) {
            g_reload = 0;
            apply_tune();
            fprintf(stderr,
                    "tuning: reloaded invert=%d minforce=%.2f gamma=%.2f boost=%.2f"
                    " knee=%.2f slew=%.0f dc=%.2f effects=%d\n",
                    g_invert, g_minforce, g_gamma, g_boost, g_knee,
                    g_slew, g_dc, g_nmap);
        }
        lmu_telemetry_tick(g_phys);
        g_speed_scale = speed_gain(lmu_telemetry_speed_kmh());
        int r = poll(pfds, 2, 20);
        if (r < 0) {
            if (errno == EINTR) continue;
            perror("poll");
            break;
        }
        if (pfds[0].revents & POLLIN) {
            struct input_event evs[64];
            ssize_t n;
            while ((n = read(g_phys, evs, sizeof evs)) > 0) {
                size_t count = (size_t)n / sizeof evs[0];
                for (size_t i = 0; i < count; i++) {
                    if (evs[i].type == EV_FF || evs[i].type == EV_FF_STATUS) continue;
                    if (write(g_ui, &evs[i], sizeof evs[i]) < 0) {
                        fprintf(stderr, "uinput input write: %s\n", strerror(errno));
                        break;
                    }
                    g_in_events++;
                }
            }
            if (n < 0 && errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR) {
                fprintf(stderr, "physical read: %s\n", strerror(errno));
                break;
            }
        }
        if (pfds[1].revents & POLLIN) {
            struct input_event ev;
            ssize_t n;
            while ((n = read(g_ui, &ev, sizeof ev)) > 0) handle_uinput(&ev);
            if (n < 0 && errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR) {
                fprintf(stderr, "uinput read: %s\n", strerror(errno));
                break;
            }
        }
        double now = now_s();
        expire_stale(now);
        if (now - last > 2.0) {
            fprintf(stderr,
                    "stats: input=%lu uploads=%lu starts=%lu plays=%lu stops=%lu effects=%d"
                    " types=const:%lu per:%lu cond:%lu oth:%lu gamegain=%d"
                    " spd=%.0fkm/h gain=%.2f out=%d..%d\n",
                    g_in_events, g_ff_uploads, g_ff_starts, g_ff_plays, g_ff_stops, g_nmap,
                    g_type_count[0], g_type_count[1], g_type_count[2], g_type_count[3],
                    g_game_gain, lmu_telemetry_speed_kmh(), g_speed_scale,
                    g_out_lo, g_out_hi);
            g_out_lo = 32767;
            g_out_hi = 0;
            last = now_s();
        }
    }
}
static void clamp_range(double *v, double lo, double hi) {
    if (*v < lo) *v = lo;
    if (*v > hi) *v = hi;
}

/* Re-send every effect the game already uploaded with the new tuning applied.
 *
 * Inversion and shaping used to happen only while handling an upload, so
 * flipping INVERT while driving did nothing until LMU next changed that
 * effect: it uploads its constant torque only a few times per session and
 * replays it in between. Re-uploading here makes a direction or gain change
 * reach the wheel immediately, without recreating the virtual device. */
static int reapply_effects(void) {
    int applied = 0;
    double now = now_s();
    for (int i = 0; i < g_nmap; i++) {
        struct mapping *m = &g_map[i];
        struct ff_effect pe = m->effect;
        double dt = now - m->last_update;
        if (g_invert) invert_effect(&pe);
        apply_dc(m, &pe, dt);
        /* Same invariant as the upload path: shape the raw effect once, then
           slew. Never re-shape a shaped level. */
        shape_level(&pe);
        if (m->updates > 0) smooth_effect(m, &pe, dt);
        pe.id = (int16_t)m->phys_id;
        if (ioctl(g_phys, EVIOCSFF, &pe) < 0) {
            fprintf(stderr, "reapply phys=%d: %s\n", m->phys_id, strerror(errno));
            continue;
        }
        m->out = pe;
        m->last_update = now;
        applied++;
        if (m->want && !m->playing) {
            phys_start(m);
            m->playing = 1;
        }
    }
    return applied;
}

/* Re-read the shared tuning file. SIGHUP arrives from the GUI after it saves,
   so the game's own torque and textures can be reshaped without recreating the
   virtual wheel and relaunching LMU: effects already playing are re-sent with
   the new values instead of waiting for the game's next upload. */
static void apply_tune(void) {
    if (torque_tune_load() < 0) return;
    g_invert = torque_tune("INVERT", g_invert ? 1.0 : 0.0) >= 0.5;
    g_minforce = torque_tune("MINFORCE", g_minforce);
    g_gamma = torque_tune("GAMMA", g_gamma);
    g_boost = torque_tune("BOOST", g_boost);
    g_knee = torque_tune("KNEE", g_knee);
    g_gain = torque_tune("GAIN", g_gain);
    g_slew = torque_tune("SLEW", g_slew);
    g_dc = torque_tune("DC", g_dc);

    clamp_range(&g_minforce, 0.0, 0.9);
    clamp_range(&g_gamma, 0.2, 4.0);
    clamp_range(&g_boost, 0.2, 5.0);
    clamp_range(&g_knee, 0.2, 1.0);
    clamp_range(&g_dc, 0.0, 1.0);
    clamp_range(&g_gain, 0.0, 1.0);
    if (g_slew < 0.0) g_slew = 0.0;

    send_phys_gain();
    reapply_effects();
}

int main(int argc, char **argv) {
    const char *verbose = getenv("TORQUE_VERBOSE");
    g_verbose = verbose && *verbose && strcmp(verbose, "0") != 0;
    const char *phys_path = argc > 1 ? argv[1] : "/dev/input/event3";
    if (getenv("TORQUE_PHYS_EVENT") && *getenv("TORQUE_PHYS_EVENT"))
        phys_path = getenv("TORQUE_PHYS_EVENT");
    snprintf(g_phys_path, sizeof g_phys_path, "%s", phys_path);
    const char *gain_owner = getenv("TORQUE_GAIN_OWNER");
    g_gain_owned_by_driver = gain_owner && !strcmp(gain_owner, "driver");
    const char *speed_comp = getenv("TORQUE_SPEED_COMP");
    if (speed_comp && *speed_comp) g_speed_comp = atoi(speed_comp) != 0;
    signal(SIGINT, on_signal);
    signal(SIGTERM, on_signal);
    signal(SIGHUP, on_hup);
    g_phys = open(phys_path, O_RDWR | O_NONBLOCK | O_CLOEXEC);
    if (g_phys < 0) {
        fprintf(stderr, "open %s: %s\n", phys_path, strerror(errno));
        return 1;
    }
    if (create_virtual() < 0) return 1;
    const char *inv = getenv("TORQUE_INVERT");
    g_invert = inv && atoi(inv) != 0;
    const char *slew = getenv("TORQUE_SLEW");
    if (slew && *slew) g_slew = atof(slew);
    const char *dc = getenv("TORQUE_DC");
    if (dc && *dc) g_dc = atof(dc);
    const char *mf = getenv("TORQUE_MINFORCE");
    if (mf && *mf) g_minforce = atof(mf);
    const char *gm = getenv("TORQUE_GAMMA");
    if (gm && *gm) g_gamma = atof(gm);
    const char *bs = getenv("TORQUE_BOOST");
    if (bs && *bs) g_boost = atof(bs);
    /* The shared file wins over the environment: the GUI retunes the running
       proxy through SIGHUP, which never needs the wheel recreated. */
    apply_tune();
    fprintf(stderr,
            "tuning: invert=%d slew=%.0f units/s dc=%.2f minforce=%.2f gamma=%.2f"
            " boost=%.2f knee=%.2f\n",
            g_invert, g_slew, g_dc, g_minforce, g_gamma, g_boost, g_knee);
    lmu_telemetry_init();
    fprintf(stderr, "uinput FF proxy running; Ctrl-C to stop\n");
    loop();
    lmu_telemetry_shutdown(g_phys);
    stop_all();
    ioctl(g_ui, UI_DEV_DESTROY);
    unlink("/tmp/torque-uinput.env");
    close(g_ui);
    close(g_phys);
    fprintf(stderr, "proxy stopped\n");
    return 0;
}
