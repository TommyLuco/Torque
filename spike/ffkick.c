#include <linux/input.h>
#include <sys/ioctl.h>
#include <fcntl.h>
#include <unistd.h>
#include <stdio.h>
#include <string.h>
#include <errno.h>
int main(int argc, char **argv) {
    const char *path = argc > 1 ? argv[1] : "/dev/input/event3";
    int fd = open(path, O_RDWR | O_NONBLOCK);
    if (fd < 0) { perror("open"); return 1; }
    struct ff_effect e; memset(&e, 0, sizeof e);
    e.type = FF_CONSTANT; e.id = -1;
    e.u.constant.level = 0x3000;
    e.replay.length = 900;
    if (ioctl(fd, EVIOCSFF, &e) < 0) { perror("EVIOCSFF"); close(fd); return 1; }
    struct input_event ev; memset(&ev, 0, sizeof ev);
    ev.type = EV_FF; ev.code = e.id; ev.value = 1;
    if (write(fd, &ev, sizeof ev) < 0) perror("play");
    usleep(900000);
    ev.value = 0; write(fd, &ev, sizeof ev);
    ioctl(fd, EVIOCRMFF, e.id);
    close(fd);
    printf("ffkick done id=%d\n", e.id);
    return 0;
}
