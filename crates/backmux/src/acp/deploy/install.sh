# The caller defines harness, version and stage_adapter. Only the staging
# function differs between archive and npm installations.
set -eu
base="$HOME/.cache/backmux/agents"
dir="$base/$harness"
lock="$dir.lock"
old="$dir.old"
mkdir -p "$base"

# Serialize new installers on hosts with flock. Keep the directory lock
# for existing clients and remote systems without flock.
if command -v flock >/dev/null 2>&1; then
    exec 9>>"$dir.guard"
    flock -w 60 9 || { echo "backmux: cannot lock $harness installation" >&2; exit 1; }
fi
w=0
while ! mkdir "$lock" 2>/dev/null; do
    lpid=$(cat "$lock/pid" 2>/dev/null || true)
    case "$lpid" in
        ''|*[!0-9]*) ;;
        *) if ! kill -0 "$lpid" 2>/dev/null && mv "$lock" "$lock.stale.$$" 2>/dev/null; then
               rm -rf "$lock.stale.$$"
               continue
           fi ;;
    esac
    # A legacy directory lock has no portable shell notification on release.
    w=$((w+1))
    if [ "$w" -ge 120 ]; then
        echo "backmux: timed out waiting for $harness install lock" >&2
        exit 1
    fi
    sleep 0.5
done

tmp=
restore() {
    if [ ! -e "$dir" ] && [ -d "$old" ]; then
        mv "$old" "$dir" || {
            echo "backmux: could not restore $harness from $old" >&2
            return 1
        }
    fi
}
cleanup() {
    restore || :
    if [ -n "$tmp" ]; then rm -rf "$tmp"; fi
    rm -rf "$lock"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
printf '%s\n' "$$" > "$lock/pid"

# A previous installer may have stopped between renames or completed
# while this request waited for the lock. Recheck before downloading.
restore
if [ -x "$dir/acp-run" ] && [ -f "$dir/.version" ] && [ "$(cat "$dir/.version")" = "$version" ]; then
    printf 'BM_REUSED=%s\n' "$dir/acp-run"
    exit 0
fi
tmp=$(mktemp -d "$dir.tmp.XXXXXXXX")
stage_adapter
chmod 755 "$tmp/acp-run"
printf '%s\n' "$version" > "$tmp/.version"
if [ -e "$dir" ]; then
    rm -rf "$old"
    mv "$dir" "$old"
fi
if ! mv "$tmp" "$dir"; then
    echo "backmux: could not publish the $harness adapter" >&2
    exit 1
fi
tmp=
rm -rf "$old"
printf 'BM_INSTALLED=%s\n' "$dir/acp-run"
