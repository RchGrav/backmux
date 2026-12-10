# Sourced by tests of what a person does with Backmux. Run as root (the root
# CI lane), it runs the calling test again as a throwaway user, as
# test_backmux.sh acts as one: root's own launches use the system store and a
# clean environment (docs/launcher.md), which test_root.sh covers.
if [ "$(id -u)" -eq 0 ] && [ -z "${BACKMUX_TEST_ACTOR:-}" ]; then
    _actor="backmux_t$$"
    if ! useradd -M -d /nonexistent -s /bin/sh "$_actor" 2>/dev/null; then
        echo "=== $(basename "$0"): SKIP (as root, no throwaway user could be created) ==="
        exit 0
    fi
    _rc=0
    setpriv --reuid="$(id -u "$_actor")" --regid="$(id -g "$_actor")" --init-groups \
        env BACKMUX_TEST_ACTOR="$_actor" bash "$0" "$@" || _rc=$?
    userdel "$_actor" >/dev/null 2>&1 || true
    exit "$_rc"
fi
