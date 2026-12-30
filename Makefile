CC ?= cc
CARGO ?= cargo
PREFIX ?= /usr/local
BINDIR ?= $(PREFIX)/bin
CPPFLAGS ?=
EXTRA_CPPFLAGS ?=
CFLAGS ?= -std=c11 -Wall -Wextra -Wpedantic -Werror -O2
LDFLAGS ?=
UNAME_S := $(shell uname -s)
ifeq ($(UNAME_S),Darwin)
STATIC_LDFLAGS ?=
else
STATIC_LDFLAGS ?= -static
endif
TEST_LDFLAGS ?=
# Skip eager version/compiler shell probes for pure lint/clean invocations.
ifneq ($(and $(MAKECMDGOALS),$(if $(filter-out lint clean,$(MAKECMDGOALS)),,1)),)
SKIP_BUILD_PROBES := 1
endif
ifeq ($(SKIP_BUILD_PROBES),)
VERSION_BASE ?= $(shell bash .github/scripts/resolve_version.sh --base 2>/dev/null || printf dev)
VERSION ?= $(shell if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then git describe --tags --exact-match --dirty 2>/dev/null || printf '%s-%s%s\n' "$(VERSION_BASE)" "$$(git rev-parse --short HEAD)" "$$(git diff --quiet 2>/dev/null || echo -dirty)"; else printf '%s\n' "$(VERSION_BASE)"; fi)
endif
VERSION_CPPFLAG := -DBACKMUX_BUILD_VERSION=\"$(VERSION)\"
# All profiles (default, size, sanitizer) keep separate object, dependency,
# generated-source, and linked-binary trees so switching never requires clean.
OBJ_SUFFIX ?= $(if $(filter 1,$(SAN)),-san)
# Keep the selected archive and linked executable in the same profile.
# This also handles switching back to a cached archive older than the last link.
CARGO_PROFILE ?= $(if $(filter 1,$(RELEASE_SIZE))$(filter install release,$(MAKECMDGOALS)),release,dev-fast)
PROFILE_DIR := $(if $(filter 1,$(RELEASE_SIZE)),/profiles/size$(if $(filter-out release,$(CARGO_PROFILE)),/$(CARGO_PROFILE)),$(if $(filter-out dev-fast,$(CARGO_PROFILE)),/profiles/$(CARGO_PROFILE)))
OBJ := obj$(OBJ_SUFFIX)$(PROFILE_DIR)
TEST_OBJ := obj-test$(OBJ_SUFFIX)$(PROFILE_DIR)
GEN := gen$(OBJ_SUFFIX)$(PROFILE_DIR)
# Rebuild the version objects when the version changes in this profile.
VERSION_STAMP := $(OBJ)/version.stamp
ifeq ($(SKIP_BUILD_PROBES),)
$(shell mkdir -p $(OBJ); [ "$$(cat $(VERSION_STAMP) 2>/dev/null)" = '$(VERSION)' ] || printf '%s\n' '$(VERSION)' > $(VERSION_STAMP))
endif

VARIANT ?= full
ifeq ($(VARIANT),mux)
FEAT_AI ?= 0
else ifeq ($(VARIANT),slim)
FEAT_AI ?= 0
FEAT_WEB ?= 0
FEAT_MONTY ?= 0
FEAT_FX ?= 0
FEAT_PLAYER ?= 0
endif
FEAT_AI ?= 1
FEAT_WEB ?= 1
FEAT_MONTY ?= 1
FEAT_FX ?= 1
FEAT_PLAYER ?= 1
BM_FEAT_TAG := $(FEAT_AI)$(FEAT_WEB)$(FEAT_MONTY)$(FEAT_FX)$(FEAT_PLAYER)
BM_FEAT_SUFFIX := $(if $(filter 11111,$(BM_FEAT_TAG)),,-f$(BM_FEAT_TAG))
BM_COMMA := ,
BM_EMPTY :=
BM_SPACE := $(BM_EMPTY) $(BM_EMPTY)
BM_APP_FEATS := $(strip $(if $(filter 1,$(FEAT_AI)),ai) $(if $(filter 1,$(FEAT_WEB)),web) $(if $(filter 1,$(FEAT_MONTY)),monty) $(if $(filter 1,$(FEAT_FX)),fx) $(if $(filter 1,$(FEAT_PLAYER)),player))
TH_FEAT_CARGOFLAGS := --no-default-features --features log-filter$(if $(filter 1,$(FEAT_PLAYER)),$(BM_COMMA)player)
APP_FEAT_CARGOFLAGS := --no-default-features --features $(if $(BM_APP_FEATS),$(subst $(BM_SPACE),$(BM_COMMA),$(BM_APP_FEATS)),api-core)
CORE_FEAT_CARGOFLAGS := $(APP_FEAT_CARGOFLAGS)

CARGO_PROFILE_DIR := $(if $(filter dev,$(CARGO_PROFILE)),debug,$(CARGO_PROFILE))
TH_TARGET_DIR ?= $(if $(filter 1,$(RELEASE_SIZE)),target/release-size,target)$(BM_FEAT_SUFFIX)
ifeq ($(RELEASE_SIZE),1)
override CFLAGS += -Oz -ffunction-sections -fdata-sections
ifneq ($(UNAME_S),Darwin)
override LDFLAGS += -s
endif
export CARGO_PROFILE_RELEASE_OPT_LEVEL := z
export CARGO_PROFILE_RELEASE_LTO := fat
export CARGO_PROFILE_RELEASE_CODEGEN_UNITS := 1
endif
SAN_FLAG := -fsanitize=address,undefined
ifeq ($(SAN),1)
override CFLAGS := $(filter-out -O2 -O3 -Oz -Os -O1 -g $(SAN_FLAG),$(CFLAGS)) -O1 -g $(SAN_FLAG)
override LDFLAGS := $(filter-out $(SAN_FLAG),$(LDFLAGS)) $(SAN_FLAG)
override TEST_LDFLAGS := $(filter-out $(SAN_FLAG),$(TEST_LDFLAGS)) $(SAN_FLAG)
override STATIC_LDFLAGS :=
endif

# Every translation unit. wildcard is portable in GNU make; one glob per layer
# directory (GNU make has no portable recursive **). Rust supplies main.
SRCS := $(wildcard src/*.c) \
        $(wildcard src/core/*.c) \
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
SHIM_SRCS := $(wildcard src/shim/*.c) $(wildcard src/link/*.c) $(wildcard src/core/*.c) \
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
# The shims a --host launch copies to a remote machine, embedded: the one
# built here, and those for other systems and processors in remote-builds/
# (scripts/build_remote_builds.sh makes them). The shim built here is named
# by the compiler's target, so a cross build does not name it for this
# machine. BUILD_SHIM=0 embeds remote-builds/ alone, as releases do: every
# release target then carries the same shims, each built static.
BUILD_SHIM ?= 1
ifeq ($(SKIP_BUILD_PROBES),)
SHIM_TRIPLE := $(shell $(CC) -dumpmachine 2>/dev/null)
SHIM_ARCH := $(firstword $(subst -, ,$(SHIM_TRIPLE)) $(shell uname -m))
SHIM_ARCH := $(patsubst arm64,aarch64,$(patsubst amd64,x86_64,$(SHIM_ARCH)))
SHIM_OS := $(if $(findstring linux,$(SHIM_TRIPLE)),linux,$(if $(findstring apple,$(SHIM_TRIPLE)),darwin,$(shell uname -s | tr A-Z a-z)))
SHIM_SYSTEM := $(SHIM_OS)-$(SHIM_ARCH)
endif
HOST_SHIM_GZ := $(GEN)/shim/$(SHIM_SYSTEM).gz
ifeq ($(BUILD_SHIM),0)
REMOTE_BUILDS := $(sort $(wildcard remote-builds/*.gz))
else
REMOTE_BUILDS := $(HOST_SHIM_GZ) $(filter-out remote-builds/$(SHIM_SYSTEM).gz,$(sort $(wildcard remote-builds/*.gz)))
endif
REMOTE_GEN := $(GEN)/remote_embed.c
STRIP ?= strip

OBJS      := $(patsubst src/%.c,$(OBJ)/%.o,$(SRCS)) $(OBJ)/gen/help_text.o $(OBJ)/gen/remote_embed.o $(VTERM_OBJS)
SHIM_OBJS := $(patsubst src/%.c,$(OBJ)/%.o,$(SHIM_SRCS)) $(VTERM_OBJS)
TEST_OBJS := $(patsubst src/%.c,$(TEST_OBJ)/%.o,$(SRCS)) $(TEST_OBJ)/gen/help_text.o $(TEST_OBJ)/gen/remote_embed.o $(VTERM_OBJS)

# libth, the terminal history library (crates/libth, Rust): what the broker
# records a terminal's screen with (src/console/record.c) and playback reads.
# It is its own repository (https://github.com/RchGrav/libth), checked out at
# crates/libth as a git submodule. cargo builds it as a static library,
# linked into every backmux; th.h is its C interface. TH_SYSLIBS is what Rust's standard library takes from the
# system (cargo rustc -- --print native-static-libs names them).
TH_TARGET ?=
TH_CARGOFLAGS ?=
TH_TARGET_FLAG := $(if $(TH_TARGET),--target $(TH_TARGET))
TH_LIB := $(TH_TARGET_DIR)/$(if $(TH_TARGET),$(TH_TARGET)/)$(CARGO_PROFILE_DIR)/libth.a
# A module may introduce a directory at any depth. Include every source
# so a change in a nested module reaches Cargo before the final link.
rust_sources = $(wildcard $(1)/*.rs) $(foreach dir,$(wildcard $(1)/*/),$(call rust_sources,$(patsubst %/,%,$(dir))))
TH_SRCS := crates/libth/build.rs $(call rust_sources,crates/libth/src) $(wildcard crates/libth/web/*) crates/libth/Cargo.toml Cargo.toml Cargo.lock
CORE_LIB := $(TH_TARGET_DIR)/$(if $(TH_TARGET),$(TH_TARGET)/)$(CARGO_PROFILE_DIR)/libbackmux.a
CORE_SRCS := WORKFLOW.md scripts/symphony_continuation.txt scripts/symphony_skills.py scripts/symphony_pr_body.py scripts/symphony_media.py scripts/symphony_remote.py third_party/symphony/pull_request_template.md $(wildcard third_party/symphony/.codex/skills/*/*) third_party/symphony/LICENSE third_party/symphony/NOTICE crates/backmux/build.rs crates/backmux/assets/font_pack.zst web/embedded/desktop.js $(wildcard scripts/recipes/*.py) crates/backmux/src/api/actions.json $(call rust_sources,crates/backmux/src) crates/backmux/Cargo.toml $(TH_SRCS)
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

INCLUDES := -Iinclude -Ithird_party/libvterm/include -Icrates/libth/include -Icrates/backmux/include
ALL_CPPFLAGS := $(CPPFLAGS) $(EXTRA_CPPFLAGS) $(INCLUDES) $(VERSION_CPPFLAG)
TEST_CPPFLAGS := -DBACKMUX_TESTING -DBACKMUX_BOOT_ID_PATH='"/tmp/backmux_test_boot_id"'
# Each object records the headers it read ($(OBJ)/x.d), so editing a header
# (backmux_font.h, console.h, ...) rebuilds what uses it; objects also depend on
# this Makefile, so changed build rules (or objects from before .d files)
# rebuild once.
DEPFLAGS := -MMD -MP

all: backmux

# A clone made without --recurse-submodules has an empty crates/libth, and
# cargo's error (a missing manifest) does not say why.
crates/libth/Cargo.toml:
	@echo 'backmux: crates/libth is empty. libth is a git submodule: run "git submodule update --init --recursive".' >&2
	@exit 1

.PHONY: check-rust
check-rust: crates/libth/Cargo.toml
	@sh scripts/check_rust.sh $(filter +%,$(CARGO))

# Check the application build. The archive tests substitute their own
# inputs and Cargo command in a snapshot without any manifests.
ifneq ($(filter crates/backmux-app/Cargo.toml,$(APP_SRCS)),)
$(sort $(OBJS) $(TEST_OBJS) $(SHIM_OBJS)) $(APP_LIB).started $(TH_LIB).started: | check-rust
endif

# Cargo shares GNU Make's jobserver. The + prefix keeps its descriptors open.
# Keep -n, -q and -t from starting Cargo when only inspecting the build.
# libth builds its player bundle on the host, even when CC targets a remote machine.
CARGO_ENV := env -u CFLAGS
ifneq ($(TH_TARGET),)
CARGO_ENV += HOST_CC=$(or $(HOST_CC),cc)
endif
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
	$$(CARGO_ENV) $$(CARGO) build --locked --profile $$(CARGO_PROFILE) --target-dir $$(TH_TARGET_DIR) -p $(2) $$(TH_TARGET_FLAG) $$($(1)_FEAT_CARGOFLAGS) $$(TH_CARGOFLAGS)
	@test -f $$($(1)_LIB) && mv -f $$@.tmp $$@

# Cargo can replace the archive while Make updates its prerequisite.
# Restat it before comparing the archive with the linked binary.
$$($(1)_LIB): $$($(1)_LIB).started FORCE
	@test -f $$@
endif
endef

$(eval $(call cargo_archive,TH,libth))
$(eval $(call cargo_archive,APP,backmux-app))
$(eval $(call cargo_archive,CORE,backmux))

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
backmux backmux-dynamic backmux-test backmux-shim viewer-demo: %: $(OBJ)/bin/% FORCE
	@if [ ! -x "$@" ] || ! cmp -s "$<" "$@"; then \
		file=$$(mktemp "$@.XXXXXXXX") || exit 1; \
		trap 'rm -f "$$file"' EXIT; \
		cp -p "$<" "$$file" && mv -f "$$file" "$@"; \
	fi

.PHONY: release
release: backmux

install: backmux
	install -d "$(DESTDIR)$(BINDIR)"
	install -m 0755 backmux "$(DESTDIR)$(BINDIR)/backmux"
	install -d "$(DESTDIR)$(PREFIX)/share/licenses/backmux"
	install -m 0644 crates/backmux/src/weather/scene/stars.LICENSE "$(DESTDIR)$(PREFIX)/share/licenses/backmux/"
	install -m 0644 third_party/dejavu/LICENSE "$(DESTDIR)$(PREFIX)/share/licenses/backmux/dejavu.LICENSE"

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

# The suite reads recordings back with these (tests/test_record.sh, test_record_v6.sh).
# Native builds also mirror into target/release/examples/ for existing test scripts.
TH6_TEXT := $(TH_TARGET_DIR)/$(if $(TH_TARGET),$(TH_TARGET)/)$(CARGO_PROFILE_DIR)/examples/th6_text
$(TH6_TEXT): $(TH_SRCS) crates/libth/examples/th6_text.rs
	$(CARGO_ENV) $(CARGO) build --locked --profile $(CARGO_PROFILE) --target-dir $(TH_TARGET_DIR) -p libth $(TH_TARGET_FLAG) --example th6_text
	@if [ -z "$(TH_TARGET)" ] && [ "$@" != "target/release/examples/th6_text" ]; then \
		mkdir -p target/release/examples && \
		tmp=$$(mktemp target/release/examples/.th6_text.XXXXXXXX) && \
		cp -pf "$@" "$$tmp" && mv -f "$$tmp" target/release/examples/th6_text; \
	fi

STREAM_PROBE := $(TH_TARGET_DIR)/$(if $(TH_TARGET),$(TH_TARGET)/)$(CARGO_PROFILE_DIR)/examples/stream_probe
$(STREAM_PROBE): $(TH_SRCS) crates/libth/examples/stream_probe.rs
	$(CARGO_ENV) $(CARGO) build --locked --profile $(CARGO_PROFILE) --target-dir $(TH_TARGET_DIR) -p libth $(TH_TARGET_FLAG) --example stream_probe
	@if [ -z "$(TH_TARGET)" ] && [ "$@" != "target/release/examples/stream_probe" ]; then \
		mkdir -p target/release/examples && \
		tmp=$$(mktemp target/release/examples/.stream_probe.XXXXXXXX) && \
		cp -pf "$@" "$$tmp" && mv -f "$$tmp" target/release/examples/stream_probe; \
	fi

th6_text: $(TH6_TEXT)
stream_probe: $(STREAM_PROBE)

UNIT_C_TESTS := history-test shim-oauth-test home-test screen-test marks-test lines-test crt-frame-test folder-browser-test viewer-test
TEST_BUILD_DEPS := $(if $(filter 1,$(BACKMUX_SKIP_BUILD)),,backmux-test backmux-shim viewer-demo $(TH6_TEXT) $(STREAM_PROBE))

test-rust-unit:
	@$(CARGO_ENV) $(CARGO) test --locked -p backmux-app -p backmux

test-unit: test-rust-unit $(UNIT_C_TESTS)

test-fast: lint test-unit

test-backmux: $(TEST_BUILD_DEPS)
	@BACKMUX_TEST_BIN=./backmux-test bash tests/test_backmux.sh

define RUN_TEST_SCRIPTS_PY
import concurrent.futures, os, subprocess, sys, tempfile, time
root = os.getcwd()
bm = os.path.abspath(os.environ.get("BACKMUX_TEST_BIN", os.path.join(root, "backmux-test")))
shim = os.path.abspath(os.environ.get("BACKMUX_SHIM_BIN", os.path.join(root, "backmux-shim")))
prof = sys.argv[1]
jobs = int(os.environ.get("BACKMUX_TEST_JOBS") or os.cpu_count() or 4)
tmp_base = "/tmp" if os.access("/tmp", os.W_OK) else None
cases = [
    ("terminal-history", ["experiments/terminal-history/run.sh", "--capture", "--strict"], {"BACKMUX_TEST_BIN": bm, "CARGO_PROFILE": prof}),
    ("test_screen_control", ["bash", "tests/test_screen_control.sh"], {"BACKMUX_TEST_BIN": bm}),
    ("test_run_latency", ["bash", "tests/test_run_latency.sh"], {"BACKMUX_TEST_BIN": bm}),
    ("test_export_crt", ["bash", "tests/test_export_crt.sh"], {"BACKMUX_TEST_BIN": bm}),
    ("test_export_options", ["bash", "tests/test_export_options.sh"], {"BACKMUX_TEST_BIN": bm}),
    ("test_console_fluitty", ["bash", "tests/test_console_fluitty.sh"], {"BACKMUX_TEST_BIN": bm}),
    ("test_fluitty_s2", ["bash", "tests/test_fluitty_s2.sh"], {"BACKMUX_TEST_BIN": bm}),
    ("test_console_weather", ["bash", "tests/test_console_weather.sh"], {"BACKMUX_TEST_BIN": bm}),
    ("test_last_alt", ["bash", "tests/test_last_alt.sh"], {"BACKMUX_TEST_BIN": bm}),
    ("test_console_capture", ["bash", "tests/test_console_capture.sh"], {"BACKMUX_TEST_BIN": bm}),
    ("test_screenshot_files", ["bash", "tests/test_screenshot_files.sh"], {"BACKMUX_TEST_BIN": bm}),
    ("test_scroll_selection", ["bash", "tests/test_scroll_selection.sh"], {"BACKMUX_TEST_BIN": bm}),
    ("test_scroll_selection_on", ["bash", "tests/test_scroll_selection.sh", "on"], {"BACKMUX_TEST_BIN": bm}),
    ("test_events_step2", ["bash", "tests/test_events_step2.sh"], {"BACKMUX_TEST_BIN": bm, "BACKMUX_SHIM_BIN": shim}),
    ("test_secret", ["bash", "tests/test_secret.sh"], {"BACKMUX_TEST_BIN": bm}),
    ("test_secret_mask_write", ["bash", "tests/test_secret_mask_write.sh"], {"BACKMUX_TEST_BIN": bm}),
    ("test_root", ["bash", "tests/test_root.sh"], {"BACKMUX_TEST_BIN": bm}),
    ("test_agents_panel", ["bash", "tests/test_agents_panel.sh"], {"BACKMUX_TEST_BIN": bm}),
    ("test_changes_panel", ["bash", "tests/test_changes_panel.sh"], {"BACKMUX_TEST_BIN": bm}),
    ("test_project_history", ["bash", "tests/test_project_history.sh"], {"BACKMUX_TEST_BIN": bm}),
    ("test_operator_context", ["bash", "tests/test_operator_context.sh"], {"BACKMUX_TEST_BIN": bm}),
    ("test_terminal_browser", ["python3", "tests/test_terminal_browser.py"], {"BACKMUX_TEST_BIN": bm}),
    ("test_wave2a_ergonomics", ["bash", "tests/test_wave2a_ergonomics.sh"], {"BACKMUX_TEST_BIN": bm}),
    ("test_wave2b_ergonomics", ["bash", "tests/test_wave2b_ergonomics.sh"], {"BACKMUX_TEST_BIN": bm}),
    ("test_wave3a_polish", ["bash", "tests/test_wave3a_polish.sh"], {"BACKMUX_TEST_BIN": bm}),
    ("test_web_panel", ["bash", "tests/test_web_panel.sh"], {"BACKMUX_TEST_BIN": bm}),
    ("test_native_launcher", ["bash", "tests/test_native_launcher.sh"], {"BACKMUX_TEST_BIN": bm}),
    ("test_mcp_http_chat", ["python3", "tests/test_mcp_http_chat.py"], {"BACKMUX_TEST_BIN": bm}),
    ("test_wave6a_agents_vault", ["python3", "tests/test_wave6a_agents_vault.py"], {"BACKMUX_TEST_BIN": bm}),
    ("todo_native_runner", ["python3", "tests/todo_native_runner.py"], {"BACKMUX_TEST_BIN": bm}),
    ("test_shim_tunnel", ["bash", "tests/test_shim_tunnel.sh"], {"BACKMUX_TEST_BIN": bm, "BACKMUX_SHIM_BIN": shim}),
    ("test_agent_auth_approval", ["bash", "tests/test_agent_auth_approval.sh"], {"BACKMUX_TEST_BIN": bm, "BACKMUX_SHIM_BIN": shim}),
    ("test_version_makefile", ["bash", "tests/test_version_makefile.sh"], {}),
    ("test_release_installer", ["bash", "tests/test_release_installer.sh"], {}),
    ("test_040_dockerish", ["bash", "tests/test_040_dockerish.sh"], {"BACKMUX_TEST_BIN": bm}),
]
def run_one(case):
    name, cmd, extra = case
    t0 = time.monotonic()
    with tempfile.TemporaryDirectory(prefix="bmt-", dir=tmp_base) as td:
        env = os.environ.copy()
        env.pop("MAKEFLAGS", None)
        env.pop("MFLAGS", None)
        env["TMPDIR"] = td
        env.update(extra)
        p = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, env=env)
        return name, p.returncode, time.monotonic() - t0, p.stdout
t_all = time.monotonic()
passed = failed = 0
with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, jobs)) as ex:
    for name, rc, dt, out in ex.map(run_one, cases):
        if rc == 0:
            passed += 1
            print(f"[PASS] {name} ({dt:.2f}s)", flush=True)
        else:
            failed += 1
            print(f"[FAIL] {name} (exit {rc}, {dt:.2f}s)", file=sys.stderr, flush=True)
            if out:
                sys.stderr.write(out)
                if not out.endswith("\n"):
                    sys.stderr.write("\n")
                sys.stderr.flush()
print(f"test-scripts: {passed} passed, {failed} failed in {time.monotonic() - t_all:.2f}s")
sys.exit(1 if failed else 0)
endef
export RUN_TEST_SCRIPTS_PY

test-scripts: $(TEST_BUILD_DEPS)
	@BACKMUX_SKIP_BUILD="$(BACKMUX_SKIP_BUILD)" python3 -c "$$RUN_TEST_SCRIPTS_PY" "$(CARGO_PROFILE)"

test: test-unit test-backmux test-scripts

# The screen layer without the renderer and the recording frame.
SCREEN_TEST_SRCS := src/screen/screen.c src/screen/snapshot_text.c src/screen/screen_hooks.c src/screen/marks.c src/screen/links.c src/screen/snapshot_format.c
screen-test: tests/screen_test.c tests/legacy_compose_reference.h $(SCREEN_TEST_SRCS) src/console/compose.c src/console/overlay.h src/console/mux_utf8.h src/term/line.c $(wildcard include/backmux/*.h) $(VTERM_OBJS)
	@mkdir -p $(TEST_OBJ)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) $(CFLAGS) $(LDFLAGS) -o $(TEST_OBJ)/screen-test tests/screen_test.c $(SCREEN_TEST_SRCS) src/console/compose.c src/term/line.c $(VTERM_OBJS) -lpthread
	@./$(TEST_OBJ)/screen-test

lines-test: tests/lines_test.c src/screen/lines.c include/backmux/screen.h
	@mkdir -p $(TEST_OBJ)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) $(CFLAGS) $(LDFLAGS) -o $(TEST_OBJ)/lines-test tests/lines_test.c src/screen/lines.c
	@./$(TEST_OBJ)/lines-test

crt-frame-test: tests/crt_frame_test.c src/viewer/crt_frame.c src/viewer/crt_frame.h include/backmux/config.h
	@mkdir -p $(TEST_OBJ)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) -Isrc/viewer $(CFLAGS) $(LDFLAGS) -o $(TEST_OBJ)/crt-frame-test tests/crt_frame_test.c src/viewer/crt_frame.c -lm
	@./$(TEST_OBJ)/crt-frame-test

folder-browser-test: tests/folder_browser_test.c src/console/folder_browser.c src/console/folder_browser_input.c src/console/folder_browser.h src/console/mux_field.c src/console/mux_field.h src/console/mux_utf8.h src/store/settings.c src/store/atomic.c src/core/fs.c src/core/util.c src/core/json.c src/core/validate.c include/backmux/config.h
	@mkdir -p $(TEST_OBJ)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) -Isrc/console $(CFLAGS) $(LDFLAGS) -o $(TEST_OBJ)/folder-browser-test $(filter %.c,$^)
	@./$(TEST_OBJ)/folder-browser-test

# The weather and FluiTTY unit suites already run under test-rust-unit.
# Keep the focused target available independently and exercise the clean host.
fx-test:
	@$(CARGO_ENV) $(CARGO) test --locked -p backmux-app --lib fluitty
	@$(CARGO_ENV) $(CARGO) test --locked -p backmux-app --lib --no-default-features --features api-core fluitty
	@$(CARGO_ENV) $(CARGO) test --locked -p backmux --lib weather

$(TEST_OBJ)/history-sync.o: src/runtime/shim_apply.c
	@mkdir -p $(dir $@)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) $(DEPFLAGS) $(CFLAGS) -Dfsync=history_test_sync -c -o $@ $<

# Keep Rust's application entry. The fixture supplies the CLI callback and
# injects a sync failure into the relay without depending on dead stripping.
HISTORY_OBJS := $(filter-out $(TEST_OBJ)/cli/main.o $(TEST_OBJ)/runtime/shim_apply.o,$(TEST_OBJS))
history-test: tests/history_test.c $(TEST_OBJ)/history-sync.o $(HISTORY_OBJS) $(APP_LIB) $(TH_LIB)
	@mkdir -p $(TEST_OBJ)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) -Isrc/runtime $(CFLAGS) $(LDFLAGS) -o $(TEST_OBJ)/history-test $< $(TEST_OBJ)/history-sync.o $(HISTORY_OBJS) $(APP_LIB) $(TH_LIBS)
	@bin="$$PWD/$(TEST_OBJ)/history-test"; dir=$$(mktemp -d) || exit 1; trap 'rm -rf "$$dir"' EXIT; (cd "$$dir" && "$$bin")

shim-oauth-test: tests/shim_oauth_test.c src/runtime/shim_oauth.c src/link/link.c src/platform/open_url.c $(CORE_LIB)
	@mkdir -p $(TEST_OBJ)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) -Isrc/runtime $(CFLAGS) $(LDFLAGS) -o $(TEST_OBJ)/shim-oauth-test tests/shim_oauth_test.c src/runtime/shim_oauth.c src/link/link.c src/platform/open_url.c $(CORE_LIB) $(TH_SYSLIBS)
	@./$(TEST_OBJ)/shim-oauth-test

home-test: tests/home_test.c src/platform/paths.c src/core/util.c src/core/json.c $(wildcard include/backmux/*.h)
	@mkdir -p $(TEST_OBJ)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) $(CFLAGS) $(LDFLAGS) -o $(TEST_OBJ)/home-test tests/home_test.c src/platform/paths.c src/core/util.c src/core/json.c
	@./$(TEST_OBJ)/home-test

marks-test: tests/marks_test.c $(SCREEN_TEST_SRCS) $(wildcard include/backmux/*.h) $(VTERM_OBJS)
	@mkdir -p $(TEST_OBJ)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) $(CFLAGS) $(LDFLAGS) -o $(TEST_OBJ)/marks-test tests/marks_test.c $(SCREEN_TEST_SRCS) $(VTERM_OBJS) -lpthread
	@./$(TEST_OBJ)/marks-test

# The legacy viewer harness exercises a plain text log without libth.
VIEWER_SRCS := $(filter-out src/viewer/archive%.c src/viewer/crt_frame.c,$(wildcard src/viewer/*.c))
# The viewer takes one thing from another layer: how an id is shown (core).
VIEWER_CORE := src/core/util.c src/core/json.c
viewer-test: tests/viewer_filter_test.c $(VIEWER_SRCS) $(VIEWER_CORE) src/viewer/viewer.h src/viewer/profile.h $(wildcard include/backmux/*.h)
	@mkdir -p $(TEST_OBJ)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) -Isrc/viewer $(CFLAGS) $(LDFLAGS) -o $(TEST_OBJ)/viewer-test tests/viewer_filter_test.c $(VIEWER_SRCS) $(VIEWER_CORE) -lm
	@./$(TEST_OBJ)/viewer-test

# The log viewer on a file, for the suite to drive (tests/test_viewer.sh).
$(OBJ)/bin/viewer-demo: tests/viewer_demo.c $(VIEWER_SRCS) $(VIEWER_CORE) src/viewer/viewer.h src/viewer/profile.h $(wildcard include/backmux/*.h) Makefile
	@mkdir -p $(dir $@)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) -Isrc/viewer $(CFLAGS) $(LDFLAGS) -o $@ tests/viewer_demo.c $(VIEWER_SRCS) $(VIEWER_CORE) -lm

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
	@git rev-parse --git-dir >/dev/null 2>&1 && [ -z "$$(git config --local --get core.hooksPath || true)" ] && git config --local core.hooksPath .githooks || true
	@bash scripts/lint_layers.sh
	@bash scripts/lint_lines.sh
	@bash scripts/lint_architecture.sh

-include $(wildcard $(OBJ)/*.d $(OBJ)/*/*.d $(TEST_OBJ)/*.d $(TEST_OBJ)/*/*.d)

clean:
	rm -f backmux backmux-dynamic backmux-test backmux-shim screen-test marks-test lines-test crt-frame-test folder-browser-test fx-test viewer-test viewer-demo shim-oauth-test home-test
	rm -rf obj obj-test gen obj-san obj-test-san gen-san $(OBJ) $(TEST_OBJ) $(GEN)

.PHONY: all clean install test test-fast test-unit test-rust-unit test-backmux test-scripts test-040 th6_text stream_probe check ci lint screen-test marks-test lines-test crt-frame-test folder-browser-test fx-test viewer-test shim-oauth-test history-test home-test print-version

$(OBJ)/cli/main.o $(OBJ)/runtime/commands.o $(TEST_OBJ)/cli/main.o $(TEST_OBJ)/runtime/commands.o: $(VERSION_STAMP)
