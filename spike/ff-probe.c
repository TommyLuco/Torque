/* Which effect transport does this wheel actually render?
 *
 * The bridge uploads periodic textures and the kernel accepts them, yet they
 * are not felt. This plays one effect at a time on the physical wheel and
 * labels each step, so the answer comes from the rim instead of from the logs.
 *
 * Run it with the car stopped and hands on the wheel:
 *
 *     ./spike/ff-probe
 *
 * Report which of the four steps you felt. */
#define _GNU_SOURCE
#include <linux/input.h>
#include <sys/ioctl.h>
#include <fcntl.h>
#include <unistd.h>
#include <stdio.h>
#include <stdint.h>
#include <string.h>
#include <errno.h>
#include <stdlib.h>

static int g_fd = -1;

static int ff_play(int id, int on) {
    struct input_event ev;
    memset(&ev, 0, sizeof ev);
    ev.type = EV_FF;
    ev.code = (uint16_t)id;
    ev.value = on;
    return write(g_fd, &ev, sizeof ev) == (ssize_t)sizeof ev ? 0 : -1;
}

static void drop(int id) {
    ff_play(id, 0);
    ioctl(g_fd, EVIOCRMFF, id);
}

static int put(struct ff_effect *e) {
    if (ioctl(g_fd, EVIOCSFF, e) < 0) {
        fprintf(stderr, "  upload failed: %s\n", strerror(errno));
        return -1;
    }
    return e->id;
}

static void step_constant(int level, int ms) {
    struct ff_effect e;
    memset(&e, 0, sizeof e);
    e.type = FF_CONSTANT;
    e.id = -1;
    e.u.constant.level = (int16_t)level;
    e.replay.length = 0;
    int id = put(&e);
    if (id < 0) return;
    ff_play(id, 1);
    usleep((useconds_t)ms * 1000);
    drop(id);
}

static void step_periodic(int period_ms, int mag, int ms) {
    struct ff_effect e;
    memset(&e, 0, sizeof e);
    e.type = FF_PERIODIC;
    e.id = -1;
    e.u.periodic.waveform = FF_SINE;
    e.u.periodic.period = (uint16_t)period_ms;
    e.u.periodic.magnitude = (int16_t)mag;
    e.replay.length = 0;
    int id = put(&e);
    if (id < 0) return;
    ff_play(id, 1);
    usleep((useconds_t)ms * 1000);
    drop(id);
}

/* The bridge knows a constant renders: the auto-center is one. This modulates a
   constant at the same rate a texture would, which is the fallback if the wheel
   cannot follow periodic effects. */
static void step_dither(int level, int hz, int ms) {
    struct ff_effect e;
    memset(&e, 0, sizeof e);
    e.type = FF_CONSTANT;
    e.id = -1;
    e.u.constant.level = (int16_t)level;
    e.replay.length = 0;
    int id = put(&e);
    if (id < 0) return;
    ff_play(id, 1);
    int period_us = 1000000 / hz;
    int steps = ms * 1000 / period_us;
    for (int i = 0; i < steps; i++) {
        struct ff_effect u = e;
        u.id = (int16_t)id;
        u.u.constant.level = (int16_t)((i & 1) ? level : -level);
        if (ioctl(g_fd, EVIOCSFF, &u) < 0) break;
        usleep((useconds_t)period_us);
    }
    drop(id);
}

int main(int argc, char **argv) {
    const char *path = argc > 1 ? argv[1] : "/dev/input/event3";
    g_fd = open(path, O_RDWR | O_NONBLOCK | O_CLOEXEC);
    if (g_fd < 0) {
        fprintf(stderr, "open %s: %s\n", path, strerror(errno));
        return 1;
    }
    printf("FF probe on %s — 4 steps, 2 s each. Hold the wheel.\n\n", path);
    fflush(stdout);

    printf("1/4 CONSTANT 40%%            (a steady pull - the known-good path)\n");
    fflush(stdout);
    step_constant(13000, 2000);
    usleep(600000);

    printf("2/4 PERIODIC sine  14 Hz / 70 ms @ 60%%   (what a texture should feel like)\n");
    fflush(stdout);
    step_periodic(70, 20000, 2000);
    usleep(600000);

    printf("3/4 PERIODIC sine  36 Hz / 28 ms @ 60%%   (the current bridge setting)\n");
    fflush(stdout);
    step_periodic(28, 20000, 2000);
    usleep(600000);

    printf("4/4 CONSTANT dithered at 12 Hz, 40%%       (vibration made of constants)\n");
    fflush(stdout);
    step_dither(13000, 12, 2000);

    printf("\ndone. Which step numbers did you feel?\n");
    close(g_fd);
    return 0;
}
