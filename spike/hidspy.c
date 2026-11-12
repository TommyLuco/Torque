#define _GNU_SOURCE
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <unistd.h>
#include <dirent.h>
#include <time.h>
#include <sys/ptrace.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <sys/user.h>
#include <sys/uio.h>
#include <sys/syscall.h>

#define MAX_THREADS 512
static volatile sig_atomic_t g_stop;
static void on_alarm(int sig) { (void)sig; g_stop = 1; }

struct tstate { pid_t tid; int in_syscall; int active; };
static struct tstate g_threads[MAX_THREADS];
static int g_nt;
static unsigned long g_stops, g_writes, g_ioctls;

static struct tstate *ts_find(pid_t tid) {
    for (int i = 0; i < g_nt; i++)
        if (g_threads[i].active && g_threads[i].tid == tid) return &g_threads[i];
    return NULL;
}
static struct tstate *ts_add(pid_t tid) {
    if (g_nt >= MAX_THREADS) return NULL;
    struct tstate *t = &g_threads[g_nt++];
    t->tid = tid; t->in_syscall = 0; t->active = 1;
    return t;
}
static double monotime(void) {
    struct timespec ts; clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec + ts.tv_nsec / 1e9;
}
static int fd_is_hidraw(pid_t pid, int fd) {
    char p[64], b[256];
    snprintf(p, sizeof p, "/proc/%d/fd/%d", pid, fd);
    ssize_t n = readlink(p, b, sizeof b - 1);
    if (n <= 0) return 0;
    b[n] = 0;
    return strstr(b, "hidraw") != NULL;
}
static void read_mem(pid_t tid, unsigned long addr, void *buf, size_t len) {
    struct iovec l = { buf, len }, r = { (void *)addr, len };
    ssize_t n = process_vm_readv(tid, &l, 1, &r, 1, 0);
    if (n < 0 || (size_t)n < len) {
        size_t got = n > 0 ? (size_t)n : 0;
        memset((char *)buf + got, 0, len - got);
    }
}
static void hexdump(const unsigned char *b, size_t n) {
    size_t max = n > 48 ? 48 : n;
    for (size_t i = 0; i < max; i++) printf("%02x ", b[i]);
    if (n > max) printf("...(%zu)", n);
}
int main(int argc, char **argv) {
    if (argc < 3) { fprintf(stderr, "usage: %s PID SECONDS\n", argv[0]); return 2; }
    pid_t pid = atoi(argv[1]);
    int secs = atoi(argv[2]);
    char dir[64];
    snprintf(dir, sizeof dir, "/proc/%d/task", pid);
    DIR *d = opendir(dir);
    if (!d) { perror("opendir task"); return 1; }
    struct dirent *e;
    while ((e = readdir(d))) {
        if (e->d_name[0] == '.') continue;
        pid_t tid = atoi(e->d_name);
        if (tid <= 0) continue;
        if (ptrace(PTRACE_ATTACH, tid, 0, 0) == 0) {
            int st; waitpid(tid, &st, __WALL);
            ptrace(PTRACE_SETOPTIONS, tid, 0, (void *)PTRACE_O_TRACESYSGOOD);
            ptrace(PTRACE_SYSCALL, tid, 0, 0);
            ts_add(tid);
        }
    }
    closedir(d);
    fprintf(stderr, "attached to %d threads of %d\n", g_nt, pid);
    signal(SIGALRM, on_alarm);
    alarm(secs);
    while (!g_stop) {
        int st;
        pid_t tid = waitpid(-1, &st, __WALL);
        if (tid < 0) { if (errno == EINTR) continue; break; }
        if (WIFEXITED(st) || WIFSIGNALED(st)) {
            struct tstate *t = ts_find(tid); if (t) t->active = 0; continue;
        }
        if (!WIFSTOPPED(st)) { ptrace(PTRACE_SYSCALL, tid, 0, 0); continue; }
        int sig = WSTOPSIG(st);
        struct tstate *t = ts_find(tid);
        if (!t) t = ts_add(tid);
        if (sig == (SIGTRAP | 0x80) && t) {
            g_stops++;
            struct user_regs_struct r;
            if (ptrace(PTRACE_GETREGS, tid, 0, &r) == 0) {
                if (!t->in_syscall) {
                    t->in_syscall = 1;
                    if ((long)r.orig_rax == SYS_write) {
                        int fd = (int)r.rdi;
                        if (fd_is_hidraw(pid, fd)) {
                            unsigned char buf[256];
                            size_t len = r.rdx > sizeof buf ? sizeof buf : (size_t)r.rdx;
                            read_mem(tid, r.rsi, buf, len);
                            printf("%.6f write fd=%d len=%zu  ", monotime(), fd, len);
                            g_writes++; hexdump(buf, len); printf("\n"); fflush(stdout);
                        }
                    } else if ((long)r.orig_rax == SYS_ioctl) {
                        int fd = (int)r.rdi;
                        if (fd_is_hidraw(pid, fd)) {
                            g_ioctls++; printf("%.6f ioctl fd=%d req=0x%lx arg=0x%llx\n",
                                   monotime(), fd, (unsigned long)r.rsi,
                                   (unsigned long long)r.rdx);
                            fflush(stdout);
                        }
                    }
                } else {
                    t->in_syscall = 0;
                }
            }
            ptrace(PTRACE_SYSCALL, tid, 0, 0);
        } else {
            int deliver = (sig == SIGTRAP || sig == SIGSTOP || sig == SIGCONT) ? 0 : sig;
            ptrace(PTRACE_SYSCALL, tid, 0, (void *)(long)deliver);
        }
    }
    for (int i = 0; i < g_nt; i++) {
        if (!g_threads[i].active) continue;
        ptrace(PTRACE_DETACH, g_threads[i].tid, 0, 0);
        kill(g_threads[i].tid, SIGCONT);
    }
    fprintf(stderr, "detached stops=%lu writes=%lu ioctls=%lu\n", g_stops, g_writes, g_ioctls);
    return 0;
}
