#!/usr/bin/env bash
# Privilege-delegation lane: run the regression suite as a NON-root user that can
# elevate via passwordless sudo, and let the suite elevate per-test.
#
# The suite's as_user/as_root/as_sudo_from_user helpers exercise user, root,
# and sudo invocations separately, including SUDO_UID/SUDO_USER provenance.
# Builds and cleanup remain owned by the non-root test runner.
# BACKMUX_REQUIRE_ROOT_TESTS=1 makes skipped privilege-sensitive tests fail.
#
# Shared verbatim by the GitHub CI lane (runs as the non-root 'runner') and by
# scripts/linux.sh (runs this as the container's non-root 'ci' sudoer).
set -euo pipefail

if [ "$(id -u)" -eq 0 ]; then
  echo "test_root.sh: run as a non-root user with passwordless sudo." >&2
  echo "  This lane tests sudo invocations with the invoking user's" >&2
  echo "  SUDO_UID/SUDO_USER. In the container use" >&2
  echo "  'scripts/linux.sh root' (it runs this as the non-root 'ci' sudoer)." >&2
  exit 1
fi
if ! command -v sudo >/dev/null 2>&1 || ! sudo -n true >/dev/null 2>&1; then
  echo "test_root.sh: need passwordless sudo — the elevated tests must be able to run," >&2
  echo "  and BACKMUX_REQUIRE_ROOT_TESTS=1 makes a missing root actor a hard failure." >&2
  exit 1
fi

src="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
werror="${CFLAGS:--std=c11 -Wall -Wextra -Wpedantic -Werror -O2}"
root_only="${BACKMUX_ROOT_ONLY:-0}"

prebuilt_bin=""
if [ -n "${BACKMUX_PREBUILT_TEST_BIN:-}" ]; then
  if [ ! -x "$BACKMUX_PREBUILT_TEST_BIN" ]; then
    echo "test_root.sh: BACKMUX_PREBUILT_TEST_BIN is not executable: $BACKMUX_PREBUILT_TEST_BIN" >&2
    exit 1
  fi
  prebuilt_bin="$(CDPATH= cd -- "$(dirname -- "$BACKMUX_PREBUILT_TEST_BIN")" && pwd)/$(basename -- "$BACKMUX_PREBUILT_TEST_BIN")"
fi
if [ -n "${BACKMUX_RUST_ARCHIVE_DIR:-}" ] && [ -d "$BACKMUX_RUST_ARCHIVE_DIR" ]; then
  BACKMUX_RUST_ARCHIVE_DIR="$(CDPATH= cd -- "$BACKMUX_RUST_ARCHIVE_DIR" && pwd)"
  export BACKMUX_RUST_ARCHIVE_DIR
fi

# Complete list of root/sudo/system/namespace privilege-sensitive tests in tests/.
# Used when BACKMUX_ROOT_ONLY=1 to avoid re-running unrelated unprivileged tests.
root_test_only='^(test_public_index_write_rollback|test_system_store_directory_modes|test_system_store_tightens_preexisting_loose_dir|test_system_store_refuses_symlinked_critical_dirs|test_system_store_artifacts_owned_by_root|test_nonroot_ignores_spoofed_sudo_provenance|test_console_rejects_unrelated_peer_uid_before_replay|test_exec_uses_existing_childless_shell|test_raw_start_does_not_steal_trailing_system|test_normal_start_writes_user_local_state|test_root_start_writes_system_store_and_public_unknown|test_sudo_start_writes_system_store_with_invoking_metadata|test_sudo_system_start_of_home_executable_uses_user_store|test_sudo_system_start_of_home_argv_paths_uses_user_store|test_sudo_home_tty_call_files_stay_users|test_sudo_context_can_stop_unique_user_local_run|test_public_root_index_list_is_redacted|test_public_root_index_list_reads_projected_state|test_system_list_is_redacted_global_only|test_purge_system_reexecs_through_sudo|test_root_list_all_labels_owner_and_walks_homes|test_user_local_wins_over_public_root_collision|test_list_user_scope_only_personal|test_global_plain_d_seen_live_by_users|test_orphan_public_entry_swept|test_detach_size_default_and_precedence|test_manager_service_and_home|test_inspect_reports_observed_state|test_other_pid_namespace_follows_chain_of_command|test_foreign_namespace_unavailable_log_is_unknown|test_foreign_namespace_unknown_console_remains_usable|test_foreign_namespace_unknown_console_can_stop|test_foreign_namespace_unknown_exit_wait_times_out|test_foreign_namespace_unreachable_console_is_not_ended|test_fifo_console_access|test_mcp_launch_root) '

# Build + run in a private temp copy so the host/source tree is never mutated.
# Everything here runs as this one non-root user, so the EXIT-trap cleanup owns
# what it removes.
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/src"
# Anchor excludes to repo-root paths: a bare --exclude=backmux would also drop
# the include/backmux/ header directory.
tar --exclude='./.git' --exclude='./backmux' --exclude='./backmux-dynamic' --exclude='./backmux-test' \
    --exclude='./obj' --exclude='./obj-test' --exclude='./obj-static' --exclude='./target' \
    --exclude='./backmux.dSYM' --exclude='./backmux-dynamic.dSYM' \
    -C "$src" -cf - . | tar -xf - -C "$tmp/src"

cd "$tmp/src"
umask 022

if [ -n "$prebuilt_bin" ]; then
  # Reuse prebuilt test binary directly (no make clean / Rust / C recompile).
  prebuilt_dir="$(dirname -- "$prebuilt_bin")"
  archive_pref="${BACKMUX_CARGO_PROFILE:-${CARGO_PROFILE:-}}"
  if [ -z "${BACKMUX_RUST_ARCHIVE_DIR:-}" ]; then
    archive_best=""
    for cand in \
      ${archive_pref:+"$src/target/$archive_pref"} \
      ${archive_pref:+"$src/target/release-size/$archive_pref"} \
      "$prebuilt_dir" \
      "$src/target/dev-fast" \
      "$src/target/release" \
      "$src/target/release-size/release"; do
      if [ -f "$cand/libth.a" ] && [ -f "$cand/libbackmux_app.a" ]; then
        if [ -z "$archive_best" ] || [ "$cand/libbackmux_app.a" -nt "$archive_best/libbackmux_app.a" ]; then
          archive_best="$cand"
        fi
        [ -z "$archive_pref" ] || break
      fi
    done
    [ -z "$archive_best" ] || export BACKMUX_RUST_ARCHIVE_DIR="$archive_best"
  fi
  if [ -z "${TH6_TEXT:-}" ]; then
    for cand in \
      "$prebuilt_dir/th6_text" \
      ${archive_pref:+"$src/target/$archive_pref/examples/th6_text"} \
      "$src/target/dev-fast/examples/th6_text" \
      "$src/target/release/examples/th6_text" \
      "$src/target/release-size/release/examples/th6_text"; do
      if [ -x "$cand" ]; then
        export TH6_TEXT="$cand"
        break
      fi
    done
  fi
  if [ -z "${STREAM_PROBE:-}" ]; then
    for cand in \
      "$prebuilt_dir/stream_probe" \
      ${archive_pref:+"$src/target/$archive_pref/examples/stream_probe"} \
      "$src/target/dev-fast/examples/stream_probe" \
      "$src/target/release/examples/stream_probe" \
      "$src/target/release-size/release/examples/stream_probe"; do
      if [ -x "$cand" ]; then
        export STREAM_PROBE="$cand"
        break
      fi
    done
  fi
  if [ "$root_only" = "1" ]; then
    BACKMUX_REQUIRE_ROOT_TESTS=1 BACKMUX_TEST_BIN="$prebuilt_bin" \
      BACKMUX_TEST_ONLY="${BACKMUX_TEST_ONLY:-$root_test_only}" \
      bash tests/test_backmux.sh
  else
    BACKMUX_REQUIRE_ROOT_TESTS=1 BACKMUX_TEST_BIN="$prebuilt_bin" \
      bash tests/test_backmux.sh
  fi
  sudo -n env -u SUDO_USER -u SUDO_UID -u SUDO_GID -u SUDO_COMMAND \
    BACKMUX_TEST_BIN="$prebuilt_bin" bash tests/test_root.sh
elif [ "$root_only" = "1" ]; then
  jobs=$(nproc 2>/dev/null || getconf _NPROCESSORS_ONLN 2>/dev/null || echo 2)
  make clean
  make -j"$jobs" backmux-test CFLAGS="$werror"
  BACKMUX_REQUIRE_ROOT_TESTS=1 BACKMUX_TEST_BIN="$PWD/backmux-test" \
    BACKMUX_TEST_ONLY="${BACKMUX_TEST_ONLY:-$root_test_only}" \
    bash tests/test_backmux.sh
  sudo -n env -u SUDO_USER -u SUDO_UID -u SUDO_GID -u SUDO_COMMAND \
    BACKMUX_TEST_BIN="$PWD/backmux-test" bash tests/test_root.sh
else
  make clean
  BACKMUX_REQUIRE_ROOT_TESTS=1 make test CFLAGS="$werror"
fi
