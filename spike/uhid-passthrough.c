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
#include <linux/uhid.h>
#include <linux/hidraw.h>

static volatile sig_atomic_t g_stop;
static int g_uhid = -1, g_phys = -1;
static FILE *g_fflog;
static char g_virt_hidraw[64], g_virt_event[64];
static unsigned char g_last_input[UHID_DATA_MAX];
static size_t g_last_input_len;
static unsigned long g_in_count, g_out_count;

static double now_s(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec + ts.tv_nsec / 1e9;
}
static void on_signal(int sig) { (void)sig; g_stop = 1; }

static void hex_to(FILE *f, const unsigned char *d, size_t n) {
    for (size_t i = 0; i < n; i++) fprintf(f, "%02x ", d[i]);
}
static void log_report(const char *kind, const unsigned char *d, size_t n) {
    if (!g_fflog) return;
    fprintf(g_fflog, "%.6f %s size=%zu ", now_s(), kind, n);
    hex_to(g_fflog, d, n);
    fputc('\n', g_fflog);
    fflush(g_fflog);
}
static int write_all(int fd, const void *buf, size_t len) {
    const char *p = buf;
    size_t off = 0;
    while (off < len) {
        ssize_t n = write(fd, p + off, len - off);
        if (n < 0) {
            if (errno == EINTR) continue;
            return -1;
        }
        off += (size_t)n;
    }
    return 0;
}
static int list_nodes(const char *dir, const char *prefix, int *arr, int max) {
    DIR *d = opendir(dir);
    if (!d) return 0;
    int n = 0;
    size_t pl = strlen(prefix);
    struct dirent *e;
    while ((e = readdir(d)) && n < max) {
        if (strncmp(e->d_name, prefix, pl) != 0) continue;
        char *end = NULL;
        long v = strtol(e->d_name + pl, &end, 10);
        if (end == e->d_name + pl || *end != '\0') continue;
        arr[n++] = (int)v;
    }
    closedir(d);
    return n;
}
static int find_new(const int *before, int nb, const int *after, int na) {
    for (int i = 0; i < na; i++) {
        int seen = 0;
        for (int j = 0; j < nb; j++) if (after[i] == before[j]) { seen = 1; break; }
        if (!seen) return after[i];
    }
    return -1;
}
static void handle_get_report(const struct uhid_event *in) {
    struct uhid_event out;
    memset(&out, 0, sizeof out);
    out.type = UHID_GET_REPORT_REPLY;
    out.u.get_report_reply.id = in->u.get_report.id;

    unsigned char buf[UHID_DATA_MAX];
    memset(buf, 0, sizeof buf);
    uint8_t rnum = in->u.get_report.rnum;
    uint8_t rtype = in->u.get_report.rtype;
    int ret = -1, err = 0;

    if (rtype == UHID_FEATURE_REPORT) {
        buf[0] = rnum;
        ret = ioctl(g_phys, HIDIOCGFEATURE(UHID_DATA_MAX), buf);
        if (ret < 0) err = errno;
    } else if (rtype == UHID_INPUT_REPORT && g_last_input_len > 0 && g_last_input[0] == rnum) {
        ret = (int)g_last_input_len;
        memcpy(buf, g_last_input, g_last_input_len);
    } else {
        err = EIO;
    }

    if (ret > 0) {
        out.u.get_report_reply.size = (uint16_t)ret;
        memcpy(out.u.get_report_reply.data, buf, (size_t)ret);
    }
    out.u.get_report_reply.err = (uint16_t)err;
    write_all(g_uhid, &out, sizeof out);
}
static void handle_set_report(const struct uhid_event *in) {
    struct uhid_event out;
    memset(&out, 0, sizeof out);
    out.type = UHID_SET_REPORT_REPLY;
    out.u.set_report_reply.id = in->u.set_report.id;

    uint8_t rnum = in->u.set_report.rnum;
    uint8_t rtype = in->u.set_report.rtype;
    uint16_t size = in->u.set_report.size;
    if (size > UHID_DATA_MAX) size = UHID_DATA_MAX;
    int err = 0;

    if (rtype == UHID_FEATURE_REPORT) {
        unsigned char buf[UHID_DATA_MAX + 1];
        buf[0] = rnum;
        memcpy(buf + 1, in->u.set_report.data, size);
        if (ioctl(g_phys, HIDIOCSFEATURE((size_t)size + 1), buf) < 0) err = errno;
    } else if (rtype == UHID_OUTPUT_REPORT) {
        if (write_all(g_phys, in->u.set_report.data, size) < 0) err = errno;
    } else {
        err = EIO;
    }
    out.u.set_report_reply.err = (uint16_t)err;
    write_all(g_uhid, &out, sizeof out);
}
static void handle_output(const struct uhid_event *ev) {
    size_t size = ev->u.output.size;
    if (size > UHID_DATA_MAX) size = UHID_DATA_MAX;
    if (ev->u.output.rtype == UHID_OUTPUT_REPORT) {
        log_report("OUT", ev->u.output.data, size);
        if (write_all(g_phys, ev->u.output.data, size) < 0)
            fprintf(stderr, "physical write failed: %s\n", strerror(errno));
        g_out_count++;
    } else if (ev->u.output.rtype == UHID_FEATURE_REPORT) {
        unsigned char buf[UHID_DATA_MAX];
        memcpy(buf, ev->u.output.data, size);
        if (ioctl(g_phys, HIDIOCSFEATURE(size), buf) < 0)
            fprintf(stderr, "feature output failed: %s\n", strerror(errno));
        g_out_count++;
    }
}
static void handle_event(const struct uhid_event *ev, size_t n) {
    if (n < 4) return;
    switch (ev->type) {
    case UHID_START:
        fprintf(stderr, "UHID_START flags=0x%llx\n", (unsigned long long)ev->u.start.dev_flags);
        break;
    case UHID_OPEN: fprintf(stderr, "UHID_OPEN\n"); break;
    case UHID_CLOSE: fprintf(stderr, "UHID_CLOSE\n"); break;
    case UHID_STOP: fprintf(stderr, "UHID_STOP\n"); break;
    case UHID_OUTPUT: handle_output(ev); break;
    case UHID_GET_REPORT: handle_get_report(ev); break;
    case UHID_SET_REPORT: handle_set_report(ev); break;
    case UHID_DESTROY: g_stop = 1; break;
    default: break;
    }
}
static int create_proxy(void) {
    struct hidraw_devinfo info;
    memset(&info, 0, sizeof info);
    if (ioctl(g_phys, HIDIOCGRAWINFO, &info) < 0) {
        fprintf(stderr, "HIDIOCGRAWINFO: %s\n", strerror(errno));
        return -1;
    }
    char name[128] = {0}, phys[64] = {0}, uniq[64] = {0};
    if (ioctl(g_phys, HIDIOCGRAWNAME(sizeof name), name) < 0) strcpy(name, "Torque Wheel");
    ioctl(g_phys, HIDIOCGRAWPHYS(sizeof phys), phys);
    ioctl(g_phys, HIDIOCGRAWUNIQ(sizeof uniq), uniq);

    int desc_size = 0;
    if (ioctl(g_phys, HIDIOCGRDESCSIZE, &desc_size) < 0 || desc_size <= 0 ||
        desc_size > HID_MAX_DESCRIPTOR_SIZE) {
        fprintf(stderr, "HIDIOCGRDESCSIZE: %s (size=%d)\n", strerror(errno), desc_size);
        return -1;
    }
    struct hidraw_report_descriptor rd;
    memset(&rd, 0, sizeof rd);
    rd.size = (uint32_t)desc_size;
    if (ioctl(g_phys, HIDIOCGRDESC, &rd) < 0) {
        fprintf(stderr, "HIDIOCGRDESC: %s (size=%d)\n", strerror(errno), desc_size);
        return -1;
    }

    int before_h[128], before_e[256];
    int nbh = list_nodes("/sys/class/hidraw", "hidraw", before_h, 128);
    int nbe = list_nodes("/sys/class/input", "event", before_e, 256);

    g_uhid = open("/dev/uhid", O_RDWR | O_NONBLOCK | O_CLOEXEC);
    if (g_uhid < 0) {
        fprintf(stderr, "open /dev/uhid: %s\n", strerror(errno));
        return -1;
    }

    struct uhid_event ev;
    memset(&ev, 0, sizeof ev);
    ev.type = UHID_CREATE2;
    size_t nl = strnlen(name, sizeof ev.u.create2.name - 1);
    memcpy(ev.u.create2.name, name, nl);
    size_t pl = strnlen(phys, sizeof ev.u.create2.phys - 1);
    memcpy(ev.u.create2.phys, phys, pl);
    size_t ul = strnlen(uniq, sizeof ev.u.create2.uniq - 1);
    memcpy(ev.u.create2.uniq, uniq, ul);
    ev.u.create2.rd_size = (uint16_t)rd.size;
    ev.u.create2.bus = (uint16_t)info.bustype;
    ev.u.create2.vendor = (uint32_t)(uint16_t)info.vendor;
    ev.u.create2.product = (uint32_t)(uint16_t)info.product;
    ev.u.create2.version = 0x0111;
    ev.u.create2.country = 0;
    memcpy(ev.u.create2.rd_data, rd.value, rd.size);
    if (write_all(g_uhid, &ev, sizeof ev) < 0) {
        fprintf(stderr, "UHID_CREATE2: %s\n", strerror(errno));
        return -1;
    }
    fprintf(stderr, "created uhid clone: name='%s' vid=%04x pid=%04x desc=%u bytes\n",
            name, (uint16_t)info.vendor, (uint16_t)info.product, rd.size);

    for (int i = 0; i < 100 && (!g_virt_hidraw[0] || !g_virt_event[0]); i++) {
        struct pollfd pfd = { g_uhid, POLLIN, 0 };
        int pr = poll(&pfd, 1, 50);
        if (pr > 0 && (pfd.revents & POLLIN)) {
            struct uhid_event ue;
            for (;;) {
                ssize_t n = read(g_uhid, &ue, sizeof ue);
                if (n < 0) {
                    if (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR) break;
                    fprintf(stderr, "discovery uhid read: %s\n", strerror(errno));
                    break;
                }
                if (n == 0) break;
                fprintf(stderr, "discovery event type=%u\n", ue.type);
                handle_event(&ue, (size_t)n);
            }
        }
        int ah[128], ae[256];
        int nah = list_nodes("/sys/class/hidraw", "hidraw", ah, 128);
        int nae = list_nodes("/sys/class/input", "event", ae, 256);
        if (!g_virt_hidraw[0]) {
            int n = find_new(before_h, nbh, ah, nah);
            if (n >= 0) snprintf(g_virt_hidraw, sizeof g_virt_hidraw, "/dev/hidraw%d", n);
        }
        if (!g_virt_event[0]) {
            int n = find_new(before_e, nbe, ae, nae);
            if (n >= 0) snprintf(g_virt_event, sizeof g_virt_event, "/dev/input/event%d", n);
        }
    }
    if (!g_virt_hidraw[0]) {
        fprintf(stderr, "virtual hidraw did not appear\n");
        return -1;
    }
    if (!g_virt_event[0]) {
        fprintf(stderr, "warning: virtual evdev node did not appear (driver may not expose FF)\n");
    }

    FILE *f = fopen("/tmp/torque-session.env", "w");
    if (f) {
        fprintf(f, "PHYS_HIDRAW=/dev/hidraw0\n");
        fprintf(f, "VIRT_HIDRAW=%s\n", g_virt_hidraw);
        fprintf(f, "VIRT_EVENT=%s\n", g_virt_event);
        fprintf(f, "PHYS_NAME=%s\n", name);
        fclose(f);
    }
    fprintf(stderr, "session: virt_hidraw=%s virt_event=%s\n", g_virt_hidraw, g_virt_event);
    return 0;
}
static void proxy_loop(void) {
    struct pollfd pfds[2] = {
        { g_phys, POLLIN, 0 },
        { g_uhid, POLLIN, 0 },
    };
    double last = now_s();
    while (!g_stop) {
        int r = poll(pfds, 2, 200);
        if (r < 0) {
            if (errno == EINTR) continue;
            perror("poll");
            break;
        }
        if (pfds[0].revents & (POLLIN | POLLHUP | POLLERR)) {
            unsigned char buf[UHID_DATA_MAX];
            for (;;) {
                ssize_t n = read(g_phys, buf, sizeof buf);
                if (n < 0) {
                    if (errno == EAGAIN || errno == EWOULDBLOCK) break;
                    if (errno == EINTR) continue;
                    fprintf(stderr, "physical read: %s\n", strerror(errno));
                    g_stop = 1;
                    break;
                }
                if (n == 0) break;
                g_last_input_len = (size_t)n;
                memcpy(g_last_input, buf, (size_t)n);
                struct uhid_event ie;
                memset(&ie, 0, sizeof ie);
                ie.type = UHID_INPUT2;
                ie.u.input2.size = (uint16_t)n;
                memcpy(ie.u.input2.data, buf, (size_t)n);
                if (write_all(g_uhid, &ie, sizeof ie) < 0) {
                    fprintf(stderr, "uhid input write: %s\n", strerror(errno));
                    g_stop = 1;
                    break;
                }
                g_in_count++;
            }
        }
        if (pfds[1].revents & (POLLIN | POLLHUP | POLLERR)) {
            struct uhid_event ev;
            for (;;) {
                ssize_t n = read(g_uhid, &ev, sizeof ev);
                if (n < 0) {
                    if (errno == EAGAIN || errno == EWOULDBLOCK) break;
                    if (errno == EINTR) continue;
                    fprintf(stderr, "uhid read: %s\n", strerror(errno));
                    g_stop = 1;
                    break;
                }
                if (n == 0) break;
                handle_event(&ev, (size_t)n);
            }
        }
        if (now_s() - last > 5.0) {
            fprintf(stderr, "stats: input=%lu output=%lu\n", g_in_count, g_out_count);
            last = now_s();
        }
    }
}
int main(int argc, char **argv) {
    const char *phys_path = argc > 1 ? argv[1] : "/dev/hidraw0";
    signal(SIGINT, on_signal);
    signal(SIGTERM, on_signal);
    g_phys = open(phys_path, O_RDWR | O_NONBLOCK | O_CLOEXEC);
    if (g_phys < 0) {
        fprintf(stderr, "open %s: %s\n", phys_path, strerror(errno));
        return 1;
    }
    g_fflog = fopen("/tmp/torque-ff.log", "w");
    if (create_proxy() < 0) return 1;
    fprintf(stderr, "proxy running; Ctrl-C to stop\n");
    proxy_loop();
    struct uhid_event ev;
    memset(&ev, 0, sizeof ev);
    ev.type = UHID_DESTROY;
    write_all(g_uhid, &ev, sizeof ev);
    unlink("/tmp/torque-session.env");
    if (g_fflog) fclose(g_fflog);
    close(g_uhid);
    close(g_phys);
    fprintf(stderr, "proxy stopped\n");
    return 0;
}
