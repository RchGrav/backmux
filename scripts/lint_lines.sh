#!/usr/bin/env bash
# File size rule (AGENTS.md, "File size"): target 500 lines (±20% buffer:
# start looking to split around 400 lines, hard upper limit 600 lines).
# Why: a file a person or an agent can read whole is one they can change
# safely; past that, a file holds more than one responsibility and its parts
# hide each other.
#
# Files over the limit when the rule began are listed in
# scripts/lint_lines.allow with their size then as a ceiling: they may shrink,
# never grow, and come off the list once split. Generated files (marked "Do not
# edit") and vendored code (third_party/) are not first-party and are skipped.
set -euo pipefail
cd "$(dirname "$0")/.."
LIMIT=600
allow=scripts/lint_lines.allow

if command -v python3 >/dev/null 2>&1; then
  exec python3 - "$LIMIT" "$allow" <<'PY'
import os, re, subprocess, sys

limit = int(sys.argv[1])
allow_path = sys.argv[2]
roots = ["src", "include", "crates", "scripts", "tests", ".github/scripts"]
name_re = re.compile(r"\.(?:c|h|sh|py|rs)$|^Makefile$")

allow = {}
allow_order = []
if os.path.isfile(allow_path):
    with open(allow_path, "r", encoding="utf-8", errors="replace") as fh:
        for raw in fh:
            line = raw.strip()
            if not line or line.startswith("#"):
                continue
            parts = line.split(None, 1)
            if len(parts) == 2:
                ceil, path = int(parts[0]), parts[1]
                allow[path] = ceil
                allow_order.append((ceil, path))

git_ls = subprocess.run(
    ["git", "ls-files", "--cached", "--others", "--exclude-standard", "--", *roots, "Makefile"],
    stdout=subprocess.PIPE,
    stderr=subprocess.DEVNULL,
    text=True,
)
if git_ls.returncode == 0:
    candidates = [p for p in git_ls.stdout.splitlines() if p]
else:
    candidates = []
    for root in roots:
        if not os.path.isdir(root):
            continue
        for dp, _, fns in os.walk(root):
            for fn in fns:
                candidates.append(os.path.join(dp, fn))
    candidates.append("Makefile")

fail = 0
counts = {}

def line_count(path):
    if path in counts:
        return counts[path]
    with open(path, "rb") as fh:
        data = fh.read()
    # Match `wc -l`: count newline characters.
    n = data.count(b"\n")
    counts[path] = (n, data)
    return n, data

for path in candidates:
    if not name_re.search(path) or not os.path.isfile(path):
        continue
    n, data = line_count(path)
    first3 = b"\n".join(data.splitlines()[:3])
    if b"Do not edit" in first3:
        continue
    ceil = allow.get(path)
    if ceil is not None:
        if n > ceil:
            print(
                f"lint_lines: {path} has {n} lines; it was over {limit} at {ceil} and may only shrink",
                file=sys.stderr,
            )
            fail = 1
    elif n > limit:
        print(
            f"lint_lines: {path} has {n} lines; the limit is {limit} (AGENTS.md, File size)",
            file=sys.stderr,
        )
        fail = 1

# A listed file that is now within the limit should leave the list.
for _, path in allow_order:
    if os.path.isfile(path):
        n, _ = line_count(path)
        if n <= limit:
            print(
                f"lint_lines: {path} is within {limit} lines now: take it off {allow_path}",
                file=sys.stderr,
            )
            fail = 1

if fail == 0:
    print(f"file sizes: within {limit} lines (or shrinking)")
sys.exit(fail)
PY
fi

# Portable fallback when python3 is absent.
fail=0
source_paths() {
  if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    git ls-files --cached --others --exclude-standard -- \
      src include crates scripts tests .github/scripts Makefile
  else
    find src include crates scripts tests .github/scripts -type f
    printf '%s\n' Makefile
  fi
}

while IFS= read -r f; do
  head -3 "$f" | grep -q 'Do not edit' && continue
  n=$(wc -l <"$f")
  ceiling=$(awk -v f="$f" '$2 == f { print $1 }' "$allow" 2>/dev/null || true)
  if [ -n "$ceiling" ]; then
    if [ "$n" -gt "$ceiling" ]; then
      echo "lint_lines: $f has $n lines; it was over $LIMIT at $ceiling and may only shrink" >&2
      fail=1
    fi
  elif [ "$n" -gt "$LIMIT" ]; then
    echo "lint_lines: $f has $n lines; the limit is $LIMIT (AGENTS.md, File size)" >&2
    fail=1
  fi
done < <(source_paths |
         grep -E '\.(c|h|sh|py|rs)$|^Makefile$' | while IFS= read -r p; do [ -f "$p" ] && echo "$p"; done)
while read -r ceiling f; do
  [ -z "${f:-}" ] && continue
  case "$ceiling" in \#*) continue ;; esac
  if [ -f "$f" ] && [ "$(wc -l <"$f")" -le "$LIMIT" ]; then
    echo "lint_lines: $f is within $LIMIT lines now: take it off $allow" >&2
    fail=1
  fi
done <"$allow"
[ "$fail" -eq 0 ] && echo "file sizes: within $LIMIT lines (or shrinking)"
exit "$fail"
