#include <linux/input.h>
#include <sys/ioctl.h>
#include <fcntl.h>
#include <unistd.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>
int main(int argc, char **argv) {
    const char *path = argc > 1 ? argv[1] : "/dev/input/event3";
    int level = argc > 2 ? (int)strtol(argv[2], NULL, 0) : 0x3000;
    int ms = argc > 3 ? atoi(argv[3]) : 900;
    int fd = open(path, O_RDWR | O_NONBLOCK);
    if (fd < 0) { perror("open"); return 1; }
    struct ff_effect e; memset(&e, 0, sizeof e);
    e.type = FF_CONSTANT; e.id = -1; e.u.constant.level = (short)level; e.replay.length = (unsigned short)ms;
    if (ioctl(fd, EVIOCSFF, &e) < 0) { perror("EVIOCSFF"); close(fd); return 1; }
    struct input_event ev; memset(&ev, 0, sizeof ev);
    ev.type = EV_FF; ev.code = e.id; ev.value = 1;
    if (write(fd, &ev, sizeof ev) < 0) perror("play");
    usleep((useconds_t)ms * 1000);
    ev.value = 0; write(fd, &ev, sizeof ev);
    ioctl(fd, EVIOCRMFF, e.id);
    close(fd); printf("ffkick2 done id=%d level=%d ms=%d\n", e.id, level, ms);
    return 0;
}
