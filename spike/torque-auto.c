#define _GNU_SOURCE
#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <string.h>
#include <errno.h>
#include <dirent.h>
#include <fcntl.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <signal.h>
#include <poll.h>
#include <time.h>
#include <math.h>
#include <sys/ioctl.h>
#include <linux/input.h>
#include "lmu-telemetry.h"
#include "torque-tune.h"

#define FF_BITS_LEN (FF_MAX / 8 + 1)

static volatile sig_atomic_t g_stop;
static volatile sig_atomic_t g_reload;
static int g_fd = -1;
static int g_spring_id = -1;
static int g_damper_id = -1;
static int g_const_id = -1;
static int g_const_playing;
/* The wheel renders a positive constant level as torque towards negative
   steering, so the restoring force has to be negated. This is our own force:
   it follows the hardware, not INVERT, which only flips the game's torque. */
static int g_ac_sign = -1;
static int g_invert;  /* bridge setting, reported only: it flips LMU's torque */
/* Profile switches. A driver that renders the standard effect set itself must
   not get synthesised textures, its own gain, or a software spring on top. */
static int g_textures = 1;
static int g_hw_autocenter;
static int g_gain_owned_by_driver;
static int g_ac_level;
static double g_boost = 1.0;
static double g_ac_fade = 1.0;  /* auto-center authority, 0 with no game */
static double g_tyre_weight = 0.5;  /* aligning weight kept when torque collapses */
static double g_tyre_knee = 0.55;   /* lock past which the tyre cannot use more angle */
static double g_tyre_rel = 0.25;    /* s for that added weight to come back out */
static double g_grip_loss;          /* 0..1, share of aligning torque missing */
static double g_grip_loss_t;        /* last update of g_grip_loss, for dt */
static double g_shaft_peak;         /* recent cornering torque, for collapse */
static double g_loss_lock;          /* lock the last update saw, 0..1 */
static int g_tyre_out;              /* weight the last update added, counts */
static double g_prev_pos;
static double g_prev_pos_t;
static double g_ac_start;
static int g_abs_x = 32767, g_abs_min, g_abs_max = 65535;
static double g_last_autocenter;
static double g_last_update;
static double g_last_log;
static double g_gain = 1.0;
static double g_traction_scale = 0.85;
static int g_gain_warned;
static double g_last_collision;
/* A collision is not uploaded as its own effect.
 *
 * hid-lg4ff's play callback only implements FF_CONSTANT, and ff-memless sums
 * every active constant into the single force the actuator can take before
 * clamping at full scale. A separate impact constant was therefore just one
 * more term in that sum, and when its direction opposed the running textures
 * (a crash sign of -1 against spin/scrape at +0x4000) it cancelled them
 * instead of adding: a full-strength hit read as the rim going light. The
 * shove is now folded into the auto-center constant, the channel this wheel
 * demonstrably renders, and the texture channels are cut for the length of
 * the pulse so nothing subtracts from it. */
static double g_impact_start, g_impact_end;
static int g_impact_sign, g_impact_peak;
static int g_impact_mute;
static int g_ac_base;
static double g_prev_speed = -1;
static double g_telem_speed, g_telem_mag;
static int g_telem_valid;
static int g_game_present;
/* Fast telemetry path for the GUI.

   The status line at the bottom of the loop is written once every two
   seconds, so the panel could not show anything fresher than that no matter
   how often it polled. This publishes a fixed-width snapshot up to 50 times a
   second instead: the GUI reads 96 bytes and parses one line. */
#define TELEM_SNAPSHOT_PATH "/tmp/torque-telem"
#define TELEM_SNAPSHOT_LEN  96
static int g_snapshot_fd = -1;
static unsigned long g_snapshot_seq;
static double g_snapshot_last;
struct periodic_ch {
    int id;
    int on;
    int mag;
    int period;
    int max_mag;
    int last_period;
    const char *tag;
    int level;
    double phase;
    double env;
    double last_t;
};

static int g_scrape_latch;
static double g_last_scrape_log;
static int g_spin_latch;
static double g_last_spin_log;
static struct periodic_ch g_scrape_ch = { -1, 0, 0, 0, 14000, 0, "SCRAPE", 0, 0.0, 0.0, 0.0 };
static struct periodic_ch g_spin_ch = { -1, 0, 0, 0, 14000, 0, "SPIN", 0, 0.0, 0.0, 0.0 };
static int g_traction_id = -1;
static int g_traction_on;
static int g_traction_mag;
static int g_traction_sign;
static double g_traction_env;
static double g_traction_t;

/* Per-effect tuning. Every trigger has its own strength, threshold and shape so
   the feel can be matched without touching the code. */
static struct periodic_ch g_kerb_ch = { -1, 0, 0, 28, 32767, 0, "KERB", 0, 0.0, 0.0, 0.0 };
static struct periodic_ch g_off_ch = { -1, 0, 0, 24, 32767, 0, "SURF", 0, 0.0, 0.0, 0.0 };
static int g_kerb_latch;
static double g_last_kerb_log;
static double g_kerb = 1.35;
static double g_kerb_thresh = 5.0;
static double g_kerb_span = 10.0;
static int g_kerb_period = 28;
static double g_kerb_speed = 8.0;
static double g_surface = 1.6;
static double g_grass = 1.2;
static double g_gravel = 1.2;
static int g_surface_period = 24;
static double g_kerb_floor = 0.45;
static double g_kerb_base = 700.0;
static double g_kerb_amp = 12000.0;
static double g_release = 120.0;
static double g_autocenter = 0.35;
static double g_damper = 0.10;
static double g_sm_kerb, g_sm_off;
static double g_sm_t;
static double g_impact = 1.0;
static double g_impact_thresh = 18.0;
static double g_impact_drop = 1.5;
static int g_impact_len = 180;
static double g_impact_cool = 0.5;
static double g_slip = 1.5;
static double g_slip_thresh = 0.9;
static double g_slip_span = 3.5;
static int g_slip_period = 28;
static double g_spin = 1.5;
static double g_spin_thresh = 0.6;
static int g_spin_period = 18;
static unsigned long g_events;

static double now_s(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec + ts.tv_nsec / 1e9;
}

static void on_signal(int sig) { (void)sig; g_stop = 1; }
static void on_hup(int sig) { (void)sig; g_reload = 1; }

static double env_num(const char *name, double def) {
    const char *v = getenv(name);
    if (!v || !*v) return def;
    return atof(v);
}

static int bit_set(const unsigned char *b, int bit) {
    return (b[bit / 8] >> (bit % 8)) & 1;
}

static int ff_start(int id) {
    struct input_event ev;
    memset(&ev, 0, sizeof ev);
    ev.type = EV_FF;
    ev.code = (uint16_t)id;
    ev.value = 1;
    return write(g_fd, &ev, sizeof ev) == (ssize_t)sizeof ev ? 0 : -1;
}

/* Publish one telemetry sample for the GUI.

   Fixed width on purpose: a shorter line would leave the tail of the previous
   one behind, and the reader would parse a mixture of two samples. One pwrite
   of 96 bytes to offset 0 replaces the whole line; the sequence number lets a
   reader notice it is looking at the same sample twice. */
static void telemetry_snapshot_write(double speed_kmh, double accel, int steer,
                                     int valid) {
    double now = now_s();
    if (now - g_snapshot_last < 0.02) return;
    g_snapshot_last = now;
    if (g_snapshot_fd < 0) {
        g_snapshot_fd = open(TELEM_SNAPSHOT_PATH,
                             O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);
        if (g_snapshot_fd < 0) return;
    }
    char buf[TELEM_SNAPSHOT_LEN];
    int n = snprintf(buf, sizeof buf,
                     "FFBT %010lu t=%14.4f speed=%9.2f accel=%8.3f"
                     " steer=%6d valid=%d",
                     ++g_snapshot_seq, now, speed_kmh, accel, steer,
                     valid ? 1 : 0);
    if (n < 0) return;
    if (n > TELEM_SNAPSHOT_LEN - 2) n = TELEM_SNAPSHOT_LEN - 2;
    while (n < TELEM_SNAPSHOT_LEN - 1) buf[n++] = ' ';
    buf[n++] = '\n';
    if (pwrite(g_snapshot_fd, buf, (size_t)n, 0) < 0) {
        /* The panel falls back to the status log when this file is missing. */
        close(g_snapshot_fd);
        g_snapshot_fd = -1;
    }
}

static void ff_stop_remove(int *id) {
    if (*id < 0) return;
    struct input_event ev;
    memset(&ev, 0, sizeof ev);
    ev.type = EV_FF;
    ev.code = (uint16_t)*id;
    ev.value = 0;
    write(g_fd, &ev, sizeof ev);
    ioctl(g_fd, EVIOCRMFF, *id);
    *id = -1;
}

static void disable_hardware_autocenter(void) {
    /* The profile decides who owns centering. Turning the wheel's own spring
       off when its hardware is meant to keep it would remove the only force
       some drivers provide. */
    if (g_hw_autocenter) return;
    struct input_event ev;
    memset(&ev, 0, sizeof ev);
    ev.type = EV_FF;
    ev.code = FF_AUTOCENTER;
    ev.value = 0;
    if (write(g_fd, &ev, sizeof ev) < 0)
        fprintf(stderr, "auto: FF_AUTOCENTER 0: %s\n", strerror(errno));
}

static void set_gain(double gain) {
    if (g_gain_owned_by_driver) return;
    struct input_event ev;
    memset(&ev, 0, sizeof ev);
    ev.type = EV_FF;
    ev.code = FF_GAIN;
    ev.value = (int)(gain * 65535.0);
    if (write(g_fd, &ev, sizeof ev) < 0) {
        if (!g_gain_warned) {
            fprintf(stderr, "auto: FF_GAIN %.2f: %s\n", gain, strerror(errno));
            g_gain_warned = 1;
        }
    } else {
        g_gain_warned = 0;
    }
}

static int get_abs_x(void) {
    struct input_absinfo ai;
    if (ioctl(g_fd, EVIOCGABS(ABS_X), &ai) < 0) return -1;
    g_abs_min = ai.minimum;
    g_abs_max = ai.maximum;
    g_abs_x = ai.value;
    return 0;
}

static void make_condition(struct ff_effect *e, int type, int coeff) {
    memset(e, 0, sizeof *e);
    e->type = (uint16_t)type;
    e->id = -1;
    e->direction = 0;
    e->u.condition[0].right_saturation = 0x7fff;
    e->u.condition[0].left_saturation = 0x7fff;
    e->u.condition[0].right_coeff = (int16_t)coeff;
    e->u.condition[0].left_coeff = (int16_t)coeff;
    e->u.condition[0].deadband = 0;
    e->u.condition[0].center = 0;
    e->replay.length = 0;
}

static int make_spring(int coeff) {
    struct ff_effect e;
    make_condition(&e, FF_SPRING, coeff);
    if (ioctl(g_fd, EVIOCSFF, &e) < 0) {
        fprintf(stderr, "auto: spring upload failed: %s\n", strerror(errno));
        return -1;
    }
    g_spring_id = e.id;
    if (ff_start(g_spring_id) < 0) {
        fprintf(stderr, "auto: spring start failed: %s\n", strerror(errno));
        return -1;
    }
    fprintf(stderr, "auto: spring id=%d coeff=%d\n", g_spring_id, coeff);
    return 0;
}

static int make_damper(int coeff) {
    struct ff_effect e;
    make_condition(&e, FF_DAMPER, coeff);
    if (ioctl(g_fd, EVIOCSFF, &e) < 0) {
        fprintf(stderr, "auto: damper upload failed: %s\n", strerror(errno));
        return -1;
    }
    g_damper_id = e.id;
    if (ff_start(g_damper_id) < 0) {
        fprintf(stderr, "auto: damper start failed: %s\n", strerror(errno));
        return -1;
    }
    fprintf(stderr, "auto: damper id=%d coeff=%d\n", g_damper_id, coeff);
    return 0;
}

static int make_constant(void) {
    struct ff_effect e;
    memset(&e, 0, sizeof e);
    e.type = FF_CONSTANT;
    e.id = -1;
    e.direction = 0x4000;
    e.u.constant.level = 0;
    e.replay.length = 0;
    if (ioctl(g_fd, EVIOCSFF, &e) < 0) {
        fprintf(stderr, "auto: constant upload failed: %s\n", strerror(errno));
        return -1;
    }
    g_const_id = e.id;
    g_const_playing = 0;
    fprintf(stderr, "auto: constant fallback id=%d\n", g_const_id);
    return 0;
}

static void trigger_collision(int level, int sign) {
    double now = now_s();
    g_impact_start = now;
    g_impact_end = now + g_impact_len / 1000.0;
    g_impact_sign = sign >= 0 ? 1 : -1;
    g_impact_peak = level;
    fprintf(stderr, "COLLISION sign=%d level=%d len=%dms -> auto-center\n",
            sign, level, g_impact_len);
}

/* Cut a texture channel immediately instead of letting its envelope fade.
   Used while a collision shove needs the actuator to itself. */
static void channel_stop(struct periodic_ch *ch) {
    if (ch->on && ch->id >= 0) {
        struct input_event ev;
        memset(&ev, 0, sizeof ev);
        ev.type = EV_FF;
        ev.code = (uint16_t)ch->id;
        ev.value = 0;
        write(g_fd, &ev, sizeof ev);
        ch->on = 0;
    }
    ch->mag = 0;
    ch->level = 0;
    ch->env = 0.0;
    ch->phase = 0.0;
    ch->last_period = 0;
}

/* Texture transport: a modulated FF_CONSTANT, not FF_PERIODIC.
 *
 * FF_PERIODIC is accepted on this wheel and never rendered. The evidence is
 * consistent across sessions: the wheel advertises FF_PERIODIC/FF_SINE,
 * ff_memless is bound, every EVIOCSFF returns 0, effect ids are allocated and
 * started, and the channels log 84% (kerbs) and 99% (grass) of full scale - and
 * at the rim they are nothing. Dropping the periods from 36-55 Hz to 9-14 Hz
 * changed nothing either. Every constant is felt: the game's torque, and this
 * sidecar's own auto-center, which is a constant re-written 100 times a second.
 *
 * So the rhythm is generated where the wheel demonstrably listens: one constant
 * per channel, driven as a sine of the requested period. It used to be a square
 * wave that flipped between +mag and -mag every half period; the motor follows
 * that as a hard-edged buzz, so a long corner where the latch stays on rumbled
 * instead of loading up, and a kerb strike clicked when the channel started.
 * The amplitude is also eased in and out, for the same reason. */
static void periodic_apply(struct periodic_ch *ch, int mag) {
    double now = now_s();
    if (!g_textures) {
        /* Native driver: the game's own periodic effects are already reaching
           the wheel, so this channel must stay out of the way. */
        if (ch->on || ch->env > 0.0) channel_stop(ch);
        return;
    }
    if (g_impact_mute) {
        if (ch->on || ch->env > 0.0) channel_stop(ch);
        return;
    }
    double dt = ch->last_t > 0.0 ? now - ch->last_t : 0.01;
    if (dt <= 0.0 || dt > 0.15) dt = 0.01;
    ch->last_t = now;

    if (mag > ch->max_mag) mag = ch->max_mag;

    /* Rise quickly so a ~100 ms kerb strike is not spent climbing, and fall at
       RELEASE so the channel fades instead of clicking off. */
    double tau = mag > ch->env ? 0.020 : (g_release > 20.0 ? g_release / 1000.0 : 0.120);
    ch->env += ((double)mag - ch->env) * (1.0 - exp(-dt / tau));

    int amp = (int)ch->env;
    if (amp < 120) {
        if (ch->on && ch->id >= 0) {
            struct input_event ev;
            memset(&ev, 0, sizeof ev);
            ev.type = EV_FF;
            ev.code = (uint16_t)ch->id;
            ev.value = 0;
            write(g_fd, &ev, sizeof ev);
            ch->on = 0;
        }
        ch->mag = 0;
        ch->level = 0;
        ch->env = 0.0;
        ch->phase = 0.0;
        ch->last_period = 0;
        return;
    }

    double period = (ch->period > 4 ? ch->period : 5) / 1000.0;
    ch->phase += 2.0 * M_PI * dt / period;
    while (ch->phase >= 2.0 * M_PI) ch->phase -= 2.0 * M_PI;
    int level = (int)((double)amp * sin(ch->phase));

    /* Quantize before the "unchanged" test: the glide moves a little on every
       tick and would otherwise write an effect update on every tick. 128 steps
       is 0.4% of full scale, far below what the rim resolves. */
    level = (level / 128) * 128;
    if (ch->on && ch->id >= 0 && level == ch->level) return;

    struct ff_effect e;
    memset(&e, 0, sizeof e);
    e.type = FF_CONSTANT;
    e.id = (int16_t)ch->id;
    e.direction = 0x4000;
    e.u.constant.level = (int16_t)level;
    e.replay.length = 0;
    e.replay.delay = 0;
    if (ioctl(g_fd, EVIOCSFF, &e) < 0) {
        fprintf(stderr, "auto: %s upload failed: %s\n", ch->tag, strerror(errno));
        ch->id = -1;
        ch->on = 0;
        ch->last_period = 0;
        return;
    }
    ch->id = e.id;
    /* Start once and leave it playing: the auto-center already proves a constant
       re-written at 100 Hz is rendered without re-arming it. */
    if (!ch->on && ff_start(ch->id) == 0) {
        fprintf(stderr, "%s start id=%d mag=%d period=%d\n",
                ch->tag, ch->id, mag, ch->period);
        ch->on = 1;
    }
    ch->mag = amp;
    ch->level = level;
    ch->last_period = ch->period;
}

static void scrape_apply(int mag) {
    g_scrape_ch.period = g_slip_period;
    periodic_apply(&g_scrape_ch, mag);
}

static void spin_apply(int mag) {
    g_spin_ch.period = g_spin_period;
    periodic_apply(&g_spin_ch, mag);
}

static void traction_apply(int mag, int sign) {
    double now = now_s();
    if (g_impact_mute || !g_textures) {
        if (g_traction_on) {
            struct input_event ev;
            memset(&ev, 0, sizeof ev);
            ev.type = EV_FF;
            ev.code = (uint16_t)g_traction_id;
            ev.value = 0;
            write(g_fd, &ev, sizeof ev);
            g_traction_on = 0;
        }
        g_traction_mag = 0;
        g_traction_env = 0.0;
        return;
    }
    double dt = g_traction_t > 0.0 ? now - g_traction_t : 0.01;
    if (dt <= 0.0 || dt > 0.15) dt = 0.01;
    g_traction_t = now;
    if (mag > 14000) mag = 14000;
    /* This channel is a directional pull, not a texture: stepping it on at a
       slip threshold lands the whole pull in one tick. Ease it in and out so
       grip loss adds force gradually instead of shoving the rim sideways. */
    double tau = mag > g_traction_env ? 0.030 : 0.120;
    g_traction_env += ((double)mag - g_traction_env) * (1.0 - exp(-dt / tau));
    mag = (int)g_traction_env;
    if (mag < 120) {
        if (g_traction_on && g_traction_id >= 0) {
            struct input_event ev;
            memset(&ev, 0, sizeof ev);
            ev.type = EV_FF;
            ev.code = (uint16_t)g_traction_id;
            ev.value = 0;
            write(g_fd, &ev, sizeof ev);
            g_traction_on = 0;
        }
        g_traction_mag = 0;
        g_traction_env = 0.0;
        return;
    }
    if (g_traction_on && g_traction_id >= 0 && mag == g_traction_mag &&
        sign == g_traction_sign)
        return;

    struct ff_effect e;
    memset(&e, 0, sizeof e);
    e.type = FF_CONSTANT;
    e.id = (int16_t)g_traction_id;
    e.direction = sign >= 0 ? 0x4000 : 0xC000;
    e.u.constant.level = (int16_t)mag;
    e.replay.length = 0;
    e.replay.delay = 0;
    if (ioctl(g_fd, EVIOCSFF, &e) < 0) {
        fprintf(stderr, "auto: traction upload failed: %s\n", strerror(errno));
        g_traction_id = -1;
        g_traction_on = 0;
        return;
    }
    g_traction_id = e.id;
    if (ff_start(g_traction_id) == 0) {
        if (!g_traction_on)
            fprintf(stderr, "TRACTION start id=%d mag=%d sign=%d\n",
                    g_traction_id, mag, sign);
        g_traction_on = 1;
    }
    g_traction_mag = mag;
    g_traction_sign = sign;
}

/* Software auto-center.
 *
 * hid-lg4ff advertises FF_SPRING/FF_DAMPER but routes effects through
 * ff-memless, which only renders FF_CONSTANT/FF_PERIODIC/FF_RAMP. Condition
 * effects upload and "start" happily and then do nothing at all, which is why
 * the spring-style auto-center never moved the wheel. A constant force that we
 * re-upload from the current steering position is rendered by the wheel, so it
 * is the default. */
/* Is LMU running? Checked at most once a second: the control loop runs at
   100 Hz and a /proc scan on every tick is a stutter, not a diagnostic.

   Auto-center used to be gated on a fresh telemetry sample alone, and one
   missed read started a 250 ms fade-out. Anything that interrupts the shared
   memory for a moment - track load, a plugin reload, the game pausing, a
   mapping that has not been replaced yet - therefore took the centring force
   away while the game's own torque kept arriving through the proxy: full FFB,
   no auto-center. While the game process is there the force stays on; the
   fade keeps its original job, which is the wheel being left alone after LMU
   has closed. */
static int game_present(void) {
    DIR *d = opendir("/proc");
    if (!d) return 0;
    struct dirent *de;
    int found = 0;
    while (!found && (de = readdir(d))) {
        const char *name = de->d_name;
        if (!name[0] || strspn(name, "0123456789") != strlen(name)) continue;
        int pid = atoi(name);
        if (pid <= 0) continue;
        char path[64];
        snprintf(path, sizeof path, "/proc/%d/comm", pid);
        int cf = open(path, O_RDONLY | O_CLOEXEC);
        if (cf < 0) continue;
        char comm[64] = { 0 };
        ssize_t n = read(cf, comm, sizeof comm - 1);
        close(cf);
        if (n > 0 && (strncmp(comm, "Le Mans Ultimat", 15) == 0 ||
                      strncmp(comm, "PluginsAdapter", 14) == 0))
            found = 1;
    }
    closedir(d);
    return found;
}

static void update_constant(double ac, double damp, int live) {
    if (g_const_id < 0) return;
    /* Ask the kernel for the steering position instead of trusting the last
       ABS_X event: while the telemetry scan is slow (LMU booting, menus) this
       loop is starved, the evdev queue overflows, and the newest value we
       managed to read can be the stale end stop the wheel reported while it
       calibrated itself. Auto-center then pulls against that stop and holds
       the wheel there. One ioctl per tick is always current. */
    get_abs_x();
    double half = (g_abs_max - g_abs_min) / 2.0;
    if (half <= 0) return;
    double pos = ((double)g_abs_x - (g_abs_min + half)) / half;
    if (pos > 1) pos = 1;
    if (pos < -1) pos = -1;

    double now = now_s();
    double dt = now - g_prev_pos_t;
    /* No game, no force.

       This used to run unconditionally, so with LMU closed and the telemetry
       stale the sidecar kept rewriting a saturated constant from whatever the
       axis happened to read. A rim left near one end reads |pos| ~ 0.85, well
       past the 0.75 where the curve clips, so the wheel was pushed hard one
       way and felt free the other: turning away from that phantom centre
       fought the force, turning toward it was assisted. Every other channel
       goes quiet when telemetry stops; the auto-center now does too, fading
       out over 250 ms so losing the game is not a step in the rim. */
    double fdt = (dt > 0.0 && dt < 0.4) ? dt : 0.01;
    if (live) {
        g_ac_fade += fdt / 0.25;
        if (g_ac_fade > 1.0) g_ac_fade = 1.0;
    } else {
        g_ac_fade -= fdt / 0.25;
        if (g_ac_fade < 0.0) g_ac_fade = 0.0;
    }
    double vel = 0.0;
    if (dt > 0.002 && dt < 0.4) vel = (pos - g_prev_pos) / dt;
    g_prev_pos = pos;
    g_prev_pos_t = now;

    /* The restoring force must fade out towards the middle. A constant floor
       near center makes the wheel accelerate through it and then get thrown
       back the other way, which is the overspin / direction flip. */
    const double idle = 0.008;   /* nothing inside ~3.5 degrees */
    double apos = fabs(pos);
    double torque = 0.0;         /* + pushes toward positive steering */

    /* Rim friction does not shrink with the Auto-center slider, so a purely
       proportional force parks the wheel well away from center once the slider
       is turned down. Build a fixed helper force while the wheel is standing
       still, and drop it again the moment the wheel moves: that keeps the
       centering reliable without stiffening the wheel while driving. */
    if (apos > idle && apos < 0.05 && fabs(vel) < 0.30) {
        g_boost += 2.0 * dt;
        if (g_boost > 2.5) g_boost = 2.5;
    } else {
        g_boost -= 6.0 * dt;
        if (g_boost < 1.0) g_boost = 1.0;
    }

    /* How much of the slider is applied follows the grip.
     *
     * Auto-center is the one cue that must never be missing: the rim's own
     * centring comes from the game's aligning torque, and that is exactly what
     * collapses with grip - past the limit, on cold tyres, over a crest - so
     * the wheel goes light precisely when a reference under the hands matters
     * most. The weaker the grip, the more of the Auto-center slider is used:
     * full grip is the slider itself, a fully lost tyre gets 1.75x of it. It is
     * capped at a full-scale slider so it cannot saturate the motor and fight
     * the counter-steer, and a slider at zero stays off. */
    double ac_grip = ac * (1.0 + 0.75 * g_grip_loss);
    if (ac_grip > 1.0) ac_grip = 1.0;

    if (apos > idle) {
        double a = (apos - idle) / (0.75 - idle);
        if (a > 1.0) a = 1.0;
        double mag = ac_grip * pow(a, 0.4);
        double limit = 0.45 * ac_grip;
        if (limit < mag) limit = mag;
        mag *= g_boost;
        if (mag > limit) mag = limit;
        /* Rim friction is a constant, not proportional to how far off-centre
           the wheel is: below breakaway the restoring force does nothing, so
           the wheel stalled wherever it was released instead of returning.
           A floor keeps it creeping home from any angle, and the idle band
           above stops it once it gets there. The floor scales with the slider:
           a fixed 0.12 made every setting at or below 0.12 produce exactly the
           same force, so the bottom of the Auto-center range was dead. At 1.00
           this is still exactly the old floor; at 0 there is no force. */
        double floor_mag = 0.12 * ac_grip;
        if (mag < floor_mag) mag = floor_mag;
        torque = (pos > 0.0 ? -1.0 : 1.0) * mag;
    }
    /* Aligning weight that survives grip loss (see the telemetry block).
     *
     * Only while the wheel is actually turned: on a straight LMU's torque is
     * legitimately near zero, so nothing is missing and nothing is added. */
    /* Speed factor shared by every synthetic term: none of this belongs at a
       crawl, and it is at full authority by about 90 km/h.
     *
     * Above 120 km/h it tapers back down. The proxy already lifts the game's
     * own torque there (speed_gain reaches 1.4), so adding the full synthetic
     * share on top of that doubled the force exactly where a fast corner is
     * loaded: slow corners came out right and fast ones were over-driven. */
    double sf = g_telem_speed / 25.0;
    if (sf > 1.0) sf = 1.0;
    if (g_telem_speed > 33.0) {
        double taper = (g_telem_speed - 33.0) / 30.0;
        if (taper > 0.40) taper = 0.40;
        sf *= 1.0 - taper;
    }
    if (sf < 0.0) sf = 0.0;
    double lock = (apos - 0.03) / 0.12;
    if (lock < 0.0) lock = 0.0;
    if (lock > 1.0) lock = 1.0;
    g_loss_lock = lock;
    double loss = g_grip_loss * lock;
    g_tyre_out = 0;
    if (g_tyre_weight > 0.0 && g_grip_loss > 0.0) {
        double lf = (apos - idle) / (0.75 - idle);
        if (lf < 0.0) lf = 0.0;
        if (lf > 1.0) lf = 1.0;
        double side = pos > 0.0 ? -1.0 : 1.0;

        /* How much weight to put back, sized from this car's own numbers.
         *
         * A fixed constant cannot be enough for every car: what the rim should
         * still feel is a share of the torque it was making a moment ago, so
         * scale on the cornering peak the game reported. The overturning
         * moment that torque stood for also grows with speed, so a slow corner
         * gets a light hand and a fast one gets real weight.
         *
         * The earlier 0.30 * TYRE_WEIGHT ceiling topped out at 15% of scale,
         * against the ~100% LMU sends in normal grip: a drop of that size is
         * simply the rim going dead, which is the reported complaint. */
        double haven = 0.55 + 0.45 * (g_shaft_peak > 20.0 ? 1.0 : g_shaft_peak / 20.0);
        double weight = g_tyre_weight * loss * haven * sf * (0.45 + 0.35 * lf);
        torque += side * weight;

        /* The part of the aligning-torque curve LMU stops sending past the
           peak. Beyond TYRE_KNEE the tyre cannot use any more angle, and a real
           rim grows heavier there instead of lighter: resistance has to build
           with every further degree, which is the cue that tells the player to
           stop winding lock on. Without it the wheel goes light exactly when
           the player should be holding still, they add lock the tyre cannot
           use, and that same lock is what snaps the car when grip returns. */
        if (apos > g_tyre_knee) {
            double over = (apos - g_tyre_knee) / (0.95 - g_tyre_knee);
            if (over > 1.0) over = 1.0;
            torque += side * g_tyre_weight * loss * haven * 0.55 * over;
        }

        /* Directional damping: winding lock on gets harder, unwinding stays
           free. Braking both directions would slow the counter-steer that gets
           the car back, so only motion away from centre is loaded. Capped so a
           fast flick firms up instead of saturating the motor. */
        if (pos * vel > 0.0) {
            double resist = g_tyre_weight * loss * haven * 1.8 * vel;
            if (resist > 0.30) resist = 0.30;
            if (resist < -0.30) resist = -0.30;
            torque -= resist;
        }
        g_tyre_out = (int)(weight * 32000.0 * g_ac_fade);

        /* Column friction, and the reason a chicane was still dead.
         *
         * Every term above is a centering force, so all of them are necessarily
         * zero at the instant the wheel passes through centre - which is most
         * of an s-curve or a chicane. A real steering column always resists
         * being turned, and on Windows the wheel driver's own damper supplies
         * that even with no game torque at all; our bridge switched the
         * hardware centering off, so nothing was left in that window.
         *
         * tanh keeps it from chattering as the wheel settles (a bare sign flip
         * at zero velocity would buzz), which is what lets it be present under
         * normal driving without stiffening anything: a still wheel gets
         * nothing. It opposes motion in both directions, so it cannot steer the
         * car and cannot bias the rim to one side. Uses the ungated grip loss on
         * purpose - gating it on lock would reopen the centre dead spot - and
         * the recent cornering peak, so a chicane keeps it while a straight,
         * where nothing is missing, fades it away. Without that last gate the
         * rim would carry friction through every lane correction at speed, which
         * is the heaviness the Damper slider is normally turned down to avoid. */
        double live = g_shaft_peak / 12.0;
        if (live > 1.0) live = 1.0;
        if (live < 0.0) live = 0.0;
        double fric = g_tyre_weight * g_grip_loss * haven * live * 0.40 * sf;
        if (fric > 0.20) fric = 0.20;
        torque -= fric * tanh(vel / 0.06);
    }
    /* Column, always.
     *
     * A lane change at speed asks for a few hundred counts of game torque - the
     * rim is working, but LMU's number sits under the wheel's nose, so the
     * manoeuvre that should feel loaded reported as dead. The grip-loss terms
     * cannot cover it: nothing has been lost, so there is nothing to replace.
     *
     * On Windows the wheel driver's damper is simply present the whole time and
     * supplies this. Same thing here, in software: proportional to how fast the
     * rim is being turned, so it is substance rather than a pull, it scales
     * with speed, and a stationary wheel gets nothing at all. */
    if (g_tyre_weight > 0.0)
        torque -= g_tyre_weight * 0.20 * sf * tanh(vel / 0.10);
    /* Always brake the motion the auto-center caused, even with the damper
       slider at zero; the slider adds on top. */
    torque -= (0.25 + damp * 1.5) * vel * 0.9;
    if (torque > 1.0) torque = 1.0;
    if (torque < -1.0) torque = -1.0;

    double ramp = (now - g_ac_start) / 0.4;
    if (ramp < 0.0) ramp = 0.0;
    if (ramp > 1.0) ramp = 1.0;

    int base = (int)(torque * ramp * g_ac_fade * g_ac_sign * 32000.0);
    /* Slew the base level so a direction change is a push, not a step. The
       collision shove below is added after this, otherwise the slew limit
       (60000/s) would spend the whole 180 ms pulse climbing and the hit would
       never reach its level. */
    double step = 60000.0 * (dt > 0.0 ? dt : 0.01);
    if (step < 1.0) step = 1.0;
    if (base > g_ac_base + (int)step) base = g_ac_base + (int)step;
    if (base < g_ac_base - (int)step) base = g_ac_base - (int)step;
    g_ac_base = base;

    /* The crash jolt rides on the same effect: 15 ms attack, then a linear
       fall to the end of IMPACT_MS. */
    int level = base;
    if (now < g_impact_end) {
        double len = g_impact_end - g_impact_start;
        double t = now - g_impact_start;
        double shape;
        if (t < 0.015) {
            shape = t / 0.015;
        } else {
            double decay = len - 0.015;
            if (decay < 0.001) decay = len;
            shape = (g_impact_end - now) / decay;
        }
        if (shape > 1.0) shape = 1.0;
        if (shape > 0.0) level += g_impact_sign * (int)(g_impact_peak * shape);
    }
    if (level > 32767) level = 32767;
    if (level < -32767) level = -32767;
    if (g_const_playing && level == g_ac_level) return;

    struct ff_effect e;
    memset(&e, 0, sizeof e);
    e.type = FF_CONSTANT;
    e.id = (int16_t)g_const_id;
    e.direction = 0x4000;
    e.u.constant.level = (int16_t)level;
    e.replay.length = 0;
    if (ioctl(g_fd, EVIOCSFF, &e) < 0) return;
    if (!g_const_playing) {
        if (ff_start(g_const_id) < 0) return;
        g_const_playing = 1;
    }
    g_ac_level = level;
}

static void clamp_range(double *v, double lo, double hi) {
    if (*v < lo) *v = lo;
    if (*v > hi) *v = hi;
}

/* Re-read spike/torque-tune.conf. The GUI sends SIGHUP after saving, so every
   channel can be retuned while the car is moving instead of after a bridge
   restart. */
static void apply_tune(void) {
    if (torque_tune_load() < 0) return;

    g_invert = torque_tune("INVERT", g_invert ? 1.0 : 0.0) >= 0.5;
    /* g_ac_sign stays at its hardware value: retuning the game's direction must
       not turn the auto-center into a force that pushes away from the middle. */
    g_autocenter = torque_tune("AUTOCENTER", g_autocenter);
    g_damper = torque_tune("DAMPER", g_damper);
    g_gain = torque_tune("GAIN", g_gain);
    g_traction_scale = torque_tune("TRACTION", g_traction_scale);
    g_tyre_weight = torque_tune("TYRE_WEIGHT", g_tyre_weight);
    g_tyre_knee = torque_tune("TYRE_KNEE", g_tyre_knee);
    g_tyre_rel = torque_tune("TYRE_RELEASE", g_tyre_rel * 1000.0) / 1000.0;

    g_kerb = torque_tune("KERB", g_kerb);
    g_kerb_thresh = torque_tune("KERB_THRESH", g_kerb_thresh);
    g_kerb_span = torque_tune("KERB_SPAN", g_kerb_span);
    g_kerb_period = (int)torque_tune("KERB_FREQ", g_kerb_period);
    g_kerb_speed = torque_tune("KERB_SPEED", g_kerb_speed);
    g_kerb_floor = torque_tune("KERB_FLOOR", g_kerb_floor);
    g_kerb_base = torque_tune("KERB_BASE", g_kerb_base);
    g_kerb_amp = torque_tune("KERB_AMP", g_kerb_amp);
    g_surface = torque_tune("SURFACE", g_surface);
    g_grass = torque_tune("GRASS", g_grass);
    g_gravel = torque_tune("GRAVEL", g_gravel);
    g_surface_period = (int)torque_tune("SURFACE_FREQ", g_surface_period);
    g_release = torque_tune("RELEASE", g_release);

    g_impact = torque_tune("IMPACT", g_impact);
    g_impact_thresh = torque_tune("IMPACT_THRESH", g_impact_thresh);
    g_impact_drop = torque_tune("IMPACT_DROP", g_impact_drop);
    g_impact_len = (int)torque_tune("IMPACT_MS", g_impact_len);
    g_impact_cool = torque_tune("IMPACT_COOL", g_impact_cool * 1000.0) / 1000.0;

    g_slip = torque_tune("SLIP", g_slip);
    g_slip_thresh = torque_tune("SLIP_THRESH", g_slip_thresh);
    g_slip_span = torque_tune("SLIP_SPAN", g_slip_span);
    g_slip_period = (int)torque_tune("SLIP_FREQ", g_slip_period);

    g_spin = torque_tune("SPIN", g_spin);
    g_spin_thresh = torque_tune("SPIN_THRESH", g_spin_thresh);
    g_spin_period = (int)torque_tune("SPIN_FREQ", g_spin_period);

    /* Same limits as the startup path so a bad file cannot invert, saturate or
       stall the wheel. */
    clamp_range(&g_autocenter, 0.0, 1.0);
    clamp_range(&g_damper, 0.0, 1.0);
    clamp_range(&g_gain, 0.0, 1.0);
    clamp_range(&g_traction_scale, 0.0, 1.5);
    clamp_range(&g_tyre_weight, 0.0, 1.5);
    /* 0.94, not 0.95: the over-lock term divides by (0.95 - knee). */
    clamp_range(&g_tyre_knee, 0.05, 0.94);
    clamp_range(&g_tyre_rel, 0.05, 2.0);
    clamp_range(&g_kerb, 0.0, 4.0);
    clamp_range(&g_surface, 0.0, 8.0);
    clamp_range(&g_grass, 0.0, 8.0);
    clamp_range(&g_gravel, 0.0, 8.0);
    clamp_range(&g_kerb_floor, 0.0, 1.0);
    clamp_range(&g_kerb_base, 0.0, 30000.0);
    clamp_range(&g_kerb_amp, 0.0, 30000.0);
    clamp_range(&g_release, 0.0, 2000.0);
    clamp_range(&g_impact, 0.0, 3.0);
    clamp_range(&g_slip, 0.0, 3.0);
    clamp_range(&g_spin, 0.0, 3.0);
    if (g_kerb_period < 5) g_kerb_period = 5;
    if (g_surface_period < 5) g_surface_period = 5;
    if (g_slip_period < 5) g_slip_period = 5;
    if (g_spin_period < 5) g_spin_period = 5;
    if (g_impact_len < 20) g_impact_len = 20;
    if (g_impact_len > 2000) g_impact_len = 2000;
    if (g_impact_cool < 0.05) g_impact_cool = 0.05;
}

int main(void) {
    signal(SIGINT, on_signal);
    signal(SIGTERM, on_signal);
    signal(SIGHUP, on_hup);

    /* The node comes from the launcher, which got it from the wheel probe, so
       no wheel is compiled into this binary. */
    const char *dev = getenv("TORQUE_AUTO_EVENT");
    const char *dev_path = (dev && *dev) ? dev : "/dev/input/event3";
    g_fd = open(dev_path, O_RDWR | O_NONBLOCK | O_CLOEXEC);
    if (g_fd < 0) {
        fprintf(stderr, "auto: open %s: %s\n", dev_path, strerror(errno));
        return 1;
    }
    if (get_abs_x() < 0) {
        fprintf(stderr, "auto: no ABS_X: %s\n", strerror(errno));
        return 1;
    }

    unsigned char ff[FF_BITS_LEN];
    memset(ff, 0, sizeof ff);
    if (ioctl(g_fd, EVIOCGBIT(EV_FF, sizeof ff), ff) < 0) {
        fprintf(stderr, "auto: FF caps: %s\n", strerror(errno));
        return 1;
    }

    const char *e = getenv("TORQUE_AUTOCENTER");
    if (e && *e) g_autocenter = atof(e);
    e = getenv("TORQUE_DAMPER");
    if (e && *e) g_damper = atof(e);
    e = getenv("TORQUE_GAIN");
    if (e && *e) g_gain = atof(e);
    if (g_gain < 0) g_gain = 0;
    if (g_gain > 1) g_gain = 1;
    e = getenv("TORQUE_TRACTION");
    if (e && *e) g_traction_scale = atof(e);
    if (g_traction_scale < 0) g_traction_scale = 0;
    if (g_traction_scale > 1.5) g_traction_scale = 1.5;
    g_tyre_weight = env_num("TORQUE_TYRE_WEIGHT", g_tyre_weight);
    if (g_tyre_weight < 0) g_tyre_weight = 0;
    if (g_tyre_weight > 1.5) g_tyre_weight = 1.5;
    g_tyre_knee = env_num("TORQUE_TYRE_KNEE", g_tyre_knee);
    if (g_tyre_knee < 0.05) g_tyre_knee = 0.05;
    if (g_tyre_knee > 0.94) g_tyre_knee = 0.94;
    g_tyre_rel = env_num("TORQUE_TYRE_RELEASE", g_tyre_rel * 1000.0) / 1000.0;
    if (g_tyre_rel < 0.05) g_tyre_rel = 0.05;
    if (g_tyre_rel > 2.0) g_tyre_rel = 2.0;

    g_kerb = env_num("TORQUE_KERB", g_kerb);
    g_kerb_thresh = env_num("TORQUE_KERB_THRESH", g_kerb_thresh);
    g_kerb_span = env_num("TORQUE_KERB_SPAN", g_kerb_span);
    g_kerb_period = (int)env_num("TORQUE_KERB_FREQ", g_kerb_period);
    g_kerb_speed = env_num("TORQUE_KERB_SPEED", g_kerb_speed);
    g_surface = env_num("TORQUE_SURFACE", g_surface);
    if (g_surface < 0) g_surface = 0;
    g_impact = env_num("TORQUE_IMPACT", g_impact);
    g_impact_thresh = env_num("TORQUE_IMPACT_THRESH", g_impact_thresh);
    g_impact_drop = env_num("TORQUE_IMPACT_DROP", g_impact_drop);
    g_impact_len = (int)env_num("TORQUE_IMPACT_MS", g_impact_len);
    g_impact_cool = env_num("TORQUE_IMPACT_COOL", 500.0) / 1000.0;
    g_slip = env_num("TORQUE_SLIP", g_slip);
    g_slip_thresh = env_num("TORQUE_SLIP_THRESH", g_slip_thresh);
    g_slip_span = env_num("TORQUE_SLIP_SPAN", g_slip_span);
    g_slip_period = (int)env_num("TORQUE_SLIP_FREQ", g_slip_period);
    g_spin = env_num("TORQUE_SPIN", g_spin);
    g_spin_thresh = env_num("TORQUE_SPIN_THRESH", g_spin_thresh);
    g_spin_period = (int)env_num("TORQUE_SPIN_FREQ", g_spin_period);
    if (g_kerb < 0) g_kerb = 0;
    if (g_slip < 0) g_slip = 0;
    if (g_spin < 0) g_spin = 0;
    if (g_impact < 0) g_impact = 0;
    if (g_kerb_period < 5) g_kerb_period = 5;
    if (g_slip_period < 5) g_slip_period = 5;
    if (g_spin_period < 5) g_spin_period = 5;
    if (g_impact_len < 20) g_impact_len = 20;
    if (g_impact_len > 2000) g_impact_len = 2000;
    if (g_impact_cool < 0.05) g_impact_cool = 0.05;
    e = getenv("TORQUE_INVERT");
    if (e && *e) g_invert = atoi(e) != 0;
    e = getenv("TORQUE_TEXTURES");
    if (e && *e) g_textures = atoi(e) != 0;
    e = getenv("TORQUE_HARDWARE_AUTOCENTER");
    if (e && *e) g_hw_autocenter = atoi(e) != 0;
    /* The restoring force follows the hardware, and which way that is depends
       on the wheel, so the profile carries the sign. */
    e = getenv("TORQUE_AC_SIGN");
    if (e && *e) g_ac_sign = atof(e) < 0.0 ? -1 : 1;
    e = getenv("TORQUE_GAIN_OWNER");
    g_gain_owned_by_driver = e && !strcmp(e, "driver");
    /* The file wins over the environment, so the GUI can retune a running
       sidecar through SIGHUP. */
    apply_tune();
    if (g_autocenter < 0) g_autocenter = 0;
    if (g_autocenter > 1) g_autocenter = 1;
    if (g_damper < 0) g_damper = 0;
    if (g_damper > 1) g_damper = 1;

    /* constant (default) | spring | both. Spring only exists for wheels whose
       driver actually implements condition effects. */
    const char *mode = getenv("TORQUE_AUTOCENTER_MODE");
    if (!mode || !*mode) mode = "constant";
    /* off: no software centering at all. That is what a wheel whose driver
       implements spring/damper itself, or whose hardware centering is wanted,
       needs. */
    int mode_off = !strcmp(mode, "off") || !strcmp(mode, "none");
    int want_spring = !mode_off &&
                      (!strcmp(mode, "spring") || !strcmp(mode, "both"));
    int want_const = !mode_off &&
                     (!want_spring || !strcmp(mode, "both"));

    disable_hardware_autocenter();
    set_gain(g_gain);
    g_last_autocenter = now_s();

    if (want_spring) {
        if (bit_set(ff, FF_SPRING)) {
            if (make_spring((int)(g_autocenter * 0x7fff)) < 0) want_const = 1;
        } else {
            want_const = 1;
        }
    }
    if (want_const && make_constant() < 0) want_const = 0;
    /* A condition damper is inert on ff-memless drivers; when the constant
       auto-center is active its damping term is folded in instead. */
    if (want_spring && g_damper > 0.0 && bit_set(ff, FF_DAMPER))
        make_damper((int)(g_damper * 0x7fff));
    g_ac_start = now_s();
    g_prev_pos_t = g_ac_start;

    FILE *pf = fopen("/tmp/torque-sidecar.pid", "w");
    if (pf) { fprintf(pf, "%d\n", getpid()); fclose(pf); }

    fprintf(stderr,
            "auto: running on %s (ABS_X %d..%d at %d) autocenter=%.2f mode=%s damper=%.2f gain=%.2f traction=%.2f spring=%d const=%d invert=%d textures=%d\n",
            dev_path, g_abs_min, g_abs_max, g_abs_x, g_autocenter, mode,
            g_damper, g_gain,
            g_traction_scale, g_spring_id, g_const_id, g_invert, g_textures);    g_last_update = now_s();
    g_last_log = now_s();

    struct pollfd pfd = { g_fd, POLLIN, 0 };
    while (!g_stop) {
        if (g_reload) {
            g_reload = 0;
            apply_tune();
            fprintf(stderr,
                    "auto: reloaded invert=%d kerb=%.2f surface=%.2f grass=%.2f"
                    " gravel=%.2f release=%.0fms\n",
                    g_invert, g_kerb, g_surface, g_grass, g_gravel, g_release);
        }
        /* 5 ms rather than 10: the texture channels are generated here, and
           a 14 Hz sine needs more than five samples per cycle to stay smooth
           instead of reading as a sawtooth. */
        int r = poll(&pfd, 1, 5);
        if (r < 0 && errno != EINTR) break;
        if (r > 0 && (pfd.revents & POLLIN)) {
            struct input_event evs[32];
            ssize_t n;
            while ((n = read(g_fd, evs, sizeof evs)) > 0) {
                size_t count = (size_t)n / sizeof evs[0];
                for (size_t i = 0; i < count; i++) {
                    if (evs[i].type == EV_ABS && evs[i].code == ABS_X)
                        g_abs_x = evs[i].value;
                    g_events++;
                }
            }
        }

        double now = now_s();
        g_impact_mute = now < g_impact_end;
        struct lmu_telem_sample s;
        if (lmu_telemetry_read(&s)) {
            g_telem_valid = 1;
            g_telem_speed = s.speed;
            g_telem_mag = sqrt(s.ax * s.ax + s.ay * s.ay + s.az * s.az);
            /* How much of the game's aligning torque has gone missing, and how
               fast it is allowed to come back.

               LMU derives steering feel from tyre self-aligning torque, so the
               moment the fronts stop generating grip - cold tyres, a crest or
               a weight transfer, or simply past the limit - mSteeringShaftTorque
               collapses and the rim goes soft instead of weighty. That is the
               wood-and-rubber feel: a real rim still pushes back because the
               tyre is still carrying load and the contact patch still resists.

               "Missing" is measured against the torque this corner itself has
               been making, never a fixed number of Nm. A fixed floor counted an
               honest 3 Nm at 40 km/h as loss, so the helper was adding weight
               in corners where the tyre was gripping perfectly well - and
               because that weight is a centering force, it also cancelled part
               of the game's own torque whenever that torque had begun to push
               the other way. Below 60% of the cornering peak is the line: above
               it the tyre is still doing the work it was doing a moment ago and
               nothing is added.

               Rise fast, because the player needs the weight the instant the
               tyre lets go, and fall on TYRE_RELEASE, because that same weight
               vanishing in one tick while the game's torque returns is what
               makes the rim snatch at the moment grip comes back. */
            double shaft_abs = fabs(s.shaft);
            double gl_dt = now - g_grip_loss_t;
            if (g_grip_loss_t <= 0.0 || gl_dt <= 0.0 || gl_dt > 0.2) gl_dt = 0.01;
            g_grip_loss_t = now;
            /* The reference is short-lived on purpose. A couple of seconds of
               memory kept calling grip loss on the exit of every corner, long
               after the wheel had been unwound and the tyre was working again,
               which is the other half of "the force does not come back on
               time". A steady corner tracks its own torque, so it never reads
               as loss no matter how low the number is. */
            if (s.speed > 8.0 && shaft_abs > g_shaft_peak) {
                /* Rise over ~40 ms, not instantly. A kerb or a bump in a fast
                   corner spikes the torque for a physics tick or two, and an
                   instant peak let that spike set the reference for the next
                   0.8 s - which put the loss line high enough that an ordinary
                   loaded corner read as a collapse, and turned the replacement
                   on in a corner that was gripping. */
                g_shaft_peak += (shaft_abs - g_shaft_peak) *
                                (1.0 - exp(-gl_dt / 0.04));
            } else {
                g_shaft_peak -= g_shaft_peak * (1.0 - exp(-gl_dt / 0.8));
            }
            double evidence = 0.0;
            if (s.speed > 8.0 && g_shaft_peak > 2.0) {
                double ref = 0.6 * g_shaft_peak;
                if (ref < 1.5) ref = 1.5;
                evidence = 1.0 - shaft_abs / ref;
                if (evidence < 0.0) evidence = 0.0;
                if (evidence > 1.0) evidence = 1.0;
            }
            double gl_tau = evidence > g_grip_loss ? 0.06 : g_tyre_rel;
            g_grip_loss += (evidence - g_grip_loss) * (1.0 - exp(-gl_dt / gl_tau));
            if (g_grip_loss < 0.0) g_grip_loss = 0.0;
            if (g_grip_loss > 1.0) g_grip_loss = 1.0;
            double drop = g_prev_speed >= 0.0 ? g_prev_speed - s.speed : 0.0;
            /* Heavy braking on its own clears IMPACT_THRESH once the cornering
               load is added, so the wheel got a 180 ms shove on every big stop.
               A collision jars the car off the braking axis; a frontal impact
               still arrives through the speed-drop test below. */
            int jarred = fabs(s.ax) > 4.0 || fabs(s.ay) > 4.0;
            if (g_impact > 0.0 && s.speed > 3.0 &&
                now - g_last_collision > g_impact_cool &&
                ((g_telem_mag > g_impact_thresh && jarred) ||
                 drop > g_impact_drop)) {
                int sign = s.ax >= 0.0 ? 1 : -1;
                if (fabs(s.ax) < 0.5) sign = s.ay >= 0.0 ? 1 : -1;
                int level = 6000 + (int)((g_telem_mag - 20.0) * 180.0)
                          + (int)(drop > 0.0 ? drop * 700.0 : 0.0);
                if (level < 6000) level = 6000;
                if (level > 20000) level = 20000;
                level = (int)(level * g_impact);
                trigger_collision(level, sign);
                g_last_collision = now;
                fprintf(stderr, "IMPACT speed=%.1fkm/h mag=%.1f drop=%.2f level=%d\n",
                        s.speed * 3.6, g_telem_mag, drop, level);
            }
            /* A slide shows up on whichever axle has let go, and in this car
               that is usually the rear. Reading only the front pair meant a
               power slide produced nothing at all: over three minutes of
               driving the rear |lateral slip| peaked at 13.4 while the front
               pair never crossed the 1.32 latch. Take the worst wheel. */
            double slip = s.front_lat > s.lat ? s.front_lat : s.lat;
            double side = fabs(s.ax);
            double shaft = fabs(s.shaft);
            double amount = 0.0;
            if (s.speed > 3.0) {
                double span = g_slip_span > 0.1 ? g_slip_span : 5.0;
                amount = (slip - g_slip_thresh) / span;
                /* Lateral accel and steering torque are a second opinion, not
                   the trigger. The old 22 m/s^2 and 25 Nm gates sat above
                   anything the car produces while sliding (peak |shaft|
                   25.1 Nm, peak body accel 12.7 m/s^2), so they never added a
                   single bit of evidence. */
                /* Only near the limit. These gates used to sit at 8 m/s^2 and
                   12 Nm, which ordinary cornering clears, so every turn
                   raised the slide texture to a level it then held.
                   Cornering at ~10-12 m/s^2 and ~15-20 Nm is now silent; the
                   worst of the car was ~12.7 m/s^2 and ~25 Nm, so these only
                   join in once the car is genuinely out of shape. */
                double a = (side - 11.0) / 6.0;
                if (a > 0.5) a = 0.5;
                if (a > amount) amount = a;
                /* Steering torque is not evidence of a slide: this car sits at
                   20-25 Nm through any corner, so it kept the slide texture
                   running through ordinary cornering. Only near-limit lateral
                   load sharpens a slide that the slip already found. */
            }
            if (amount < 0.0) amount = 0.0;
            if (amount > 1.0) amount = 1.0;
            /* Understeer has to be felt, not heard as silence.
             *
             * When the front is past the limit but the car is not going
             * sideways, the slip above stays at zero - and a rim that goes
             * quiet is the one cue that cannot be read. Grip loss is the only
             * evidence there, so it drives the same slide channel as a rumble:
             * the wheel says the front has let go instead of going dead,
             * scaled like the slide so SLIP tunes both and gated by lock so a
             * straight stays silent. */
            double slide_amount = amount;
            double loss_felt = g_grip_loss * g_loss_lock;
            if (loss_felt > amount) amount = loss_felt;
            /* The rumble stands in for information, it does not add to it.
             *
             * Braking into a fast corner reports a large constant from LMU -
             * the turning pressure - and a full-amplitude rumble on top of it
             * pushed the sum of the wheel's active constants past full scale.
             * What survived at the rim was the clipped texture: it buzzed and
             * the steady force it was riding on disappeared, which is exactly
             * the "only the jumpiness is left" feel. Yield to the torque the
             * game is already sending: while the tyre is loaded the texture
             * stays quiet, and when that torque collapses - the case the rumble
             * exists for - there is nothing to yield to and it comes up loud. */
            double presence = g_shaft_peak > 1.0 ? fabs(s.shaft) / g_shaft_peak : 0.0;
            if (presence > 1.0) presence = 1.0;
            double yield = 1.0 - 0.75 * presence;
            amount *= yield;
            slide_amount *= yield;
            if (!g_scrape_latch && amount > 0.12) g_scrape_latch = 1;
            if (g_scrape_latch && amount < 0.04) g_scrape_latch = 0;
            int smag = g_scrape_latch
                           ? (int)((400 + amount * 9000.0) * g_slip)
                           : 0;
            scrape_apply(smag);
            if (smag && now - g_last_scrape_log > 1.0) {
                fprintf(stderr, "SCRAPE slip=%.1f side=%.1f shaft=%.1f mag=%d\n",
                        slip, side, shaft, smag);
                g_last_scrape_log = now;
            }

            /* Wheelspin is longitudinal slip at the driven wheels. The old
               gate also demanded the body be accelerating downwards
               (-az > 0.5), which is a bump detector, not a grip one: it
               blocked the channel whenever the car was not being pushed down,
               i.e. almost always. Only speed belongs here. */
            double spin = 0.0;
            if (s.speed > 1.0) {
                spin = (s.lon - g_spin_thresh) / 5.0;
            }
            /* The shared-memory wheel slip is stored as an absolute value, so a
               locked wheel under braking produces the same number as a spinning
               one. Every heavy stop therefore held this channel on and turned
               braking into a full-time rumble. Wheelspin only makes sense while
               the car is not decelerating: az is negative when accelerating
               forward, positive when braking (the log prints -az as "fwd"). */
            if (s.az > 0.5) spin = 0.0;
            if (spin < 0.0) spin = 0.0;
            if (spin > 1.0) spin = 1.0;
            if (!g_spin_latch && spin > 0.10) g_spin_latch = 1;
            if (g_spin_latch && spin < 0.03) g_spin_latch = 0;
            int spinmag = g_spin_latch
                              ? (int)((400 + spin * 9000.0) * g_spin)
                              : 0;
            spin_apply(spinmag);
            /* The directional traction pull stays a slip cue. Understeer now
               drives the rumble above, and feeding it here as well would stack
               a steady offset on the added weight and leave the rim with one
               constant direction - the failure this file already fixed once. */
            int tmag = (g_scrape_latch && slide_amount > 0.12)
                           ? (int)((400 + slide_amount * 9000.0) * g_slip)
                           : 0;
            if (spinmag > tmag) tmag = spinmag;
            if (tmag > 0) {
                int tsign = fabs(s.ax) > 1.0 ? (s.ax >= 0.0 ? 1 : -1)
                                             : (s.steer >= 0.0 ? 1 : -1);
                traction_apply((int)(tmag * g_traction_scale), tsign);
            } else {
                traction_apply(0, 1);
            }
            if (spinmag && now - g_last_spin_log > 1.0) {
                fprintf(stderr, "SPIN lon=%.1f fwd=%.1f grip=%.2f mag=%d\n",
                        s.lon, -s.az, s.grip, spinmag);
                g_last_spin_log = now;
            }

            /* Curbs, kerbs and other rough surfaces show up as vertical body
               acceleration at speed, so drive a separate rumble from it. */
            double vert = fabs(s.az);
            double speed_kmh = s.speed * 3.6;
            int moving = speed_kmh > g_kerb_speed;
            /* The telemetry tags the surface per wheel: 5 is a rumble strip,
               2..4 are grass, dirt and gravel. Those must be felt even when the
               body is not bouncing much, so they set a floor on the rumble.
               Only while moving: the tag reads "gravel" in menus and garages. */
            int offtrack = moving && s.surface >= 2 && s.surface <= 4;
            /* LMU reports a rumble strip as surface 6 on this build and 5 on
               others; both must take the kerb floor, otherwise a kerb only
               rumbles when its vertical acceleration clears the threshold. */
            int strip = moving && (s.surface == 5 || s.surface == 6);
            double rough = 0.0;
            if (g_kerb > 0.0 && moving && vert > g_kerb_thresh) {
                double span = g_kerb_span > 0.1 ? g_kerb_span : 18.0;
                rough = (vert - g_kerb_thresh) / span;
                if (rough > 1.0) rough = 1.0;
            }
            /* The strip and the off-track surfaces are separate channels: a
               rumble strip is a fast, tight texture, while grass and gravel are
               slower and heavier, so each gets its own gain, floor and period. */
            double strip_target = 0.0;
            double off_target = 0.0;
            if (moving) {
                if (offtrack) {
                    off_target = 1.0;
                } else if (strip) {
                    strip_target = rough > g_kerb_floor ? rough : g_kerb_floor;
                } else {
                    /* Clean asphalt: no kerb texture at all. VERT is built from
                       az, which on this build is the longitudinal accelerometer
                       (the same axis the wheelspin gate reads as forward
                       acceleration). Braking therefore cleared KERB_THRESH on
                       every stop and drove a full-amplitude 70 ms texture on
                       the normal racing surface, which is the shake felt with
                       the pedal down. Kerb and surface rumble only belong where
                       the telemetry actually tags the surface as rough. */
                    strip_target = 0.0;
                }
            }
            /* Body accel arrives as steps; smoothing keeps a rumble from
               snapping between nothing and full at the latch threshold. */
            if (g_kerb > 0.0) {
                double sm_dt = now - g_sm_t;
                if (g_sm_t <= 0.0 || sm_dt <= 0.0 || sm_dt > 0.25) sm_dt = 0.02;
                g_sm_t = now;
                double tau = g_release / 1000.0;
                double k = tau > 0.0 ? 1.0 - exp(-sm_dt / tau) : 1.0;
                /* A kerb strike lasts ~100 ms at racing speed, so a 120 ms
                   attack spends the whole strike climbing and the strip never
                   reaches the level its sliders ask for. Rise fast, decay at
                   RELEASE: the tail of the kerb is kept, the peak is not. */
                double tau_up = 0.025;
                double k_up = 1.0 - exp(-sm_dt / tau_up);
                g_sm_kerb += (strip_target - g_sm_kerb) *
                             (strip_target > g_sm_kerb ? k_up : k);
                g_sm_off += (off_target - g_sm_off) * k;
            } else {
                g_sm_kerb = 0.0;
                g_sm_off = 0.0;
            }
            g_kerb_ch.period = g_kerb_period > 4 ? g_kerb_period : 5;
            g_off_ch.period = g_surface_period > 4 ? g_surface_period : 5;

            int kmag = g_sm_kerb > 0.02
                           ? (int)((g_kerb_base + g_sm_kerb * g_kerb_amp) * g_kerb)
                           : 0;
            periodic_apply(&g_kerb_ch, kmag);

            /* Grass and dirt (2, 3) and gravel (4) scale their own texture on
               top of the shared SURFACE gain, so a trap can be made harsher
               without touching the kerbs. */
            double off_gain = g_surface *
                              (s.surface <= 3 ? g_grass : g_gravel);
            int omag = g_sm_off > 0.02
                           ? (int)((g_kerb_base + g_sm_off * g_kerb_amp) * g_kerb * off_gain)
                           : 0;
            periodic_apply(&g_off_ch, omag);

            if ((kmag || omag) && now - g_last_kerb_log > 1.0) {
                fprintf(stderr,
                        "KERB vert=%.1f surf=%d offtrack=%d speed=%.1fkm/h"
                        " mag=%d off=%d\n",
                        vert, s.surface, offtrack, speed_kmh, kmag, omag);
                g_last_kerb_log = now;
            }
            g_prev_speed = s.speed;
        } else {
            g_telem_valid = 0;
            g_grip_loss = 0.0;
            g_grip_loss_t = 0.0;
            g_shaft_peak = 0.0;
            g_scrape_latch = 0;
            scrape_apply(0);
            g_spin_latch = 0;
            spin_apply(0);
            g_kerb_latch = 0;
            g_sm_kerb = 0.0;
            g_sm_off = 0.0;
            periodic_apply(&g_kerb_ch, 0);
            periodic_apply(&g_off_ch, 0);
            traction_apply(0, 1);
            g_prev_speed = -1.0;
        }
        /* Both branches publish: with valid=0 the panel shows the stale state
           within one poll instead of waiting for the next status line. */
        telemetry_snapshot_write(g_telem_speed * 3.6, g_telem_mag, g_abs_x,
                                 g_telem_valid);
        if (now - g_last_autocenter > 1.0) {
            g_game_present = game_present();
            disable_hardware_autocenter();
            set_gain(g_gain);
            g_last_autocenter = now;
        }
        if (g_const_id >= 0 && now - g_last_update > 0.01) {
            update_constant(g_autocenter, g_damper,
                            g_telem_valid || g_game_present);
            g_last_update = now;
        }
        if (now - g_last_log > 2.0) {
            fprintf(stderr,
                    "auto: steer=%d dx=%d spring=%d damper=%d gain=%.2f telem=%.1fkm/h accel=%.1f%s scrape=%d spin=%d traction=%d events=%lu ac=%d kerb=%d off=%d shaft=%.1f peak=%.1f gap=%.2f tyre=%d playing=%d\n",
                    g_abs_x, g_abs_x - (g_abs_min + (g_abs_max - g_abs_min) / 2),
                    g_spring_id, g_damper_id, g_gain, g_telem_speed * 3.6, g_telem_mag,
                    g_telem_valid ? "" : "(stale)", g_scrape_ch.mag, g_spin_ch.mag,
                    g_traction_mag, g_events, g_ac_level, g_kerb_ch.mag,
                    g_off_ch.mag, fabs(s.shaft), g_shaft_peak, g_grip_loss,
                    g_tyre_out, g_const_playing);
            g_last_log = now;
        }
    }

    ff_stop_remove(&g_traction_id);
    ff_stop_remove(&g_kerb_ch.id);
    ff_stop_remove(&g_off_ch.id);
    ff_stop_remove(&g_scrape_ch.id);
    ff_stop_remove(&g_spin_ch.id);
    ff_stop_remove(&g_const_id);
    g_const_playing = 0;
    ff_stop_remove(&g_damper_id);
    ff_stop_remove(&g_spring_id);
    if (g_snapshot_fd >= 0) close(g_snapshot_fd);
    unlink(TELEM_SNAPSHOT_PATH);
    unlink("/tmp/torque-sidecar.pid");
    close(g_fd);
    fprintf(stderr, "auto: stopped\n");
    return 0;
}
