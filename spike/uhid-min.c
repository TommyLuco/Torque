#define _GNU_SOURCE
#include <stdio.h>
#include <string.h>
#include <errno.h>
#include <fcntl.h>
#include <unistd.h>
#include <poll.h>
#include <dirent.h>
#include <sys/ioctl.h>
#include <linux/uhid.h>
#include <linux/hidraw.h>

static const unsigned char desc[] = {
    0x05,0x01, 0x09,0x02, 0xA1,0x01,
    0x09,0x01, 0xA1,0x00,
    0x05,0x09, 0x19,0x01, 0x29,0x03, 0x15,0x00, 0x25,0x01,
    0x95,0x03, 0x75,0x01, 0x81,0x02,
    0x95,0x01, 0x75,0x05, 0x81,0x03,
    0x05,0x01, 0x09,0x30, 0x09,0x31,
    0x15,0x81, 0x25,0x7F, 0x75,0x08, 0x95,0x02, 0x81,0x06,
    0xC0, 0xC0
};
static void ls(void) {
    DIR *d = opendir("/sys/class/hidraw");
    struct dirent *e;
    printf("hidraw class:");
    while (d && (e = readdir(d))) if (e->d_name[0] != '.') printf(" %s", e->d_name);
    printf("\n");
    if (d) closedir(d);
}
int main(void) {
    ls();
    int fd = open("/dev/uhid", O_RDWR | O_CLOEXEC);
    if (fd < 0) { perror("open uhid"); return 1; }
    struct uhid_event ev;
    memset(&ev, 0, sizeof ev);
    ev.type = UHID_CREATE2;
    strcpy((char *)ev.u.create2.name, "Torque Minimal Test");
    strcpy((char *)ev.u.create2.phys, "torque/test");
    ev.u.create2.rd_size = sizeof desc;
    ev.u.create2.bus = 0x0003;
    ev.u.create2.vendor = 0x1209;
    ev.u.create2.product = 0x0001;
    ev.u.create2.version = 0x0100;
    memcpy(ev.u.create2.rd_data, desc, sizeof desc);
    ssize_t w = write(fd, &ev, sizeof ev);
    printf("CREATE2 write=%zd sizeof=%zu errno=%d (%s)\n", w, sizeof ev, errno, strerror(errno));
    for (int i = 0; i < 10; i++) {
        struct pollfd p = { fd, POLLIN, 0 };
        int pr = poll(&p, 1, 200);
        if (pr > 0 && (p.revents & POLLIN)) {
            struct uhid_event r;
            ssize_t n = read(fd, &r, sizeof r);
            printf("event n=%zd type=%u\n", n, n >= 4 ? r.type : 999);
            if (n >= 4 && (r.type == UHID_GET_REPORT || r.type == UHID_SET_REPORT)) {
                printf("  get/set report id=%u rnum=%u rtype=%u\n",
                       r.u.get_report.id, r.u.get_report.rnum, r.u.get_report.rtype);
            }
        }
    }
    ls();
    ev.type = UHID_DESTROY;
    write(fd, &ev, sizeof ev);
    close(fd);
    return 0;
}
