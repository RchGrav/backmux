#!/usr/bin/env bash
# Enforce the layered architecture's dependency direction: no lower-layer source
# or header may include a higher-layer header. Single source of truth, called by
# the GitHub CI `layer-dependencies` job, by scripts/ci.sh, and by `make lint`.
set -eu
cd "$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"

fail=0
viol() {
  if grep -rlE "#include \"backmux/($2)\\.h\"" $1 2>/dev/null; then
    echo "DAG violation in: $1 (forbidden include of: $2)"
    fail=1
  fi
}
viol "src/core include/backmux/core.h"                                          'platform|store|term|console|access|runtime|cli|sandbox'
viol "src/sandbox include/backmux/sandbox.h"                                    'platform|store|term|console|access|runtime|cli'
viol "src/screen include/backmux/screen.h"                                      'platform|store|term|console|access|runtime|cli'
viol "src/viewer include/backmux/log_viewer.h"                                  'platform|store|term|console|access|runtime|cli'
viol "src/link include/backmux/link.h"                                          'platform|store|term|console|access|runtime|cli|shim'
viol "src/shim"                                                                 'store|access|runtime|cli'
viol "src/platform include/backmux/platform.h"                                  'store|term|console|access|runtime|cli'
viol "src/store include/backmux/store.h"                                        'term|console|access|runtime|cli'
viol "src/term include/backmux/term.h"                                          'console|access|runtime|cli'
viol "src/console include/backmux/console.h include/backmux/console_internal.h" 'access|runtime|cli'
viol "src/access include/backmux/access.h"                                      'runtime|cli'
viol "src/runtime include/backmux/runtime.h include/backmux/runtime_internal.h" 'cli'

# The remote shim is a separate executable. Only the application uses Rust main.
if grep -nE '^[[:space:]]*int[[:space:]]+main[[:space:]]*[(]' src/*.c src/*/*.c 2>/dev/null |
   grep -v '^src/shim/'; then
  echo "The Backmux entry point belongs in crates/backmux-app."
  fail=1
fi
if grep -nE '(^|[^[:alnum:]_])(p?poll|p?select)[[:space:]]*[(]' src/console/mux.c; then
  echo "The compositor waits for events in crates/backmux-app."
  fail=1
fi

if [ "$fail" -ne 0 ]; then
  echo "layer dependency direction: VIOLATIONS found" >&2
  exit 1
fi
echo "layer dependency direction: clean"
