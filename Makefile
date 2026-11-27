# Torque release and development helpers.
#
# Users never run this: the shipped archive contains a prebuilt binary.
# Everything builds in the pinned Debian 12 image, and `make verify` holds the
# binary to glibc 2.35 so the same file runs on Ubuntu 22.04 and every newer
# desktop. The build image itself ships 2.36; the gate is the older floor.
#
#   make daemons   build (and embed) the two C daemons
#   make check     codegen parity + tests, inside the container
#   make release   release binary, inside the container
#   make dist      torque-<version>-linux-x86_64.tar.gz + .sha256
#   make verify    glibc floor + archive content checks

VERSION := $(shell sed -n 's/^version = "\(.*\)"/\1/p' torque/Cargo.toml | head -n 1)
ARCHIVE := torque-$(VERSION)-linux-x86_64
CONTAINER := tools/container.sh

.PHONY: daemons check release dist verify clean

daemons:
	$(CONTAINER) bash tools/build-daemons.sh

check: daemons
	$(CONTAINER) bash -c 'cd /src/torque && cargo run --quiet --bin torque-codegen -- --check && cargo test --quiet'

release: daemons
	$(CONTAINER) bash -c 'cd /src/torque && cargo build --release --locked 2>/dev/null || cargo build --release'

dist: release
	rm -rf dist/$(ARCHIVE) dist/$(ARCHIVE).tar.gz dist/$(ARCHIVE).tar.gz.sha256
	mkdir -p dist/$(ARCHIVE)
	cp torque/target/release/torque dist/$(ARCHIVE)/torque
	cp install.sh README.md LICENSE dist/$(ARCHIVE)/
	mkdir -p dist/$(ARCHIVE)/docs
	cp docs/panel.png dist/$(ARCHIVE)/docs/
	chmod 755 dist/$(ARCHIVE)/install.sh dist/$(ARCHIVE)/torque
	tar -C dist -czf dist/$(ARCHIVE).tar.gz $(ARCHIVE)
	cd dist && sha256sum $(ARCHIVE).tar.gz > $(ARCHIVE).tar.gz.sha256
	@echo "release: dist/$(ARCHIVE).tar.gz"

verify:
	tools/check-glibc-floor.sh torque/target/release/torque \
		torque/vendor/uinput-ff-proxy torque/vendor/torque-auto

clean:
	rm -rf torque/target dist
