#!/usr/bin/env bash
# Enforce Backmux specification integrity, harness entrypoint wiring,
# crates/libth's 500-line ceiling, and shrink-only event-driven / bounded-channel
# ratchets (AGENTS.md). Portable across GNU Linux and macOS BSD awk/grep.
set -euo pipefail
cd "$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"

allow="scripts/lint_architecture.allow"
fail=0

err() {
  echo "lint_architecture: $*" >&2
  fail=1
}

require_file() {
  local f="$1"
  if [ ! -s "$f" ]; then
    err "missing or empty required file: $f"
    return 1
  fi
  return 0
}

require_text() {
  local f="$1" needle="$2"
  if [ -f "$f" ] && ! grep -qF -- "$needle" "$f"; then
    err "$f must reference '$needle' (AGENTS.md)"
  fi
}

# 1. Specification and agent-entrypoint integrity.
for f in \
  AGENTS.md \
  CLAUDE.md \
  GEMINI.md \
  .github/copilot-instructions.md \
  crates/libth/AGENTS.md \
  docs/general-spec.md \
  docs/pinotcord-spec.md \
  docs/harness-intelligence-spec.md \
  docs/harness-deep-research-prompt.md \
  crates/libth/PINOT5.md \
  docs/index.md; do
  require_file "$f" || true
done

require_text "AGENTS.md" "# Authoritative specifications"
require_text "AGENTS.md" "docs/general-spec.md"
require_text "AGENTS.md" "docs/pinotcord-spec.md"
require_text "AGENTS.md" "crates/libth/PINOT5.md"
require_text "AGENTS.md" "docs/harness-intelligence-spec.md"

for f in CLAUDE.md GEMINI.md .github/copilot-instructions.md; do
  require_text "$f" "AGENTS.md"
  require_text "$f" "crates/libth/AGENTS.md"
  require_text "$f" "# Authoritative specifications"
done

require_text "crates/libth/AGENTS.md" "PINOT5.md"
require_text "crates/libth/AGENTS.md" "../../docs/pinotcord-spec.md"

require_text "docs/index.md" "general-spec.md"
require_text "docs/index.md" "pinotcord-spec.md"
require_text "docs/index.md" "harness-intelligence-spec.md"
require_text "docs/index.md" "harness-deep-research-prompt.md"

# 2. crates/libth 500-line hard ceiling (AGENTS.md / crates/libth/AGENTS.md).
libth_files() {
  if [ -e "crates/libth/.git" ]; then
    git -C crates/libth ls-files --cached --others --exclude-standard -- '*.rs' '*.h' |
      awk '{ print "crates/libth/" $0 }'
  else
    find crates/libth/src crates/libth/include crates/libth/tests crates/libth/examples \
      -type f \( -name '*.rs' -o -name '*.h' \) 2>/dev/null
  fi
}

while IFS= read -r f; do
  [ -f "$f" ] || continue
  n=$(wc -l <"$f" | tr -d '[:space:]')
  if [ "$n" -gt 500 ]; then
    err "$f has $n lines; crates/libth limit is 500 (crates/libth/AGENTS.md)"
  fi
done < <(libth_files)

# 3. Enumerate production Rust and C source files.
allow_ceiling() {
  local cat="$1" path="$2"
  awk -v c="$cat" -v p="$path" '$1 == c && $3 == p { print $2; found=1; exit } END { if (!found) print 0 }' "$allow"
}

is_prod_rust() {
  case "$1" in
    */tests.rs|*/tests_*.rs|*/*_test.rs|*/*_tests.rs|*/tests/*) return 1 ;;
    *) return 0 ;;
  esac
}

prod_rust_files() {
  if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    git ls-files --cached --others --exclude-standard -- 'crates/*/src/*.rs' 'crates/*/src/**/*.rs'
  else
    find crates -path '*/src/*.rs' -type f 2>/dev/null
  fi
  if [ -e "crates/libth/.git" ]; then
    git -C crates/libth ls-files --cached --others --exclude-standard -- 'src/*.rs' 'src/**/*.rs' |
      awk '{ print "crates/libth/" $0 }'
  else
    find crates/libth/src -type f -name '*.rs' 2>/dev/null
  fi
}

prod_c_files() {
  if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    git ls-files --cached --others --exclude-standard -- 'src/*.c' 'src/**/*.c'
  else
    find src -type f -name '*.c' 2>/dev/null
  fi
}

# Strip // comments and stop at a top-level #[cfg(test)] block in Rust files.
count_rust_pattern() {
  local f="$1" pat="$2"
  awk -v pat="$pat" '
    /^[[:space:]]*#\[cfg\(test\)\]/ { exit }
    {
      line = $0
      sub(/\/\/.*/, "", line)
      if (line ~ pat) count++
    }
    END { print count + 0 }
  ' "$f"
}

# Strip // comments in C files before matching.
count_c_pattern() {
  local f="$1" pat="$2"
  awk -v pat="$pat" '
    {
      line = $0
      sub(/\/\/.*/, "", line)
      if (line ~ pat) count++
    }
    END { print count + 0 }
  ' "$f"
}

check_ratchet() {
  local cat="$1" f="$2" count="$3" rule="$4"
  local ceil
  ceil=$(allow_ceiling "$cat" "$f")
  if [ "$count" -gt "$ceil" ]; then
    err "$f has $count $cat occurrence(s) (ceiling $ceil): $rule"
  elif [ "$ceil" -gt 0 ] && [ "$count" -lt "$ceil" ]; then
    err "$f has $count $cat occurrence(s), below allowlist ceiling $ceil: lower or remove its entry in $allow"
  fi
}

seen_rust=$(mktemp)
seen_c=$(mktemp)
trap 'rm -f "$seen_rust" "$seen_c"' EXIT

while IFS= read -r f; do
  [ -f "$f" ] || continue
  is_prod_rust "$f" || continue
  if grep -qxF -- "$f" "$seen_rust"; then continue; fi
  printf '%s\n' "$f" >>"$seen_rust"

  iv=$(count_rust_pattern "$f" 'time::interval[[:space:]]*\\(')
  if [ "$iv" -gt 0 ]; then
    err "$f has $iv tokio::time::interval call(s): periodic polling timers are banned in production code (AGENTS.md)"
  fi

  ub=$(count_rust_pattern "$f" 'unbounded_channel')
  check_ratchet "unbounded_channel" "$f" "$ub" "use bounded channels with justified capacity (AGENTS.md)"

  rs=$(count_rust_pattern "$f" 'thread::sleep[[:space:]]*\\(')
  check_ratchet "rust_sleep" "$f" "$rs" "use event-driven waits instead of thread::sleep (AGENTS.md)"
done < <(prod_rust_files)

while IFS= read -r f; do
  [ -f "$f" ] || continue
  if grep -qxF -- "$f" "$seen_c"; then continue; fi
  printf '%s\n' "$f" >>"$seen_c"

  cs=$(count_c_pattern "$f" '(^|[^[:alnum:]_])(nano|u)?sleep[[:space:]]*\\(')
  check_ratchet "c_sleep" "$f" "$cs" "use event-driven waits instead of sleep/usleep/nanosleep (AGENTS.md)"
done < <(prod_c_files)

# Verify every allowlist entry still points to an existing file.
while read -r cat ceil path; do
  case "${cat:-}" in ''|\#*) continue ;; esac
  if [ ! -f "$path" ]; then
    err "allowlist entry $cat $ceil $path does not exist: remove it from $allow"
  fi
done <"$allow"

if [ "$fail" -eq 0 ]; then
  echo "architecture and specification invariants: clean"
fi
exit "$fail"
