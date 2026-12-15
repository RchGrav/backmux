CC ?= cc
CARGO ?= cargo
PREFIX ?= /usr/local
BINDIR ?= $(PREFIX)/bin
CPPFLAGS ?=
EXTRA_CPPFLAGS ?=
CFLAGS ?= -std=c11 -Wall -Wextra -Wpedantic -O2
LDFLAGS ?=
UNAME_S := $(shell uname -s)
ifeq ($(UNAME_S),Darwin)
STATIC_LDFLAGS ?=
else
STATIC_LDFLAGS ?= -static
endif
TEST_LDFLAGS ?=
VERSION_BASE ?= $(shell bash .github/scripts/resolve_version.sh --base 2>/dev/null || printf dev)
VERSION ?= $(shell if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then git describe --tags --exact-match --dirty 2>/dev/null || printf '%s-%s%s\n' "$(VERSION_BASE)" "$$(git rev-parse --short HEAD)" "$$(git diff --quiet 2>/dev/null || echo -dirty)"; else printf '%s\n' "$(VERSION_BASE)"; fi)
VERSION_CPPFLAG := -DBACKMUX_BUILD_VERSION=\"$(VERSION)\"
# Both profiles keep their objects, dependencies, generated sources and
# linked binaries. The public targets select a complete binary by content.
PROFILE_DIR := $(if $(filter 1,$(RELEASE_SIZE)),/profiles/size)
OBJ := obj$(PROFILE_DIR)
TEST_OBJ := obj-test$(PROFILE_DIR)
GEN := gen$(PROFILE_DIR)
# Rebuild the version objects when the version changes in this profile.
VERSION_STAMP := $(OBJ)/version.stamp
$(shell mkdir -p $(OBJ); [ "$$(cat $(VERSION_STAMP) 2>/dev/null)" = '$(VERSION)' ] || printf '%s\n' '$(VERSION)' > $(VERSION_STAMP))

TH_TARGET_DIR := target
ifeq ($(RELEASE_SIZE),1)
TH_TARGET_DIR := target/release-size
override CFLAGS += -Oz -ffunction-sections -fdata-sections
ifneq ($(UNAME_S),Darwin)
override LDFLAGS += -s
endif
export CARGO_PROFILE_RELEASE_OPT_LEVEL := z
export CARGO_PROFILE_RELEASE_LTO := fat
export CARGO_PROFILE_RELEASE_CODEGEN_UNITS := 1
endif

# Every translation unit. wildcard is portable in GNU make; one glob per layer
# directory (GNU make has no portable recursive **). Rust supplies main.
SRCS := $(wildcard src/*.c) \
        $(wildcard src/core/*.c) \
        $(wildcard src/sandbox/*.c) \
        $(wildcard src/link/*.c) \
        $(wildcard src/platform/*.c) \
        $(wildcard src/store/*.c) \
        $(wildcard src/term/*.c) \
        $(wildcard src/console/*.c) \
        $(wildcard src/access/*.c) \
        $(wildcard src/runtime/*.c) \
        $(wildcard src/screen/*.c) \
        $(wildcard src/viewer/*.c) \
        $(wildcard src/cli/*.c)

# The shim: the program a --host launch copies to a remote machine to run a
# process there (src/shim). It has its own main, and only what it uses:
# the terminal's model, the PTY, and the recorder. No store, no CLI.
SHIM_SRCS := $(wildcard src/shim/*.c) $(wildcard src/link/*.c) $(wildcard src/core/*.c) $(wildcard src/sandbox/*.c) \
             src/screen/screen.c src/screen/snapshot_text.c src/screen/screen_hooks.c src/screen/marks.c src/screen/links.c src/term/spawn.c \
             $(wildcard src/console/record*.c)
# No player and no help: help.c reads the pages compiled into backmux alone.
SHIM_SRCS := $(filter-out src/console/recording_player.c src/core/help.c,$(SHIM_SRCS))

# Vendored libvterm (third_party/libvterm, MIT): built with its own flags so the
# project's warning set (and CI's -Werror) applies to Backmux's code only, while
# optimization and sanitizer flags still carry over.
VTERM_SRCS := $(wildcard third_party/libvterm/src/*.c)
VTERM_CFLAGS := $(filter-out -Werror -Wall -Wextra -Wpedantic -std=%,$(CFLAGS)) -std=c99 -w

# Separate object trees per build "personality" so the test objects (built with
# -DBACKMUX_TESTING and a different BACKMUX_BOOT_ID_PATH) can never be linked
# into a release binary, and vice versa.
VTERM_OBJS := $(patsubst third_party/libvterm/src/%.c,$(OBJ)/vterm/%.o,$(VTERM_SRCS))
# The help pages are plain text in src/cli/help (readable on GitHub); a
# generated C file compiles them in, so backmux reads no files to print help.
HELP_TXT := $(sort $(wildcard src/cli/help/*.txt src/cli/help/*/*.txt))
HELP_GEN := $(GEN)/help_text.c
DEFAULT_ALLOW_TXT := data/sandbox/default-allow.txt
DEFAULT_ALLOW_GEN := $(GEN)/default_allow.c
HARNESS_PATHS_TXT := data/sandbox/harness-paths.txt
HARNESS_PATHS_GEN := $(GEN)/harness_paths.c
TOOLCHAIN_PATHS_TXT := data/sandbox/toolchain-paths.txt
TOOLCHAIN_PATHS_GEN := $(GEN)/toolchain_paths.c
# The shims a --host launch copies to a remote machine, embedded: the one
# built here, and those for other systems and processors in remote-builds/
# (scripts/build_remote_builds.sh makes them). The shim built here is named
# by the compiler's target, so a cross build does not name it for this
# machine. BUILD_SHIM=0 embeds remote-builds/ alone, as releases do: every
# release target then carries the same shims, each built static.
BUILD_SHIM ?= 1
SHIM_TRIPLE := $(shell $(CC) -dumpmachine 2>/dev/null)
SHIM_ARCH := $(firstword $(subst -, ,$(SHIM_TRIPLE)) $(shell uname -m))
SHIM_ARCH := $(patsubst arm64,aarch64,$(patsubst amd64,x86_64,$(SHIM_ARCH)))
SHIM_OS := $(if $(findstring linux,$(SHIM_TRIPLE)),linux,$(if $(findstring apple,$(SHIM_TRIPLE)),darwin,$(shell uname -s | tr A-Z a-z)))
SHIM_SYSTEM := $(SHIM_OS)-$(SHIM_ARCH)
HOST_SHIM_GZ := $(GEN)/shim/$(SHIM_SYSTEM).gz
ifeq ($(BUILD_SHIM),0)
REMOTE_BUILDS := $(sort $(wildcard remote-builds/*.gz))
else
REMOTE_BUILDS := $(HOST_SHIM_GZ) $(filter-out remote-builds/$(SHIM_SYSTEM).gz,$(sort $(wildcard remote-builds/*.gz)))
endif
REMOTE_GEN := $(GEN)/remote_embed.c
STRIP ?= strip

OBJS      := $(patsubst src/%.c,$(OBJ)/%.o,$(SRCS)) $(OBJ)/gen/help_text.o $(OBJ)/gen/default_allow.o $(OBJ)/gen/harness_paths.o $(OBJ)/gen/toolchain_paths.o $(OBJ)/gen/remote_embed.o $(VTERM_OBJS)
SHIM_OBJS := $(patsubst src/%.c,$(OBJ)/%.o,$(SHIM_SRCS)) $(OBJ)/gen/harness_paths.o $(OBJ)/gen/toolchain_paths.o $(VTERM_OBJS)
TEST_OBJS := $(patsubst src/%.c,$(TEST_OBJ)/%.o,$(SRCS)) $(TEST_OBJ)/gen/help_text.o $(TEST_OBJ)/gen/default_allow.o $(TEST_OBJ)/gen/harness_paths.o $(TEST_OBJ)/gen/toolchain_paths.o $(TEST_OBJ)/gen/remote_embed.o $(VTERM_OBJS)

# libth, the terminal history library (crates/libth, Rust): what the broker
# records a terminal's screen with (src/console/record.c) and playback reads.
# It is its own repository (https://github.com/RchGrav/libth), checked out at
# crates/libth as a git submodule. cargo builds it as a static library,
# linked into every backmux; th.h is its C interface. TH_SYSLIBS is what Rust's standard library takes from the
# system (cargo rustc -- --print native-static-libs names them).
TH_TARGET ?=
TH_CARGOFLAGS ?=
TH_TARGET_FLAG := $(if $(TH_TARGET),--target $(TH_TARGET))
TH_LIB := $(TH_TARGET_DIR)/$(if $(TH_TARGET),$(TH_TARGET)/)release/libth.a
# A module may introduce a directory at any depth. Include every source
# so a change in a nested module reaches Cargo before the final link.
rust_sources = $(wildcard $(1)/*.rs) $(foreach dir,$(wildcard $(1)/*/),$(call rust_sources,$(patsubst %/,%,$(dir))))
TH_SRCS := crates/libth/build.rs $(call rust_sources,crates/libth/src) $(wildcard crates/libth/web/*) crates/libth/Cargo.toml Cargo.toml Cargo.lock
CORE_LIB := $(TH_TARGET_DIR)/$(if $(TH_TARGET),$(TH_TARGET)/)release/libbackmux_core.a
CORE_SRCS := crates/backmux-core/src/api/actions.json crates/backmux-core/src/acp/deploy/install.sh $(call rust_sources,crates/backmux-core/src) crates/backmux-core/Cargo.toml $(TH_SRCS)
APP_LIB := $(dir $(CORE_LIB))libbackmux_app.a
APP_SRCS := $(call rust_sources,crates/backmux-app/src) crates/backmux-app/Cargo.toml $(CORE_SRCS)
# Discard unreferenced sections from the Rust static libraries.
ifeq ($(UNAME_S),Darwin)
# The application links the Rust TLS platform verifier through a static archive.
TH_SYSLIBS ?= -lSystem -lc -lm -framework Security -framework CoreFoundation -Wl,-dead_strip
else
TH_SYSLIBS ?= -lpthread -ldl -lm -Wl,--gc-sections
endif
TH_LIBS := $(TH_LIB) $(TH_SYSLIBS) $(TH_EXTRA_LIBS)

INCLUDES := -Iinclude -Ithird_party/libvterm/include -Icrates/libth/include -Icrates/backmux-core/include
ALL_CPPFLAGS := $(CPPFLAGS) $(EXTRA_CPPFLAGS) $(INCLUDES) $(VERSION_CPPFLAG)
TEST_CPPFLAGS := -DBACKMUX_TESTING -DBACKMUX_BOOT_ID_PATH='"/tmp/backmux_test_boot_id"'
# Each object records the headers it read ($(OBJ)/x.d), so editing a header
# (font_data.h, console.h, ...) rebuilds what uses it; objects also depend on
# this Makefile, so changed build rules (or objects from before .d files)
# rebuild once.
DEPFLAGS := -MMD -MP

all: backmux

# A clone made without --recurse-submodules has an empty crates/libth, and
# cargo's error (a missing manifest) does not say why.
crates/libth/Cargo.toml:
	@echo 'backmux: crates/libth is empty. libth is a git submodule: run "git submodule update --init".' >&2
	@exit 1

# Cargo shares GNU Make's jobserver. The + prefix keeps its descriptors open.
# Keep -n, -q and -t from starting Cargo when only inspecting the build.
CARGO_ENV := env -u CFLAGS
ifeq (,$(strip $(foreach mode,n q t,$(findstring $(mode),$(firstword -$(MAKEFLAGS))))))
CARGO_ENV := +$(CARGO_ENV)
endif

# A source can change after Cargo reads it and before it writes the archive.
# Compare inputs with the start of the last successful build. Keep the
# archive's own modification time for the linker. A supplied archive with
# an empty source list belongs to the caller (tests/test_build.sh).
define cargo_archive
ifneq ($$(strip $$($(1)_SRCS)),)
$$($(1)_LIB).started: $$($(1)_SRCS) $$(if $$(wildcard $$($(1)_LIB)),,FORCE)
	@mkdir -p $$(dir $$@)
	@touch $$@.tmp
	$$(CARGO_ENV) $$(CARGO) build --locked --release --target-dir $$(TH_TARGET_DIR) -p $(2) $$(TH_TARGET_FLAG) $$(TH_CARGOFLAGS)
	@test -f $$($(1)_LIB) && mv -f $$@.tmp $$@

# Cargo can replace the archive while Make updates its prerequisite.
# Restat it before comparing the archive with the linked binary.
$$($(1)_LIB): $$($(1)_LIB).started FORCE
	@test -f $$@
endif
endef

$(eval $(call cargo_archive,TH,libth))
$(eval $(call cargo_archive,APP,backmux-app))
$(eval $(call cargo_archive,CORE,backmux-core))

$(OBJ)/vterm/%.o: third_party/libvterm/src/%.c Makefile
	@mkdir -p $(dir $@)
	$(CC) -Ithird_party/libvterm/include $(VTERM_CFLAGS) $(DEPFLAGS) -c -o $@ $<

$(HELP_GEN): $(HELP_TXT) scripts/gen_help.sh
	@mkdir -p $(dir $@)
	sh scripts/gen_help.sh src/cli/help $(HELP_TXT) > $@.tmp && mv $@.tmp $@

$(OBJ)/gen/help_text.o: $(HELP_GEN) Makefile
	@mkdir -p $(dir $@)
	$(CC) $(ALL_CPPFLAGS) $(DEPFLAGS) $(CFLAGS) -c -o $@ $<

$(TEST_OBJ)/gen/help_text.o: $(HELP_GEN) Makefile
	@mkdir -p $(dir $@)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) $(DEPFLAGS) $(CFLAGS) -c -o $@ $<

$(DEFAULT_ALLOW_GEN): $(DEFAULT_ALLOW_TXT) scripts/gen_default_allow.sh
	@mkdir -p $(dir $@)
	sh scripts/gen_default_allow.sh $(DEFAULT_ALLOW_TXT) > $@.tmp && mv $@.tmp $@

$(OBJ)/gen/default_allow.o: $(DEFAULT_ALLOW_GEN) Makefile
	@mkdir -p $(dir $@)
	$(CC) $(ALL_CPPFLAGS) $(DEPFLAGS) $(CFLAGS) -c -o $@ $<

$(TEST_OBJ)/gen/default_allow.o: $(DEFAULT_ALLOW_GEN) Makefile
	@mkdir -p $(dir $@)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) $(DEPFLAGS) $(CFLAGS) -c -o $@ $<

$(HARNESS_PATHS_GEN): $(HARNESS_PATHS_TXT) scripts/gen_harness_paths.sh
	@mkdir -p $(dir $@)
	sh scripts/gen_harness_paths.sh $(HARNESS_PATHS_TXT) > $@.tmp && mv $@.tmp $@

$(OBJ)/gen/harness_paths.o: $(HARNESS_PATHS_GEN) Makefile
	@mkdir -p $(dir $@)
	$(CC) $(ALL_CPPFLAGS) $(DEPFLAGS) $(CFLAGS) -c -o $@ $<

$(TEST_OBJ)/gen/harness_paths.o: $(HARNESS_PATHS_GEN) Makefile
	@mkdir -p $(dir $@)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) $(DEPFLAGS) $(CFLAGS) -c -o $@ $<

$(TOOLCHAIN_PATHS_GEN): $(TOOLCHAIN_PATHS_TXT) scripts/gen_toolchain_paths.sh
	@mkdir -p $(dir $@)
	sh scripts/gen_toolchain_paths.sh $(TOOLCHAIN_PATHS_TXT) > $@.tmp && mv $@.tmp $@

$(OBJ)/gen/toolchain_paths.o: $(TOOLCHAIN_PATHS_GEN) Makefile
	@mkdir -p $(dir $@)
	$(CC) $(ALL_CPPFLAGS) $(DEPFLAGS) $(CFLAGS) -c -o $@ $<

$(TEST_OBJ)/gen/toolchain_paths.o: $(TOOLCHAIN_PATHS_GEN) Makefile
	@mkdir -p $(dir $@)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) $(DEPFLAGS) $(CFLAGS) -c -o $@ $<

$(OBJ)/bin/backmux-shim: $(SHIM_OBJS) $(TH_LIB)
	@mkdir -p $(dir $@)
	$(CC) $(CFLAGS) $(LDFLAGS) $(STATIC_LDFLAGS) -o $@ $(SHIM_OBJS) $(TH_LIBS)

$(HOST_SHIM_GZ): $(OBJ)/bin/backmux-shim | backmux-shim
	@mkdir -p $(dir $@)
	$(STRIP) -o $@.bin $< 2>/dev/null || cp $< $@.bin # this strip may not read a cross build
	gzip -9 -n -c $@.bin > $@.tmp && mv $@.tmp $@ && rm -f $@.bin

$(GEN)/shim-check: $(REMOTE_BUILDS) scripts/check_shims.sh include/backmux/link.h
	@mkdir -p $(dir $@)
	@sh scripts/check_shims.sh $(REMOTE_BUILDS) && touch $@

# Regenerate the table only when the list of builds changes.
$(REMOTE_GEN): scripts/gen_remote_embed.sh $(GEN)/shim-check FORCE
	@mkdir -p $(dir $@)
	@sh scripts/gen_remote_embed.sh $(REMOTE_BUILDS) > $@.tmp && { cmp -s $@.tmp $@ && rm -f $@.tmp || mv $@.tmp $@; }

$(OBJ)/gen/remote_embed.o: $(REMOTE_GEN) $(REMOTE_BUILDS) src/runtime/remote_builds.h Makefile
	@mkdir -p $(dir $@)
	$(CC) $(ALL_CPPFLAGS) -Isrc/runtime $(CFLAGS) -c -o $@ $<

$(TEST_OBJ)/gen/remote_embed.o: $(REMOTE_GEN) $(REMOTE_BUILDS) src/runtime/remote_builds.h Makefile
	@mkdir -p $(dir $@)
	$(CC) $(ALL_CPPFLAGS) -Isrc/runtime $(TEST_CPPFLAGS) $(CFLAGS) -c -o $@ $<

.PHONY: FORCE
FORCE:

$(OBJ)/%.o: src/%.c Makefile
	@mkdir -p $(dir $@)
	$(CC) $(ALL_CPPFLAGS) $(DEPFLAGS) $(CFLAGS) -c -o $@ $<

# Static builds use a paths.c variant that reads /etc/passwd instead of
# calling getpwuid, avoiding dependence on dynamically loaded NSS modules.
STATIC_OBJS := $(if $(strip $(STATIC_LDFLAGS)),$(filter-out $(OBJ)/platform/paths.o,$(OBJS)) $(OBJ)/platform/paths-static.o,$(OBJS))

$(OBJ)/platform/paths-static.o: src/platform/paths.c Makefile
	@mkdir -p $(dir $@)
	$(CC) $(ALL_CPPFLAGS) -DBACKMUX_STATIC_LINK $(DEPFLAGS) $(CFLAGS) -c -o $@ $<

$(OBJ)/bin/backmux: $(STATIC_OBJS) $(APP_LIB) $(TH_LIB)
	@mkdir -p $(dir $@)
	$(CC) $(CFLAGS) $(LDFLAGS) $(STATIC_LDFLAGS) -o $@ $(STATIC_OBJS) $(APP_LIB) $(TH_LIBS)

$(OBJ)/bin/backmux-dynamic: $(OBJS) $(APP_LIB) $(TH_LIB)
	@mkdir -p $(dir $@)
	$(CC) $(CFLAGS) $(LDFLAGS) -o $@ $(OBJS) $(APP_LIB) $(TH_LIBS)

# A cached binary can predate the selection in the working directory.
# Publish by rename so a running program keeps its own executable.
backmux backmux-dynamic backmux-test backmux-shim: %: $(OBJ)/bin/% FORCE
	@if [ ! -x "$@" ] || ! cmp -s "$<" "$@"; then \
		file=$$(mktemp "$@.XXXXXXXX") || exit 1; \
		trap 'rm -f "$$file"' EXIT; \
		cp -p "$<" "$$file" && mv -f "$$file" "$@"; \
	fi

install: backmux
	install -d "$(DESTDIR)$(BINDIR)"
	install -m 0755 backmux "$(DESTDIR)$(BINDIR)/backmux"
	@if [ "$$(uname -s)" != "Linux" ]; then \
		true; \
	elif [ -n "$(DESTDIR)" ]; then \
		echo "Skipping AppArmor setup (DESTDIR is set)."; \
	elif [ ! -d /etc/apparmor.d ]; then \
		echo "Skipping AppArmor setup (/etc/apparmor.d not present)."; \
	elif [ "$$(id -u)" != "0" ]; then \
		echo "Skipping AppArmor setup (not root; $(BINDIR)/backmux is not root-owned)."; \
		echo "Install backmux into a folder only root can write (for example: sudo make install PREFIX=/usr/local), remove any user-writable copy (such as ~/.local/bin/backmux), and run 'sudo <installed-bin> sandbox setup'."; \
	else \
		"$(BINDIR)/backmux" sandbox setup || true; \
	fi

$(TEST_OBJ)/%.o: src/%.c Makefile
	@mkdir -p $(dir $@)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) $(DEPFLAGS) $(CFLAGS) -c -o $@ $<

# The suite's binary is backmux-test, never ./backmux: a -DBACKMUX_TESTING build
# honors test-only environment (BACKMUX_TEST_SYSTEM_STATE_DIR, failure
# injection) and is linked dynamically, so it must not be left where the
# release binary goes - nor be taken for it by a later `make`, which would
# call the test build up to date.
$(OBJ)/bin/backmux-test: $(TEST_OBJS) $(APP_LIB) $(TH_LIB)
	@mkdir -p $(dir $@)
	$(CC) $(CFLAGS) $(LDFLAGS) $(TEST_LDFLAGS) -o $@ $(TEST_OBJS) $(APP_LIB) $(TH_LIBS)

# The suite reads recordings back with this (tests/test_record.sh).
THST_TEXT := target/release/examples/thst_text
$(THST_TEXT): $(TH_SRCS) crates/libth/examples/thst_text.rs
	$(CARGO_ENV) $(CARGO) build --locked --release -p libth --example thst_text

test: backmux-test backmux-shim viewer-demo $(THST_TEXT)
	@$(CARGO_ENV) $(CARGO) test --locked -p backmux-app -p backmux-core
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_backmux.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_run_latency.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_export_crt.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_export_options.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_console_fx.sh
	@BACKMUX_SHIM_BIN=./backmux-shim BACKMUX_TEST_BIN=./backmux-test bash tests/test_events_step2.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_secret.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_secret_mask_write.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_root.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_network.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_sandbox.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_sandbox_isolation.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_sandbox_proxy.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_sandbox_root.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_sandbox_harnesses.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_sandbox_harnesses_extra.sh
	@$(MAKE) network-test
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_interface.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_interface_session.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_interface_sessions.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_interface_access.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_interface_keys.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_operator_context.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_interface_tools.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_interface_diff.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_interface_polish.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_interface_usability.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_interface_render.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_policy.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_policy_launch.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_policy_extra.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_policy_bridge.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_agent_registry.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_acp_msg.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_first_run.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_first_run_edge.sh
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_first_run_sandbox.sh
	@BACKMUX_SHIM_BIN=./backmux-shim BACKMUX_TEST_BIN=./backmux-test bash tests/test_shim_tunnel.sh
	@BACKMUX_SHIM_BIN=./backmux-shim BACKMUX_TEST_BIN=./backmux-test bash tests/test_agent_auth_approval.sh
	@$(MAKE) history-test
	@$(MAKE) shim-oauth-test
	@$(MAKE) home-test
	@$(MAKE) screen-test
	@$(MAKE) marks-test
	@$(MAKE) lines-test
	@$(MAKE) crt-frame-test
	@$(MAKE) folder-browser-test
	@$(MAKE) fx-test
	@$(MAKE) viewer-test
	@bash tests/test_version_makefile.sh
	@bash tests/test_release_installer.sh
	@$(MAKE) test-040

# The screen layer without the renderer and the recording frame.
SCREEN_TEST_SRCS := src/screen/screen.c src/screen/snapshot_text.c src/screen/screen_hooks.c src/screen/marks.c src/screen/links.c src/screen/snapshot_format.c
screen-test: tests/screen_test.c $(SCREEN_TEST_SRCS) src/console/compose.c src/console/overlay.h src/console/mux_utf8.h src/term/line.c $(wildcard include/backmux/*.h) $(VTERM_OBJS)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) $(CFLAGS) $(LDFLAGS) -o screen-test tests/screen_test.c $(SCREEN_TEST_SRCS) src/console/compose.c src/term/line.c $(VTERM_OBJS) -lpthread
	@./screen-test

lines-test: tests/lines_test.c src/screen/lines.c include/backmux/screen.h
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) $(CFLAGS) $(LDFLAGS) -o lines-test tests/lines_test.c src/screen/lines.c
	@./lines-test

crt-frame-test: tests/crt_frame_test.c src/viewer/crt_frame.c src/viewer/crt_frame.h include/backmux/config.h
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) -Isrc/viewer $(CFLAGS) $(LDFLAGS) -o crt-frame-test tests/crt_frame_test.c src/viewer/crt_frame.c -lm
	@./crt-frame-test

folder-browser-test: tests/folder_browser_test.c src/console/folder_browser.c src/console/folder_browser_input.c src/console/folder_browser.h src/console/mux_field.c src/console/mux_field.h src/console/mux_utf8.h src/store/settings.c src/core/fs.c src/core/util.c src/core/json.c src/core/validate.c include/backmux/config.h
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) -Isrc/console $(CFLAGS) $(LDFLAGS) -o folder-browser-test tests/folder_browser_test.c src/console/folder_browser.c src/console/folder_browser_input.c src/console/mux_field.c src/store/settings.c src/core/fs.c src/core/util.c src/core/json.c src/core/validate.c
	@./folder-browser-test

FX_SRCS := $(wildcard src/console/fx*.c) src/console/mux_fx_sky.c
FX_SCREEN := $(TEST_OBJ)/screen/render.o $(TEST_OBJ)/screen/render_png.o $(patsubst src/%.c,$(TEST_OBJ)/%.o,$(SCREEN_TEST_SRCS)) $(VTERM_OBJS)
fx-test: tests/fx_test.c tests/fx_water_test.c src/console/mux_fx_sky.h $(FX_SCREEN) $(CORE_LIB) crates/backmux-core/include/backmux_weather.h $(FX_SRCS) src/console/fx.h src/console/fx_internal.h include/backmux/screen.h
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) -Isrc/console $(CFLAGS) $(LDFLAGS) -o fx-test tests/fx_test.c tests/fx_water_test.c $(FX_SRCS) $(FX_SCREEN) $(CORE_LIB) $(TH_SYSLIBS)
	@./fx-test

network-test: tests/network_test.c src/store/networks.c src/store/settings.c src/core/fs.c src/core/util.c src/core/json.c src/core/validate.c $(DEFAULT_ALLOW_GEN) include/backmux/network.h
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) $(CFLAGS) $(LDFLAGS) -o network-test tests/network_test.c src/store/networks.c src/store/settings.c src/core/fs.c src/core/util.c src/core/json.c src/core/validate.c $(DEFAULT_ALLOW_GEN)
	@./network-test

$(TEST_OBJ)/history-sync.o: src/runtime/shim_apply.c
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) $(DEPFLAGS) $(CFLAGS) -Dfsync=history_test_sync -c -o $@ $<

# Keep Rust's application entry. The fixture supplies the CLI callback and
# injects a sync failure into the relay without depending on dead stripping.
HISTORY_OBJS := $(filter-out $(TEST_OBJ)/cli/main.o $(TEST_OBJ)/runtime/shim_apply.o,$(TEST_OBJS))
history-test: tests/history_test.c $(TEST_OBJ)/history-sync.o $(HISTORY_OBJS) $(APP_LIB) $(TH_LIB)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) -Isrc/runtime $(CFLAGS) $(LDFLAGS) -o $(TEST_OBJ)/history-test $< $(TEST_OBJ)/history-sync.o $(HISTORY_OBJS) $(APP_LIB) $(TH_LIBS)
	@bin="$$PWD/$(TEST_OBJ)/history-test"; dir=$$(mktemp -d) || exit 1; trap 'rm -rf "$$dir"' EXIT; (cd "$$dir" && "$$bin")

shim-oauth-test: tests/shim_oauth_test.c src/runtime/shim_oauth.c src/link/link.c src/platform/open_url.c $(CORE_LIB)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) -Isrc/runtime $(CFLAGS) $(LDFLAGS) -o shim-oauth-test tests/shim_oauth_test.c src/runtime/shim_oauth.c src/link/link.c src/platform/open_url.c $(CORE_LIB) $(TH_SYSLIBS)
	@./shim-oauth-test

home-test: tests/home_test.c src/platform/paths.c src/core/util.c src/core/json.c $(wildcard include/backmux/*.h)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) $(CFLAGS) $(LDFLAGS) -o home-test tests/home_test.c src/platform/paths.c src/core/util.c src/core/json.c
	@./home-test

marks-test: tests/marks_test.c $(SCREEN_TEST_SRCS) $(wildcard include/backmux/*.h) $(VTERM_OBJS)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) $(CFLAGS) $(LDFLAGS) -o marks-test tests/marks_test.c $(SCREEN_TEST_SRCS) $(VTERM_OBJS) -lpthread
	@./marks-test

# The legacy viewer harness exercises a plain text log without libth.
VIEWER_SRCS := $(filter-out src/viewer/archive%.c src/viewer/crt_frame.c,$(wildcard src/viewer/*.c))
# The viewer takes one thing from another layer: how an id is shown (core).
VIEWER_CORE := src/core/util.c src/core/json.c
viewer-test: tests/viewer_filter_test.c $(VIEWER_SRCS) $(VIEWER_CORE) src/viewer/viewer.h src/viewer/profile.h $(wildcard include/backmux/*.h)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) -Isrc/viewer $(CFLAGS) $(LDFLAGS) -o viewer-test tests/viewer_filter_test.c $(VIEWER_SRCS) $(VIEWER_CORE) -lm
	@./viewer-test

# The log viewer on a file, for the suite to drive (tests/test_viewer.sh).
viewer-demo: tests/viewer_demo.c $(VIEWER_SRCS) $(VIEWER_CORE) src/viewer/viewer.h src/viewer/profile.h $(wildcard include/backmux/*.h)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) -Isrc/viewer $(CFLAGS) $(LDFLAGS) -o viewer-demo tests/viewer_demo.c $(VIEWER_SRCS) $(VIEWER_CORE) -lm

# Use the test binary so root-run tests honor BACKMUX_TEST_SYSTEM_STATE_DIR
# instead of writing into the real system store.
test-040: backmux-test
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_040_dockerish.sh

print-version:
	@printf '%s\n' '$(VERSION)'

check: test

# Local CI checks: default-link and dynamic -Werror builds, regression tests,
# ASan/UBSan, cppcheck, and dependency lint. Platform linking differs and
# missing tools are reported; separate CI lanes are described in docs/CI-PARITY.md.
ci:
	@bash scripts/ci.sh

# Layer dependency-direction lint, shared verbatim with the GitHub CI job.
lint:
	@bash scripts/lint_layers.sh
	@bash scripts/lint_lines.sh

-include $(wildcard $(OBJ)/*.d $(OBJ)/*/*.d $(TEST_OBJ)/*.d $(TEST_OBJ)/*/*.d)

clean:
	rm -f backmux backmux-dynamic backmux-test backmux-shim screen-test marks-test lines-test crt-frame-test folder-browser-test fx-test network-test viewer-test viewer-demo shim-oauth-test home-test
	rm -rf obj obj-test gen

.PHONY: all clean install test test-040 check ci lint screen-test marks-test lines-test crt-frame-test folder-browser-test fx-test network-test viewer-test shim-oauth-test history-test home-test print-version

$(OBJ)/cli/main.o $(OBJ)/runtime/commands.o $(TEST_OBJ)/cli/main.o $(TEST_OBJ)/runtime/commands.o: $(VERSION_STAMP)
