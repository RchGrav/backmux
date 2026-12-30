#!/usr/bin/env bash
# Link the real scrollback, loader and LiveRows code; SAN=1 selects isolated
# sanitizer objects using the project's existing build rules. Set
# SCROLL_CACHE_CASE=prewarm for just the attach and first-wheel checks.
set -euo pipefail
cd "$(dirname "$0")/.."
make --no-print-directory -j"${BACKMUX_TEST_JOBS:-8}" -f Makefile -f - scroll-cache-test <<'MAKE'
SCROLL_CACHE_OBJS := $(filter-out $(TEST_OBJ)/cli/main.o,$(TEST_OBJS))
SCROLL_CHUNKS := $(dir $(TH_LIB))examples/scroll_copy_chunks
$(SCROLL_CHUNKS): crates/libth/examples/scroll_copy_chunks.rs $(TH_LIB)
	$(CARGO_ENV) $(CARGO) build --locked --profile $(CARGO_PROFILE) --target-dir $(TH_TARGET_DIR) -p libth $(TH_TARGET_FLAG) $(TH_FEAT_CARGOFLAGS) $(TH_CARGOFLAGS) --example scroll_copy_chunks
.PHONY: scroll-cache-test
scroll-cache-test: $(SCROLL_CHUNKS) $(SCROLL_CACHE_OBJS) $(APP_LIB) $(TH_LIB)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) -Isrc/console $(CFLAGS) $(LDFLAGS) -o $(TEST_OBJ)/scroll-cache-test tests/scroll_cache_test.c $(SCROLL_CACHE_OBJS) $(APP_LIB) $(TH_LIBS)
	@root=$$(mktemp -d); trap 'rm -rf "$$root"' EXIT; cd "$$root" && "$(CURDIR)/$(SCROLL_CHUNKS)" && "$(CURDIR)/$(TEST_OBJ)/scroll-cache-test" $(SCROLL_CACHE_CASE)
MAKE
