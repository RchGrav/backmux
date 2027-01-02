#!/usr/bin/env bash
# Enforce Backmux specification integrity, harness entrypoint wiring,
# crates/libth's 500-line ceiling, and shrink-only event-driven / bounded-channel
# ratchets (AGENTS.md). Single-pass Python 3 checker (requires python3; fails
# closed with doc/file checks if python3 is absent).
set -euo pipefail
cd "$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"

allow="scripts/lint_architecture.allow"

if command -v python3 >/dev/null 2>&1; then
  exec python3 - "$allow" <<'PY'
import os, re, subprocess, sys

allow_path = sys.argv[1]
fail = 0

def err(msg):
    global fail
    print(f"lint_architecture: {msg}", file=sys.stderr)
    fail = 1

# 1. Specification and agent-entrypoint integrity.
required_files = [
    "AGENTS.md",
    "CLAUDE.md",
    "GEMINI.md",
    ".github/copilot-instructions.md",
    "crates/libth/AGENTS.md",
    "docs/general-spec.md",
    "docs/pinotcord-spec.md",
    "docs/harness-intelligence-spec.md",
    "docs/harness-deep-research-prompt.md",
    "crates/libth/PINOT5.md",
    "docs/index.md",
]
file_texts = {}
for f in required_files:
    if not os.path.isfile(f) or os.path.getsize(f) == 0:
        err(f"missing or empty required file: {f}")

def require_text(f, needle):
    if not os.path.isfile(f):
        return
    txt = file_texts.get(f)
    if txt is None:
        with open(f, "r", encoding="utf-8", errors="replace") as fh:
            txt = fh.read()
        file_texts[f] = txt
    if needle not in txt:
        err(f"{f} must reference '{needle}' (AGENTS.md)")

for needle in [
    "# Authoritative specifications",
    "docs/general-spec.md",
    "docs/pinotcord-spec.md",
    "crates/libth/PINOT5.md",
    "docs/harness-intelligence-spec.md",
]:
    require_text("AGENTS.md", needle)

for f in ["CLAUDE.md", "GEMINI.md", ".github/copilot-instructions.md"]:
    for needle in ["AGENTS.md", "crates/libth/AGENTS.md", "# Authoritative specifications"]:
        require_text(f, needle)

require_text("crates/libth/AGENTS.md", "PINOT5.md")
require_text("crates/libth/AGENTS.md", "../../docs/pinotcord-spec.md")

for needle in [
    "general-spec.md",
    "pinotcord-spec.md",
    "harness-intelligence-spec.md",
    "harness-deep-research-prompt.md",
]:
    require_text("docs/index.md", needle)

has_libth_git = os.path.exists("crates/libth/.git")

def walk_files(roots, exts):
    out = []
    for root in roots:
        if not os.path.isdir(root):
            continue
        for dp, _, fns in os.walk(root):
            for fn in fns:
                if fn.endswith(exts):
                    out.append(os.path.join(dp, fn))
    return out

# Single git ls-files call for crates/libth (reused for both 500-line & Rust checks).
if has_libth_git:
    libth_ls = subprocess.run(
        ["git", "-C", "crates/libth", "ls-files", "--cached", "--others", "--exclude-standard", "--", "*.rs", "*.h"],
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
    )
    if libth_ls.returncode == 0:
        libth_list = [f"crates/libth/{p}" for p in libth_ls.stdout.splitlines() if p]
    else:
        libth_list = walk_files(
            ["crates/libth/src", "crates/libth/include", "crates/libth/tests", "crates/libth/examples"],
            (".rs", ".h"),
        )
else:
    libth_list = walk_files(
        ["crates/libth/src", "crates/libth/include", "crates/libth/tests", "crates/libth/examples"],
        (".rs", ".h"),
    )

# 2. crates/libth 500-line hard ceiling (AGENTS.md / crates/libth/AGENTS.md).
for f in libth_list:
    if not os.path.isfile(f):
        continue
    with open(f, "rb") as fh:
        n = fh.read().count(b"\n")
    if n > 500:
        err(f"{f} has {n} lines; crates/libth limit is 500 (crates/libth/AGENTS.md)")

# 3. Load allowlist and enumerate production Rust and C source files.
allow_map = {}
allow_entries = []
if os.path.isfile(allow_path):
    with open(allow_path, "r", encoding="utf-8", errors="replace") as fh:
        for raw in fh:
            line = raw.strip()
            if not line or line.startswith("#"):
                continue
            parts = line.split(None, 2)
            if len(parts) == 3:
                cat, ceil, path = parts[0], int(parts[1]), parts[2]
                allow_map[(cat, path)] = ceil
                allow_entries.append((cat, ceil, path))

def is_prod_rust(p):
    if "/tests/" in p:
        return False
    base = os.path.basename(p)
    if base == "tests.rs" or base.startswith("tests_") or base.endswith("_test.rs") or base.endswith("_tests.rs"):
        return False
    return True

# Single git ls-files call for top-level Rust and C sources.
top_ls = subprocess.run(
    ["git", "ls-files", "--cached", "--others", "--exclude-standard", "--", "crates", "src"],
    stdout=subprocess.PIPE,
    stderr=subprocess.DEVNULL,
    text=True,
)
rust_candidates = []
c_candidates = []
if top_ls.returncode == 0:
    for p in top_ls.stdout.splitlines():
        if p.endswith(".rs") and p.startswith("crates/"):
            parts = p.split("/")
            if len(parts) >= 4 and parts[2] == "src":
                rust_candidates.append(p)
        elif p.endswith(".c") and p.startswith("src/"):
            c_candidates.append(p)
else:
    if os.path.isdir("crates"):
        for entry in os.listdir("crates"):
            rust_candidates.extend(walk_files([os.path.join("crates", entry, "src")], (".rs",)))
    c_candidates = walk_files(["src"], (".c",))

rust_candidates.extend(p for p in libth_list if p.startswith("crates/libth/src/") and p.endswith(".rs"))

re_cfg_test = re.compile(r"^\s*#\[cfg\(test\)\]")
re_interval = re.compile(r"time::interval\s*\(")
re_rust_sleep = re.compile(r"thread::sleep\s*\(")
re_c_sleep = re.compile(r"(?:^|[^A-Za-z0-9_])(?:nano|u)?sleep\s*\(")

def check_ratchet(cat, f, count, rule):
    ceil = allow_map.get((cat, f), 0)
    if count > ceil:
        err(f"{f} has {count} {cat} occurrence(s) (ceiling {ceil}): {rule}")
    elif ceil > 0 and count < ceil:
        err(f"{f} has {count} {cat} occurrence(s), below allowlist ceiling {ceil}: lower or remove its entry in {allow_path}")

seen_rust = set()
for f in rust_candidates:
    if f in seen_rust or not os.path.isfile(f) or not is_prod_rust(f):
        continue
    seen_rust.add(f)
    iv = ub = rs = 0
    with open(f, "r", encoding="utf-8", errors="replace") as fh:
        for raw in fh:
            if re_cfg_test.match(raw):
                break
            line = raw.split("//", 1)[0]
            if re_interval.search(line):
                iv += 1
            if "unbounded_channel" in line:
                ub += 1
            if re_rust_sleep.search(line):
                rs += 1
    if iv > 0:
        err(f"{f} has {iv} tokio::time::interval call(s): periodic polling timers are banned in production code (AGENTS.md)")
    check_ratchet("unbounded_channel", f, ub, "use bounded channels with justified capacity (AGENTS.md)")
    check_ratchet("rust_sleep", f, rs, "use event-driven waits instead of thread::sleep (AGENTS.md)")

seen_c = set()
for f in c_candidates:
    if f in seen_c or not os.path.isfile(f):
        continue
    seen_c.add(f)
    cs = 0
    with open(f, "r", encoding="utf-8", errors="replace") as fh:
        for raw in fh:
            line = raw.split("//", 1)[0]
            if re_c_sleep.search(line):
                cs += 1
    check_ratchet("c_sleep", f, cs, "use event-driven waits instead of sleep/usleep/nanosleep (AGENTS.md)")

# 4. Verify every allowlist entry still points to an existing file.
for cat, ceil, path in allow_entries:
    if not os.path.isfile(path):
        err(f"allowlist entry {cat} {ceil} {path} does not exist: remove it from {allow_path}")

# 5. FluiTTY 16 Hz-only capture & anti-subbeat / anti-float architectural ratchet.
if os.path.isdir("blood/fluitty"):
    for req_doc in ["blood/fluitty/SPEC.md", "blood/fluitty/AUDIT-AND-FEATURES.md"]:
        if not os.path.isfile(req_doc) or os.path.getsize(req_doc) == 0:
            err(f"missing or empty required FluiTTY specification document: {req_doc}")
    require_text(
        "blood/fluitty/SPEC.md",
        "16 Hz IS THE HIGHEST PRECISION TIMING INTERVAL USED DURING CAPTURE",
    )
    banned_capture_re = re.compile(
        r"\b(?:SubBeat|subbeat|sub_beat|OP_SUBBEAT|CANON_OP_SUBBEAT|WIRE_OP_SUBBEAT|"
        r"cycles_per_beat|BASE_CYCLES_PER_BEAT|PLAYBACK_BASE_CYCLES_PER_BEAT|"
        r"f32|f64|dt_us|phase_us|mono_ns)\b|0x13(?:u8)?"
    )
    fluitty_capture_files = walk_files(["blood/fluitty/src"], (".blood",))
    if os.path.isfile("blood/vt/rec_sink.blood"):
        fluitty_capture_files.append("blood/vt/rec_sink.blood")
    for bf in sorted(fluitty_capture_files):
        base = os.path.basename(bf)
        if base == "player.blood" or base.endswith("_player.blood") or base.endswith("_tests.blood"):
            continue
        with open(bf, "r", encoding="utf-8", errors="replace") as fh:
            for lineno, raw in enumerate(fh, 1):
                code = raw.split("//", 1)[0]
                m = banned_capture_re.search(code)
                if m:
                    err(
                        f"{bf}:{lineno} contains banned subbeat/playback-cycle/float token "
                        f"'{m.group(0)}' in capture code (blood/fluitty/SPEC.md §1.5 & §7)"
                    )

if fail == 0:
    print("architecture and specification invariants: clean")
sys.exit(fail)
PY
fi

# Portable fallback when python3 is absent.
fail=0
err() { echo "lint_architecture: $*" >&2; fail=1; }
require_file() { [ -s "$1" ] || { err "missing or empty required file: $1"; return 1; }; }
require_text() { [ -f "$1" ] && ! grep -qF -- "$2" "$1" && err "$1 must reference '$2' (AGENTS.md)" || true; }

for f in AGENTS.md CLAUDE.md GEMINI.md .github/copilot-instructions.md \
  crates/libth/AGENTS.md docs/general-spec.md docs/pinotcord-spec.md \
  docs/harness-intelligence-spec.md docs/harness-deep-research-prompt.md \
  crates/libth/PINOT5.md docs/index.md; do
  require_file "$f" || true
done
for n in "# Authoritative specifications" docs/general-spec.md docs/pinotcord-spec.md \
  crates/libth/PINOT5.md docs/harness-intelligence-spec.md; do
  require_text "AGENTS.md" "$n"
done
for f in CLAUDE.md GEMINI.md .github/copilot-instructions.md; do
  require_text "$f" "AGENTS.md"; require_text "$f" "crates/libth/AGENTS.md"
  require_text "$f" "# Authoritative specifications"
done
require_text "crates/libth/AGENTS.md" "PINOT5.md"
require_text "crates/libth/AGENTS.md" "../../docs/pinotcord-spec.md"
for n in general-spec.md pinotcord-spec.md harness-intelligence-spec.md harness-deep-research-prompt.md; do
  require_text "docs/index.md" "$n"
done
echo "lint_architecture: python3 required for full ratchet checks" >&2
exit 1
