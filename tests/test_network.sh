#!/usr/bin/env bash
# Exercise `backmux network` CLI (ls, inspect, create, rm, allow.d, validation).
set -euo pipefail

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"

if [ ! -x "$BM" ]; then
  echo "test_network: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi

TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-network-test.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT
export HOME="$TMP"
export XDG_STATE_HOME="$TMP/.local/state"
export XDG_CONFIG_HOME="$TMP/.config"

fail() {
  echo "test_network: FAIL: $*" >&2
  exit 1
}

# 1. Help page renders cleanly.
"$BM" network --help >/dev/null || fail "network --help failed"
"$BM" help network >/dev/null || fail "help network failed"

# 2. ls shows built-in networks: none, host, default.
ls_out="$("$BM" network ls)"
printf '%s\n' "$ls_out" | grep -q '^none[[:space:]]\+built-in' || fail "ls missing none: $ls_out"
printf '%s\n' "$ls_out" | grep -q '^host[[:space:]]\+built-in' || fail "ls missing host: $ls_out"
printf '%s\n' "$ls_out" | grep -q '^default[[:space:]]\+built-in' || fail "ls missing default: $ls_out"

# 3. inspect none and host.
none_out="$("$BM" network inspect none)"
printf '%s\n' "$none_out" | grep -q 'no hosts allowed' || fail "inspect none unexpected: $none_out"
host_out="$("$BM" network inspect host)"
printf '%s\n' "$host_out" | grep -q 'unrestricted host network' || fail "inspect host unexpected: $host_out"

# 4. inspect default shows compiled-in sections and picks up allow.d/*.txt in sorted order.
def_out="$("$BM" network inspect default)"
printf '%s\n' "$def_out" | grep -q '^\[harness:claude\][[:space:]]\+# built-in default' || fail "inspect default missing [harness:claude]"
printf '%s\n' "$def_out" | grep -q '^\[dev:github\][[:space:]]\+# built-in default' || fail "inspect default missing [dev:github]"
printf '%s\n' "$def_out" | grep -q '^[[:space:]]\+api\.anthropic\.com$' || fail "inspect default missing api.anthropic.com"

mkdir -p "$HOME/.config/backmux/policies/allow.d"
cat > "$HOME/.config/backmux/policies/allow.d/custom.txt" <<'EOF'
# Custom extension
[org:internal]
git.internal.example  # internal git
*.ci.internal.example
EOF

def_ext="$("$BM" network inspect default)"
printf '%s\n' "$def_ext" | grep -q '^\[org:internal\][[:space:]]\+# allow\.d/custom\.txt' || fail "inspect default missing allow.d/custom.txt section"
printf '%s\n' "$def_ext" | grep -q '^[[:space:]]\+git\.internal\.example$' || fail "inspect default missing custom host"
printf '%s\n' "$def_ext" | grep -q '^[[:space:]]\+\*\.ci\.internal\.example$' || fail "inspect default missing custom wildcard"

# 5. create mynet with --allow and --from default, verify permissions, ls, inspect, rm.
"$BM" network create mynet --allow api.example.com --allow '*.corp.example' --from default || fail "network create mynet failed"

net_dir="$HOME/.config/backmux/networks"
net_file="$net_dir/mynet.txt"
[ -f "$net_file" ] || fail "mynet.txt not created at $net_file"
dir_mode="$(stat -c '%a' "$net_dir" 2>/dev/null || stat -f '%Lp' "$net_dir")"
file_mode="$(stat -c '%a' "$net_file" 2>/dev/null || stat -f '%Lp' "$net_file")"
[ "$dir_mode" = "700" ] || fail "expected networks dir mode 700, got $dir_mode"
[ "$file_mode" = "600" ] || fail "expected mynet.txt mode 600, got $file_mode"

ls_user="$("$BM" network ls)"
printf '%s\n' "$ls_user" | grep -q '^mynet[[:space:]]\+user' || fail "ls missing user network mynet: $ls_user"

insp_user="$("$BM" network inspect mynet)"
printf '%s\n' "$insp_user" | grep -q '^\[harness:claude\][[:space:]]\+# networks/mynet\.txt' || fail "inspect mynet missing copied section"
printf '%s\n' "$insp_user" | grep -q '^\[allow\][[:space:]]\+# networks/mynet\.txt' || fail "inspect mynet missing [allow] section"
printf '%s\n' "$insp_user" | grep -q '^[[:space:]]\+api\.example\.com$' || fail "inspect mynet missing api.example.com"
printf '%s\n' "$insp_user" | grep -q '^[[:space:]]\+\*\.corp\.example$' || fail "inspect mynet missing *.corp.example"

# Duplicate create must fail.
if "$BM" network create mynet --allow another.example.com 2>/dev/null; then
  fail "duplicate network create succeeded"
fi

# 5b. Multi-host --allow <host>... followed by --from default (and --allow with no host refused).
"$BM" network create dev1 --allow a.example.com '*.b.example.org' --from default || fail "multi-host --allow create failed"
insp_dev1="$("$BM" network inspect dev1)"
printf '%s\n' "$insp_dev1" | grep -q '^\[harness:claude\][[:space:]]\+# networks/dev1\.txt' || fail "inspect dev1 missing copied default section"
printf '%s\n' "$insp_dev1" | grep -q '^[[:space:]]\+a\.example\.com$' || fail "inspect dev1 missing a.example.com"
printf '%s\n' "$insp_dev1" | grep -q '^[[:space:]]\+\*\.b\.example\.org$' || fail "inspect dev1 missing *.b.example.org"
"$BM" network rm dev1 || fail "network rm dev1 failed"

if "$BM" network create emptyallow --allow --from default 2>/dev/null; then
  fail "network create accepted --allow with no host"
fi

# 6. Validation refusals: reserved names, invalid names, invalid hosts, --from host.
for reserved in default none host; do
  if "$BM" network create "$reserved" --allow api.example.com 2>/dev/null; then
    fail "network create accepted reserved name '$reserved'"
  fi
  if "$BM" network rm "$reserved" 2>/dev/null; then
    fail "network rm removed built-in '$reserved'"
  fi
done

for bad_name in '../evil' 'MyNet' '-leading' '_leading' 'has.dot' 'has/slash'; do
  if "$BM" network create "$bad_name" --allow api.example.com 2>/dev/null; then
    fail "network create accepted invalid name '$bad_name'"
  fi
done

for bad_host in '*' '*.*' '*.com' 'https://foo.example.com' 'foo.example.com/bar' 'foo.example.com:443' 'foo@bar.com' '.example.com' 'a..b.com'; do
  if "$BM" network create badhostnet --allow "$bad_host" 2>/dev/null; then
    fail "network create accepted invalid host '$bad_host'"
  fi
done

if "$BM" network create fromhost --from host 2>/dev/null; then
  fail "network create --from host succeeded"
fi

# 7. rm mynet succeeds; subsequent inspect/rm fail.
"$BM" network rm mynet || fail "network rm mynet failed"
[ ! -e "$net_file" ] || fail "mynet.txt still exists after rm"
if "$BM" network inspect mynet >/dev/null 2>&1; then
  fail "network inspect succeeded after rm"
fi
if "$BM" network rm mynet >/dev/null 2>&1; then
  fail "network rm succeeded on missing network"
fi

echo "test_network: PASS (ls, inspect, default+allow.d, create/mode-0600, validation refusals, rm)"
