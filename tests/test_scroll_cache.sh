#!/usr/bin/env bash
# Link the real scrollback, loader and LiveRows code; SAN=1 selects isolated
# sanitizer objects using the project's existing build rules.
set -euo pipefail
cd "$(dirname "$0")/.."
make --no-print-directory -j"${BACKMUX_TEST_JOBS:-8}" -f Makefile -f - scroll-cache-test <<'MAKE'
SCROLL_CACHE_OBJS := $(filter-out $(TEST_OBJ)/cli/main.o,$(TEST_OBJS))
.PHONY: scroll-cache-test
scroll-cache-test: $(SCROLL_CACHE_OBJS) $(APP_LIB) $(TH_LIB)
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) -Isrc/console $(CFLAGS) $(LDFLAGS) -o $(TEST_OBJ)/scroll-cache-test tests/scroll_cache_test.c $(SCROLL_CACHE_OBJS) $(APP_LIB) $(TH_LIBS)
	@root=$$(mktemp -d); trap 'rm -rf "$$root"' EXIT; cd "$$root" && "$(CURDIR)/$(TEST_OBJ)/scroll-cache-test" $(SCROLL_CACHE_CASE)
MAKE
