#!/usr/bin/env python3
"""Patch the reference telemetry reader for the build copy.

The reference accepts the first 0x50000 rw-s mapping whose first 16 words look
like an event list.  LMU also creates other shared mappings in that process
(e.g. a plugin mapping), and on some launches those come first.  That made the
sidecar latch onto a mapping that has no telemetry array and never retry it.
The patched copy validates each candidate by locating the telemetry array
before accepting it, so the real LMU_Data mapping is selected whenever it
exists.

spike/ itself stays untouched; tools/build-daemons.sh runs this against its
temporary source copy.
"""
import sys

src, dst = sys.argv[1], sys.argv[2]
text = open(src, encoding="utf-8").read()

decl = "static size_t find_telem_base(const unsigned char *buf, size_t len);\n\n"
needle = "static int find_lmu(void) {"
if decl not in text:
    text = text.replace(needle, decl + needle, 1)

comm_old = ('        if (n <= 0 || strncmp(comm, "Le Mans Ultimat", 15) != 0) continue;\n')
comm_new = ('        if (n <= 0 || (strncmp(comm, "Le Mans Ultimat", 15) != 0 &&\n'
            '                       strncmp(comm, "PluginsAdapter", 14) != 0)) continue;\n')
if comm_old not in text:
    raise SystemExit("telemetry patch: process-name filter not found")
text = text.replace(comm_old, comm_new, 1)

accept_old = """            if (!ok) {
                close(mfd);
                continue;
            }
            fclose(mf);
            closedir(d);
            g_mem_fd = mfd;
"""
accept_new = """            size_t base = 0;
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
"""
if accept_old not in text:
    raise SystemExit("telemetry patch: acceptance block not found")
text = text.replace(accept_old, accept_new, 1)

old_log = """            g_telem_base = 0;
            fprintf(stderr, "telemetry: LMU_Data pid=%d addr=0x%lx size=0x%lx\\n",
                    pid, a, b - a);
"""
new_log = """            g_telem_base = base;
            fprintf(stderr, "telemetry: LMU_Data pid=%d addr=0x%lx size=0x%lx"
                    " telem=+0x%zx\\n", pid, a, b - a, base);
"""
if old_log not in text:
    raise SystemExit("telemetry patch: log block not found")
text = text.replace(old_log, new_log, 1)

open(dst, "w", encoding="utf-8").write(text)
