# Build the Torque daemons on their own, for development and debugging. The
# shipped binaries are built by tools/build-daemons.sh from these sources and
# embedded in the Rust program, so keep the output names unchanged.
#
#   make            build both daemons
#   make proxy      build only the virtual-wheel proxy
#   make auto       build only the auto-center sidecar
#   make clean

CC ?= cc
CFLAGS ?= -O2 -Wall -Wextra
LDLIBS ?= -lm

COMMON := lmu-telemetry.c lmu-telemetry.h torque-tune.h

.PHONY: all proxy auto clean

all: proxy auto

proxy: uinput-ff-proxy

auto: torque-auto

uinput-ff-proxy: uinput-ff-proxy.c $(COMMON)
	$(CC) $(CFLAGS) -o $@ uinput-ff-proxy.c lmu-telemetry.c $(LDLIBS)

torque-auto: torque-auto.c $(COMMON)
	$(CC) $(CFLAGS) -o $@ torque-auto.c lmu-telemetry.c $(LDLIBS)

clean:
	rm -f uinput-ff-proxy torque-auto
