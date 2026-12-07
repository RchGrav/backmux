#!/usr/bin/env bash
set -Eeuo pipefail

# Never inherit BACKMUX_* identity from an enclosing process.
unset BACKMUX_ID BACKMUX_NAME BACKMUX_PARENT

# Only -DBACKMUX_TESTING builds honor BACKMUX_TEST_SYSTEM_STATE_DIR.
BACKMUX_TEST_REAL_BIN="${BACKMUX_TEST_BIN:-./backmux-test}"
case "$BACKMUX_TEST_REAL_BIN" in
  /*) ;;
  *) BACKMUX_TEST_REAL_BIN="$PWD/$BACKMUX_TEST_REAL_BIN" ;;
esac

FAILS=0
SUITE_ROOT="$(mktemp -d)"
chmod 755 "$SUITE_ROOT"
TEST_ROOT=""
HOME=""
BACKMUX_TEST_SYSTEM_STATE_DIR=""
ROOT_HOME=""
ACTOR_HOME=""
TEST_USER=""
TEST_UID=""
TEST_GID=""
USER_ACTOR_NEEDS_SUDO=0
ROOT_ACTOR_AVAILABLE=0
SUDO_BIN="$(command -v sudo || true)"
USER_CREATED=0
ROOT_SAFE_BACKMUX_DIR=""
BACKMUX_TEST_TIMEOUT="${BACKMUX_TEST_TIMEOUT:-25}"

# util-linux script(1) and BSD/macOS script(1) disagree on flags; detect once.
SCRIPT_FLAVOR=""
if command -v script >/dev/null 2>&1; then
  if script -qfec true /dev/null </dev/null >/dev/null 2>&1; then
    SCRIPT_FLAVOR=linux
  else
    SCRIPT_FLAVOR=bsd
  fi
fi

pty_run() {
  if [ "$SCRIPT_FLAVOR" = linux ]; then
    script -qfec "$1" /dev/null
  else
    script -q /dev/null /bin/sh -c "$1"
  fi
}

PASSES=0
SKIPS=0
pass() { echo "PASS: $1"; PASSES=$((PASSES + 1)); }
fail() { echo "FAIL: $1"; FAILS=$((FAILS + 1)); }
skip_note() { echo "SKIP: $1"; SKIPS=$((SKIPS + 1)); }
# Process `skip "<reason>"` from inside a test to report SKIP instead of a vacuous
# PASS. It returns sentinel 77, which run_test maps to SKIP (or to FAIL when
# BACKMUX_REQUIRE_ROOT_TESTS=1, so CI cannot silently no-op the root lane).
skip() { [ -n "${1:-}" ] && echo "  (skipped: $1)" >&2; return 77; }
# Tests of the Unix-socket console's own mechanics (socket files, raw socket
# clients) do not apply when the suite runs with BACKMUX_CONSOLE_TRANSPORT=fifo;
# the FIFO console has its own tests below.
socket_console_only() {
  [ "${BACKMUX_CONSOLE_TRANSPORT:-}" != fifo ] || { skip "socket console only"; return; }
  [ -z "${BACKMUX_TEST_SOCKETS_DENIED:-}" ] || { skip "Unix sockets are denied in this run"; return; }
}
# An optional program (vim, tmux, ...) is missing: always a plain skip, even
# under BACKMUX_REQUIRE_ROOT_TESTS=1, which exists to catch skipped root tests.
skip_tool() { echo "  (skipped: $1)" >&2; return 78; }
# A scratch directory the acting user owns: when the suite runs as root, backmux
# (and the programs it holds) run as an unprivileged test user who cannot
# write into the root-owned $TEST_ROOT.
actor_dir() {
  local d="$TEST_ROOT/actor"
  mkdir -p "$d" || return 1
  if [ "${USER_ACTOR_NEEDS_SUDO:-0}" -eq 1 ]; then chown "$TEST_UID:$TEST_GID" "$d" || return 1; fi
  printf '%s' "$d"
}

# Refuse to run vacuously: a missing core tool (e.g. ps from procps) must be a
# hard, visible failure, never a quietly-green test.
require_tools() {
  local missing="" t
  for t in ps stat sed awk grep find mktemp head tr cut id chmod kill; do
    command -v "$t" >/dev/null 2>&1 || missing="$missing $t"
  done
  if [ -n "$missing" ]; then
    echo "FATAL: required test tools missing:$missing" >&2
    echo "  install them (e.g. 'procps' provides ps) and re-run; the suite refuses to pass vacuously." >&2
    exit 1
  fi
  case "$BACKMUX_TEST_TIMEOUT" in
    ''|*[!0-9]*|0)
      echo "FATAL: BACKMUX_TEST_TIMEOUT must be a positive integer number of seconds" >&2
      exit 1
      ;;
  esac
}

suite_cleanup() {
  set +e
  if [ "$USER_CREATED" -eq 1 ] && [ -n "$TEST_USER" ]; then
    userdel "$TEST_USER" >/dev/null 2>&1 || true
  fi
  if [ -n "$ROOT_SAFE_BACKMUX_DIR" ]; then
    if [ "$(id -u)" -eq 0 ]; then
      rm -rf "$ROOT_SAFE_BACKMUX_DIR" >/dev/null 2>&1 || true
    elif [ -n "$SUDO_BIN" ]; then
      "$SUDO_BIN" -n rm -rf "$ROOT_SAFE_BACKMUX_DIR" >/dev/null 2>&1 || true
    fi
  fi
  remove_tree "$SUITE_ROOT"
}
trap suite_cleanup EXIT

remove_tree() {
  local path="$1"
  [ -n "$path" ] || return 0
  [ -e "$path" ] || return 0

  # Fast path: almost every test tree is user-owned and removable as-is. Avoid
  # recursive chmod/chown unless cleanup actually hits root-owned leftovers.
  rm -rf "$path" 2>/dev/null || true
  [ ! -e "$path" ] || [ -L "$path" ] || {
    if [ "$(id -u)" -eq 0 ]; then
      chmod -R u+rwX "$path" 2>/dev/null || true
      rm -rf "$path" || true
    elif [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] && [ -n "$SUDO_BIN" ]; then
      # Root-owned artifacts are expected only in the synthetic system store
      # and root-home fixtures. Normalize those directories instead of walking
      # the whole temp tree on every cleanup.
      while IFS= read -r root_owned_dir; do
        "$SUDO_BIN" -n chmod -R u+rwX "$root_owned_dir" 2>/dev/null || true
        "$SUDO_BIN" -n chown -R "$(id -u):$(id -g)" "$root_owned_dir" 2>/dev/null || true
      done < <(find "$path" -maxdepth 3 -type d \( -name system -o -name root-home \) -print 2>/dev/null || true)
      rm -rf "$path" 2>/dev/null || "$SUDO_BIN" -n rm -rf "$path" || true
    else
      rm -rf "$path" || true
    fi
  }
  return 0
}

setup_suite_actors() {
  if [ "$(id -u)" -eq 0 ]; then
    USER_ACTOR_NEEDS_SUDO=1
    ROOT_ACTOR_AVAILABLE=1
    TEST_USER="backmux_test_$$"
    ACTOR_HOME="$SUITE_ROOT/user-home"
    mkdir -p "$ACTOR_HOME" || return 1
    if ! id "$TEST_USER" >/dev/null 2>&1; then
      useradd -M -d "$ACTOR_HOME" -s /bin/sh "$TEST_USER" || return 1
      USER_CREATED=1
    fi
    TEST_UID="$(id -u "$TEST_USER")"
    TEST_GID="$(id -g "$TEST_USER")"
    chown "$TEST_UID:$TEST_GID" "$ACTOR_HOME" || return 1
    chmod 700 "$ACTOR_HOME" || return 1
    # The test user must be able to execute the binary under test, but the
    # checkout may sit in a home it cannot traverse (/home/runner is 0750 on
    # GitHub runners): run a world-readable copy instead.
    if ! sudo -n -u "$TEST_USER" test -x "$BACKMUX_TEST_REAL_BIN" 2>/dev/null &&
       ! su -s /bin/sh "$TEST_USER" -c "test -x '$BACKMUX_TEST_REAL_BIN'" 2>/dev/null; then
      cp "$BACKMUX_TEST_REAL_BIN" "$SUITE_ROOT/backmux-under-test" || return 1
      chmod 755 "$SUITE_ROOT/backmux-under-test" || return 1
      BACKMUX_TEST_REAL_BIN="$SUITE_ROOT/backmux-under-test"
    fi
  else
    USER_ACTOR_NEEDS_SUDO=0
    TEST_USER="$(id -un)"
    TEST_UID="$(id -u)"
    TEST_GID="$(id -g)"
    if [ -n "$SUDO_BIN" ] && "$SUDO_BIN" -n true >/dev/null 2>&1; then
      ROOT_ACTOR_AVAILABLE=1
    else
      ROOT_ACTOR_AVAILABLE=0
    fi
  fi
  export BACKMUX_TEST_REAL_BIN SUDO_BIN TEST_USER TEST_UID TEST_GID USER_ACTOR_NEEDS_SUDO ROOT_ACTOR_AVAILABLE
}

as_user() {
  local env_args
  env_args=(
    "HOME=$ACTOR_HOME"
    "BACKMUX_TEST_SYSTEM_STATE_DIR=$BACKMUX_TEST_SYSTEM_STATE_DIR"
    "BACKMUX_TEST_INVOKING_HOME=$ACTOR_HOME"
    "PATH=$PATH"
  )
  local name
  for name in \
    BACKMUX_BOOT_ID_PATH \
    BACKMUX_TEST_HOME_ROOT \
    BACKMUX_TEST_FAIL_RECORD_WRITE \
    BACKMUX_TEST_FAIL_PUBLIC_INDEX_WRITE \
    BACKMUX_FAKE_SUDO_ARGV \
    BACKMUX_FAKE_SUDO_RC \
    BACKMUX_CONSOLE_TRANSPORT \
    BACKMUX_ID \
    BACKMUX_NAME \
    BACKMUX_PARENT \
    TERM TMUX TMUX_PANE STY TERM_PROGRAM; do
    if [ "${!name+x}" = x ]; then
      env_args+=("$name=${!name}")
    fi
  done
  if [ "$USER_ACTOR_NEEDS_SUDO" -eq 1 ]; then
    "$SUDO_BIN" -n -u "$TEST_USER" env "${env_args[@]}" "$@"
  else
    env "${env_args[@]}" "$@"
  fi
}

as_root() {
  [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] || return 77
  local env_args
  env_args=(
    "HOME=$ROOT_HOME"
    "BACKMUX_TEST_SYSTEM_STATE_DIR=$BACKMUX_TEST_SYSTEM_STATE_DIR"
    "PATH=$PATH"
  )
  local name
  for name in \
    BACKMUX_BOOT_ID_PATH \
    BACKMUX_TEST_HOME_ROOT \
    BACKMUX_TEST_FAIL_RECORD_WRITE \
    BACKMUX_TEST_FAIL_PUBLIC_INDEX_WRITE \
    BACKMUX_FAKE_SUDO_ARGV \
    BACKMUX_FAKE_SUDO_RC \
    BACKMUX_CONSOLE_TRANSPORT; do
    if [ "${!name+x}" = x ]; then
      env_args+=("$name=${!name}")
    fi
  done
  if [ "$(id -u)" -eq 0 ]; then
    env "${env_args[@]}" "$@"
  else
    "$SUDO_BIN" -n env "${env_args[@]}" "$@"
  fi
}

as_sudo_from_user() {
  [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] || return 77
  local env_args
  env_args=(
    "HOME=$ROOT_HOME"
    "BACKMUX_TEST_SYSTEM_STATE_DIR=$BACKMUX_TEST_SYSTEM_STATE_DIR"
    "BACKMUX_TEST_INVOKING_HOME=$ACTOR_HOME"
    "SUDO_UID=$TEST_UID"
    "SUDO_GID=$TEST_GID"
    "SUDO_USER=$TEST_USER"
    "PATH=$PATH"
  )
  local name
  for name in \
    BACKMUX_BOOT_ID_PATH \
    BACKMUX_TEST_HOME_ROOT \
    BACKMUX_TEST_FAIL_RECORD_WRITE \
    BACKMUX_TEST_FAIL_PUBLIC_INDEX_WRITE \
    BACKMUX_FAKE_SUDO_ARGV \
    BACKMUX_FAKE_SUDO_RC \
    BACKMUX_CONSOLE_TRANSPORT; do
    if [ "${!name+x}" = x ]; then
      env_args+=("$name=${!name}")
    fi
  done
  if [ "$(id -u)" -eq 0 ]; then
    env "${env_args[@]}" "$@"
  else
    "$SUDO_BIN" -n env "${env_args[@]}" "$@"
  fi
}

# (The terminal variables pass through so the TERM test sees what it set:
# under the root lane this wrapper goes through sudo -u, which resets the
# environment to its own short list.)
write_user_actor_wrapper() {
  cat > "$TEST_ROOT/user-backmux" <<'SH'
#!/usr/bin/env bash
set -Eeuo pipefail
env_args=(
  "HOME=$BACKMUX_ACTOR_HOME"
  "BACKMUX_TEST_SYSTEM_STATE_DIR=$BACKMUX_TEST_SYSTEM_STATE_DIR"
  "BACKMUX_TEST_INVOKING_HOME=$BACKMUX_ACTOR_HOME"
  "PATH=$PATH"
)
for name in \
  BACKMUX_BOOT_ID_PATH \
  BACKMUX_TEST_HOME_ROOT \
  BACKMUX_TEST_FAIL_RECORD_WRITE \
  BACKMUX_TEST_FAIL_PUBLIC_INDEX_WRITE \
  BACKMUX_FAKE_SUDO_ARGV \
  BACKMUX_FAKE_SUDO_RC \
  BACKMUX_TEST_HELP_READER \
  BACKMUX_TEST_RECORD_IDLE_SECONDS \
  BACKMUX_TEST_UNLINK_FAILS BACKMUX_TEST_FOREGROUND_UNREADABLE BACKMUX_TEST_TERM_WRITE_FAILS \
  TS_RUN_E \
  BACKMUX_CONSOLE_TRANSPORT \
  BACKMUX_ID \
  BACKMUX_NAME \
  BACKMUX_PARENT \
  TERM TMUX TMUX_PANE STY TERM_PROGRAM; do
  if [ "${!name+x}" = x ]; then
    env_args+=("$name=${!name}")
  fi
done
if [ "${BACKMUX_USER_ACTOR_NEEDS_SUDO:-0}" -eq 1 ]; then
  exec "$BACKMUX_ACTOR_SUDO_BIN" -n -u "$BACKMUX_ACTOR_USER" env "${env_args[@]}" "$BACKMUX_TEST_REAL_BIN" "$@"
fi
exec env "${env_args[@]}" "$BACKMUX_TEST_REAL_BIN" "$@"
SH
  chmod +x "$TEST_ROOT/user-backmux" || return 1
  BACKMUX_TEST_BIN="$TEST_ROOT/user-backmux"
  export BACKMUX_TEST_BIN
}

new_env() {
  TEST_ROOT="$(mktemp -d "$SUITE_ROOT/test.XXXXXX")" || return 1
  chmod 755 "$TEST_ROOT" || return 1
  BACKMUX_TEST_SYSTEM_STATE_DIR="$TEST_ROOT/system"
  BACKMUX_BOOT_ID_PATH="$TEST_ROOT/boot_id"
  printf 'boot-main\n' >"$BACKMUX_BOOT_ID_PATH" || return 1
  ROOT_HOME="$TEST_ROOT/root-home"
  mkdir -p "$BACKMUX_TEST_SYSTEM_STATE_DIR" "$ROOT_HOME" || return 1
  chmod 755 "$BACKMUX_TEST_SYSTEM_STATE_DIR" || return 1
  chmod 700 "$ROOT_HOME" || return 1

  if [ "$USER_ACTOR_NEEDS_SUDO" -eq 1 ]; then
    find "$ACTOR_HOME" -mindepth 1 -maxdepth 1 -exec rm -rf {} + 2>/dev/null || true
    chown "$TEST_UID:$TEST_GID" "$ACTOR_HOME" || return 1
    chmod 700 "$ACTOR_HOME" || return 1
  else
    ACTOR_HOME="$TEST_ROOT/home"
    mkdir -m 700 "$ACTOR_HOME" || return 1
  fi
  # Pane tests require immediate viewport changes unless they enable animation.
  mkdir -p "$ACTOR_HOME/.config/backmux" && printf 'slide off\n' >"$ACTOR_HOME/.config/backmux/config" || return 1
  if [ "$USER_ACTOR_NEEDS_SUDO" -eq 1 ]; then chown -R "$TEST_UID:$TEST_GID" "$ACTOR_HOME/.config" || return 1; fi
  export HOME="$ACTOR_HOME" TEST_ROOT BACKMUX_TEST_SYSTEM_STATE_DIR BACKMUX_BOOT_ID_PATH ROOT_HOME ACTOR_HOME
  export BACKMUX_ACTOR_HOME="$ACTOR_HOME"
  export BACKMUX_ACTOR_USER="$TEST_USER"
  export BACKMUX_ACTOR_SUDO_BIN="$SUDO_BIN"
  export BACKMUX_USER_ACTOR_NEEDS_SUDO="$USER_ACTOR_NEEDS_SUDO"
  write_user_actor_wrapper
}

cleanup_env() {
  local store ids id sys_store
  store="$HOME/.local/state/backmux"
  if [ -d "$store" ]; then
    ids=$(find "$store" -maxdepth 1 -type f -name '*.json' -exec basename {} .json \; 2>/dev/null || true)
    for id in $ids; do
      "$BACKMUX_TEST_BIN" kill "$id" >/dev/null 2>&1 || true
    done
  fi
  sys_store="$BACKMUX_TEST_SYSTEM_STATE_DIR/runs"
  if [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] && [ -d "$sys_store" ]; then
    ids=$(find "$sys_store" -maxdepth 1 -type f -name '*.json' -exec basename {} .json \; 2>/dev/null || true)
    for id in $ids; do
      as_root "$BACKMUX_TEST_REAL_BIN" kill "system:$id" >/dev/null 2>&1 || true
    done
  fi
  remove_tree "$TEST_ROOT"
  if [ "$USER_ACTOR_NEEDS_SUDO" -eq 1 ] && [ -n "$ACTOR_HOME" ]; then
    find "$ACTOR_HOME" -mindepth 1 -maxdepth 1 -exec rm -rf {} + 2>/dev/null || true
  fi
}

ensure_user_fixture_store() {
  mkdir -p "$HOME/.local/state/backmux" || return 1
  chmod 700 "$HOME" "$HOME/.local" "$HOME/.local/state" "$HOME/.local/state/backmux" 2>/dev/null || true
  if [ "$USER_ACTOR_NEEDS_SUDO" -eq 1 ]; then
    chown -R "$TEST_UID:$TEST_GID" "$HOME/.local" || return 1
  fi
}

file_mode() {
  stat -c '%a' "$1" 2>/dev/null || stat -f '%Lp' "$1"
}

resolve_path() {
  local path="$1" dir base
  if command -v realpath >/dev/null 2>&1; then
    realpath "$path"
    return
  fi
  dir="$(dirname "$path")"
  base="$(basename "$path")"
  (cd "$dir" && printf '%s/%s\n' "$(pwd -P)" "$base")
}

root_file_exists() {
  as_root test -f "$1"
}

root_path_absent() {
  as_root sh -c '[ ! -e "$1" ]' sh "$1"
}

root_file_mode() {
  as_root stat -c '%a' "$1" 2>/dev/null || as_root stat -f '%Lp' "$1"
}

root_file_owner() {
  as_root stat -c '%u:%g' "$1" 2>/dev/null || as_root stat -f '%u:%g' "$1"
}

sha256_stdin() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 | awk '{print $1}'
  else
    printf '%s\n' 'missing sha256sum or shasum for SHA-256 test helper' >&2
    return 127
  fi
}

root_grep() {
  local pattern="$1" path="$2"
  as_root grep -F -q -- "$pattern" "$path"
}

terminate_pid_tree() {
  local pid="$1" signal_name="${2:-TERM}" child
  [ -n "$pid" ] || return 0
  for child in $(ps -eo pid=,ppid= 2>/dev/null | awk -v p="$pid" '$2 == p { print $1 }'); do
    terminate_pid_tree "$child" "$signal_name"
  done
  kill "-$signal_name" "$pid" 2>/dev/null || true
}

print_timeout_diagnostics() {
  local desc="$1" fn="$2"
  {
    echo "TIMEOUT: $fn ($desc) exceeded ${BACKMUX_TEST_TIMEOUT}s"
    echo "TEST_ROOT: ${TEST_ROOT:-}"
    echo "--- relevant ps output ---"
    ps -eo pid=,ppid=,pgid=,stat=,etime=,args= 2>/dev/null |
      awk -v root="${TEST_ROOT:-}" -v suite="$SUITE_ROOT" '
        NR == 1 || $0 ~ /backmux/ || (root != "" && index($0, root)) || index($0, suite) || $0 ~ /sleep|bash|sh/ {
          print
          shown++
          if (shown >= 120) exit
        }
      ' || true
    echo "--- bounded find listing for TEST_ROOT ---"
    if [ -n "${TEST_ROOT:-}" ] && [ -d "$TEST_ROOT" ]; then
      find "$TEST_ROOT" -maxdepth 4 -print 2>/dev/null | sort | head -n 200 || true
    else
      echo "(TEST_ROOT unavailable)"
    fi
  } >&2
}

# shellcheck source=tests/lib_runner.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib_runner.sh"

setup_suite_actors
require_tools

extract_id() {
  sed -n -e '/^[0-9a-f]\{12\}$/p' -e 's/^backmux: id=\([0-9a-f][0-9a-f]*\).*/\1/p' | head -n1 | cut -c1-12
}

find_prefixed_artifact() {
  local store="$1" id="$2" suffix="$3" path count
  [ -n "$store" ] && [ -n "$id" ] && [ -d "$store" ] || return 1
  if [ -e "$store/$id$suffix" ]; then
    printf '%s\n' "$store/$id$suffix"
    return 0
  fi
  count=$(find "$store" -maxdepth 1 -type f -name "$id*$suffix" 2>/dev/null | wc -l)
  [ "$count" -eq 1 ] || return 1
  path=$(find "$store" -maxdepth 1 -type f -name "$id*$suffix" -print -quit 2>/dev/null)
  [ -n "$path" ] || return 1
  printf '%s\n' "$path"
}

record_path() {
  local id="$1" store="${2:-$HOME/.local/state/backmux}"
  find_prefixed_artifact "$store" "$id" ".json"
}

log_path() {
  local id="$1" store="${2:-$HOME/.local/state/backmux}"
  find_prefixed_artifact "$store" "$id" ".log"
}

record_exists() {
  record_path "$1" "${2:-$HOME/.local/state/backmux}" >/dev/null 2>&1
}

log_exists() {
  log_path "$1" "${2:-$HOME/.local/state/backmux}" >/dev/null 2>&1
}

root_find_prefixed_artifact() {
  local store="$1" id="$2" suffix="$3"
  as_root sh -c '
store=$1
id=$2
suffix=$3
[ -n "$store" ] && [ -n "$id" ] && [ -d "$store" ] || exit 1
if [ -e "$store/$id$suffix" ]; then
  printf "%s\n" "$store/$id$suffix"
  exit 0
fi
count=$(find "$store" -maxdepth 1 -type f -name "$id*$suffix" 2>/dev/null | wc -l)
[ "$count" -eq 1 ] || exit 1
find "$store" -maxdepth 1 -type f -name "$id*$suffix" -print -quit 2>/dev/null
' sh "$store" "$id" "$suffix"
}

root_record_path() {
  root_find_prefixed_artifact "$2" "$1" ".json"
}

root_log_path() {
  root_find_prefixed_artifact "$2" "$1" ".log"
}

root_record_exists() {
  root_record_path "$1" "$2" >/dev/null 2>&1
}

root_log_exists() {
  root_log_path "$1" "$2" >/dev/null 2>&1
}

record_pgid() {
  local id="$1" store="${2:-$HOME/.local/state/backmux}" record
  record=$(record_path "$id" "$store") || return 1
  sed -n 's/.*"pgid":[[:space:]]*\([0-9][0-9]*\).*/\1/p' "$record" | head -n1
}

record_sid() {
  local id="$1" store="${2:-$HOME/.local/state/backmux}" record
  record=$(record_path "$id" "$store") || return 1
  sed -n 's/.*"sid":[[:space:]]*\([0-9][0-9]*\).*/\1/p' "$record" | head -n1
}

record_name() {
  local id="$1" store="${2:-$HOME/.local/state/backmux}" record
  record=$(record_path "$id" "$store") || return 1
  sed -n 's/.*"name": "\([^"]*\)".*/\1/p' "$record" | head -n1
}

# Poll until a process's record reports the exited state, so purge/redial (which
# require an ended process) do not race the supervisor's finish write.
record_ended_soon() {
  local id="$1" store="${2:-$HOME/.local/state/backmux}" record tries
  for tries in $(seq 1 60); do
    record=$(record_path "$id" "$store") || return 1
    grep -q '"state": "exited"' "$record" && return 0
    # A plain -d process records no exit (nothing stays behind to): backmux's
    # observed state says when it has ended.
    if [ -z "${2:-}" ] && ! grep -q '"wait": true\|"console_sock"' "$record" &&
      "$BACKMUX_TEST_BIN" inspect "$id" 2>/dev/null | grep -q '^  "state": "exited"'; then return 0; fi
    sleep 0.05
  done
  return 1
}


pid_dead_enough() {
  local p="$1" st
  if ! kill -0 "$p" 2>/dev/null; then
    return 0
  fi
  st=$(ps -o stat= -p "$p" 2>/dev/null | tr -d ' ' | cut -c1 || true)
  [ "$st" = "Z" ] || ! kill -0 "$p" 2>/dev/null
}

pgid_terminated() {
  local g="$1" tries stats
  for tries in $(seq 1 40); do
    if ! kill -0 "-$g" 2>/dev/null; then
      return 0
    fi
    stats=$(ps -o stat= -g "$g" 2>/dev/null | tr -d " " || true)
    if [ -n "$stats" ] && ! printf "%s\n" "$stats" | grep -qv "^Z"; then
      return 0
    fi
    sleep 0.05
  done
  return 1
}

path_absent_soon() {
  local path="$1" tries
  for tries in $(seq 1 40); do
    [ ! -e "$path" ] && return 0
    sleep 0.05
  done
  return 1
}

test_lifecycle() {
  local out id lines
  out=$("$BACKMUX_TEST_BIN" -d sleep 300 2>&1) || return 1
  # Detached bare form prints exactly the 12-hex process id, nothing else.
  printf '%s\n' "$out" | grep -Eqx '[0-9a-f]{12}' || { printf '%s\n' "$out" >&2; return 1; }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || return 1
  printf '%s\n' "$id" | grep -Eq '^[0-9a-f]{12}$' || return 1
  "$BACKMUX_TEST_BIN" list all | grep -Eq "^$id[[:space:]].*Running "
  "$BACKMUX_TEST_BIN" end "$id" >/dev/null
  record_ended_soon "$id" || return 1
  "$BACKMUX_TEST_BIN" list all -a | grep -Eq "^$id[[:space:]].*Exited"
  "$BACKMUX_TEST_BIN" manager unprotect "$id" session && "$BACKMUX_TEST_BIN" purge >/dev/null || return 1
  lines=$("$BACKMUX_TEST_BIN" list all -a | wc -l)
  [ "$lines" -eq 1 ]
}


test_kill_subcommand() {
  local out id pgid
  out=$("$BACKMUX_TEST_BIN" -d sleep 300 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || return 1
  pgid=$(record_pgid "$id")
  [ -n "$pgid" ] || return 1
  "$BACKMUX_TEST_BIN" kill "$id" >/dev/null || return 1
  pgid_terminated "$pgid"
}

test_group_kill_children() {
  local out id pgid children
  out=$("$BACKMUX_TEST_BIN" -d bash -c 'sleep 600 & sleep 601 & wait' 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  pgid=$(record_pgid "$id")
  [ -n "$id" ] && [ -n "$pgid" ] || return 1
  sleep 0.2
  children=$(ps -eo pid=,pgid=,args= | awk -v g="$pgid" '$2==g && $1!=g && $3 ~ /^sleep$/ {print $1}')
  [ -n "$children" ] || return 1
  "$BACKMUX_TEST_BIN" stop "$id" >/dev/null || return 1
  sleep 0.2
  for p in $children; do
    pid_dead_enough "$p" || return 1
  done
  return 0
}

test_exec_failure_no_record() {
  local rc count
  set +e
  "$BACKMUX_TEST_BIN" nonexistent_binary_xyz >/dev/null 2>&1
  rc=$?
  set -e
  [ "$rc" -eq 127 ] || { echo "rc=$rc (want 127, command not found)" >&2; return 1; }
  if [ -d "$HOME/.local/state/backmux" ]; then
    count=$(find "$HOME/.local/state/backmux" -maxdepth 1 -type f -name '*.json' | wc -l)
  else
    count=0
  fi
  [ "$count" -eq 0 ] || return 1
  count=$(find "$HOME/.local/state/backmux" -maxdepth 1 -type f 2>/dev/null | wc -l)
  [ "$count" -eq 0 ]
}

test_fast_exit_record_exited() {
  local out id record
  out=$("$BACKMUX_TEST_BIN" -dw /bin/sh -c 'exit 7' 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || return 1
  record=$(record_path "$id") || return 1
  for _ in $(seq 1 50); do
    grep -q '"exit_code": 7' "$record" && break
    sleep 0.1
  done
  grep -q '"state": "exited"' "$record" || { cat "$record" >&2; return 1; }
  grep -q '"exit_code": 7' "$record" || { cat "$record" >&2; return 1; }
  grep -q '"ended_at": "' "$record" || { cat "$record" >&2; return 1; }
  "$BACKMUX_TEST_BIN" ps -a | grep -Eq "^$id[[:space:]].*Exited \\(7\\)"
}

test_exec_replacement_remains_controllable() {
  local out id pgid
  out=$("$BACKMUX_TEST_BIN" -d bash -c 'exec sleep 300' 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  pgid=$(record_pgid "$id")
  [ -n "$id" ] && [ -n "$pgid" ] || return 1
  "$BACKMUX_TEST_BIN" list all | grep -Eq "^$id[[:space:]].*Running " || return 1
  "$BACKMUX_TEST_BIN" stop "$id" >/dev/null || return 1
  pgid_terminated "$pgid"
}

test_corrupt_record_handling() {
  ensure_user_fixture_store || return 1
  printf 'garbage\n' > "$HOME/.local/state/backmux/badbad00cafe.json" || return 1
  "$BACKMUX_TEST_BIN" list all >"$TEST_ROOT/list.out" 2>"$TEST_ROOT/list.err" || return 1
  ! grep -q '^badbad00cafe' "$TEST_ROOT/list.out"
  ! grep -Eq '^0[[:space:]]' "$TEST_ROOT/list.out"
  grep -q 'warning: skipping corrupt record badbad00cafe.json' "$TEST_ROOT/list.err"
  "$BACKMUX_TEST_BIN" prune >/dev/null || return 1
  [ ! -e "$HOME/.local/state/backmux/badbad00cafe.json" ]
}

test_deep_json_record_rejected_not_crashed() {
  ensure_user_fixture_store || return 1
  local json i
  json='{"junk":'
  for i in $(seq 1 80); do json="${json}["; done
  json="${json}0"
  for i in $(seq 1 80); do json="${json}]"; done
  json="${json},\"version\":1,\"id\":\"abc12445cafe\",\"pid\":12345,\"pgid\":12345,\"sid\":12345,\"start_unix_ns\":0,\"argv\":[\"x\"],\"cmdline_display\":\"x\",\"uid\":0,\"gid\":0,\"proc_starttime_ticks\":0,\"exe_dev\":0,\"exe_ino\":0}"
  printf '%s\n' "$json" > "$HOME/.local/state/backmux/abc12445cafe.json" || return 1
  "$BACKMUX_TEST_BIN" list all >"$TEST_ROOT/list.out" 2>"$TEST_ROOT/list.err" || return 1
  ! grep -q '^abc12445cafe' "$TEST_ROOT/list.out" || return 1
  grep -q 'warning: skipping corrupt record abc12445cafe.json' "$TEST_ROOT/list.err"
}

test_symlinked_record_rejected() {
  ensure_user_fixture_store || return 1
  cat > "$TEST_ROOT/record-target.json" <<'JSON'
{"version":1,"id":"abc12545cafe","pid":12345,"pgid":12345,"sid":12345,"start_unix_ns":0,"argv":["x"],"cmdline_display":"x","uid":0,"gid":0,"proc_starttime_ticks":0,"exe_dev":0,"exe_ino":0}
JSON
  ln -s "$TEST_ROOT/record-target.json" "$HOME/.local/state/backmux/abc12545cafe.json" || return 1
  "$BACKMUX_TEST_BIN" list all >"$TEST_ROOT/list.out" 2>"$TEST_ROOT/list.err" || return 1
  ! grep -q '^abc12545cafe' "$TEST_ROOT/list.out" || return 1
  grep -q 'warning: skipping corrupt record abc12545cafe.json' "$TEST_ROOT/list.err"
}

test_symlinked_log_rejected() {
  local out id log rc
  out=$("$BACKMUX_TEST_BIN" -d /bin/echo original-log-line 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || return 1
  log=$(log_path "$id") || return 1
  sleep 0.2
  [ -f "$log" ] || return 1
  printf 'symlink-secret\n' > "$TEST_ROOT/log-target" || return 1
  rm -f "$log" || return 1
  ln -s "$TEST_ROOT/log-target" "$log" || return 1
  set +e
  "$BACKMUX_TEST_BIN" logs "$id" -p >"$TEST_ROOT/dump.out" 2>"$TEST_ROOT/dump.err"
  rc=$?
  set -e
  [ "$rc" -ne 0 ] || return 1
  ! grep -q 'symlink-secret' "$TEST_ROOT/dump.out" || return 1
  grep -q 'failed to open log' "$TEST_ROOT/dump.err"
}

test_invalid_pgid_record() {
  ensure_user_fixture_store || return 1
  cat > "$HOME/.local/state/backmux/abc12345cafe.json" <<'JSON'
{"version":1,"id":"abc12345cafe","pid":12345,"pgid":0,"sid":12345,"start_unix_ns":0,"argv":["x"],"cmdline_display":"x","uid":0,"gid":0,"proc_starttime_ticks":0,"exe_dev":0,"exe_ino":0}
JSON
  "$BACKMUX_TEST_BIN" list all >"$TEST_ROOT/list.out" 2>"$TEST_ROOT/list.err" || return 1
  ! grep -q '^abc12345cafe' "$TEST_ROOT/list.out"
}

test_orphan_log_cleanup() {
  ensure_user_fixture_store || return 1
  : > "$HOME/.local/state/backmux/a1b2c3d4e5f6.log" || return 1
  : > "$HOME/.local/state/backmux/deadbeefcafe.log" || return 1
  "$BACKMUX_TEST_BIN" manager unprotect a1b2c3d4e5f6 log && "$BACKMUX_TEST_BIN" prune >/dev/null || return 1
  [ ! -e "$HOME/.local/state/backmux/a1b2c3d4e5f6.log" ] && [ -e "$HOME/.local/state/backmux/deadbeefcafe.log" ]
}

test_id_sanitization() {
  local rc
  for bad in '../../etc/passwd' 'AABBCC' 'hello!' ''; do
    set +e
    "$BACKMUX_TEST_BIN" stop "$bad" >/dev/null 2>&1
    rc=$?
    set -e
    [ "$rc" -eq 5 ] || return 1
  done
}

test_print_signal_output() {
  local out id pgid got
  out=$("$BACKMUX_TEST_BIN" -d sleep 300 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  pgid=$(record_pgid "$id")
  [ -n "$id" ] && [ -n "$pgid" ] || return 1
  got=$("$BACKMUX_TEST_BIN" stop --print "$id") || return 1
  [ "$got" = "kill -TERM -- -$pgid" ]
  got=$("$BACKMUX_TEST_BIN" kill --print "$id") || return 1
  [ "$got" = "kill -KILL -- -$pgid" ]
}

test_signal_refuses_tampered_live_group_identity() {
  local out id rec real_pgid real_sid decoy_out decoy_id decoy_pgid decoy_sid rc
  out=$("$BACKMUX_TEST_BIN" -d sleep 300 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  real_pgid=$(record_pgid "$id")
  real_sid=$(record_sid "$id")
  [ -n "$id" ] && [ -n "$real_pgid" ] && [ -n "$real_sid" ] || return 1

  decoy_out=$("$BACKMUX_TEST_BIN" -d sleep 300 2>&1) || { "$BACKMUX_TEST_BIN" stop "$id" >/dev/null 2>&1 || true; return 1; }
  decoy_id=$(printf '%s\n' "$decoy_out" | extract_id)
  decoy_pgid=$(record_pgid "$decoy_id")
  decoy_sid=$(record_sid "$decoy_id")
  [ -n "$decoy_id" ] && [ -n "$decoy_pgid" ] && [ -n "$decoy_sid" ] || {
    "$BACKMUX_TEST_BIN" stop "$id" >/dev/null 2>&1 || true
    [ -n "$decoy_id" ] && "$BACKMUX_TEST_BIN" stop "$decoy_id" >/dev/null 2>&1 || true
    return 1
  }
  [ "$decoy_pgid" != "$real_pgid" ] && [ "$decoy_sid" != "$real_sid" ] || {
    "$BACKMUX_TEST_BIN" stop "$id" >/dev/null 2>&1 || true
    "$BACKMUX_TEST_BIN" stop "$decoy_id" >/dev/null 2>&1 || true
    return 1
  }

  rec=$(record_path "$id") || return 1
  cp "$rec" "$rec.bak" || return 1
  sed -i.tmp \
    -e "s/\"pgid\":[[:space:]]*[0-9][0-9]*/\"pgid\":$decoy_pgid/" \
    -e "s/\"sid\":[[:space:]]*[0-9][0-9]*/\"sid\":$decoy_sid/" \
    "$rec" || return 1
  rm -f "$rec.tmp"
  set +e
  "$BACKMUX_TEST_BIN" stop --print "$id" >/dev/null 2>"$TEST_ROOT/tampered-live-print.err"
  rc=$?
  set -e
  mv "$rec.bak" "$rec" 2>/dev/null || true
  "$BACKMUX_TEST_BIN" stop "$id" >/dev/null 2>&1 || true
  "$BACKMUX_TEST_BIN" stop "$decoy_id" >/dev/null 2>&1 || true
  [ "$rc" -eq 2 ] || { echo "--print on tampered live pgid/sid: rc=$rc (want 2 refused)" >&2; return 1; }
  grep -Eq 'process group/session differs|cannot be signaled' "$TEST_ROOT/tampered-live-print.err" || {
    cat "$TEST_ROOT/tampered-live-print.err" >&2
    return 1
  }
}

test_stop_multiple_ids() {
  local out1 out2 id1 id2 pgid1 pgid2 rc
  out1=$("$BACKMUX_TEST_BIN" -d sleep 300 2>&1) || return 1
  out2=$("$BACKMUX_TEST_BIN" -d sleep 300 2>&1) || return 1
  id1=$(printf '%s\n' "$out1" | extract_id)
  id2=$(printf '%s\n' "$out2" | extract_id)
  pgid1=$(record_pgid "$id1")
  pgid2=$(record_pgid "$id2")
  [ -n "$id1" ] && [ -n "$id2" ] && [ -n "$pgid1" ] && [ -n "$pgid2" ] || return 1
  set +e
  "$BACKMUX_TEST_BIN" stop "$id1" "$id2" >/dev/null
  rc=$?
  set -e
  [ "$rc" -eq 0 ] || return 1
  pgid_terminated "$pgid1" || return 1
  pgid_terminated "$pgid2"
}

test_argument_edges() {
  local rc out
  set +e
  printf '' | "$BACKMUX_TEST_BIN" >"$TEST_ROOT/bare-backmux.out" 2>"$TEST_ROOT/bare-backmux.err"
  rc=$?
  set -e
  [ "$rc" -eq 0 ] || { cat "$TEST_ROOT/bare-backmux.out" "$TEST_ROOT/bare-backmux.err" >&2; return 1; }
  grep -q 'backmux call <program>' "$TEST_ROOT/bare-backmux.out" || { cat "$TEST_ROOT/bare-backmux.out" >&2; return 1; }
  set +e
  "$BACKMUX_TEST_BIN" purge -all >/dev/null 2>"$TEST_ROOT/prune-flag.err"
  rc=$?
  set -e
  [ "$rc" -eq 1 ] || return 1
  grep -q "unknown flag '-all'" "$TEST_ROOT/prune-flag.err" || return 1
  set +e
  "$BACKMUX_TEST_BIN" end >/dev/null 2>&1
  rc=$?
  set -e
  [ "$rc" -eq 1 ] || return 1
  "$BACKMUX_TEST_BIN" --help >/dev/null || return 1
  "$BACKMUX_TEST_BIN" help >/dev/null || return 1
  "$BACKMUX_TEST_BIN" help --help >/dev/null || return 1
  "$BACKMUX_TEST_BIN" help targets | grep -q 'target = label, Backmux ID, ID prefix, process name, or unique' || return 1
  "$BACKMUX_TEST_BIN" help scripting | grep -q 'Exit codes:' || return 1
  "$BACKMUX_TEST_BIN" end -h | grep -q 'usage: backmux end' || return 1
  out=$("$BACKMUX_TEST_BIN" --version) || return 1
  printf '%s\n' "$out" | grep -Eq '^(dev(-[0-9a-f]{7,40}(-dirty)?)?|[0-9a-f]{7,40}|v?[0-9]+\.[0-9]+\.[0-9]+.*)$'
  set +e
  "$BACKMUX_TEST_BIN" -l >/dev/null 2>&1
  rc=$?
  set -e
  [ "$rc" -eq 1 ] || return 1
  set +e
  "$BACKMUX_TEST_BIN" --list >/dev/null 2>&1
  rc=$?
  set -e
  [ "$rc" -eq 1 ] || return 1
  "$BACKMUX_TEST_BIN" -- sleep 1 >/dev/null
}

test_special_chars_args() {
  local out id json
  out=$("$BACKMUX_TEST_BIN" -d echo "hello world" "it's" 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || return 1
  json=$(record_path "$id") || return 1
  [ -f "$json" ] || return 1
  grep -Fq '"hello world"' "$json"
  grep -Fq '"it'"'"'s"' "$json"
}

test_log_capture() {
  local out id log
  out=$("$BACKMUX_TEST_BIN" -d bash -c 'echo out; echo err >&2; sleep 0.1' 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || return 1
  log=$(log_path "$id") || return 1
  sleep 0.4
  [ -f "$log" ] || return 1
  [ ! -e "$log.idx" ] || { echo "a log index sidecar was written" >&2; return 1; }
  ! grep -q '"log"' "$log" || { cat "$log" >&2; return 1; }
  grep -q '^out$' "$log" && grep -q '^err$' "$log" || return 1
  [ "$("$BACKMUX_TEST_BIN" logs "$id" | wc -l | tr -d ' ')" -eq 2 ] || return 1
  [ "$("$BACKMUX_TEST_BIN" logs "$id" -n 1 | wc -l | tr -d ' ')" -eq 1 ] || return 1
  [ -z "$("$BACKMUX_TEST_BIN" logs "$id" -n 0)" ] || return 1
  set +e; "$BACKMUX_TEST_BIN" logs "$id" --filter out >/dev/null 2>&1; rc=$?; set -e
  [ "$rc" -eq 1 ] || { echo "removed --filter flag: rc=$rc (want 1, a usage error)" >&2; return 1; }
}

# logs -n N prints exactly the newest N lines; -f follows to the end and
# drains the last output written before exit.
test_logs_tail_and_follow() {
  "$BACKMUX_TEST_BIN" -dw --name lines -- /bin/sh -c 'i=1; while [ $i -le 50 ]; do echo "line $i"; i=$((i+1)); done; printf "no-newline-tail"' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait lines --timeout 5000 >/dev/null || return 1
  [ "$("$BACKMUX_TEST_BIN" logs lines -n 3)" = "$(printf 'line 49\nline 50\nno-newline-tail')" ] || { "$BACKMUX_TEST_BIN" logs lines -n 3 | od -c | tail -3 >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" logs lines --tail=1)" = "no-newline-tail" ] || return 1
  [ "$("$BACKMUX_TEST_BIN" logs lines -n 1000 | wc -l | tr -d ' ')" -eq 50 ] || return 1
  "$BACKMUX_TEST_BIN" -d --name follower -- /bin/sh -c 'echo first; sleep 1; echo last' >/dev/null || return 1
  out=$("$BACKMUX_TEST_BIN" logs follower -f) || return 1
  [ "$out" = "$(printf 'first\nlast')" ] || { printf '%s\n' "$out" >&2; return 1; }
}

test_start_follow_short_form() {
  local out
  # -f keeps the foreground process streaming; foreground prints no id of its own.
  out=$("$BACKMUX_TEST_BIN" -f bash -c 'echo follow-short' 2>&1) || return 1
  printf '%s\n' "$out" | grep -q 'follow-short'
}


test_tail_verb_existing_id() {
  local out id tailed
  out=$("$BACKMUX_TEST_BIN" -d bash -c 'sleep 0.3; echo from_tail_id; sleep 0.1' 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || return 1
  tailed=$("$BACKMUX_TEST_BIN" tail "$id" 2>&1) || return 1
  printf '%s\n' "$tailed" | grep -q 'from_tail_id'
}

test_persistent_stale_records() {
  local out id store bootfile oldboot list_out stale_id stale_log
  bootfile="$TEST_ROOT/fake_boot_id"
  printf 'boot-a\n' >"$bootfile" || return 1
  out=$(BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" -d bash -c 'echo stale-line; sleep 0.2' 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || return 1
  store="$HOME/.local/state/backmux"
  stale_log=$(log_path "$id" "$store") || return 1
  [ -f "$stale_log" ] || return 1
  "$BACKMUX_TEST_BIN" manager unprotect "$id" session || return 1
  printf 'boot-b\n' >"$bootfile" || return 1
  list_out=$(BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" list all -a) || return 1
  printf '%s\n' "$list_out" | grep -Eq "^$id[[:space:]].*Lost"
  # a plain purge keeps a lost process, and says so and how to remove it
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" purge >/dev/null 2>"$TEST_ROOT/purge-lost.err" || return 1
  grep -q 'Kept 1 lost process .*backmux purge lost removes it' "$TEST_ROOT/purge-lost.err" || { cat "$TEST_ROOT/purge-lost.err" >&2; return 1; }
  set +e
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" stop "$id" >/dev/null 2>"$TEST_ROOT/stop.err"
  [ "$?" -eq 2 ] || return 1
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" kill "$id" >/dev/null 2>"$TEST_ROOT/kill.err"
  [ "$?" -eq 2 ] || return 1
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" stop --print "$id" >/dev/null 2>"$TEST_ROOT/print.err"
  [ "$?" -eq 2 ] || return 1
  set -e
  grep -q 'is lost' "$TEST_ROOT/stop.err"
  grep -q 'is lost' "$TEST_ROOT/kill.err"
  grep -q 'is lost' "$TEST_ROOT/print.err"
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" tail "$id" >"$TEST_ROOT/tail.out" 2>&1 || return 1
  grep -q 'stale-line' "$TEST_ROOT/tail.out"
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" logs "$id" -p >"$TEST_ROOT/dump.out" 2>&1 || return 1
  grep -q 'stale-line' "$TEST_ROOT/dump.out"
  record_exists "$id" "$store" && log_exists "$id" "$store" || return 1
  # purge lost removes the lost one, and says so
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" purge lost >/dev/null 2>"$TEST_ROOT/purge-lost2.err" || return 1
  grep -q 'Removed 1 lost, unsaved process\.' "$TEST_ROOT/purge-lost2.err" || { cat "$TEST_ROOT/purge-lost2.err" >&2; return 1; }
  ! record_exists "$id" "$store" || { echo "purge lost left the lost process" >&2; return 1; }
}


test_boot_unavailable_does_not_force_stale() {
  local out id bootfile list_out rc pgid got
  bootfile="$TEST_ROOT/fake_boot_id"
  printf 'boot-a\n' >"$bootfile" || return 1
  out=$(BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" -d sleep 60 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || return 1
  pgid=$(record_pgid "$id")
  [ -n "$pgid" ] || return 1
  rm -f "$bootfile"
  list_out=$(BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" list all) || return 1
  printf '%s\n' "$list_out" | grep -Eq "^$id[[:space:]].*Running " || return 1
  ! printf '%s\n' "$list_out" | grep -Eq "^$id[[:space:]].*Lost" || return 1
  set +e
  got=$(BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" stop --print "$id" 2>"$TEST_ROOT/missing-boot-print.err")
  rc=$?
  set -e
  [ "$rc" -eq 0 ] || { echo "stop --print with missing boot source: rc=$rc (want 0)" >&2; cat "$TEST_ROOT/missing-boot-print.err" >&2; return 1; }
  [ "$got" = "kill -TERM -- -$pgid" ] || { printf 'got: %s\nwant: kill -TERM -- -%s\n' "$got" "$pgid" >&2; return 1; }
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" stop "$id" >/dev/null
}

test_leader_zombie_group_still_running() {
  local id list_out
  id=$("$BACKMUX_TEST_BIN" -d bash -c 'sleep 60 & exit 0' 2>&1 | extract_id) || return 1
  [ -n "$id" ] || return 1
  sleep 0.3
  list_out=$("$BACKMUX_TEST_BIN" list all) || return 1
  printf '%s\n' "$list_out" | grep -Eq "^$id[[:space:]].*Running " || return 1
  "$BACKMUX_TEST_BIN" end "$id" >/dev/null || return 1
}

test_tail_finished_log_prints_existing_output() {
  local out id tailed
  out=$("$BACKMUX_TEST_BIN" -d bash -c 'echo finished-tail-line' 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || return 1
  sleep 0.2
  tailed=$("$BACKMUX_TEST_BIN" tail "$id" 2>&1) || return 1
  printf '%s\n' "$tailed" | grep -q 'finished-tail-line'
}

test_console_does_not_require_external_attach_tool() {
  local fake_path out id store record sock
  fake_path="$TEST_ROOT/no-tools"
  mkdir -p "$fake_path" || return 1
  out=$(as_user /usr/bin/env PATH="$fake_path" "$BACKMUX_TEST_REAL_BIN" --console /bin/sh -c 'read line; echo "native:$line"' 2>&1) || {
    printf '%s\n' "$out" >&2
    return 1
  }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  # the program ends after the line: attach exits 8 ("the process ended")
  { printf 'ping\n' | as_user /usr/bin/env PATH="$fake_path" "$BACKMUX_TEST_REAL_BIN" console "$id" >"$TEST_ROOT/console-native.out" 2>"$TEST_ROOT/console-native.err" || [ $? -eq 8 ]; } || {
    cat "$TEST_ROOT/console-native.out" "$TEST_ROOT/console-native.err" >&2
    return 1
  }
  grep -q 'native:ping' "$TEST_ROOT/console-native.out" || { cat "$TEST_ROOT/console-native.out" >&2; return 1; }
  store="$HOME/.local/state/backmux"
  record=$(record_path "$id" "$store") || return 1
  sock=$(sed -n 's/.*"console_sock":[[:space:]]*"\([^"]*\)".*/\1/p' "$record" | head -n1)
  [ -n "$sock" ] || { cat "$record" >&2; return 1; }
  "$BACKMUX_TEST_BIN" delete "$id" 2>/dev/null || return 1
  path_absent_soon "$sock" || {
    ls -la "$store" "$store/console" "$(dirname "$sock")" >&2 || true
    return 1
  }
}

test_console_reports_non_console_run() {
  local out id rc
  out=$("$BACKMUX_TEST_BIN" -d sleep 30 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || return 1
  rc=0; "$BACKMUX_TEST_BIN" console "$id" >"$TEST_ROOT/console-none.out" 2>"$TEST_ROOT/console-none.err" || rc=$?
  # 10: the process exists but has no console (the wrong kind of process)
  [ "$rc" -eq 10 ] || { echo "rc=$rc (want 10)" >&2; return 1; }
  grep -q "has no console" "$TEST_ROOT/console-none.err" || { cat "$TEST_ROOT/console-none.err" >&2; return 1; }
  "$BACKMUX_TEST_BIN" stop "$id" >/dev/null || return 1
}

test_console_round_trip_and_log_tee() {
  local out id store record sock
  out=$("$BACKMUX_TEST_BIN" --console /bin/sh -c 'read line; echo "got:$line"' 2>&1) || {
    printf '%s\n' "$out" >&2
    return 1
  }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  store="$HOME/.local/state/backmux"
  record=$(record_path "$id" "$store") || return 1
  grep -q '"console_sock": "' "$record" || { cat "$record" >&2; return 1; }
  sock=$(sed -n 's/.*"console_sock":[[:space:]]*"\([^"]*\)".*/\1/p' "$record" | head -n1)
  [ -n "$sock" ] || { cat "$record" >&2; return 1; }
  "$BACKMUX_TEST_BIN" list all >"$TEST_ROOT/console-list.out" || return 1
  grep -Eq "^$id[[:space:]].*Running " "$TEST_ROOT/console-list.out" || {
    cat "$TEST_ROOT/console-list.out" >&2
    return 1
  }
  # the program ends after the line: attach exits 8 ("the process ended")
  { printf 'ping\n' | "$BACKMUX_TEST_BIN" console "$id" >"$TEST_ROOT/console.out" 2>"$TEST_ROOT/console.err" || [ $? -eq 8 ]; } || {
    cat "$TEST_ROOT/console.out" "$TEST_ROOT/console.err" >&2
    return 1
  }
  grep -q 'got:ping' "$TEST_ROOT/console.out" || { cat "$TEST_ROOT/console.out" >&2; return 1; }
  sleep 0.2
  "$BACKMUX_TEST_BIN" logs "$id" >"$TEST_ROOT/console.log" || return 1
  grep -q 'got:ping' "$TEST_ROOT/console.log" || return 1
  "$BACKMUX_TEST_BIN" delete "$id" 2>/dev/null || return 1
  path_absent_soon "$sock" || {
    ls -la "$store" "$store/console" "$(dirname "$sock")" >&2 || true
    return 1
  }
}

test_console_exit_code_is_recorded() {
  local out id store record rc
  out=$("$BACKMUX_TEST_BIN" --console /bin/sh -c 'read line; echo "console-exit:$line"; exit 7' 2>&1) || {
    printf '%s\n' "$out" >&2
    return 1
  }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  store="$HOME/.local/state/backmux"
  record=$(record_path "$id" "$store") || return 1

  set +e
  printf 'done\n' | "$BACKMUX_TEST_BIN" console "$id" >"$TEST_ROOT/console-exit.out" 2>"$TEST_ROOT/console-exit.err"
  rc=$?
  set -e
  [ "$rc" -eq 8 ] || {
    echo "console attach rc=$rc (want 8: the process ended while attached)" >&2
    cat "$TEST_ROOT/console-exit.out" "$TEST_ROOT/console-exit.err" >&2
    return 1
  }
  grep -q 'console-exit:done' "$TEST_ROOT/console-exit.out" || { cat "$TEST_ROOT/console-exit.out" >&2; return 1; }

  for _ in $(seq 1 50); do
    grep -q '"exit_code": 7' "$record" && break
    sleep 0.1
  done
  grep -q '"state": "exited"' "$record" || { cat "$record" >&2; return 1; }
  grep -q '"exit_code": 7' "$record" || { cat "$record" >&2; return 1; }
  ! grep -q '"ExitCode"' "$record" || { echo "legacy Docker key in native record" >&2; cat "$record" >&2; return 1; }
  "$BACKMUX_TEST_BIN" ps -a | grep -Eq "^$id[[:space:]].*Exited \(7\)" || return 1
  "$BACKMUX_TEST_BIN" delete "$id" 2>/dev/null || return 1
}

test_end_console_call_signals_target() {
  # 'backmux end' on a console process must end the HELD group, not the broker. The
  # target ignores SIGHUP so an incidental PTY hangup cannot masquerade as the
  # group signal: under the pre-anchoring bug the record named the broker, the
  # group survived, and the record fabricated Exited (0). No red test caught this
  # because the best-effort 'stop' cleanups elsewhere (2015-2037, 2068) silently
  # leaked the target; this test is the pin.
  local out id store record pgid sock got ok _
  out=$("$BACKMUX_TEST_BIN" --console /bin/sh -c 'trap "" HUP; sleep 45' 2>&1) || {
    printf '%s\n' "$out" >&2
    return 1
  }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  store="$HOME/.local/state/backmux"
  record=$(record_path "$id" "$store") || return 1
  pgid=$(record_pgid "$id" "$store") || return 1
  [ -n "$pgid" ] || return 1
  # Target-anchoring: pid==pgid==sid names the held sh/sleep, not a backmux broker.
  # Under the bug the recorded group is the broker's and holds no sleep.
  ps -o args= -g "$pgid" >"$TEST_ROOT/end-signal-group.txt" 2>/dev/null || true
  grep -q 'sleep 45' "$TEST_ROOT/end-signal-group.txt" || {
    echo "record pgid $pgid is not the held group:" >&2
    cat "$TEST_ROOT/end-signal-group.txt" >&2
    return 1
  }
  sock=$(sed -n 's/.*"console_sock":[[:space:]]*"\([^"]*\)".*/\1/p' "$record" | head -n1)
  [ -n "$sock" ] || { cat "$record" >&2; return 1; }
  # The honest --print surface names the real group.
  got=$("$BACKMUX_TEST_BIN" stop --print "$id") || return 1
  [ "$got" = "kill -TERM -- -$pgid" ] || {
    echo "stop --print: [$got] want [kill -TERM -- -$pgid]" >&2
    return 1
  }
  # stop, which sends SIGTERM as docker stop does: end would hang this
  # terminal up, and the target ignores hang-ups on purpose (above).
  "$BACKMUX_TEST_BIN" stop "$id" >/dev/null || return 1
  pgid_terminated "$pgid" || { echo "held group $pgid survived end" >&2; return 1; }
  record_ended_soon "$id" "$store" || { cat "$record" >&2; return 1; }
  # Poll the record; never grep list before this (the zombie window renders
  # Exited (0) transiently until the broker's mark lands with 143).
  ok=0
  for _ in $(seq 1 50); do
    grep -q '"exit_code": 143' "$record" && { ok=1; break; }
    sleep 0.1
  done
  [ "$ok" -eq 1 ] || { echo "record did not reach exit_code 143:" >&2; cat "$record" >&2; return 1; }
  grep -q '"term_signal": 15' "$record" || { cat "$record" >&2; return 1; }
  path_absent_soon "$sock" || { ls -la "$(dirname "$sock")" >&2 || true; return 1; }
  "$BACKMUX_TEST_BIN" ps -a | grep -Eq "^$id[[:space:]].*Exited \(143\)" || { "$BACKMUX_TEST_BIN" ps -a >&2; return 1; }
}

test_end_console_call_escalates_to_kill() {
  # SPEC 'end: TERM, then KILL' holds for consoles too. The leader traps both TERM
  # and HUP and keeps a child alive across TERM, so only the KILL escalation can
  # bring the group down; the record must reach exit_code 137 (128+SIGKILL).
  local out id store record pgid ok _
  out=$("$BACKMUX_TEST_BIN" --console /bin/sh -c 'trap "" TERM HUP; while :; do sleep 30; done' 2>&1) || {
    printf '%s\n' "$out" >&2
    return 1
  }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  store="$HOME/.local/state/backmux"
  record=$(record_path "$id" "$store") || return 1
  pgid=$(record_pgid "$id" "$store") || return 1
  [ -n "$pgid" ] || return 1
  "$BACKMUX_TEST_BIN" end "$id" >/dev/null || return 1
  pgid_terminated "$pgid" || { echo "held group $pgid survived end escalation" >&2; return 1; }
  record_ended_soon "$id" "$store" || { cat "$record" >&2; return 1; }
  ok=0
  for _ in $(seq 1 50); do
    grep -q '"exit_code": 137' "$record" && { ok=1; break; }
    sleep 0.1
  done
  [ "$ok" -eq 1 ] || { echo "record did not reach exit_code 137:" >&2; cat "$record" >&2; return 1; }
  grep -q '"term_signal": 9' "$record" || { cat "$record" >&2; return 1; }
}

test_console_broker_term_forwards_to_target() {
  # A raw SIGTERM to the broker pid itself (not routed through 'backmux end') must
  # forward to the held group and clean up the socket. The record no longer names
  # the broker, so without the forwarder a bare kill would orphan the target.
  local out id store record pgid sock broker ok _
  out=$("$BACKMUX_TEST_BIN" --console /bin/sh -c 'trap "" HUP; sleep 45' 2>&1) || {
    printf '%s\n' "$out" >&2
    return 1
  }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  store="$HOME/.local/state/backmux"
  record=$(record_path "$id" "$store") || return 1
  pgid=$(record_pgid "$id" "$store") || return 1
  [ -n "$pgid" ] || return 1
  sock=$(sed -n 's/.*"console_sock":[[:space:]]*"\([^"]*\)".*/\1/p' "$record" | head -n1)
  [ -n "$sock" ] || { cat "$record" >&2; return 1; }
  # The broker is the parent of the target group leader (it forked the target).
  broker=$(ps -o ppid= -p "$pgid" 2>/dev/null | tr -d ' ')
  [ -n "$broker" ] && [ "$broker" -gt 1 ] || { echo "could not find broker for pgid $pgid" >&2; return 1; }
  kill -TERM "$broker" || return 1
  pgid_terminated "$pgid" || { echo "held group $pgid survived broker TERM" >&2; return 1; }
  record_ended_soon "$id" "$store" || { cat "$record" >&2; return 1; }
  ok=0
  for _ in $(seq 1 50); do
    grep -q '"exit_code": 143' "$record" && { ok=1; break; }
    sleep 0.1
  done
  [ "$ok" -eq 1 ] || { echo "record did not reach exit_code 143 after broker TERM:" >&2; cat "$record" >&2; return 1; }
  grep -q '"term_signal": 15' "$record" || { cat "$record" >&2; return 1; }
  path_absent_soon "$sock" || { ls -la "$(dirname "$sock")" >&2 || true; return 1; }
}

test_console_socket_lives_in_store_dir() {
  socket_console_only || return $?
  # The console socket must live inside the store's console directory, never in
  # /tmp, even though the harness's store path is longer than the AF_UNIX
  # sun_path limit (~104). This exercises the relative-bind path.
  local out id store record sock
  out=$("$BACKMUX_TEST_BIN" --console /bin/sh -c 'while read line; do [ "$line" = noop ] && exit 0; done' 2>&1) || {
    printf '%s\n' "$out" >&2
    return 1
  }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  store="$HOME/.local/state/backmux"
  record=$(record_path "$id" "$store") || return 1
  sock=$(sed -n 's/.*"console_sock":[[:space:]]*"\([^"]*\)".*/\1/p' "$record" | head -n1)
  case "$sock" in
    # macOS TMPDIR round-trips through the /private symlink; accept both spellings.
    "$store/console/$id"*.sock|"/private$store/console/$id"*.sock) ;;
    *)
    echo "console socket not in store console dir (got: $sock)" >&2
    "$BACKMUX_TEST_BIN" stop "$id" >/dev/null 2>&1 || true
    return 1
      ;;
  esac
  if [ ! -S "$sock" ]; then
    echo "no socket present at $sock" >&2
    "$BACKMUX_TEST_BIN" stop "$id" >/dev/null 2>&1 || true
    return 1
  fi
  # The socket must be owner-only (0600): it is an exec channel into the run.
  sock_mode=$(file_mode "$sock") || { "$BACKMUX_TEST_BIN" stop "$id" >/dev/null 2>&1 || true; return 1; }
  if [ "$sock_mode" != 600 ]; then
    echo "console socket mode=$sock_mode (want 600)" >&2
    "$BACKMUX_TEST_BIN" stop "$id" >/dev/null 2>&1 || true
    return 1
  fi
  # The relative path must also be connectable when the store path is long.
  # (8: the program ends after the line, while attached)
  { printf 'noop\n' | "$BACKMUX_TEST_BIN" console "$id" >/dev/null 2>"$TEST_ROOT/console-store.err" || [ $? -eq 8 ]; } || {
    cat "$TEST_ROOT/console-store.err" >&2
    "$BACKMUX_TEST_BIN" stop "$id" >/dev/null 2>&1 || true
    return 1
  }
  "$BACKMUX_TEST_BIN" stop "$id" >/dev/null 2>&1 || true
  return 0
}

test_console_target_runs_in_caller_cwd() {
  # Relative-bind temporarily chdir()s into the console dir to bind the socket;
  # it must restore the cwd so the launched process still runs in the caller's
  # working directory, not the console directory.
  local out id logf workdir i ok
  workdir="$TEST_ROOT/console-cwd"
  mkdir -p "$workdir" || return 1
  : > "$workdir/sentinel-file" || return 1
  if [ "$USER_ACTOR_NEEDS_SUDO" -eq 1 ]; then
    chown -R "$TEST_UID:$TEST_GID" "$workdir" || return 1
  fi

  out=$( cd "$workdir" && "$BACKMUX_TEST_BIN" --console /bin/sh -c \
    'if [ -e sentinel-file ]; then echo CWD_OK; else echo CWD_BAD; fi; sleep 30' 2>&1 ) || {
    printf '%s\n' "$out" >&2
    return 1
  }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  logf="$TEST_ROOT/console-cwd.log"
  ok=0
  for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15; do
    "$BACKMUX_TEST_BIN" logs "$id" >"$logf" 2>/dev/null || return 1
    if grep -q CWD_OK "$logf" 2>/dev/null; then ok=1; break; fi
    if grep -q CWD_BAD "$logf" 2>/dev/null; then ok=0; break; fi
    sleep 0.2
  done
  "$BACKMUX_TEST_BIN" stop "$id" >/dev/null 2>&1 || true
  if [ "$ok" -ne 1 ]; then
    echo "target did not run in caller cwd; log:" >&2
    cat "$logf" >&2 2>/dev/null || true
    return 1
  fi
  return 0
}

build_console_protocol_helper() {
  local helper="$TEST_ROOT/console_protocol_helper"
  [ -x "$helper" ] && { printf '%s\n' "$helper"; return 0; }
  cat >"$TEST_ROOT/console_protocol_helper.c" <<'EOF'
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/select.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <sys/un.h>
#include <unistd.h>

static int write_all(int fd, const void *buf, size_t n) {
  const unsigned char *p = (const unsigned char *)buf;
  while (n > 0) {
    ssize_t w = write(fd, p, n);
    if (w < 0 && errno == EINTR) continue;
    if (w <= 0) return -1;
    p += (size_t)w;
    n -= (size_t)w;
  }
  return 0;
}

static int write_frame(int fd, unsigned char type, const char *payload) {
  size_t len = payload ? strlen(payload) : 0;
  unsigned char header[3];
  if (len > UINT16_MAX) return -1;
  header[0] = type;
  header[1] = (unsigned char)((len >> 8) & 0xff);
  header[2] = (unsigned char)(len & 0xff);
  if (write_all(fd, header, sizeof(header)) != 0) return -1;
  return len == 0 ? 0 : write_all(fd, payload, len);
}

int main(int argc, char **argv) {
  if (argc != 4) return 64;
  const char *sock_path = argv[1];
  const char *input = argv[2];
  const char *expect = argv[3];

  /* Connect via a short name relative to the socket's directory, mirroring
   * backmux's own client, so a long store path stays within sun_path. */
  const char *slash = strrchr(sock_path, '/');
  if (!slash || !slash[1]) return 3;
  char dir[4096];
  size_t dlen = (size_t)(slash - sock_path);
  if (dlen >= sizeof(dir)) return 3;
  memcpy(dir, sock_path, dlen);
  dir[dlen] = '\0';
  const char *name = slash + 1;

  int fd = socket(AF_UNIX, SOCK_STREAM, 0);
  if (fd < 0) return 2;
  struct sockaddr_un addr;
  memset(&addr, 0, sizeof(addr));
  addr.sun_family = AF_UNIX;
  if (strlen(name) >= sizeof(addr.sun_path)) return 3;
  strcpy(addr.sun_path, name);
  if (chdir(dir) != 0) return 4;
  if (connect(fd, (struct sockaddr *)&addr, sizeof(addr)) != 0) return 4;
  if (write_all(fd, "\x68\x6f\x6c\x64\x76\x31\0\0", 8) != 0) return 5;
  if (write_frame(fd, 'D', input) != 0) return 6;

  char seen[8192];
  size_t seen_len = 0;
  memset(seen, 0, sizeof(seen));
  for (;;) {
    fd_set rfds;
    FD_ZERO(&rfds);
    FD_SET(fd, &rfds);
    struct timeval tv;
    tv.tv_sec = 3;
    tv.tv_usec = 0;
    int sr = select(fd + 1, &rfds, NULL, NULL, &tv);
    if (sr < 0 && errno == EINTR) continue;
    if (sr <= 0) return 7;
    char buf[512];
    ssize_t n = read(fd, buf, sizeof(buf));
    if (n < 0 && errno == EINTR) continue;
    if (n <= 0) return 8;
    if (write_all(STDOUT_FILENO, buf, (size_t)n) != 0) return 9;
    size_t copy = (size_t)n;
    if (copy > sizeof(seen) - seen_len - 1) copy = sizeof(seen) - seen_len - 1;
    memcpy(seen + seen_len, buf, copy);
    seen_len += copy;
    seen[seen_len] = '\0';
    if (strstr(seen, expect)) {
      if (strcmp(expect, "attach denied") == 0) {
        close(fd);
        return 0;
      }
      break;
    }
  }

  if (write_frame(fd, 'X', NULL) != 0) return 10;
  close(fd);
  return 0;
}
EOF
  "${CC:-cc}" -std=c99 -Wall -Wextra -Werror "$TEST_ROOT/console_protocol_helper.c" -o "$helper"
  printf '%s\n' "$helper"
}

test_console_rejects_unrelated_peer_uid_before_replay() {
  socket_console_only || return $?
  [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] || skip "no root actor"
  [ -n "$SUDO_BIN" ] || skip "sudo unavailable"
  id nobody >/dev/null 2>&1 || skip "no nobody user"
  local attacker_uid
  attacker_uid=$(id -u nobody)
  [ "$attacker_uid" != "0" ] && [ "$attacker_uid" != "$TEST_UID" ] || skip "nobody is not an unrelated user"
  "$SUDO_BIN" -n -u nobody true >/dev/null 2>&1 || skip "cannot run as nobody"

  local out id record sock helper rc log
  out=$("$BACKMUX_TEST_BIN" --console /bin/sh -c 'echo replay-secret; while read line; do echo "got:$line"; [ "$line" = done ] && exit 0; done' 2>&1) || {
    printf '%s\n' "$out" >&2
    return 1
  }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  record=$(record_path "$id") || return 1
  sock=$(sed -n 's/.*"console_sock":[[:space:]]*"\([^"]*\)".*/\1/p' "$record" | head -n1)
  [ -S "$sock" ] || return 1
  log=$(log_path "$id") || return 1

  # Deliberately relax filesystem traversal and socket mode in this temp store
  # so the kernel accepts the unrelated connection attempt; the broker's peer
  # credential check must still reject it before replaying output or forwarding
  # input.
  chmod 0711 "$ACTOR_HOME" "$ACTOR_HOME/.local" "$ACTOR_HOME/.local/state" \
    "$HOME/.local/state/backmux" "$HOME/.local/state/backmux/console" || return 1
  chmod 0666 "$sock" || return 1

  helper=$(build_console_protocol_helper) || return 1
  mkdir -p "$TEST_ROOT/nobody-home" || return 1
  chmod 755 "$TEST_ROOT/nobody-home" || return 1
  set +e
  "$SUDO_BIN" -n -u nobody env HOME="$TEST_ROOT/nobody-home" "$helper" "$sock" 'steal
' 'attach denied' >"$TEST_ROOT/unauth-console.out" 2>"$TEST_ROOT/unauth-console.err"
  rc=$?
  set -e
  [ "$rc" -eq 0 ] || { cat "$TEST_ROOT/unauth-console.out" "$TEST_ROOT/unauth-console.err" >&2; return 1; }
  grep -q 'attach denied' "$TEST_ROOT/unauth-console.out" || { cat "$TEST_ROOT/unauth-console.out" >&2; return 1; }
  ! grep -q 'replay-secret' "$TEST_ROOT/unauth-console.out" || { echo "unauthorized attach received replay" >&2; return 1; }
  sleep 0.2
  ! grep -q 'got:steal' "$log" || { cat "$log" >&2; return 1; }

  # the program ends after the line: attach exits 8 ("the process ended")
  { printf 'done\n' | "$BACKMUX_TEST_BIN" console "$id" >"$TEST_ROOT/authorized-console.out" 2>"$TEST_ROOT/authorized-console.err" || [ $? -eq 8 ]; } || {
    cat "$TEST_ROOT/authorized-console.out" "$TEST_ROOT/authorized-console.err" >&2
    return 1
  }
  grep -q 'got:done' "$TEST_ROOT/authorized-console.out" || { cat "$TEST_ROOT/authorized-console.out" >&2; return 1; }
}

test_console_can_reattach_after_detach() {
  socket_console_only || return $?
  local out id store record sock helper
  out=$("$BACKMUX_TEST_BIN" --console /bin/sh -c 'while read line; do echo "seen:$line"; [ "$line" = done ] && exit 0; done' 2>&1) || {
    printf '%s\n' "$out" >&2
    return 1
  }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  store="$HOME/.local/state/backmux"
  record=$(record_path "$id" "$store") || return 1
  sock=$(sed -n 's/.*"console_sock":[[:space:]]*"\([^"]*\)".*/\1/p' "$record" | head -n1)
  [ -n "$sock" ] || { cat "$record" >&2; return 1; }

  helper=$(build_console_protocol_helper) || return 1
  as_user "$helper" "$sock" 'first
' 'seen:first' >"$TEST_ROOT/console-first.out" 2>"$TEST_ROOT/console-first.err" || {
    cat "$TEST_ROOT/console-first.out" "$TEST_ROOT/console-first.err" >&2
    return 1
  }
  grep -q 'seen:first' "$TEST_ROOT/console-first.out" || { cat "$TEST_ROOT/console-first.out" >&2; return 1; }

  # the program ends after the line: attach exits 8 ("the process ended")
  { printf 'done\n' | "$BACKMUX_TEST_BIN" console "$id" >"$TEST_ROOT/console-second.out" 2>"$TEST_ROOT/console-second.err" || [ $? -eq 8 ]; } || {
    cat "$TEST_ROOT/console-second.out" "$TEST_ROOT/console-second.err" >&2
    return 1
  }
  grep -q 'seen:first' "$TEST_ROOT/console-second.out" || { cat "$TEST_ROOT/console-second.out" >&2; return 1; }
  grep -q 'seen:done' "$TEST_ROOT/console-second.out" || { cat "$TEST_ROOT/console-second.out" >&2; return 1; }
  logf="$TEST_ROOT/console-reconnect.log"
  "$BACKMUX_TEST_BIN" logs "$id" >"$logf" || return 1
  grep -q 'seen:first' "$logf" || { cat "$logf" >&2; return 1; }
  grep -q 'seen:done' "$logf" || { cat "$logf" >&2; return 1; }
  "$BACKMUX_TEST_BIN" delete "$id" 2>/dev/null || return 1
  path_absent_soon "$sock" || {
    ls -la "$store" "$store/console" "$(dirname "$sock")" >&2 || true
    return 1
  }
}

test_save_marks_record_and_is_idempotent() {
  local id name out
  id=$("$BACKMUX_TEST_BIN" -d true 2>&1 | extract_id) || return 1
  [ -n "$id" ] || return 1
  name=$(record_name "$id") || return 1
  [ -n "$name" ] || { echo "run has no generated name" >&2; return 1; }
  # First save: stdout empty, stderr confirms, record flagged.
  out=$("$BACKMUX_TEST_BIN" save "$id" 2>"$TEST_ROOT/save1.err") || { echo "save rc nonzero" >&2; cat "$TEST_ROOT/save1.err" >&2; return 1; }
  [ -z "$out" ] || { echo "save wrote to stdout: [$out]" >&2; return 1; }
  grep -qFx "Saved $name ($id)." "$TEST_ROOT/save1.err" || { cat "$TEST_ROOT/save1.err" >&2; return 1; }
  grep -q '"saved": true' "$(record_path "$id")" || { echo "record not marked saved" >&2; return 1; }
  # Second save is idempotent: still exit 0, same note, no stdout.
  out=$("$BACKMUX_TEST_BIN" save "$name" 2>"$TEST_ROOT/save2.err") || { echo "idempotent save rc nonzero" >&2; return 1; }
  [ -z "$out" ] || { echo "idempotent save wrote to stdout: [$out]" >&2; return 1; }
  grep -qFx "Saved $name ($id)." "$TEST_ROOT/save2.err" || { cat "$TEST_ROOT/save2.err" >&2; return 1; }
}

test_purge_sweep_skips_saved() {
  local saved_id plain_id
  saved_id=$("$BACKMUX_TEST_BIN" -d true 2>&1 | extract_id) || return 1
  plain_id=$("$BACKMUX_TEST_BIN" -d true 2>&1 | extract_id) || return 1
  [ -n "$saved_id" ] && [ -n "$plain_id" ] || return 1
  "$BACKMUX_TEST_BIN" save "$saved_id" >/dev/null 2>&1 || return 1
  record_ended_soon "$saved_id" || return 1
  record_ended_soon "$plain_id" && "$BACKMUX_TEST_BIN" manager unprotect "$plain_id" session || return 1
  "$BACKMUX_TEST_BIN" purge >/dev/null 2>&1 || return 1
  record_exists "$saved_id" || { echo "sweeping purge removed a saved process" >&2; return 1; }
  ! record_exists "$plain_id" || { echo "sweeping purge left an unsaved ended process" >&2; return 1; }
  "$BACKMUX_TEST_BIN" purge -a >/dev/null 2>&1 || return 1
  record_exists "$saved_id" || { echo "purge -a removed a saved process" >&2; return 1; }
}

test_purge_takes_no_process_name() {
  local id name rc
  id=$("$BACKMUX_TEST_BIN" -d true 2>&1 | extract_id) || return 1
  [ -n "$id" ] || return 1
  name=$(record_name "$id") || return 1
  record_ended_soon "$id" || return 1
  # purge is the sweep: a name is refused, pointing to delete, and nothing goes.
  rc=0; "$BACKMUX_TEST_BIN" purge "$name" >"$TEST_ROOT/refuse.out" 2>"$TEST_ROOT/refuse.err" || rc=$?
  [ "$rc" -eq 1 ] || { echo "purge NAME rc=$rc (want 1)" >&2; cat "$TEST_ROOT/refuse.err" >&2; return 1; }
  [ ! -s "$TEST_ROOT/refuse.out" ] || { echo "refusal wrote to stdout" >&2; return 1; }
  grep -qxF "backmux: error: purge takes no process name; to remove one process: backmux delete $name" \
    "$TEST_ROOT/refuse.err" || { cat "$TEST_ROOT/refuse.err" >&2; return 1; }
  rc=0; "$BACKMUX_TEST_BIN" purge --force >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 1 ] || { echo "purge --force rc=$rc (want 1)" >&2; return 1; }
  record_exists "$id" || { echo "a refused purge removed the process" >&2; return 1; }
}

test_delete_removes_saved_ended() {
  local id name
  id=$("$BACKMUX_TEST_BIN" -d true 2>&1 | extract_id) || return 1
  [ -n "$id" ] || return 1
  name=$(record_name "$id") || return 1
  "$BACKMUX_TEST_BIN" save "$id" >/dev/null 2>&1 || return 1
  record_ended_soon "$id" || return 1
  "$BACKMUX_TEST_BIN" delete "$name" 2>"$TEST_ROOT/del-saved.err" || { cat "$TEST_ROOT/del-saved.err" >&2; return 1; }
  grep -qxF "Removed $name." "$TEST_ROOT/del-saved.err" || { cat "$TEST_ROOT/del-saved.err" >&2; return 1; }
  ! record_exists "$id" || { echo "delete did not remove the saved process" >&2; return 1; }
}

test_rm_force_removes_live_saved() {
  local id name pgid out tries=0
  id=$("$BACKMUX_TEST_BIN" -d sleep 300 2>&1 | extract_id) || return 1
  [ -n "$id" ] || return 1
  name=$(record_name "$id") || return 1
  pgid=$(record_pgid "$id") || return 1
  "$BACKMUX_TEST_BIN" save "$id" >/dev/null 2>&1 || return 1
  # -f kills the live process (SIGKILL) and removes it despite the saved flag.
  out=$("$BACKMUX_TEST_BIN" rm -f "$name") || { echo "rm -f of a live saved process failed" >&2; return 1; }
  [ "$out" = "$name" ] || { echo "rm -f printed '$out', not the name given" >&2; return 1; }
  ! record_exists "$id" || { echo "rm -f did not remove the live saved process" >&2; return 1; }
  until pgid_terminated "$pgid"; do
    tries=$((tries + 1))
    [ "$tries" -lt 20 ] || { echo "rm -f left the process group alive" >&2; return 1; }
    sleep 0.1
  done
}

# rm is Docker's: an operand is required; each removed operand is printed as
# typed; a failure goes to stderr while the rest are removed (exit 1); -f kills
# a running process first and skips a name that matches nothing.
test_rm_docker_contract() {
  local rc out
  "$BACKMUX_TEST_BIN" -d --name rma -- true >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" -d --name rmb -- true >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" -d --name rmlive -- sleep 300 >/dev/null 2>&1 || return 1
  name_ended_soon rma && name_ended_soon rmb || return 1
  rc=0; "$BACKMUX_TEST_BIN" rm >"$TEST_ROOT/rm.out" 2>"$TEST_ROOT/rm.err" || rc=$?
  [ "$rc" -eq 1 ] && [ ! -s "$TEST_ROOT/rm.out" ] || { echo "bare rm: rc=$rc" >&2; return 1; }
  grep -qxF "backmux: 'backmux rm' requires at least 1 argument" "$TEST_ROOT/rm.err" || { cat "$TEST_ROOT/rm.err" >&2; return 1; }
  out_has ' rma$' "$BACKMUX_TEST_BIN" list all || { echo "a bare rm removed something" >&2; return 1; }
  rc=0; out=$("$BACKMUX_TEST_BIN" rm rma nosuchname rmb 2>"$TEST_ROOT/rm.err") || rc=$?
  [ "$rc" -eq 1 ] && [ "$out" = "$(printf 'rma\nrmb')" ] || { echo "rm rma nosuchname rmb: rc=$rc out=$out" >&2; return 1; }
  grep -qxF 'Error: No such managed process: nosuchname' "$TEST_ROOT/rm.err" || { cat "$TEST_ROOT/rm.err" >&2; return 1; }
  rc=0; "$BACKMUX_TEST_BIN" rm rmlive >/dev/null 2>"$TEST_ROOT/rm.err" || rc=$?
  [ "$rc" -eq 1 ] && grep -q 'process is running' "$TEST_ROOT/rm.err" || { echo "rm rmlive: rc=$rc" >&2; cat "$TEST_ROOT/rm.err" >&2; return 1; }
  out=$("$BACKMUX_TEST_BIN" rm -f rmlive nosuchname) || { echo "rm -f rmlive nosuchname failed" >&2; return 1; }
  [ "$out" = rmlive ] || { echo "rm -f printed: $out" >&2; return 1; }
  ! out_has ' rmlive$' "$BACKMUX_TEST_BIN" list all || { echo "rm -f left the process" >&2; return 1; }
}

# rm resolves as docker rm does: an exact ID, an exact name, or an ID prefix
# that fits one process - never a name prefix or a place. An ambiguous prefix
# and an empty name are errors with -f too; slashes around a name go.
test_rm_docker_resolution() {
  local i c f rc out
  for i in $(seq 1 20); do "$BACKMUX_TEST_BIN" -dw true >/dev/null 2>&1; done
  "$BACKMUX_TEST_BIN" -dw --name resolvee -- true >/dev/null 2>&1 || return 1
  name_ended_soon resolvee || return 1
  c=$(ls "$HOME/.local/state/backmux/"*.json | xargs -n1 basename | cut -c1 | sort | uniq -d | head -1)
  [ -n "$c" ] || { skip "no two ids share a first digit"; return; }
  for f in --name-unused -f; do
    [ "$f" = -f ] || f=
    rc=0; "$BACKMUX_TEST_BIN" rm ${f:+"$f"} "$c" >/dev/null 2>"$TEST_ROOT/rmr.err" || rc=$?
    [ "$rc" -eq 1 ] && grep -qxF "Error: multiple IDs found with provided prefix: $c" "$TEST_ROOT/rmr.err" ||
      { echo "rm $f $c: rc=$rc" >&2; cat "$TEST_ROOT/rmr.err" >&2; return 1; }
    rc=0; "$BACKMUX_TEST_BIN" rm ${f:+"$f"} '' >/dev/null 2>"$TEST_ROOT/rmr.err" || rc=$?
    [ "$rc" -eq 1 ] && grep -qxF 'Error: managed process name cannot be empty' "$TEST_ROOT/rmr.err" ||
      { echo "rm $f '': rc=$rc" >&2; cat "$TEST_ROOT/rmr.err" >&2; return 1; }
  done
  rc=0; "$BACKMUX_TEST_BIN" rm resolv >/dev/null 2>"$TEST_ROOT/rmr.err" || rc=$?
  [ "$rc" -eq 1 ] && grep -qxF 'Error: No such managed process: resolv' "$TEST_ROOT/rmr.err" ||
    { echo "rm took a name prefix: rc=$rc" >&2; cat "$TEST_ROOT/rmr.err" >&2; return 1; }
  out=$("$BACKMUX_TEST_BIN" rm /resolvee/) || return 1
  [ "$out" = /resolvee/ ] && ! out_has ' resolvee$' "$BACKMUX_TEST_BIN" list all || { echo "rm /resolvee/: $out" >&2; return 1; }
}

# A record that cannot be unlinked was not removed, whichever command tried:
# rm prints nothing on stdout and exits 1; delete and purge say so and fail.
test_failed_record_unlink_is_no_removal() {
  local rc out
  "$BACKMUX_TEST_BIN" -dw --name stuck -- true >/dev/null 2>&1 || return 1
  name_ended_soon stuck && "$BACKMUX_TEST_BIN" manager unprotect stuck session || return 1
  rc=0; out=$(BACKMUX_TEST_UNLINK_FAILS=1 "$BACKMUX_TEST_BIN" rm stuck 2>"$TEST_ROOT/ul.err") || rc=$?
  [ "$rc" -eq 1 ] && [ -z "$out" ] && grep -q 'its record could not be removed' "$TEST_ROOT/ul.err" ||
    { echo "rm: rc=$rc out=$out" >&2; cat "$TEST_ROOT/ul.err" >&2; return 1; }
  rc=0; BACKMUX_TEST_UNLINK_FAILS=1 "$BACKMUX_TEST_BIN" delete stuck 2>"$TEST_ROOT/ul.err" || rc=$?
  [ "$rc" -ne 0 ] && grep -q 'cannot delete stuck: its record could not be removed' "$TEST_ROOT/ul.err" &&
    ! grep -q '^Removed' "$TEST_ROOT/ul.err" || { echo "delete: rc=$rc" >&2; cat "$TEST_ROOT/ul.err" >&2; return 1; }
  rc=0; BACKMUX_TEST_UNLINK_FAILS=1 "$BACKMUX_TEST_BIN" purge 2>"$TEST_ROOT/ul.err" || rc=$?
  [ "$rc" -ne 0 ] && grep -qx 'Removed 0 ended, unsaved processes.' "$TEST_ROOT/ul.err" &&
    grep -q 'could not be removed' "$TEST_ROOT/ul.err" || { echo "purge: rc=$rc" >&2; cat "$TEST_ROOT/ul.err" >&2; return 1; }
  out_has ' stuck$' "$BACKMUX_TEST_BIN" list all || { echo "a refused unlink lost the record" >&2; return 1; }
  "$BACKMUX_TEST_BIN" delete stuck 2>/dev/null || return 1
}

test_rename_of_saved_call_keeps_protection() {
  local id newname rc
  id=$("$BACKMUX_TEST_BIN" -d true 2>&1 | extract_id) || return 1
  [ -n "$id" ] || return 1
  "$BACKMUX_TEST_BIN" save "$id" >/dev/null 2>&1 || return 1
  record_ended_soon "$id" || return 1
  "$BACKMUX_TEST_BIN" rename "$id" keptsafe >/dev/null 2>&1 || { echo "rename failed" >&2; return 1; }
  grep -q '"saved": true' "$(record_path "$id")" || { echo "rename cleared the saved flag" >&2; return 1; }
  "$BACKMUX_TEST_BIN" purge >/dev/null 2>&1 || return 1
  record_exists "$id" || { echo "purge removed a renamed saved process" >&2; return 1; }
  "$BACKMUX_TEST_BIN" delete keptsafe >/dev/null 2>&1 || true
}

test_rename_keeps_an_unsaved_call_unsaved() {
  local id
  id=$("$BACKMUX_TEST_BIN" -d true 2>&1 | extract_id) || return 1
  [ -n "$id" ] || return 1
  record_ended_soon "$id" && "$BACKMUX_TEST_BIN" manager unprotect "$id" session || return 1
  "$BACKMUX_TEST_BIN" rename "$id" temporary >"$TEST_ROOT/rename.out" 2>"$TEST_ROOT/rename.err" || return 1
  [ ! -s "$TEST_ROOT/rename.out" ] && [ ! -s "$TEST_ROOT/rename.err" ] || return 1
  grep -q '"saved": false' "$(record_path "$id")" || return 1
  "$BACKMUX_TEST_BIN" purge >/dev/null 2>&1 || return 1
  ! record_exists "$id"
}

test_redial_honors_recorded_foreground_mode() {
  local out
  # A brief tail on the recipe so the foreground stream is deterministically
  # observable before the child exits (siblings below do the same); the test
  # pins redial honoring the foreground MODE, not zero-latency capture.
  "$BACKMUX_TEST_BIN" --name fgredial -- /bin/sh -c 'echo fg-redial-hit; sleep 0.2' >/dev/null 2>&1 || return 1
  # Foreground recipe: redial streams the output and prints no id of its own.
  out=$("$BACKMUX_TEST_BIN" fgredial 2>/dev/null) || return 1
  printf '%s\n' "$out" | grep -q 'fg-redial-hit' || { echo "foreground redial did not stream output: [$out]" >&2; return 1; }
  ! printf '%s\n' "$out" | grep -qE '^[0-9a-f]{12}$' || { echo "foreground redial printed a detached id" >&2; return 1; }
  # An explicit -d on the redial overrides the recipe and detaches.
  out=$("$BACKMUX_TEST_BIN" -d fgredial 2>/dev/null) || return 1
  printf '%s\n' "$out" | grep -qE '^[0-9a-f]{12}$' || { echo "-d override did not detach: [$out]" >&2; return 1; }
}

test_redial_honors_recorded_detached_mode() {
  local id out
  id=$("$BACKMUX_TEST_BIN" -d --name dredial /bin/sh -c 'echo d-redial; sleep 0.1' 2>&1 | extract_id) || return 1
  [ -n "$id" ] || return 1
  record_ended_soon "$id" || return 1
  # Detached recipe: bare redial detaches and prints the 12-hex id.
  out=$("$BACKMUX_TEST_BIN" dredial 2>/dev/null) || return 1
  printf '%s\n' "$out" | grep -qE '^[0-9a-f]{12}$' || { echo "detached redial did not print a bare id: [$out]" >&2; return 1; }
}

test_redial_honors_recorded_console_mode() {
  command -v script >/dev/null 2>&1 || skip "script not available"
  local sm id out
  pty_run "$BACKMUX_TEST_BIN -it --name itredial /bin/sh -c 'echo it-live-hit; sleep 0.4'" >/dev/null 2>&1 || true
  sm=$("$BACKMUX_TEST_BIN" inspect itredial 2>/dev/null | sed -n 's/.*"tty": \(true\).*/\1/p' | head -n1)
  [ "$sm" = "true" ] || { echo "itredial recipe tty=$sm (want true)" >&2; return 1; }
  id=$("$BACKMUX_TEST_BIN" inspect itredial 2>/dev/null | sed -n 's/.*"id": "\([0-9a-f]*\)".*/\1/p' | head -n1)
  [ -n "$id" ] || return 1
  record_ended_soon "$id" || return 1
  # Console recipe: bare redial replays on a PTY (attaches) rather than detaching.
  out=$(pty_run "$BACKMUX_TEST_BIN itredial" 2>&1) || true
  printf '%s\n' "$out" | grep -q 'it-live-hit' || { printf '%s\n' "$out" >&2; echo "console redial did not replay on a PTY" >&2; return 1; }
  ! printf '%s\n' "$out" | grep -qE '^[0-9a-f]{12}$' || { echo "console redial detached instead of attaching" >&2; return 1; }
  record_ended_soon "$id" || return 1
  sm=$("$BACKMUX_TEST_BIN" inspect itredial 2>/dev/null | sed -n 's/.*"tty": \(true\).*/\1/p' | head -n1)
  [ "$sm" = "true" ] || { echo "console redial rewrote recipe tty=$sm (want true)" >&2; return 1; }
}

# delete <id> is the removal of one named process (purge takes no names).
test_delete_by_id() {
  local out1 out2 id1 id2 store
  out1=$("$BACKMUX_TEST_BIN" -d true 2>&1) || return 1
  out2=$("$BACKMUX_TEST_BIN" -d true 2>&1) || return 1
  id1=$(printf '%s\n' "$out1" | extract_id)
  id2=$(printf '%s\n' "$out2" | extract_id)
  [ -n "$id1" ] && [ -n "$id2" ] || return 1
  store="$HOME/.local/state/backmux"
  record_ended_soon "$id1" || return 1
  "$BACKMUX_TEST_BIN" delete "$id1" 2>/dev/null || return 1
  ! record_exists "$id1" "$store" && ! log_exists "$id1" "$store" || return 1
  record_exists "$id2" "$store" && log_exists "$id2" "$store"
}

test_prune_all_keeps_running() {
  local out1 out2 id1 id2 store
  out1=$("$BACKMUX_TEST_BIN" -d sleep 300 2>&1) || return 1
  out2=$("$BACKMUX_TEST_BIN" -d true 2>&1) || return 1
  id1=$(printf '%s\n' "$out1" | extract_id)
  id2=$(printf '%s\n' "$out2" | extract_id)
  [ -n "$id1" ] && [ -n "$id2" ] || return 1
  store="$HOME/.local/state/backmux"
  "$BACKMUX_TEST_BIN" manager unprotect "$id2" session && "$BACKMUX_TEST_BIN" manager unprotect "$id2" log || return 1
  "$BACKMUX_TEST_BIN" prune -a >/dev/null || return 1
  record_exists "$id1" "$store" || return 1
  ! record_exists "$id2" "$store" || return 1
  ! log_exists "$id2" "$store" || return 1
}

test_transactional_record_write_failure() {
  local rc pids
  set +e
  BACKMUX_TEST_FAIL_RECORD_WRITE=1 "$BACKMUX_TEST_BIN" -d bash -c 'exec -a backmux_txn_test_sleep sleep 60' >/dev/null 2>&1
  rc=$?
  set -e
  [ "$rc" -eq 1 ] || return 1
  # Detect a leaked process via ps (a required tool) rather than pgrep with
  # `|| true`, which would pass vacuously if pgrep were absent.
  pids=$(ps -eo pid=,args= | awk '/backmux_txn_test_sleep/ && !/awk/ {print $1}')
  [ -z "$pids" ]
}


make_fake_sudo() {
  mkdir -p "$TEST_ROOT/fakebin" || return 1
  cat > "$TEST_ROOT/fakebin/sudo" <<'SH'
#!/usr/bin/env bash
: "${BACKMUX_FAKE_SUDO_ARGV:?}"
printf '%s\n' "$@" > "$BACKMUX_FAKE_SUDO_ARGV"
exit "${BACKMUX_FAKE_SUDO_RC:-77}"
SH
  chmod 755 "$TEST_ROOT/fakebin" "$TEST_ROOT/fakebin/sudo" || return 1
  export BACKMUX_FAKE_SUDO_ARGV="$TEST_ROOT/sudo.argv"
  : > "$BACKMUX_FAKE_SUDO_ARGV" || return 1
  chmod 0666 "$BACKMUX_FAKE_SUDO_ARGV" || return 1
  export BACKMUX_FAKE_SUDO_RC=77
  export PATH="$TEST_ROOT/fakebin:$PATH"
}

write_public_index_fixture() {
  local id="$1" state="${2:-running}" started="${3:-2026-06-15T18:42:11Z}" alias="${4:-}"
  mkdir -p "$BACKMUX_TEST_SYSTEM_STATE_DIR/public" || return 1
  chmod 755 "$BACKMUX_TEST_SYSTEM_STATE_DIR" "$BACKMUX_TEST_SYSTEM_STATE_DIR/public" || return 1
  local alias_json=""
  if [ -n "$alias" ]; then
    alias_json="\"alias\":\"$alias\","
  fi
  cat > "$BACKMUX_TEST_SYSTEM_STATE_DIR/public/$id.json" <<JSON
{"id":"$id","root_managed":true,"requires_elevation":true,${alias_json}"state_hint":"$state","started_at":"$started","argv":["secret"],"cmdline_display":"secret command"}
JSON
  chmod 0644 "$BACKMUX_TEST_SYSTEM_STATE_DIR/public/$id.json" || return 1
}


test_cap_flags_are_rejected() {
  # The grants-era capability flags were deleted; like -p/-v they are
  # rejected honestly rather than accepted and ignored.
  set +e
  "$BACKMUX_TEST_BIN" --cap-add NET_BIND_SERVICE -- true >/dev/null 2>"$TEST_ROOT/cap-add.err"
  rc=$?
  set -e
  [ "$rc" -eq 1 ] || { echo "cap-add: rc=$rc (want 1)" >&2; cat "$TEST_ROOT/cap-add.err" >&2; return 1; }
  grep -q 'does not manage capabilities' "$TEST_ROOT/cap-add.err" || { cat "$TEST_ROOT/cap-add.err" >&2; return 1; }
  set +e
  "$BACKMUX_TEST_BIN" --cap-drop=ALL -- true >/dev/null 2>"$TEST_ROOT/cap-drop.err"
  rc=$?
  set -e
  [ "$rc" -eq 1 ] || { echo "cap-drop: rc=$rc (want 1)" >&2; cat "$TEST_ROOT/cap-drop.err" >&2; return 1; }
  grep -q 'does not manage capabilities' "$TEST_ROOT/cap-drop.err" || { cat "$TEST_ROOT/cap-drop.err" >&2; return 1; }
}

test_docker_rm_removes_run_artifacts_after_exit() {
  local out id store json log
  store="$HOME/.local/state/backmux"
  out=$("$BACKMUX_TEST_BIN" -d --rm -- /bin/sh -c 'echo rm-gone; sleep 0.3' 2>&1) || { printf '%s\n' "$out" >&2; return 1; }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  json=$(record_path "$id" "$store") || { find "$store" -maxdepth 1 -type f -print >&2 || true; return 1; }
  log=$(log_path "$id" "$store") || { find "$store" -maxdepth 1 -type f -print >&2 || true; return 1; }
  [ -f "$json" ] || { find "$store" -maxdepth 1 -type f -print >&2 || true; return 1; }
  [ -f "$log" ] || { find "$store" -maxdepth 1 -type f -print >&2 || true; return 1; }
  sleep 0.1
  [ -f "$json" ] || { echo "--rm removed record before process exit" >&2; return 1; }
  path_absent_soon "$json" || { echo "--rm did not remove record $json" >&2; cat "$json" >&2 2>/dev/null || true; return 1; }
  path_absent_soon "$log" || { echo "--rm did not remove log $log" >&2; return 1; }
}

# --rm, Docker-style: kill/end remove the process before they return (the name is
# free at once), and wait reports the exit code even when removal won the race.
test_rm_removed_on_kill_end_and_wait_reports_code() {
  local f out
  for f in -d -dt; do
    "$BACKMUX_TEST_BIN" $f --rm --name rmk -- sleep 30 >/dev/null || return 1
    "$BACKMUX_TEST_BIN" kill rmk >/dev/null || return 1
    ! "$BACKMUX_TEST_BIN" list all | grep -q ' rmk$' || { echo "$f: --rm process still listed after kill" >&2; return 1; }
    "$BACKMUX_TEST_BIN" $f --rm --name rmk -- sleep 30 >/dev/null || { echo "$f: name not free after kill" >&2; return 1; }
    "$BACKMUX_TEST_BIN" end rmk >/dev/null || return 1
    ! "$BACKMUX_TEST_BIN" list all | grep -q ' rmk$' || { echo "$f: --rm process still listed after end" >&2; return 1; }
    # wait while it runs: the code, then the name is free
    "$BACKMUX_TEST_BIN" $f --rm --name rmw -- /bin/sh -c 'sleep 0.4; exit 3' >/dev/null || return 1
    out=$("$BACKMUX_TEST_BIN" wait rmw) || return 1
    [ "$out" = 3 ] || { echo "$f: wait printed '$out', want 3" >&2; return 1; }
    "$BACKMUX_TEST_BIN" $f --rm --name rmw -- true >/dev/null || { echo "$f: name not free after wait" >&2; return 1; }
    # wait after it was already removed: the exit it left behind
    "$BACKMUX_TEST_BIN" $f --rm --name rmg -- /bin/sh -c 'exit 7' >/dev/null || return 1
    sleep 1
    out=$("$BACKMUX_TEST_BIN" wait rmg) || { echo "$f: wait on a removed --rm process failed" >&2; return 1; }
    [ "$out" = 7 ] || { echo "$f: wait after removal printed '$out', want 7" >&2; return 1; }
  done
}

# A process's helpers (reaper, log pump, --rm watcher) leave the caller's session:
# an agent harness that SIGKILLs the caller's process group the moment the
# command returns must not lose the process's output, exit code, or --rm.
test_call_survives_caller_group_kill() {
  python3 - "$BACKMUX_TEST_BIN" <<'PY' || return 1
import os, signal, subprocess, sys
backmux = sys.argv[1]
pid = os.fork()
if pid == 0:
    os.setsid()  # a fresh group, like a harness running one tool process
    subprocess.run([backmux, "-dw", "--name", "grpk", "--", "/bin/sh", "-c", "sleep 0.4; echo late-line; exit 5"],
                   stdout=subprocess.DEVNULL)
    subprocess.run([backmux, "-d", "--rm", "--name", "grpr", "--", "/bin/sh", "-c", "sleep 0.4; exit 2"],
                   stdout=subprocess.DEVNULL)
    os.killpg(0, signal.SIGKILL)
os.waitpid(pid, 0)
PY
  [ "$("$BACKMUX_TEST_BIN" wait grpk --timeout 10000)" = 5 ] || { echo "exit code lost when the caller's group was killed" >&2; return 1; }
  "$BACKMUX_TEST_BIN" logs grpk | grep -qx late-line || { echo "output lost when the caller's group was killed" >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" wait grpr --timeout 10000)" = 2 ] || { echo "--rm exit lost when the caller's group was killed" >&2; return 1; }
  sleep 0.5
  ! "$BACKMUX_TEST_BIN" list all | grep -q ' grpr$' || { echo "--rm process left behind when the caller's group was killed" >&2; return 1; }
}

test_env_flag_is_recipe_data_only() {
  local out id store fake record log
  store="$HOME/.local/state/backmux"
  fake="$TEST_ROOT/fake-home"
  mkdir -p "$fake" || return 1
  out=$("$BACKMUX_TEST_BIN" -d -e HOME="$fake" -e BACKMUX_MARKER=recipe -- /bin/sh -c 'echo "home:$HOME marker:$BACKMUX_MARKER"' 2>&1) || { printf '%s\n' "$out" >&2; return 1; }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  record=$(record_path "$id" "$store") || { echo "-e HOME relocated the record store" >&2; return 1; }
  [ -f "$record" ] || { echo "-e HOME relocated the record store" >&2; return 1; }
  [ ! -d "$fake/.local/state/backmux" ] || { echo "-e HOME leaked into backmux's own environment" >&2; return 1; }
  record_ended_soon "$id" || return 1
  log=$(log_path "$id" "$store") || return 1
  grep -q "home:$fake marker:recipe" "$log" || { cat "$log" >&2; return 1; }
  out=$("$BACKMUX_TEST_BIN" -d -e PATH=/nonexistent -- sleep 0.1 2>&1) || { echo "-e PATH broke invoking-PATH command resolution" >&2; printf '%s\n' "$out" >&2; return 1; }
}


test_raw_start_does_not_steal_trailing_system() {
  local out id log
  out=$("$BACKMUX_TEST_BIN" -d sh -c 'printf "arg:%s\n" "$1"' sh --system 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || return 1
  sleep 0.2
  "$BACKMUX_TEST_BIN" logs --plain "$id" >"$TEST_ROOT/raw-start.log" || return 1
  grep -q '^arg:--system$' "$TEST_ROOT/raw-start.log"
}

test_public_root_index_list_is_redacted() {
  write_public_index_fixture abc12345cafe running 2026-06-15T18:42:11Z || return 1
  # Public root-index rows appear with -a in redacted form: the USER and COMMAND
  # cells both read the literal "hidden" (exists-but-not-yours-to-see, not "-"),
  # and the STATUS reflects the projected state.
  "$BACKMUX_TEST_BIN" list all -a >"$TEST_ROOT/list.out" 2>"$TEST_ROOT/list.err" || return 1
  # Projected rows retain the observed state.
  grep -Eq '^abc12345cafe[[:space:]]+hidden[[:space:]]+Unknown[[:space:]]+hidden[[:space:]]+hidden[[:space:]].*[[:space:]]Running ' "$TEST_ROOT/list.out" || { cat "$TEST_ROOT/list.out" >&2; return 1; }
  ! grep -q 'secret' "$TEST_ROOT/list.out"
}

test_public_root_index_list_reads_projected_state() {
  local id=deadbeefcafe
  mkdir -p "$BACKMUX_TEST_SYSTEM_STATE_DIR/public" || return 1
  chmod 755 "$BACKMUX_TEST_SYSTEM_STATE_DIR" "$BACKMUX_TEST_SYSTEM_STATE_DIR/public" || return 1
  cat > "$BACKMUX_TEST_SYSTEM_STATE_DIR/public/$id.json" <<'JSON'
{
  "id": "deadbeefcafe",
  "root_managed": true,
  "state_hint": "exited",
  "created_at": "2026-06-15T18:42:10Z",
  "started_at": "2026-06-15T18:42:11Z",
  "ended_at": "2026-06-15T18:42:12Z",
  "exit_code": 7,
  "running": false,
  "argv": ["secret"],
  "cmdline_display": "secret command"
}
JSON
  chmod 0644 "$BACKMUX_TEST_SYSTEM_STATE_DIR/public/$id.json" || return 1
  # A recorded exit reads like any process's ("Exited (7)"); USER and COMMAND
  # stay redacted to the literal "hidden". Ended public rows need -a.
  "$BACKMUX_TEST_BIN" list all -a >"$TEST_ROOT/list.out" 2>"$TEST_ROOT/list.err" || return 1
  grep -Eq '^deadbeefcafe[[:space:]]+hidden[[:space:]]+Unknown[[:space:]]+hidden[[:space:]]+hidden[[:space:]].*[[:space:]]Exited \(7\)([[:space:]]|$)' "$TEST_ROOT/list.out" || { cat "$TEST_ROOT/list.out" >&2; return 1; }
  ! grep -q 'secret' "$TEST_ROOT/list.out"
}

# `backmux list all` is the ledger: a user's own processes, live and past, with a
# USER column naming the caller; plain `backmux list` (and -l/--live) shows the
# running ones - the question asked most.
test_list_default_is_full_ledger_live_narrows() {
  local live_out ended_out live_id ended_id me
  me="$TEST_USER" # the acting user (as root, the suite acts as a test user)
  live_out=$("$BACKMUX_TEST_BIN" -d --name ledger_live sleep 300 2>&1) || return 1
  live_id=$(printf '%s\n' "$live_out" | extract_id); [ -n "$live_id" ] || return 1
  ended_out=$("$BACKMUX_TEST_BIN" -dw --name ledger_past /bin/sh -c 'exit 4' 2>&1) || return 1
  ended_id=$(printf '%s\n' "$ended_out" | extract_id); [ -n "$ended_id" ] || return 1
  record_ended_soon "$ended_id" || return 1
  # Default view: the USER column, then both the live and the past process, each
  # attributed to the calling user.
  "$BACKMUX_TEST_BIN" list all >"$TEST_ROOT/ledger.out" 2>&1 || return 1
  grep -Eq "^BACKMUX ID[[:space:]]+USER[[:space:]]+TYPE[[:space:]]+SHELL[[:space:]]+COMMAND[[:space:]]+PID[[:space:]]+PORTS[[:space:]]+SAVED[[:space:]]+STATE[[:space:]]+NAME$" "$TEST_ROOT/ledger.out" || { cat "$TEST_ROOT/ledger.out" >&2; return 1; }
  grep -Eq "^$live_id[[:space:]]+$me[[:space:]].*Running " "$TEST_ROOT/ledger.out" || { cat "$TEST_ROOT/ledger.out" >&2; return 1; }
  grep -Eq "^$ended_id[[:space:]]+$me[[:space:]].*Exited \\(4\\)" "$TEST_ROOT/ledger.out" || { cat "$TEST_ROOT/ledger.out" >&2; return 1; }
  # -l (and its --live long form) drop the past process, keep the live one.
  local flag
  for flag in -l --live; do
    "$BACKMUX_TEST_BIN" list all "$flag" >"$TEST_ROOT/live.out" 2>&1 || return 1
    grep -Eq "^$live_id[[:space:]].*Running " "$TEST_ROOT/live.out" || { cat "$TEST_ROOT/live.out" >&2; return 1; }
    ! grep -q "^$ended_id" "$TEST_ROOT/live.out" || { echo "$flag still showed the past process" >&2; cat "$TEST_ROOT/live.out" >&2; return 1; }
  done
  "$BACKMUX_TEST_BIN" list >"$TEST_ROOT/plain.out" 2>&1 || return 1
  grep -Eq "^$live_id[[:space:]].*Running " "$TEST_ROOT/plain.out" || { cat "$TEST_ROOT/plain.out" >&2; return 1; }
  ! grep -q "^$ended_id" "$TEST_ROOT/plain.out" || { echo "plain list showed the stopped process" >&2; return 1; }
  "$BACKMUX_TEST_BIN" stop "$live_id" >/dev/null 2>&1 || true
}

# `backmux list <name>` narrows the ledger to the process whose NAME matches. Regression
# for the filter matching the deleted profile-era alias field, which nothing set,
# so a named lookup of a real process printed an empty table.
test_list_name_filter_matches_call_name() {
  local out webby_id other_id
  out=$("$BACKMUX_TEST_BIN" -d --name webby sleep 300 2>&1) || return 1
  webby_id=$(printf '%s\n' "$out" | extract_id); [ -n "$webby_id" ] || return 1
  out=$("$BACKMUX_TEST_BIN" -d --name other_call sleep 300 2>&1) || return 1
  other_id=$(printf '%s\n' "$out" | extract_id); [ -n "$other_id" ] || return 1
  "$BACKMUX_TEST_BIN" list all webby >"$TEST_ROOT/named.out" 2>&1 || return 1
  grep -Eq "^$webby_id[[:space:]].*[[:space:]]webby$" "$TEST_ROOT/named.out" || { cat "$TEST_ROOT/named.out" >&2; return 1; }
  ! grep -q 'other_call' "$TEST_ROOT/named.out" || { echo "name filter leaked another process" >&2; cat "$TEST_ROOT/named.out" >&2; return 1; }
  "$BACKMUX_TEST_BIN" stop "$webby_id" >/dev/null 2>&1 || true
  "$BACKMUX_TEST_BIN" stop "$other_id" >/dev/null 2>&1 || true
}

# list -a renders the observed ports root projected into a global process's public
# entry, in the same redacted row (USER and COMMAND both "hidden").
test_list_all_renders_global_ports_projection() {
  local id=facefeed1234
  mkdir -p "$BACKMUX_TEST_SYSTEM_STATE_DIR/public" || return 1
  chmod 755 "$BACKMUX_TEST_SYSTEM_STATE_DIR" "$BACKMUX_TEST_SYSTEM_STATE_DIR/public" || return 1
  cat > "$BACKMUX_TEST_SYSTEM_STATE_DIR/public/$id.json" <<'JSON'
{"id":"facefeed1234","root_managed":true,"name":"global_web","state_hint":"running","created_at":"2026-06-15T18:42:11Z","observed_ports":"127.0.0.1:8080/tcp, [::]:9090/tcp","argv":["secret"],"cmdline_display":"secret command"}
JSON
  chmod 0644 "$BACKMUX_TEST_SYSTEM_STATE_DIR/public/$id.json" || return 1
  "$BACKMUX_TEST_BIN" list all -a >"$TEST_ROOT/list.out" 2>&1 || return 1
  # The redacted row shows the generated name and the projected ports; USER and
  # COMMAND read "hidden" and the command line never appears.
  grep -Eq "^${id:0:12}[[:space:]]+hidden[[:space:]]+Unknown[[:space:]]+hidden[[:space:]]+hidden[[:space:]].*127\\.0\\.0\\.1:8080/tcp.*global_web$" "$TEST_ROOT/list.out" || { cat "$TEST_ROOT/list.out" >&2; return 1; }
  ! grep -q 'secret' "$TEST_ROOT/list.out"
}

# `backmux list -s/--system` (and the equivalent `--system list`) is exactly the
# redacted global view: no personal processes leak into it.
test_system_list_is_redacted_global_only() {
  local out personal_id gid=beadfeed5678 form
  out=$("$BACKMUX_TEST_BIN" -d --name my_personal sleep 300 2>&1) || return 1
  personal_id=$(printf '%s\n' "$out" | extract_id); [ -n "$personal_id" ] || return 1
  mkdir -p "$BACKMUX_TEST_SYSTEM_STATE_DIR/public" || return 1
  chmod 755 "$BACKMUX_TEST_SYSTEM_STATE_DIR" "$BACKMUX_TEST_SYSTEM_STATE_DIR/public" || return 1
  cat > "$BACKMUX_TEST_SYSTEM_STATE_DIR/public/$gid.json" <<'JSON'
{"id":"beadfeed5678","root_managed":true,"name":"global_only","state_hint":"running","created_at":"2026-06-15T18:42:11Z","argv":["secret"],"cmdline_display":"secret command"}
JSON
  chmod 0644 "$BACKMUX_TEST_SYSTEM_STATE_DIR/public/$gid.json" || return 1
  # -s, --system, and the pre-command --system spelling all mean the same view.
  for form in "list -s" "list --system" "--system list"; do
    # shellcheck disable=SC2086
    "$BACKMUX_TEST_BIN" $form >"$TEST_ROOT/system-list.out" 2>&1 || { echo "form: $form" >&2; cat "$TEST_ROOT/system-list.out" >&2; return 1; }
    grep -Eq "^${gid:0:12}[[:space:]]+hidden[[:space:]]+Unknown[[:space:]]+hidden[[:space:]]+hidden[[:space:]].*global_only$" "$TEST_ROOT/system-list.out" || { echo "form: $form" >&2; cat "$TEST_ROOT/system-list.out" >&2; return 1; }
    ! grep -q "^$personal_id" "$TEST_ROOT/system-list.out" || { echo "form '$form' leaked a personal process" >&2; cat "$TEST_ROOT/system-list.out" >&2; return 1; }
    ! grep -q 'my_personal' "$TEST_ROOT/system-list.out" || { echo "form: $form" >&2; cat "$TEST_ROOT/system-list.out" >&2; return 1; }
  done
  "$BACKMUX_TEST_BIN" stop "$personal_id" >/dev/null 2>&1 || true
}

# ps shows running processes from accessible user and system stores: running processes from both scopes, the
# global ones redacted, no USER column; -a adds ended; non-Docker flags reject.
test_ps_is_docker_machine_wide_running_view() {
  local live_out live_id ended_out ended_id gid=c1cadafeed99 rc
  live_out=$("$BACKMUX_TEST_BIN" -d --name ps_live sleep 300 2>&1) || return 1
  live_id=$(printf '%s\n' "$live_out" | extract_id); [ -n "$live_id" ] || return 1
  ended_out=$("$BACKMUX_TEST_BIN" -dw --name ps_past /bin/sh -c 'exit 2' 2>&1) || return 1
  ended_id=$(printf '%s\n' "$ended_out" | extract_id); [ -n "$ended_id" ] || return 1
  record_ended_soon "$ended_id" || return 1
  mkdir -p "$BACKMUX_TEST_SYSTEM_STATE_DIR/public" || return 1
  chmod 755 "$BACKMUX_TEST_SYSTEM_STATE_DIR" "$BACKMUX_TEST_SYSTEM_STATE_DIR/public" || return 1
  cat > "$BACKMUX_TEST_SYSTEM_STATE_DIR/public/$gid.json" <<'JSON'
{"id":"c1cadafeed99","root_managed":true,"name":"ps_global","state_hint":"running","created_at":"2026-06-15T18:42:11Z","argv":["secret"],"cmdline_display":"secret command"}
JSON
  chmod 0644 "$BACKMUX_TEST_SYSTEM_STATE_DIR/public/$gid.json" || return 1
  # ps: Docker's header (no USER column), running personal + global, past hidden.
  "$BACKMUX_TEST_BIN" ps >"$TEST_ROOT/ps.out" 2>&1 || return 1
  grep -Eq "^BACKMUX ID[[:space:]]+TYPE[[:space:]]+COMMAND[[:space:]]+CREATED[[:space:]]+STATUS[[:space:]]+PORTS[[:space:]]+NAMES$" "$TEST_ROOT/ps.out" || { cat "$TEST_ROOT/ps.out" >&2; return 1; }
  grep -Eq "^$live_id[[:space:]].*Up .*ps_live$" "$TEST_ROOT/ps.out" || { cat "$TEST_ROOT/ps.out" >&2; return 1; }
  grep -Eq "^${gid:0:12}[[:space:]]+Unknown[[:space:]]+hidden[[:space:]].*ps_global$" "$TEST_ROOT/ps.out" || { cat "$TEST_ROOT/ps.out" >&2; return 1; }
  ! grep -q "^$ended_id" "$TEST_ROOT/ps.out" || { echo "ps default showed an ended process" >&2; cat "$TEST_ROOT/ps.out" >&2; return 1; }
  ! grep -q 'secret' "$TEST_ROOT/ps.out"
  # ps -a includes the ended personal process.
  "$BACKMUX_TEST_BIN" ps -a >"$TEST_ROOT/ps-a.out" 2>&1 || return 1
  grep -Eq "^$ended_id[[:space:]].*Exited \\(2\\)" "$TEST_ROOT/ps-a.out" || { cat "$TEST_ROOT/ps-a.out" >&2; return 1; }
  # ps speaks only Docker: -l and -s are rejected as unknown flags.
  local badflag
  for badflag in -l -s -u; do
    set +e; "$BACKMUX_TEST_BIN" ps "$badflag" >/dev/null 2>"$TEST_ROOT/ps-bad.err"; rc=$?; set -e
    [ "$rc" -eq 1 ] || { echo "ps $badflag: rc=$rc (want 1)" >&2; return 1; }
    grep -q "invalid option or operand '$badflag'" "$TEST_ROOT/ps-bad.err" || { cat "$TEST_ROOT/ps-bad.err" >&2; return 1; }
  done
  "$BACKMUX_TEST_BIN" stop "$live_id" >/dev/null 2>&1 || true
}

# `backmux purge -s` as a normal user re-execs through sudo (so sudo can prompt),
# passing exactly `<self> purge --system` (plus any state flags).
test_purge_system_reexecs_through_sudo() {
  make_fake_sudo || return 1
  export BACKMUX_FAKE_SUDO_RC=0
  # The re-exec replaces the process with (fake) sudo, which records its argv,
  # one entry per line: the self binary path, then purge, then --system.
  set +e
  "$BACKMUX_TEST_BIN" purge -s >/dev/null 2>&1
  set -e
  grep -qx 'purge' "$BACKMUX_FAKE_SUDO_ARGV" || { echo "sudo argv missing 'purge'" >&2; cat "$BACKMUX_FAKE_SUDO_ARGV" >&2; return 1; }
  grep -qx -- '--system' "$BACKMUX_FAKE_SUDO_ARGV" || { echo "sudo argv missing '--system'" >&2; cat "$BACKMUX_FAKE_SUDO_ARGV" >&2; return 1; }
  grep -q 'backmux' "$BACKMUX_FAKE_SUDO_ARGV" || { echo "sudo argv missing the self binary path" >&2; cat "$BACKMUX_FAKE_SUDO_ARGV" >&2; return 1; }
  ! grep -qx -- '--all' "$BACKMUX_FAKE_SUDO_ARGV" || { echo "sudo argv carried an unrequested --all" >&2; cat "$BACKMUX_FAKE_SUDO_ARGV" >&2; return 1; }
  # -a is forwarded as a state widener when requested.
  : > "$BACKMUX_FAKE_SUDO_ARGV"
  set +e
  "$BACKMUX_TEST_BIN" purge -s -a >/dev/null 2>&1
  set -e
  grep -qx -- '--all' "$BACKMUX_FAKE_SUDO_ARGV" || { echo "sudo argv missing forwarded '--all'" >&2; cat "$BACKMUX_FAKE_SUDO_ARGV" >&2; return 1; }
}

# As root, `list` is the global working view; `list -a` also walks every user's
# personal store and adds a USER column so ownership is clear.
test_root_list_all_labels_owner_and_walks_homes() {
  [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] || skip "root actor unavailable"
  local homes="$TEST_ROOT/homes" uid owner
  uid=$(id -u); owner=$(id -un)
  # A fabricated personal store under a test home root, holding one process owned by
  # the invoking user (so its USER resolves via /etc/passwd). The record shape
  # mirrors the minimal valid record, with a live-looking pgid so it is a row.
  mkdir -p "$homes/somebody/.local/state/backmux" || return 1
  cat > "$homes/somebody/.local/state/backmux/aa11bb22cc33.json" <<JSON
{"version":1,"id":"aa11bb22cc33","pid":2,"pgid":2,"sid":2,"start_unix_ns":0,"argv":["peer-cmd"],"cmdline_display":"peer-cmd","uid":$uid,"gid":$uid,"proc_starttime_ticks":0,"exe_dev":0,"exe_ino":0,"name":"peer_call"}
JSON
  chmod -R 755 "$homes" || return 1
  # A global process in the system store (root's own view).
  local out gid_call
  out=$(as_root env BACKMUX_TEST_HOME_ROOT="$homes" "$BACKMUX_TEST_REAL_BIN" -d --name global_root sleep 300 2>&1) || { printf '%s\n' "$out" >&2; return 1; }
  gid_call=$(printf '%s\n' "$out" | extract_id); [ -n "$gid_call" ] || { printf '%s\n' "$out" >&2; return 1; }
  # Plain root list: the global process only, no personal rows.
  as_root env BACKMUX_TEST_HOME_ROOT="$homes" "$BACKMUX_TEST_REAL_BIN" list all >"$TEST_ROOT/root-list.out" 2>&1 || return 1
  grep -Eq "^$gid_call[[:space:]].*global_root$" "$TEST_ROOT/root-list.out" || { cat "$TEST_ROOT/root-list.out" >&2; return 1; }
  ! grep -q 'peer_call' "$TEST_ROOT/root-list.out" || { echo "plain root list walked personal stores" >&2; cat "$TEST_ROOT/root-list.out" >&2; return 1; }
  # Root list -a: USER column (second, after PROCESS ID); the peer process attributed
  # to its record owner, the global process to its recorded invoking user. Under
  # sudo that is the invoking account; run directly as root it would be "root".
  # In both cases the label equals `id -un` in this harness, so assert that.
  as_root env BACKMUX_TEST_HOME_ROOT="$homes" "$BACKMUX_TEST_REAL_BIN" list all -a >"$TEST_ROOT/root-list-a.out" 2>&1 || return 1
  grep -Eq "^BACKMUX ID[[:space:]]+USER[[:space:]]+TYPE[[:space:]]+SHELL[[:space:]]+COMMAND[[:space:]]+PID[[:space:]]+PORTS[[:space:]]+SAVED[[:space:]]+STATE[[:space:]]+NAME$" "$TEST_ROOT/root-list-a.out" || { cat "$TEST_ROOT/root-list-a.out" >&2; return 1; }
  grep -Eq "^aa11bb22cc33[[:space:]]+$owner[[:space:]].*peer_call$" "$TEST_ROOT/root-list-a.out" || { cat "$TEST_ROOT/root-list-a.out" >&2; return 1; }
  grep -Eq "^$gid_call[[:space:]]+$owner[[:space:]].*global_root$" "$TEST_ROOT/root-list-a.out" || { cat "$TEST_ROOT/root-list-a.out" >&2; return 1; }
  as_root "$BACKMUX_TEST_REAL_BIN" stop "system:$gid_call" >/dev/null 2>&1 || true
}

test_user_local_wins_over_public_root_collision() {
  local out id pgid
  out=$("$BACKMUX_TEST_BIN" -d sleep 300 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  pgid=$(record_pgid "$id")
  [ -n "$id" ] && [ -n "$pgid" ] || return 1
  # A root-public entry that collides on the process's display prefix: the local
  # record must win so stop resolves it without a sudo re-exec.
  local pub_id="${id}0000000000000000000000000000000000000000000000000000"
  write_public_index_fixture "$pub_id" running 2026-06-15T18:42:11Z || return 1
  make_fake_sudo || return 1
  "$BACKMUX_TEST_BIN" stop "$id" >/dev/null || return 1
  [ ! -s "$BACKMUX_FAKE_SUDO_ARGV" ] || return 1
  pgid_terminated "$pgid" || return 1
  record_exists "$pub_id" "$BACKMUX_TEST_SYSTEM_STATE_DIR/public"
}

test_explicit_user_target() {
  local out id pgid
  out=$("$BACKMUX_TEST_BIN" -d sleep 300 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  pgid=$(record_pgid "$id")
  [ -n "$id" ] && [ -n "$pgid" ] || return 1
  "$BACKMUX_TEST_BIN" stop "user:$id" >/dev/null || return 1
  pgid_terminated "$pgid"
}


test_tail_ctrl_c_detaches_from_tail_and_keeps_run() {
  command -v setsid >/dev/null 2>&1 || skip "setsid not available"
  local out id pgid tail_pid rc
  out=$("$BACKMUX_TEST_BIN" -d bash -c 'while :; do echo tail-still-running; sleep 1; done' 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  pgid=$(record_pgid "$id")
  [ -n "$id" ] && [ -n "$pgid" ] || return 1
  setsid "$BACKMUX_TEST_BIN" tail "$id" >"$TEST_ROOT/tail.out" 2>"$TEST_ROOT/tail.err" &
  tail_pid=$!
  sleep 0.3
  kill -INT "-$tail_pid" 2>/dev/null || kill -INT "$tail_pid" 2>/dev/null || true
  set +e
  wait "$tail_pid"
  rc=$?
  set -e
  [ "$rc" -eq 0 ] || return 1
  kill -0 "-$pgid" 2>/dev/null || return 1
  "$BACKMUX_TEST_BIN" stop "$id" >/dev/null || return 1
  pgid_terminated "$pgid"
}


# A plain process launched in the foreground (here -w) is followed, and the keys
# mean what they mean everywhere you are on a process: Ctrl-C goes to the
# program; the prefix then q leaves it running and says how to follow it again.
# Driven from a -dt process, so the keys come from a real terminal.
test_foreground_keys_interrupt_or_detach() {
  "$BACKMUX_TEST_BIN" -dt --name kdrv -- "$BACKMUX_TEST_REAL_BIN" -w --name trapper -- sh -c 'trap "echo got-INT; exit 6" INT; echo armed; while :; do sleep 0.2; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait kdrv --match armed --timeout 8000 >/dev/null || { "$BACKMUX_TEST_BIN" peek kdrv >&2; return 1; }
  "$BACKMUX_TEST_BIN" send kdrv -k C-c || return 1
  "$BACKMUX_TEST_BIN" wait trapper --exit --timeout 5000 >/dev/null || return 1
  out_has '"exit_code": 6' "$BACKMUX_TEST_BIN" inspect trapper || { echo "Ctrl-C did not reach the program" >&2; "$BACKMUX_TEST_BIN" peek kdrv >&2; return 1; }
  "$BACKMUX_TEST_BIN" -dt --name kdrv2 -- "$BACKMUX_TEST_REAL_BIN" -w --name keeper -- sh -c 'echo keeper-up; while :; do sleep 0.3; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait kdrv2 --match keeper-up --timeout 8000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send kdrv2 -k C-Space -k ']' || return 1
  "$BACKMUX_TEST_BIN" wait kdrv2 --match 'keeper keeps running; follow it again: backmux --tail keeper' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek kdrv2 >&2; return 1; }
  out_has 'Running ' "$BACKMUX_TEST_BIN" list all keeper || { echo "detaching stopped the process" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end keeper kdrv kdrv2 >/dev/null 2>&1 || true
}

# Without a terminal, a SIGINT sent to backmux goes to the program, as
# docker run's sig-proxy does.
test_foreground_sigint_reaches_the_program() {
  command -v setsid >/dev/null 2>&1 || skip "setsid not available"
  local fg_pid rc
  setsid "$BACKMUX_TEST_BIN" -w --name proxied -- sh -c 'trap "exit 6" INT; while :; do sleep 0.2; done' </dev/null >/dev/null 2>&1 &
  fg_pid=$!
  "$BACKMUX_TEST_BIN" wait proxied --idle 300 --timeout 5000 >/dev/null 2>&1 || sleep 1
  sleep 0.5
  kill -INT "$fg_pid" 2>/dev/null || true
  set +e; wait "$fg_pid"; rc=$?; set -e
  [ "$rc" -eq 6 ] || { echo "SIGINT to backmux: rc=$rc (want the program's 6)" >&2; return 1; }
}

# A program launched with no session flags runs attached on a
# PTY. From a script (no terminal) it still runs on its PTY, its output
# arrives as a stream (no screen repaint), and backmux exits as it did.
test_bare_launch_runs_on_a_pty() {
  local out rc=0
  out=$("$BACKMUX_TEST_BIN" --name bare1 -- sh -c 'tty; echo bare-out; exit 4' </dev/null) || rc=$?
  [ "$rc" -eq 4 ] || { echo "bare launch: rc=$rc (want 4)" >&2; return 1; }
  printf '%s\n' "$out" | grep -q '^/dev/' || { echo "not on a PTY: [$out]" >&2; return 1; }
  printf '%s\n' "$out" | grep -q 'bare-out' || { echo "output lost: [$out]" >&2; return 1; }
  ! printf '%s' "$out" | grep -q "$(printf '\033')\[2J" || { echo "a script got a screen repaint" >&2; return 1; }
  out_has '"tty": true' "$BACKMUX_TEST_BIN" inspect bare1 || return 1
}

# An agent outside any managed process messages a process: it gets a name and an inbox;
# the process sees an ordinary header and replies with an ordinary msg, which
# --wait-reply, inbox --wait, and inbox read back. The receiving options are
# printed with the first message only.
test_operator_inbox_round_trip() {
  local out rc
  cat > "$TEST_ROOT/responder.sh" <<EOF
#!/bin/sh
echo responder-up
while IFS= read -r line; do
  who=\$(printf '%s' "\$line" | sed -n 's/^\[msg from \([a-z0-9_-]*\);.*/\1/p')
  [ -n "\$who" ] && "$BACKMUX_TEST_REAL_BIN" msg "\$who" "answer to: \${line#*] }" >/dev/null 2>&1
done
EOF
  chmod 755 "$TEST_ROOT/responder.sh"
  "$BACKMUX_TEST_BIN" -dt --name resp -- "$TEST_ROOT/responder.sh" >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" wait resp --match responder-up --timeout 8000 >/dev/null || { "$BACKMUX_TEST_BIN" peek resp >&2; return 1; }
  rc=0; out=$(BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" msg resp "what is 2+2" --wait-reply --timeout 10000 2>"$TEST_ROOT/op.err") || rc=$?
  [ "$rc" -eq 0 ] || { echo "--wait-reply: rc=$rc" >&2; cat "$TEST_ROOT/op.err" >&2; "$BACKMUX_TEST_BIN" peek resp >&2; return 1; }
  printf '%s\n' "$out" | grep -q 'from resp\] answer to: what is 2+2' || { echo "no reply: [$out]" >&2; return 1; }
  grep -q 'outside any managed process' "$TEST_ROOT/op.err" || { echo "the first message did not say how replies come" >&2; cat "$TEST_ROOT/op.err" >&2; return 1; }
  BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" msg resp "again" >/dev/null 2>"$TEST_ROOT/op2.err" || return 1
  if grep -q 'outside any managed process' "$TEST_ROOT/op2.err"; then echo "the note repeated" >&2; return 1; fi
  BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" inbox --wait --timeout 10000 > "$TEST_ROOT/op.wait" || { echo "inbox --wait found no reply" >&2; return 1; }
  grep -q 'answer to: again' "$TEST_ROOT/op.wait" || { cat "$TEST_ROOT/op.wait" >&2; return 1; }
  rc=0; BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" inbox --wait --timeout 300 >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 7 ] || { echo "inbox --wait with nothing unread: rc=$rc (want 7)" >&2; return 1; }
  out=$(BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" inbox) || return 1
  [ "$(printf '%s\n' "$out" | grep -c 'answer to:')" -eq 2 ] || { echo "inbox lists: [$out]" >&2; return 1; }
  rc=0; "$BACKMUX_TEST_BIN" inbox no_such_name >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 5 ] || { echo "inbox of an unknown name: rc=$rc (want 5)" >&2; return 1; }
  rc=0; BACKMUX_ID=x BACKMUX_NAME=resp "$BACKMUX_TEST_BIN" msg resp "x" --wait-reply >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 1 ] || { echo "--wait-reply inside a process: rc=$rc (want 1)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end resp >/dev/null 2>&1 || true
}

# The short monitor command and its original spelling share unread progress.
# A monitor prints queued replies, then new ones, until its deadline; a
# later inbox listing still shows the retained history.
test_operator_monitor_stream_and_seen() {
  local name mode monitor_pid rc i
  "$BACKMUX_TEST_BIN" -dt --name receiver -- sh -c 'echo ready; while IFS= read -r line; do :; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait receiver --match ready --timeout 5000 || return 1
  BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" msg receiver hello >/dev/null 2>"$TEST_ROOT/identity.err" || return 1
  name=$(sed -n 's/^backmux: sender \([^ ]*\) is outside.*/\1/p' "$TEST_ROOT/identity.err")
  [ -n "$name" ] || { cat "$TEST_ROOT/identity.err" >&2; return 1; }

  for mode in monitor legacy; do
    BACKMUX_ID=receiver BACKMUX_NAME=receiver "$BACKMUX_TEST_BIN" msg "$name" "$mode queued" >/dev/null || return 1
    if [ "$mode" = monitor ]; then
      BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" monitor --timeout 2000 >"$TEST_ROOT/monitor.out" 2>"$TEST_ROOT/monitor.err" &
    else
      BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" inbox "$name" --monitor --timeout=2000 >"$TEST_ROOT/monitor.out" 2>"$TEST_ROOT/monitor.err" &
    fi
    monitor_pid=$!
    for i in $(seq 1 40); do
      grep -q "$mode queued" "$TEST_ROOT/monitor.out" && break
      sleep 0.025
    done
    grep -q "$mode queued" "$TEST_ROOT/monitor.out" || { echo "$mode missed an unread reply" >&2; cat "$TEST_ROOT/monitor.err" >&2; kill "$monitor_pid" 2>/dev/null || true; return 1; }
    BACKMUX_ID=receiver BACKMUX_NAME=receiver "$BACKMUX_TEST_BIN" msg "$name" "$mode arriving" >/dev/null || return 1
    rc=0; wait "$monitor_pid" || rc=$?
    [ "$rc" -eq 7 ] || { echo "$mode timeout: rc=$rc (want 7)" >&2; return 1; }
    grep -q "$mode arriving" "$TEST_ROOT/monitor.out" || { cat "$TEST_ROOT/monitor.out" >&2; return 1; }
    [ "$(grep -c 'from receiver]' "$TEST_ROOT/monitor.out")" -eq 2 ] || { echo "$mode replayed a read reply" >&2; cat "$TEST_ROOT/monitor.out" >&2; return 1; }
    grep -q "monitoring $name ended" "$TEST_ROOT/monitor.err" || { cat "$TEST_ROOT/monitor.err" >&2; return 1; }
    rc=0; BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" inbox --wait --timeout 200 >/dev/null 2>&1 || rc=$?
    [ "$rc" -eq 7 ] || { echo "monitor did not advance the unread position" >&2; return 1; }
  done
  BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" inbox >"$TEST_ROOT/history.out" || return 1
  [ "$(grep -c 'from receiver]' "$TEST_ROOT/history.out")" -eq 4 ] || { cat "$TEST_ROOT/history.out" >&2; return 1; }
  rc=0; BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" monitor --wait >/dev/null 2>"$TEST_ROOT/invalid.err" || rc=$?
  [ "$rc" -eq 1 ] || { echo "monitor --wait: rc=$rc (want 1)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end receiver >/dev/null 2>&1 || return 1
}

# Parsing an inbox timeout must reject overflow, and a representable long
# wait must not wrap its deadline and time out before a delayed reply.
test_operator_inbox_timeout_bounds() {
  local verb value rc name timeout_ms max_timeout reply_pid monitor_pid i
  local args=()
  "$BACKMUX_TEST_BIN" -dt --name receiver -- sh -c 'echo ready; while IFS= read -r line; do :; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait receiver --match ready --timeout 5000 || return 1
  BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" msg receiver hello >/dev/null 2>"$TEST_ROOT/identity.err" || return 1
  name=$(sed -n 's/^backmux: sender \([^ ]*\) is outside.*/\1/p' "$TEST_ROOT/identity.err")
  [ -n "$name" ] || return 1
  for verb in inbox monitor msg; do
    case "$verb" in
      inbox) args=(inbox --wait) ;;
      monitor) args=(monitor) ;;
      msg) args=(msg receiver hello --wait-reply) ;;
    esac
    for value in '' -1 invalid 99999999999999999999999999999999; do
      rc=0; BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" "${args[@]}" --timeout "$value" >/dev/null 2>"$TEST_ROOT/timeout.err" || rc=$?
      [ "$rc" -eq 1 ] || { echo "$verb --timeout '$value': rc=$rc (want 1)" >&2; cat "$TEST_ROOT/timeout.err" >&2; return 1; }
      grep -q -- '--timeout takes milliseconds' "$TEST_ROOT/timeout.err" || { cat "$TEST_ROOT/timeout.err" >&2; return 1; }
    done
    rc=0; BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" "${args[@]}" --timeout= >/dev/null 2>&1 || rc=$?
    [ "$rc" -eq 1 ] || { echo "$verb --timeout=: rc=$rc (want 1)" >&2; return 1; }
    rc=0; BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" "${args[@]}" --timeout >/dev/null 2>&1 || rc=$?
    [ "$rc" -eq 1 ] || { echo "$verb --timeout without a value: rc=$rc (want 1)" >&2; return 1; }
  done
  max_timeout=$(python3 -c 'import ctypes; print((1 << (8 * ctypes.sizeof(ctypes.c_long) - 1)) - 1)') || return 1
  for timeout_ms in 0 "$max_timeout"; do
    for verb in inbox msg; do
      if [ "$verb" = inbox ]; then args=(inbox --wait); else args=(msg receiver hello --wait-reply); fi
      ( sleep 0.3; BACKMUX_ID=receiver BACKMUX_NAME=receiver "$BACKMUX_TEST_BIN" msg "$name" "$verb delayed $timeout_ms" >/dev/null ) &
      reply_pid=$!
      BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" "${args[@]}" --timeout="$timeout_ms" >"$TEST_ROOT/reply.out" 2>"$TEST_ROOT/reply.err" || { cat "$TEST_ROOT/reply.err" >&2; return 1; }
      wait "$reply_pid" || return 1
      grep -q "$verb delayed $timeout_ms" "$TEST_ROOT/reply.out" || { cat "$TEST_ROOT/reply.out" >&2; return 1; }
    done
    BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" monitor "$name" --timeout "$timeout_ms" >"$TEST_ROOT/long-monitor.out" 2>"$TEST_ROOT/long-monitor.err" &
    monitor_pid=$!
    sleep 0.3
    BACKMUX_ID=receiver BACKMUX_NAME=receiver "$BACKMUX_TEST_BIN" msg "$name" "monitor delayed $timeout_ms" >/dev/null || return 1
    for i in $(seq 1 40); do
      grep -q "monitor delayed $timeout_ms" "$TEST_ROOT/long-monitor.out" && break
      sleep 0.025
    done
    if ! grep -q "monitor delayed $timeout_ms" "$TEST_ROOT/long-monitor.out" || ! kill -0 "$monitor_pid" 2>/dev/null; then
      cat "$TEST_ROOT/long-monitor.out" "$TEST_ROOT/long-monitor.err" >&2
      kill "$monitor_pid" 2>/dev/null || true
      return 1
    fi
    kill "$monitor_pid" || return 1
    wait "$monitor_pid" 2>/dev/null || true
  done
  "$BACKMUX_TEST_BIN" end receiver >/dev/null 2>&1 || return 1
}

# A sender's address shares the process-name namespace: otherwise msg NAME can
# silently reach the inbox when the user intended the process with that name.
test_operator_inbox_names_do_not_shadow_calls() {
  local name next_name rc
  "$BACKMUX_TEST_BIN" -dt --name receiver -- sh -c 'echo ready; while IFS= read -r line; do :; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait receiver --match ready --timeout 5000 || return 1
  BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" msg receiver hello >/dev/null 2>"$TEST_ROOT/identity.err" || return 1
  name=$(sed -n 's/^backmux: sender \([^ ]*\) is outside.*/\1/p' "$TEST_ROOT/identity.err")
  [ -n "$name" ] || return 1
  rc=0; "$BACKMUX_TEST_BIN" -dt --name "$name" -- sleep 30 >/dev/null 2>"$TEST_ROOT/collision.err" || rc=$?
  [ "$rc" -eq 11 ] || { echo "launch over a live inbox: rc=$rc (want 11)" >&2; cat "$TEST_ROOT/collision.err" >&2; return 1; }
  rc=0; "$BACKMUX_TEST_BIN" rename receiver "$name" >/dev/null 2>"$TEST_ROOT/collision.err" || rc=$?
  [ "$rc" -eq 11 ] || { echo "rename over a live inbox: rc=$rc (want 11)" >&2; cat "$TEST_ROOT/collision.err" >&2; return 1; }
  out_has '"name": "receiver"' "$BACKMUX_TEST_BIN" inspect receiver || return 1

  # Age only this test's inbox fixture: its expired name can become a process,
  # and the next outside send must choose a different address.
  python3 - "$HOME/.local/state/backmux/inbox/$name.who" <<'PY' || return 1
import os, sys, time
old = time.time() - 7200
os.utime(sys.argv[1], (old, old))
PY
  "$BACKMUX_TEST_BIN" -dt --name "$name" -- sh -c 'echo ready; while IFS= read -r line; do echo "typed:$line"; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait "$name" --match ready --timeout 5000 || return 1
  BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" msg receiver again >/dev/null 2>"$TEST_ROOT/new-identity.err" || return 1
  next_name=$(sed -n 's/^backmux: sender \([^ ]*\) is outside.*/\1/p' "$TEST_ROOT/new-identity.err")
  [ -n "$next_name" ] && [ "$next_name" != "$name" ] || { cat "$TEST_ROOT/new-identity.err" >&2; return 1; }
  BACKMUX_ID=receiver BACKMUX_NAME=receiver "$BACKMUX_TEST_BIN" msg "$name" reaches-the-process >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait "$name" --match reaches-the-process --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" end receiver "$name" >/dev/null 2>&1 || return 1
}

# Simultaneous first sends from one harness must reuse one inbox, including
# when another launch holds the shared name lock while the sends begin.
test_operator_inbox_parallel_registration() {
  python3 - "$BACKMUX_TEST_BIN" "$HOME/.local/state/backmux/inbox" <<'PY' || return 1
from pathlib import Path
import fcntl
import os
import subprocess
import sys
import time

binary, inbox = sys.argv[1], Path(sys.argv[2])
env = dict(os.environ, BACKMUX_ID="", BACKMUX_NAME="")
for trial in range(2):
    name = "receiver" + str(trial)
    subprocess.run([binary, "-dt", "--name", name, "--", "sh", "-c",
                    "echo ready; while IFS= read -r line; do :; done"], check=True,
                   stdout=subprocess.DEVNULL, env=env)
    subprocess.run([binary, "wait", name, "--match", "ready", "--timeout", "5000"], check=True, env=env)
    for path in inbox.glob("*.who"):
        for suffix in (".who", ".msgs", ".seen"):
            sibling = path.with_suffix(suffix)
            if sibling.exists():
                sibling.unlink()
    lock = os.open(inbox.parent, os.O_RDONLY)
    fcntl.flock(lock, fcntl.LOCK_EX)
    try:
        workers = [subprocess.Popen([binary, "msg", name, "hello"], env=env,
                    stdout=subprocess.PIPE, stderr=subprocess.PIPE) for _ in range(12)]
        time.sleep(0.5)
    finally:
        os.close(lock)
    for worker in workers:
        out, err = worker.communicate(timeout=10)
        assert worker.returncode == 0, (worker.returncode, out, err)
    identities = [(p.name, p.read_text()) for p in inbox.glob("*.who")]
    assert len(identities) == 1, (trial, "one harness received multiple inbox names", identities)
    subprocess.run([binary, "end", name], check=True, stdout=subprocess.DEVNULL,
                   stderr=subprocess.DEVNULL, env=env)
PY
}

# A program placed with no verb and no session flags is a process: attached on
# a PTY, no chat (chat belongs to the person), and a message arrives as every
# message does, behind the header naming the sender and how to reply, then
# Enter. There is no setting that takes the header away.
test_bare_launch_is_a_call_with_headed_messages() {
  local rc
  "$BACKMUX_TEST_BIN" -dt --size 120 30 --name udrv -- "$BACKMUX_TEST_REAL_BIN" --name umode -- sh -c 'echo umode-ready; while IFS= read -r l; do echo "typed:$l"; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait udrv --match umode-ready --timeout 8000 >/dev/null || { "$BACKMUX_TEST_BIN" peek udrv >&2; return 1; }
  if "$BACKMUX_TEST_BIN" inspect umode | grep -q '"chat": true'; then echo "a process carries chat" >&2; return 1; fi
  out_has '"tty": true' "$BACKMUX_TEST_BIN" inspect umode || return 1
  BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" msg umode 'for the program' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait umode --regex 'typed:\[msg from [a-z0-9_-]+; reply: backmux msg [a-z0-9_-]+ "\.\.\."\] for the program' --timeout 5000 >/dev/null ||
    { echo "the message was not typed behind its header" >&2; "$BACKMUX_TEST_BIN" peek umode >&2; return 1; }
  rc=0; "$BACKMUX_TEST_BIN" set umode agent >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 1 ] || { echo "set agent is gone, yet exited $rc" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end umode udrv >/dev/null 2>&1 || true
}

# -i: the program's input is a pipe its broker holds, never your terminal.
# Piped input streams in and ends with EOF; the exit code comes back.
test_pipe_input_streams_and_ends() {
  local out rc=0
  out=$(printf 'b\na\nc\n' | "$BACKMUX_TEST_BIN" -i --name sorter -- sort) || rc=$?
  [ "$rc" -eq 0 ] || return 1
  [ "$(printf '%s' "$out" | tr '\n' ' ')" = "a b c" ] || { echo "sorted: [$out]" >&2; return 1; }
  out_has '"interactive": true' "$BACKMUX_TEST_BIN" inspect sorter || return 1
  if out_has '"tty": true' "$BACKMUX_TEST_BIN" inspect sorter; then echo "-i put the program on a PTY" >&2; return 1; fi
  rc=0
  printf 'x\n' | "$BACKMUX_TEST_BIN" -i -- sh -c 'read l; [ -t 0 ] && exit 9; exit 3' || rc=$?
  [ "$rc" -eq 3 ] || { echo "-i exit code: rc=$rc (want 3; 9 = stdin was a terminal)" >&2; return 1; }
}

# -i at a terminal: backmux edits each line (backspace works), the prefix then q
# detaches leaving it running, backmux attach reconnects input and output,
# Ctrl-D is end of input, and Ctrl-C reaches a program on pipes as SIGINT.
test_pipe_input_keys_detach_and_attach() {
  "$BACKMUX_TEST_BIN" -dt --name pdrv -- "$BACKMUX_TEST_REAL_BIN" -i --name piper -- sh -c 'echo pipe-ready; while IFS= read -r l; do echo "got:$l"; done; echo eof-seen' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait pdrv --match pipe-ready --timeout 8000 >/dev/null || { "$BACKMUX_TEST_BIN" peek pdrv >&2; return 1; }
  "$BACKMUX_TEST_BIN" send pdrv abc -k BSpace -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait pdrv --match 'got:ab' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek pdrv >&2; return 1; }
  "$BACKMUX_TEST_BIN" send pdrv -k C-Space -k ']' || return 1
  "$BACKMUX_TEST_BIN" wait pdrv --exit --timeout 5000 >/dev/null || { echo "the detach did not end the attach" >&2; "$BACKMUX_TEST_BIN" peek pdrv >&2; return 1; }
  if "$BACKMUX_TEST_BIN" peek pdrv | grep -q 'detached from'; then echo "a plain detach printed a note" >&2; return 1; fi
  out_has 'Running ' "$BACKMUX_TEST_BIN" list all piper || { echo "detaching stopped the process" >&2; return 1; }
  "$BACKMUX_TEST_BIN" -dt --name pdrv2 -- "$BACKMUX_TEST_REAL_BIN" attach piper >/dev/null || return 1
  sleep 0.5
  "$BACKMUX_TEST_BIN" send pdrv2 again -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait pdrv2 --match 'got:again' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek pdrv2 >&2; return 1; }
  "$BACKMUX_TEST_BIN" send pdrv2 -k C-d || return 1
  "$BACKMUX_TEST_BIN" wait piper --exit --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" logs piper | grep -q 'eof-seen' || { echo "Ctrl-D was not end of input" >&2; return 1; }
  "$BACKMUX_TEST_BIN" -dt --name pdrv3 -- "$BACKMUX_TEST_REAL_BIN" -i --name pint -- sh -c 'trap "exit 5" INT; echo int-armed; while :; do sleep 0.2; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait pdrv3 --match int-armed --timeout 8000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pdrv3 -k C-c || return 1
  "$BACKMUX_TEST_BIN" wait pint --exit --timeout 5000 >/dev/null || return 1
  out_has '"exit_code": 5' "$BACKMUX_TEST_BIN" inspect pint || { echo "Ctrl-C did not reach the program on pipes" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end pdrv pdrv2 pdrv3 >/dev/null 2>&1 || true
}

# -di: in the background with input open; backmux attach types into it later.
test_pipe_input_detached_then_attached() {
  "$BACKMUX_TEST_BIN" -di --name later -- sh -c 'echo later-ready; while IFS= read -r l; do echo "got:$l"; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --name ldrv -- "$BACKMUX_TEST_REAL_BIN" attach later >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait ldrv --match later-ready --timeout 8000 >/dev/null || { "$BACKMUX_TEST_BIN" peek ldrv >&2; return 1; }
  "$BACKMUX_TEST_BIN" send ldrv typed-later -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait ldrv --match 'got:typed-later' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek ldrv >&2; return 1; }
  "$BACKMUX_TEST_BIN" end later ldrv >/dev/null 2>&1 || true
}


# -i never lets a program that does not read its input lock up its broker:
# output keeps flowing (a program that prints more than it reads), and peek
# answers while the program ignores a large piped input.
test_pipe_input_never_blocks_the_broker() {
  local n
  # (the feeder may die of SIGPIPE once the program has read all it will: not ours to judge)
  n=$(set +o pipefail; seq 1 20000 | "$BACKMUX_TEST_BIN" -i --name amp -- sh -c 'while read l; do echo $l $l $l $l $l $l $l $l; done' | wc -l)
  [ "$n" -eq 20000 ] || { echo "amplifier: $n of 20000 lines" >&2; return 1; }
  ( head -c 300000 /dev/zero | tr '\0' x | fold -w100 | "$BACKMUX_TEST_BIN" -i --name deaf -- sh -c 'echo deaf-up; sleep 3' >/dev/null 2>&1 ) &
  local i
  for i in $(seq 1 50); do "$BACKMUX_TEST_BIN" inspect deaf >/dev/null 2>&1 && break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" wait deaf --match deaf-up --timeout 5000 >/dev/null || return 1
  out_has 'deaf-up' "$BACKMUX_TEST_BIN" peek deaf || { echo "peek did not answer while the program ignored its input" >&2; return 1; }
  wait
}

# -i: a program that stops reading (or closes stdin) early still reports its
# own exit code, and its output after that still arrives.
test_pipe_input_early_close_keeps_exit_code() {
  local rc=0
  # backmux's own status (PIPESTATUS[1]): the feeder dies of SIGPIPE once the
  # program has stopped reading, which is the point of the test.
  set +e
  seq 1 200000 | "$BACKMUX_TEST_BIN" -i -- head -2 >/dev/null; rc=${PIPESTATUS[1]}
  set -e
  [ "$rc" -eq 0 ] || { echo "head -2: rc=$rc" >&2; return 1; }
  set +e
  yes | "$BACKMUX_TEST_BIN" -i -- sh -c 'head -2 >/dev/null; exit 9'; rc=${PIPESTATUS[1]}
  set -e
  [ "$rc" -eq 9 ] || { echo "exit 9: rc=$rc" >&2; return 1; }
  rc=0
  local out
  out=$( (sleep 0.5; echo a; sleep 0.5; echo b) | "$BACKMUX_TEST_BIN" -i -- sh -c 'exec 0<&-; echo closed; sleep 1.5; echo still; exit 6') || rc=$?
  [ "$rc" -eq 6 ] || { echo "closed stdin: rc=$rc" >&2; return 1; }
  printf '%s\n' "$out" | grep -q still || { echo "output after closing stdin was lost: [$out]" >&2; return 1; }
}

# msg and send --enter complete a line for a program on pipes (a PTY turns
# Enter's carriage return into a newline; a pipe needs the newline itself).
test_pipe_input_enter_is_a_newline() {
  "$BACKMUX_TEST_BIN" -di --name liner -- sh -c 'while IFS= read -r l; do echo "got:[$l]"; done' >/dev/null || return 1
  BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" msg liner 'hello agent' || return 1
  "$BACKMUX_TEST_BIN" send liner sent-text --enter || return 1
  "$BACKMUX_TEST_BIN" wait liner --match 'got:[sent-text]' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek liner >&2; return 1; }
  # The screen shows a line before the log reader can: look again for up to 5 s.
  local i; for i in $(seq 1 50); do "$BACKMUX_TEST_BIN" logs liner | grep -q 'hello agent\]' && break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" logs liner | grep -q 'hello agent\]' || { echo "msg did not end its line" >&2; "$BACKMUX_TEST_BIN" logs liner >&2; return 1; }
  "$BACKMUX_TEST_BIN" end liner >/dev/null 2>&1 || true
}

# Started with stdin closed, backmux never reads its own console as input;
# from a script, end of input reaches a PTY program (it finishes).
test_closed_or_empty_stdin_ends_input() {
  local out rc=0
  out=$("$BACKMUX_TEST_BIN" --name noin -- sh -c 'echo line1; read x; echo "read:[$x]"' <&- | tr -d '\r') || rc=$?
  [ "$rc" -eq 0 ] || { echo "stdin closed: rc=$rc" >&2; return 1; }
  [ "$(printf '%s\n' "$out" | grep -c line1)" -eq 1 ] || { echo "output came back as input: [$out]" >&2; return 1; }
  printf '%s\n' "$out" | grep -q 'read:\[\]' || { echo "the program saw no end of input: [$out]" >&2; return 1; }
  rc=0; "$BACKMUX_TEST_BIN" -i -- sh -c 'cat >/dev/null; exit 4' <&- || rc=$?
  [ "$rc" -eq 4 ] || { echo "-i stdin closed: rc=$rc" >&2; return 1; }
  rc=0; "$BACKMUX_TEST_BIN" cat </dev/null >/dev/null || rc=$?
  [ "$rc" -eq 0 ] || { echo "backmux cat </dev/null: rc=$rc" >&2; return 1; }
}

# A SIGINT sent to an attached client goes to the program (as docker run's
# sig-proxy does), for a PTY process and a process on pipes.
test_sigint_to_attached_client_reaches_program() {
  local m p rc
  for m in -t -i; do
    rc=0
    "$BACKMUX_TEST_BIN" $m --name "sig${m#-}" -- sh -c 'trap "exit 5" INT; echo armed; while :; do sleep 0.2; done' </dev/null >/dev/null 2>&1 &
    p=$!
    "$BACKMUX_TEST_BIN" wait "sig${m#-}" --match armed --timeout 5000 >/dev/null 2>&1 || sleep 1
    kill -INT "$p"
    wait "$p" || rc=$?
    [ "$rc" -eq 5 ] || { echo "$m: SIGINT to the client: rc=$rc (want 5)" >&2; return 1; }
  done
}

# A program that exits but leaves a background child behind has ended, with
# its own exit code - the recorded exit, not the live process group, decides.
test_exit_stamp_beats_a_leftover_child() {
  local rc=0
  "$BACKMUX_TEST_BIN" -i -- sh -c 'sleep 3 & echo hi; exit 2' </dev/null >/dev/null || rc=$?
  [ "$rc" -eq 2 ] || { echo "-i with a background child: rc=$rc (want 2)" >&2; return 1; }
}


# Run a command, sending it SIGTERM after N seconds if it is still going:
# macOS has no timeout(1). Its stdin is passed on (a background job's would
# be /dev/null). Returns the command's status.
term_after() {
  local secs=$1 pid killer rc=0
  shift
  "$@" <&0 &
  pid=$!
  ( sleep "$secs"; kill -TERM "$pid" 2>/dev/null ) &
  killer=$!
  wait "$pid" || rc=$?
  kill "$killer" 2>/dev/null || true
  wait "$killer" 2>/dev/null || true
  return "$rc"
}

test_fast_redial_prints_its_own_run() {
  local i out rc log start
  "$BACKMUX_TEST_BIN" --name quick -- echo first </dev/null >/dev/null || return 1
  log=$("$BACKMUX_TEST_BIN" inspect -f '{{.log_path}}' quick) || return 1
  for i in 1 2 3 4; do
    start=$(wc -c <"$log") || return 1
    printf 'unpublished capture' >>"$log" || return 1
    rc=0
    out=$("$BACKMUX_TEST_BIN" quick </dev/null 2>&1 | tr -d '\r') || rc=$?
    [ "$rc" -eq 0 ] || { echo "redial $i: rc=$rc out=[$out]" >&2; return 1; }
    [ "$out" = "first" ] || { echo "redial $i printed [$out]" >&2; return 1; }
  done
  out_has "\"log_start\": $((start))," "$BACKMUX_TEST_BIN" inspect quick || return 1
  [ "$("$BACKMUX_TEST_BIN" logs quick | tr -d '\r')" = "$(printf 'first\n%.0s' 1 2 3 4 5)" ]
}

# `backmux foo | head`: backmux ends as a writer to a closed pipe does (141)
# and says the process keeps running.
test_closed_reader_ends_with_141() {
  local st
  set +e +o pipefail
  "$BACKMUX_TEST_BIN" --name gush -- seq 1 1000000 </dev/null 2>"$TEST_ROOT/gush.err" | head -2 >/dev/null
  st=${PIPESTATUS[0]}
  set -e -o pipefail
  [ "$st" -eq 141 ] || { echo "rc=$st (want 141)" >&2; cat "$TEST_ROOT/gush.err" >&2; return 1; }
  grep -q 'gush keeps running' "$TEST_ROOT/gush.err" || { cat "$TEST_ROOT/gush.err" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end gush >/dev/null 2>&1 || true
}

# A SIGTERM to a launch (timeout 2 backmux foo) is passed on to its program,
# which is not left behind.
test_sigterm_to_a_launch_reaches_program() {
  set +e
  term_after 2 "$BACKMUX_TEST_BIN" --name termed -- sh -c 'trap "exit 7" TERM; while :; do sleep 0.2; done' </dev/null >/dev/null 2>&1
  set -e
  "$BACKMUX_TEST_BIN" wait termed --exit --timeout 5000 >/dev/null 2>&1 || true
  out_has 'Exited (7)' "$BACKMUX_TEST_BIN" list all -a termed || { echo "the program did not get the SIGTERM" >&2; "$BACKMUX_TEST_BIN" list all -a >&2; return 1; }
}

# A piped attach to a -di process does not end its input: the next attach can
# feed it again.
test_piped_attach_keeps_di_input_open() {
  "$BACKMUX_TEST_BIN" -di --name feed -- sh -c 'while IFS= read -r l; do echo "got:$l"; done; echo EOF-seen' >/dev/null || return 1
  set +e
  printf 'one\n' | term_after 2 "$BACKMUX_TEST_BIN" attach feed >/dev/null 2>&1
  printf 'two\n' | term_after 2 "$BACKMUX_TEST_BIN" attach feed >/dev/null 2>&1
  set -e
  "$BACKMUX_TEST_BIN" wait feed --match 'got:two' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" logs feed >&2; return 1; }
  if "$BACKMUX_TEST_BIN" logs feed | grep -q EOF-seen; then echo "an attach ended the process's input" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" end feed >/dev/null 2>&1 || true
}

# wait --match finds text that wrapped at the right edge.
test_wait_match_spans_a_soft_wrap() {
  "$BACKMUX_TEST_BIN" -dt --name narrow --size 20 5 -- sh -c 'printf "0123456789abcdefNEEDLEword\n"; sleep 30' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait narrow --match NEEDLEword --timeout 3000 >/dev/null || { "$BACKMUX_TEST_BIN" peek narrow >&2; return 1; }
  "$BACKMUX_TEST_BIN" end narrow >/dev/null 2>&1 || true
}


# `backmux -w cmd | head`: quiet 141, as `logs | head` is, with a note
# that the process keeps running.
test_follow_closed_reader_ends_with_141() {
  local st
  set +e +o pipefail
  "$BACKMUX_TEST_BIN" -w --name wgush -- seq 1 1000000 </dev/null 2>"$TEST_ROOT/wgush.err" | head -1 >/dev/null
  st=${PIPESTATUS[0]}
  set -e -o pipefail
  [ "$st" -eq 141 ] || { echo "rc=$st (want 141)" >&2; cat "$TEST_ROOT/wgush.err" >&2; return 1; }
  if grep -q 'failed while tailing' "$TEST_ROOT/wgush.err"; then cat "$TEST_ROOT/wgush.err" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" end wgush >/dev/null 2>&1 || true
}

# A foreground redial shows its own run, not every earlier run's output.
test_foreground_redial_shows_its_run_only() {
  local n
  "$BACKMUX_TEST_BIN" -w --name thrice -- seq 1 3 </dev/null >/dev/null || return 1
  n=$("$BACKMUX_TEST_BIN" thrice </dev/null | wc -l | tr -d ' ')
  [ "$n" -eq 3 ] || { echo "redial printed $n lines (want 3)" >&2; return 1; }
  n=$("$BACKMUX_TEST_BIN" thrice </dev/null | wc -l | tr -d ' ')
  [ "$n" -eq 3 ] || { echo "second redial printed $n lines (want 3)" >&2; return 1; }
}

# With no terminal on the client's side, the screen answers the program's
# terminal queries: a program waiting for its cursor position gets it.
test_stream_client_gets_query_replies() {
  local out
  out=$("$BACKMUX_TEST_BIN" --name dsr -- sh -c 'sleep 0.5; stty -icanon -echo min 0 time 30; printf "\033[6n"; dd bs=1 count=6 2>/dev/null | od -c' </dev/null 2>&1 | tr -d '\r')
  printf '%s' "$out" | grep -q '033   \[   1   ;   1' || { echo "no reply to the query: [$out]" >&2; return 1; }
}

# Purges at once each report only what they removed.
test_concurrent_purges_count_once() {
  local i total
  for i in $(seq 1 12); do
    "$BACKMUX_TEST_BIN" -d --name "pc$i" true >/dev/null && "$BACKMUX_TEST_BIN" manager unprotect "pc$i" session || return 1
  done
  "$BACKMUX_TEST_BIN" wait pc12 --exit --timeout 5000 >/dev/null 2>&1 || sleep 1
  sleep 0.5
  for i in 1 2 3 4; do "$BACKMUX_TEST_BIN" purge >"$TEST_ROOT/purge$i.out" 2>&1 & done
  wait
  # each says how many it cleaned up, in one line; together, every one once
  total=$(cat "$TEST_ROOT"/purge[1-4].out | sed -n 's/^Removed \([0-9]*\) ended, unsaved process.*/\1/p' | awk '{s+=$1} END {print s+0}')
  [ "$total" -eq 12 ] || { echo "purges reported $total removals of 12" >&2; cat "$TEST_ROOT"/purge[1-4].out >&2; return 1; }
}


# An id prefix that matches several processes lists them and exits 6, for
# every verb - not "no process matches" (5), which would be false.
test_ambiguous_id_prefix_lists_and_exits_6() {
  local i c v rc
  for i in $(seq 1 20); do "$BACKMUX_TEST_BIN" -d true >/dev/null; done
  c=$(ls "$HOME/.local/state/backmux/"*.json | xargs -n1 basename | cut -c1 | sort | uniq -d | head -1)
  [ -n "$c" ] || { skip "no two ids share a first digit"; return; }
  for v in inspect logs end peek wait save delete; do
    rc=0; "$BACKMUX_TEST_BIN" "$v" "$c" >/dev/null 2>"$TEST_ROOT/amb.err" || rc=$?
    [ "$rc" -eq 6 ] || { echo "$v $c: rc=$rc (want 6)" >&2; cat "$TEST_ROOT/amb.err" >&2; return 1; }
    grep -q "more than one process matches '$c'" "$TEST_ROOT/amb.err" || { cat "$TEST_ROOT/amb.err" >&2; return 1; }
  done
  rc=0; "$BACKMUX_TEST_BIN" "$c" </dev/null >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 6 ] || { echo "redial $c: rc=$rc (want 6)" >&2; return 1; }
}

# The start of a name is a target when one process fits; several are listed.
test_name_prefix_targets() {
  local rc
  "$BACKMUX_TEST_BIN" -d --name helper -- sh -c 'echo from-helper' >/dev/null
  "$BACKMUX_TEST_BIN" -d --name helium -- sh -c 'echo from-helium' >/dev/null
  "$BACKMUX_TEST_BIN" wait helper --exit --timeout 5000 >/dev/null 2>&1 || sleep 1
  out_has 'from-helper' "$BACKMUX_TEST_BIN" logs helpe || return 1
  rc=0; "$BACKMUX_TEST_BIN" logs hel >/dev/null 2>"$TEST_ROOT/np.err" || rc=$?
  [ "$rc" -eq 6 ] || { echo "logs hel: rc=$rc (want 6)" >&2; return 1; }
  grep -q helium "$TEST_ROOT/np.err" && grep -q helper "$TEST_ROOT/np.err" || { cat "$TEST_ROOT/np.err" >&2; return 1; }
}

# A top-level word that is no verb, process, or program may be the start of
# one verb or process name; a program on PATH still wins; several fits list.
test_shortened_top_level_words() {
  local rc bin
  "$BACKMUX_TEST_BIN" --name quokka -- sh -c 'echo quokka-ran' </dev/null >/dev/null
  out_has 'BACKMUX ID' "$BACKMUX_TEST_BIN" li || { echo "li is not list" >&2; return 1; }
  out_has 'quokka-ran' "$BACKMUX_TEST_BIN" lo quokka || { echo "lo is not logs" >&2; return 1; }
  rc=0; "$BACKMUX_TEST_BIN" p >/dev/null 2>"$TEST_ROOT/sh.err" || rc=$?
  [ "$rc" -eq 6 ] || { echo "p: rc=$rc (want 6)" >&2; return 1; }
  grep -q 'peek' "$TEST_ROOT/sh.err" && grep -q 'purge' "$TEST_ROOT/sh.err" || { cat "$TEST_ROOT/sh.err" >&2; return 1; }
  # she is backmux shell (it printed the help: shell was checked before the
  # word was expanded); without a terminal, the shell's own refusal
  rc=0; "$BACKMUX_TEST_BIN" she </dev/null >"$TEST_ROOT/she.out" 2>&1 || rc=$?
  grep -q 'backmux shell requires interactive terminal input and output' "$TEST_ROOT/she.out" || { echo "she is not shell (rc=$rc)" >&2; head -3 "$TEST_ROOT/she.out" >&2; return 1; }
  # the start of a process's name redials it
  out_has 'quokka-ran' "$BACKMUX_TEST_BIN" quok </dev/null || { echo "quok did not redial quokka" >&2; return 1; }
  # a program on PATH beats the start of a verb
  bin="$TEST_ROOT/pathbin"; mkdir -p "$bin"
  printf '#!/bin/sh\necho i-am-li\n' > "$bin/li"; chmod +x "$bin/li"
  out_has 'i-am-li' env PATH="$bin:$PATH" "$BACKMUX_TEST_BIN" li </dev/null || { echo "li on PATH did not run" >&2; return 1; }
}

# Redialing a running process goes back to it: a console process is attached, a
# plain one has its log followed; -d prints its id. Nothing starts twice.
test_redial_running_call_goes_back_to_it() {
  local id out
  "$BACKMUX_TEST_BIN" -dt --name upcon -- sh -c 'echo con-up; sleep 30' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait upcon --match con-up --timeout 5000 >/dev/null || return 1
  out=$(term_after 3 "$BACKMUX_TEST_BIN" upcon </dev/null 2>&1 | tr -d '\r') || true
  printf '%s' "$out" | grep -q con-up || { echo "redial of a running console process did not attach: [$out]" >&2; return 1; }
  "$BACKMUX_TEST_BIN" -d --name uplog -- sh -c 'echo log-up; sleep 1; echo log-done' >/dev/null || return 1
  out=$("$BACKMUX_TEST_BIN" uplog </dev/null 2>&1) || true
  printf '%s' "$out" | grep -q log-done || { echo "redial of a running process did not follow its log: [$out]" >&2; return 1; }
  # (following starts at the log's end, as tail -f does; the log shows runs)
  [ "$("$BACKMUX_TEST_BIN" logs uplog | grep -c log-up)" -eq 1 ] || { echo "it ran twice" >&2; "$BACKMUX_TEST_BIN" logs uplog >&2; return 1; }
  id=$("$BACKMUX_TEST_BIN" -d upcon 2>/dev/null) || { echo "-d of a running process failed" >&2; return 1; }
  [ "${#id}" -eq 12 ] || { echo "-d printed [$id]" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end upcon >/dev/null 2>&1 || true
}


# A command that cannot start exits as a shell's would, and leaves nothing.
test_cannot_start_exits_127_and_126() {
  local rc
  rc=0; "$BACKMUX_TEST_BIN" -d no-such-command-xyz >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 127 ] || { echo "not found: rc=$rc (want 127)" >&2; return 1; }
  rc=0; "$BACKMUX_TEST_BIN" no-such-command-xyz </dev/null >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 127 ] || { echo "foreground not found: rc=$rc (want 127)" >&2; return 1; }
  printf 'echo hi\n' > "$TEST_ROOT/not-exec"; chmod 644 "$TEST_ROOT/not-exec"
  rc=0; "$BACKMUX_TEST_BIN" -d "$TEST_ROOT/not-exec" >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 126 ] || { echo "not executable: rc=$rc (want 126)" >&2; return 1; }
  if "$BACKMUX_TEST_BIN" list all -a | grep -q 'no-such-command\|not-exec'; then echo "a failed start left a record" >&2; return 1; fi
}

# The same file is "permission denied" (126) by bare name on PATH as by its
# path, and under --restart, -d too: the first worker's exec is the launch.
test_cannot_start_126_by_path_and_restart() {
  local rc out
  mkdir -p "$TEST_ROOT/pbin"
  printf 'echo hi\n' > "$TEST_ROOT/pbin/not-exec-xyz"; chmod 644 "$TEST_ROOT/pbin/not-exec-xyz"
  rc=0; PATH="$TEST_ROOT/pbin:$PATH" "$BACKMUX_TEST_BIN" -d not-exec-xyz >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 126 ] || { echo "PATH, not executable: rc=$rc (want 126)" >&2; return 1; }
  rc=0; "$BACKMUX_TEST_BIN" --restart on-failure:0 "$TEST_ROOT/pbin/not-exec-xyz" </dev/null >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 126 ] || { echo "--restart foreground: rc=$rc (want 126)" >&2; return 1; }
  rc=0; out=$("$BACKMUX_TEST_BIN" -d --restart on-failure:0 "$TEST_ROOT/pbin/not-exec-xyz" 2>/dev/null) || rc=$?
  [ "$rc" -eq 126 ] && [ -z "$out" ] || { echo "--restart -d: rc=$rc out=[$out] (want 126, no id)" >&2; return 1; }
  rc=0; "$BACKMUX_TEST_BIN" -d --restart always no-such-command-xyz >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 127 ] || { echo "--restart, not found: rc=$rc (want 127)" >&2; return 1; }
  # A PATH directory this user cannot enter says EACCES for any name; a name
  # in none of PATH is still not found (the root lane's PATH has /home/runner).
  mkdir -p "$TEST_ROOT/locked"; chmod 000 "$TEST_ROOT/locked"
  rc=0; PATH="$TEST_ROOT/locked:$PATH" "$BACKMUX_TEST_BIN" -d no-such-command-xyz >/dev/null 2>&1 || rc=$?
  chmod 700 "$TEST_ROOT/locked"
  [ "$rc" -eq 127 ] || { echo "behind a locked PATH dir, not found: rc=$rc (want 127)" >&2; return 1; }
  if "$BACKMUX_TEST_BIN" list all -a | grep -q 'not-exec\|no-such-command'; then echo "a failed start left a record" >&2; return 1; fi
}

# Until backmux reports the named process ended (its observed state).
name_ended_soon() {
  local i
  for i in $(seq 1 100); do
    out_has '^  "state": "exited"' "$BACKMUX_TEST_BIN" inspect "$1" && return 0
    sleep 0.05
  done
  echo "the process $1 did not end" >&2
  return 1
}

# What the person set on a process (save, name) is the process's: a redial keeps it,
# so a plain purge still leaves a saved process alone.
test_redial_keeps_saved_and_name() {
  "$BACKMUX_TEST_BIN" -d --name keepme -- sh -c 'exit 0' >/dev/null || return 1
  name_ended_soon keepme || return 1
  "$BACKMUX_TEST_BIN" save keepme 2>/dev/null || return 1
  "$BACKMUX_TEST_BIN" -d keepme >/dev/null || return 1
  name_ended_soon keepme || return 1
  out_has '"saved": true' "$BACKMUX_TEST_BIN" inspect keepme || { echo "redial dropped saved" >&2; "$BACKMUX_TEST_BIN" inspect keepme >&2; return 1; }
  "$BACKMUX_TEST_BIN" purge >/dev/null 2>&1 || true
  out_has keepme "$BACKMUX_TEST_BIN" list all -a || { echo "plain purge removed a saved, redialed process" >&2; return 1; }
}

# A burst of redials of one ended process starts it once: the rest find it
# running (6), and ending it leaves nothing running.
test_concurrent_redials_start_once() {
  local i starts rc launched
  "$BACKMUX_TEST_BIN" -d --name burst -- sh -c 'echo x >> "$0"; sleep 30' "$TEST_ROOT/starts" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" end burst >/dev/null 2>&1 || return 1
  name_ended_soon burst || return 1
  # The root lane runs this body as root and the processes as a test user: the
  # count file must stay writable by the program.
  : > "$TEST_ROOT/starts"; chmod 666 "$TEST_ROOT/starts"
  # A loser that sees the process running before it takes the claim reports it
  # the -d way (the id, "already running", exit 0); one that loses the claim
  # itself exits 6. Either way it says "already running"; one launch does not.
  for i in $(seq 1 16); do
    ( rc=0; "$BACKMUX_TEST_BIN" -d burst >/dev/null 2>"$TEST_ROOT/burst.$i.err" || rc=$?; echo "$rc" > "$TEST_ROOT/burst.$i" ) &
  done
  wait
  sleep 0.5
  starts=$(wc -l < "$TEST_ROOT/starts")
  [ "$starts" -eq 1 ] || { echo "16 redials started $starts programs" >&2; cat "$TEST_ROOT"/burst.? "$TEST_ROOT"/burst.?? >&2; return 1; }
  launched=0
  for i in $(seq 1 16); do
    rc=$(cat "$TEST_ROOT/burst.$i")
    case "$rc" in 0|6) ;; *) echo "redial $i exited $rc" >&2; cat "$TEST_ROOT/burst.$i.err" >&2; return 1 ;; esac
    grep -q 'already running' "$TEST_ROOT/burst.$i.err" && continue
    [ "$rc" -eq 0 ] || { echo "redial $i exited $rc without saying why" >&2; cat "$TEST_ROOT/burst.$i.err" >&2; return 1; }
    launched=$((launched + 1))
  done
  [ "$launched" -eq 1 ] || { echo "want one launching redial, got $launched" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end burst >/dev/null || return 1
  name_ended_soon burst || return 1
  if ls -a "$HOME/.local/state/backmux/" | grep -q '\.reserve$'; then echo "a redial claim was left behind" >&2; return 1; fi
}

# While a redial is launching a process (it holds the process's claim), purge
# and delete leave the process alone; a dead launcher's unheld claim goes with
# the record.
test_purge_stands_back_from_a_redial() {
  local id store rc
  command -v flock >/dev/null 2>&1 || skip "no flock(1) to hold a redial's claim"
  store="$HOME/.local/state/backmux"
  id=$("$BACKMUX_TEST_BIN" -d --name inflight -- sh -c 'exit 0') || return 1
  name_ended_soon inflight && "$BACKMUX_TEST_BIN" manager unprotect inflight session || return 1
  flock "$store/.$id.reserve" sleep 3 &
  sleep 0.3
  "$BACKMUX_TEST_BIN" purge >/dev/null 2>&1 || true
  out_has inflight "$BACKMUX_TEST_BIN" list all -a || { echo "a sweep purged a process mid-redial" >&2; return 1; }
  rc=0; "$BACKMUX_TEST_BIN" delete inflight >/dev/null 2>"$TEST_ROOT/inflight.err" || rc=$?
  [ "$rc" -eq 2 ] || { echo "delete mid-redial: rc=$rc (want 2)" >&2; cat "$TEST_ROOT/inflight.err" >&2; return 1; }
  grep -q 'being redialed' "$TEST_ROOT/inflight.err" || { cat "$TEST_ROOT/inflight.err" >&2; return 1; }
  wait
  # the claim is no longer held: litter, removed with the record
  [ -e "$store/.$id.reserve" ] || : > "$store/.$id.reserve"
  "$BACKMUX_TEST_BIN" delete inflight 2>/dev/null || return 1
  [ ! -e "$store/.$id.reserve" ] || { echo "delete left the dead claim behind" >&2; return 1; }
}

# end/stop/kill on a known process that has already ended: nothing to do, which
# is success (help scripting: "known name with nothing to do"), and it says so.
test_end_on_ended_call_is_success() {
  local rc
  "$BACKMUX_TEST_BIN" -d --name done1 -- true >/dev/null || return 1
  name_ended_soon done1 || return 1
  "$BACKMUX_TEST_BIN" end done1 2>"$TEST_ROOT/ended.err" || return 1
  grep -q 'done1 already exited' "$TEST_ROOT/ended.err" || return 1
  [ "$("$BACKMUX_TEST_BIN" stop done1)" = done1 ] || return 1
  rc=0; "$BACKMUX_TEST_BIN" kill done1 >"$TEST_ROOT/kill.out" 2>"$TEST_ROOT/ended.err" || rc=$?
  [ "$rc" -ne 0 ] && [ ! -s "$TEST_ROOT/kill.out" ] && grep -q 'not running' "$TEST_ROOT/ended.err" || return 1
  rc=0; "$BACKMUX_TEST_BIN" end no-such-process-xyz >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 5 ] || { echo "end of an unknown name: rc=$rc (want 5)" >&2; return 1; }
}

# send --wait says the input was sent when the program then ends or never goes
# quiet, so a failed step is not read as undelivered keys.
test_send_wait_says_input_was_sent() {
  local rc
  "$BACKMUX_TEST_BIN" -dt --name sq -- sh -c 'echo sq-ready; read x' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait sq --match sq-ready --timeout 5000 >/dev/null || return 1
  rc=0; "$BACKMUX_TEST_BIN" send sq -k Enter --wait 300 2>"$TEST_ROOT/sq.err" || rc=$?
  [ "$rc" -eq 8 ] || { echo "send --wait into an ending program: rc=$rc (want 8)" >&2; cat "$TEST_ROOT/sq.err" >&2; return 1; }
  grep -q 'input sent; sq ended (exit code 0) before meeting the output-idle condition' "$TEST_ROOT/sq.err" || { cat "$TEST_ROOT/sq.err" >&2; return 1; }
  "$BACKMUX_TEST_BIN" -dt --name busy -- sh -c 'while :; do date +%N; sleep 0.05; done' >/dev/null || return 1
  rc=0; "$BACKMUX_TEST_BIN" send busy x --wait 300 --timeout 1000 2>"$TEST_ROOT/busy.err" || rc=$?
  [ "$rc" -eq 7 ] || { echo "send --wait into a busy program: rc=$rc (want 7)" >&2; cat "$TEST_ROOT/busy.err" >&2; return 1; }
  grep -q 'input sent; busy did not meet the output-idle condition within 1000 ms' "$TEST_ROOT/busy.err" || { cat "$TEST_ROOT/busy.err" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end busy >/dev/null 2>&1 || true
}

# Names: a verb is refused, a taken name exits 11.
test_call_names_verbs_and_taken() {
  local rc
  rc=0; "$BACKMUX_TEST_BIN" -d --name list true >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 1 ] || { echo "--name list: rc=$rc (want 1)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" -d --name keeper sleep 30 >/dev/null || return 1
  rc=0; "$BACKMUX_TEST_BIN" rename keeper logs >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 1 ] || { echo "rename to logs: rc=$rc (want 1)" >&2; return 1; }
  rc=0; "$BACKMUX_TEST_BIN" -d --name keeper true >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 11 ] || { echo "taken name: rc=$rc (want 11)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end keeper >/dev/null 2>&1 || true
}

# attach says how it ended: 8 the process ended, 10 no console, 3 refused.
test_attach_exit_codes() {
  local rc
  "$BACKMUX_TEST_BIN" -dt --name brief -- sh -c 'sleep 1' >/dev/null || return 1
  rc=0; "$BACKMUX_TEST_BIN" attach brief </dev/null >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 8 ] || { echo "ended while attached: rc=$rc (want 8)" >&2; return 1; }
  rc=0; "$BACKMUX_TEST_BIN" attach brief </dev/null >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 8 ] || { echo "already ended: rc=$rc (want 8)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" -d --name plainjob sleep 30 >/dev/null || return 1
  rc=0; "$BACKMUX_TEST_BIN" attach plainjob </dev/null >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 10 ] || { echo "no console: rc=$rc (want 10)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end plainjob >/dev/null 2>&1 || true
}

# msg prints the delivered message's id, which msg --received knows.
test_msg_prints_its_id() {
  local id
  "$BACKMUX_TEST_BIN" -dt --name mailbox -- cat >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait mailbox --idle 200 --timeout 3000 >/dev/null 2>&1 || true
  id=$("$BACKMUX_TEST_BIN" msg mailbox "hello mailbox") || return 1
  printf '%s' "$id" | grep -Eq '^[0-9a-f]{6}$' || { echo "msg printed [$id]" >&2; return 1; }
  out_has "id:   $id" "$BACKMUX_TEST_BIN" msg mailbox --received "$id" || return 1
  "$BACKMUX_TEST_BIN" end mailbox >/dev/null 2>&1 || true
}

# end a b c: the ones that resolve are ended; the worst code is returned.
test_end_acts_on_each_target() {
  local rc
  "$BACKMUX_TEST_BIN" -d --name first sleep 30 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -d --name third sleep 30 >/dev/null || return 1
  rc=0; "$BACKMUX_TEST_BIN" end first not-a-process third >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 5 ] || { echo "rc=$rc (want 5)" >&2; return 1; }
  record_ended_soon "$("$BACKMUX_TEST_BIN" inspect first | grep -o '"id": "[0-9a-f]*"' | head -1 | cut -d'"' -f4)" || { echo "first was not ended" >&2; return 1; }
  record_ended_soon "$("$BACKMUX_TEST_BIN" inspect third | grep -o '"id": "[0-9a-f]*"' | head -1 | cut -d'"' -f4)" || { echo "third was not ended" >&2; return 1; }
}

# Without --restart-delay, restarts back off (1 s, then 2 s, ...).
test_restart_backs_off_by_default() {
  local n
  "$BACKMUX_TEST_BIN" -d --name spinner --restart always -- sh -c 'echo spin; exit 1' >/dev/null || return 1
  sleep 2.5
  n=$("$BACKMUX_TEST_BIN" logs spinner | grep -c '^spin' || true)
  "$BACKMUX_TEST_BIN" end spinner >/dev/null 2>&1 || true
  # runs at 0, 1, 3 s: two or three by 2.5 s - never the hundreds a tight loop makes
  [ "$n" -ge 2 ] && [ "$n" -le 3 ] || { echo "$n runs in 2.5 s (want 2-3)" >&2; return 1; }
}


test_long_command_list_truncates_instead_of_skips() {
  local out id long_arg list_out
  long_arg=$(printf 'x%.0s' $(seq 1 140))
  out=$("$BACKMUX_TEST_BIN" -d /bin/echo "$long_arg" 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || return 1
  sleep 0.2
  list_out=$("$BACKMUX_TEST_BIN" list all -a) || return 1
  printf '%s\n' "$list_out" | grep -Eq "^$id[[:space:]]" || return 1
  printf '%s\n' "$list_out" | grep -Eq "^$id[[:space:]].*\.\.\."
}

test_normal_start_writes_user_local_state() {
  local out id mode
  out=$("$BACKMUX_TEST_BIN" -d true 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || return 1
  json=$(record_path "$id") || return 1
  log=$(log_path "$id") || return 1
  ! root_record_exists "$id" "$BACKMUX_TEST_SYSTEM_STATE_DIR/runs" || return 1
  ! root_log_exists "$id" "$BACKMUX_TEST_SYSTEM_STATE_DIR/logs" || return 1
  ! record_exists "$id" "$BACKMUX_TEST_SYSTEM_STATE_DIR/public" || return 1
  mode=$(file_mode "$json") || return 1
  [ "$mode" = 600 ] || return 1
  mode=$(file_mode "$log") || return 1
  [ "$mode" = 600 ] || return 1
  python3 - "$json" <<'PY' || { cat "$json" >&2; return 1; }
import json, sys
obj = json.load(open(sys.argv[1], encoding='utf-8'))
required_top = {'saved', 'version', 'id', 'run_id', 'pid', 'pgid', 'sid', 'start_unix_ns', 'created_unix_ns', 'argv', 'name', 'state', 'started_at', 'created_at', 'log_path', 'boot_id', 'proc_starttime_ticks', 'exe_dev', 'exe_ino'}
missing = required_top - set(obj)
if missing:
    raise SystemExit(f'missing native record fields: {sorted(missing)}')
for legacy in ('Id', 'State', 'Config', 'Path', 'Args', 'LogPath', 'SessionMode', 'CapAdd'):
    if legacy in obj:
        raise SystemExit(f'legacy Docker-shaped key present in native record: {legacy}')
if not obj.get('argv'):
    raise SystemExit('record argv missing/empty')
observed_cwd = (obj.get('observed') or {}).get('cwd')
if observed_cwd and (not observed_cwd.startswith('/') or (observed_cwd != '/' and observed_cwd.endswith('/'))):
    raise SystemExit(f'observed cwd is not a normalized absolute path: {observed_cwd!r}')
PY
}

test_native_record_is_readable_when_hand_authored() {
  # A minimal hand-authored native record (the one schema since 0.7) loads and
  # renders; unknown/legacy keys are ignored, never fatal.
  local id store record logdir logpath idxpath ps_out
  id=fe4a4b8fbc06
  store="$HOME/.local/state/backmux"
  mkdir -p "$store" || return 1
  logdir="$HOME/.local/state/backmux-logs/$id"
  mkdir -p "$logdir" || return 1
  logpath="$logdir/$id.log"
  idxpath="$logpath.idx"
  : >"$logpath" || return 1
  : >"$idxpath" || return 1
  record="$store/$id.json"
  cat >"$record" <<JSON
{
  "saved": false,
  "version": 1,
  "id": "$id",
  "run_id": "$id",
  "pid": 999999,
  "pgid": 999999,
  "sid": 999999,
  "start_unix_ns": 0,
  "created_unix_ns": 0,
  "argv": ["/usr/bin/python3", "-m", "http.server", "8080"],
  "name": "adjective_noun",
  "state": "exited",
  "exit_code": 7,
  "started_at": "2026-06-28T17:30:47Z",
  "created_at": "2026-06-28T17:30:47Z",
  "ended_at": "2026-06-28T17:30:48Z",
  "log_path": "$logpath",
  "log_idx_path": "$idxpath",
  "LegacyIgnoredKey": {"nested": true},
  "uid": $(id -u),
  "gid": $(id -g),
  "proc_starttime_ticks": 0,
  "exe_dev": 0,
  "exe_ino": 0
}
JSON
  chmod 600 "$record" || return 1
  # As root the suite acts as a test user, who must own what it reads.
  if [ "${USER_ACTOR_NEEDS_SUDO:-0}" -eq 1 ]; then chown -R "$TEST_UID:$TEST_GID" "$HOME/.local" || return 1; fi
  ps_out=$("$BACKMUX_TEST_BIN" ps -a 2>"$TEST_ROOT/native-reader.err") || {
    cat "$TEST_ROOT/native-reader.err" >&2
    return 1
  }
  ! grep -q 'skipping corrupt record' "$TEST_ROOT/native-reader.err" || { cat "$TEST_ROOT/native-reader.err" >&2; return 1; }
  printf '%s\n' "$ps_out" | grep -q '^fe4a4b8fbc06' || { printf '%s\n' "$ps_out" >&2; return 1; }
  printf '%s\n' "$ps_out" | grep -q '"/usr/bin/python3 -m http' || { printf '%s\n' "$ps_out" >&2; return 1; }
  printf '%s\n' "$ps_out" | grep -q 'adjective_noun' || { printf '%s\n' "$ps_out" >&2; return 1; }
}

test_root_start_writes_system_store_and_public_unknown() {
  [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] || skip "no root actor"
  local out id mode list_out
  out=$(as_root "$BACKMUX_TEST_REAL_BIN" -d true 2>&1) || return 1
  id=$(printf '%s
' "$out" | extract_id)
  [ -n "$id" ] || return 1
  json=$(root_record_path "$id" "$BACKMUX_TEST_SYSTEM_STATE_DIR/runs") || return 1
  log=$(root_log_path "$id" "$BACKMUX_TEST_SYSTEM_STATE_DIR/logs") || return 1
  public_json=$(record_path "$id" "$BACKMUX_TEST_SYSTEM_STATE_DIR/public") || return 1
  ! record_exists "$id" "$ROOT_HOME/.local/state/backmux" || return 1
  mode=$(root_file_mode "$json") || return 1
  [ "$mode" = 600 ] || return 1
  mode=$(root_file_mode "$log") || return 1
  [ "$mode" = 600 ] || return 1
  mode=$(file_mode "$public_json") || return 1
  [ "$mode" = 644 ] || return 1
  grep -Eq '"state_hint": "(running|exited)"' "$public_json" || { cat "$public_json" >&2; return 1; }
  grep -q '"pid": [1-9]' "$public_json" || { cat "$public_json" >&2; return 1; }
  grep -q '"started_at": "' "$public_json" || { cat "$public_json" >&2; return 1; }
  matched=0
  for _ in $(seq 1 30); do
    as_root cat "$json" >"$TEST_ROOT/root-private-state.json" || return 1
    if python3 - "$TEST_ROOT/root-private-state.json" "$public_json" >"$TEST_ROOT/root-public-state-compare.err" 2>&1 <<'PY'
import json, sys
private = json.load(open(sys.argv[1], encoding='utf-8'))
public = json.load(open(sys.argv[2], encoding='utf-8'))
projection_keys = {'id', 'state_hint', 'started_at', 'created_at', 'pid', 'pgid', 'sid', 'running'}
missing_projection = projection_keys - set(public)
if missing_projection:
    raise SystemExit(f'public projection missing keys: {sorted(missing_projection)}')
# The projection must never leak what only root may see.
for forbidden in ('argv', 'env', 'cmdline_display', 'invoked_by_user', 'observed', 'Config'):
    if forbidden in public:
        raise SystemExit(f'public projection leaks private key: {forbidden}')
if public['id'] != private['id']:
    raise SystemExit(f'public/private id drift: {public["id"]!r} != {private["id"]!r}')
for key in ('pid', 'pgid', 'sid'):
    if public[key] != private[key]:
        raise SystemExit(f'public/private drift for {key}: {private[key]!r} != {public[key]!r}')
if public.get('state_hint') != private.get('state'):
    raise SystemExit(f'state drift: public {public.get("state_hint")!r} != private {private.get("state")!r}')
PY
    then
      matched=1
      break
    fi
    sleep 0.1
  done
  [ "$matched" = 1 ] || { cat "$TEST_ROOT/root-public-state-compare.err" "$TEST_ROOT/root-private-state.json" "$public_json" >&2; return 1; }
  list_out=$("$BACKMUX_TEST_BIN" list all -a) || return 1
  printf '%s
' "$list_out" | grep -Eq "^$id[[:space:]].*(Up|Exited|running|exited)"
}

test_sudo_start_writes_system_store_with_invoking_metadata() {
  [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] || skip "no root actor"
  local out id json
  out=$(as_sudo_from_user "$BACKMUX_TEST_REAL_BIN" -d true 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || return 1
  json=$(root_record_path "$id" "$BACKMUX_TEST_SYSTEM_STATE_DIR/runs") || return 1
  root_log_exists "$id" "$BACKMUX_TEST_SYSTEM_STATE_DIR/logs" || return 1
  record_exists "$id" "$BACKMUX_TEST_SYSTEM_STATE_DIR/public" || return 1
  ! record_exists "$id" "$ACTOR_HOME/.local/state/backmux" || return 1
  root_grep '"invoked_by_uid": '"$TEST_UID" "$json" || return 1
  root_grep '"invoked_by_gid": '"$TEST_GID" "$json" || return 1
  root_grep '"invoked_by_user": "'"$TEST_USER"'"' "$json" || return 1
  root_grep '"invoked_via_sudo": true' "$json"
}

make_home_executable() {
  local app="$ACTOR_HOME/bin/home-tool"
  mkdir -p "$ACTOR_HOME/bin" || return 1
  cat > "$app" <<'SH'
#!/bin/sh
printf 'home-tool\n'
SH
  chmod 755 "$app" || return 1
  if [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ]; then
    as_root chown "$TEST_UID:$TEST_GID" "$ACTOR_HOME/bin" "$app" || return 1
  fi
  printf '%s\n' "$app"
}

make_sleeping_home_executable() {
  local app="$ACTOR_HOME/bin/home-tool"
  mkdir -p "$ACTOR_HOME/bin" || return 1
  cat > "$app" <<'SH'
#!/bin/sh
printf 'home-tool\n'
sleep 5
SH
  chmod 755 "$app" || return 1
  if [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ]; then
    as_root chown "$TEST_UID:$TEST_GID" "$ACTOR_HOME/bin" "$app" || return 1
  fi
  printf '%s\n' "$app"
}

assert_home_system_start_is_user_local() {
  local out="$1" id json log owner
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || return 1
  json=$(root_record_path "$id" "$ACTOR_HOME/.local/state/backmux") || return 1
  log=$(root_log_path "$id" "$ACTOR_HOME/.local/state/backmux") || return 1
  root_file_exists "$json" || return 1
  root_file_exists "$log" || return 1
  ! root_record_exists "$id" "$BACKMUX_TEST_SYSTEM_STATE_DIR/runs" || return 1
  ! root_log_exists "$id" "$BACKMUX_TEST_SYSTEM_STATE_DIR/logs" || return 1
  ! record_exists "$id" "$BACKMUX_TEST_SYSTEM_STATE_DIR/public" || return 1
  owner=$(root_file_owner "$json") || return 1
  [ "$owner" = "$TEST_UID:$TEST_GID" ] || return 1
  owner=$(root_file_owner "$log") || return 1
  [ "$owner" = "$TEST_UID:$TEST_GID" ] || return 1
}

test_sudo_system_start_of_home_executable_uses_user_store() {
  [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] || skip "no root actor"
  local app out
  app=$(make_home_executable) || return 1
  out=$(as_sudo_from_user "$BACKMUX_TEST_REAL_BIN" --system -d "$app" 2>&1) || return 1
  # Files materialize through a sudo child; poll briefly instead of asserting
  # one instant. A real placement bug fails every attempt in the window.
  local sudo_tries=0
  while :; do
    if assert_home_system_start_is_user_local "$out"; then
      return 0
    fi
    sudo_tries=$((sudo_tries + 1))
    [ "$sudo_tries" -lt 20 ] || break
    sleep 0.1
  done
  assert_home_system_start_is_user_local "$out"
}

# A sudo TTY launch from the user's home lands in the user's store, and
# every file root writes there stays the user's: the record after the exit
# stamp, the log, the saved screen (written by a root broker, possibly before
# the launch's own chown runs - the program ends at once), and the record
# after a sudo rename. The user can still peek the ended process.
test_sudo_home_tty_call_files_stay_users() {
  [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] || skip "no root actor"
  local app out id store json log screen owner f tries=0
  app="$ACTOR_HOME/bin/home-tty"
  mkdir -p "$ACTOR_HOME/bin" || return 1
  printf '#!/bin/sh\necho home-tty-ran\n' >"$app" || return 1
  chmod 755 "$app" || return 1
  as_root chown "$TEST_UID:$TEST_GID" "$ACTOR_HOME/bin" "$app" || return 1
  out=$(as_sudo_from_user "$BACKMUX_TEST_REAL_BIN" --system -dwt "$app" 2>&1) || { printf '%s\n' "$out" >&2; return 1; }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  store="$ACTOR_HOME/.local/state/backmux"
  # The waiter stamps the exit and the broker saves the screen; give both a moment.
  while :; do
    json=$(root_record_path "$id" "$store" 2>/dev/null) || json=""
    screen=$(root_find_prefixed_artifact "$store" "$id" ".screen" 2>/dev/null) || screen=""
    if [ -n "$json" ] && [ -n "$screen" ] && as_root grep -q '"exit_code"' "$json"; then break; fi
    tries=$((tries + 1))
    [ "$tries" -lt 50 ] || { echo "no exit stamp or saved screen for $id" >&2; return 1; }
    sleep 0.1
  done
  log=$(root_log_path "$id" "$store") || return 1
  for f in "$json" "$log" "$screen"; do
    owner=$(root_file_owner "$f") || return 1
    [ "$owner" = "$TEST_UID:$TEST_GID" ] || { echo "$f is owned by $owner, not the user" >&2; return 1; }
  done
  as_user "$BACKMUX_TEST_REAL_BIN" peek "$id" 2>&1 | grep -q 'home-tty-ran' || { echo "the user cannot peek the ended process" >&2; return 1; }
  as_sudo_from_user "$BACKMUX_TEST_REAL_BIN" rename "user:$id" hometty >/dev/null 2>&1 || { echo "sudo rename failed" >&2; return 1; }
  json=$(root_record_path "$id" "$store") || return 1
  owner=$(root_file_owner "$json") || return 1
  [ "$owner" = "$TEST_UID:$TEST_GID" ] || { echo "sudo rename left the record owned by $owner" >&2; return 1; }
  as_user "$BACKMUX_TEST_REAL_BIN" inspect "$id" >/dev/null 2>&1 || { echo "the user cannot read the renamed record" >&2; return 1; }
}

test_sudo_system_start_of_home_argv_paths_uses_user_store() {
  [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] || skip "no root actor"
  local cfg out id
  cfg="$ACTOR_HOME/app.toml"
  as_user sh -c 'printf "%s\n" "config" >"$1"' sh "$cfg" || return 1

  out=$(as_sudo_from_user "$BACKMUX_TEST_REAL_BIN" --system -d /bin/sh -c 'sleep 5' "$cfg" 2>&1) || { printf '%s\n' "$out" >&2; return 1; }
  assert_home_system_start_is_user_local "$out" || return 1
  id=$(printf '%s\n' "$out" | extract_id); [ -n "$id" ] && as_sudo_from_user "$BACKMUX_TEST_REAL_BIN" stop "$id" >/dev/null 2>&1 || true

  out=$(as_sudo_from_user "$BACKMUX_TEST_REAL_BIN" --system -d /bin/sh -c 'sleep 5' --config="$cfg" 2>&1) || { printf '%s\n' "$out" >&2; return 1; }
  assert_home_system_start_is_user_local "$out" || return 1
  id=$(printf '%s\n' "$out" | extract_id); [ -n "$id" ] && as_sudo_from_user "$BACKMUX_TEST_REAL_BIN" stop "$id" >/dev/null 2>&1 || true

  out=$(as_sudo_from_user "$BACKMUX_TEST_REAL_BIN" --system -d /bin/sh -c 'sleep 5' --config "$cfg" 2>&1) || { printf '%s\n' "$out" >&2; return 1; }
  assert_home_system_start_is_user_local "$out" || return 1
  id=$(printf '%s\n' "$out" | extract_id); [ -n "$id" ] && as_sudo_from_user "$BACKMUX_TEST_REAL_BIN" stop "$id" >/dev/null 2>&1 || true
}


test_sudo_context_can_stop_unique_user_local_run() {
  [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] || skip "no root actor"
  local out id pgid
  out=$("$BACKMUX_TEST_BIN" -d sleep 300 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  pgid=$(record_pgid "$id")
  [ -n "$id" ] && [ -n "$pgid" ] || return 1
  as_sudo_from_user "$BACKMUX_TEST_REAL_BIN" stop "$id" >/dev/null || return 1
  pgid_terminated "$pgid"
}


test_docker_shaped_cli_flags_and_rm() {
  local out id id2
  out=$("$BACKMUX_TEST_BIN" -d --name docker-web -e BACKMUX_DOCKER_ENV=ok -- /bin/sh -c 'echo "$BACKMUX_DOCKER_ENV"; sleep 0.1' 2>&1) || {
    printf '%s\n' "$out" >&2
    return 1
  }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  # Poll for the captured line: under load the logger can flush later than a
  # fixed 0.2s; a real capture regression still fails the whole window.
  local logs_tries=0
  while :; do
    "$BACKMUX_TEST_BIN" logs -n 1 --plain "$id" >"$TEST_ROOT/docker-logs-tail.out" 2>/dev/null || true
    grep -q '^ok$' "$TEST_ROOT/docker-logs-tail.out" && break
    logs_tries=$((logs_tries + 1))
    [ "$logs_tries" -lt 20 ] || { cat "$TEST_ROOT/docker-logs-tail.out" >&2; return 1; }
    sleep 0.1
  done
  "$BACKMUX_TEST_BIN" inspect "$id" >"$TEST_ROOT/docker-inspect.json" || return 1
  python3 - "$TEST_ROOT/docker-inspect.json" "$id" <<'PY' || { cat "$TEST_ROOT/docker-inspect.json" >&2; return 1; }
import json, sys
obj = json.load(open(sys.argv[1], encoding='utf-8'))
if not isinstance(obj, list) or len(obj) != 1:
    raise SystemExit('inspect must return a one-object JSON array')
record = obj[0]
if not str(record.get('id', '')).startswith(sys.argv[2]):
    raise SystemExit('inspect record id mismatch')
if record.get('name') != 'docker-web':
    raise SystemExit('inspect record did not include run name')
if 'ok\n' in json.dumps(record):
    raise SystemExit('inspect returned log text instead of structured record data')
PY
  # The 0.1s child may still be live when the log line lands; poll until
  # ps -a reports it Exited rather than sleeping a fixed beat.
  local ps_tries=0
  while :; do
    "$BACKMUX_TEST_BIN" ps -a >"$TEST_ROOT/docker-ps.out" || return 1
    grep -Eq "^$id[[:space:]]+.*Exited.*docker-web$" "$TEST_ROOT/docker-ps.out" && break
    ps_tries=$((ps_tries + 1))
    [ "$ps_tries" -lt 20 ] || { cat "$TEST_ROOT/docker-ps.out" >&2; return 1; }
    sleep 0.1
  done
  grep -Eq "^BACKMUX ID[[:space:]]+TYPE[[:space:]]+COMMAND[[:space:]]+CREATED[[:space:]]+STATUS[[:space:]]+PORTS[[:space:]]+NAMES" "$TEST_ROOT/docker-ps.out" || { cat "$TEST_ROOT/docker-ps.out" >&2; return 1; }

  out=$("$BACKMUX_TEST_BIN" -d --name docker-direct /bin/sh -c 'echo direct; sleep 5' 2>&1) || {
    printf '%s\n' "$out" >&2
    return 1
  }
  id2=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id2" ] || { printf '%s\n' "$out" >&2; return 1; }
  "$BACKMUX_TEST_BIN" rm --force docker-direct >/dev/null || return 1
  set +e; "$BACKMUX_TEST_BIN" inspect "$id2" >"$TEST_ROOT/docker-rm-inspect.out" 2>&1; rc=$?; set -e
  [ "$rc" -ne 0 ] || { cat "$TEST_ROOT/docker-rm-inspect.out" >&2; return 1; }
}

# The ps table humanizes CREATED Docker-style, phrases STATUS as Up/Exited, and
# annotates a saved process inline on STATUS.
test_ps_table_humanized_status_and_saved() {
  local out id run_out exit_id ps_out
  out=$("$BACKMUX_TEST_BIN" -d --name ps-humanized -- /bin/sh -c 'sleep 30' 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || return 1
  run_out=$("$BACKMUX_TEST_BIN" -dw --name ps-exiter -- /bin/sh -c 'exit 5' 2>&1) || return 1
  exit_id=$(printf '%s\n' "$run_out" | extract_id)
  [ -n "$exit_id" ] || return 1
  record_ended_soon "$exit_id" || return 1
  # Age both processes past a second so CREATED reads a whole-unit Docker age
  # ("1 second ago") rather than the sub-second "Less than a second ago".
  sleep 1.2

  ps_out=$("$BACKMUX_TEST_BIN" ps -a) || return 1
  # Header is exact, in the PROCESS ID..NAMES order with no PROFILE column.
  printf '%s\n' "$ps_out" | grep -Eq "^BACKMUX ID[[:space:]]+TYPE[[:space:]]+COMMAND[[:space:]]+CREATED[[:space:]]+STATUS[[:space:]]+PORTS[[:space:]]+NAMES$" ||
    { printf '%s\n' "$ps_out" >&2; return 1; }
  # CREATED is humanized: never a raw ISO stamp, always a Docker-style age.
  # "Less than a second" too: the age is wall-clock time, and a clock stepped
  # back during the sleep above (WSL resyncs in jumps) makes it read under 1 s.
  printf '%s\n' "$ps_out" | grep -Eq "^$id[[:space:]].*(Less than a second|About a minute|[0-9]+ (seconds?|minutes?|hours?|days?|weeks?|months?)) ago" ||
    { printf '%s\n' "$ps_out" >&2; return 1; }
  ! printf '%s\n' "$ps_out" | grep -Eq "^$id[[:space:]].*[0-9]{4}-[0-9]{2}-[0-9]{2}T" || return 1
  # STATUS phrasing: Up ... for the live process, Exited (5) ... ago for the ended one.
  printf '%s\n' "$ps_out" | grep -Eq "^$id[[:space:]].*Up [0-9A-Za-z]" || { printf '%s\n' "$ps_out" >&2; return 1; }
  printf '%s\n' "$ps_out" | grep -Eq "^$exit_id[[:space:]].*Exited \(5\) .*ago" || { printf '%s\n' "$ps_out" >&2; return 1; }

  # save marks the live process; ps annotates protection inline on STATUS.
  "$BACKMUX_TEST_BIN" save ps-humanized >/dev/null 2>&1 || return 1
  ps_out=$("$BACKMUX_TEST_BIN" ps -a) || return 1
  printf '%s\n' "$ps_out" | grep -Eq "^$id[[:space:]].*Up .*\(saved\)" || { printf '%s\n' "$ps_out" >&2; return 1; }

  # Native list uses separate columns for retention and process state.
  list_out=$("$BACKMUX_TEST_BIN" list all -a) || return 1
  printf '%s\n' "$list_out" | grep -Eq "^BACKMUX ID[[:space:]]+USER[[:space:]]+TYPE[[:space:]]+SHELL[[:space:]]+COMMAND[[:space:]]+PID[[:space:]]+PORTS[[:space:]]+SAVED[[:space:]]+STATE[[:space:]]+NAME$" ||
    { printf '%s\n' "$list_out" >&2; return 1; }
  printf '%s\n' "$list_out" | grep -Eq "^$id[[:space:]].*Yes[[:space:]]+Running " || { printf '%s\n' "$list_out" >&2; return 1; }
  printf '%s\n' "$list_out" | grep -Eq "^$exit_id[[:space:]].*Exited \(5\) " || { printf '%s\n' "$list_out" >&2; return 1; }

  "$BACKMUX_TEST_BIN" end ps-humanized >/dev/null 2>&1 || true
}

# Content-sized columns must not shear: every data cell begins exactly under its
# header, whether the command is short or long enough to be ellipsized.
test_ps_table_columns_do_not_shear() {
  local short_out long_out ps_out long_arg
  short_out=$("$BACKMUX_TEST_BIN" -d --name ps-short -- /bin/sh -c 'sleep 30' 2>&1) || return 1
  long_arg=$(printf 'y%.0s' $(seq 1 120))
  long_out=$("$BACKMUX_TEST_BIN" -d --name ps-long -- /bin/sh -c "echo $long_arg; sleep 30" 2>&1) || return 1
  [ -n "$(printf '%s\n' "$short_out" | extract_id)" ] || return 1
  [ -n "$(printf '%s\n' "$long_out" | extract_id)" ] || return 1

  ps_out=$("$BACKMUX_TEST_BIN" ps -a) || return 1
  printf '%s\n' "$ps_out" | awk '
    NR == 1 {
      for (label = 1; label <= 4; label++) { }
      cols["COMMAND"] = index($0, "COMMAND")
      cols["CREATED"] = index($0, "CREATED")
      cols["STATUS"]  = index($0, "STATUS")
      next
    }
    {
      for (name in cols) {
        pos = cols[name]
        # The gutter before the column is a space and the cell itself is not,
        # so the column starts exactly where its header does.
        if (substr($0, pos - 1, 1) != " " || substr($0, pos, 1) == " ") {
          printf("shear at %s on: %s\n", name, $0) > "/dev/stderr"
          exit 1
        }
      }
    }
  ' || return 1
  # The long command is present and ellipsized rather than dropped.
  printf '%s\n' "$ps_out" | grep -Eq 'ps-long$' || return 1
  printf '%s\n' "$ps_out" | grep -Eq '\.\.\."' || return 1

  "$BACKMUX_TEST_BIN" end ps-short ps-long >/dev/null 2>&1 || true
}

# backmux ports lists the bound listeners of a process's process group, one per line.
test_ports_lists_bound_listener() {
  local out id ports_out tries rc
  [ "$(uname -s)" = Linux ] || skip "process observation (ports) is Linux-only"
  out=$("$BACKMUX_TEST_BIN" -d --name ports-smoke -- python3 -c 'import socket,time
s=socket.socket(); s.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1)
s.bind(("127.0.0.1",0)); s.listen(); print(s.getsockname()[1]); time.sleep(30)' 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || return 1
  ports_out=""
  for tries in $(seq 1 30); do
    ports_out=$("$BACKMUX_TEST_BIN" ports ports-smoke 2>/dev/null || true)
    printf '%s\n' "$ports_out" | grep -Eq '^127\.0\.0\.1:[0-9]+/tcp$' && break
    sleep 0.1
  done
  printf '%s\n' "$ports_out" | grep -Eq '^127\.0\.0\.1:[0-9]+/tcp$' || { printf '%s\n' "$ports_out" >&2; return 1; }

  # No target is a usage error.
  set +e; "$BACKMUX_TEST_BIN" ports >/dev/null 2>&1; rc=$?; set -e
  [ "$rc" -eq 1 ] || return 1

  "$BACKMUX_TEST_BIN" end ports-smoke >/dev/null 2>&1 || true
}

# backmux stats --no-stream prints one plain frame with the documented columns.
test_stats_single_shot_shape() {
  local out id stats_out
  out=$("$BACKMUX_TEST_BIN" -d --name stats-smoke -- /bin/sh -c 'sleep 30' 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || return 1
  stats_out=$("$BACKMUX_TEST_BIN" stats --no-stream stats-smoke) || return 1
  printf '%s\n' "$stats_out" | grep -Eq "^BACKMUX ID[[:space:]]+NAME[[:space:]]+CPU %[[:space:]]+MEM \(RSS\)[[:space:]]+PIDS$" ||
    { printf '%s\n' "$stats_out" >&2; return 1; }
  printf '%s\n' "$stats_out" | grep -Eq "^$id[[:space:]]+stats-smoke[[:space:]]+[0-9.]+%[[:space:]]+[0-9.]+(B|KiB|MiB|GiB)[[:space:]]+[0-9]+$" ||
    { printf '%s\n' "$stats_out" >&2; return 1; }

  "$BACKMUX_TEST_BIN" end stats-smoke >/dev/null 2>&1 || true
}

# inspect reports where a live process's fds actually point. A child that redirects
# its own stdout to a file must show that file under Stdio.Stdout.
test_inspect_reports_stdio_targets() {
  [ "$(uname -s)" = Linux ] || skip "process observation (stdio fd targets) is Linux-only"
  local redir out id
  redir="$(actor_dir)/inspect-stdio.out" || return 1
  out=$("$BACKMUX_TEST_BIN" -d --name stdio-smoke -- /bin/sh -c "exec >\"$redir\"; sleep 30" 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || return 1
  sleep 0.3
  "$BACKMUX_TEST_BIN" inspect stdio-smoke >"$TEST_ROOT/inspect-stdio.json" || return 1
  python3 - "$TEST_ROOT/inspect-stdio.json" "$redir" <<'PY' || { cat "$TEST_ROOT/inspect-stdio.json" >&2; return 1; }
import json, sys
obj = json.load(open(sys.argv[1], encoding='utf-8'))
record = obj[0]
stdio = record.get('Stdio')
if not isinstance(stdio, dict):
    raise SystemExit('inspect did not report a Stdio object for a live process')
for key in ('Stdin', 'Stdout', 'Stderr'):
    if key not in stdio:
        raise SystemExit('Stdio missing key ' + key)
if stdio['Stdout'] != sys.argv[2]:
    raise SystemExit('Stdout fd target %r did not match the redirect %r' % (stdio['Stdout'], sys.argv[2]))
PY
  "$BACKMUX_TEST_BIN" end stdio-smoke >/dev/null 2>&1 || true
}

test_docker_bare_launch_foreground_follows_output_by_default() {
  local out id
  # Bare foreground streams the process output and prints no id of its own.
  # A PTY translates line endings to \r\n.
  out=$("$BACKMUX_TEST_BIN" -- /bin/sh -c 'echo bare-foreground-ok' 2>"$TEST_ROOT/docker-bare-foreground.err" | tr -d '\r') || {
    cat "$TEST_ROOT/docker-bare-foreground.err" >&2
    return 1
  }
  grep -q '^bare-foreground-ok$' <<<"$out" || { printf '%s\n' "$out" >&2; return 1; }
  if grep -Eq '^[0-9a-f]{12}$' <<<"$out"; then
    printf '%s\n' "$out" >&2
    return 1
  fi

  # Detached prints exactly the bare 12-hex id and hides the process output.
  out=$("$BACKMUX_TEST_BIN" -d -- /bin/sh -c 'echo bare-detached-hidden; sleep 0.1' 2>"$TEST_ROOT/docker-bare-detached.err") || {
    cat "$TEST_ROOT/docker-bare-detached.err" >&2
    return 1
  }
  id=$(printf '%s\n' "$out" | sed -n '/^[0-9a-f]\{12\}$/p')
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  if grep -q '^bare-detached-hidden$' <<<"$out"; then
    printf '%s\n' "$out" >&2
    return 1
  fi
}


test_docker_run_foreground_follows_output_by_default() {
  local out id
  out=$("$BACKMUX_TEST_BIN" -- /bin/sh -c 'echo docker-foreground-ok' 2>"$TEST_ROOT/docker-foreground.err" | tr -d '\r') || {
    cat "$TEST_ROOT/docker-foreground.err" >&2
    return 1
  }
  grep -q '^docker-foreground-ok$' <<<"$out" || { printf '%s\n' "$out" >&2; return 1; }
  # Docker parity: foreground run prints only the process output, no id line.
  if grep -Eq '^[0-9a-f]{12}$' <<<"$out"; then
    printf '%s\n' "$out" >&2
    return 1
  fi

  out=$("$BACKMUX_TEST_BIN" -d -- /bin/sh -c 'echo docker-detached-hidden; sleep 0.1' 2>"$TEST_ROOT/docker-detached.err") || {
    cat "$TEST_ROOT/docker-detached.err" >&2
    return 1
  }
  # Docker parity: detach prints the id alone.
  id=$(printf '%s\n' "$out" | sed -n '/^[0-9a-f]\{12\}$/p')
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  if grep -q '^docker-detached-hidden$' <<<"$out"; then
    printf '%s\n' "$out" >&2
    return 1
  fi
}

test_docker_unsupported_options_fail_loudly() {
  local rc
  "$BACKMUX_TEST_BIN" --detach-keys ctrl-p,ctrl-q true >/dev/null 2>"$TEST_ROOT/docker-detach-keys-default.err" || {
    cat "$TEST_ROOT/docker-detach-keys-default.err" >&2
    return 1
  }

  "$BACKMUX_TEST_BIN" --detach-keys ctrl-a true >/dev/null 2>"$TEST_ROOT/docker-detach-keys-custom.err" || {
    cat "$TEST_ROOT/docker-detach-keys-custom.err" >&2
    return 1
  }

  set +e
  "$BACKMUX_TEST_BIN" --detach-keys ctrl-not-a-key true >/dev/null 2>"$TEST_ROOT/docker-detach-keys-invalid.err"
  rc=$?
  set -e
  [ "$rc" -eq 1 ] || { echo "invalid --detach-keys: rc=$rc (want 1)" >&2; return 1; }
  grep -q "invalid --detach-keys sequence" "$TEST_ROOT/docker-detach-keys-invalid.err" || { cat "$TEST_ROOT/docker-detach-keys-invalid.err" >&2; return 1; }

  "$BACKMUX_TEST_BIN" prune all >/dev/null 2>&1 || true
  "$BACKMUX_TEST_BIN" ps -a >"$TEST_ROOT/docker-unsupported-ps.out" || return 1
  ! grep -q '/true' "$TEST_ROOT/docker-unsupported-ps.out" || { cat "$TEST_ROOT/docker-unsupported-ps.out" >&2; return 1; }
}


test_docker_restart_policy_restarts_failures() {
  local out id count got
  out=$("$BACKMUX_TEST_BIN" -d --restart on-failure:2 --restart-delay 0 -- /bin/sh -c 'mkdir -p "$HOME"; echo attempt >> "$HOME/restart-count"; c=$(wc -l < "$HOME/restart-count"); c=$((c)); echo restart-attempt-$c; [ "$c" -lt 3 ] && exit 7 || sleep 1' 2>&1) || {
    printf '%s\n' "$out" >&2
    return 1
  }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  for _ in $(seq 1 30); do
    count=$(wc -l <"$HOME/restart-count" 2>/dev/null || echo 0)
    [ "$count" -ge 3 ] && break
    sleep 0.1
  done
  count=$(wc -l <"$HOME/restart-count" 2>/dev/null || echo 0)
  [ "$count" -eq 3 ] || { echo "restart attempts: $count" >&2; "$BACKMUX_TEST_BIN" logs "$id" --plain -n 50 >&2 || true; return 1; }
  got=$("$BACKMUX_TEST_BIN" logs "$id" --plain -n 50) || return 1
  printf '%s\n' "$got" | grep -q 'restart-attempt-1' || { printf '%s\n' "$got" >&2; return 1; }
  printf '%s\n' "$got" | grep -q 'restart-attempt-2' || { printf '%s\n' "$got" >&2; return 1; }
  printf '%s\n' "$got" | grep -q 'restart-attempt-3' || { printf '%s\n' "$got" >&2; return 1; }
  "$BACKMUX_TEST_BIN" inspect "$id" >"$TEST_ROOT/restart-run.json" || return 1
  grep -q '"restart": "on-failure:2"' "$TEST_ROOT/restart-run.json" || { cat "$TEST_ROOT/restart-run.json" >&2; return 1; }
  "$BACKMUX_TEST_BIN" stop "$id" >/dev/null 2>&1 || true
}

test_purge_never_follows_stored_paths() {
  local out id store json victim
  store="$HOME/.local/state/backmux"
  victim="$TEST_ROOT/victim.file"
  printf 'victim' >"$victim"
  out=$("$BACKMUX_TEST_BIN" -d -- /bin/sh -c 'echo x' 2>&1) || { printf '%s\n' "$out" >&2; return 1; }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || return 1
  record_ended_soon "$id" || return 1
  json=$(record_path "$id" "$store") || return 1
  local full log
  full=$(basename "$json" .json)
  log="$store/$full.log"
  [ -f "$log" ] || return 1
  # Point the record's log_path at an innocent file; purge must derive its
  # unlink targets from the layout and warn, never follow the stored string.
  sed -i.bak "s|\"log_path\": \"[^\"]*\"|\"log_path\": \"$victim\"|" "$json" && rm -f "$json.bak"
  "$BACKMUX_TEST_BIN" delete "$id" >/dev/null 2>"$TEST_ROOT/purge-derive.err" || { cat "$TEST_ROOT/purge-derive.err" >&2; return 1; }
  [ -f "$victim" ] || { echo "purge followed a stored path and deleted the victim" >&2; return 1; }
  [ ! -f "$log" ] || { echo "purge left the store-resident log behind" >&2; return 1; }
  grep -q 'outside the store; left untouched' "$TEST_ROOT/purge-derive.err" || { cat "$TEST_ROOT/purge-derive.err" >&2; return 1; }
}

test_usage_errors_go_to_stderr_and_help_names_both_views() {
  local rc out err
  set +e
  out=$("$BACKMUX_TEST_BIN" -d 2>"$TEST_ROOT/flags-only.err")
  rc=$?
  set -e
  [ "$rc" -eq 1 ] || { echo "flags-only rc=$rc want 1" >&2; return 1; }
  [ -z "$out" ] || { echo "usage error leaked to stdout" >&2; printf '%s\n' "$out" >&2; return 1; }
  grep -q '^usage: backmux' "$TEST_ROOT/flags-only.err" || { cat "$TEST_ROOT/flags-only.err" >&2; return 1; }
  out=$("$BACKMUX_TEST_BIN" 2>/dev/null)
  printf '%s\n' "$out" | grep -Eq '^  backmux list \[all\] +List running processes' || { echo "help does not show list" >&2; return 1; }
  printf '%s\n' "$out" | grep -Eq '^  backmux help aliases' || { echo "help does not point to the Docker words" >&2; return 1; }
  out_has 'ps -a' "$BACKMUX_TEST_BIN" help aliases || { echo "help aliases does not map ps" >&2; return 1; }
  return 0
}

test_crash_leftover_tmp_does_not_block_rewrites() {
  local out id store
  store="$HOME/.local/state/backmux"
  out=$("$BACKMUX_TEST_BIN" -d -- sleep 30 2>&1) || { printf '%s\n' "$out" >&2; return 1; }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  local json full
  json=$(record_path "$id" "$store") || return 1
  full=$(basename "$json" .json)
  # A crashed writer's legacy fixed-name tomb must not block future rewrites.
  : >"$store/.$full.tmp"
  "$BACKMUX_TEST_BIN" rename "$id" tombproof >/dev/null 2>&1 || { echo "rename blocked by leftover tmp" >&2; return 1; }
  grep -q '"name": "tombproof"' "$json" || { cat "$json" >&2; return 1; }
  "$BACKMUX_TEST_BIN" kill "$id" >/dev/null 2>&1 || true
}

test_purge_sweep_respects_creation_reserve() {
  local store fid
  store="$HOME/.local/state/backmux"
  ensure_user_fixture_store || return 1
  fid=fedcba987654
  echo orphan >"$store/$fid.log"
  "$BACKMUX_TEST_BIN" manager unprotect "$fid" log || return 1
  : >"$store/.$fid.reserve"
  "$BACKMUX_TEST_BIN" purge >/dev/null 2>&1 || true
  [ -f "$store/$fid.log" ] || { echo "sweep ate a mid-creation log" >&2; return 1; }
  command -v python3 >/dev/null 2>&1 || { rm -f "$store/$fid.log" "$store/.$fid.reserve"; return 0; }
  # Collection can proceed once the reserve is stale.
  python3 -c 'import os,sys,time; os.utime(sys.argv[1], (time.time()-1200,)*2)' "$store/.$fid.reserve"
  "$BACKMUX_TEST_BIN" purge >/dev/null 2>&1 || true
  [ ! -f "$store/$fid.log" ] || { echo "sweep kept an orphan log after the reserve aged out" >&2; return 1; }
  [ ! -f "$store/.$fid.reserve" ] || { echo "stale reserve not collected" >&2; return 1; }
}

test_logs_plain_dumps_whole_log_and_tail_is_last_n() {
  local out id got
  out=$("$BACKMUX_TEST_BIN" -d -- /bin/sh -c 'seq 1 200' 2>&1) || { printf '%s\n' "$out" >&2; return 1; }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  record_ended_soon "$id" || return 1
  got=$("$BACKMUX_TEST_BIN" logs "$id" --plain | wc -l)
  [ "$got" -eq 200 ] || { echo "plain dump lines=$got want 200" >&2; return 1; }
  got=$("$BACKMUX_TEST_BIN" logs "$id" --plain -n 10)
  [ "$(printf '%s\n' "$got" | wc -l)" -eq 10 ] || { printf '%s\n' "$got" >&2; return 1; }
  printf '%s\n' "$got" | head -n1 | grep -qx '191' || { printf '%s\n' "$got" >&2; return 1; }
  printf '%s\n' "$got" | tail -n1 | grep -qx '200' || { printf '%s\n' "$got" >&2; return 1; }
  # Docker's --tail composes with --follow: last N, then the live stream
  # (which for an ended process is nothing).
  got=$("$BACKMUX_TEST_BIN" logs "$id" --plain -f -n 5)
  [ "$(printf '%s\n' "$got" | wc -l)" -eq 5 ] || { printf '%s\n' "$got" >&2; return 1; }
  printf '%s\n' "$got" | head -n1 | grep -qx '196' || { printf '%s\n' "$got" >&2; return 1; }
}

test_docker_foreground_propagates_exit_code() {
  local rc
  set +e
  "$BACKMUX_TEST_BIN" -- /bin/sh -c 'exit 7' >/dev/null 2>"$TEST_ROOT/fg-exit.err"
  rc=$?
  set -e
  [ "$rc" -eq 7 ] || { echo "foreground rc=$rc, want 7" >&2; cat "$TEST_ROOT/fg-exit.err" >&2; return 1; }
  set +e
  "$BACKMUX_TEST_BIN" --rm -- /bin/sh -c 'exit 5' >/dev/null 2>&1
  rc=$?
  set -e
  [ "$rc" -eq 5 ] || { echo "--rm foreground rc=$rc, want 5" >&2; return 1; }
  "$BACKMUX_TEST_BIN" -- true >/dev/null 2>&1 || { echo "clean foreground exit not 0" >&2; return 1; }
}

test_restart_final_status_recorded() {
  local out id record
  out=$("$BACKMUX_TEST_BIN" -d --restart on-failure:1 --restart-delay 0 -- /bin/sh -c 'exit 3' 2>&1) || { printf '%s\n' "$out" >&2; return 1; }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  record_ended_soon "$id" || { echo "restart process never marked exited" >&2; return 1; }
  record=$(record_path "$id") || return 1
  grep -q '"exit_code": 3' "$record" || { cat "$record" >&2; return 1; }
  "$BACKMUX_TEST_BIN" list all -a | grep -F "Exited (3)" >/dev/null || { "$BACKMUX_TEST_BIN" list all -a >&2; return 1; }
}

test_end_restart_call_records_term_status() {
  local out id record
  out=$("$BACKMUX_TEST_BIN" -d --restart always --restart-delay 0 -- sleep 30 2>&1) || { printf '%s\n' "$out" >&2; return 1; }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  sleep 0.3
  "$BACKMUX_TEST_BIN" end "$id" >/dev/null 2>&1 || return 1
  record_ended_soon "$id" || { echo "ended restart process never marked exited" >&2; return 1; }
  record=$(record_path "$id") || return 1
  grep -q '"term_signal": ' "$record" || { cat "$record" >&2; return 1; }
}

test_unwitnessed_death_renders_exited_unknown() {
  local out id record pid ppid tries
  out=$("$BACKMUX_TEST_BIN" -dw -- sleep 30 2>&1) || { printf '%s\n' "$out" >&2; return 1; }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  record=$(record_path "$id") || return 1
  pid=$(sed -n 's/.*"pid": \([0-9]*\).*/\1/p' "$record" | head -n1)
  [ -n "$pid" ] || { cat "$record" >&2; return 1; }
  ppid=$(ps -o ppid= -p "$pid" 2>/dev/null | tr -d ' ')
  [ -n "$ppid" ] || return 1
  # Kill the waiter first so no final frame is ever written, then the process.
  kill -9 "$ppid" 2>/dev/null || true
  kill -9 "-$pid" 2>/dev/null || true
  for tries in $(seq 1 40); do
    "$BACKMUX_TEST_BIN" list all -a | grep -F "Exited (?)" >/dev/null && return 0
    sleep 0.05
  done
  "$BACKMUX_TEST_BIN" list all -a >&2
  cat "$record" >&2
  return 1
}

test_docker_restart_validation_and_tty_gate() {
  local rc
  set +e
  "$BACKMUX_TEST_BIN" --restart nonsense true >/dev/null 2>"$TEST_ROOT/restart-invalid.err"
  rc=$?
  set -e
  [ "$rc" -eq 1 ] || { echo "invalid restart rc=$rc" >&2; return 1; }
  grep -q 'invalid --restart policy' "$TEST_ROOT/restart-invalid.err" || { cat "$TEST_ROOT/restart-invalid.err" >&2; return 1; }

  set +e
  "$BACKMUX_TEST_BIN" --restart-delay 1 true >/dev/null 2>"$TEST_ROOT/restart-delay-alone.err"
  rc=$?
  set -e
  [ "$rc" -eq 1 ] || { echo "restart-delay without restart rc=$rc" >&2; return 1; }
  grep -q -- '--restart-delay requires --restart' "$TEST_ROOT/restart-delay-alone.err" || { cat "$TEST_ROOT/restart-delay-alone.err" >&2; return 1; }

  set +e
  "$BACKMUX_TEST_BIN" -t --restart always true >/dev/null 2>"$TEST_ROOT/restart-tty.err"
  rc=$?
  set -e
  [ "$rc" -eq 1 ] || { echo "restart tty rc=$rc" >&2; return 1; }
  grep -q -- '--restart cannot be combined with --tty/-t' "$TEST_ROOT/restart-tty.err" || { cat "$TEST_ROOT/restart-tty.err" >&2; return 1; }
}


test_start_existing_run_appends_retained_log() {
  local out id log before_count after_count restart_out
  out=$("$BACKMUX_TEST_BIN" -d -- /bin/sh -c 'echo restart-append-marker' 2>&1) || {
    printf '%s\n' "$out" >&2
    return 1
  }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  log=$(log_path "$id") || return 1
  for _ in $(seq 1 30); do
    before_count=$(grep -c '^restart-append-marker$' "$log" 2>/dev/null || true)
    [ "$before_count" -ge 1 ] && break
    sleep 0.1
  done
  [ "${before_count:-0}" -ge 1 ] || { cat "$log" >&2; return 1; }
  restart_out=$("$BACKMUX_TEST_BIN" -d "$id" 2>&1) || {
    printf '%s\n' "$restart_out" >&2
    return 1
  }
  printf '%s\n' "$restart_out" | grep -q "${id:0:12}" || { printf '%s\n' "$restart_out" >&2; return 1; }
  for _ in $(seq 1 30); do
    after_count=$(grep -c '^restart-append-marker$' "$log" 2>/dev/null || true)
    [ "$after_count" -ge 2 ] && break
    sleep 0.1
  done
  [ "${after_count:-0}" -ge 2 ] || { cat "$log" >&2; return 1; }
}


test_docker_publish_and_volume_rejected() {
  local rc
  set +e
  "$BACKMUX_TEST_BIN" -p 8080:3000 -- true >"$TEST_ROOT/docker-publish.out" 2>"$TEST_ROOT/docker-publish.err"
  rc=$?
  set -e
  [ "$rc" -eq 1 ] || { cat "$TEST_ROOT/docker-publish.out" "$TEST_ROOT/docker-publish.err" >&2; return 1; }
  grep -q 'does not publish or forward ports' "$TEST_ROOT/docker-publish.err" || { cat "$TEST_ROOT/docker-publish.err" >&2; return 1; }

  set +e
  "$BACKMUX_TEST_BIN" -v "$TEST_ROOT:/work" -- true >"$TEST_ROOT/docker-volume.out" 2>"$TEST_ROOT/docker-volume.err"
  rc=$?
  set -e
  [ "$rc" -eq 1 ] || { cat "$TEST_ROOT/docker-volume.out" "$TEST_ROOT/docker-volume.err" >&2; return 1; }
  grep -q 'does not mount or remap volumes' "$TEST_ROOT/docker-volume.err" || { cat "$TEST_ROOT/docker-volume.err" >&2; return 1; }
}


test_docker_interactive_stdin_pipes_to_child() {
  local out id
  out=$(printf 'stdin-i-ok\n' | "$BACKMUX_TEST_BIN" -i -f -- /bin/cat 2>"$TEST_ROOT/docker-i.err") || {
    cat "$TEST_ROOT/docker-i.err" >&2
    return 1
  }
  grep -q '^stdin-i-ok$' <<<"$out" || { printf '%s\n' "$out" >&2; return 1; }

  out=$(printf 'stdin-no-i\n' | "$BACKMUX_TEST_BIN" -f -- /bin/cat 2>"$TEST_ROOT/docker-no-i.err") || {
    cat "$TEST_ROOT/docker-no-i.err" >&2
    return 1
  }
  if grep -q '^stdin-no-i$' <<<"$out"; then
    printf '%s\n' "$out" >&2
    return 1
  fi
}

test_docker_tty_foreground_attaches_and_detaches() {
  command -v script >/dev/null 2>&1 || skip "script not available"
  command -v python3 >/dev/null 2>&1 || skip "python3 not available"
  local id rc
  cat >"$TEST_ROOT/docker-tty-child.sh" <<'EOF'
#!/bin/sh
IFS= read line
printf 'tty:%s\n' "$line"
sleep 30
EOF
  chmod +x "$TEST_ROOT/docker-tty-child.sh"
  set +e
  python3 - <<'PY' | pty_run "$BACKMUX_TEST_BIN -it $TEST_ROOT/docker-tty-child.sh" >"$TEST_ROOT/docker-tty.out" 2>"$TEST_ROOT/docker-tty.err"
import sys, time
out = sys.stdout.buffer
time.sleep(0.5)
out.write(b"hello-tty\n")
out.flush()
time.sleep(0.5)
out.write(b"\x00]")
out.flush()
time.sleep(0.1)
PY
  rc=$?
  set -e
  [ "$rc" -eq 0 ] || { echo "run -it rc=$rc" >&2; cat "$TEST_ROOT/docker-tty.out" "$TEST_ROOT/docker-tty.err" >&2; return 1; }
  grep -q 'tty:hello-tty' "$TEST_ROOT/docker-tty.out" || { cat "$TEST_ROOT/docker-tty.out" >&2; return 1; }
  # Docker parity: foreground -it prints no id; the detached run is found via listing.
  # The lone running process is the detached -it child; take the first table row's
  # PROCESS ID (the Docker-shaped COMMAND column ellipsizes the long temp path).
  id=$("$BACKMUX_TEST_BIN" list all | awk 'NR==2 {print $1; exit}')
  [ -n "$id" ] || { "$BACKMUX_TEST_BIN" list all >&2; return 1; }
  record=$(record_path "$id") || { find "$HOME/.local/state/backmux" -maxdepth 1 -type f -print >&2 || true; return 1; }
  grep -q '"console_sock": "' "$record" || { cat "$record" >&2; return 1; }
  "$BACKMUX_TEST_BIN" ps >"$TEST_ROOT/docker-tty-ps.out" || return 1
  grep -Eq "^$id[[:space:]]+.*Up " "$TEST_ROOT/docker-tty-ps.out" || { cat "$TEST_ROOT/docker-tty-ps.out" >&2; return 1; }
  "$BACKMUX_TEST_BIN" stop "$id" >/dev/null || return 1
}

test_docker_tty_custom_detach_keys() {
  command -v script >/dev/null 2>&1 || skip "script not available"
  command -v python3 >/dev/null 2>&1 || skip "python3 not available"
  local id rc
  cat >"$TEST_ROOT/docker-tty-custom-child.sh" <<'EOF'
#!/bin/sh
printf 'custom-ready\n'
IFS= read line
printf 'custom-line:%s\n' "$line"
sleep 30
EOF
  chmod +x "$TEST_ROOT/docker-tty-custom-child.sh"
  set +e
  python3 - <<'PY' | pty_run "$BACKMUX_TEST_BIN -it --detach-keys ctrl-a $TEST_ROOT/docker-tty-custom-child.sh" >"$TEST_ROOT/docker-tty-custom.out" 2>"$TEST_ROOT/docker-tty-custom.err"
import os, subprocess, sys, time
out = sys.stdout.buffer
# Press the detach key once the program has printed, as a person would: the
# launch first asks the terminal where its cursor is, and this pipe-fed pty
# never answers, so a fixed delay races that wait on a slow machine.
backmux = os.environ["BACKMUX_TEST_BIN"]
for _ in range(100):
    rows = subprocess.run([backmux, "list", "all"], capture_output=True, text=True).stdout.splitlines()
    if len(rows) > 1:
        log = subprocess.run([backmux, "logs", rows[1].split()[0]], capture_output=True, text=True).stdout
        if "custom-ready" in log:
            break
    time.sleep(0.1)
time.sleep(0.2)
out.write(b"\x01")
out.flush()
time.sleep(0.1)
PY
  rc=$?
  set -e
  [ "$rc" -eq 0 ] || { echo "run -it custom detach rc=$rc" >&2; cat "$TEST_ROOT/docker-tty-custom.out" "$TEST_ROOT/docker-tty-custom.err" >&2; return 1; }
  grep -q 'custom-ready' "$TEST_ROOT/docker-tty-custom.out" || { cat "$TEST_ROOT/docker-tty-custom.out" >&2; return 1; }
  ! grep -q 'custom-line:' "$TEST_ROOT/docker-tty-custom.out" || { cat "$TEST_ROOT/docker-tty-custom.out" >&2; return 1; }
  # Docker parity: foreground -it prints no id; the detached run is found via listing.
  # The lone running process is the detached -it child; take the first table row's
  # PROCESS ID (the Docker-shaped COMMAND column ellipsizes the long temp path).
  id=$("$BACKMUX_TEST_BIN" list all | awk 'NR==2 {print $1; exit}')
  [ -n "$id" ] || { "$BACKMUX_TEST_BIN" list all >&2; return 1; }
  "$BACKMUX_TEST_BIN" ps >"$TEST_ROOT/docker-tty-custom-ps.out" || return 1
  grep -Eq "^$id[[:space:]]+.*Up " "$TEST_ROOT/docker-tty-custom-ps.out" || { cat "$TEST_ROOT/docker-tty-custom-ps.out" >&2; return 1; }
  "$BACKMUX_TEST_BIN" stop "$id" >/dev/null || return 1
}


# Built in a copy of the tree: a clean and rebuild in the checkout would
# delete the binary this suite is running and leave a test build where the
# release binary goes.
test_build_artifact_coexistence() {
  local src="$TEST_ROOT/tree" jobs
  mkdir "$src" || return 1
  cp -R Makefile src include third_party scripts "$src/" || return 1
  mkdir -p "$src/.github/scripts" "$src/crates/libth" && cp .github/scripts/resolve_version.sh "$src/.github/scripts/" || return 1
  cp -R crates/libth/include "$src/crates/libth/" || return 1 # th.h; the library itself is the one this tree built
  # Two object sets from scratch, so: in parallel, unoptimized, and without
  # the outer build's flags (a sanitizer run passes them down in MAKEFLAGS).
  # What is tested is the artifacts' names, not their code; a sanitizer
  # build on a two-core runner outlasted the per-test timeout.
  jobs=$(nproc 2>/dev/null || getconf _NPROCESSORS_ONLN 2>/dev/null || echo 2)
  MAKEFLAGS= make -j"$jobs" -C "$src" backmux CFLAGS='-std=c11 -O0' LDFLAGS= STATIC_LDFLAGS= \
    EXTRA_CPPFLAGS=-DBACKMUX_TESTING VERSION=test TH_LIB="$PWD/target/release/libth.a" TH_SRCS= >/dev/null || return 1
  [ -x "$src/backmux" ] || return 1
  MAKEFLAGS= make -j"$jobs" -C "$src" backmux-dynamic backmux-test CFLAGS='-std=c11 -O0' LDFLAGS= TEST_LDFLAGS= \
    EXTRA_CPPFLAGS=-DBACKMUX_TESTING VERSION=test TH_LIB="$PWD/target/release/libth.a" TH_SRCS= >/dev/null || return 1
  [ -x "$src/backmux" ] && [ -x "$src/backmux-dynamic" ] && [ -x "$src/backmux-test" ]
}

test_concurrent_unique_ids() {
  local i id ids uniq
  ids=""
  for i in $(seq 1 20); do
    "$BACKMUX_TEST_BIN" -d sleep 60 >"$TEST_ROOT/start.$i.out" 2>"$TEST_ROOT/start.$i.err" &
  done
  wait
  for i in $(seq 1 20); do
    id=$(extract_id <"$TEST_ROOT/start.$i.out")
    [ -n "$id" ] || return 1
    ids="$ids\n$id"
  done
  uniq=$(printf '%b\n' "$ids" | sed '/^$/d' | sort -u | wc -l)
  [ "$uniq" -eq 20 ] || return 1
  for id in $(printf '%b\n' "$ids" | sed '/^$/d'); do
    "$BACKMUX_TEST_BIN" kill "$id" >/dev/null 2>&1 || true
  done
  return 0
}

set -e
# ---------------------------------------------------------------------------
# Security-invariant enforcement tests (audit hardening). Each fails loudly if
# the corresponding privilege/privacy invariant regresses, rather than only
# exercising the happy path.
# ---------------------------------------------------------------------------

# Run the binary as the unprivileged user with spoofed sudo provenance injected
# AFTER any privilege drop, so even the root-runner can test the euid gate.
as_user_spoof_sudo() {
  local args
  args=(
    "HOME=$ACTOR_HOME"
    "BACKMUX_TEST_SYSTEM_STATE_DIR=$BACKMUX_TEST_SYSTEM_STATE_DIR"
    "PATH=$PATH"
    "SUDO_UID=0" "SUDO_GID=0" "SUDO_USER=root"
  )
  [ "${BACKMUX_BOOT_ID_PATH+x}" = x ] && args+=("BACKMUX_BOOT_ID_PATH=$BACKMUX_BOOT_ID_PATH")
  if [ "$USER_ACTOR_NEEDS_SUDO" -eq 1 ]; then
    "$SUDO_BIN" -n -u "$TEST_USER" env "${args[@]}" "$@"
  else
    env "${args[@]}" "$@"
  fi
}

root_safe_backmux_copy() {
  local name="$1" dir path
  [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] || return 1
  ROOT_SAFE_BACKMUX_DIR="/usr/local/lib/backmux-test-$$"
  dir="$ROOT_SAFE_BACKMUX_DIR/$(basename "$TEST_ROOT")"
  path="$dir/$name"
  as_root mkdir -p "$dir" || return 1
  as_root chown 0:0 "$ROOT_SAFE_BACKMUX_DIR" "$dir" || return 1
  as_root chmod 755 "$ROOT_SAFE_BACKMUX_DIR" "$dir" || return 1
  as_root cp "$BACKMUX_TEST_REAL_BIN" "$path" || return 1
  as_root chown 0:0 "$path" || return 1
  as_root chmod 755 "$path" || return 1
  printf '%s\n' "$path"
}

test_system_store_directory_modes() {
  [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] || skip "no root actor"
  local id d mode
  id=$(as_root "$BACKMUX_TEST_REAL_BIN" -d true 2>&1 | extract_id)
  [ -n "$id" ] || return 1
  for d in runs logs console; do
    mode=$(root_file_mode "$BACKMUX_TEST_SYSTEM_STATE_DIR/$d") || return 1
    [ "$mode" = 700 ] || { echo "$d/ mode=$mode (want 700 -- private state would be world-visible)" >&2; return 1; }
  done
  mode=$(root_file_mode "$BACKMUX_TEST_SYSTEM_STATE_DIR") || return 1
  [ "$mode" = 755 ] || { echo "base mode=$mode (want 755)" >&2; return 1; }
  mode=$(root_file_mode "$BACKMUX_TEST_SYSTEM_STATE_DIR/public") || return 1
  [ "$mode" = 755 ]
}

test_system_store_tightens_preexisting_loose_dir() {
  [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] || skip "no root actor"
  local id mode
  as_root mkdir -p "$BACKMUX_TEST_SYSTEM_STATE_DIR/runs" || return 1
  as_root chmod 0777 "$BACKMUX_TEST_SYSTEM_STATE_DIR/runs" || return 1
  id=$(as_root "$BACKMUX_TEST_REAL_BIN" -d true 2>&1 | extract_id)
  [ -n "$id" ] || return 1
  mode=$(root_file_mode "$BACKMUX_TEST_SYSTEM_STATE_DIR/runs") || return 1
  [ "$mode" = 700 ] || { echo "pre-existing loose runs/ not tightened: mode=$mode" >&2; return 1; }
}

test_system_store_refuses_symlinked_critical_dirs() {
  [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] || skip "no root actor"
  local old_store name root state target rc mode
  old_store="$BACKMUX_TEST_SYSTEM_STATE_DIR"
  for name in base runs logs console public; do
    root="$TEST_ROOT/syslink-$name"
    state="$root/state"
    target="$root/target"
    as_root mkdir -p "$root" "$target" || return 1
    as_root chmod 0777 "$target" || return 1
    if [ "$name" = base ]; then
      as_root rm -rf "$state" || return 1
      as_root ln -s "$target" "$state" || return 1
    else
      as_root mkdir -p "$state" || return 1
      case "$name" in
        public) as_root mkdir -p "$state/runs" "$state/logs" "$state/console" || return 1 ;;
        console) as_root mkdir -p "$state/runs" "$state/logs" || return 1 ;;
        logs) as_root mkdir -p "$state/runs" || return 1 ;;
      esac
      as_root ln -s "$target" "$state/$name" || return 1
    fi
    BACKMUX_TEST_SYSTEM_STATE_DIR="$state"
    export BACKMUX_TEST_SYSTEM_STATE_DIR
    set +e
    as_root "$BACKMUX_TEST_REAL_BIN" -d true >/dev/null 2>"$TEST_ROOT/syslink-$name.err"
    rc=$?
    set -e
    BACKMUX_TEST_SYSTEM_STATE_DIR="$old_store"
    export BACKMUX_TEST_SYSTEM_STATE_DIR
    [ "$rc" -ne 0 ] || { echo "system store accepted symlinked $name directory" >&2; return 1; }
    mode=$(root_file_mode "$target") || return 1
    [ "$mode" = 777 ] || { echo "symlink target for $name was chmod-followed: mode=$mode" >&2; return 1; }
  done
}

test_system_store_artifacts_owned_by_root() {
  [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] || skip "no root actor"
  local id owner record log
  id=$(as_root "$BACKMUX_TEST_REAL_BIN" -d true 2>&1 | extract_id)
  [ -n "$id" ] || return 1
  record=$(root_record_path "$id" "$BACKMUX_TEST_SYSTEM_STATE_DIR/runs") || return 1
  log=$(root_log_path "$id" "$BACKMUX_TEST_SYSTEM_STATE_DIR/logs") || return 1
  owner=$(root_file_owner "$record") || return 1
  [ "$owner" = "0:0" ] || { echo "record owner=$owner (want 0:0)" >&2; return 1; }
  owner=$(root_file_owner "$log") || return 1
  [ "$owner" = "0:0" ] || { echo "log owner=$owner (want 0:0)" >&2; return 1; }
}

test_nonroot_ignores_spoofed_sudo_provenance() {
  local out id json
  out=$(as_user_spoof_sudo "$BACKMUX_TEST_REAL_BIN" -d true 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  json=$(record_path "$id" "$ACTOR_HOME/.local/state/backmux") || true
  [ -e "$json" ] || { echo "spoofed-SUDO run did not land in the user store" >&2; return 1; }
  ! root_record_exists "$id" "$BACKMUX_TEST_SYSTEM_STATE_DIR/runs" || { echo "spoofed SUDO_* escalated into the system store" >&2; return 1; }
  if grep -q '"invoked_via_sudo": true' "$json" 2>/dev/null; then
    echo "spoofed SUDO_* was trusted by a non-root process" >&2
    return 1
  fi
}


test_signal_refuses_tampered_pgid() {
  local out id rec rc
  out=$("$BACKMUX_TEST_BIN" -d /bin/sleep 300 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || return 1
  rec=$(record_path "$id") || return 1
  # Reject invalid PGIDs before kill(-pgid): 0 targets the caller's process
  # group and -1 broadcasts to permitted processes. The record is rejected,
  # so stop returns 5 and leaves the actual process untouched.
  sed -i.bak 's/"pgid":[[:space:]]*[0-9][0-9]*/"pgid":1/' "$rec" || return 1
  set +e; "$BACKMUX_TEST_BIN" stop "$id" >/dev/null 2>&1; rc=$?; set -e
  mv "$rec.bak" "$rec" 2>/dev/null || true
  "$BACKMUX_TEST_BIN" stop "$id" >/dev/null 2>&1 || true
  [ "$rc" -eq 5 ] || { echo "stop on tampered pgid<=1: rc=$rc (want 5 refused)" >&2; return 1; }
}

test_public_index_write_rollback() {
  [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] || skip "no root actor"
  local rc pids leftover
  set +e
  BACKMUX_TEST_FAIL_PUBLIC_INDEX_WRITE=1 as_root "$BACKMUX_TEST_REAL_BIN" -d bash -c 'exec -a backmux_pubidx_test sleep 60' >/dev/null 2>&1
  rc=$?
  set -e
  [ "$rc" -eq 1 ] || { echo "public-index rollback start: rc=$rc (want 1)" >&2; return 1; }
  # The rollback SIGKILLs the group; poll for its disappearance instead of
  # sampling one instant. A genuine leak survives the whole window.
  local rb_tries=0
  while :; do
    pids=$(ps -eo pid=,args= | awk '/backmux_pubidx_test/ && !/awk/ {print $1}')
    [ -z "$pids" ] && break
    rb_tries=$((rb_tries + 1))
    [ "$rb_tries" -lt 20 ] || { echo "leaked process after public-index rollback" >&2; return 1; }
    sleep 0.1
  done
  leftover=$(as_root sh -c 'ls "$1"/runs/*.json "$1"/public/*.json 2>/dev/null' sh "$BACKMUX_TEST_SYSTEM_STATE_DIR" 2>/dev/null || true)
  [ -z "$leftover" ] || { echo "leftover state after rollback: $leftover" >&2; return 1; }
}

test_quiet_suppresses_banner_keeps_id() {
  local out id
  out=$("$BACKMUX_TEST_BIN" --quiet -d /bin/sleep 300 2>"$TEST_ROOT/q.err") || return 1
  id=$(printf '%s\n' "$out" | sed -n '/^[0-9a-f]\{12\}$/p')
  [ -n "$id" ] || { echo "no id from --quiet start" >&2; return 1; }
  [ "$out" = "$id" ] || { echo "--quiet stdout is not the bare 12-hex id: [$out]" >&2; return 1; }
  [ ! -s "$TEST_ROOT/q.err" ] || { echo "--quiet start wrote to stderr:" >&2; cat "$TEST_ROOT/q.err" >&2; return 1; }
  "$BACKMUX_TEST_BIN" --quiet stop "$id" >/dev/null 2>"$TEST_ROOT/q2.err" || return 1
  [ ! -s "$TEST_ROOT/q2.err" ] || { echo "--quiet stop wrote to stderr" >&2; return 1; }
}

test_run_id_prefix_resolution() {
  local out id pgid pfx got
  out=$("$BACKMUX_TEST_BIN" -d sleep 300 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  pgid=$(record_pgid "$id")
  [ -n "$id" ] && [ -n "$pgid" ] || return 1
  pfx=$(printf '%s' "$id" | cut -c1-4)
  got=$("$BACKMUX_TEST_BIN" stop --print "$pfx") || { echo "id-prefix did not resolve" >&2; return 1; }
  [ "$got" = "kill -TERM -- -$pgid" ] || { echo "prefix resolved to wrong run: [$got]" >&2; return 1; }
  "$BACKMUX_TEST_BIN" stop "$id" >/dev/null 2>&1 || true
}


test_misc_action_guards() {
  local rc
  set +e; "$BACKMUX_TEST_BIN" --console end deadbeef >/dev/null 2>"$TEST_ROOT/c.err"; rc=$?; set -e
  [ "$rc" -eq 1 ] || { echo "--console end: rc=$rc (want 1)" >&2; return 1; }
  grep -q -- "--console is for launching a process; it does not apply to 'backmux end'" "$TEST_ROOT/c.err" || { cat "$TEST_ROOT/c.err" >&2; return 1; }
  set +e; "$BACKMUX_TEST_BIN" help bogustopic >/dev/null 2>"$TEST_ROOT/h.err"; rc=$?; set -e
  [ "$rc" -eq 1 ] || { echo "help bogustopic: rc=$rc (want 1)" >&2; return 1; }
  grep -q 'unknown help topic' "$TEST_ROOT/h.err" || { cat "$TEST_ROOT/h.err" >&2; return 1; }
  # -l is now the --live filter, not the legacy --iso surface: list renders only
  # the Docker-shaped table, never the old STARTED_AT ISO header.
  "$BACKMUX_TEST_BIN" list -l >"$TEST_ROOT/l.out" 2>&1 || true
  ! grep -q 'STARTED_AT' "$TEST_ROOT/l.out" || { echo "list still emits the legacy ISO header" >&2; cat "$TEST_ROOT/l.out" >&2; return 1; }
}


test_owned_command_exact_arity() {
  local rc
  set +e; "$BACKMUX_TEST_BIN" tail deadbeef extra >/dev/null 2>"$TEST_ROOT/tail-extra.err"; rc=$?; set -e
  [ "$rc" -eq 1 ] || { echo "tail extra: rc=$rc (want 1)" >&2; return 1; }
  grep -q 'usage: backmux tail <target>' "$TEST_ROOT/tail-extra.err" || { cat "$TEST_ROOT/tail-extra.err" >&2; return 1; }

  set +e; "$BACKMUX_TEST_BIN" console deadbeef extra >/dev/null 2>"$TEST_ROOT/console-extra.err"; rc=$?; set -e
  [ "$rc" -eq 1 ] || { echo "console extra: rc=$rc (want 1)" >&2; return 1; }
  grep -q 'usage: backmux console <target>' "$TEST_ROOT/console-extra.err" || { cat "$TEST_ROOT/console-extra.err" >&2; return 1; }

  set +e; "$BACKMUX_TEST_BIN" purge deadbeef extra >/dev/null 2>"$TEST_ROOT/prune-extra.err"; rc=$?; set -e
  [ "$rc" -eq 1 ] || { echo "purge extra: rc=$rc (want 1)" >&2; return 1; }
  grep -q 'usage: backmux purge' "$TEST_ROOT/prune-extra.err" || { cat "$TEST_ROOT/prune-extra.err" >&2; return 1; }

  set +e; "$BACKMUX_TEST_BIN" tail --all deadbeef >/dev/null 2>"$TEST_ROOT/tail-all.err"; rc=$?; set -e
  [ "$rc" -eq 1 ] || { echo "tail --all: rc=$rc (want 1)" >&2; return 1; }
  grep -q 'usage: backmux tail <target>' "$TEST_ROOT/tail-all.err" || { cat "$TEST_ROOT/tail-all.err" >&2; return 1; }

  "$BACKMUX_TEST_BIN" prune >/dev/null || { echo "prune with zero targets should remain valid" >&2; return 1; }
}


test_print_over_all_and_multiple() {
  local id1 id2 pgid1 pgid2 out
  id1=$("$BACKMUX_TEST_BIN" -d sleep 60 2>&1 | extract_id) || return 1
  id2=$("$BACKMUX_TEST_BIN" -d sleep 60 2>&1 | extract_id) || return 1
  pgid1=$(record_pgid "$id1"); pgid2=$(record_pgid "$id2")
  [ -n "$pgid1" ] && [ -n "$pgid2" ] || return 1
  out=$("$BACKMUX_TEST_BIN" stop --print "$id1" "$id2") || return 1
  printf '%s\n' "$out" | grep -qF "kill -TERM -- -$pgid1" && printf '%s\n' "$out" | grep -qF "kill -TERM -- -$pgid2" || { echo "explicit multi --print missing a pgid" >&2; return 1; }
  "$BACKMUX_TEST_BIN" stop "$id1" "$id2" >/dev/null 2>&1 || true
}

# ---------------------------------------------------------------------------
# P1 contract-gap pins (reconstruction audit 2026-07-20). Each test pins a
# documented identity/SPEC behavior that previously had zero coverage.
# ---------------------------------------------------------------------------

# G1: --env-file feeds the recipe env (blank/comment lines skipped) without
# touching backmux's own environment.
test_env_file_populates_recipe_env() {
  local out id store fake envfile record log
  store="$HOME/.local/state/backmux"
  fake="$TEST_ROOT/envfile-home"
  mkdir -p "$fake" || return 1
  envfile="$TEST_ROOT/recipe.env"
  cat >"$envfile" <<EOF

# comment lines and blank lines are skipped
BACKMUX_EF_ONE=alpha
HOME=$fake
BACKMUX_EF_TWO=beta
EOF
  out=$("$BACKMUX_TEST_BIN" -d --env-file "$envfile" -- /bin/sh -c 'echo "ef:$BACKMUX_EF_ONE:$BACKMUX_EF_TWO home:$HOME"' 2>&1) || { printf '%s\n' "$out" >&2; return 1; }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  record=$(record_path "$id" "$store") || { echo "--env-file HOME relocated the record store" >&2; return 1; }
  [ ! -d "$fake/.local/state/backmux" ] || { echo "--env-file leaked into backmux's own environment" >&2; return 1; }
  record_ended_soon "$id" || return 1
  log=$(log_path "$id" "$store") || return 1
  grep -q "ef:alpha:beta home:$fake" "$log" || { cat "$log" >&2; return 1; }
  # The file's assignments are recipe data in the record; comments are not.
  grep -q '"BACKMUX_EF_ONE=alpha"' "$record" || { cat "$record" >&2; return 1; }
  grep -q '"BACKMUX_EF_TWO=beta"' "$record" || { cat "$record" >&2; return 1; }
  ! grep -q 'comment lines' "$record" || { cat "$record" >&2; return 1; }
}


# G10: identity 'end the process politely: TERM, then KILL' — pinned for a plain
# (non-console) process; before this only the console path pinned escalation.
test_end_plain_call_escalates_to_kill() {
  local out id record pgid ok _
  out=$("$BACKMUX_TEST_BIN" -dw -- /bin/sh -c 'trap "" TERM HUP; while :; do sleep 30; done' 2>&1) || { printf '%s\n' "$out" >&2; return 1; }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  record=$(record_path "$id") || return 1
  pgid=$(record_pgid "$id") || return 1
  [ -n "$pgid" ] || return 1
  "$BACKMUX_TEST_BIN" end "$id" >/dev/null || return 1
  pgid_terminated "$pgid" || { echo "plain group $pgid survived end escalation" >&2; return 1; }
  record_ended_soon "$id" || { cat "$record" >&2; return 1; }
  ok=0
  for _ in $(seq 1 50); do
    grep -q '"exit_code": 137' "$record" && { ok=1; break; }
    sleep 0.1
  done
  [ "$ok" -eq 1 ] || { echo "record did not reach exit_code 137:" >&2; cat "$record" >&2; return 1; }
  grep -q '"term_signal": 9' "$record" || { cat "$record" >&2; return 1; }
}

# G11: SPEC safety invariant — when the leader is gone, signals reach the group
# via the recorded pgid+sid within the same boot, never fail on the dead leader.
test_signal_delivers_to_group_after_leader_exit() {
  local out id pid pgid waiter children p _
  out=$("$BACKMUX_TEST_BIN" -d bash -c 'sleep 300 & sleep 301 & exit 0' 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || return 1
  pgid=$(record_pgid "$id")
  pid=$(sed -n 's/.*"pid": \([0-9]*\).*/\1/p' "$(record_path "$id")" | head -n1)
  [ -n "$pgid" ] && [ -n "$pid" ] || return 1
  sleep 0.3
  children=$(ps -eo pid=,pgid=,args= | awk -v g="$pgid" '$2==g && $1!=g && $3 ~ /^sleep$/ {print $1}')
  [ -n "$children" ] || { echo "no children found in group $pgid" >&2; return 1; }
  # Wait until the leader pid is fully gone (exited and reaped), so end must
  # match the group by its recorded pgid+sid alone. If the waiter still holds
  # the leader as a zombie, remove the waiter so init collects it.
  for _ in $(seq 1 50); do
    kill -0 "$pid" 2>/dev/null || break
    sleep 0.1
  done
  if kill -0 "$pid" 2>/dev/null; then
    waiter=$(ps -o ppid= -p "$pid" 2>/dev/null | tr -d ' ' || true)
    [ -n "$waiter" ] && [ "$waiter" -gt 1 ] && kill -9 "$waiter" 2>/dev/null || true
    for _ in $(seq 1 50); do
      kill -0 "$pid" 2>/dev/null || break
      sleep 0.1
    done
  fi
  ! kill -0 "$pid" 2>/dev/null || { echo "leader $pid never fully reaped" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end "$id" >/dev/null || { echo "end failed against a leader-gone group" >&2; return 1; }
  for p in $children; do
    pid_dead_enough "$p" || { echo "child $p survived end after leader exit" >&2; return 1; }
  done
}

# G14: identity — `backmux attach <target>` is the primary spelling (console the
# alias); it round-trips bytes and tees to the log exactly like console.
test_attach_verb_matches_console() {
  local out id logf out2 id2 rc
  "$BACKMUX_TEST_BIN" help attach >"$TEST_ROOT/attach-help.out" || return 1
  grep -q 'usage: backmux attach <target>' "$TEST_ROOT/attach-help.out" || { cat "$TEST_ROOT/attach-help.out" >&2; return 1; }
  out=$("$BACKMUX_TEST_BIN" --console /bin/sh -c 'read line; echo "attach:$line"' 2>&1) || { printf '%s\n' "$out" >&2; return 1; }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  logf="$TEST_ROOT/attach.log"
  # the program ends after the line: attach exits 8 ("the process ended")
  { printf 'ping\n' | "$BACKMUX_TEST_BIN" attach "$id" >"$TEST_ROOT/attach.out" 2>"$TEST_ROOT/attach.err" || [ $? -eq 8 ]; } || {
    cat "$TEST_ROOT/attach.out" "$TEST_ROOT/attach.err" >&2
    return 1
  }
  grep -q 'attach:ping' "$TEST_ROOT/attach.out" || { cat "$TEST_ROOT/attach.out" >&2; return 1; }
  "$BACKMUX_TEST_BIN" logs "$id" >"$logf" || return 1
  grep -q 'attach:ping' "$logf" || { cat "$logf" >&2; return 1; }
  # attach on a plain process reports 'has no console', like console.
  out2=$("$BACKMUX_TEST_BIN" -d sleep 30 2>&1) || return 1
  id2=$(printf '%s\n' "$out2" | extract_id)
  [ -n "$id2" ] || return 1
  # (exit 10: the process exists but has no console - the wrong kind of process)
  rc=0; "$BACKMUX_TEST_BIN" attach "$id2" >/dev/null 2>"$TEST_ROOT/attach-none.err" || rc=$?
  [ "$rc" -eq 10 ] || { echo "attach without a console exited $rc (want 10)" >&2; return 1; }
  grep -q 'has no console' "$TEST_ROOT/attach-none.err" || { cat "$TEST_ROOT/attach-none.err" >&2; return 1; }
  "$BACKMUX_TEST_BIN" stop "$id2" >/dev/null || return 1
}

# G19: identity — 'plain output automatically when not a TTY': bare backmux logs
# piped away dumps the raw log bytes, no viewer chrome, rc 0.
test_logs_non_tty_auto_plain() {
  local out id
  out=$("$BACKMUX_TEST_BIN" -d -- /bin/sh -c 'printf "auto-plain-1\nauto-plain-2\n"' 2>&1) || { printf '%s\n' "$out" >&2; return 1; }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  record_ended_soon "$id" || return 1
  "$BACKMUX_TEST_BIN" logs "$id" </dev/null >"$TEST_ROOT/auto-plain.out" 2>"$TEST_ROOT/auto-plain.err" || {
    cat "$TEST_ROOT/auto-plain.err" >&2
    return 1
  }
  printf 'auto-plain-1\nauto-plain-2\n' >"$TEST_ROOT/auto-plain.want"
  diff -u "$TEST_ROOT/auto-plain.want" "$TEST_ROOT/auto-plain.out" || { echo "non-TTY logs output is not the raw log bytes" >&2; return 1; }
}

# G24: identity — `backmux list -u/--user`: your personal processes only, even under
# sudo (the invoking user's store, never root's), no global/redacted rows.
test_list_user_scope_only_personal() {
  [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] || skip "root actor unavailable"
  local uout uid_call gout gid_call
  uout=$("$BACKMUX_TEST_BIN" -d --name personal_scope sleep 300 2>&1) || return 1
  uid_call=$(printf '%s\n' "$uout" | extract_id)
  [ -n "$uid_call" ] || { printf '%s\n' "$uout" >&2; return 1; }
  gout=$(as_root "$BACKMUX_TEST_REAL_BIN" -d --name global_scope sleep 300 2>&1) || return 1
  gid_call=$(printf '%s\n' "$gout" | extract_id)
  [ -n "$gid_call" ] || { printf '%s\n' "$gout" >&2; return 1; }
  # Under sudo, -u lists the invoking user's ledger only.
  as_sudo_from_user "$BACKMUX_TEST_REAL_BIN" list all -u >"$TEST_ROOT/sudo-list-u.out" 2>&1 || return 1
  grep -Eq "^$uid_call[[:space:]]+$TEST_USER[[:space:]].*personal_scope$" "$TEST_ROOT/sudo-list-u.out" || { cat "$TEST_ROOT/sudo-list-u.out" >&2; return 1; }
  ! grep -q "$gid_call" "$TEST_ROOT/sudo-list-u.out" || { echo "sudo list -u leaked a global process" >&2; cat "$TEST_ROOT/sudo-list-u.out" >&2; return 1; }
  ! grep -q 'hidden' "$TEST_ROOT/sudo-list-u.out" || { echo "sudo list -u carried redacted rows" >&2; cat "$TEST_ROOT/sudo-list-u.out" >&2; return 1; }
  # Long spelling matches.
  as_sudo_from_user "$BACKMUX_TEST_REAL_BIN" list all --user >"$TEST_ROOT/sudo-list-user.out" 2>&1 || return 1
  grep -Eq "^$uid_call[[:space:]]+$TEST_USER[[:space:]].*personal_scope$" "$TEST_ROOT/sudo-list-user.out" || { cat "$TEST_ROOT/sudo-list-user.out" >&2; return 1; }
  # As a plain user, -u excludes the global projection that -a includes.
  "$BACKMUX_TEST_BIN" list all -a >"$TEST_ROOT/user-list-a.out" 2>&1 || return 1
  grep -q "$gid_call" "$TEST_ROOT/user-list-a.out" || { echo "list -a fixture missing the global process" >&2; cat "$TEST_ROOT/user-list-a.out" >&2; return 1; }
  "$BACKMUX_TEST_BIN" list all -u >"$TEST_ROOT/user-list-u.out" 2>&1 || return 1
  grep -Eq "^$uid_call[[:space:]]" "$TEST_ROOT/user-list-u.out" || { cat "$TEST_ROOT/user-list-u.out" >&2; return 1; }
  ! grep -q "$gid_call" "$TEST_ROOT/user-list-u.out" || { echo "user list -u leaked a global process" >&2; cat "$TEST_ROOT/user-list-u.out" >&2; return 1; }
  as_root "$BACKMUX_TEST_REAL_BIN" stop "system:$gid_call" >/dev/null 2>&1 || true
}

# G25: identity — prune and drop are purge's other names: the sweep, which
# takes no process names (removing one is delete, or rm).
test_drop_alias_matches_prune() {
  local out1 out2 id1 id2 store rc
  out1=$("$BACKMUX_TEST_BIN" -d true 2>&1) || return 1
  out2=$("$BACKMUX_TEST_BIN" -d true 2>&1) || return 1
  id1=$(printf '%s\n' "$out1" | extract_id)
  id2=$(printf '%s\n' "$out2" | extract_id)
  [ -n "$id1" ] && [ -n "$id2" ] || return 1
  store="$HOME/.local/state/backmux"
  record_ended_soon "$id1" || return 1
  record_ended_soon "$id2" || return 1
  "$BACKMUX_TEST_BIN" help drop >"$TEST_ROOT/drop-help.out" || return 1
  grep -q 'usage: backmux purge' "$TEST_ROOT/drop-help.out" || { cat "$TEST_ROOT/drop-help.out" >&2; return 1; }
  rc=0; "$BACKMUX_TEST_BIN" drop "$id1" >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 1 ] && record_exists "$id1" "$store" || { echo "drop took a process name: rc=$rc" >&2; return 1; }
  "$BACKMUX_TEST_BIN" manager unprotect "$id1" session && "$BACKMUX_TEST_BIN" manager unprotect "$id1" log || return 1
  "$BACKMUX_TEST_BIN" manager unprotect "$id2" session || return 1
  "$BACKMUX_TEST_BIN" drop >/dev/null 2>&1 || return 1
  ! record_exists "$id1" "$store" && ! log_exists "$id1" "$store" || { echo "sweeping drop left artifacts of $id1" >&2; return 1; }
  ! record_exists "$id2" "$store" || { echo "sweeping drop kept an ended process" >&2; return 1; }
}

# G35: SPEC — a public entry whose private record is gone is an orphan;
# a root purge of the global store sweeps it so no view can resurrect it.
# Root's plain -d leaves nothing behind either: no waiter rewrites the public
# entry at exit, so other users' list looks at the process's process group
# (anyone can) instead of trusting the entry's "running" hint.
test_global_plain_d_seen_live_by_users() {
  [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] || skip "root actor unavailable"
  local id public pid parent
  id=$(as_root "$BACKMUX_TEST_REAL_BIN" -d --name globald -- sleep 300 2>/dev/null | extract_id) || return 1
  [ -n "$id" ] || return 1
  public=$(record_path "$id" "$BACKMUX_TEST_SYSTEM_STATE_DIR/public") || return 1
  pid=$(sed -n 's/.*"pid": \([0-9]*\).*/\1/p' "$public" | head -n1)
  [ -n "$pid" ] || { cat "$public" >&2; return 1; }
  parent=$(ps -o ppid= -p "$pid" | tr -d ' ')
  ! is_backmux_process "$parent" || { echo "root -d left a backmux process" >&2; return 1; }
  "$BACKMUX_TEST_BIN" list all -s | grep -Eq "Running .* globald$" || { "$BACKMUX_TEST_BIN" list all -s >&2; return 1; }
  as_root kill -KILL "$pid" || return 1
  sleep 0.3
  grep -q '"state_hint": "running"' "$public" || { echo "something rewrote the public entry" >&2; return 1; }
  ! "$BACKMUX_TEST_BIN" list all -s | grep -Eq "Running .* globald$" || { echo "a dead global process still listed as running" >&2; return 1; }
  "$BACKMUX_TEST_BIN" list all -s | grep -Eq "Exited .* globald$" || { "$BACKMUX_TEST_BIN" list all -s >&2; return 1; }
  ! "$BACKMUX_TEST_BIN" list all -s -l | grep -q " globald$" || { echo "list --live showed a dead global process" >&2; return 1; }
  as_root "$BACKMUX_TEST_REAL_BIN" delete globald >/dev/null 2>&1 || true
}

test_orphan_public_entry_swept() {
  [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] || skip "root actor unavailable"
  local out id json public_json ok _
  out=$(as_root "$BACKMUX_TEST_REAL_BIN" -dw true 2>&1) || return 1
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  json=$(root_record_path "$id" "$BACKMUX_TEST_SYSTEM_STATE_DIR/runs") || return 1
  public_json=$(record_path "$id" "$BACKMUX_TEST_SYSTEM_STATE_DIR/public") || return 1
  ok=0
  for _ in $(seq 1 50); do
    as_root grep -q '"state": "exited"' "$json" && { ok=1; break; }
    sleep 0.1
  done
  [ "$ok" -eq 1 ] || { echo "global process never marked exited" >&2; return 1; }
  # Simulate the orphan: the private record vanishes, the projection stays.
  as_root rm -f "$json" || return 1
  [ -f "$public_json" ] || { echo "public entry disappeared before the sweep" >&2; return 1; }
  as_root "$BACKMUX_TEST_REAL_BIN" purge -s >/dev/null 2>&1 || return 1
  [ ! -e "$public_json" ] || { echo "orphan public entry survived sudo backmux purge" >&2; cat "$public_json" >&2; return 1; }
  # No view resurrects it.
  "$BACKMUX_TEST_BIN" list all -a >"$TEST_ROOT/orphan-list.out" 2>&1 || return 1
  ! grep -q "^$id" "$TEST_ROOT/orphan-list.out" || { echo "swept orphan still listed" >&2; cat "$TEST_ROOT/orphan-list.out" >&2; return 1; }
}

# G37: parity — `--restart unless-stopped` restarts crashes, but `backmux end`
# stops the loop for good and records the term status.
test_restart_unless_stopped() {
  local out id count record _
  out=$("$BACKMUX_TEST_BIN" -d --restart unless-stopped --restart-delay 0 -- /bin/sh -c 'mkdir -p "$HOME"; echo attempt >> "$HOME/us-count"; c=$(wc -l < "$HOME/us-count"); c=$((c)); [ "$c" -lt 3 ] && exit 7; sleep 60' 2>&1) || {
    printf '%s\n' "$out" >&2
    return 1
  }
  id=$(printf '%s\n' "$out" | extract_id)
  [ -n "$id" ] || { printf '%s\n' "$out" >&2; return 1; }
  for _ in $(seq 1 50); do
    count=$(wc -l <"$HOME/us-count" 2>/dev/null || echo 0)
    count=$((count))
    [ "$count" -ge 3 ] && break
    sleep 0.1
  done
  [ "$count" -eq 3 ] || { echo "unless-stopped attempts: $count (want 3)" >&2; "$BACKMUX_TEST_BIN" logs "$id" --plain -n 50 >&2 || true; return 1; }
  "$BACKMUX_TEST_BIN" inspect "$id" >"$TEST_ROOT/unless-stopped.json" || return 1
  grep -q '"restart": "unless-stopped"' "$TEST_ROOT/unless-stopped.json" || { cat "$TEST_ROOT/unless-stopped.json" >&2; return 1; }
  # The third attempt is now sleeping; end must bring it down and stay down.
  "$BACKMUX_TEST_BIN" end "$id" >/dev/null || return 1
  record_ended_soon "$id" || { echo "ended unless-stopped process never marked exited" >&2; return 1; }
  record=$(record_path "$id") || return 1
  grep -q '"term_signal": ' "$record" || { cat "$record" >&2; return 1; }
  sleep 1
  count=$(wc -l <"$HOME/us-count" 2>/dev/null || echo 0)
  count=$((count))
  [ "$count" -eq 3 ] || { echo "unless-stopped restarted after backmux end: attempts=$count" >&2; return 1; }
  "$BACKMUX_TEST_BIN" list all -a | grep -Eq "^$id[[:space:]].*Exited" || { "$BACKMUX_TEST_BIN" list all -a >&2; return 1; }
}

# backmux msg: a process messages another; the header names the sender's process and
# how to reply, a sender outside any managed process is said to be, and newlines are
# flattened when there is no bracketed paste.
test_msg_between_calls() {
  "$BACKMUX_TEST_BIN" -dt --name lead -- /bin/sh -c 'stty -echo; echo lead-ready; while IFS= read -r l; do printf "LEAD GOT: %s\n" "$l"; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait lead --match lead-ready --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" resize lead 200 24 || return 1 # headers stay on one line
  # The sender runs in a new session, as agent harnesses run tool commands:
  # it is still named by its process.
  if command -v setsid >/dev/null 2>&1; then
    "$BACKMUX_TEST_BIN" -dt --name worker -- /bin/sh -c "setsid \"$BACKMUX_TEST_REAL_BIN\" msg lead 'task done'; sleep 30" >/dev/null || return 1
  else
    "$BACKMUX_TEST_BIN" -dt --name worker -- /bin/sh -c "\"$BACKMUX_TEST_REAL_BIN\" msg lead 'task done'; sleep 30" >/dev/null || return 1
  fi
  "$BACKMUX_TEST_BIN" wait lead --match 'LEAD GOT' --timeout 10000 || { "$BACKMUX_TEST_BIN" peek lead >&2; return 1; }
  "$BACKMUX_TEST_BIN" peek lead | grep -Eq '^LEAD GOT: \[msg from worker; reply: backmux msg worker "\.\.\."\] task done$' || { "$BACKMUX_TEST_BIN" peek lead >&2; return 1; }
  # --received is the process's history: by id, the sender and the full text.
  local mid
  mid=$("$BACKMUX_TEST_BIN" msg lead --received | awk '/task done$/ {print $1; exit}')
  [ -n "$mid" ] || { "$BACKMUX_TEST_BIN" msg lead --received >&2; return 1; }
  "$BACKMUX_TEST_BIN" msg lead --received "$mid" >"$TEST_ROOT/recv.out" || { echo "no record of delivered message $mid" >&2; return 1; }
  grep -qx 'from: worker' "$TEST_ROOT/recv.out" && grep -qx 'task done' "$TEST_ROOT/recv.out" || { cat "$TEST_ROOT/recv.out" >&2; return 1; }
  if "$BACKMUX_TEST_BIN" msg lead --received 000000 >/dev/null 2>&1; then echo "--received found an id never delivered" >&2; return 1; fi
  BACKMUX_ID="$("$BACKMUX_TEST_BIN" inspect lead | sed -n 's/^  "id": "\(.*\)",$/\1/p')" "$BACKMUX_TEST_BIN" msg --received "$mid" | grep -qx 'task done' || { echo "--received without a target did not read the current process" >&2; return 1; }
  # A sender named by its process's name is that process: the header is addressing.
  BACKMUX_ID= BACKMUX_NAME=worker "$BACKMUX_TEST_BIN" msg lead 'by name' || return 1
  "$BACKMUX_TEST_BIN" wait lead --match 'by name' --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" peek lead | grep -Eq '^LEAD GOT: \[msg from worker; reply: backmux msg worker "\.\.\."\] by name$' || { "$BACKMUX_TEST_BIN" peek lead >&2; return 1; }
  "$BACKMUX_TEST_BIN" msg lead --received | grep -Eq '^[0-9a-f]{6} .* worker +by name$' || { "$BACKMUX_TEST_BIN" msg lead --received >&2; return 1; }
  # msg prints the id it was delivered under
  mid=$(env -u BACKMUX_ID -u BACKMUX_NAME "$BACKMUX_TEST_BIN" msg lead "$(printf 'two\nlines')") || return 1
  "$BACKMUX_TEST_BIN" wait lead --match 'two lines' --timeout 5000 || { "$BACKMUX_TEST_BIN" peek lead >&2; return 1; }
  # from outside any managed process: the sender's own name, which it can be answered by
  "$BACKMUX_TEST_BIN" peek lead | grep -Eq '^LEAD GOT: \[msg from [a-z0-9_-]+; reply: backmux msg [a-z0-9_-]+ "\.\.\."\] two lines$' || { "$BACKMUX_TEST_BIN" peek lead >&2; return 1; }
  "$BACKMUX_TEST_BIN" msg lead --received "$mid" | grep -qx 'two' || { echo "msg printed no id --received knows" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end lead worker >/dev/null 2>&1 || true
}

# A sender's claim is only ever an id or a process name: one carrying a newline
# cannot write a line of its own into the receiver's .msgs log, and a corrupt
# record in the store does not crash the receiver's broker while it looks a
# claimed name up. And --received still reads a log past 1 MiB.
test_msg_claim_cannot_forge_or_crash() {
  "$BACKMUX_TEST_BIN" -dt --name lead -- /bin/sh -c 'stty -echo; echo lead-ready; while IFS= read -r l; do printf "LEAD GOT: %s\n" "$l"; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait lead --match lead-ready --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" resize lead 200 24 || return 1
  local store="$HOME/.local/state/backmux" lid lpath
  printf 'not json' >"$store/$(printf 'f%.0s' $(seq 12)).json"
  BACKMUX_ID= BACKMUX_NAME=nosuchcall "$BACKMUX_TEST_BIN" msg lead 'past a corrupt record' || return 1
  "$BACKMUX_TEST_BIN" wait lead --match 'past a corrupt record' --timeout 5000 || { "$BACKMUX_TEST_BIN" peek lead >&2; return 1; }
  BACKMUX_ID=$'x\nabcdef 1795129200 1 lead_agent' "$BACKMUX_TEST_BIN" msg lead 'forged' || return 1
  "$BACKMUX_TEST_BIN" wait lead --match 'forged' --timeout 5000 || { "$BACKMUX_TEST_BIN" peek lead >&2; return 1; }
  "$BACKMUX_TEST_BIN" peek lead | grep -Eq '^LEAD GOT: \[msg from outside backmux\] forged$' || { "$BACKMUX_TEST_BIN" peek lead >&2; return 1; }
  if "$BACKMUX_TEST_BIN" msg lead --received abcdef >/dev/null 2>&1; then echo "a forged claim wrote a line of its own" >&2; return 1; fi
  lid=$("$BACKMUX_TEST_BIN" inspect lead | sed -n 's/^  "id": "\(.*\)",$/\1/p')
  lpath="$store/$lid.msgs"
  # 1.2 MiB of earlier messages, then one more: --received still finds it.
  python3 -c 'import sys; open(sys.argv[1], "a").write(("000001 1795129200 0 - " + "61" * 600000 + "\n") * 1)' "$lpath" || return 1
  local mid
  mid=$(BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" msg lead 'after a big log') || return 1
  "$BACKMUX_TEST_BIN" wait lead --match 'after a big log' --timeout 5000 || return 1
  [ -n "$mid" ] || { "$BACKMUX_TEST_BIN" peek lead >&2; return 1; }
  "$BACKMUX_TEST_BIN" msg lead --received "$mid" | grep -qx 'after a big log' || { echo "--received lost a message past 1 MiB" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end lead >/dev/null 2>&1 || true
}

# A PNG too large to render safely is refused, not allocated (or wrapped on
# 32-bit targets).
test_peek_image_refuses_oversize() {
  "$BACKMUX_TEST_BIN" -dt --size 1000 1000 --name big -- /bin/sh -c 'echo big-ready; sleep 30' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait big --match big-ready --timeout 5000 || return 1
  W=$(actor_dir) || return 1
  local rc=0
  "$BACKMUX_TEST_BIN" peek big --image "$W/huge.png" --scale 4 2>"$W/err" || rc=$?
  [ "$rc" -eq 3 ] || { echo "expected exit 3, got $rc" >&2; cat "$W/err" >&2; return 1; }
  grep -q 'failed to write image' "$W/err" || { cat "$W/err" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end big >/dev/null 2>&1 || true
}

# A message cannot carry terminal controls: no Escape, carriage return,
# bracketed-paste end, or title sequence reaches the receiver - newlines and
# tabs still do.
test_msg_strips_control_characters() {
  "$BACKMUX_TEST_BIN" -dt --name ctl -- /bin/sh -c 'stty -echo; echo ctl-ready; while IFS= read -r l; do printf "GOT<%s>\n" "$l"; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait ctl --match ctl-ready --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" resize ctl 200 24 || return 1
  BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" msg ctl -- "$(printf 'one\033]0;HIJACK\007two\033[2Jthree\r')" || return 1
  "$BACKMUX_TEST_BIN" wait ctl --match 'three' --timeout 5000 || { "$BACKMUX_TEST_BIN" peek ctl >&2; return 1; }
  ! "$BACKMUX_TEST_BIN" peek ctl --json | grep -q '"title": "HIJACK"' || { echo "a message set the terminal title" >&2; return 1; }
  # whole sequences go, not just their ESC (no "]0;HIJACK" or "[2J" residue)
  "$BACKMUX_TEST_BIN" peek ctl | grep -q 'onetwothree>' || { "$BACKMUX_TEST_BIN" peek ctl >&2; return 1; }
  local mid
  mid=$("$BACKMUX_TEST_BIN" msg ctl --received | awk '{print $1; exit}')
  ! "$BACKMUX_TEST_BIN" msg ctl --received "$mid" | LC_ALL=C grep -q "$(printf '\033')" || { echo "--received printed an escape" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end ctl >/dev/null 2>&1 || true
}

# Only a verb's own value flags are split at '=': text after --, a flag's
# value, and msg text after -- reach the program as typed.
test_screen_verbs_keep_literal_eq_text() {
  "$BACKMUX_TEST_BIN" -dt --name eq -- /bin/sh -c 'stty -echo; echo eq-ready; while IFS= read -r l; do printf "GOT:%s\n" "$l"; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait eq --match eq-ready --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" resize eq 200 24 || return 1
  "$BACKMUX_TEST_BIN" send eq -- --foo=bar || return 1
  "$BACKMUX_TEST_BIN" send eq --enter || return 1
  "$BACKMUX_TEST_BIN" wait eq --match 'GOT:--foo=bar' --timeout=5000 || { "$BACKMUX_TEST_BIN" peek eq >&2; return 1; }
  "$BACKMUX_TEST_BIN" send eq --timeout=5000 --text --a=b --enter || return 1
  "$BACKMUX_TEST_BIN" wait eq --match 'GOT:--a=b' --timeout 5000 || { "$BACKMUX_TEST_BIN" peek eq >&2; return 1; }
  "$BACKMUX_TEST_BIN" send eq --paste '--p=q' --enter || return 1
  "$BACKMUX_TEST_BIN" wait eq --match 'GOT:--p=q' --timeout 5000 || { "$BACKMUX_TEST_BIN" peek eq >&2; return 1; }
  # A short value flag's value is taken as typed too.
  W=$(actor_dir) || return 1
  (cd "$W" && "$BACKMUX_TEST_BIN" peek eq -o "--odd=name.png") || { echo "peek -o did not take its value as typed" >&2; return 1; }
  [ -s "$W/--odd=name.png" ] || { echo "peek -o wrote no image" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send eq -k Enter || return 1
  BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" msg eq -- check --flag=1 || return 1
  "$BACKMUX_TEST_BIN" wait eq --match 'check --flag=1' --timeout 5000 || { "$BACKMUX_TEST_BIN" peek eq >&2; return 1; }
  "$BACKMUX_TEST_BIN" end eq >/dev/null 2>&1 || true
}

# An argument or -e value over 4 KiB survives list, the exit stamp, and redial.
test_long_argv_and_env_survive() {
  local big
  big=$(head -c 5000 /dev/zero | tr '\0' a)
  # -dw: the waiter stamps the exit, rewriting the record from what it read.
  "$BACKMUX_TEST_BIN" -dw --name longarg -e "BIG=$big" -- /bin/sh -c 'echo "len=${#BIG} arg=${#1}"' sh "$big" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait longarg --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" logs longarg | grep -q '^len=5000 arg=5000' || { echo "the process did not see its long values" >&2; return 1; }
  out_has '"exit_code": 0' "$BACKMUX_TEST_BIN" inspect longarg || { echo "no exit stamp to test" >&2; return 1; }
  "$BACKMUX_TEST_BIN" inspect longarg | grep -q "BIG=$big" || { echo "the exit stamp dropped the long env" >&2; return 1; }
  "$BACKMUX_TEST_BIN" longarg >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait longarg --timeout 5000 >/dev/null || return 1
  [ "$("$BACKMUX_TEST_BIN" logs longarg | grep -c '^len=5000 arg=5000')" -ge 2 ] || { echo "redial lost the long values" >&2; return 1; }
}

# Redialing an ended -dt process starts it detached again, as it first ran.
test_dt_redial_stays_detached() {
  "$BACKMUX_TEST_BIN" -dt --name dtr -- /bin/sh -c 'echo dtr-ran' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait dtr --exit --timeout 5000 >/dev/null || return 1
  local out
  out=$("$BACKMUX_TEST_BIN" dtr </dev/null 2>/dev/null) || return 1
  printf '%s\n' "$out" | grep -qE '^[0-9a-f]{12}$' || { echo "-dt redial did not detach: [$out]" >&2; return 1; }
}

# --tail TARGET follows that process's log - no PTY and no redial, so a running
# process is followed (not refused) and its recipe keeps its mode. A word that
# names no process is still a command to launch.
test_tail_flag_follows_a_calls_log() {
  "$BACKMUX_TEST_BIN" -dt --name ticker -- /bin/sh -c 'i=0; while [ $i -lt 6 ]; do echo "tick $i"; i=$((i+1)); sleep 0.3; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait ticker --match 'tick 1' --timeout 5000 >/dev/null || return 1
  local rc=0
  "$BACKMUX_TEST_BIN" --tail ticker </dev/null >"$TEST_ROOT/tail.out" 2>"$TEST_ROOT/tail.err" || rc=$?
  [ "$rc" -eq 0 ] || { echo "--tail on a running process: rc=$rc" >&2; cat "$TEST_ROOT/tail.err" >&2; return 1; }
  grep -q 'tick 5' "$TEST_ROOT/tail.out" || { cat "$TEST_ROOT/tail.out" >&2; return 1; }
  out_has '"tty": true' "$BACKMUX_TEST_BIN" inspect ticker || { echo "--tail rewrote the recipe" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait ticker --exit --timeout 5000 >/dev/null || return 1
  local runs_before
  runs_before=$("$BACKMUX_TEST_BIN" logs ticker | grep -c 'tick 0')
  "$BACKMUX_TEST_BIN" -f ticker </dev/null >"$TEST_ROOT/tail-ended.out" 2>&1 || true
  grep -q 'tick 5' "$TEST_ROOT/tail-ended.out" || { echo "-f on an ended process did not print its log" >&2; cat "$TEST_ROOT/tail-ended.out" >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" logs ticker | grep -c 'tick 0')" -eq "$runs_before" ] || { echo "--tail of an ended process ran it again" >&2; return 1; }
  "$BACKMUX_TEST_BIN" tail ticker </dev/null | grep -q 'tick 5' || { echo "tail of an ended process (by name) did not print its log" >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" --tail echo tail-launch </dev/null)" = "tail-launch" ] || { echo "--tail with a command did not launch it" >&2; return 1; }
}

# A TTY process's environment describes backmux's terminal, not the launcher's: TERM
# is xterm-256color whatever the launcher had (none under cron/CI, or its own
# terminal's), and tmux/screen variables are dropped - a program seeing TMUX
# acts on the caller's tmux. An explicit -e TERM=... wins; plain processes are
# left alone.
test_tty_call_defaults_term() {
  # /usr/bin/env directly: some /bin/sh (macOS) set TERM=dumb themselves.
  env -u TERM "$BACKMUX_TEST_BIN" -dt --name t1 -- /usr/bin/env >/dev/null || return 1
  TERM=dumb "$BACKMUX_TEST_BIN" -dt --name t2 -- /usr/bin/env >/dev/null || return 1
  TERM=unknown "$BACKMUX_TEST_BIN" -dt --name t5 -- /usr/bin/env >/dev/null || return 1
  env -u TERM "$BACKMUX_TEST_BIN" -dt -e TERM=vt100 --name t3 -- /usr/bin/env >/dev/null || return 1
  env -u TERM "$BACKMUX_TEST_BIN" -dw --name t4 -- /usr/bin/env >/dev/null || return 1
  TERM=screen-256color TMUX=/tmp/tmux-x/default,1,0 TMUX_PANE=%1 STY=1.pts TERM_PROGRAM=tmux \
    "$BACKMUX_TEST_BIN" -dt --name t6 -- /usr/bin/env >/dev/null || return 1
  TMUX=/tmp/tmux-x/default,1,0 "$BACKMUX_TEST_BIN" -dw --name t7 -- /usr/bin/env >/dev/null || return 1
  for c in t1 t2 t3 t4 t5 t6 t7; do "$BACKMUX_TEST_BIN" wait "$c" --timeout 5000 >/dev/null || { echo "wait $c failed" >&2; return 1; }; done
  # logs, not peek: the environment can scroll past the 24-row screen. Each
  # process's environment goes to a file first: grep -q on a pipe hangs up at its
  # first match, which fails the pipeline (pipefail) when the environment is
  # large. And only the variables in question are shown on failure - the
  # environment holds whatever secrets the person running the suite has.
  local c
  for c in t1 t2 t3 t4 t5 t6 t7; do
    "$BACKMUX_TEST_BIN" logs "$c" | tr -d '\r' >"$TEST_ROOT/env.$c" || return 1
  done
  shown() { echo "$1:" >&2; grep -E '^(TERM|TMUX|TMUX_PANE|STY|TERM_PROGRAM)=' "$TEST_ROOT/env.$1" >&2 || true; }
  for c in t5 t1 t2 t6; do
    grep -qx 'TERM=xterm-256color' "$TEST_ROOT/env.$c" || { shown "$c"; return 1; }
  done
  grep -qx 'TERM=vt100' "$TEST_ROOT/env.t3" || { shown t3; return 1; }
  # A plain (non -t) process is left alone: backmux injects nothing.
  ! grep -qx 'TERM=xterm-256color' "$TEST_ROOT/env.t4" || { shown t4; return 1; }
  ! grep -Eq '^(TMUX|TMUX_PANE|STY|TERM_PROGRAM)=' "$TEST_ROOT/env.t6" || { shown t6; return 1; }
  grep -q '^TMUX=/tmp/tmux-x/default,1,0$' "$TEST_ROOT/env.t7" || { shown t7; return 1; }
}

# Arrow keys and mouse events move a real program's cursor (vim, mouse=a).
test_cursor_control_keys_and_mouse() {
  command -v vim >/dev/null 2>&1 || skip_tool "vim not installed"
  W=$(actor_dir) || return 1
  seq -f 'line %g of a file long enough to click anywhere on it' 1 60 >"$W/f.txt"
  "$BACKMUX_TEST_BIN" -dt --name v -- vim -u NONE -N -i NONE -c 'set mouse=a' -c 'set ttymouse=sgr' "$W/f.txt" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait v --idle 400 --timeout 8000 || return 1
  "$BACKMUX_TEST_BIN" peek v --json | grep -q '"mouse": "drag"' || { "$BACKMUX_TEST_BIN" peek v --json >&2; return 1; }
  "$BACKMUX_TEST_BIN" send v -k Down -k Down -k Right -k Right -k Right --wait 200 || return 1
  "$BACKMUX_TEST_BIN" peek v --json | grep -q '"cursor": {"row": 2, "col": 3,' || { "$BACKMUX_TEST_BIN" peek v --json | grep cursor >&2; return 1; }
  "$BACKMUX_TEST_BIN" send v --mouse click,20,10 --wait 200 || return 1
  "$BACKMUX_TEST_BIN" peek v --json | grep -q '"cursor": {"row": 10, "col": 20,' || return 1
  "$BACKMUX_TEST_BIN" send v --mouse press,5,3 --mouse drag,30,5 --mouse release,30,5 --wait 300 || return 1
  "$BACKMUX_TEST_BIN" peek v | tail -1 | grep -q -- '-- VISUAL --' || { "$BACKMUX_TEST_BIN" peek v | tail -2 >&2; return 1; }
  "$BACKMUX_TEST_BIN" send v -k Escape --mouse scroll-down,10,10 --wait 300 || return 1
  "$BACKMUX_TEST_BIN" peek v | head -1 | grep -qv '^line 1 ' || return 1
  "$BACKMUX_TEST_BIN" send v ':q!' --enter || return 1
  "$BACKMUX_TEST_BIN" wait v --timeout 5000 >/dev/null || return 1
}

# Keys arrive as exact xterm bytes, one write per key, in both cursor modes.
test_keys_exact_bytes_one_write_each() {
  cat >"$TEST_ROOT/keybytes.py" <<'PY'
import os, sys, tty, termios
fd = sys.stdin.fileno()
if sys.argv[1] == "app":
    sys.stdout.write("\033[?1h\033=")
sys.stdout.write("keys ready\r\n"); sys.stdout.flush()
tty.setraw(fd)
while True:
    chunk = os.read(fd, 64)
    sys.stdout.write("%s\r\n" % chunk.hex()); sys.stdout.flush()
    if chunk == b"Q": break
PY
  keys="Enter Backspace C-h Tab S-Tab Escape C-a C-c C-z M-x M-Enter Up Home C-Left F1 F12 C-Space"
  want_normal="0d 7f 08 09 1b5b5a 1b 01 03 1a 1b78 1b0d 1b5b41 1b5b48 1b5b313b3544 1b4f50 1b5b32347e 00"
  want_app="0d 7f 08 09 1b5b5a 1b 01 03 1a 1b78 1b0d 1b4f41 1b4f48 1b5b313b3544 1b4f50 1b5b32347e 00"
  for mode in normal app; do
    "$BACKMUX_TEST_BIN" -dt --name "kb$mode" -- python3 "$TEST_ROOT/keybytes.py" "$mode" >/dev/null || return 1
    "$BACKMUX_TEST_BIN" wait "kb$mode" --match 'keys ready' --timeout 5000 || return 1
    for k in $keys; do "$BACKMUX_TEST_BIN" send "kb$mode" -k "$k" || return 1; done
    "$BACKMUX_TEST_BIN" send "kb$mode" Q || return 1
    "$BACKMUX_TEST_BIN" wait "kb$mode" --timeout 5000 >/dev/null || return 1
    got=$("$BACKMUX_TEST_BIN" logs "kb$mode" | tr -d '\r' | sed -n '2,18p' | tr '\n' ' ' | sed 's/ $//')
    if [ "$mode" = normal ]; then want=$want_normal; else want=$want_app; fi
    [ "$got" = "$want" ] || { echo "$mode: got  $got" >&2; echo "$mode: want $want" >&2; return 1; }
  done
}

# A dialog-style form driven by keyboard only: Down, Space, Tab, Tab,
# Shift+Tab back to <Ok>, Enter -> the checklist answers "2".
test_whiptail_form_by_keyboard() {
  command -v whiptail >/dev/null 2>&1 || skip_tool "whiptail not installed"
  "$BACKMUX_TEST_BIN" -dt --name wt -- /bin/sh -c 'r=$(whiptail --checklist "Select options:" 15 40 3 1 "Option A" off 2 "Option B" off 3 "Option C" off 3>&1 1>&2 2>&3); echo "rc=$? RESULT:$r"; sleep 20' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait wt --match 'Option C' --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" wait wt --idle 300 --timeout 3000 || return 1
  "$BACKMUX_TEST_BIN" send wt -k Down -k Space --wait 200 || return 1
  "$BACKMUX_TEST_BIN" send wt -k Tab -k Tab -k S-Tab --wait 200 || return 1
  "$BACKMUX_TEST_BIN" send wt -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait wt --match 'RESULT' --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" peek wt | grep -qF 'rc=0 RESULT:"2"' || { "$BACKMUX_TEST_BIN" peek wt >&2; return 1; }
  "$BACKMUX_TEST_BIN" end wt >/dev/null 2>&1 || true
}

# The legacy byte mouse encoding cannot reach past cell 222: send says so.
test_send_mouse_legacy_clamp_is_reported() {
  "$BACKMUX_TEST_BIN" -dt --name lm -- /bin/sh -c 'printf "\033[?1000hready\n"; sleep 30' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait lm --match ready --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" resize lm 300 30 || return 1
  "$BACKMUX_TEST_BIN" send lm --mouse click,100,2 2>"$TEST_ROOT/lm1.err" || return 1
  ! grep -q 'legacy mouse encoding' "$TEST_ROOT/lm1.err" || return 1
  "$BACKMUX_TEST_BIN" send lm --mouse click,250,2 2>"$TEST_ROOT/lm2.err" || return 1
  grep -q 'legacy mouse encoding' "$TEST_ROOT/lm2.err" || { cat "$TEST_ROOT/lm2.err" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end lm >/dev/null 2>&1 || true
}

# tmux under Backmux: prefix chord split, mouse pane focus, prefix detach.
test_tmux_prefix_mouse_and_detach() {
  command -v tmux >/dev/null 2>&1 || skip_tool "tmux not installed"
  [ -z "${BACKMUX_TEST_SOCKETS_DENIED:-}" ] || skip "tmux itself needs Unix sockets"
  local sock
  sock="$(actor_dir)/tmux.sock" || return 1
  "$BACKMUX_TEST_BIN" -dt --name tx -- tmux -S "$sock" -f /dev/null new-session \; set -g mouse on >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait tx --idle 500 --timeout 8000 || return 1
  "$BACKMUX_TEST_BIN" send tx -k C-b --text % --wait 500 || { tmux -S "$sock" kill-server; return 1; }
  [ "$(tmux -S "$sock" list-panes | wc -l | tr -d ' ')" -eq 2 ] || { tmux -S "$sock" kill-server; return 1; }
  [ "$(tmux -S "$sock" display -p '#{pane_index}')" = 1 ] || { tmux -S "$sock" kill-server; return 1; }
  "$BACKMUX_TEST_BIN" send tx --mouse click,5,3 --wait 400 || { tmux -S "$sock" kill-server; return 1; }
  [ "$(tmux -S "$sock" display -p '#{pane_index}')" = 0 ] || { tmux -S "$sock" kill-server; echo "mouse did not focus pane 0" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send tx -k C-b --text d || { tmux -S "$sock" kill-server; return 1; }
  [ "$("$BACKMUX_TEST_BIN" wait tx --timeout 8000)" = 0 ] || { tmux -S "$sock" kill-server; return 1; }
  tmux -S "$sock" kill-server
}

# An ncurses program's own mouse handling: a click toggles a checkbox.
# (Multi-click flows are covered by the vim, tmux, and micro tests; on
# GitHub's runners this python-curses toy registers only its first click.)
test_curses_mouse_checklist() {
  python3 -c 'import curses' 2>/dev/null || skip_tool "python3 curses unavailable"
  cat >"$TEST_ROOT/checklist.py" <<'PY'
import curses, sys, time
items = ["Option A", "Option B", "Option C"]
log = open(sys.argv[1], "w")
def main(scr):
    curses.mousemask(curses.ALL_MOUSE_EVENTS | curses.REPORT_MOUSE_POSITION)
    curses.mouseinterval(0)
    checked = [False] * 3
    pressed = False
    while True:
        scr.erase()
        for i, it in enumerate(items):
            scr.addstr(3 + i, 4, "[%s] %s" % ("X" if checked[i] else " ", it))
        scr.addstr(7, 4, "<  OK  >")
        scr.refresh()
        if scr.getch() != curses.KEY_MOUSE: continue
        try:
            _, x, y, _, b = curses.getmouse()
        except curses.error:
            continue
        log.write("x=%d y=%d bstate=%#x\n" % (x, y, b)); log.flush()
        # ncurses versions differ in which of press/click/release they report
        # (and may merge quick clicks into double/triple clicks); act once per
        # click on whichever arrives first.
        if b & (curses.BUTTON1_PRESSED | curses.BUTTON1_CLICKED | curses.BUTTON1_DOUBLE_CLICKED | curses.BUTTON1_TRIPLE_CLICKED):
            pressed = True
        elif b & curses.BUTTON1_RELEASED:
            if pressed:
                pressed = False
                continue
        else:
            continue
        if 3 <= y <= 5 and 4 <= x <= 16: checked[y - 3] = not checked[y - 3]
        elif y == 7 and 4 <= x <= 11: return " ".join(str(i + 1) for i, c in enumerate(checked) if c)
print("RESULT:" + curses.wrapper(main)); sys.stdout.flush(); time.sleep(20)
PY
  W=$(actor_dir) || return 1
  "$BACKMUX_TEST_BIN" -dt --name cl -- python3 "$TEST_ROOT/checklist.py" "$W/mouse-events.log" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait cl --match 'OK' --timeout 15000 || { "$BACKMUX_TEST_BIN" peek cl --json >&2; "$BACKMUX_TEST_BIN" logs cl >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait cl --idle 300 --timeout 5000 || { "$BACKMUX_TEST_BIN" peek cl >&2; return 1; }
  "$BACKMUX_TEST_BIN" send cl --mouse click,8,4 --wait 300 || return 1
  "$BACKMUX_TEST_BIN" wait cl --match '[X] Option B' --timeout 5000 || {
    "$BACKMUX_TEST_BIN" peek cl >&2; echo "mouse events:" >&2; cat "$W/mouse-events.log" >&2; return 1; }
  grep -q 'bstate=' "$W/mouse-events.log" || return 1
  "$BACKMUX_TEST_BIN" end cl >/dev/null 2>&1 || true
}

# micro: click places the cursor, double-click selects a word, drag selects
# across lines, the wheel scrolls.
test_micro_mouse_editing() {
  command -v micro >/dev/null 2>&1 || skip_tool "micro not installed"
  W=$(actor_dir) || return 1
  mkdir -p "$W/mcfg" && { [ "${USER_ACTOR_NEEDS_SUDO:-0}" -ne 1 ] || chown "$TEST_UID:$TEST_GID" "$W/mcfg"; }
  seq -f 'alpha bravo charlie delta %g' 1 80 >"$W/m.txt"
  "$BACKMUX_TEST_BIN" -dt --name mi -- micro -config-dir "$W/mcfg" "$W/m.txt" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait mi --match 'delta 5' --timeout 8000 || return 1
  "$BACKMUX_TEST_BIN" wait mi --idle 500 --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" send mi --mouse click,12,2 --wait 300 || return 1
  "$BACKMUX_TEST_BIN" peek mi --json | grep -q '"cursor": {"row": 2, "col": 12,' || { "$BACKMUX_TEST_BIN" peek mi --json | grep cursor >&2; return 1; }
  "$BACKMUX_TEST_BIN" send mi --mouse click,11,1 --mouse click,11,1 --wait 300 || return 1
  "$BACKMUX_TEST_BIN" send mi -k C-c -k End -k Enter -k C-v --wait 300 || return 1
  "$BACKMUX_TEST_BIN" peek mi | sed -n 3p | grep -qE '^ *3 bravo$' || { "$BACKMUX_TEST_BIN" peek mi | head -4 >&2; return 1; }
  "$BACKMUX_TEST_BIN" send mi --mouse press,9,4 --mouse drag,10,5 --mouse release,10,5 --wait 300 || return 1
  "$BACKMUX_TEST_BIN" send mi -k Delete --wait 300 || return 1
  "$BACKMUX_TEST_BIN" peek mi | grep -qE '^ *5 alpha ravo charlie delta 5$' || { "$BACKMUX_TEST_BIN" peek mi | head -7 >&2; return 1; }
  "$BACKMUX_TEST_BIN" send mi --mouse scroll-down,10,10 --wait 300 || return 1
  "$BACKMUX_TEST_BIN" peek mi | head -1 | grep -qv '^ *1 ' || return 1
  "$BACKMUX_TEST_BIN" end mi >/dev/null 2>&1 || true
}

# wait --idle never passes before the program's first output; and a program
# launched through a symlink (a venv's python) runs under the name it was given.
test_wait_idle_needs_first_output_and_symlink_launch() {
  "$BACKMUX_TEST_BIN" -dt --name slow -- /bin/sh -c 'sleep 1.5; echo drawn-late; sleep 30' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait slow --idle 400 --timeout 8000 || return 1
  "$BACKMUX_TEST_BIN" peek slow | grep -qx 'drawn-late' || { echo "idle passed before first output" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end slow >/dev/null 2>&1 || true
  mkdir -p "$TEST_ROOT/bin"
  printf '#!/bin/sh\necho "argv0=$0"\n' >"$TEST_ROOT/bin/real-tool"
  chmod +x "$TEST_ROOT/bin/real-tool"
  ln -s real-tool "$TEST_ROOT/bin/alias-tool"
  ( cd "$TEST_ROOT" && "$BACKMUX_TEST_BIN" -dw --name via-link -- bin/alias-tool ) >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait via-link --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" logs via-link | grep -q 'argv0=.*/bin/alias-tool$' || { "$BACKMUX_TEST_BIN" logs via-link >&2; return 1; }
  "$BACKMUX_TEST_BIN" inspect via-link | grep -q '"exe": ".*/bin/real-tool"' || return 1
}

# --since makes --match wait for a changed screen: text already showing is
# not a fresh answer.
test_wait_match_since_ignores_stale_screen() {
  "$BACKMUX_TEST_BIN" -dt --name stale -- /bin/sh -c 'stty -echo; echo "BLUE BACKGROUND"; while IFS= read -r l; do echo "again: $l"; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait stale --match 'BLUE BACKGROUND' --timeout 5000 || return 1
  seq=$("$BACKMUX_TEST_BIN" peek stale --json | sed -n 's/.*"output_seq": \([0-9]*\).*/\1/p')
  set +e
  "$BACKMUX_TEST_BIN" wait stale --match 'BLUE BACKGROUND' --since "$seq" --timeout 600 2>/dev/null; rc=$?
  set -e
  [ "$rc" -eq 7 ] || { echo "stale match passed (rc $rc)" >&2; return 1; }
  seq=$("$BACKMUX_TEST_BIN" send stale --seq x --enter) || return 1
  "$BACKMUX_TEST_BIN" wait stale --match 'BLUE BACKGROUND' --since "$seq" --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" end stale >/dev/null 2>&1 || true
}

# The screenshot footer wraps within the screen's width instead of stretching
# the image beside a narrow terminal: a 10x3 screen at scale 1, no ruler, puts
# CURSOR and SIZE on two lines (160 px wide: the longer one; 3 rows + gutter +
# 2 lines = 96 px high).
test_peek_image_footer_wraps_on_narrow_screens() {
  "$BACKMUX_TEST_BIN" -dt --name narrow -- /bin/sh -c 'stty -echo; sleep 20' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" resize narrow 10 3 || return 1
  "$BACKMUX_TEST_BIN" wait narrow --idle 300 --timeout 5000 >/dev/null 2>&1 || true
  W=$(actor_dir) || return 1
  "$BACKMUX_TEST_BIN" peek narrow --image "$W/n.png" --scale 1 --no-ruler || return 1
  python3 - "$W/n.png" <<'PY' || return 1
import struct, sys
w, h = struct.unpack(">II", open(sys.argv[1], "rb").read()[16:24])
assert (w, h) == (160, 96), "footer did not wrap: image is %dx%d" % (w, h)
PY
  "$BACKMUX_TEST_BIN" end narrow >/dev/null 2>&1 || true
}

# Screenshot fidelity: a rounded corner is an arc - it reaches the bottom and
# right edge midpoints like a square corner does, but leaves the cell centre
# (where a square corner's lines would meet) empty.
test_peek_image_rounded_corner() {
  "$BACKMUX_TEST_BIN" -dt --name arc -- /bin/sh -c 'printf "\342\225\255\n"; sleep 20' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait arc --idle 300 --timeout 5000 || return 1
  W=$(actor_dir) || return 1
  "$BACKMUX_TEST_BIN" peek arc --image "$W/a.png" --scale 2 --no-ruler --no-footer || return 1
  python3 - "$W/a.png" <<'PY' || return 1
import struct, sys, zlib
d = open(sys.argv[1], "rb").read()
w, h = struct.unpack(">II", d[16:24]); pos, idat = 8, b""
while pos < len(d):
    n, = struct.unpack(">I", d[pos:pos + 4])
    if d[pos + 4:pos + 8] == b"IDAT": idat += d[pos + 8:pos + 8 + n]
    pos += 12 + n
raw = zlib.decompress(idat); st = w * 3 + 1; px = []
for y in range(h):
    line = bytearray(raw[y * st + 1:(y + 1) * st])
    for i in range(3, len(line)): line[i] = (line[i] + line[i - 3]) & 255
    px.append(line)
at = lambda x, y: bytes(px[y][x * 3:x * 3 + 3])
bg = at(15, 31)   # scale 2: the cell is 16x32; its bottom-right corner is empty
assert at(7, 31) != bg, "corner does not reach the bottom edge"
assert at(15, 15) != bg, "corner does not reach the right edge"
assert at(7, 15) == bg, "square corner: the centre is inked"
PY
  "$BACKMUX_TEST_BIN" end arc >/dev/null 2>&1 || true
}

# Screenshot fidelity: a double-width emoji draws the anti-aliased Noto mask
# (many shades, not 1-bit), and invisible characters draw nothing: a
# variation selector, zero-width space, or joiner leaves the cell unchanged.
test_peek_image_emoji_and_invisibles() {
  # row 0: U+2705 U+FE0F   row 1: U+2705   row 2: a U+200B   row 3: a
  "$BACKMUX_TEST_BIN" -dt --name invis -- /bin/sh -c 'printf "\342\234\205\357\270\217\n\342\234\205\na\342\200\213\na\n"; sleep 20' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait invis --idle 300 --timeout 5000 || return 1
  W=$(actor_dir) || return 1
  "$BACKMUX_TEST_BIN" peek invis --image "$W/i.png" --scale 2 --no-ruler --no-footer || return 1
  python3 - "$W/i.png" <<'PY' || return 1
import struct, sys, zlib
d = open(sys.argv[1], "rb").read()
w, h = struct.unpack(">II", d[16:24]); pos, idat = 8, b""
while pos < len(d):
    n, = struct.unpack(">I", d[pos:pos + 4])
    if d[pos + 4:pos + 8] == b"IDAT": idat += d[pos + 8:pos + 8 + n]
    pos += 12 + n
raw = zlib.decompress(idat); st = w * 3 + 1; px = []
for y in range(h):
    line = bytearray(raw[y * st + 1:(y + 1) * st])
    for i in range(3, len(line)): line[i] = (line[i] + line[i - 3]) & 255
    px.append(line)
def cell(row, width):  # scale 2: cells are 16x32 px
    return [bytes(px[row * 32 + y][:16 * width * 3]) for y in range(32)]
assert cell(0, 2) == cell(1, 2), "a variation selector changed the emoji cell"
assert cell(2, 1) == cell(3, 1), "a zero-width space drew something"
shades = {line[i:i + 3] for line in cell(1, 2) for i in range(0, len(line), 3)}
assert len(shades) > 4, "emoji not anti-aliased: %d shades" % len(shades)
PY
  "$BACKMUX_TEST_BIN" end invis >/dev/null 2>&1 || true
}

# Screenshot fidelity: scripts beyond Latin/CJK draw real glyphs (Hebrew,
# Ethiopic - a wide Unifont glyph in a single cell - a sextant, a math letter),
# and a wide glyph squeezed into one cell keeps ink in both halves.
test_peek_image_draws_other_scripts() {
  # U+05D0 alef, U+1230 se, U+1FB00 sextant, U+1D400 bold A, U+E000 (private: missing)
  "$BACKMUX_TEST_BIN" -dt --name scripts -- /bin/sh -c 'printf "\327\220\n\341\210\260\n\360\237\254\200\n\360\235\220\200\n\356\200\200\n"; sleep 20' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait scripts --idle 300 --timeout 5000 || return 1
  W=$(actor_dir) || return 1
  "$BACKMUX_TEST_BIN" peek scripts --image "$W/s.png" --scale 1 --no-ruler --no-footer || return 1
  python3 - "$W/s.png" <<'PY' || return 1
import struct, sys, zlib
d = open(sys.argv[1], "rb").read()
w, h = struct.unpack(">II", d[16:24]); pos, idat = 8, b""
while pos < len(d):
    n, = struct.unpack(">I", d[pos:pos + 4])
    if d[pos + 4:pos + 8] == b"IDAT": idat += d[pos + 8:pos + 8 + n]
    pos += 12 + n
raw = zlib.decompress(idat); st = w * 3 + 1; px = []
for y in range(h):
    line = bytearray(raw[y * st + 1:(y + 1) * st])
    for i in range(3, len(line)): line[i] = (line[i] + line[i - 3]) & 255
    px.append(line)
def cell(row):  # the 8x16 block of the single cell at column 0
    return [bytes(px[row * 16 + y][:8 * 3]) for y in range(16)]
missing = cell(4)
for row, name in enumerate(["hebrew", "ethiopic", "sextant", "math"]):
    assert cell(row) != missing, name + " drawn as the missing-glyph box"
bg = bytes(px[0][0:3])
ink_x = {x for line in cell(1) for x in range(8) if line[x * 3:x * 3 + 3] != bg}
assert ink_x and min(ink_x) < 4 <= max(ink_x), "ethiopic not squeezed into its cell: ink at %s" % sorted(ink_x)
PY
  "$BACKMUX_TEST_BIN" end scripts >/dev/null 2>&1 || true
}

# Screenshot fidelity: CJK and emoji draw real glyphs, not the missing box.
test_peek_image_draws_cjk_and_emoji() {
  "$BACKMUX_TEST_BIN" -dt --name glyphs -- /bin/sh -c 'printf "\347\225\214\n\360\237\232\200\n\356\200\200\n\342\240\277\n"; sleep 20' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait glyphs --idle 300 --timeout 5000 || return 1
  W=$(actor_dir) || return 1
  "$BACKMUX_TEST_BIN" peek glyphs --image "$W/g.png" --scale 1 --no-ruler --no-footer || return 1
  python3 - "$W/g.png" <<'PY' || return 1
import struct, sys, zlib
d = open(sys.argv[1], "rb").read()
w, h = struct.unpack(">II", d[16:24]); pos, idat = 8, b""
while pos < len(d):
    n, = struct.unpack(">I", d[pos:pos + 4])
    if d[pos + 4:pos + 8] == b"IDAT": idat += d[pos + 8:pos + 8 + n]
    pos += 12 + n
raw = zlib.decompress(idat); st = w * 3 + 1; px = []
for y in range(h):
    line = bytearray(raw[y * st + 1:(y + 1) * st])
    for i in range(3, len(line)): line[i] = (line[i] + line[i - 3]) & 255
    px.append(line)
def cell(row):  # the 16x16 block of a wide cell at column 0
    return b"".join(bytes(px[row * 16 + y][:16 * 3]) for y in range(16))
cjk, emoji, missing = cell(0), cell(1), cell(2)
assert missing != cjk and missing != emoji, "CJK or emoji drawn as the missing-glyph box"
# Braille U+283F (row 3): its two dot columns must not touch - x=3,4 is a gap.
bg = bytes(px[3 * 16 + 1][0:3])
for y in range(3 * 16, 4 * 16):
    for x in (3, 4):
        assert bytes(px[y][x * 3:x * 3 + 3]) == bg, "braille dot columns touch"
PY
  "$BACKMUX_TEST_BIN" end glyphs >/dev/null 2>&1 || true
}

# Message delivery does not wait for output to stop. This receiver reads
# messages while a background writer continuously updates the screen.
test_msg_delivers_at_once_to_a_busy_receiver() {
  "$BACKMUX_TEST_BIN" -dt --name busy -- /bin/sh -c 'stty -echo; ( while :; do printf "\r spinner %s" "$(date +%N)"; sleep 0.05; done ) & while IFS= read -r l; do printf "\nGOT[%s]\n" "$l"; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait busy --match spinner --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" resize busy 200 24 || return 1
  local t0 t1
  t0=$(date +%s)
  env -u BACKMUX_ID -u BACKMUX_NAME "$BACKMUX_TEST_BIN" msg busy "while you work" || return 1
  t1=$(date +%s)
  [ $((t1 - t0)) -le 2 ] || { echo "msg took $((t1 - t0)) s against a busy screen" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait busy --match 'while you work]' --timeout 3000 || { "$BACKMUX_TEST_BIN" peek busy >&2; return 1; }
  "$BACKMUX_TEST_BIN" end busy >/dev/null 2>&1 || true
}

# The last alternate-screen frame survives a return to the main screen:
# peek --last-alt reads it while the process runs and after exit.
test_peek_last_alt_frame() {
  "$BACKMUX_TEST_BIN" -dt --name fs -- /bin/sh -c 'printf "\033[?1049hFULLSCREEN FRAME\n"; sleep 0.4; printf "\033[?1049l"; echo back to normal; sleep 1' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait fs --match 'back to normal' --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" peek fs --last-alt | head -1 | grep -qx 'FULLSCREEN FRAME' || { "$BACKMUX_TEST_BIN" peek fs --last-alt >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait fs --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" peek fs 2>"$TEST_ROOT/fs.err" | grep -qx 'back to normal' || return 1
  grep -q -- '--last-alt' "$TEST_ROOT/fs.err" || return 1
  "$BACKMUX_TEST_BIN" peek fs --last-alt | head -1 | grep -qx 'FULLSCREEN FRAME' || return 1
  "$BACKMUX_TEST_BIN" -dt --name plain -- /bin/sh -c 'echo no alt; sleep 0.2' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait plain --timeout 5000 >/dev/null || return 1
  set +e; "$BACKMUX_TEST_BIN" peek plain --last-alt >/dev/null 2>&1; rc=$?; set -e
  [ "$rc" -eq 5 ] || return 1
}

# ---- the screen verbs: peek / send / wait / resize -------------------------

# A TTY process's screen reads back as plain text, with a ruler, and as JSON.
test_peek_text_ruler_and_json() {
  "$BACKMUX_TEST_BIN" -dt --name scr -- /bin/sh -c 'printf "\033[1;32malpha\033[0m\nbeta\n"; sleep 30' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait scr --match beta --timeout 5000 || return 1
  out=$("$BACKMUX_TEST_BIN" peek scr) || return 1
  [ "$(printf '%s\n' "$out" | sed -n 1p)" = alpha ] || { printf '%s\n' "$out" >&2; return 1; }
  [ "$(printf '%s\n' "$out" | sed -n 2p)" = beta ] || return 1
  [ "$("$BACKMUX_TEST_BIN" peek scr | wc -l | tr -d ' ')" -eq 24 ] || { echo "expected 24 rows" >&2; return 1; }
  "$BACKMUX_TEST_BIN" peek scr --ruler | sed -n 3p | grep -qx ' 0|alpha' || return 1
  "$BACKMUX_TEST_BIN" peek scr --json >"$TEST_ROOT/peek.json" || return 1
  python3 - "$TEST_ROOT/peek.json" <<'PY' || { cat "$TEST_ROOT/peek.json" >&2; return 1; }
import json, sys
d = json.load(open(sys.argv[1]))
assert d["name"] == "scr" and d["running"] is True and d["exit_code"] is None
assert (d["rows"], d["cols"]) == (24, 80)
assert d["cursor"] == {"row": 2, "col": 0, "visible": True}, d["cursor"]
assert d["lines"][:2] == ["alpha", "beta"] and len(d["lines"]) == 24
assert d["output_seq"] > 0 and d["mouse"] == "none" and d["cursor_keys"] == "normal"
PY
  "$BACKMUX_TEST_BIN" end scr >/dev/null 2>&1 || true
}

# send types text and keys; --wait waits for new output followed by an idle interval.
test_send_text_keys_and_wait() {
  "$BACKMUX_TEST_BIN" -dt --name typer -- /bin/sh -c 'stty -echo; echo ready; while IFS= read -r l; do printf "got:%s\n" "$l"; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait typer --match ready --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" send typer "hello world" --enter --wait 200 --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" peek typer | grep -qx 'got:hello world' || { "$BACKMUX_TEST_BIN" peek typer >&2; return 1; }
  "$BACKMUX_TEST_BIN" send typer --text --not-a-flag -k Enter --wait 200 || return 1
  "$BACKMUX_TEST_BIN" peek typer | grep -qx 'got:--not-a-flag' || return 1
  set +e
  "$BACKMUX_TEST_BIN" send typer -k NoSuchKey 2>"$TEST_ROOT/badkey.err"; rc=$?
  set -e
  [ "$rc" -eq 1 ] && grep -q "unknown key 'NoSuchKey'" "$TEST_ROOT/badkey.err" || return 1
  "$BACKMUX_TEST_BIN" send typer -k C-d || return 1
  "$BACKMUX_TEST_BIN" wait typer --timeout 5000 | grep -qx 0 || return 1
}

# Keys follow the program's modes: arrows switch to ESC O x under DECCKM.
test_send_keys_follow_cursor_key_mode() {
  "$BACKMUX_TEST_BIN" -dt --name keys -- /bin/sh -c 'printf "\033[?1h"; stty raw -echo; echo ready; dd bs=1 count=3 2>/dev/null | od -An -c; sleep 5' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait keys --match ready --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" send keys -k Up || return 1
  "$BACKMUX_TEST_BIN" wait keys --regex '033 +O +A' --timeout 5000 || { "$BACKMUX_TEST_BIN" peek keys >&2; return 1; }
  "$BACKMUX_TEST_BIN" end keys >/dev/null 2>&1 || true
}

# Bracketed paste wraps the text only when the program enabled mode 2004.
test_send_paste_brackets_when_requested() {
  "$BACKMUX_TEST_BIN" -dt --name paste -- /bin/sh -c 'printf "\033[?2004h"; stty raw -echo; echo ready; dd bs=1 count=15 2>/dev/null | od -An -c; sleep 5' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait paste --match ready --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" send paste --paste 'a b' || return 1
  "$BACKMUX_TEST_BIN" wait paste --regex '033 +\[ +2 +0 +0 +~ +a' --timeout 5000 || { "$BACKMUX_TEST_BIN" peek paste >&2; return 1; }
  "$BACKMUX_TEST_BIN" end paste >/dev/null 2>&1 || true
}

# wait: idle that never comes times out (7); a process that ends first is 8;
# no condition is docker wait (prints the exit code).
test_wait_timeout_ended_and_exit_code() {
  "$BACKMUX_TEST_BIN" -dt --name chatty -- /bin/sh -c 'while :; do echo tick; sleep 0.05; done' >/dev/null || return 1
  set +e
  "$BACKMUX_TEST_BIN" wait chatty --idle 400 --timeout 900 2>/dev/null; rc=$?
  set -e
  [ "$rc" -eq 7 ] || { echo "idle on a chatty process: rc $rc, want 7" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end chatty >/dev/null 2>&1 || true
  "$BACKMUX_TEST_BIN" -dt --name brief -- /bin/sh -c 'echo hi; sleep 0.5; exit 3' >/dev/null || return 1
  set +e
  "$BACKMUX_TEST_BIN" wait brief --match never-appears --timeout 10000 2>"$TEST_ROOT/ended.err"; rc=$?
  set -e
  [ "$rc" -eq 8 ] || { cat "$TEST_ROOT/ended.err" >&2; echo "rc $rc, want 8" >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" wait brief)" = 3 ] || return 1
  "$BACKMUX_TEST_BIN" -dw --name waited -- /bin/sh -c 'exit 4' >/dev/null || return 1
  [ "$("$BACKMUX_TEST_BIN" wait waited --timeout 5000)" = 4 ] || return 1
  # A plain -d process leaves nothing behind to record its exit: wait says so.
  "$BACKMUX_TEST_BIN" -d --name plain -- /bin/sh -c 'exit 4' >/dev/null || return 1
  if "$BACKMUX_TEST_BIN" wait plain --timeout 5000 >"$TEST_ROOT/plain.out" 2>"$TEST_ROOT/plain.err"; then return 1; fi
  [ ! -s "$TEST_ROOT/plain.out" ] || return 1
  grep -q "records no exit code" "$TEST_ROOT/plain.err" || { cat "$TEST_ROOT/plain.err" >&2; return 1; }
  "$BACKMUX_TEST_BIN" list all -a | grep -Eq "Exited \(\?\).* plain$" || { "$BACKMUX_TEST_BIN" list all -a >&2; return 1; }
}

# wait --idle counts silence from the start of the wait, and settles.
test_wait_idle_settles() {
  "$BACKMUX_TEST_BIN" -dt --name settle -- /bin/sh -c 'for i in 1 2 3 4 5; do echo "step $i"; sleep 0.1; done; sleep 30' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait settle --idle 400 --timeout 8000 || return 1
  "$BACKMUX_TEST_BIN" peek settle | grep -qx 'step 5' || { "$BACKMUX_TEST_BIN" peek settle >&2; return 1; }
  "$BACKMUX_TEST_BIN" end settle >/dev/null 2>&1 || true
}

# wait: a bare --idle (before the target, before a flag, or last) means 500 ms.
test_wait_bare_idle() {
  "$BACKMUX_TEST_BIN" -dt --name bare -- /bin/sh -c 'echo ready; sleep 30' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait --idle bare || return 1
  "$BACKMUX_TEST_BIN" wait bare --idle --timeout 3000 || return 1
  "$BACKMUX_TEST_BIN" wait bare --idle || return 1
  "$BACKMUX_TEST_BIN" wait --help | grep -q 'default: 500 ms' || return 1
  "$BACKMUX_TEST_BIN" end bare >/dev/null 2>&1 || true
}

# --help after the target prints the full help (usage and prose), exit 0.
test_help_after_target() {
  local v out
  for v in peek send wait resize msg logs; do
    out=$("$BACKMUX_TEST_BIN" "$v" some_call --help) || { echo "$v: --help after target failed" >&2; return 1; }
    [ "$(printf '%s\n' "$out" | grep -c .)" -ge 2 ] || { echo "$v: usage only, no help text" >&2; return 1; }
  done
  ! "$BACKMUX_TEST_BIN" logs --help | grep -q -- '--filter' || { echo "logs help lists removed --filter" >&2; return 1; }
}

# send/resize/msg on an ended process say it ended (exit 8), not "no process matches".
test_screen_verbs_on_ended_call() {
  "$BACKMUX_TEST_BIN" -dt --name gone -- /bin/sh -c 'echo bye' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait gone >/dev/null || return 1
  local v rc
  for v in "send gone hi" "resize gone 50 10" "msg gone hi"; do
    set +e
    $BACKMUX_TEST_BIN $v 2>"$TEST_ROOT/gone.err"; rc=$?
    set -e
    [ "$rc" -eq 8 ] && grep -q 'has ended' "$TEST_ROOT/gone.err" || { cat "$TEST_ROOT/gone.err" >&2; echo "$v: rc $rc, want 8" >&2; return 1; }
  done
  "$BACKMUX_TEST_BIN" delete gone >/dev/null 2>&1 || true
}

# A process name may not start with '-' (it could never be targeted).
test_name_rejects_leading_dash() {
  if "$BACKMUX_TEST_BIN" -d --name -lead -- true >/dev/null 2>&1; then echo "accepted -lead" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" -d --rm --name mid-dash -- true >/dev/null || return 1
}

# More text than one control request holds fails up front with a clear message.
test_send_too_large_says_so() {
  "$BACKMUX_TEST_BIN" -dt --name big -- sleep 30 >/dev/null || return 1
  set +e
  head -c 700000 /dev/zero | tr '\0' y | "$BACKMUX_TEST_BIN" send big --paste - 2>"$TEST_ROOT/big.err"; rc=$?
  set -e
  [ "$rc" -eq 1 ] && grep -q 'too much text' "$TEST_ROOT/big.err" || { cat "$TEST_ROOT/big.err" >&2; echo "rc $rc" >&2; return 1; }
  head -c 100000 /dev/zero | tr '\0' y | "$BACKMUX_TEST_BIN" send big --paste - || return 1
  "$BACKMUX_TEST_BIN" end big >/dev/null 2>&1 || true
}

# More waiters than the broker has control slots: the rest are told "busy",
# back off, and still get their answer.
test_wait_more_clients_than_slots() {
  "$BACKMUX_TEST_BIN" -dt --name crowd -- /bin/sh -c 'echo start; sleep 2; echo GO; sleep 30' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait crowd --match start --timeout 5000 >/dev/null || return 1
  local i fails=0
  for i in $(seq 1 72); do
    ( "$BACKMUX_TEST_BIN" wait crowd --match GO --timeout 20000 >/dev/null 2>"$TEST_ROOT/crowd.$i.err" || echo fail >"$TEST_ROOT/crowd.$i.fail" ) &
  done
  wait
  for i in $(seq 1 72); do [ -e "$TEST_ROOT/crowd.$i.fail" ] && { fails=$((fails + 1)); cat "$TEST_ROOT/crowd.$i.err" >&2; }; done
  "$BACKMUX_TEST_BIN" end crowd >/dev/null 2>&1 || true
  [ "$fails" -eq 0 ] || { echo "$fails of 72 waiters failed" >&2; return 1; }
}

# The FIFO console (for environments that deny Unix sockets) keeps everything:
# peek/send/resize, a msg named by its sender's process, attach/detach/reattach, and a
# half-made channel is swept with the process.
test_fifo_console_full_capability() {
  local ep mid n
  BACKMUX_CONSOLE_TRANSPORT=fifo "$BACKMUX_TEST_BIN" -dt --name ff -- /bin/sh -c 'stty -echo; echo ready; while IFS= read -r l; do printf "GOT %s\n" "$l"; done' >/dev/null || return 1
  ep=$("$BACKMUX_TEST_BIN" inspect ff | sed -n 's/.*"console_sock": "\(.*\)",/\1/p')
  [ -p "$ep" ] || { ls -l "$ep" >&2; echo "the console endpoint is not a FIFO" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait ff --match ready --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" resize ff 200 24 || return 1
  "$BACKMUX_TEST_BIN" send ff hello --enter --wait 300 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" peek ff | grep -qx 'GOT hello' || { "$BACKMUX_TEST_BIN" peek ff >&2; return 1; }
  "$BACKMUX_TEST_BIN" -dt --name fw -- /bin/sh -c "\"$BACKMUX_TEST_REAL_BIN\" msg ff 'from worker'; sleep 5" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait ff --match 'from worker' --timeout 10000 || { "$BACKMUX_TEST_BIN" peek ff >&2; return 1; }
  "$BACKMUX_TEST_BIN" peek ff | grep -q '^GOT \[msg from fw; reply: backmux msg fw' || { "$BACKMUX_TEST_BIN" peek ff >&2; echo "sender not named over FIFO" >&2; return 1; }
  mid=$("$BACKMUX_TEST_BIN" msg ff --received | awk '/from worker$/ {print $1; exit}')
  "$BACKMUX_TEST_BIN" msg ff --received "$mid" | grep -qx 'from: fw' || { "$BACKMUX_TEST_BIN" msg ff --received >&2; return 1; }
  for n in 1 2; do
    "$BACKMUX_TEST_BIN" -dt --name "fv$n" -- "$BACKMUX_TEST_REAL_BIN" attach ff >/dev/null || return 1
    "$BACKMUX_TEST_BIN" wait "fv$n" --idle --timeout 5000 >/dev/null || return 1
    "$BACKMUX_TEST_BIN" send "fv$n" "via-attach-$n" --enter --wait 300 >/dev/null || return 1
    "$BACKMUX_TEST_BIN" send "fv$n" -k C-Space -k ']' >/dev/null || return 1
    [ "$("$BACKMUX_TEST_BIN" wait "fv$n" --exit --timeout 5000)" = 0 ] || { echo "attach $n did not detach cleanly" >&2; return 1; }
  done
  [ "$("$BACKMUX_TEST_BIN" peek ff | grep -c '^GOT via-attach-')" = 2 ] || { "$BACKMUX_TEST_BIN" peek ff >&2; return 1; }
  as_user /bin/sh -c 'mkdir "$1" && mkfifo "$1/in" "$1/out"' sh "$ep.abcdef" || return 1
  "$BACKMUX_TEST_BIN" end ff fw >/dev/null 2>&1 || true
  "$BACKMUX_TEST_BIN" delete ff 2>/dev/null || return 1
  [ ! -e "$ep.abcdef" ] || { echo "half-made channel left behind" >&2; return 1; }
}

# A program that closes its terminal but runs on: the console stops taking
# requests at once (no stall), peek shows the last screen and says the program
# still runs, send says why it cannot, and wait --exit still gets the code.
test_console_closed_terminal_is_reported() {
  # On macOS a running session leader keeps its controlling terminal (and
  # cannot drop it: TIOCNOTTY fails), so the terminal stays open until the
  # program exits; the condition only arises on Linux-like systems.
  [ "$(uname -s)" != Darwin ] || skip "a running macOS session leader keeps its terminal"
  local mode start
  for mode in socket fifo; do
    BACKMUX_CONSOLE_TRANSPORT=$mode "$BACKMUX_TEST_BIN" -dt --name "ct$mode" -- /bin/sh -c 'echo before-close; exec </dev/null >/dev/null 2>&1; sleep 3; exit 4' >/dev/null || return 1
    "$BACKMUX_TEST_BIN" wait "ct$mode" --match before-close --timeout 5000 || return 1
    sleep 0.3
    start=$SECONDS
    "$BACKMUX_TEST_BIN" peek "ct$mode" >"$TEST_ROOT/ct.out" 2>"$TEST_ROOT/ct.err" || { cat "$TEST_ROOT/ct.err" >&2; return 1; }
    [ $((SECONDS - start)) -le 1 ] || { echo "$mode: peek stalled $((SECONDS - start))s" >&2; return 1; }
    grep -qx before-close "$TEST_ROOT/ct.out" && grep -q 'still running' "$TEST_ROOT/ct.err" || { cat "$TEST_ROOT/ct.out" "$TEST_ROOT/ct.err" >&2; return 1; }
    set +e
    "$BACKMUX_TEST_BIN" send "ct$mode" x 2>"$TEST_ROOT/ct.err"; rc=$?
    set -e
    [ "$rc" -eq 8 ] && grep -q 'closed its terminal' "$TEST_ROOT/ct.err" || { cat "$TEST_ROOT/ct.err" >&2; echo "$mode: send rc $rc, want 8" >&2; return 1; }
    [ "$("$BACKMUX_TEST_BIN" wait "ct$mode" --exit --timeout 10000)" = 4 ] || { echo "$mode: wait --exit lost the code" >&2; return 1; }
  done
}

# FIFO console access: root drives a user's process (as the socket console lets
# it), and an unrelated user gets nothing even with the directories opened up.
test_fifo_console_access() {
  [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] || skip "no root actor"
  [ -n "$SUDO_BIN" ] || skip "sudo unavailable"
  command -v python3 >/dev/null 2>&1 || skip "python3 unavailable"
  local id ep cdir ack
  BACKMUX_CONSOLE_TRANSPORT=fifo "$BACKMUX_TEST_BIN" -dt --name fa -- /bin/sh -c 'echo SECRET-OUTPUT; while IFS= read -r l; do echo "got:$l"; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait fa --match SECRET-OUTPUT --timeout 5000 || return 1
  id=$("$BACKMUX_TEST_BIN" inspect fa | sed -n 's/^  "id": "\(.*\)",$/\1/p')
  ep=$("$BACKMUX_TEST_BIN" inspect fa | sed -n 's/.*"console_sock": "\(.*\)",/\1/p')
  as_sudo_from_user "$BACKMUX_TEST_REAL_BIN" send "user:$id" from-root --enter --wait 300 >/dev/null || { echo "root could not drive the user's FIFO process" >&2; return 1; }
  "$BACKMUX_TEST_BIN" peek fa | grep -qx 'got:from-root' || { "$BACKMUX_TEST_BIN" peek fa >&2; return 1; }
  if id nobody >/dev/null 2>&1 && "$SUDO_BIN" -n -u nobody true >/dev/null 2>&1; then
    cdir=$(dirname "$ep")
    chmod 0711 "$ACTOR_HOME" "$ACTOR_HOME/.local" "$ACTOR_HOME/.local/state" "$ACTOR_HOME/.local/state/backmux" || return 1
    chmod 0733 "$cdir" && chmod 0622 "$ep" || return 1
    ack=$("$SUDO_BIN" -n -u nobody env -i PATH=/usr/bin:/bin python3 - "$ep" <<'PY'
import os, select, sys, tempfile
ep = sys.argv[1]
lst = os.open(ep, os.O_WRONLY | os.O_NONBLOCK)
x = tempfile.mkdtemp(prefix=os.path.basename(ep) + ".", dir=os.path.dirname(ep))
os.mkfifo(x + "/in", 0o600); os.mkfifo(x + "/out", 0o600)
os.open(x + "/in", os.O_RDONLY | os.O_NONBLOCK); os.open(x + "/in", os.O_WRONLY | os.O_NONBLOCK)
resp = os.open(x + "/out", os.O_RDONLY | os.O_NONBLOCK)
os.write(lst, ("C" + x[-6:] + "%010d" % os.getpid()).encode())
r, _, _ = select.select([resp], [], [], 2)
sys.stdout.write(repr(os.read(resp, 64) if r else b""))
for f in ("in", "out"): os.unlink(x + "/" + f)
os.rmdir(x)
PY
)
    chmod 0700 "$cdir" && chmod 0600 "$ep" || return 1
    case "$ack" in *R*|*SECRET*) echo "an unrelated user was answered: $ack" >&2; return 1 ;; esac
  fi
  "$BACKMUX_TEST_BIN" send fa owner-ok --enter --wait 300 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" peek fa | grep -qx 'got:owner-ok' || return 1
  "$BACKMUX_TEST_BIN" end fa >/dev/null 2>&1 || true
}

# inspect reports what backmux observes, as list does: a process killed together with
# its reaper (as a sandbox that ends a tool process might) was never stamped, so its
# record still says running - inspect shows "exited" and keeps "recorded_state".
test_inspect_reports_observed_state() {
  local pid reaper
  "$BACKMUX_TEST_BIN" -dw --name killed -- sleep 60 >/dev/null || return 1
  sleep 0.3
  pid=$("$BACKMUX_TEST_BIN" inspect killed | sed -n 's/^  "pid": \([0-9]*\),$/\1/p')
  reaper=$(ps -o ppid= -p "$pid" | tr -d ' ')
  [ -n "$pid" ] && [ -n "$reaper" ] || return 1
  kill -KILL "$reaper" "$pid" 2>/dev/null || as_root kill -KILL "$reaper" "$pid" || return 1
  sleep 0.5
  "$BACKMUX_TEST_BIN" list all -a | grep -Eq "Exited \(\?\).* killed$" || { "$BACKMUX_TEST_BIN" list all -a >&2; return 1; }
  "$BACKMUX_TEST_BIN" inspect killed >"$TEST_ROOT/killed.json" || return 1
  grep -q '"state": "exited"' "$TEST_ROOT/killed.json" && grep -q '"recorded_state": "running"' "$TEST_ROOT/killed.json" ||
    { cat "$TEST_ROOT/killed.json" >&2; return 1; }
  python3 -c 'import json,sys; json.load(open(sys.argv[1]))' "$TEST_ROOT/killed.json" || return 1
  "$BACKMUX_TEST_BIN" delete killed >/dev/null 2>&1 || true
}

# Plain -d leaves nothing behind: one fork, setsid, output straight into the
# log, exec - the program's parent is not backmux. -dw keeps a waiter blocked in
# waitpid that records the exit code. On a normal host neither holds a lock on
# the log; under the fallback (Unix sockets denied, or BACKMUX_CONSOLE_TRANSPORT=
# fifo) the -d program's own output carries one, and the -dw waiter holds one,
# so shells in other PID namespaces can see them running.
log_lock_state() {
  python3 -c 'import fcntl,sys
f = open(sys.argv[1])
try:
    fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB); print("free")
except OSError:
    print("held")' "$1"
}

# An orphan may be adopted by a sandbox whose arguments mention the
# repository. Check its executable name, with Linux's 15-byte comm limit
# (the root lane can copy our binary to the longer backmux-under-test name).
is_backmux_process() {
  local comm expected="${BACKMUX_TEST_REAL_BIN##*/}"
  comm=$(ps -o comm= -p "$1" | sed 's/^[[:space:]]*//; s/[[:space:]]*$//') || return 1
  [ "$(uname -s)" != Linux ] || expected=${expected:0:15}
  [ "${comm##*/}" = "$expected" ]
}

test_plain_d_leaves_nothing_behind_dw_waits() {
  local fallback=0 want=free name pid parent id log
  if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ] || [ -n "${BACKMUX_TEST_SOCKETS_DENIED:-}" ]; then fallback=1; want=held; fi
  "$BACKMUX_TEST_BIN" -d --name plainwait -- sleep 6000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dw --name waited -- sleep 6000 >/dev/null || return 1
  sleep 0.3
  for name in plainwait waited; do
    id=$("$BACKMUX_TEST_BIN" inspect "$name" | sed -n 's/^  "id": "\(.*\)",$/\1/p')
    pid=$("$BACKMUX_TEST_BIN" inspect "$name" | sed -n 's/^  "pid": \([0-9]*\),$/\1/p')
    parent=$(ps -o ppid= -p "$pid" | tr -d ' ')
    log=$(log_path "$id") || return 1
    [ ! -e "$(dirname "$log")/console/$id.ctl" ] || { echo "$name: a control FIFO appeared" >&2; return 1; }
    [ "$(log_lock_state "$log")" = "$want" ] || { echo "$name: log lock is not $want (fallback=$fallback)" >&2; return 1; }
    if [ "$name" = plainwait ]; then
      ! is_backmux_process "$parent" || { echo "plain -d left a backmux process: $parent" >&2; return 1; }
    else
      is_backmux_process "$parent" || { echo "-dw has no waiter (parent: $parent)" >&2; return 1; }
      if [ "$(uname -s)" = Linux ] && [ -r "/proc/$parent/wchan" ]; then
        [ "$(cat "/proc/$parent/wchan")" = do_wait ] || { echo "waiter not blocked in waitpid: $(cat "/proc/$parent/wchan")" >&2; return 1; }
      fi
    fi
  done
  "$BACKMUX_TEST_BIN" end plainwait waited >/dev/null || return 1
  [ "$("$BACKMUX_TEST_BIN" wait waited)" = 143 ] || return 1
  if "$BACKMUX_TEST_BIN" wait plainwait >"$TEST_ROOT/plainwait.out" 2>/dev/null; then return 1; fi
  [ ! -s "$TEST_ROOT/plainwait.out" ] || return 1
  "$BACKMUX_TEST_BIN" rm -f plainwait waited >/dev/null 2>&1 || true
}

# Another PID namespace with its own /proc: the launching shell's PIDs must
# not be used to decide whether the process runs. Prefer the existing root path;
# a user namespace also lets an unprivileged sandbox exercise this behavior.
PID_NS_MODE=""
require_pid_namespace() {
  [ "$(uname -s)" = Linux ] || { skip "PID namespaces are Linux"; return; }
  command -v unshare >/dev/null 2>&1 || { skip "unshare unavailable"; return; }
  if [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ] && [ -n "$SUDO_BIN" ] &&
     as_root unshare --pid --fork --mount-proc true 2>/dev/null; then
    PID_NS_MODE=root
  elif as_user unshare --user --map-current-user --pid --net --fork --mount-proc true 2>/dev/null; then
    PID_NS_MODE=user
  else
    skip "cannot create a PID namespace with its own /proc"
    return
  fi
}

in_new_pid_ns() {
  if [ "$PID_NS_MODE" = user ]; then
    as_user unshare --user --map-current-user --pid --net --fork --mount-proc "$@"
    return
  fi
  local env_args=("HOME=$ACTOR_HOME" "BACKMUX_TEST_SYSTEM_STATE_DIR=$BACKMUX_TEST_SYSTEM_STATE_DIR"
    "BACKMUX_TEST_INVOKING_HOME=$ACTOR_HOME" "PATH=$PATH")
  local name
  for name in BACKMUX_BOOT_ID_PATH BACKMUX_TEST_HOME_ROOT BACKMUX_CONSOLE_TRANSPORT; do
    if [ "${!name+x}" = x ]; then env_args+=("$name=${!name}"); fi
  done
  as_root unshare --pid --fork --mount-proc "$SUDO_BIN" -n -u "$TEST_USER" env "${env_args[@]}" "$@"
}

test_other_pid_namespace_follows_chain_of_command() {
  require_pid_namespace || return $?
  local out
  # Launched here, driven and stopped from another namespace.
  # Only processes launched under the fallback carry the cross-shell lock: force it.
  BACKMUX_CONSOLE_TRANSPORT=fifo "$BACKMUX_TEST_BIN" -dt --name nst -- /bin/sh -c 'stty -echo; while IFS= read -r l; do echo "got:$l"; done' >/dev/null || return 1
  BACKMUX_CONSOLE_TRANSPORT=fifo "$BACKMUX_TEST_BIN" -dw --name nsd -- /bin/sh -c 'trap "exit 7" TERM; sleep 300 & wait' >/dev/null || return 1
  sleep 0.4
  out=$(in_new_pid_ns /bin/sh -c '
    "$1" list | grep -Eq "Running .* nst$" && "$1" list | grep -Eq "Running .* nsd$" || { echo "not shown as running"; exit 1; }
    "$1" send nst from-ns --enter --wait 300 >/dev/null && "$1" peek nst | grep -qx got:from-ns || { echo "send/peek failed"; exit 1; }
    # No broker for a non-TTY process: from here it can be seen, not ended.
    if msg=$("$1" end nsd 2>&1); then echo "ended a -d process from another namespace"; exit 1; fi
    case "$msg" in *"not running in this environment"*) ;; *) echo "no explanation for -d: $msg"; exit 1 ;; esac
    "$1" kill nst >/dev/null && [ "$("$1" wait nst)" = 137 ] || { echo "kill of the TTY process failed"; exit 1; }
    echo ok' sh "$BACKMUX_TEST_REAL_BIN" 2>/dev/null) || true
  [ "$out" = ok ] || { echo "from another namespace: $out" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end nsd >/dev/null && [ "$("$BACKMUX_TEST_BIN" wait nsd)" = 7 ] || { echo "end of the -d process at home failed" >&2; return 1; }
  # Launched with a waiter under the fallback in a namespace that then ends
  # (its processes die with it): the waiter's lock is gone, so it ended -
  # Exited (?), and wait does not hang on an exit nobody will record. A plain
  # sweep removes it.
  in_new_pid_ns /bin/sh -c 'BACKMUX_CONSOLE_TRANSPORT=fifo "$1" -dw --name nsgone -- sleep 300 >/dev/null; sleep 0.5' sh "$BACKMUX_TEST_REAL_BIN" || return 1
  # A plain -d process (no supervisor; at most its own output holds a lock, which
  # a program may close) in a namespace that ends: this shell cannot tell, so
  # Unknown - sweeps skip it, end explains, rm refuses it, delete removes it.
  in_new_pid_ns /bin/sh -c '"$1" -d --name nsunk -- sleep 300 >/dev/null; sleep 0.5' sh "$BACKMUX_TEST_REAL_BIN" || return 1
  sleep 0.3
  "$BACKMUX_TEST_BIN" list all -a | grep -Eq 'Exited \(\?\).* nsgone$' || { "$BACKMUX_TEST_BIN" list all -a >&2; return 1; }
  "$BACKMUX_TEST_BIN" list all -a | grep -Eq 'Unknown.* nsunk$' || { "$BACKMUX_TEST_BIN" list all -a >&2; return 1; }
  local start=$SECONDS
  if "$BACKMUX_TEST_BIN" wait nsgone >"$TEST_ROOT/nsgone.out" 2>/dev/null; then return 1; fi
  [ ! -s "$TEST_ROOT/nsgone.out" ] && [ $((SECONDS - start)) -le 5 ] || return 1
  "$BACKMUX_TEST_BIN" manager unprotect nsgone session && "$BACKMUX_TEST_BIN" purge >/dev/null || return 1
  ! "$BACKMUX_TEST_BIN" list all -a | grep -q ' nsgone$' || { echo "a sweep kept a process whose shell ended" >&2; return 1; }
  "$BACKMUX_TEST_BIN" list all -a | grep -q ' nsunk$' || { echo "a sweep removed a process it could not judge" >&2; return 1; }
  if "$BACKMUX_TEST_BIN" end nsunk 2>"$TEST_ROOT/nsunk-end.err"; then echo "end claimed an unknown process" >&2; return 1; fi
  grep -q "not running in this environment" "$TEST_ROOT/nsunk-end.err" || { cat "$TEST_ROOT/nsunk-end.err" >&2; return 1; }
  if "$BACKMUX_TEST_BIN" rm nsunk >/dev/null 2>&1; then echo "rm removed an unknown process without -f" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" delete nsunk 2>/dev/null || return 1
  ! "$BACKMUX_TEST_BIN" list all -a | grep -q ' nsunk$' || return 1
  # (nst and nsd had ended, so the sweep above already removed them)
}

# Losing access to the supervisor's log is missing evidence, not evidence
# that the supervisor exited. Check both denied access and a missing path.
test_foreign_namespace_unavailable_log_is_unknown() {
  require_pid_namespace || return $?
  local id log problem out rc
  BACKMUX_CONSOLE_TRANSPORT=fifo "$BACKMUX_TEST_BIN" -dw --name nslog -- sleep 300 >/dev/null || return 1
  id=$("$BACKMUX_TEST_BIN" inspect nslog | sed -n 's/^  "id": "\(.*\)",$/\1/p')
  log=$(log_path "$id") || return 1
  for problem in unreadable missing; do
    if [ "$problem" = unreadable ]; then
      as_user chmod 000 "$log" || return 1
    else
      as_user mv "$log" "$log.hidden" || return 1
    fi
    rc=0
    out=$(in_new_pid_ns /bin/sh -c '
      "$1" inspect nslog | grep -q '\''"state": "unknown"'\'' || { "$1" inspect nslog; exit 1; }
      "$1" list -a | grep -Eq "Unknown.* nslog$" || { "$1" list -a; exit 1; }
      if "$1" rm nslog >/dev/null 2>&1; then echo "rm removed a process whose state is unknown"; exit 1; fi
      echo ok' sh "$BACKMUX_TEST_REAL_BIN" 2>&1) || rc=$?
    if [ "$problem" = unreadable ]; then
      as_user chmod 600 "$log" || return 1
    else
      as_user mv "$log.hidden" "$log" || return 1
    fi
    [ "$rc" -eq 0 ] && [ "$out" = ok ] || { printf '%s: %s\n' "$problem" "$out" >&2; return 1; }
  done
  in_new_pid_ns "$BACKMUX_TEST_REAL_BIN" list all -a | grep -Eq 'Running .* nslog$' || return 1
  "$BACKMUX_TEST_BIN" end nslog >/dev/null || return 1
}

# Even when status is unknown, a reachable FIFO broker can inspect and drive
# the terminal. Status observation must not disable the transport it describes.
test_foreign_namespace_unknown_console_remains_usable() {
  require_pid_namespace || return $?
  local id log out rc=0
  BACKMUX_CONSOLE_TRANSPORT=fifo "$BACKMUX_TEST_BIN" -dt --name nsconsole -- /bin/sh -c '
    stty -echo; echo ready
    while IFS= read -r line; do
      [ "$line" != quit ] || exit 23
      printf "GOT %s\n" "$line"
    done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait nsconsole --match ready --timeout 5000 || return 1
  id=$("$BACKMUX_TEST_BIN" inspect nsconsole | sed -n 's/^  "id": "\(.*\)",$/\1/p')
  log=$(log_path "$id") || return 1
  as_user mv "$log" "$log.hidden" || return 1
  out=$(in_new_pid_ns /bin/sh -c '
    "$1" inspect nsconsole | grep -q '\''"state": "unknown"'\'' || { "$1" inspect nsconsole; exit 1; }
    "$1" peek nsconsole | grep -qx ready || exit 1
    "$1" send nsconsole from-namespace --enter --wait 100 >/dev/null || exit 1
    "$1" wait nsconsole --match "GOT from-namespace" --timeout 3000 || exit 1
    "$1" -dt --name nsviewer -- "$1" attach nsconsole >/dev/null || exit 1
    "$1" wait nsviewer --match "GOT from-namespace" --timeout 5000 || exit 1
    "$1" send nsviewer via-attach --enter >/dev/null || exit 1
    "$1" wait nsconsole --match "GOT via-attach" --timeout 3000 || exit 1
    "$1" send nsviewer -k C-Space -k ']' >/dev/null || exit 1
    [ "$("$1" wait nsviewer --exit --timeout 5000)" = 0 ] || exit 1
    "$1" logs nsviewer | grep -q "detached from nsconsole; its process state is unknown" || exit 1
    "$1" resize nsconsole 100 30 || exit 1
    screen=$("$1" peek nsconsole --json) || exit 1
    printf "%s\n" "$screen" | grep -q '\''"rows": 30'\'' || { echo "$screen"; exit 1; }
    printf "%s\n" "$screen" | grep -q '\''"cols": 100'\'' || { echo "$screen"; exit 1; }
    BACKMUX_NAME=nsobserver "$1" msg nsconsole message-through-unknown >/dev/null || exit 1
    "$1" wait nsconsole --match message-through-unknown --timeout 3000 || exit 1
    "$1" send nsconsole quit --enter >/dev/null || exit 1
    [ "$("$1" wait nsconsole --exit --timeout 5000)" = 23 ] || exit 1
    echo ok' sh "$BACKMUX_TEST_REAL_BIN" 2>&1) || rc=$?
  as_user mv "$log.hidden" "$log" || return 1
  [ "$rc" -eq 0 ] && [ "$(printf '%s\n' "$out" | tail -n 1)" = ok ] || { printf '%s\n' "$out" >&2; return 1; }
}

# A broker can stop its own process group when the caller cannot observe
# that group. Neither end nor kill may fall back to foreign numeric PIDs.
test_foreign_namespace_unknown_console_can_stop() {
  require_pid_namespace || return $?
  local action expected id log out rc
  for action in end kill; do
    expected=7
    [ "$action" != kill ] || expected=137
    BACKMUX_CONSOLE_TRANSPORT=fifo "$BACKMUX_TEST_BIN" -dt --name nssignal -- /bin/sh -c '
      trap "exit 7" HUP; echo ready; while :; do sleep 0.1; done' >/dev/null || return 1
    "$BACKMUX_TEST_BIN" wait nssignal --match ready --timeout 5000 || return 1
    id=$("$BACKMUX_TEST_BIN" inspect nssignal | sed -n 's/^  "id": "\(.*\)",$/\1/p')
    log=$(log_path "$id") || return 1
    as_user mv "$log" "$log.hidden" || return 1
    rc=0
    out=$(in_new_pid_ns /bin/sh -c '
      "$1" "$2" nssignal >/dev/null || exit 1
      [ "$("$1" wait nssignal --exit --timeout 5000)" = "$3" ] || exit 1
      echo ok' sh "$BACKMUX_TEST_REAL_BIN" "$action" "$expected" 2>&1) || rc=$?
    as_user mv "$log.hidden" "$log" || return 1
    [ "$rc" -eq 0 ] && [ "$(printf '%s\n' "$out" | tail -n 1)" = ok ] || { printf '%s: %s\n' "$action" "$out" >&2; return 1; }
    "$BACKMUX_TEST_BIN" delete nssignal 2>/dev/null || return 1
  done
}

# No observable supervisor and no exit stamp: wait must honor its timeout,
# rather than inventing an exit after the grace period for an ended process.
test_foreign_namespace_unknown_exit_wait_times_out() {
  require_pid_namespace || return $?
  local id log out rc=0
  BACKMUX_CONSOLE_TRANSPORT=fifo "$BACKMUX_TEST_BIN" -dw --name nswait -- sleep 300 >/dev/null || return 1
  id=$("$BACKMUX_TEST_BIN" inspect nswait | sed -n 's/^  "id": "\(.*\)",$/\1/p')
  log=$(log_path "$id") || return 1
  as_user mv "$log" "$log.hidden" || return 1
  out=$(in_new_pid_ns /bin/sh -c '
    result=$("$1" wait nswait --exit --timeout 3000 2>&1); rc=$?
    [ "$rc" -eq 7 ] || { printf "wait rc=%s: %s\n" "$rc" "$result"; exit 1; }
    case "$result" in *"wait timed out"*) ;; *) echo "$result"; exit 1 ;; esac
    case "$result" in *ended*|*"never recorded"*) echo "$result"; exit 1 ;; esac
    echo ok' sh "$BACKMUX_TEST_REAL_BIN" 2>&1) || rc=$?
  as_user mv "$log.hidden" "$log" || return 1
  [ "$rc" -eq 0 ] && [ "$out" = ok ] || { printf '%s\n' "$out" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end nswait >/dev/null || return 1
}

# An unreachable endpoint does not turn unknown process state into an exit.
test_foreign_namespace_unreachable_console_is_not_ended() {
  require_pid_namespace || return $?
  local id log ep out rc=0
  BACKMUX_CONSOLE_TRANSPORT=fifo "$BACKMUX_TEST_BIN" -dt --name nsmissing -- /bin/sh -c 'echo ready; sleep 300' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait nsmissing --match ready --timeout 5000 || return 1
  id=$("$BACKMUX_TEST_BIN" inspect nsmissing | sed -n 's/^  "id": "\(.*\)",$/\1/p')
  log=$(log_path "$id") || return 1
  ep=$("$BACKMUX_TEST_BIN" inspect nsmissing | sed -n 's/.*"console_sock": "\(.*\)",/\1/p')
  as_user mv "$log" "$log.hidden" || return 1
  as_user mv "$ep" "$ep.hidden" || { as_user mv "$log.hidden" "$log"; return 1; }
  out=$(in_new_pid_ns /bin/sh -c '
    expect_unreachable() {
      result=$("$@" 2>&1); rc=$?
      [ "$rc" -eq 3 ] || { printf "rc=%s: %s\n" "$rc" "$result"; return 1; }
      case "$result" in *"cannot reach"*) ;; *) echo "$result"; return 1 ;; esac
      case "$result" in *ended*) echo "$result"; return 1 ;; esac
    }
    expect_unreachable "$1" peek nsmissing || exit 1
    expect_unreachable "$1" send nsmissing hello || exit 1
    expect_unreachable "$1" resize nsmissing 100 30 || exit 1
    expect_unreachable "$1" wait nsmissing --match ready --timeout 500 || exit 1
    expect_unreachable "$1" attach nsmissing </dev/null || exit 1
    expect_unreachable "$1" end nsmissing || exit 1
    expect_unreachable "$1" kill nsmissing || exit 1
    echo ok' sh "$BACKMUX_TEST_REAL_BIN" 2>&1) || rc=$?
  as_user mv "$ep.hidden" "$ep" || return 1
  as_user mv "$log.hidden" "$log" || return 1
  [ "$rc" -eq 0 ] && [ "$out" = ok ] || { printf '%s\n' "$out" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end nsmissing >/dev/null || return 1
}

# resize: the program gets SIGWINCH and the screen reports the new size.
test_resize_delivers_sigwinch() {
  "$BACKMUX_TEST_BIN" -dt --name sized -- /bin/sh -c 'trap "echo SIZE:\$(stty size)" WINCH; echo ready; while :; do sleep 0.1; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait sized --match ready --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" resize sized 100 30 || return 1
  "$BACKMUX_TEST_BIN" wait sized --match 'SIZE:30 100' --timeout 5000 || { "$BACKMUX_TEST_BIN" peek sized >&2; return 1; }
  "$BACKMUX_TEST_BIN" peek sized --json | grep -q '"size_set_by": "resize"' || return 1
  "$BACKMUX_TEST_BIN" resize sized 90x20 || return 1
  "$BACKMUX_TEST_BIN" wait sized --match 'SIZE:20 90' --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" end sized >/dev/null 2>&1 || true
}

# ---- terminal size: --size, the saved detach-size ---------------------------

# grep -q over a command's output, by way of a file. On a pipe grep -q hangs up
# at its first match; a writer cut off mid-write then fails the pipeline under
# pipefail, which turns a match into a failure (or, in an `if`, hides one).
out_has() {
  local pat="$1"
  shift
  "$@" >"$TEST_ROOT/out_has.txt" 2>/dev/null || true
  grep -q -- "$pat" "$TEST_ROOT/out_has.txt"
}

# A process placed from inside another process exists a moment after its launcher
# was started, not at once.
wait_call() {
  local i
  for i in $(seq 1 100); do
    out_has " $1\$" "$BACKMUX_TEST_BIN" list all -a && return 0
    sleep 0.1
  done
  echo "the process $1 never appeared" >&2
  return 1
}

# What a TTY process's program saw on its very first look at its terminal: the
# process runs `stty size` at once, and this reads it back from the screen.
first_size() {
  "$BACKMUX_TEST_BIN" wait "$1" --regex '^[0-9]+ [0-9]+$' --timeout 8000 >/dev/null || return 1
  # the first size line, not row 1: a launch on a terminal starts inline,
  # on the row where the cursor was
  "$BACKMUX_TEST_BIN" peek "$1" | grep -m1 -E '^[0-9]+ [0-9]+$'
}

# --size COLS ROWS: the PTY and backmux's screen are that size before the program
# starts; it is where the process starts, not a lock, and redial replays it.
test_size_flag_sets_first_size() {
  "$BACKMUX_TEST_BIN" -dt --size 120 40 --name s1 -- /bin/sh -c 'stty size; sleep 30' </dev/null >/dev/null || return 1
  [ "$(first_size s1)" = "40 120" ] || { "$BACKMUX_TEST_BIN" peek s1 >&2; return 1; }
  out_has '"rows": 40,' "$BACKMUX_TEST_BIN" peek s1 --json || return 1
  out_has '"cols": 120,' "$BACKMUX_TEST_BIN" peek s1 --json || return 1
  [ "$("$BACKMUX_TEST_BIN" peek s1 | wc -l | tr -d ' ')" -eq 40 ] || { echo "the screen is not 40 rows" >&2; return 1; }
  "$BACKMUX_TEST_BIN" -dt --size 90x20 --name s2 -- /bin/sh -c 'stty size; sleep 30' </dev/null >/dev/null || return 1
  [ "$(first_size s2)" = "20 90" ] || { echo "--size 90x20 not honored" >&2; return 1; }
  "$BACKMUX_TEST_BIN" -dt --size=70 18 --name s3 -- /bin/sh -c 'stty size; sleep 30' </dev/null >/dev/null || return 1
  [ "$(first_size s3)" = "18 70" ] || { echo "--size=70 18 not honored" >&2; return 1; }
  "$BACKMUX_TEST_BIN" resize s1 100 30 || return 1
  out_has '"cols": 100,' "$BACKMUX_TEST_BIN" peek s1 --json || { echo "--size locked the size" >&2; return 1; }
  # Redialed (detached again), the recipe's size comes back with it.
  "$BACKMUX_TEST_BIN" kill s2 >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" -dt s2 </dev/null >/dev/null || { echo "redial failed" >&2; return 1; }
  out_has '"cols": 90,' "$BACKMUX_TEST_BIN" peek s2 --json || { echo "redial did not replay --size" >&2; return 1; }
  out_has '"rows": 20,' "$BACKMUX_TEST_BIN" peek s2 --json || return 1
  "$BACKMUX_TEST_BIN" kill s2 >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" -dt --size 50 10 s2 </dev/null >/dev/null || return 1
  out_has '"cols": 50,' "$BACKMUX_TEST_BIN" peek s2 --json || { echo "--size on a redial did not override the recipe" >&2; return 1; }
}

# The initial size, in order: --size, the saved detach-size (detached launches
# only), the invoking terminal, 80x24. An outer process plays the invoking
# terminal, at a size of its own.
test_detach_size_default_and_precedence() {
  if "$BACKMUX_TEST_BIN" config get detach-size >/dev/null 2>&1; then echo "a fresh home has a detach-size" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" config set detach-size 100 30 2>/dev/null || return 1
  [ "$("$BACKMUX_TEST_BIN" config get detach-size)" = "100 30" ] || return 1
  grep -qx 'detach-size 100 30' "$HOME/.config/backmux/config" || { echo "setting not saved where documented" >&2; return 1; }
  "$BACKMUX_TEST_BIN" -dt --name d1 -- /bin/sh -c 'stty size; sleep 30' </dev/null >/dev/null || return 1
  [ "$(first_size d1)" = "30 100" ] || { echo "-dt ignored the saved default" >&2; return 1; }
  "$BACKMUX_TEST_BIN" -dwt --name d2 -- /bin/sh -c 'stty size; sleep 30' </dev/null >/dev/null || return 1
  [ "$(first_size d2)" = "30 100" ] || { echo "-dwt ignored the saved default" >&2; return 1; }
  "$BACKMUX_TEST_BIN" -dt --size 60 15 --name d3 -- /bin/sh -c 'stty size; sleep 30' </dev/null >/dev/null || return 1
  [ "$(first_size d3)" = "15 60" ] || { echo "--size did not beat the saved default" >&2; return 1; }
  # Launched from a 77x21 terminal: detached takes the default, foreground the terminal.
  "$BACKMUX_TEST_BIN" -dt --size 77 21 --name outer -- /bin/sh -c "\"$BACKMUX_TEST_REAL_BIN\" -dt --name inner -- /bin/sh -c 'stty size; sleep 30'; \"$BACKMUX_TEST_REAL_BIN\" -it --name fg -- /bin/sh -c 'stty size; sleep 30'" </dev/null >/dev/null || return 1
  wait_call inner || return 1
  [ "$(first_size inner)" = "30 100" ] || { echo "the invoking terminal beat the saved default" >&2; return 1; }
  wait_call fg || return 1
  [ "$(first_size fg)" = "21 77" ] || { echo "a foreground launch used the saved default" >&2; return 1; }
  # A new default never touches a process that is already running.
  "$BACKMUX_TEST_BIN" config set detach-size 50 12 2>/dev/null || return 1
  out_has '"cols": 100,' "$BACKMUX_TEST_BIN" peek d1 --json || { echo "config set resized a running process" >&2; return 1; }
  # Without a default: the invoking terminal when there is one, else 80x24.
  "$BACKMUX_TEST_BIN" config unset detach-size 2>/dev/null || return 1
  if "$BACKMUX_TEST_BIN" config get detach-size >/dev/null 2>&1; then echo "unset left the default" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" config unset detach-size 2>/dev/null || { echo "unset is not idempotent" >&2; return 1; }
  "$BACKMUX_TEST_BIN" -dt --size 66 19 --name outer2 -- /bin/sh -c "\"$BACKMUX_TEST_REAL_BIN\" -dt --name inner2 -- /bin/sh -c 'stty size; sleep 30'; sleep 30" </dev/null >/dev/null || return 1
  wait_call inner2 || return 1
  [ "$(first_size inner2)" = "19 66" ] || { echo "the invoking terminal's size was not used" >&2; return 1; }
  "$BACKMUX_TEST_BIN" -dt --name d4 -- /bin/sh -c 'stty size; sleep 30' </dev/null >/dev/null || return 1
  [ "$(first_size d4)" = "24 80" ] || { echo "no terminal and no default should be 80x24" >&2; return 1; }
  # A person's own symlinks are followed: ~/.config kept somewhere else.
  as_user rm -rf "$HOME/.config" || return 1
  as_user mkdir "$HOME/dotfiles" || return 1
  as_user ln -s dotfiles "$HOME/.config" || return 1
  "$BACKMUX_TEST_BIN" config set detach-size 64 16 2>/dev/null || { echo "config set failed through a symlinked ~/.config" >&2; return 1; }
  grep -qx 'detach-size 64 16' "$HOME/dotfiles/backmux/config" || { echo "the setting did not follow the symlink" >&2; return 1; }
  [ -L "$HOME/.config" ] || { echo "config set replaced the symlink" >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" config get detach-size)" = "64 16" ] || return 1
  # Under sudo a launch may read the invoking user's settings; root does not
  # change them.
  if [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ]; then
    local rc
    [ "$(as_sudo_from_user "$BACKMUX_TEST_REAL_BIN" config get detach-size)" = "64 16" ] || { echo "sudo did not read the invoking user's setting" >&2; return 1; }
    set +e
    as_sudo_from_user "$BACKMUX_TEST_REAL_BIN" config set detach-size 90 20 >/dev/null 2>&1; rc=$?
    set -e
    [ "$rc" -eq 2 ] || { echo "sudo backmux config set exited $rc" >&2; return 1; }
    [ "$("$BACKMUX_TEST_BIN" config get detach-size)" = "64 16" ] || { echo "sudo changed the user's setting" >&2; return 1; }
  fi
}

# One grammar and one set of bounds for --size, config set, and resize. A
# refused size starts nothing and replaces nothing.
test_invalid_sizes_start_nothing() {
  local bad rc
  for bad in "0 40" "40 0" "1001 5" "5 1001" "-5 40" "12a 40" "120x" "x40" "120" ""; do
    set +e
    # shellcheck disable=SC2086
    "$BACKMUX_TEST_BIN" -dt --size $bad --name bad -- /bin/sh -c 'sleep 30' </dev/null >/dev/null 2>"$TEST_ROOT/size.err"; rc=$?
    set -e
    [ "$rc" -eq 1 ] || { echo "--size '$bad' exited $rc" >&2; cat "$TEST_ROOT/size.err" >&2; return 1; }
    grep -q -- '--size' "$TEST_ROOT/size.err" || { echo "--size '$bad': no explanation" >&2; return 1; }
    [ -z "$("$BACKMUX_TEST_BIN" list all -a | sed 1d)" ] || { echo "--size '$bad' started a process" >&2; "$BACKMUX_TEST_BIN" list all -a >&2; return 1; }
  done
  # --size never allocates a PTY by itself, and belongs to a launch.
  set +e
  "$BACKMUX_TEST_BIN" -d --size 120 40 -- /bin/sh -c 'sleep 30' </dev/null >/dev/null 2>"$TEST_ROOT/size.err"; rc=$?
  set -e
  [ "$rc" -eq 1 ] && grep -q 'add -t' "$TEST_ROOT/size.err" || { echo "--size without -t was not refused" >&2; return 1; }
  [ -z "$("$BACKMUX_TEST_BIN" list all -a | sed 1d)" ] || { echo "--size without -t started a process" >&2; return 1; }
  set +e
  "$BACKMUX_TEST_BIN" --size 120 40 list >/dev/null 2>&1; rc=$?
  set -e
  [ "$rc" -eq 1 ] || { echo "--size with a verb exited $rc" >&2; return 1; }

  "$BACKMUX_TEST_BIN" config set detach-size 100 30 2>/dev/null || return 1
  for bad in "0 40" "1001x5" "-5 40" "120" "90x25 7" "banana"; do
    set +e
    # shellcheck disable=SC2086
    "$BACKMUX_TEST_BIN" config set detach-size $bad >/dev/null 2>&1; rc=$?
    set -e
    [ "$rc" -eq 1 ] || { echo "config set detach-size '$bad' exited $rc" >&2; return 1; }
    [ "$("$BACKMUX_TEST_BIN" config get detach-size)" = "100 30" ] || { echo "a refused value replaced the saved one ('$bad')" >&2; return 1; }
  done
  set +e
  "$BACKMUX_TEST_BIN" config set no-such-setting 1 >/dev/null 2>&1; rc=$?
  set -e
  [ "$rc" -eq 1 ] || return 1

  # A saved value that is not a size (a hand edit) is not guessed at.
  printf 'detach-size banana\n' >"$HOME/.config/backmux/config" || return 1
  set +e
  "$BACKMUX_TEST_BIN" -dt --name guess -- /bin/sh -c 'sleep 30' </dev/null >/dev/null 2>"$TEST_ROOT/size.err"; rc=$?
  set -e
  [ "$rc" -eq 1 ] && grep -q 'saved detach-size' "$TEST_ROOT/size.err" || { echo "a bad saved size was not refused" >&2; cat "$TEST_ROOT/size.err" >&2; return 1; }
  [ -z "$("$BACKMUX_TEST_BIN" list all -a | sed 1d)" ] || { echo "a bad saved size started a process" >&2; return 1; }
  "$BACKMUX_TEST_BIN" config unset detach-size 2>/dev/null || return 1

  "$BACKMUX_TEST_BIN" -dt --size 80 24 --name live -- /bin/sh -c 'sleep 30' </dev/null >/dev/null || return 1
  for bad in "0 10" "10 0" "2000 10" "12a 10" "80"; do
    set +e
    # shellcheck disable=SC2086
    "$BACKMUX_TEST_BIN" resize live $bad >/dev/null 2>&1; rc=$?
    set -e
    [ "$rc" -eq 1 ] || { echo "resize '$bad' exited $rc" >&2; return 1; }
  done
  out_has '"cols": 80,' "$BACKMUX_TEST_BIN" peek live --json || { echo "a refused resize changed the size" >&2; return 1; }
}

# ---- panes, floating windows, and chat ------------------------------------

# The person's terminal: an outer TTY process running backmux attach TARGET, so
# `backmux peek TERM` is exactly what they would see and `backmux send TERM`
# types and clicks as they would.
start_term() {
  local term="$1" process="$2" cols="${3:-100}" rows="${4:-24}"
  "$BACKMUX_TEST_BIN" -dt --size "$cols" "$rows" --name "$term" -- "$BACKMUX_TEST_REAL_BIN" attach "$process" </dev/null >/dev/null || return 1
  wait_attached "$term" "$process"
}

# Plain attach is up when the terminal shows the process's screen: the
# alternate screen taken, and the process's first line there (if it has one
# yet). Then a moment's quiet, so the first keys are not raced.
wait_attached() {
  local term="$1" process="$2" i line
  for i in $(seq 1 80); do
    if out_has '"alt_screen": true' "$BACKMUX_TEST_BIN" peek "$term" --json; then
      line=$("$BACKMUX_TEST_BIN" peek "$process" 2>/dev/null | grep -v '^[[:space:]]*$' | head -1 || true)
      if [ -z "$line" ] || "$BACKMUX_TEST_BIN" peek "$term" | grep -qF -- "$line"; then
        "$BACKMUX_TEST_BIN" wait "$term" --idle 200 --timeout 3000 >/dev/null 2>&1 || true
        return 0
      fi
    fi
    sleep 0.1
  done
  echo "$term never showed $process" >&2
  "$BACKMUX_TEST_BIN" peek "$term" >&2
  return 1
}

# An inline launch (backmux shell from a shell) is up when its process is in
# the ledger and the terminal has gone quiet.
wait_launched() {
  local term="$1" process="$2" i
  for i in $(seq 1 80); do
    "$BACKMUX_TEST_BIN" inspect "$process" >/dev/null 2>&1 && break
    sleep 0.1
  done
  "$BACKMUX_TEST_BIN" inspect "$process" >/dev/null 2>&1 || { echo "$process never started" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait "$term" --idle 300 --timeout 5000 >/dev/null 2>&1 || true
}

# The Record Manager (prefix r), then the entry whose details show MARK
# (in its command), then Enter: the process joins as a pane and the manager closes.
pick_pane() {
  local term="$1" mark="$2" i
  "$BACKMUX_TEST_BIN" send "$term" -k C-Space -k r || return 1
  "$BACKMUX_TEST_BIN" wait "$term" --match 'Record Manager' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek "$term" >&2; return 1; }
  # the list opens on the active pane's entry: start from the top
  "$BACKMUX_TEST_BIN" send "$term" -k Up -k Up -k Up -k Up -k Up -k Up -k Up -k Up -k Up -k Up -k Up -k Up || return 1
  # Each step waits for the screen to settle: a slow runner stepped past the row between two looks.
  # The mark is looked for on the selected row's launch line ("...  in DIR"), not the rows' Command.
  for i in $(seq 1 24); do
    "$BACKMUX_TEST_BIN" wait "$term" --idle 200 --timeout 2000 >/dev/null 2>&1 || true
    if "$BACKMUX_TEST_BIN" peek "$term" | MARK="$mark" awk 'index($0, ENVIRON["MARK"]) && index($0, "  in ") { f = 1 } END { exit !f }'; then
      "$BACKMUX_TEST_BIN" send "$term" -k Enter || return 1
      wait_gone "$term" 'Record Manager' || return 1
      "$BACKMUX_TEST_BIN" wait "$term" --idle 300 --timeout 3000 >/dev/null 2>&1 || true
      return 0
    fi
    "$BACKMUX_TEST_BIN" send "$term" -k Down || return 1
  done
  echo "the Record Manager never showed $mark" >&2
  "$BACKMUX_TEST_BIN" peek "$term" >&2
  return 1
}

# The process with MARK as a new pane, the way a person adds one: a split
# of the active pane's window (the prefix then KEY: | beside, - above or
# below, / diagonal; Enter: a new terminal in the first empty window), then
# the Record Manager attaches the process into it. The split's shell waits
# at its prompt, so the attach ends it and the process takes its quad.
add_pane() {
  local term="$1" mark="$2" key="${3:-|}" before i
  before=$(mux_slots | wc -w)
  "$BACKMUX_TEST_BIN" send "$term" -k C-Space -k "$key" || return 1
  for i in $(seq 1 80); do [ "$(mux_slots | wc -w)" -gt "$before" ] && break; sleep 0.1; done
  [ "$(mux_slots | wc -w)" -gt "$before" ] || { echo "Ctrl-Space $key opened no terminal" >&2; "$BACKMUX_TEST_BIN" peek "$term" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait "$term" --idle 300 --timeout 3000 >/dev/null 2>&1 || true
  pick_pane "$term" "$mark"
}

# A backmux shell opens with chat up and the keyboard on the shell: the
# prefix then c gives chat the keyboard, and Esc puts it away.
put_chat_away() {
  "$BACKMUX_TEST_BIN" wait "$1" --match 'chat ->' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek "$1" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send "$1" -k C-Space -k c || return 1
  sleep 0.2
  "$BACKMUX_TEST_BIN" send "$1" -k Escape || return 1
  wait_gone "$1" 'chat ->'
}

# Where a piece of text sits on a TTY process's screen: "COL ROW" of its first
# occurrence, in cells from zero.
screen_pos() {
  "$BACKMUX_TEST_BIN" peek "$1" --json | python3 -c '
import json, sys
for row, line in enumerate(json.load(sys.stdin)["lines"]):
    col = line.find(sys.argv[1])
    if col >= 0:
        print(col, row)
        sys.exit(0)
sys.exit(1)' "$2"
}

# The terminal reports the mouse (the chat window is up, or the program asked
# for it): only then does a click sent to it arrive.
wait_mouse() {
  local i
  for i in $(seq 1 80); do
    out_has '"mouse": "\(click\|drag\|move\)"' "$BACKMUX_TEST_BIN" peek "$1" --json && return 0
    sleep 0.1
  done
  echo "$1 never asked for the mouse" >&2
  return 1
}

# Until a piece of text sits at COL ROW on a process's screen (a frame may still
# be on its way when the keys or clicks that caused it have been sent).
wait_pos() {
  local i
  for i in $(seq 1 80); do
    [ "$(screen_pos "$1" "$2" 2>/dev/null)" = "$3 $4" ] && return 0
    sleep 0.1
  done
  echo "'$2' never reached $3,$4 on $1's screen (it is at: $(screen_pos "$1" "$2" 2>/dev/null))" >&2
  "$BACKMUX_TEST_BIN" peek "$1" >&2
  return 1
}

wait_gone() {
  local i
  for i in $(seq 1 80); do
    "$BACKMUX_TEST_BIN" peek "$1" >"$TEST_ROOT/wait_gone.txt" 2>/dev/null || true
    grep -qF -- "$2" "$TEST_ROOT/wait_gone.txt" || return 0
    sleep 0.1
  done
  echo "'$2' never left $1's screen" >&2
  "$BACKMUX_TEST_BIN" peek "$1" >&2
  return 1
}

# A fresh launch on a terminal starts inline: no alternate screen, nothing
# cleared - the lines already on the screen stay, the program goes on below
# them, chat opens over them without wiping the screen and leaves nothing of
# itself behind (Esc puts it away), and nothing is reprinted when the
# program ends. A program that takes the whole screen (vim) gives it back on
# detach. (backmux shell is the exception: it starts on a cleared screen.)
test_inline_launch_keeps_the_screen() {
  "$BACKMUX_TEST_BIN" detach --size 80 16 --name term -- /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term 'echo line-one; echo line-two' -k Enter || { echo "could not type into the new terminal" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --regex '^line-two$' --timeout 5000 >/dev/null || { echo "the shell did not print its two lines in 5 s" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term "\"$BACKMUX_TEST_REAL_BIN\" call --name inl -- /bin/sh" -k Enter || { echo "could not type the launch" >&2; return 1; }
  wait_launched term inl || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  out_has '^line-one$' "$BACKMUX_TEST_BIN" peek term || { echo "the launch wiped the screen" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  out_has '"alt_screen": false' "$BACKMUX_TEST_BIN" peek term --json || { echo "the launch took the alternate screen" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k c || return 1
  "$BACKMUX_TEST_BIN" wait term --regex 'chat -> ' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  out_has '^line-one' "$BACKMUX_TEST_BIN" peek term || { echo "chat wiped the screen" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  # one program and chat for a moment: no bar, no name bar (its size stays)
  if "$BACKMUX_TEST_BIN" peek term | grep -q ' Info \|┤ inl ├'; then echo "chat over one program brought the bar" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; fi
  # Esc puts chat away: chat works from the keyboard alone
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  wait_gone term 'chat ->' || { echo "Esc did not put chat away" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term 'echo inside' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --regex '^inside$' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term 'exit' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait inl --exit --timeout 5000 >/dev/null 2>&1 || true
  sleep 0.5
  [ "$("$BACKMUX_TEST_BIN" peek term | grep -c '^inside$')" -eq 1 ] || { echo "the last screen was reprinted" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  out_has '^line-two$' "$BACKMUX_TEST_BIN" peek term || return 1
  # Split the alternate-screen sequence and print the marker after both writes.
  # Detach must restore the original screen even when the sequence spans reads.
  "$BACKMUX_TEST_BIN" send term "\"$BACKMUX_TEST_REAL_BIN\" call --name full -- sh -c 'printf \"\\033[?104\"; sleep 0.3; printf \"9h\\033[H\\033[2JFULL-%s\" SCREEN; exec cat'" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --match FULL-SCREEN --timeout 8000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k ']' || return 1
  wait_gone term FULL-SCREEN || return 1
  out_has '^line-one$' "$BACKMUX_TEST_BIN" peek term || { echo "detaching did not bring the screen back" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" end full term >/dev/null 2>&1 || true
}

# The Record Manager offers to attach only what can be attached: a process
# whose broker and program were killed outright (record and console file
# left behind) is listed as ended; a living one as a terminal.
test_attach_list_only_living() {
  local bpid
  "$BACKMUX_TEST_BIN" detach --name alive -- sh -c 'echo ALIVE; exec cat' mark-alive >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name corpse -- sh -c 'exec sleep 300' mark-corpse >/dev/null || return 1
  bpid=$("$BACKMUX_TEST_BIN" inspect corpse | sed -n 's/^  "broker_pid": \([0-9]*\),$/\1/p')
  [ -n "$bpid" ] || { echo "no broker pid" >&2; return 1; }
  kill -9 -- "-$bpid" 2>/dev/null || kill -9 "$bpid"
  sleep 0.3
  "$BACKMUX_TEST_BIN" detach --name host -- sh -c 'exec cat' >/dev/null || return 1
  start_term term host || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k r || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Record Manager' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  out_has ' alive  *cat  *Running ' "$BACKMUX_TEST_BIN" peek term || { echo "a living process is not listed as running cat" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  ! out_has ' corpse ' "$BACKMUX_TEST_BIN" peek term || { echo "a dead process is listed on Running" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Tab || return 1
  "$BACKMUX_TEST_BIN" wait term --regex " corpse  *sh -c 'exec sleep 300'.*Ended " --timeout 5000 >/dev/null || { echo "a dead process is not listed as ended, with what it ran" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  "$BACKMUX_TEST_BIN" end alive host term >/dev/null 2>&1 || true
}

# Detaching says so in one line, naming what was let go: inline the screen
# stays as it was, so without it nothing shows anything happened. A newer
# attach taking the process is not a detach and says nothing. After a split
# the screen is the compositor's: the person's lines above the launch do not
# show through, and each pane's name bar shows its letter and its name (A
# the first, on the left; B the new one, on the right).
test_detach_says_so_and_split_is_clean() {
  local i
  "$BACKMUX_TEST_BIN" detach --name dside -- sh -c 'echo DSIDE-UP; exec cat' mark-dside >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --size 100 20 --name dterm -- /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send dterm "echo PERSON-LINE" -k Enter || return 1
  "$BACKMUX_TEST_BIN" send dterm "\"$BACKMUX_TEST_REAL_BIN\" call --name dinl -- /bin/sh" -k Enter || return 1
  wait_launched dterm dinl || { "$BACKMUX_TEST_BIN" peek dterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send dterm -k C-Space -k ']' || return 1
  "$BACKMUX_TEST_BIN" wait dterm --regex '^backmux: detached dinl$' --timeout 5000 >/dev/null || { echo "detach said nothing" >&2; "$BACKMUX_TEST_BIN" peek dterm >&2; return 1; }
  # attach again, split: nothing stale shows through
  "$BACKMUX_TEST_BIN" send dterm "\"$BACKMUX_TEST_REAL_BIN\" attach dinl" -k Enter || return 1
  wait_attached dterm dinl || return 1
  add_pane dterm mark-dside '|' || return 1
  "$BACKMUX_TEST_BIN" wait dterm --match 'DSIDE-UP' --timeout 5000 >/dev/null || return 1
  if "$BACKMUX_TEST_BIN" peek dterm | grep -q 'PERSON-LINE'; then echo "stale text over the panes" >&2; "$BACKMUX_TEST_BIN" peek dterm >&2; return 1; fi
  out_has '^─ w1A ─.*┤ dinl ├.*┬─ w1B ─.*┤ dside ├' "$BACKMUX_TEST_BIN" peek dterm || { echo "the name bars are not A dinl, B dside (with no [|]: A and B make columns either way)" >&2; "$BACKMUX_TEST_BIN" peek dterm >&2; return 1; }
  # a click on the right pane focuses it; the prefix then q detaches that
  # pane (dside) only; dinl is plain attach again, and the next one leaves
  wait_mouse dterm || return 1
  "$BACKMUX_TEST_BIN" send dterm --mouse "click,70,5" || return 1
  sleep 0.3
  "$BACKMUX_TEST_BIN" send dterm -k C-Space -k ']' || return 1
  wait_gone dterm '│' || { echo "detaching a pane did not close it" >&2; return 1; }
  out_has 'Running .* dside$' "$BACKMUX_TEST_BIN" list || { echo "the detached pane's process stopped" >&2; return 1; }
  if "$BACKMUX_TEST_BIN" peek dterm | grep -q '^backmux: detached'; then echo "a pane's detach left the terminal" >&2; "$BACKMUX_TEST_BIN" peek dterm >&2; return 1; fi
  "$BACKMUX_TEST_BIN" send dterm -k C-Space -k ']' || return 1
  "$BACKMUX_TEST_BIN" wait dterm --regex '^backmux: detached dinl$' --timeout 5000 >/dev/null || { echo "the last detach did not say so" >&2; "$BACKMUX_TEST_BIN" peek dterm >&2; return 1; }
  # the split was on the alternate screen: the person's own screen is back
  # as it was - their line whole, no split lines, no picker, no footers
  out_has '^PERSON-LINE$' "$BACKMUX_TEST_BIN" peek dterm || { echo "the person's screen did not come back" >&2; "$BACKMUX_TEST_BIN" peek dterm >&2; return 1; }
  out_has 'call --name dinl -- /bin/sh$' "$BACKMUX_TEST_BIN" peek dterm || { echo "the person's command line was cut" >&2; "$BACKMUX_TEST_BIN" peek dterm >&2; return 1; }
  if "$BACKMUX_TEST_BIN" peek dterm | grep -q '│\|Processes\|┤ dinl ├\| Info '; then echo "the split left marks on the person's screen" >&2; "$BACKMUX_TEST_BIN" peek dterm >&2; return 1; fi
  "$BACKMUX_TEST_BIN" end dside dinl dterm >/dev/null 2>&1 || true
}

# kill -9 cannot be caught, so a guard child gives the terminal back: its
# settings, mouse reporting off, off the alternate screen - a terminal left
# reporting every mouse movement into the shell is unusable. The processes run on.
test_kill_9_gives_the_terminal_back() {
  local cpid i
  "$BACKMUX_TEST_BIN" detach --name app -- sh -c 'echo APP-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --size 100 24 --name term -- /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term "exec_attach() { \"$BACKMUX_TEST_REAL_BIN\" attach app; }; exec_attach" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --match APP-UP --timeout 8000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k c || return 1
  "$BACKMUX_TEST_BIN" wait term --regex 'chat -> ' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  out_has '"mouse": "drag"' "$BACKMUX_TEST_BIN" peek term --json || { echo "the compositor did not ask for the mouse" >&2; return 1; }
  cpid=""
  for i in $(seq 1 20); do
    cpid=$(pgrep -f "$BACKMUX_TEST_REAL_BIN attach app" | head -1)
    [ -n "$cpid" ] && break
    sleep 0.1
  done
  [ -n "$cpid" ] || { echo "no attach client to kill" >&2; return 1; }
  kill -9 "$cpid"
  for i in $(seq 1 40); do
    out_has '"mouse": "none"' "$BACKMUX_TEST_BIN" peek term --json && break
    sleep 0.1
  done
  out_has '"mouse": "none"' "$BACKMUX_TEST_BIN" peek term --json || { echo "mouse reporting was left on" >&2; "$BACKMUX_TEST_BIN" peek term --json >&2; return 1; }
  out_has '"alt_screen": false' "$BACKMUX_TEST_BIN" peek term --json || { echo "left on the alternate screen" >&2; return 1; }
  out_has 'Running .* app$' "$BACKMUX_TEST_BIN" list || { echo "the process did not run on" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end app term >/dev/null 2>&1 || true
}

# Place panes by name and select a pane in window 1.
arrange_panes() {
  local term="$1" last="" n k
  shift
  while [ $# -ge 2 ]; do "$BACKMUX_TEST_BIN" swap "$1" "$2" 2>/dev/null || return 1; last="$1"; shift 2; done
  "$BACKMUX_TEST_BIN" send "$term" -k C-Space -k 1 || return 1
  sleep 0.3
  # the last pane named is made the active one (Ctrl-Space g lists panes by address)
  n=$(mux_slots | tr ' ' '\n' | grep -n ":$last\$" | cut -d: -f1)
  "$BACKMUX_TEST_BIN" send "$term" -k C-Space -k g || return 1
  for ((k = 1; k < ${n:-1}; k++)); do "$BACKMUX_TEST_BIN" send "$term" -k Down || return 1; done
  "$BACKMUX_TEST_BIN" send "$term" -k Enter || return 1
  sleep 0.4
}
test_panes_attach_beside_and_hand_back() {
  local p1col p2col
  "$BACKMUX_TEST_BIN" detach --name p1 -- sh -c 'stty -echo; echo P1-UP; exec cat' mark-one >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name p2 -- sh -c 'stty -echo; echo P2-UP; exec cat' mark-two >/dev/null || return 1
  # p2 is attached in another terminal: the attach list still shows it and
  # takes it, and that terminal lets go
  start_term other p2 || return 1
  start_term term p1 || return 1
  if "$BACKMUX_TEST_BIN" peek term | grep -q '│'; then echo "a lone process was split" >&2; return 1; fi
  # Ctrl-Space | splits p1's window; p2 is attached into the split
  add_pane term mark-two '|' || return 1
  "$BACKMUX_TEST_BIN" wait other --timeout 8000 >/dev/null 2>&1 || { echo "the other terminal kept p2" >&2; "$BACKMUX_TEST_BIN" peek other >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --match 'P2-UP' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  [ "$(mux_slots)" = "11A:p1 11B:p2 " ] || { echo "the attached pane did not take the split's quad: $(mux_slots)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --match '│' --timeout 5000 >/dev/null || { echo "no split once p2 was put beside p1" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  p1col=$(screen_pos term P1-UP | cut -d' ' -f1); p2col=$(screen_pos term P2-UP | cut -d' ' -f1)
  [ "$p2col" -gt "$p1col" ] || { echo "the new pane is not on the right ($p2col vs $p1col)" >&2; return 1; }
  # keys go to the focused pane: the new one
  "$BACKMUX_TEST_BIN" send term to-two --enter || return 1
  "$BACKMUX_TEST_BIN" wait p2 --regex '^to-two$' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek p2 >&2; return 1; }
  if "$BACKMUX_TEST_BIN" peek p1 | grep -q 'to-two'; then echo "keys reached the unfocused pane" >&2; return 1; fi
  # a click on the left pane moves focus there; the click itself is not typed
  wait_mouse term || return 1
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((p1col + 2)),5" || return 1
  sleep 0.3
  "$BACKMUX_TEST_BIN" send term to-one --enter || return 1
  "$BACKMUX_TEST_BIN" wait p1 --regex '^to-one$' --timeout 5000 >/dev/null || { echo "the click did not move focus" >&2; "$BACKMUX_TEST_BIN" peek p1 >&2; return 1; }
  # p2 ends: one pane is left, and that is plain attach again
  "$BACKMUX_TEST_BIN" end p2 >/dev/null 2>&1 || return 1
  wait_gone term '│' || return 1
  "$BACKMUX_TEST_BIN" send term back-plain --enter || return 1
  "$BACKMUX_TEST_BIN" wait p1 --regex '^back-plain$' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek p1 >&2; return 1; }
  # detach with panes up: the active pane (p3) lets go, p1 is plain attach
  # again, the next detach ends the attach; everything keeps running
  "$BACKMUX_TEST_BIN" detach --name p3 -- sh -c 'echo P3-UP; exec cat' mark-three >/dev/null || return 1
  add_pane term mark-three '|' || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k ']' || return 1
  wait_gone term '│' || { echo "detaching a pane did not close it" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k ']' || return 1
  "$BACKMUX_TEST_BIN" wait term --timeout 8000 >/dev/null 2>&1 || { echo "detach did not end the attach" >&2; return 1; }
  out_has 'Running .* p1$' "$BACKMUX_TEST_BIN" list || return 1
  out_has 'Running .* p3$' "$BACKMUX_TEST_BIN" list || return 1
  "$BACKMUX_TEST_BIN" end p1 p3 >/dev/null 2>&1 || true
}

# Four panes to a window: A left, B right, C under A, D under B; the fifth
# opens window 2. The prefix then s swaps by place (a letter alone is the
# active pane's window, a number and a letter any window): two places with
# panes trade them; a free place reshapes its window (B leaving ABCD makes
# ACD). backmux swap takes names, ids or places. Window mode goes to a window
# by number; move mode sends the active pane to one (the view stays); z fills
# the screen with the active pane; pane mode's g jumps to a pane by name.
mux_slots() {
  local f
  for f in "$HOME"/.local/state/backmux/chat/mux.*; do
    [ -f "$f" ] || continue
    case "${f##*/}" in mux.*.*) ;; mux.*) grep -v '^view\|^shown' "$f" | awk '{print $1":"$3}' | tr '\n' ' ' ;; esac
  done
}
# where the view shows each pane (sort, spread and pack move panes on screen only)
mux_shown() {
  local f
  for f in "$HOME"/.local/state/backmux/chat/mux.*; do
    [ -f "$f" ] || continue
    case "${f##*/}" in mux.*.*) ;; mux.*) grep '^shown' "$f" | awk '{print $2":"$3}' | tr '\n' ' ' ;; esac
  done
}
mux_view() {
  local f
  for f in "$HOME"/.local/state/backmux/chat/mux.*; do
    [ -f "$f" ] || continue
    case "${f##*/}" in mux.*.*) ;; mux.*) sed -n 's/^view //p' "$f" ;; esac
  done
}
test_panes_windows_and_swap() {
  local i rc c1 c2 r1 r3
  for i in 1 2 3 4 5; do
    "$BACKMUX_TEST_BIN" detach --name "q$i" -- sh -c "echo W$i-UP; exec cat" "mark-q$i" >/dev/null || return 1
  done
  start_term term q1 120 30 || return 1
  for i in 2 3 4 5; do add_pane term "mark-q$i" Enter || return 1; done
  # each new terminal took quad A of the first empty window, and the attach its place
  for i in $(seq 1 30); do [ "$(mux_slots)" = "11A:q1 12A:q2 13A:q3 14A:q4 15A:q5 " ] && break; sleep 0.1; done
  [ "$(mux_slots)" = "11A:q1 12A:q2 13A:q3 14A:q4 15A:q5 " ] || { echo "attaches not one to a window: $(mux_slots)" >&2; return 1; }
  arrange_panes term q2 w1B q3 w1C q4 w1D q5 w2A || return 1
  [ "$(mux_slots)" = "11A:q1 11B:q2 11C:q3 11D:q4 12A:q5 " ] || { echo "slots: $(mux_slots)" >&2; return 1; }
  # back to window 1, where the four sit A B / C D
  "$BACKMUX_TEST_BIN" send term -k C-Space -k 1 || return 1
  for i in $(seq 1 30); do [ "$(mux_view)" = 0 ] && break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" wait term --match W4-UP --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  c1=$(screen_pos term W1-UP | cut -d' ' -f1); c2=$(screen_pos term W2-UP | cut -d' ' -f1)
  r1=$(screen_pos term W1-UP | cut -d' ' -f2); r3=$(screen_pos term W3-UP | cut -d' ' -f2)
  [ "$c1" -lt "$c2" ] || { echo "A is not left of B ($c1 vs $c2)" >&2; return 1; }
  [ "$r3" -gt "$r1" ] && [ "$(screen_pos term W3-UP | cut -d' ' -f1)" = "$c1" ] || { echo "C is not under A" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  [ "$(screen_pos term W4-UP | cut -d' ' -f1)" = "$c2" ] || { echo "D is not under B" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  # swap A and C by their letters
  "$BACKMUX_TEST_BIN" wait term --regex ' w1A .*┤ q1 ├' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  out_has ' w1C .*┤ q3 ├' "$BACKMUX_TEST_BIN" peek term || return 1
  "$BACKMUX_TEST_BIN" swap w1A,w1C 2>/dev/null || return 1
  for i in $(seq 1 30); do [ "$(mux_slots)" = "11A:q3 11B:q2 11C:q1 11D:q4 12A:q5 " ] && break; sleep 0.1; done
  [ "$(mux_slots)" = "11A:q3 11B:q2 11C:q1 11D:q4 12A:q5 " ] || { echo "swap a c: $(mux_slots)" >&2; return 1; }
  # backmux swap: names, ids or labels
  "$BACKMUX_TEST_BIN" swap q3,q1 2>/dev/null || return 1
  [ "$(mux_slots)" = "11A:q1 11B:q2 11C:q3 11D:q4 12A:q5 " ] || { echo "swap q3,q1: $(mux_slots)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" swap q1 w2A 2>/dev/null || return 1
  [ "$(mux_slots)" = "11A:q5 11B:q2 11C:q3 11D:q4 12A:q1 " ] || { echo "swap q1 w2A: $(mux_slots)" >&2; return 1; }
  rc=0; "$BACKMUX_TEST_BIN" swap A,C 2>"$TEST_ROOT/swap.err" || rc=$?
  [ "$rc" -eq 1 ] && grep -q 'not a pane' "$TEST_ROOT/swap.err" || { echo "swap took a bare letter (rc=$rc)" >&2; cat "$TEST_ROOT/swap.err" >&2; return 1; }
  # to a free quad: B goes to 2B; window 1 keeps A, C, D (ACD: A across the
  # top) and window 2 becomes AB; the view stays
  "$BACKMUX_TEST_BIN" swap w1B w2B 2>/dev/null || return 1
  for i in $(seq 1 30); do [ "$(mux_slots)" = "11A:q5 11C:q3 11D:q4 12A:q1 12B:q2 " ] && break; sleep 0.1; done
  [ "$(mux_slots)" = "11A:q5 11C:q3 11D:q4 12A:q1 12B:q2 " ] || { echo "swap b 2b: $(mux_slots)" >&2; return 1; }
  [ "$(mux_view)" = 0 ] || { echo "the view followed the pane sent away" >&2; return 1; }
  # Ctrl-Space 1-9: an empty window says so; a window with panes is shown
  "$BACKMUX_TEST_BIN" send term -k C-Space -k 7 || return 1
  # (in full: the window's [|] gives way to it while it shows)
  "$BACKMUX_TEST_BIN" wait term --regex '^─ w1A ─ w7 is empty ' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k 2 || return 1
  for i in $(seq 1 20); do [ "$(mux_view)" = 1 ] && break; sleep 0.1; done
  [ "$(mux_view)" = 1 ] || { echo "Ctrl-Space 2 did not show window 2" >&2; return 1; }
  # Ctrl-Space m, then 3: the active pane to window 3; the view stays on window 2
  "$BACKMUX_TEST_BIN" send term -k C-Space -k m -k 3 || return 1
  for i in $(seq 1 20); do mux_slots | grep -q '13A:' && break; sleep 0.1; done
  mux_slots | grep -Eq '(^| )13A:q[0-9]' || { echo "the move did not reach window 3: $(mux_slots)" >&2; return 1; }
  [ "$(mux_view)" = 1 ] || { echo "the view followed the moved pane" >&2; return 1; }
  # pane mode g: the panes by name; Enter on the first goes to its window
  "$BACKMUX_TEST_BIN" send term -k C-Space -k g || return 1
  "$BACKMUX_TEST_BIN" wait term --regex ' w1A +q5 ' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Enter || return 1
  for i in $(seq 1 20); do [ "$(mux_view)" = 0 ] && break; sleep 0.1; done
  [ "$(mux_view)" = 0 ] || { echo "jumping by name did not go to window 1" >&2; return 1; }
  # z: the active pane fills the screen, and back
  "$BACKMUX_TEST_BIN" wait term --match '│' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k z || return 1
  wait_gone term '│' || { echo "z did not fill the screen" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k z || return 1
  "$BACKMUX_TEST_BIN" wait term --match '│' --timeout 5000 >/dev/null || { echo "z did not toggle back" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k ']' || return 1
  "$BACKMUX_TEST_BIN" end q1 q2 q3 q4 q5 >/dev/null 2>&1 || true
}

# Every pane's name bar shows its letter, its name boxed, and its status;
# the prefix then i hides the name bars and brings them back, the prefix
# then f the bar along the bottom. a puts the panes in name order in the
# places they had, w spreads them one to a window, d packs them four to a
# window. The prefix then \ locks the active pane: its name bar says LOCKED,
# Alt-arrows go to its program instead of moving between panes, and the
# prefix still works (prefix \ unlocks). n renames the active pane and ;
# saves it, both typed into its name box: Enter gives the name (the one it
# had is a fine answer), Esc gives up.
test_footers_lock_rearrange_and_names() {
  local n i c r
  for n in zed yak xray; do
    "$BACKMUX_TEST_BIN" detach --name "$n" -- sh -c "stty -echo; echo $n-UP; exec cat" "mark-$n" >/dev/null || return 1
  done
  start_term term zed 120 30 || return 1
  add_pane term mark-yak Enter || return 1
  add_pane term mark-xray Enter || return 1
  arrange_panes term yak w1B xray w1C || return 1
  "$BACKMUX_TEST_BIN" wait term --regex ' w1C .*┤ xray ├' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  out_has '^─ .[|-]. ─ w1A ─.*┤ zed ├' "$BACKMUX_TEST_BIN" peek term || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  out_has '┬─ w1B ─.*┤ yak ├' "$BACKMUX_TEST_BIN" peek term || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k i || return 1
  wait_gone term '┤ zed ├' || { echo "i did not hide the name bars" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k i || return 1
  "$BACKMUX_TEST_BIN" wait term --match '┤ zed ├' --timeout 5000 >/dev/null || { echo "i did not bring the name bars back" >&2; return 1; }
  out_has ' Info ' "$BACKMUX_TEST_BIN" peek term || { echo "no bar with panes up" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k f || return 1
  wait_gone term ' Info ' || { echo "f did not hide the bar" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k f || return 1
  "$BACKMUX_TEST_BIN" wait term --match ' Info ' --timeout 5000 >/dev/null || { echo "f did not bring the bar back" >&2; return 1; }
  # views, toggled on and off, never touch the base: a sorts by name in the
  # same places, w spreads one to a window, d packs four to a window
  "$BACKMUX_TEST_BIN" send term -k C-Space -k a || return 1
  for i in $(seq 1 30); do [ "$(mux_shown)" = "11A:xray 11B:yak 11C:zed " ] && break; sleep 0.1; done
  [ "$(mux_shown)" = "11A:xray 11B:yak 11C:zed " ] || { echo "a: $(mux_shown)" >&2; return 1; }
  [ "$(mux_slots)" = "11A:zed 11B:yak 11C:xray " ] || { echo "sorting moved the base: $(mux_slots)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k w || return 1
  for i in $(seq 1 30); do [ "$(mux_shown)" = "11A:xray 12A:yak 13A:zed " ] && break; sleep 0.1; done
  [ "$(mux_shown)" = "11A:xray 12A:yak 13A:zed " ] || { echo "w: $(mux_shown)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k a || return 1
  for i in $(seq 1 30); do [ "$(mux_shown)" = "11A:zed 12A:yak 13A:xray " ] && break; sleep 0.1; done
  [ "$(mux_shown)" = "11A:zed 12A:yak 13A:xray " ] || { echo "sort off, still spread: $(mux_shown)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k a -k C-Space -k q || return 1
  for i in $(seq 1 30); do [ "$(mux_shown)" = "11A:xray 11B:yak 11C:zed " ] && break; sleep 0.1; done
  [ "$(mux_shown)" = "11A:xray 11B:yak 11C:zed " ] || { echo "d: $(mux_shown)" >&2; return 1; }
  [ "$(mux_slots)" = "11A:zed 11B:yak 11C:xray " ] || { echo "the views moved the base: $(mux_slots)" >&2; return 1; }
  # the active pane is xray (the last attached, followed through each
  # rearrangement): lock it
  "$BACKMUX_TEST_BIN" send term -k C-Space --text '\' || return 1
  # (its label says where it is in the base, 1C, wherever the view shows it;
  # with Quadrants on, no [|]: the setting changes nothing there)
  "$BACKMUX_TEST_BIN" wait term --regex '^─ w1C ─ LOCKED .*┤ xray ├' --timeout 5000 >/dev/null || { echo "no LOCKED in the name bar" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k M-Right || return 1
  "$BACKMUX_TEST_BIN" send term to-xray --enter || return 1
  "$BACKMUX_TEST_BIN" wait xray --match 'to-xray' --timeout 5000 >/dev/null || { echo "locked, Alt-Right still moved the keys" >&2; "$BACKMUX_TEST_BIN" peek xray >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space --text '\' || return 1
  wait_gone term LOCKED || { echo "the prefix did not unlock" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k M-Right || return 1
  sleep 0.3
  "$BACKMUX_TEST_BIN" send term to-yak --enter || return 1
  "$BACKMUX_TEST_BIN" wait yak --match 'to-yak' --timeout 5000 >/dev/null || { echo "Alt-Right did not move to B" >&2; "$BACKMUX_TEST_BIN" peek yak >&2; return 1; }
  # rename B: Esc gives up, Enter renames
  "$BACKMUX_TEST_BIN" send term -k C-Space -k n || return 1
  "$BACKMUX_TEST_BIN" wait term --regex ' Rename .*┤ yak ' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  wait_gone term ' Rename ' || return 1
  out_has 'Running .* yak$' "$BACKMUX_TEST_BIN" list || { echo "Esc renamed it" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k n -k Backspace --text m -k Enter || return 1
  for i in $(seq 1 30); do out_has 'Running .* yam$' "$BACKMUX_TEST_BIN" list && break; sleep 0.1; done
  out_has 'Running .* yam$' "$BACKMUX_TEST_BIN" list || { echo "n did not rename yak to yam" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --regex '┬─ w1B ─.*┤ yam ├' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  # a click in the name box types a new name over it; a click elsewhere keeps it
  read -r c r < <(screen_pos term '┤ yam ├') || return 1
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 3)),$r" || return 1
  "$BACKMUX_TEST_BIN" wait term --regex ' Rename .*┤ yam ' --timeout 5000 >/dev/null || { echo "a click in the name box did not ask for a name" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term --text zzz || return 1
  "$BACKMUX_TEST_BIN" send term --mouse "click,5,10" || return 1
  wait_gone term ' Rename ' || { echo "a click elsewhere did not keep the name" >&2; return 1; }
  out_has 'Running .* yam$' "$BACKMUX_TEST_BIN" list || { echo "a click elsewhere renamed it" >&2; return 1; }
  # save C (zed) under the name it has: Esc gives up, Enter saves
  out_has '"saved": false' "$BACKMUX_TEST_BIN" inspect zed || return 1
  "$BACKMUX_TEST_BIN" send term -k M-Left -k M-Down || return 1
  sleep 0.3
  "$BACKMUX_TEST_BIN" send term -k C-Space --text ';' || return 1
  "$BACKMUX_TEST_BIN" wait term --regex ' Save as .*┤ zed ' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  wait_gone term ' Save as ' || return 1
  out_has '"saved": false' "$BACKMUX_TEST_BIN" inspect zed || { echo "Esc saved it" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space --text ';' -k Enter || return 1
  for i in $(seq 1 30); do out_has '"saved": true' "$BACKMUX_TEST_BIN" inspect zed && break; sleep 0.1; done
  out_has '"saved": true' "$BACKMUX_TEST_BIN" inspect zed || { echo "; Enter did not save zed" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  # saved already: ; updates the launch record at once, with no prompt
  "$BACKMUX_TEST_BIN" send term -k C-Space --text ';' && "$BACKMUX_TEST_BIN" wait term --regex ' w1A.* updated .*┤ zed ' --timeout 5000 >/dev/null && ! out_has ' Save as ' "$BACKMUX_TEST_BIN" peek term || { echo "; on a saved pane did not update it at once" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space -k ']' || return 1
  "$BACKMUX_TEST_BIN" end zed yam xray term >/dev/null 2>&1 || true
}

# Chat belongs to the person, not to any process: the prefix then c over whatever is
# on screen, under the person's chat name. It lists agent harnesses only,
# each with the harness's name. A message arrives behind the header naming
# the person and how to reply. A reply comes back into chat. Opened in
# another terminal, chat moves there with its draft.
test_chat_is_the_persons() {
  local me rid
  fake_harness codex || return 1
  "$BACKMUX_TEST_BIN" detach --name rcv -- "$TEST_ROOT/bin/codex" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name other -- sh -c 'echo OTHER-UP; exec cat' >/dev/null || return 1
  start_term term other || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k c || return 1
  "$BACKMUX_TEST_BIN" wait term --regex '[a-z0-9_-]+ chat -> ' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  me=$("$BACKMUX_TEST_BIN" peek term | grep -o '[a-z0-9_-]* chat -> ' | head -1 | cut -d' ' -f1)
  [ -n "$me" ] || return 1
  # a first open is Select recipient (no Tab: with nothing chosen yet it would pick); typing narrows the list, Enter picks
  "$BACKMUX_TEST_BIN" wait term --match 'Select recipient' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --regex 'rcv +codex' --timeout 5000 >/dev/null || { echo "the agent is not listed with its harness" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  if "$BACKMUX_TEST_BIN" peek term | grep -q '  other'; then echo "a program that is no agent is listed" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; fi
  "$BACKMUX_TEST_BIN" send term --text rcv -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'chat -> rcv · codex' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term 'with header' --enter || return 1
  "$BACKMUX_TEST_BIN" wait rcv --regex "^typed:\\[msg from $me; reply: backmux msg $me \"\\.\\.\\.\"\\] with header\$" --timeout 5000 >/dev/null ||
    { echo "the message did not arrive behind its header" >&2; "$BACKMUX_TEST_BIN" peek rcv >&2; return 1; }
  # a reply, as an agent would send it, lands in chat
  rid=$("$BACKMUX_TEST_BIN" inspect rcv | sed -n 's/^  "id": "\(.*\)",$/\1/p')
  BACKMUX_ID="$rid" "$BACKMUX_TEST_BIN" msg "$me" 'pong from rcv' >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'pong from rcv' --timeout 5000 >/dev/null || { echo "the reply did not reach chat" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  if "$BACKMUX_TEST_BIN" peek other | grep -q 'chat ->\|pong'; then echo "chat was drawn into a program's screen" >&2; return 1; fi
  # another terminal opens chat: it moves there, with the conversation
  start_term term2 rcv || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k c || return 1
  "$BACKMUX_TEST_BIN" wait term2 --match 'chat -> rcv' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term2 >&2; return 1; }
  out_has 'pong from rcv' "$BACKMUX_TEST_BIN" peek term2 || { echo "the conversation did not follow" >&2; "$BACKMUX_TEST_BIN" peek term2 >&2; return 1; }
  wait_gone term 'chat ->' || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k c || return 1
  wait_gone term2 'chat ->' || return 1
  "$BACKMUX_TEST_BIN" end rcv other >/dev/null 2>&1 || true
}

# Chat's x closes it, and its title bar drags it (send --mouse takes 0-based
# columns and rows). Closed, the compositor has nothing left to show over
# one pane: plain attach again, mouse reporting off.
test_chat_close_and_drag() {
  local row col top
  "$BACKMUX_TEST_BIN" detach --name cx -- sh -c 'echo CX-UP; exec cat' >/dev/null || return 1
  start_term term cx || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k c || return 1
  "$BACKMUX_TEST_BIN" wait term --regex 'chat -> ' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  top=$(screen_pos term 'chat -> ' | cut -d' ' -f2)
  "$BACKMUX_TEST_BIN" send term --mouse "press,60,$top" --mouse "drag,30,$((top + 6))" --mouse "release,30,$((top + 6))" || return 1
  for i in $(seq 1 30); do [ "$(screen_pos term 'chat -> ' | cut -d' ' -f2)" = $((top + 6)) ] && break; sleep 0.1; done
  [ "$(screen_pos term 'chat -> ' | cut -d' ' -f2)" = $((top + 6)) ] || { echo "the title bar did not drag" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  read -r col row < <("$BACKMUX_TEST_BIN" peek term --json | python3 -c '
import json, sys
for r, line in enumerate(json.load(sys.stdin)["lines"]):
    if "\u00d7" in line: print(line.index("\u00d7"), r); break')
  [ -n "$col" ] || { echo "no x on chat" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term --mouse "click,$col,$row" || return 1
  wait_gone term 'chat -> ' || { echo "the x did not close chat" >&2; return 1; }
  for i in $(seq 1 30); do out_has '"mouse": "none"' "$BACKMUX_TEST_BIN" peek term --json && break; sleep 0.1; done
  out_has '"mouse": "none"' "$BACKMUX_TEST_BIN" peek term --json || { echo "closing chat left the compositor up" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end cx term >/dev/null 2>&1 || true
}

# The prefix waits for the next key, however long: the prefix twice is one
# Ctrl-Space for the program; the prefix and anything that is not one of
# backmux's keys is cancelled, both dropped; the prefix then ? shows the
# keys, any key puts them away, and the screen is plain attach again.
test_lead_key_commands_and_cancel() {
  "$BACKMUX_TEST_BIN" detach --name kp -- sh -c 'stty raw -echo; echo KP-UP; exec cat -v' >/dev/null || return 1
  start_term term kp 80 24 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space || return 1
  sleep 0.5
  "$BACKMUX_TEST_BIN" send term -k C-Space || return 1
  "$BACKMUX_TEST_BIN" wait kp --match '^@' --timeout 5000 >/dev/null || { echo "the prefix twice did not send one" >&2; "$BACKMUX_TEST_BIN" peek kp >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k C-Space --text k || return 1
  "$BACKMUX_TEST_BIN" send term --text y || return 1
  "$BACKMUX_TEST_BIN" wait kp --match '^@y' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek kp >&2; return 1; }
  if "$BACKMUX_TEST_BIN" peek kp | grep -q 'k'; then echo "a cancelled key reached the program" >&2; "$BACKMUX_TEST_BIN" peek kp >&2; return 1; fi
  if "$BACKMUX_TEST_BIN" peek kp | grep -q '\^@\^@'; then echo "the prefix twice sent two" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" send term -k C-Space --text '?' || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Keys after Ctrl-Space' --timeout 5000 >/dev/null || { echo "the prefix then ? showed no keys" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  for label in 'Show Help Screen' 'Playback Controls' 'Second press sends Ctrl-Space'; do
    out_has "$label" "$BACKMUX_TEST_BIN" peek term || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  done
  if "$BACKMUX_TEST_BIN" peek term | grep -q 'Ctrl-P'; then echo "the keys name Ctrl-P" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" send term --text z || return 1
  wait_gone term 'Keys after Ctrl-Space' || return 1
  # back to plain attach: the compositor's mouse reporting is off again, so
  # no movement is typed into the program
  for i in $(seq 1 30); do out_has '"mouse": "none"' "$BACKMUX_TEST_BIN" peek term --json && break; sleep 0.1; done
  out_has '"mouse": "none"' "$BACKMUX_TEST_BIN" peek term --json || { echo "mouse reporting left on after the keys went" >&2; return 1; }
  if "$BACKMUX_TEST_BIN" peek kp | grep -q 'z'; then echo "the key that put the keys away reached the program" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" send term --text w || return 1
  "$BACKMUX_TEST_BIN" wait kp --match 'w' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek kp >&2; return 1; }
  "$BACKMUX_TEST_BIN" end kp >/dev/null 2>&1 || true
}

# backmux shell is a process like any other: options end at the shell's name, it
# carries no chat, a message reaches its prompt behind its header, and it is never detached
# or headless. --chat-key is refused: chat belongs to no process.
test_shell_is_a_call() {
  local rc args i
  "$BACKMUX_TEST_BIN" -dt --size 80 24 --name term -- "$BACKMUX_TEST_REAL_BIN" shell --name work --size 70 20 /bin/sh -c 'echo "ARGS:$0:$1:$2"; while IFS= read -r l; do echo "typed:$l"; done' zero --name -d </dev/null >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait work --match 'ARGS:zero:--name:-d' --timeout 8000 >/dev/null || { "$BACKMUX_TEST_BIN" peek work >&2; return 1; }
  out_has '"shell": true' "$BACKMUX_TEST_BIN" inspect work || { "$BACKMUX_TEST_BIN" inspect work >&2; return 1; }
  if "$BACKMUX_TEST_BIN" inspect work | grep -q '"chat": true'; then echo "a shell carries chat" >&2; return 1; fi
  BACKMUX_ID= BACKMUX_NAME= "$BACKMUX_TEST_BIN" msg work 'echo at the prompt' >/dev/null 2>&1 || return 1
  # the log, not the screen: the line is wider than the shell's screen, and
  # where it wraps depends on the sender's generated name
  for i in $(seq 1 50); do
    "$BACKMUX_TEST_BIN" logs work 2>/dev/null | grep -Eq '^typed:\[msg from [a-z0-9_-]+; reply: backmux msg [a-z0-9_-]+ "\.\.\."\] echo at the prompt.?$' && break
    sleep 0.1
  done
  "$BACKMUX_TEST_BIN" logs work | grep -Eq '^typed:\[msg from [a-z0-9_-]+; reply: backmux msg [a-z0-9_-]+ "\.\.\."\] echo at the prompt.?$' || { "$BACKMUX_TEST_BIN" logs work >&2; return 1; }
  for args in "shell -d" "shell --restart always" "shell --no-such-option" "shell --chat-key ctrl-g"; do
    set +e
    # shellcheck disable=SC2086
    "$BACKMUX_TEST_BIN" $args </dev/null >"$TEST_ROOT/shell.out" 2>&1; rc=$?
    set -e
    [ "$rc" -eq 1 ] || { echo "backmux $args exited $rc" >&2; return 1; }
  done
  grep -q -- '--chat-key is not supported' "$TEST_ROOT/shell.out" || { cat "$TEST_ROOT/shell.out" >&2; return 1; }
  set +e
  "$BACKMUX_TEST_BIN" shell --name headless /bin/sh </dev/null >/dev/null 2>"$TEST_ROOT/shell.err"; rc=$?
  set -e
  [ "$rc" -eq 1 ] && grep -q 'requires interactive terminal input and output' "$TEST_ROOT/shell.err" || { echo "backmux shell without a terminal exited $rc" >&2; return 1; }
  ! out_has ' headless$' "$BACKMUX_TEST_BIN" list all -a || { echo "a headless shell left a process" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end work term >/dev/null 2>&1 || true
}

# A process's settings: working is the working directory used by recall
# (unset: where recall is run); program and args change what the next recall
# runs; name renames at once; info shows it all; program and name cannot be
# unset. delete rejects a confirmed running process; purge all ends processes
# that have a console, saved or not, keeps saved records, leaves a running
# server, and removes eligible records without prompting.
test_settings_recall_delete_purge_all() {
  local rc a b
  # Physical paths: the working directory is recorded as getcwd() sees it (on
  # macOS /var is /private/var)
  mkdir -p "$TEST_ROOT/dir-a" "$TEST_ROOT/dir-b"
  a=$(cd "$TEST_ROOT/dir-a" && pwd -P); b=$(cd "$TEST_ROOT/dir-b" && pwd -P)
  (cd "$a" && "$BACKMUX_TEST_BIN" server -w --name job -- sh -c 'pwd; echo "args:$*"' x one) >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" wait job --timeout 5000 >/dev/null || return 1
  out_has "working: *$a\$" "$BACKMUX_TEST_BIN" info job || { "$BACKMUX_TEST_BIN" info job >&2; return 1; }
  out_has 'kind: *server' "$BACKMUX_TEST_BIN" info job || return 1
  "$BACKMUX_TEST_BIN" set job working="$b" 2>/dev/null || return 1
  "$BACKMUX_TEST_BIN" set job args -- -c 'pwd; echo "args:$*"' x "two words" 2>/dev/null || return 1
  (cd / && "$BACKMUX_TEST_BIN" recall job) >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" wait job --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" logs job | tail -2 | grep -qx "$b" || { "$BACKMUX_TEST_BIN" logs job >&2; return 1; }
  out_has '^args:two words$' "$BACKMUX_TEST_BIN" logs job || return 1
  "$BACKMUX_TEST_BIN" unset job working 2>/dev/null || return 1
  (cd "$a" && "$BACKMUX_TEST_BIN" recall job) >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" wait job --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" logs job | tail -2 | grep -qx "$a" || { "$BACKMUX_TEST_BIN" logs job >&2; return 1; }
  rc=0; "$BACKMUX_TEST_BIN" set job program=/no/such/program 2>/dev/null || rc=$?; [ "$rc" -eq 127 ] || return 1
  rc=0; "$BACKMUX_TEST_BIN" unset job program 2>/dev/null || rc=$?; [ "$rc" -eq 1 ] || return 1
  rc=0; "$BACKMUX_TEST_BIN" unset job name 2>/dev/null || rc=$?; [ "$rc" -eq 1 ] || return 1
  rc=0; "$BACKMUX_TEST_BIN" set job name=all 2>/dev/null || rc=$?; [ "$rc" -eq 1 ] || return 1
  rc=0; "$BACKMUX_TEST_BIN" set job bogus=1 2>/dev/null || rc=$?; [ "$rc" -eq 1 ] || return 1
  "$BACKMUX_TEST_BIN" set job name=job2 2>/dev/null || return 1
  out_has '^name: *job2$' "$BACKMUX_TEST_BIN" info job2 || return 1
  # delete rejects this confirmed running process.
  "$BACKMUX_TEST_BIN" server --name live1 -- sleep 60 >/dev/null 2>&1 || return 1
  rc=0; "$BACKMUX_TEST_BIN" delete live1 2>"$TEST_ROOT/del.err" || rc=$?
  [ "$rc" -eq 1 ] && grep -q 'run backmux end live1 before deleting it$' "$TEST_ROOT/del.err" || { cat "$TEST_ROOT/del.err" >&2; return 1; }
  "$BACKMUX_TEST_BIN" delete job2 2>/dev/null || return 1
  ! out_has ' job2$' "$BACKMUX_TEST_BIN" list all || { echo "delete left the process" >&2; return 1; }
  # purge all ends what has a console (a saved terminal too, keeping its
  # record), leaves running servers (live1, saved kept) alone, and says so.
  "$BACKMUX_TEST_BIN" server --name kept -- sleep 60 >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" detach --name term1 -- sleep 60 >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" save kept 2>/dev/null && "$BACKMUX_TEST_BIN" save term1 2>/dev/null || return 1
  "$BACKMUX_TEST_BIN" -di --name pipe1 -- sleep 60 >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" purge all </dev/null 2>"$TEST_ROOT/pa.err" || { cat "$TEST_ROOT/pa.err" >&2; return 1; }
  grep -qx 'Stopped 2 processes. Removed 1 unsaved process.' "$TEST_ROOT/pa.err" || { cat "$TEST_ROOT/pa.err" >&2; return 1; }
  grep -qx 'Left 2 processes running: Keep Running is on.' "$TEST_ROOT/pa.err" && grep -qx 'Kept 1 saved process.' "$TEST_ROOT/pa.err" || { cat "$TEST_ROOT/pa.err" >&2; return 1; }
  ! out_has ' pipe1$' "$BACKMUX_TEST_BIN" list all && out_has 'Exited .* term1$' "$BACKMUX_TEST_BIN" list all || { echo "purge all did not end both, or removed the saved record" >&2; "$BACKMUX_TEST_BIN" list all >&2; return 1; }
  out_has 'Running .* live1$' "$BACKMUX_TEST_BIN" list && out_has 'Running .* kept$' "$BACKMUX_TEST_BIN" list || { echo "purge all ended a running server" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end live1 >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" manager unprotect live1 session || return 1
  "$BACKMUX_TEST_BIN" purge all </dev/null 2>/dev/null || return 1
  ! out_has ' live1$' "$BACKMUX_TEST_BIN" list all || { echo "purge all left an ended server's record" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end kept >/dev/null 2>&1 || true
}

# The verbs say how a program runs, so a session flag after one is refused;
# server -w keeps the exit code; detach gives a background terminal; run and
# start are Docker's spellings; all and run cannot be names.
test_verbs_and_docker_spellings() {
  local rc
  for args in "call -d sh" "detach -i sh" "call -w sh" "server -t sh"; do
    set +e
    # shellcheck disable=SC2086
    "$BACKMUX_TEST_BIN" $args </dev/null >/dev/null 2>&1; rc=$?
    set -e
    [ "$rc" -eq 1 ] || { echo "backmux $args exited $rc" >&2; return 1; }
  done
  "$BACKMUX_TEST_BIN" server -w --name sv -- sh -c 'exit 3' >/dev/null 2>&1 || return 1
  rc=0; "$BACKMUX_TEST_BIN" wait sv --timeout 5000 >"$TEST_ROOT/sv.out" 2>/dev/null || rc=$?
  grep -qx 3 "$TEST_ROOT/sv.out" || { echo "server -w did not keep the exit code" >&2; return 1; }
  "$BACKMUX_TEST_BIN" detach --name dt -- sleep 30 >/dev/null 2>&1 || return 1
  out_has '"tty": true' "$BACKMUX_TEST_BIN" inspect dt || return 1
  out_has '"detach": true' "$BACKMUX_TEST_BIN" inspect dt || return 1
  out_has 'kind: *detach' "$BACKMUX_TEST_BIN" info dt || return 1
  "$BACKMUX_TEST_BIN" run -d --name rd -- sh -c 'echo ran-by-run' >/dev/null 2>&1 || return 1
  sleep 0.5
  out_has 'ran-by-run' "$BACKMUX_TEST_BIN" logs rd || return 1
  "$BACKMUX_TEST_BIN" start rd >/dev/null 2>&1 || return 1
  sleep 0.5
  [ "$("$BACKMUX_TEST_BIN" logs rd | grep -c ran-by-run)" -eq 2 ] || { echo "start did not recall rd" >&2; return 1; }
  rc=0; "$BACKMUX_TEST_BIN" recall dt 2>"$TEST_ROOT/recall.err" || rc=$?
  [ "$rc" -eq 1 ] && grep -q 'backmux attach dt' "$TEST_ROOT/recall.err" || { echo "recall of a running process rc=$rc" >&2; return 1; }
  for name in all run call info; do
    rc=0; "$BACKMUX_TEST_BIN" server --name "$name" -- true >/dev/null 2>&1 || rc=$?
    [ "$rc" -eq 1 ] || { echo "the name $name was accepted" >&2; return 1; }
  done
  "$BACKMUX_TEST_BIN" end dt >/dev/null 2>&1 || true
}

# backmux -it is docker run -it: when the program ends, backmux exits as it did, and
# inline, what it printed stays where it wrote it - also when it is over before
# the attach gets to it (shown from the log; that used to be an error).
test_tty_foreground_exit_status_and_last_screen() {
  local rc
  cat > "$TEST_ROOT/it-rc.sh" <<EOF
#!/bin/sh
"$BACKMUX_TEST_REAL_BIN" -it --name itq -- sh -c 'echo inner-quick; exit 7'; echo "IT_QUICK_RC=\$?"
"$BACKMUX_TEST_REAL_BIN" -it --name its -- sh -c 'sleep 1; echo inner-slow; exit 4'; echo "IT_SLOW_RC=\$?"
"$BACKMUX_TEST_REAL_BIN" -it --name itz -- true; echo "IT_TRUE_RC=\$?"
echo IT_DONE; sleep 60
EOF
  chmod +x "$TEST_ROOT/it-rc.sh"
  "$BACKMUX_TEST_BIN" -dt --size 100 20 --name itterm -- "$TEST_ROOT/it-rc.sh" </dev/null >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait itterm --match IT_DONE --timeout 20000 || { "$BACKMUX_TEST_BIN" peek itterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" peek itterm > "$TEST_ROOT/it-rc.out" || return 1
  grep -q '^IT_QUICK_RC=7$' "$TEST_ROOT/it-rc.out" || { echo "-it did not exit as a fast command did" >&2; cat "$TEST_ROOT/it-rc.out" >&2; return 1; }
  grep -q '^IT_SLOW_RC=4$' "$TEST_ROOT/it-rc.out" || { echo "-it did not exit as its command did" >&2; cat "$TEST_ROOT/it-rc.out" >&2; return 1; }
  grep -q '^IT_TRUE_RC=0$' "$TEST_ROOT/it-rc.out" || { cat "$TEST_ROOT/it-rc.out" >&2; return 1; }
  grep -q '^inner-quick$' "$TEST_ROOT/it-rc.out" || { echo "a fast -it command's output was lost" >&2; cat "$TEST_ROOT/it-rc.out" >&2; return 1; }
  grep -q '^inner-slow$' "$TEST_ROOT/it-rc.out" || { echo "an inline -it command's output did not stay on the terminal" >&2; cat "$TEST_ROOT/it-rc.out" >&2; return 1; }
  if grep -q 'no such file\|No such file\|error' "$TEST_ROOT/it-rc.out"; then cat "$TEST_ROOT/it-rc.out" >&2; return 1; fi
  # with no terminal to attach, the output is the log's and the status still the command's
  rc=0
  "$BACKMUX_TEST_BIN" -it --name itp -- sh -c 'echo piped-quick; exit 5' </dev/null > "$TEST_ROOT/it-pipe.out" 2> "$TEST_ROOT/it-pipe.err" || rc=$?
  [ "$rc" -eq 5 ] || { echo "-it without a terminal: rc=$rc, expected the command's 5" >&2; cat "$TEST_ROOT/it-pipe.err" >&2; return 1; }
  grep -q 'piped-quick' "$TEST_ROOT/it-pipe.out" || { echo "-it without a terminal lost the output" >&2; cat "$TEST_ROOT/it-pipe.err" >&2; return 1; }
}

# However an attach ends, the screen from before it returns with no last screen
# printed on it, and backmux says which ending it was: the process ended while
# attached, or had ended already, or closed its terminal and runs on (its client
# is then let go at once, not left on a dead screen until the program exits).
test_attach_endings_leave_the_last_screen() {
  cat > "$TEST_ROOT/endings.sh" <<EOF
#!/bin/sh
"$BACKMUX_TEST_REAL_BIN" -dt --name bgend -- sh -c 'echo bg-line-one; sleep 2; echo bg-last-words; exit 6' >/dev/null
"$BACKMUX_TEST_REAL_BIN" attach bgend; echo "ATTACH_RC=\$?"
"$BACKMUX_TEST_REAL_BIN" attach bgend; echo "AGAIN_RC=\$?"
"$BACKMUX_TEST_REAL_BIN" -it --rm --name rmend -- sh -c 'echo rm-quick; exit 3'; echo "RM_RC=\$?"
echo ENDINGS_DONE; sleep 60
EOF
  chmod +x "$TEST_ROOT/endings.sh"
  "$BACKMUX_TEST_BIN" -dt --size 110 20 --name endterm -- "$TEST_ROOT/endings.sh" </dev/null >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait endterm --match ENDINGS_DONE --timeout 30000 || { "$BACKMUX_TEST_BIN" peek endterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" peek endterm > "$TEST_ROOT/endings.out" || return 1
  if grep -q '^bg-last-words$' "$TEST_ROOT/endings.out"; then echo "the last screen of a process that ended while attached was printed" >&2; cat "$TEST_ROOT/endings.out" >&2; return 1; fi
  # it ended while attached: attach exits 8, as wait does for an ended process
  grep -q '^ATTACH_RC=8$' "$TEST_ROOT/endings.out" || { cat "$TEST_ROOT/endings.out" >&2; return 1; }
  grep -q '^AGAIN_RC=8$' "$TEST_ROOT/endings.out" || { cat "$TEST_ROOT/endings.out" >&2; return 1; }
  grep -q "^backmux: bgend has ended - see 'backmux logs bgend'" "$TEST_ROOT/endings.out" || { echo "attach to an ended process did not say so" >&2; cat "$TEST_ROOT/endings.out" >&2; return 1; }
  grep -q '^rm-quick$' "$TEST_ROOT/endings.out" && grep -q '^RM_RC=3$' "$TEST_ROOT/endings.out" || { echo "-it --rm lost its output or exit status" >&2; cat "$TEST_ROOT/endings.out" >&2; return 1; }
  if grep -q 'exit status unknown' "$TEST_ROOT/endings.out"; then cat "$TEST_ROOT/endings.out" >&2; return 1; fi

  [ "$(uname -s)" != Darwin ] || return 0 # a running macOS session leader keeps its terminal
  cat > "$TEST_ROOT/closing.sh" <<EOF
#!/bin/sh
"$BACKMUX_TEST_REAL_BIN" -it --name closer -- sh -c 'echo before-closing; sleep 1; exec >/dev/null 2>&1 </dev/null; sleep 60'; echo "CLOSER_RC=\$?"
sleep 60
EOF
  chmod +x "$TEST_ROOT/closing.sh"
  "$BACKMUX_TEST_BIN" -dt --size 110 12 --name closeterm -- "$TEST_ROOT/closing.sh" </dev/null >/dev/null || return 1
  # well before the program's own 60 s are up
  "$BACKMUX_TEST_BIN" wait closeterm --match 'CLOSER_RC=0' --timeout 15000 || { echo "an attach to a program that closed its terminal was not let go" >&2; "$BACKMUX_TEST_BIN" peek closeterm >&2; return 1; }
  out_has '^before-closing$' "$BACKMUX_TEST_BIN" peek closeterm || { echo "its inline output was lost" >&2; "$BACKMUX_TEST_BIN" peek closeterm >&2; return 1; }
  out_has 'closer is still running but its console is unavailable' "$BACKMUX_TEST_BIN" peek closeterm || { "$BACKMUX_TEST_BIN" peek closeterm >&2; return 1; }
  out_has ' closer$' "$BACKMUX_TEST_BIN" list -l || { echo "the program did not run on" >&2; return 1; }
  "$BACKMUX_TEST_BIN" kill closer >/dev/null 2>&1 || true
}

# A mistyped command line is an error, said plainly, with nothing started and
# nothing ended: exit 1 for a usage error everywhere, 5 only for "no such process".
test_cli_mistakes_are_usage_errors() {
  local rc args
  "$BACKMUX_TEST_BIN" -dw --name=eqname -- sleep 60 </dev/null >/dev/null || { echo "--name=NAME was not accepted" >&2; return 1; }
  out_has ' eqname$' "$BACKMUX_TEST_BIN" list -l || { echo "--name=NAME did not name the process" >&2; return 1; }
  # a mistyped flag is not a program to run; a launch flag means nothing to a verb
  while IFS='|' read -r args want; do
    # shellcheck disable=SC2086
    rc=0
    "$BACKMUX_TEST_BIN" $args </dev/null > "$TEST_ROOT/mistake.out" 2> "$TEST_ROOT/mistake.err" || rc=$?
    [ "$rc" -eq 1 ] || { echo "backmux $args: rc=$rc, expected 1" >&2; cat "$TEST_ROOT/mistake.err" >&2; return 1; }
    grep -q -- "$want" "$TEST_ROOT/mistake.err" || { echo "backmux $args: no '$want' in:" >&2; cat "$TEST_ROOT/mistake.err" >&2; return 1; }
  done <<'EOF'
--bogus true|unknown flag '--bogus'
-x true|unknown flag '-x'
--privileged -d true|--privileged is not supported
-d|usage: backmux
--size 80 24 -d true|add -t
-d list|-d is for launching a process
--rm ps|--rm is for launching a process
--name x end eqname|--name is for launching a process
-t list|-t is for launching a process
end|usage: backmux end
end --all eqname|unknown flag '--all'
kill --all eqname|invalid option or value '--all'
inspect eqname --bogus|unknown flag '--bogus'
save --bogus eqname|unknown flag '--bogus'
logs eqname --bogus|unknown flag '--bogus'
attach eqname --detach-keys nope|invalid --detach-keys
help no-such-topic|unknown help topic
EOF
  if out_has 'bogus\|privileged' "$BACKMUX_TEST_BIN" list all -a; then echo "a mistyped launch still created a process" >&2; return 1; fi
  out_has ' eqname$' "$BACKMUX_TEST_BIN" list -l || { echo "a refused command line still ended the process" >&2; return 1; }
  # -h is help wherever it stands among a verb's words, and acts on nothing
  for args in "end eqname -h" "kill -h eqname" "inspect eqname --help" "list -a -h"; do
    # shellcheck disable=SC2086
    "$BACKMUX_TEST_BIN" $args </dev/null > "$TEST_ROOT/mistake.out" 2> "$TEST_ROOT/mistake.err" || { echo "backmux $args failed" >&2; cat "$TEST_ROOT/mistake.err" >&2; return 1; }
    grep -q '^usage: backmux ' "$TEST_ROOT/mistake.out" || { echo "backmux $args did not print help" >&2; return 1; }
  done
  out_has ' eqname$' "$BACKMUX_TEST_BIN" list -l || { echo "end -h ended the process" >&2; return 1; }
  # ...but a dash-led word after -- is the command's name, and "no such process" keeps its own code
  "$BACKMUX_TEST_BIN" -- --no-such-program </dev/null > /dev/null 2> "$TEST_ROOT/mistake.err" || true
  grep -q "cannot start '--no-such-program'" "$TEST_ROOT/mistake.err" || { cat "$TEST_ROOT/mistake.err" >&2; return 1; }
  rc=0
  "$BACKMUX_TEST_BIN" end no-such-process-here </dev/null > /dev/null 2> "$TEST_ROOT/mistake.err" || rc=$?
  [ "$rc" -eq 5 ] || { echo "end <no such process>: rc=$rc, expected 5" >&2; return 1; }
  "$BACKMUX_TEST_BIN" kill eqname >/dev/null 2>&1 || return 1
}

# Help remains a short entry point with task guides and a complete reference.
# Read the actual page and command inventory so a new page or alias cannot be
# left out of the checks. Comparing bytes also checks the compiled-in text.
# Probe a console by attaching in a separate terminal, checking the process's
# screen, and detaching. A newer attach replaces any prior client. Retry while
# the broker processes disconnects and new connections.
PROBES=0
console_free() {
  local i n
  for i in $(seq 1 30); do
    PROBES=$((PROBES + 1))
    n="probe$PROBES"
    "$BACKMUX_TEST_BIN" -dt --name "$n" -- "$BACKMUX_TEST_REAL_BIN" attach "$1" </dev/null >/dev/null || return 1
    if "$BACKMUX_TEST_BIN" wait "$n" --match "$2" --timeout 2000 >/dev/null 2>&1; then
      "$BACKMUX_TEST_BIN" send "$n" -k C-Space -k ']' || return 1
      "$BACKMUX_TEST_BIN" wait "$n" --timeout 8000 >/dev/null || { echo "the probe attach did not detach" >&2; return 1; }
      return 0
    fi
    sleep 0.2
  done
  echo "$1: expected console screen was not observed" >&2
  return 1
}

# A console is free again once its attach client is gone, however it went. The
# program here prints nothing more, so nothing it writes can reveal a dead
# client: the broker has to notice the client itself.
test_attach_again_after_client_vanishes() {
  "$BACKMUX_TEST_BIN" -dt --name quiet -- /bin/sh -c 'echo QUIET-UP; while :; do sleep 1; done' </dev/null >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait quiet --match QUIET-UP --timeout 8000 || return 1
  # an attach on a terminal, killed along with it (a closed window)
  "$BACKMUX_TEST_BIN" -dt --name window -- "$BACKMUX_TEST_REAL_BIN" attach quiet </dev/null >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait window --match QUIET-UP --timeout 8000 || { "$BACKMUX_TEST_BIN" peek window >&2; return 1; }
  "$BACKMUX_TEST_BIN" kill window >/dev/null 2>&1 || return 1
  console_free quiet QUIET-UP || { echo "a killed attach client kept the console" >&2; return 1; }
  # an attach whose input had already ended (it only reads), then killed
  "$BACKMUX_TEST_BIN" -d --name reader -- /bin/sh -c "exec \"$BACKMUX_TEST_REAL_BIN\" attach quiet </dev/null" </dev/null >/dev/null || return 1
  sleep 0.5
  "$BACKMUX_TEST_BIN" kill reader >/dev/null 2>&1 || return 1
  console_free quiet QUIET-UP || { echo "a killed read-only attach kept the console" >&2; return 1; }
  # and after a clean detach, as ever
  console_free quiet QUIET-UP || return 1
}

# A newer attach takes the process from the terminal that had it, which lets go
# without a word; leaving says nothing either. Processes go by their names.
test_attach_messages_say_what_happened() {
  local rc
  "$BACKMUX_TEST_BIN" -dt --name app -- /bin/sh -c 'echo APP-UP; while :; do sleep 1; done' </dev/null >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait app --match APP-UP --timeout 8000 || return 1
  # attached from inside another process
  "$BACKMUX_TEST_BIN" -dt --size 120 12 --name around -- /bin/sh </dev/null >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send around "\"$BACKMUX_TEST_REAL_BIN\" attach app" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait around --match APP-UP --timeout 8000 || { "$BACKMUX_TEST_BIN" peek around >&2; return 1; }
  # a newer attach takes the process; the one that had it lets go, silently,
  # and the process runs on
  "$BACKMUX_TEST_BIN" -dt --size 120 6 --name second -- "$BACKMUX_TEST_REAL_BIN" attach app </dev/null >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait second --match APP-UP --timeout 8000 >/dev/null || { echo "the newer attach did not get the process" >&2; "$BACKMUX_TEST_BIN" peek second >&2; return 1; }
  # The older attach lets go at once over a socket; over FIFO on macOS, at its
  # next probe (250 ms: poll there never reports a FIFO's writer closing).
  # Keys typed before then went to it, so type until the shell has them.
  local tries
  for tries in 1 2 3 4 5 6; do
    "$BACKMUX_TEST_BIN" send around 'echo LEFT' -k Enter || return 1
    "$BACKMUX_TEST_BIN" wait around --regex '^LEFT$' --timeout 1500 >/dev/null 2>&1 && break
  done
  "$BACKMUX_TEST_BIN" wait around --regex '^LEFT$' --timeout 100 >/dev/null || { echo "the older attach did not let go" >&2; "$BACKMUX_TEST_BIN" peek around >&2; return 1; }
  if "$BACKMUX_TEST_BIN" peek around | grep -q 'backmux:'; then echo "the hand-over printed a note" >&2; "$BACKMUX_TEST_BIN" peek around >&2; return 1; fi
  # leaving says nothing either: the process runs on, as list shows
  "$BACKMUX_TEST_BIN" send second -k C-Space -k ']' || return 1
  "$BACKMUX_TEST_BIN" wait second --timeout 8000 >/dev/null 2>&1 || return 1
  out_has 'Running .* app$' "$BACKMUX_TEST_BIN" list || return 1
  # a process cannot be attached from inside itself
  "$BACKMUX_TEST_BIN" send around "\"$BACKMUX_TEST_REAL_BIN\" attach around; echo RC=\$?" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait around --match 'backmux: cannot attach to around from inside the same managed process' --timeout 8000 || { "$BACKMUX_TEST_BIN" peek around >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait around --regex '^RC=3$' --timeout 8000 || return 1
  # names, not hex IDs
  "$BACKMUX_TEST_BIN" end app 2>"$TEST_ROOT/end.err" || return 1
  grep -qx 'Stopped app\.' "$TEST_ROOT/end.err" || { cat "$TEST_ROOT/end.err" >&2; return 1; }
  rc=0; "$BACKMUX_TEST_BIN" attach app 2>"$TEST_ROOT/ended.err" || rc=$?
  [ "$rc" -eq 8 ] || { echo "attach to an ended process exited $rc (want 8)" >&2; return 1; }
  grep -qx "backmux: app has ended - see 'backmux logs app'" "$TEST_ROOT/ended.err" || { cat "$TEST_ROOT/ended.err" >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" kill around)" = around ] || return 1
}

# Attached to one process from inside another, the detach keys let go of the
# innermost attach - the one on screen - and leave you in the process around it;
# pressed again they detach that one. An attach left running in a terminal
# nobody is attached to any more lets go by itself.
test_nested_attach_detaches_innermost_first() {
  local t launch
  "$BACKMUX_TEST_BIN" -dt --name inner -- /bin/sh -c 'echo INNER-UP; while :; do sleep 1; done' </dev/null >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait inner --match INNER-UP --timeout 8000 || return 1
  # around it: a backmux shell, then a plain -it process
  for t in sh it; do
    if [ "$t" = sh ]; then launch="shell --name around-$t /bin/sh"; else launch="-it --name around-$t -- /bin/sh"; fi
    # shellcheck disable=SC2086
    "$BACKMUX_TEST_BIN" -dt --size 100 24 --name "term-$t" -- "$BACKMUX_TEST_REAL_BIN" $launch </dev/null >/dev/null || return 1
    wait_call "around-$t" || return 1
    if [ "$t" = sh ]; then put_chat_away "term-$t" || return 1; fi
    "$BACKMUX_TEST_BIN" send "term-$t" 'echo READY' -k Enter || return 1
    "$BACKMUX_TEST_BIN" wait "term-$t" --regex '^READY$' --timeout 8000 || { "$BACKMUX_TEST_BIN" peek "term-$t" >&2; return 1; }
    "$BACKMUX_TEST_BIN" send "term-$t" "\"$BACKMUX_TEST_REAL_BIN\" attach inner" -k Enter || return 1
    "$BACKMUX_TEST_BIN" wait "term-$t" --match INNER-UP --timeout 8000 || { "$BACKMUX_TEST_BIN" peek "term-$t" >&2; return 1; }
    # the keys reach the inner attach: it detaches, the outer one stays
    "$BACKMUX_TEST_BIN" send "term-$t" -k C-Space -k ']' || return 1
    wait_gone "term-$t" INNER-UP || { echo "($t) the inner attach did not let go" >&2; return 1; }
    out_has " term-$t\$" "$BACKMUX_TEST_BIN" list -l || { echo "($t) the detach keys detached the outer process instead" >&2; "$BACKMUX_TEST_BIN" list all >&2; return 1; }
    "$BACKMUX_TEST_BIN" send "term-$t" 'echo BACK-HERE' -k Enter || return 1
    "$BACKMUX_TEST_BIN" wait "term-$t" --regex '^BACK-HERE$' --timeout 8000 || { echo "($t) not back in the outer process" >&2; "$BACKMUX_TEST_BIN" peek "term-$t" >&2; return 1; }
    console_free inner INNER-UP || { echo "($t) the inner process stayed attached" >&2; return 1; }
    # nothing nested now: the same keys detach the outer process, which runs on
    "$BACKMUX_TEST_BIN" send "term-$t" -k C-Space -k ']' || return 1
    "$BACKMUX_TEST_BIN" wait "term-$t" --timeout 8000 >/dev/null || { echo "($t) the outer process did not detach" >&2; return 1; }
    out_has " around-$t\$" "$BACKMUX_TEST_BIN" list -l || { echo "($t) detaching ended the outer process" >&2; return 1; }
    # picked up again, attached inside again - and then its terminal is gone
    "$BACKMUX_TEST_BIN" -dt --size 100 24 --name "again-$t" -- "$BACKMUX_TEST_REAL_BIN" attach "around-$t" </dev/null >/dev/null || return 1
    "$BACKMUX_TEST_BIN" wait "again-$t" --match BACK-HERE --timeout 8000 || { "$BACKMUX_TEST_BIN" peek "again-$t" >&2; return 1; }
    "$BACKMUX_TEST_BIN" send "again-$t" "\"$BACKMUX_TEST_REAL_BIN\" attach inner" -k Enter || return 1
    "$BACKMUX_TEST_BIN" wait "again-$t" --match INNER-UP --timeout 8000 || { "$BACKMUX_TEST_BIN" peek "again-$t" >&2; return 1; }
    "$BACKMUX_TEST_BIN" kill "again-$t" >/dev/null 2>&1 || return 1
    console_free inner INNER-UP || { echo "($t) an attach buried in an unattended process kept the console" >&2; return 1; }
    out_has " around-$t\$" "$BACKMUX_TEST_BIN" list -l || { echo "($t) the outer process ended with its terminal" >&2; return 1; }
  done
}

# peek --image writes a PNG; without ruler or footer at scale 1 it is exactly
# 8x16 pixels per cell.
test_peek_image_png() {
  "$BACKMUX_TEST_BIN" -dt --name pic -- /bin/sh -c 'printf "\033[44m box \033[0m \342\224\214\342\224\200\342\224\220\n"; sleep 30' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait pic --match box --timeout 5000 || return 1
  W=$(actor_dir) || return 1
  "$BACKMUX_TEST_BIN" peek pic --image "$W/full.png" --cursor-ring || return 1
  "$BACKMUX_TEST_BIN" peek pic --image "$W/bare.png" --scale 1 --no-ruler --no-footer || return 1
  python3 - "$W/full.png" "$W/bare.png" <<'PY' || return 1
import struct, sys, zlib
def ihdr(path):
    data = open(path, "rb").read()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", path
    w, h = struct.unpack(">II", data[16:24])
    pos, idat = 8, b""
    while pos < len(data):
        n, = struct.unpack(">I", data[pos:pos + 4]); kind = data[pos + 4:pos + 8]
        if kind == b"IDAT": idat += data[pos + 8:pos + 8 + n]
        pos += 12 + n
    raw = zlib.decompress(idat)
    assert len(raw) == h * (w * 3 + 1), (len(raw), w, h)
    return w, h
assert ihdr(sys.argv[2]) == (640, 384), ihdr(sys.argv[2])
w, h = ihdr(sys.argv[1])
assert w > 1280 and h > 768, (w, h)
PY
  "$BACKMUX_TEST_BIN" end pic >/dev/null 2>&1 || true
}

# After the process ends, peek shows its last screen; delete removes it.
test_peek_after_exit_and_purge() {
  "$BACKMUX_TEST_BIN" -dt --name gone -- /bin/sh -c 'echo last words; sleep 0.3' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait gone --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" peek gone | grep -qx 'last words' || return 1
  "$BACKMUX_TEST_BIN" peek gone --json | grep -q '"running": false' || return 1
  local id
  id=$("$BACKMUX_TEST_BIN" inspect gone | sed -n 's/^  "id": "\(.*\)",$/\1/p')
  [ -f "$HOME/.local/state/backmux/$id.screen" ] || return 1
  "$BACKMUX_TEST_BIN" delete gone >/dev/null 2>&1 || return 1
  [ ! -e "$HOME/.local/state/backmux/$id.screen" ] || return 1
}

# Processes without a TTY have no screen; the verbs say so.
test_screen_verbs_need_a_tty() {
  "$BACKMUX_TEST_BIN" -d --name notty -- /bin/sh -c 'sleep 30' >/dev/null || return 1
  set +e
  "$BACKMUX_TEST_BIN" peek notty 2>"$TEST_ROOT/notty.err"; rc=$?
  set -e
  [ "$rc" -eq 10 ] && grep -q 'no terminal screen' "$TEST_ROOT/notty.err" || { echo "rc=$rc (want 10)" >&2; cat "$TEST_ROOT/notty.err" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end notty >/dev/null 2>&1 || true
}

# A mouse event to a program with mouse reporting off is reported, not lost silently.
test_send_mouse_off_is_reported() {
  "$BACKMUX_TEST_BIN" -dt --name nomouse -- /bin/sh -c 'echo ready; sleep 30' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait nomouse --match ready --timeout 5000 || return 1
  set +e; "$BACKMUX_TEST_BIN" send nomouse --mouse click,3,1 2>"$TEST_ROOT/mouse.err"; rc=$?; set -e
  [ "$rc" -eq 9 ] || { echo "mouse-off send rc $rc, want 9" >&2; return 1; }
  grep -q 'mouse reporting off' "$TEST_ROOT/mouse.err" || return 1
  "$BACKMUX_TEST_BIN" peek nomouse --json | grep -q '"last_mouse": {"row": 1, "col": 3}' || return 1
  "$BACKMUX_TEST_BIN" end nomouse >/dev/null 2>&1 || true
}

# Every process knows its own address; a process launched from inside another
# learns its parent's.
test_call_identity_environment() {
  # Launched from outside any managed process (the suite itself may run inside one).
  out=$(env -u BACKMUX_NAME -u BACKMUX_ID -u BACKMUX_PARENT "$BACKMUX_TEST_BIN" -dw --name selfaware -- /bin/sh -c 'echo "name=$BACKMUX_NAME id=$BACKMUX_ID parent=${BACKMUX_PARENT:-none}"') || return 1
  id=$(printf '%s\n' "$out" | sed -n '/^[0-9a-f]\{12\}$/p')
  "$BACKMUX_TEST_BIN" wait selfaware --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" logs selfaware | grep -qx "name=selfaware id=$id parent=none" || { "$BACKMUX_TEST_BIN" logs selfaware >&2; return 1; }
  BACKMUX_NAME=lead "$BACKMUX_TEST_BIN" -dw --name kid -- /bin/sh -c 'echo "parent=$BACKMUX_PARENT name=$BACKMUX_NAME"' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait kid --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" logs kid | grep -qx 'parent=lead name=kid' || { "$BACKMUX_TEST_BIN" logs kid >&2; return 1; }
  # From inside a process with an ID, the parent is that ID: a name can be
  # renamed or reused, the ID cannot.
  BACKMUX_ID="$id" BACKMUX_NAME=lead "$BACKMUX_TEST_BIN" -dw --name kid2 -- /bin/sh -c 'echo "parent=$BACKMUX_PARENT"' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait kid2 --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" logs kid2 | grep -qx "parent=$id" || { "$BACKMUX_TEST_BIN" logs kid2 >&2; return 1; }
}

# Attaching repaints the live screen rather than replaying bytes.
test_attach_repaints_live_screen() {
  "$BACKMUX_TEST_BIN" -dt --name painted -- /bin/sh -c 'printf "first\nsecond\033[1;1Hover"; sleep 30' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait painted --match over --timeout 5000 || return 1
  ( sleep 1.5; "$BACKMUX_TEST_BIN" end painted >/dev/null 2>&1 ) &
  "$BACKMUX_TEST_BIN" attach painted </dev/null >"$TEST_ROOT/attach.out" 2>&1 || true
  wait
  grep -a -q 'overt' "$TEST_ROOT/attach.out" || { od -c "$TEST_ROOT/attach.out" | head -20 >&2; return 1; }
  "$BACKMUX_TEST_BIN" end painted >/dev/null 2>&1 || true
}

# the screen tests (grid, splits, shell, chat for agents, the bar)
# shellcheck source=tests/test_screen.sh
. "$(dirname "${BASH_SOURCE[0]}")/test_screen.sh"
# shellcheck source=tests/test_layouts.sh
. "$(dirname "${BASH_SOURCE[0]}")/test_layouts.sh"
# shellcheck source=tests/test_map.sh
. "$(dirname "${BASH_SOURCE[0]}")/test_map.sh"
# shellcheck source=tests/test_attach.sh
. "$(dirname "${BASH_SOURCE[0]}")/test_attach.sh"
# shellcheck source=tests/test_end.sh
. "$(dirname "${BASH_SOURCE[0]}")/test_end.sh"
# shellcheck source=tests/test_help.sh
. "$(dirname "${BASH_SOURCE[0]}")/test_help.sh"
# shellcheck source=tests/test_terminal.sh
. "$(dirname "${BASH_SOURCE[0]}")/test_terminal.sh"
# shellcheck source=tests/test_docker.sh
. "$(dirname "${BASH_SOURCE[0]}")/test_docker.sh"
# shellcheck source=tests/test_viewer.sh
. "$(dirname "${BASH_SOURCE[0]}")/test_viewer.sh"
# shellcheck source=tests/test_record.sh
. "$(dirname "${BASH_SOURCE[0]}")/test_record.sh"
# shellcheck source=tests/test_record_cells.sh
. "$(dirname "${BASH_SOURCE[0]}")/test_record_cells.sh"
# shellcheck source=tests/test_playback_bar.sh
. "$(dirname "${BASH_SOURCE[0]}")/test_playback_bar.sh"
# shellcheck source=tests/test_fields.sh
. "$(dirname "${BASH_SOURCE[0]}")/test_fields.sh"
# shellcheck source=tests/test_chat_name.sh
. "$(dirname "${BASH_SOURCE[0]}")/test_chat_name.sh"
# shellcheck source=tests/test_export.sh
. "$(dirname "${BASH_SOURCE[0]}")/test_export.sh"
# shellcheck source=tests/test_inherit.sh
. "$(dirname "${BASH_SOURCE[0]}")/test_inherit.sh"
# shellcheck source=tests/test_launch.sh
. "$(dirname "${BASH_SOURCE[0]}")/test_launch.sh"
# shellcheck source=tests/test_manager_grid.sh
. "$(dirname "${BASH_SOURCE[0]}")/test_manager_grid.sh"

run_test "--print spans --all and multiple explicit targets" test_print_over_all_and_multiple
run_test "stop refuses a record with a tampered pgid<=1 (exit 5)" test_signal_refuses_tampered_pgid
run_test "public-index write failure rolls back the start" test_public_index_write_rollback
run_test "msg: a claim cannot forge a .msgs line or crash the broker" test_msg_claim_cannot_forge_or_crash
run_test "peek --image refuses a framebuffer too large to render" test_peek_image_refuses_oversize
run_test "send/wait/msg keep literal --x=y text" test_screen_verbs_keep_literal_eq_text
run_test "msg strips terminal control characters" test_msg_strips_control_characters
run_test "argv and env over 4 KiB survive exit and redial" test_long_argv_and_env_survive
run_test "redialing a -dt process stays detached" test_dt_redial_stays_detached
run_test "--tail TARGET follows its log, never redials" test_tail_flag_follows_a_calls_log
run_test "--quiet prints bare id and silences stderr" test_quiet_suppresses_banner_keeps_id
run_test "run id prefix resolves to the full run" test_run_id_prefix_resolution
run_test "action/help/list argument guards" test_misc_action_guards
run_test "owned commands reject extra targets and unsupported --all" test_owned_command_exact_arity
run_test "system store directory modes are private (0700/0755)" test_system_store_directory_modes
run_test "system store tightens a pre-existing loose dir" test_system_store_tightens_preexisting_loose_dir
run_test "system store refuses symlinked critical dirs without chmod-following" test_system_store_refuses_symlinked_critical_dirs
run_test "system store artifacts are owned by root:root" test_system_store_artifacts_owned_by_root
run_test "non-root process ignores spoofed SUDO_* provenance" test_nonroot_ignores_spoofed_sudo_provenance
run_test "start/stop lifecycle" test_lifecycle
run_test "kill subcommand kills process group" test_kill_subcommand
run_test "stop kills full process group (children)" test_group_kill_children
run_test "exec failure creates no record" test_exec_failure_no_record
run_test "fast exit command is recorded as exited" test_fast_exit_record_exited
run_test "exec replacement remains controllable" test_exec_replacement_remains_controllable
run_test "corrupt record warning and prune cleanup" test_corrupt_record_handling
run_test "deeply nested/corrupt JSON record is rejected, not crashed" test_deep_json_record_rejected_not_crashed
run_test "symlinked record is rejected" test_symlinked_record_rejected
run_test "symlinked log is rejected" test_symlinked_log_rejected
run_test "invalid pgid=0 record is not listed as running" test_invalid_pgid_record
run_test "prune collects only unprotected orphan logs" test_orphan_log_cleanup
run_test "ID input sanitization rejects invalid ids" test_id_sanitization
run_test "stop/kill --print emits group signal command" test_print_signal_output
run_test "signal refuses tampered live process-group identity" test_signal_refuses_tampered_live_group_identity
run_test "stop supports multiple IDs in one command" test_stop_multiple_ids
run_test "argument edge cases" test_argument_edges
run_test "Docker-shaped run/logs/ps/rm surface" test_docker_shaped_cli_flags_and_rm
run_test "ps table humanizes CREATED, phrases STATUS, and marks saved" test_ps_table_humanized_status_and_saved
run_test "ps table content-sized columns do not shear" test_ps_table_columns_do_not_shear
run_test "ports lists a process's bound listeners" test_ports_lists_bound_listener
run_test "stats single-shot prints the documented columns" test_stats_single_shot_shape
run_test "inspect reports live stdio fd targets" test_inspect_reports_stdio_targets
run_test "bare foreground streams output; -d detaches with a 12-hex id" test_docker_bare_launch_foreground_follows_output_by_default
run_test "Docker run foreground follows output by default" test_docker_run_foreground_follows_output_by_default
run_test "unsupported Docker-shaped options fail loudly" test_docker_unsupported_options_fail_loudly
run_test "Docker restart policy restarts failed processes" test_docker_restart_policy_restarts_failures
run_test "purge never follows stored paths" test_purge_never_follows_stored_paths
run_test "usage errors go to stderr; help names both views" test_usage_errors_go_to_stderr_and_help_names_both_views
run_test "crash-leftover temp does not block record rewrites" test_crash_leftover_tmp_does_not_block_rewrites
run_test "purge sweep respects the creation reserve" test_purge_sweep_respects_creation_reserve
run_test "logs --plain dumps the whole log; -n/--tail is the last N" test_logs_plain_dumps_whole_log_and_tail_is_last_n
run_test "foreground launch propagates the exit code" test_docker_foreground_propagates_exit_code
run_test "restart process records its final exit status" test_restart_final_status_recorded
run_test "ending a restart process records the term status" test_end_restart_call_records_term_status
run_test "unwitnessed death renders Exited (?)" test_unwitnessed_death_renders_exited_unknown
run_test "Docker restart validates policies and tty gate" test_docker_restart_validation_and_tty_gate
run_test "start existing run appends retained log" test_start_existing_run_appends_retained_log
run_test "Docker publish and volume flags are rejected" test_docker_publish_and_volume_rejected
run_test "Docker -i keeps non-PTY stdin open" test_docker_interactive_stdin_pipes_to_child
run_test "Docker -it foreground attaches and detaches" test_docker_tty_foreground_attaches_and_detaches
run_test "Docker --detach-keys changes TTY detach sequence" test_docker_tty_custom_detach_keys
run_test "special characters are preserved in argv JSON" test_special_chars_args
run_test "logging captures stdout+stderr" test_log_capture
run_test "logs -n prints the newest lines; -f drains to the end" test_logs_tail_and_follow
run_test "-f starts and follows output" test_start_follow_short_form
run_test "tail <id> tails an existing run log" test_tail_verb_existing_id
run_test "persistent stale records remain visible and dumpable" test_persistent_stale_records
run_test "missing boot source does not force stale" test_boot_unavailable_does_not_force_stale
run_test "leader zombie with live group remains running" test_leader_zombie_group_still_running
run_test "tail <id> prints finished log output" test_tail_finished_log_prints_existing_output
run_test "--console works without an external attach tool" test_console_does_not_require_external_attach_tool
run_test "console reports a normal run has no console" test_console_reports_non_console_run
run_test "console attach round-trips and tees to the log" test_console_round_trip_and_log_tee
run_test "console exit code is recorded" test_console_exit_code_is_recorded
run_test "end on a console process signals the held group, not the broker" test_end_console_call_signals_target
run_test "end on a console process escalates TERM to KILL" test_end_console_call_escalates_to_kill
run_test "SIGTERM to the console broker forwards to the held group" test_console_broker_term_forwards_to_target
run_test "console rejects unrelated peer UID before replay" test_console_rejects_unrelated_peer_uid_before_replay
run_test "console can reattach after detach" test_console_can_reattach_after_detach
run_test "console socket lives in store dir, not /tmp, for long paths" test_console_socket_lives_in_store_dir
run_test "console target runs in caller cwd (relative-bind restores cwd)" test_console_target_runs_in_caller_cwd
run_test "delete <id> removes exactly one process record/output" test_delete_by_id
run_test "prune -a removes prunable while preserving running" test_prune_all_keeps_running
run_test "save marks the record and is idempotent" test_save_marks_record_and_is_idempotent
run_test "sweeping purge skips saved processes" test_purge_sweep_skips_saved
run_test "purge takes no process name" test_purge_takes_no_process_name
run_test "delete removes a saved ended process" test_delete_removes_saved_ended
run_test "rm -f kills and removes a live saved process" test_rm_force_removes_live_saved
run_test "run reads docker run's grammar: program operand, -w, exact argv, no tty, exit codes" test_docker_run_grammar
run_test "Docker logs preserve output streams and support timestamp ranges" test_docker_log_streams_and_timestamps
run_test "exec uses an existing childless shell and returns output and status" test_exec_uses_existing_childless_shell
run_test "rm follows docker rm's contract" test_rm_docker_contract
run_test "rm resolves as docker rm: exact ID, exact name, unique ID prefix" test_rm_docker_resolution
run_test "a refused record unlink is no removal: rm, delete, purge" test_failed_record_unlink_is_no_removal
run_test "rename of a saved process keeps it saved through purge" test_rename_of_saved_call_keeps_protection
run_test "rename preserves cleared protection and is silent" test_rename_keeps_an_unsaved_call_unsaved
run_test "redial honors a recorded foreground recipe (and -d overrides)" test_redial_honors_recorded_foreground_mode
run_test "redial honors a recorded detached recipe" test_redial_honors_recorded_detached_mode
run_test "redial honors a recorded console recipe" test_redial_honors_recorded_console_mode
run_test "transactional launch rollback on record write failure" test_transactional_record_write_failure
run_test "raw start does not steal trailing --system" test_raw_start_does_not_steal_trailing_system
run_test "long command appears in list, truncated with ..." test_long_command_list_truncates_instead_of_skips
run_test "normal start writes user-local state" test_normal_start_writes_user_local_state
run_test "hand-authored native record is readable; legacy keys ignored" test_native_record_is_readable_when_hand_authored
run_test "root starts use system store and public state is projected" test_root_start_writes_system_store_and_public_unknown
run_test "sudo start writes system state with invoking-user metadata" test_sudo_start_writes_system_store_with_invoking_metadata
run_test "sudo --system home executable uses invoking-user store" test_sudo_system_start_of_home_executable_uses_user_store
run_test "sudo --system home argv paths use invoking-user store" test_sudo_system_start_of_home_argv_paths_uses_user_store
run_test "sudo TTY launch from home: every file stays the user's" test_sudo_home_tty_call_files_stay_users
run_test "sudo context can stop unique invoking-user local run" test_sudo_context_can_stop_unique_user_local_run
run_test "public root index rows are redacted in normal list" test_public_root_index_list_is_redacted
run_test "public root index list reads projected State" test_public_root_index_list_reads_projected_state
run_test "list shows running processes; list all is the ledger with a USER column" test_list_default_is_full_ledger_live_narrows
run_test "list <name> filters the ledger by the process's name" test_list_name_filter_matches_call_name
run_test "list -a renders the projected global ports" test_list_all_renders_global_ports_projection
run_test "list -s/--system shows the redacted global view only" test_system_list_is_redacted_global_only
run_test "ps shows running processes from accessible user and system stores" test_ps_is_docker_machine_wide_running_view
run_test "purge -s re-execs the global sweep through sudo" test_purge_system_reexecs_through_sudo
run_test "root list -a labels owners and walks user homes" test_root_list_all_labels_owner_and_walks_homes
run_test "normal run does not self-elevate on local/root ID conflict" test_user_local_wins_over_public_root_collision
run_test "explicit user:<id> targets user-local run" test_explicit_user_target
run_test "deleted capability flags are rejected honestly" test_cap_flags_are_rejected
run_test "Docker --rm removes run artifacts after exit" test_docker_rm_removes_run_artifacts_after_exit
run_test "--rm: kill/end remove before returning; wait reports the code" test_rm_removed_on_kill_end_and_wait_reports_code
run_test "a process survives its caller's process group being killed" test_call_survives_caller_group_kill
run_test "env flags are recipe data, not backmux's own environment" test_env_flag_is_recipe_data_only
run_test "tail Ctrl-C detaches from tail and does not stop run" test_tail_ctrl_c_detaches_from_tail_and_keeps_run
run_test "foreground: Ctrl-C goes to the program, the prefix then q detaches" test_foreground_keys_interrupt_or_detach
run_test "foreground without a terminal: SIGINT goes to the program" test_foreground_sigint_reaches_the_program
run_test "a bare launch runs attached on a PTY, streamed to a script" test_bare_launch_runs_on_a_pty
run_test "an agent outside backmux gets a name, an inbox, and replies" test_operator_inbox_round_trip
run_test "monitor streams queued and new replies and shares unread progress" test_operator_monitor_stream_and_seen
run_test "inbox timeouts reject overflow and keep long waits alive" test_operator_inbox_timeout_bounds
run_test "inbox names cannot shadow processes, and expire for reuse" test_operator_inbox_names_do_not_shadow_calls
run_test "parallel first sends share one harness inbox" test_operator_inbox_parallel_registration
run_test "a bare launch is a process: no chat, messages behind the header" test_bare_launch_is_a_call_with_headed_messages
run_test "-i: piped input streams in and ends; no PTY" test_pipe_input_streams_and_ends
run_test "-i at a terminal: line editing, detach, attach, Ctrl-D, Ctrl-C" test_pipe_input_keys_detach_and_attach
run_test "-di: attach later types into its input" test_pipe_input_detached_then_attached
run_test "-i: a program that does not read never blocks its broker" test_pipe_input_never_blocks_the_broker
run_test "-i: early close of stdin keeps the exit code and later output" test_pipe_input_early_close_keeps_exit_code
run_test "-i: msg and send --enter complete a line on pipes" test_pipe_input_enter_is_a_newline
run_test "closed or empty stdin: no self-feeding, end of input reaches the program" test_closed_or_empty_stdin_ends_input
run_test "SIGINT to an attached client reaches the program" test_sigint_to_attached_client_reaches_program
run_test "the exit stamp beats a leftover background child" test_exit_stamp_beats_a_leftover_child
run_test "a fast redial prints its own run once; the record is that run's" test_fast_redial_prints_its_own_run
run_test "backmux foo | head ends with 141 and says foo keeps running" test_closed_reader_ends_with_141
run_test "SIGTERM to a launch reaches its program" test_sigterm_to_a_launch_reaches_program
run_test "a piped attach leaves a -di process's input open" test_piped_attach_keeps_di_input_open
run_test "wait --match spans a soft wrap" test_wait_match_spans_a_soft_wrap
run_test "backmux -w cmd | head ends quietly with 141" test_follow_closed_reader_ends_with_141
run_test "a foreground redial shows its own run only" test_foreground_redial_shows_its_run_only
run_test "a stream client's program gets replies to terminal queries" test_stream_client_gets_query_replies
run_test "purges at once each report only what they removed" test_concurrent_purges_count_once
run_test "an ambiguous id prefix lists the processes and exits 6, for every verb" test_ambiguous_id_prefix_lists_and_exits_6
run_test "the start of a name is a target when one process fits" test_name_prefix_targets
run_test "shortened verbs and process names; PATH still wins" test_shortened_top_level_words
run_test "redialing a running process attaches or follows, never starts it twice" test_redial_running_call_goes_back_to_it
run_test "PATH and --restart report a program that cannot run as 126" test_cannot_start_126_by_path_and_restart
run_test "redial keeps the process's saved flag and name" test_redial_keeps_saved_and_name
run_test "concurrent redials of one process start it once" test_concurrent_redials_start_once
run_test "purge leaves a process alone while a redial launches it" test_purge_stands_back_from_a_redial
run_test "end and stop succeed for an ended process and kill reports failure" test_end_on_ended_call_is_success
run_test "send --wait says the input was sent when the wait fails" test_send_wait_says_input_was_sent
run_test "a command that cannot start exits 127 or 126" test_cannot_start_exits_127_and_126
run_test "process names: verbs refused, a taken name exits 11" test_call_names_verbs_and_taken
run_test "attach exits 8 when the process ended, 10 without a console" test_attach_exit_codes
run_test "msg prints the delivered message's id" test_msg_prints_its_id
run_test "end acts on each target; the worst code is returned" test_end_acts_on_each_target
run_test "restarts back off without --restart-delay" test_restart_backs_off_by_default
run_test "build artifacts for static and dynamic coexist" test_build_artifact_coexistence
run_test "concurrent starts produce unique ids" test_concurrent_unique_ids
run_test "--env-file populates the recipe env only" test_env_file_populates_recipe_env
run_test "end on a plain process escalates TERM to KILL" test_end_plain_call_escalates_to_kill
run_test "end signals the recorded group after the leader is gone" test_signal_delivers_to_group_after_leader_exit
run_test "attach is the primary console spelling" test_attach_verb_matches_console
# DIVERGENCE: identity doc promises `logs -p` -t/--time and --date timestamp
# flags, but the logs parser (src/runtime/signal.c backmux_cmd_view_action) knows
# neither: `backmux logs <id> -p -t` exits 5 with the usage line. Re-register
# the test once the flags exist.
run_test "logs to a non-TTY dumps plain raw bytes automatically" test_logs_non_tty_auto_plain
run_test "list -u shows only the invoking user's processes, even under sudo" test_list_user_scope_only_personal
run_test "drop and prune are purge: the sweep, no names" test_drop_alias_matches_prune
run_test "root's plain -d is seen live by other users" test_global_plain_d_seen_live_by_users
run_test "sudo purge sweeps an orphan public entry" test_orphan_public_entry_swept
run_test "unless-stopped restarts crashes but stays down after end" test_restart_unless_stopped
run_test "peek prints the screen as text, with a ruler, and as JSON" test_peek_text_ruler_and_json
run_test "send types text and keys; --wait checks new output and idle time" test_send_text_keys_and_wait
run_test "send encodes arrows for the program's cursor-key mode" test_send_keys_follow_cursor_key_mode
run_test "send --paste brackets only when the program asked" test_send_paste_brackets_when_requested
run_test "wait times out (7), sees early exit (8), and prints exit codes" test_wait_timeout_ended_and_exit_code
run_test "wait --idle settles after output stops" test_wait_idle_settles
run_test "wait: bare --idle means 500 ms" test_wait_bare_idle
run_test "--help after the target prints the full help" test_help_after_target
run_test "send/resize/msg on an ended process say it ended" test_screen_verbs_on_ended_call
run_test "process names may not start with a dash" test_name_rejects_leading_dash
run_test "send: too much text fails with a clear message" test_send_too_large_says_so
run_test "wait: more clients than broker slots still get answers" test_wait_more_clients_than_slots
run_test "resize delivers SIGWINCH and updates the screen" test_resize_delivers_sigwinch
run_test "peek --image writes a well-formed PNG" test_peek_image_png
run_test "--size is the terminal the program first sees; redial replays it" test_size_flag_sets_first_size
run_test "initial size: --size, saved detach-size, invoking terminal, 80x24" test_detach_size_default_and_precedence
run_test "an invalid size starts nothing and replaces nothing" test_invalid_sizes_start_nothing
run_test "panes: a split, then the Record Manager attaches a process into it; keys and clicks; one pane is plain attach again" test_panes_attach_beside_and_hand_back
run_test "kill -9 of the client: a guard gives the terminal back" test_kill_9_gives_the_terminal_back
run_test "the attach list holds only living processes" test_attach_list_only_living
run_test "detach says so, one pane at a time; a second pane is clean; left panes named at the left" test_detach_says_so_and_split_is_clean
run_test "a launch on a terminal is inline: the screen stays, chat is no eraser" test_inline_launch_keeps_the_screen
run_test "panes: A B / C D; swap by letter, past the window to the next; Ctrl-Space 1-9 and m; z; backmux swap by name" test_panes_windows_and_swap
run_test "footers, f, lock and Alt-arrows, w a d rearranging, n rename and ; save" test_footers_lock_rearrange_and_names
run_test "chat is the person's: messages behind the header, replies come back, it follows them" test_chat_is_the_persons
run_test "the grid: half-window slides, o and O, a new terminal in the first empty window" test_grid_new_terminals_and_splits
run_test "the slide: a move between windows passes through frames in between" test_slide_shows_frames_between
run_test "layouts: save, load back (nothing ended, ended ones started), the default for backmux shell" test_layouts_save_load_default
run_test "labels name panes for every verb (peek w1B, msg w1b, peek w2); a label that is also a name is refused" test_places_name_panes_for_every_verb
run_test "an attach takes the active pane's place: a waiting shell ends, a running pane detaches, a pane here trades" test_attach_takes_the_active_pane_place
run_test "Enter on tagged rows: the first takes the active pane's place, the rest open where a new terminal goes" test_tagged_rows_open_beside_each_other
run_test "with no pane on screen (an empty window from the windows panel), an attach goes into the window on screen" test_attach_into_the_window_on_screen
run_test "ending a pane (Ctrl-Space k, its x): an idle shell ends at once; a busy pane asks, n keeps it, a second click ends it" test_end_a_pane
run_test "splits: - opens the column neighbour, / the diagonal, | the row neighbour; a taken quad is refused" test_splits_open_beside_and_refuse_a_taken_quad
run_test "the zone panel (Ctrl-Space 0): a click shows a window, empty or not; a digit goes to that zone, an empty one gets a new terminal; Esc closes it" test_zone_panel_and_an_empty_zone
run_test "the zone panel's magnifier, for a pane carried from the windows panel: a taken quad does nothing, leaving puts it away, a right click follows, a left click moves" test_zone_panel_magnifier
run_test "the windows panel: a pane dragged onto a quad moves there; onto the zone map, the magnifier sends it to a quad; the panel stays open" test_windows_panel_drags_a_pane
run_test "the windows panel: [|] or [-] only on a window it divides; the view is one heavy box" test_windows_panel_marks_only_dividing_windows
run_test "the map panels: both open at once, a title bar drags a panel, its close control closes it, and it opens where it was put" test_map_panels_float
run_test "the windows panel with Quadrants on: shows the view, refuses a drop on a quad, sends a pane to another zone" test_windows_panel_in_a_view
run_test "the keys cross zone borders: Ctrl-Alt-arrows move a pane into the next zone, Alt-arrows go there; the map's edge stops them" test_keys_cross_zones
run_test "a layout keeps each window's H or V" test_layout_keeps_each_window_setting
run_test "a new terminal still starts after an install replaced the running binary" test_new_terminal_after_reinstall
run_test "chat's picker before a first choice: Ctrl-S ticks Assist, Tab chooses the selected agent" test_chat_picker_assist_and_first_tab
run_test "the map: Ctrl-Alt-arrows move a pane and trade homes, a passed pane goes back, Ctrl-Space m, labels; the Record Manager moves a pane here" test_map_moves_and_zones
run_test "bare backmux opens the workspace on a terminal; help inside it and with no terminal" test_bare_backmux_opens_the_workspace
run_test "the map: a pane moved on purpose is not pulled back when another passes its saved home" test_map_move_leaves_a_pane_moved_on_purpose
run_test "the map: a new terminal takes the first empty window, then D of a one-pane window, zoomed for the moment; z zoom stays" test_map_zone_fills_before_the_next
run_test "a window's [|] or [-] switches its panes between columns and rows; quadrants; recording size" test_bar_direction_button
run_test "the log viewer: type to filter, Space excludes lines like the selected one, Ctrl-R resets" test_viewer_filters_and_excludes
run_test "the log viewer: help for its mode; numbers and times come from the index, none shown without one" test_viewer_help_and_index
run_test "the log viewer: follows a growing log, leaves and returns to the tail, says how the process ended" test_viewer_follows_a_growing_log
run_test "the log viewer: playback stops, starts either way, speeds up, slows down, and returns to browsing" test_viewer_playback_transport
run_test "backmux shell: a cleared screen of its own, chat up, the bar, f, Esc, the keys framed, exit restores the screen" test_shell_is_the_persons_screen
run_test "chat lists running agent harnesses only; --agent remembers one; Assist asks for help with the app" test_chat_agents_only_and_assist
run_test "the name bar shows the program a terminal runs in the foreground, and the shell again after it" test_name_bar_shows_the_foreground_program
run_test "the bar's counters open the Record Manager: open a log in a pane, relaunch as a pane" test_bar_counters_launch
run_test "the prefix: twice is one, others cancel, ? shows the keys" test_lead_key_commands_and_cancel
run_test "chat: its x closes it, its title bar drags it" test_chat_close_and_drag
run_test "backmux shell is a process: no chat, messages behind the header, never headless" test_shell_is_a_call
run_test "settings: working, program, args, name; recall, delete, purge all" test_settings_recall_delete_purge_all
run_test "purge all ends a board of shells at once, and finishes when run inside one" test_purge_all_waits_once
run_test "a terminal is recorded from its start: each moment reads back" test_terminal_is_recorded
run_test "a recording holds a resize and a full-screen program" test_recording_resize_and_full_screen
run_test "a wide glyph with one half overwritten records as empty; later moments rebuild" test_recording_overwritten_wide_glyph
run_test "stacked combining characters survive peek, the saved screen and the recording" test_stacked_combining_characters
run_test "every step of a spinner plays, one after another, from one beat" test_recording_keeps_every_spinner_step
run_test "every step of a spinner on a line of text plays, one after another, from one read" test_recording_keeps_every_spinner_step_on_a_line
run_test "pane playback shows a beat's changes across the beat; paused, the whole beat" test_pane_playback_shows_a_beat_across_the_beat
run_test "a screen cleared and drawn again plays without the empty screen between pictures" test_page_plays_a_redrawn_screen_without_flicker
run_test "a program that writes lines of text is recorded as lines, and the page lays them out at its terminal size" test_page_lays_out_lines_of_text
run_test "a full-screen program that ends goes back to the lines, without the restored screen" test_page_leaves_a_screen_for_the_lines
run_test "a recording follows scroll regions, reverse scrolls, inserted lines and the alternate screen" test_recording_follows_every_scroll
run_test "idle recordings publish time markers and playback uses the recorded cursor" test_idle_recording_markers_and_cursor
run_test "the manager retains and exports recordings from multiple runs" test_manager_recording_retention
run_test "the manager protects wait-only services and inherits a selected home" test_manager_service_and_home
run_test "manager launch: the caller's folder unless pinned; multi=on starts a new process" test_manager_launch_folder_and_multi
run_test "the Record Manager's grid: filter, tag all, toggle tagged rows, tag a range" test_manager_grid_tags_and_toggles
run_test "the Record Manager's tabs: Running, Ended, Saved and Layouts; Tab, Shift-Tab and a click switch them" test_manager_tabs
run_test "pane playback opens in reverse and supports shuttle and fine speed steps and playhead dragging" test_playback_of_a_pane
run_test "the playback bar keeps its end while the pane's recording grows" test_playback_bar_keeps_its_end
run_test "text fields edit at the cursor: Home, End, arrows, Delete" test_fields_edit_in_place
run_test "the chat name renames at once; old names deliver until the workspace ends" test_chat_name_rename
run_test "export: x chooses the part of the run, then the file type and the filename" test_export_part_of_a_run
run_test "a bash terminal started from a Backmux bash terminal drops the inherited prompt hook" test_shell_drops_an_inherited_prompt_hook
run_test "a terminal opened with Ctrl-Space Enter inherits none of the workspace's temporary files" test_new_terminal_inherits_no_workspace_file
run_test "the scrollback: Shift-PgUp shows a pane's text reflowed, the wheel scrolls it" test_scrollback_of_a_pane
run_test "the scrollback holds while the program prints; the playback bar's buttons work" test_scrollback_holds_and_playback_buttons
run_test "dragging a line resizes panes for this screen only" test_dragging_a_line_is_not_kept
run_test "drag copies visible text to the clipboard, and the copy can be pasted" test_live_clipboard
run_test "clipboard helpers, wrapped URLs, pane OSC 52, and Alt-drag copy" test_clipboard_helpers_and_program_osc52
run_test "zoom stays on across pane and window selection, including PuTTY keys" test_zoom_navigation_and_putty_keys
run_test "the log viewer searches the full archive and restores the previous filter" test_archive_viewer_searches_both_ends
run_test "end hangs up a terminal and sends SIGTERM to a process with none; stop is SIGTERM" test_end_hangs_up_a_terminal
run_test "end on several asks all before it waits: three that ignore it take 5 seconds, not 15" test_end_several_waits_once
run_test "the Record Manager: a click selects an entry, a second click attaches it" test_manager_click_selects_and_attaches
run_test "the verbs say how it runs; run and start are Docker's spellings" test_verbs_and_docker_spellings
run_test "backmux -it exits as its command did and leaves its last screen" test_tty_foreground_exit_status_and_last_screen
run_test "however an attach ends, the earlier screen returns and backmux says how" test_attach_endings_leave_the_last_screen
run_test "a mistyped command line is a usage error and acts on nothing" test_cli_mistakes_are_usage_errors
run_test "help stays concise, matches its source, and exposes the full reference" test_help_pages_fit_and_say_it
run_test "help is for its reader: an agent gets its tasks, by name, nothing else" test_help_for_its_reader
run_test "the polite name help shows resolves as a target" test_friendly_names_resolve
run_test "a console is free again once its attach client is gone" test_attach_again_after_client_vanishes
run_test "nested attach: the detach keys let go of the innermost first" test_nested_attach_detaches_innermost_first
run_test "a newer attach takes the process; leaving is quiet; names, not ids" test_attach_messages_say_what_happened
run_test "peek shows the last screen after exit; delete removes it" test_peek_after_exit_and_purge
run_test "a terminal's record follows its shell: directory, workload, pipeline, last observation" test_terminal_state_follows_the_shell
run_test "a terminal's workload argv is kept whole: spaces, empty, 20000 characters" test_terminal_workload_argv_is_exact
run_test "a terminal's program is read live: exec in place; background children" test_terminal_live_program_and_children
run_test "save fails, and says so, when the terminal's state cannot be written" test_save_fails_when_terminal_state_cannot_be_written
run_test "recall rebuilds a terminal: its directory, environment source, exact workload" test_recall_rebuilds_the_terminal
run_test "recall restores the observed direct program and preserves the launch recipe" test_recall_restores_observed_direct_program
run_test "layouts distinguish saved sessions from inline launch recipes" test_layout_retains_and_matches_terminal_configurations
run_test "screen verbs refuse processes without a TTY" test_screen_verbs_need_a_tty
run_test "send --mouse to a program without mouse reporting exits 9" test_send_mouse_off_is_reported
run_test "processes see BACKMUX_ID, BACKMUX_NAME, BACKMUX_PARENT" test_call_identity_environment
run_test "attach repaints the live screen" test_attach_repaints_live_screen
run_test "msg delivers between processes and names the sender" test_msg_between_calls
run_test "TTY processes default TERM when the launcher has none" test_tty_call_defaults_term
run_test "arrow keys and mouse move a real program's cursor" test_cursor_control_keys_and_mouse
run_test "keys arrive as exact xterm bytes, one write each" test_keys_exact_bytes_one_write_each
run_test "a whiptail form is driven by keyboard alone" test_whiptail_form_by_keyboard
run_test "send reports a clamped legacy mouse event" test_send_mouse_legacy_clamp_is_reported
run_test "tmux: prefix split, mouse pane focus, detach" test_tmux_prefix_mouse_and_detach
run_test "an ncurses program takes mouse clicks" test_curses_mouse_checklist
run_test "micro: click, double-click, drag select, wheel" test_micro_mouse_editing
run_test "wait --idle needs first output; symlinked programs keep their name" test_wait_idle_needs_first_output_and_symlink_launch
run_test "wait --match --since ignores a stale screen" test_wait_match_since_ignores_stale_screen
run_test "peek --image draws CJK and emoji glyphs" test_peek_image_draws_cjk_and_emoji
run_test "peek --image draws Hebrew, Ethiopic, sextants, math letters" test_peek_image_draws_other_scripts
run_test "peek --image: Noto emoji, and invisible characters draw nothing" test_peek_image_emoji_and_invisibles
run_test "peek --image draws rounded corners as arcs" test_peek_image_rounded_corner
run_test "peek --image wraps the footer on narrow screens" test_peek_image_footer_wraps_on_narrow_screens
run_test "inspect reports the observed state, keeping the recorded one" test_inspect_reports_observed_state
run_test "plain -d leaves nothing behind; -dw keeps a waiter" test_plain_d_leaves_nothing_behind_dw_waits
run_test "another PID namespace: status and control go through the supervisor" test_other_pid_namespace_follows_chain_of_command
run_test "another PID namespace: unavailable log evidence leaves status unknown" test_foreign_namespace_unavailable_log_is_unknown
run_test "another PID namespace: unknown status still permits console control" test_foreign_namespace_unknown_console_remains_usable
run_test "another PID namespace: unknown status still permits stopping through the broker" test_foreign_namespace_unknown_console_can_stop
run_test "another PID namespace: unknown exit waits time out without inventing an exit" test_foreign_namespace_unknown_exit_wait_times_out
run_test "another PID namespace: unreachable console is not reported as ended" test_foreign_namespace_unreachable_console_is_not_ended
run_test "the FIFO console keeps full capability" test_fifo_console_full_capability
run_test "a closed terminal is reported at once, in both console modes" test_console_closed_terminal_is_reported
run_test "FIFO console: root drives a user's process; others get nothing" test_fifo_console_access
run_test "msg delivers at once to a receiver that never goes quiet" test_msg_delivers_at_once_to_a_busy_receiver
run_test "peek --last-alt keeps the last alternate-screen frame" test_peek_last_alt_frame

finish_tests
echo "----------------------------------------------------------------"
echo "summary: $PASSES passed, $FAILS failed, $SKIPS skipped"
if [ "$SKIPS" -ne 0 ]; then
  echo "  (some tests skipped; run as root and/or set BACKMUX_REQUIRE_ROOT_TESTS=1 for full coverage)"
fi
if [ "$FAILS" -ne 0 ]; then
  exit 1
fi
