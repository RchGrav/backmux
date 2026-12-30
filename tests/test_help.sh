# tests/test_help.sh - help: the pages match their sources and fit 80
# columns, help is for its reader (an agent gets its tasks, by name; a
# person the front page and the index), the keys pages are the panel's
# source, and the polite names help shows resolve. Sourced by
# test_backmux.sh, which registers these with run_test. Why a file of its
# own: the 500-line rule (AGENTS.md) - new tests go in files by area.

test_help_pages_fit_and_say_it() {
  python3 - "$BACKMUX_TEST_BIN" <<'PY' || return 1
from pathlib import Path
import re
import subprocess
import sys

binary = sys.argv[1]
pages = Path("src/cli/help")
specs = Path("src/cli/specs.c").read_text()

import os
ENV = os.environ.copy()
for key in ("BACKMUX_ID", "BACKMUX_NAME", "BACKMUX_PARENT", "BACKMUX_ROLE",
            "BACKMUX_TODO_ID", "BACKMUX_TODO_ROLE", "BACKMUX_TODO_REVIEW_TARGET"):
    ENV.pop(key, None)
ENV["BACKMUX_TEST_HELP_READER"] = "person"

def screen(*args):
    result = subprocess.run([binary, *args], capture_output=True, check=False, env=ENV)
    assert result.returncode == 0, (args, result.returncode, result.stderr)
    assert not result.stderr, (args, result.stderr)
    assert result.stdout, (args, "empty help")
    for number, line in enumerate(result.stdout.decode().splitlines(), 1):
        assert len(line) <= 80, (args, number, len(line), line)
    return result.stdout

def help_output(*args):
    output = b""
    page = 1
    call = args
    while True:
        data = screen(*call)
        header = re.match(rb"Page (\d+) of (\d+) +(?:Next|First) +backmux (help [^\n]+)\n\n", data)
        if not header:
            assert page == 1 and len(data.splitlines()) <= 24, (args, page, data)
            return data
        assert int(header[1]) == page and 1 < int(header[2]) < 100, (args, header)
        body = data[header.end():]
        assert body and len(body.splitlines()) <= 24, (args, body)
        output += body
        call = header[3].decode().split()
        if page == int(header[2]):
            assert call[-2:] == ["--page", "1"], call
            return output
        page += 1
        assert call[-2:] == ["--page", str(page)], call

for bad in ["0", "-1", "123456", "3oops", ""]:
    res = subprocess.run([binary, "help", "run", "--page", bad], env=ENV, capture_output=True)
    assert res.returncode and not res.stdout and b"page" in res.stderr.lower(), bad

# A page as --full prints it: tag lines and lines about the reader left out.
KEYS = r"\{!?(id|persona_id|name|name_raw|parent|parent_raw|last_from|last_from_raw|last_at|inbox|inbox_raw|next|vault|vault_help|mcp_status)\}"
TAGS = re.compile(r"^\[(agent|managed|person|inside|outside|all)( (agent|person|inside|outside|all))*\]$")
def lines(path):
    text = path.read_text()
    return text[:-1].split("\n") if text.endswith("\n") else text.split("\n")

def whole(path):
    keep, private = [], False
    for line in lines(path):
        if TAGS.match(line):
            private = line == "[managed]"
        elif not private and not re.search(KEYS, line):
            keep.append(line)
    return "".join(l + "\n" for l in keep).encode()

# A page as a person outside backmux reads it: blocks for agents left out.
def person(path):
    keep, agent, inside = [], None, None
    for l in lines(path):
        if TAGS.match(l):
            words = l[1:-1].split()
            agent = True if "agent" in words or "managed" in words else False if "person" in words else None
            inside = True if "inside" in words else False if "outside" in words else None
            continue
        if agent is True or inside is True or re.search(KEYS, l):
            continue
        keep.append(l)
    return "".join(l + "\n" for l in keep).encode()

overview = help_output("help")
assert len(overview.splitlines()) <= 26, "the overview should remain a short entry point"
assert overview.split(b"\n", 1)[1] == person(pages / "overview.txt")
for args in [("-h",), ("--help",), ("help", "-h"), ("help", "--help")]:
    assert help_output(*args) == overview, args

# help all is the index, never every page again
short_index = help_output("help", "all")
assert short_index == (pages / "topics.txt").read_bytes()
assert len(short_index.splitlines()) <= 14
index = help_output("help", "--full", "all")
assert index == (pages / "index.txt").read_bytes(), "help all is the command index"
assert len(index.splitlines()) <= 60, "the index stays short"
for section in ("guides", "reference", "extra", "commands", "tasks"):
    for path in sorted((pages / section).glob("*.txt")):
        topic = "agents" if (section, path.stem) == ("tasks", "index") else "personas" if (section, path.stem) == ("commands", "agents") else path.stem
        assert help_output("help", "--full", topic) == whole(path), (path, "--full differs from source")
        rendered = help_output("help", topic)
        if section != "tasks":
            assert rendered == person(path), (path, "rendered text differs from source")
        if section in ("guides", "extra"):
            # the index names every guide
            assert re.search(rb"(?m)^\s+" + path.stem.encode() + rb"\s", index), (path, "undiscoverable guide")
        if section == "tasks" and path.stem != "index":
            assert path.stem.encode() in help_output("help", "agents").split(), (path, "task not indexed")
            assert help_output("help", "agents", path.stem) == rendered, path

commands = re.findall(r'^\s+\{"([a-z][a-z0-9_-]*)", (NULL|"[a-z][a-z0-9_-]*"),', specs, re.M)
assert commands, "no command specs found"
# No command prints every page in one text. manual did (49 KB): agents ran
# it by reflex for a task one page covered, at the cost of their context.
assert "manual" not in {name for name, _ in commands}, "manual is back"
for name, alias in commands:
    canonical = name if alias == "NULL" else alias.strip('"')
    assert canonical.encode() in short_index.split(), (canonical, "not in compact index")
    page = pages / "commands" / (canonical + ".txt")
    assert page.is_file(), (name, "missing command page")
    expected = person(page)
    assert help_output("help", "personas" if name == "agents" else name) == expected, name
    if alias != "NULL":
        # An alias is named on the page it shares: with manual gone, no
        # generated alias list would show one that a page forgot.
        assert re.search(rb"\b" + name.encode() + rb"\b", whole(page)), (name, "alias not named on its command's page")
    if name != "help":
        for flag in ("-h", "--help"):
            assert help_output(name, flag) == expected, (name, flag)

# The complete reference and the Ctrl-Space ? panel read the
# same pages, and every key there is one the prefix code handles.
order = ["about", "prefix", "playback", "scrollback", "windows", "terminal", "more", "mouse"]
assert help_output("help", "--full", "keys") == b"".join(whole(pages / "keys" / (n + ".txt")) for n in order)
keys = help_output("help", "keys")
assert keys == person(pages / "menus/keyboard.txt")
vault = help_output("help", "vault")
assert vault == person(pages / "commands/vault.txt") and len(vault.splitlines()) <= 24
assert b"backmux vault create openrouter" in vault and b"backmux vault create venice" in vault
assert len(help_output("help", "keyboard").splitlines()) <= 12
for topic in ["prefix", "scrollback", "playback", "windows", "zones"]:
    source = "terminal" if topic == "zones" else topic
    assert help_output("help", topic) == person(pages / "keys" / (source + ".txt"))
for query in ("key", "credentials", "token", "secret", "apikey", "API-KEY"):
    assert help_output("help", query) == vault
assert b"backmux api help" in help_output("help", "api")
for provider in ("openrouter", "venice"):
    card = help_output("help", provider)
    first = help_output("help", "search", provider).splitlines()[0]
    assert b"help connection" in first and b"OpenRouter or Venice" in first, first
    assert len(card.splitlines()) <= 12
    assert b"backmux vault create " + provider.encode() in card and b"Connection" in card
    assert b"marked Provider" in card and b"Direct + Proxy" not in card
for query, match in [(("search", "encrypted"), b"vault"), (("openruter",), b"connection"),
                     (("copy", "text"), b"scrollback"), (("find", "agents"), b"harnesses"),
                     (("save api key",), b"vault"), (("secreet",), b"vault"),
                     (("agents", "read", "terminal"), b"look")]:
    results = help_output("help", *query)
    assert 1 <= len(results.splitlines()) <= 4, query
    assert b"backmux help " + match + b" " in results, (query, results)
miss = subprocess.run([binary, "help", "zzzzzzzzzzz"], env=ENV, capture_output=True)
assert miss.returncode and not miss.stdout and b"help search" in miss.stderr
assert len(miss.stderr.splitlines()) == 1
mux = Path("src/console/mux_keys.c").read_text()
handled_raw = re.findall(r"case '(\\?.)':", mux.split("int mux_command(", 1)[1].split("\n}\n", 1)[0])
unescape = {"\\r": "\r", "\\n": "\n", "\\\\": "\\"}
handled = {unescape.get(k, k) for k in handled_raw} - {"\n"}
listed = set()
for line in lines(pages / "keys" / "prefix.txt"):
    if line.startswith("  "):
        key = line.strip().split("  ")[0]
        if key in ("Alt-arrows", "arrows", "Alt-1 to 5", "PgUp", "Ctrl-Space", "]", "1-9"):
            continue  # no prefix; sequences, read before the keys (mux_input.c); the prefix; the detach key; the default case
        for k in key.split():
            listed.add("\r" if k == "Enter" else k)
assert listed == handled, ("panel and prefix code differ", sorted(listed ^ handled))
for key in ("z", "Z"):
    assert any(line.startswith(f"  {key}  ") for line in lines(pages / "keys" / "prefix.txt")), (
        "Pane zoom and the zoom bar need separate help entries", key
    )
assert "t" in listed and "T" not in listed, "Terminal zones uses only lowercase t after the prefix"

# Every command page starts, under its usage, with the line help all shows.
purpose = {}
for line in lines(pages / "index.txt"):
    for part in (line[:42], line[42:]):
        m = re.match(r"^  ([a-z]+)\s{2,}(\S.*?)\s*$", part)
        if m:
            purpose[m.group(1)] = m.group(2)
for name, alias in commands:
    if alias != "NULL":
        continue
    assert name in purpose, (name, "not in help all")
    page = person(pages / "commands" / (name + ".txt")).decode().split("\n")
    start = max(i for i, l in enumerate(page) if l.startswith("usage:"))
    end = next(i for i in range(start, len(page)) if not page[i].strip())
    assert page[end + 1] == purpose[name], (name, page[end + 1], purpose[name])

renamed = specs.split("help_renamed[][2]", 1)[1].split("};", 1)[0]
for old, new in re.findall(r'\{"([a-z]+)", "([a-z]+)"\}', renamed):
    assert help_output("help", old) == help_output("help", new), (old, new)

for command in ("screenshot", "send", "wait", "msg", "inbox", "monitor"):
    result = subprocess.run([binary, command, "x", "--bogus"], capture_output=True)
    assert result.returncode != 0, (command, "invalid flag accepted")
    assert all(len(line) <= 80 for line in result.stderr.decode().splitlines()), command
PY
  out_has 'from now on' "$BACKMUX_TEST_BIN" help tail || return 1
  out_has 'log_path' "$BACKMUX_TEST_BIN" help inspect || return 1
  if out_has '--plain' "$BACKMUX_TEST_BIN" help inspect; then echo "help inspect still names --plain" >&2; return 1; fi
  out_has 'usage error' "$BACKMUX_TEST_BIN" help scripting || return 1
}

# Agent help shares the three workflows and explains the reply path for
# the caller. An ancestor harness selects the agent view.
test_help_for_its_reader() {
  local out id full lead flag index
  index=$(BACKMUX_TEST_HELP_READER=person "$BACKMUX_TEST_BIN" help all) || return 1
  "$BACKMUX_TEST_BIN" -dt --name sleek_carbon -- /bin/sh -c 'while :; do sleep 1; done' </dev/null >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --name lead -- /bin/sh -c 'while :; do sleep 1; done' </dev/null >/dev/null || return 1
  "$BACKMUX_TEST_BIN" msg sleek_carbon "hello" >/dev/null 2>&1 || return 1
  id=$("$BACKMUX_TEST_BIN" inspect sleek_carbon | python3 -c 'import json,sys; d=json.load(sys.stdin); d=d[0] if isinstance(d,list) else d; print(d.get("id") or d.get("Id"))') || return 1

  out=$(BACKMUX_TEST_HELP_READER=agent BACKMUX_ID="$id" BACKMUX_NAME=sleek_carbon BACKMUX_PARENT=lead "$BACKMUX_TEST_BIN" help) || return 1
  [[ $out == *"inside Backmux"* && $out == *"Hello, Sleek Carbon (sleek_carbon)"* ]] || { echo "inside: no polite ID: $out" >&2; return 1; }
  [[ $out == *"Direct parent: Lead"*"Report back: backmux msg lead"* ]] || { echo "inside: no parent: $out" >&2; return 1; }
  [[ $out == *"Last message from "*"Reply: backmux msg "* ]] || { echo "inside: no last message: $out" >&2; return 1; }
  [[ $out == *"Debugging TUI"*"Orchestrating Agents"*"backmux msg --received"*"Process Management (Background Processes)"* ]] || { echo "inside: wrong workflows: $out" >&2; return 1; }
  [[ $out == *"backmux help all"*"List all commands and help topics"* ]] || { echo "inside: no link to the index" >&2; return 1; }
  [[ $out != *"backmux monitor"* && $out != *"backmux inbox"* && $out != *"Ctrl-Space"* && $out != *"{"* ]] || { echo "inside: unrelated help: $out" >&2; return 1; }
  [ "$(printf '%s\n' "$out" | wc -l)" -le 30 ] || { echo "inside: front page too long" >&2; return 1; }
  [ "$(BACKMUX_TEST_HELP_READER=agent BACKMUX_ID="$id" "$BACKMUX_TEST_BIN" help all)" = "$index" ] || { echo "inside: help all differs from the command index" >&2; return 1; }
  for flag in -h --help; do
    [ "$(BACKMUX_TEST_HELP_READER=agent BACKMUX_ID="$id" BACKMUX_NAME=sleek_carbon BACKMUX_PARENT=lead "$BACKMUX_TEST_BIN" "$flag")" = "$out" ] || return 1
  done
  [ "$(BACKMUX_TEST_HELP_READER=agent BACKMUX_ID="$id" BACKMUX_NAME=sleek_carbon BACKMUX_PARENT=lead "$BACKMUX_TEST_BIN" help agents)" = "$out" ] || { echo "help agents is not the agent's index" >&2; return 1; }
  lead=$("$BACKMUX_TEST_BIN" inspect lead | python3 -c 'import json,sys; d=json.load(sys.stdin); d=d[0] if isinstance(d,list) else d; print(d.get("id") or d.get("Id"))') || return 1
  out=$(BACKMUX_TEST_HELP_READER=agent BACKMUX_ID="$id" BACKMUX_NAME=sleek_carbon BACKMUX_PARENT="$lead" "$BACKMUX_TEST_BIN" help) || return 1
  [[ $out == *"Direct parent: Lead"*"Report back: backmux msg lead"* ]] || { echo "parent by ID not shown by name: $out" >&2; return 1; }
  out=$(BACKMUX_TEST_HELP_READER=agent BACKMUX_ID="$id" BACKMUX_NAME=sleek_carbon "$BACKMUX_TEST_BIN" help reply) || return 1
  [[ $out == *"for Sleek Carbon"* && $out == *"msg --received"* && $out != *"your inbox"* && $out != *"backmux help replies"* ]] || { echo "inside reply page: $out" >&2; return 1; }

  out=$(env -u BACKMUX_ID -u BACKMUX_NAME -u BACKMUX_PARENT BACKMUX_TEST_HELP_READER=agent "$BACKMUX_TEST_BIN" help) || return 1
  [[ $out == *"outside Backmux"*"Debugging TUI"*"Orchestrating Agents"*"backmux monitor"*"backmux inbox --wait"*"Process Management (Background Processes)"* ]] || { echo "outside: wrong workflows: $out" >&2; return 1; }
  [[ $out == *"backmux help all"*"List all commands and help topics"* ]] || { echo "outside: no link to the index" >&2; return 1; }
  [[ $out != *"backmux msg --received"* && $out != *"Direct parent"* ]] || { echo "outside: inside guidance: $out" >&2; return 1; }
  [ "$(env -u BACKMUX_ID -u BACKMUX_NAME BACKMUX_TEST_HELP_READER=agent "$BACKMUX_TEST_BIN" help all)" = "$index" ] || { echo "outside: help all differs from the command index" >&2; return 1; }
  for flag in -h --help; do
    [ "$(env -u BACKMUX_ID -u BACKMUX_NAME BACKMUX_TEST_HELP_READER=agent "$BACKMUX_TEST_BIN" "$flag")" = "$out" ] || return 1
  done
  out=$(env -u BACKMUX_ID -u BACKMUX_NAME BACKMUX_TEST_HELP_READER=agent "$BACKMUX_TEST_BIN" help delegate) || return 1
  [[ $out == *"backmux monitor as a background command"* && $out == *"backmux help replies"* ]] || { echo "outside delegate: $out" >&2; return 1; }
  out=$(env -u BACKMUX_ID -u BACKMUX_NAME BACKMUX_TEST_HELP_READER=agent "$BACKMUX_TEST_BIN" help reply) || return 1
  [[ $out == *"backmux help replies"* && $out != *"what has arrived here"* ]] || { echo "outside reply page: $out" >&2; return 1; }

  out=$(BACKMUX_TEST_HELP_READER=person "$BACKMUX_TEST_BIN" help) || return 1
  [[ $out == "backmux "* && $out == *"LAUNCH PROGRAMS"* && $out != *"Orchestrating Agents"* ]] || { echo "person: not the front page" >&2; return 1; }
  full=$(BACKMUX_TEST_HELP_READER=agent BACKMUX_ID="$id" BACKMUX_NAME=sleek_carbon "$BACKMUX_TEST_BIN" help --full agents) || return 1
  [[ $full == *"inside Backmux"*"outside Backmux"*"Agent command reference"* && $full == *"backmux msg --received"*"backmux monitor"* && $full != *"{"* && $full != *"Sleek Carbon"* ]] || { echo "--full: $full" >&2; return 1; }

  # Detection: a harness among the parents - here a script named claude, run
  # by python3 as harnesses installed by npm or pip are (a copied /bin/sh
  # would do on Linux, but macOS kills a renamed copy of a system binary).
  printf '#!/usr/bin/env python3\nimport subprocess, sys\nsubprocess.run([sys.argv[1], "help"])\n' >"$TEST_ROOT/claude" || return 1
  chmod +x "$TEST_ROOT/claude" || return 1
  out=$(env -u BACKMUX_TEST_HELP_READER -u BACKMUX_ID -u BACKMUX_NAME "$TEST_ROOT/claude" "$BACKMUX_TEST_REAL_BIN") || return 1
  [[ $out == *"outside Backmux"*"Orchestrating Agents"*"backmux monitor"* ]] || { echo "a claude parent did not make an agent reader: $out" >&2; return 1; }

  out=$(BACKMUX_TEST_HELP_READER=agent BACKMUX_ID="$id" BACKMUX_NAME=sleek_carbon BACKMUX_TODO_ID=42 BACKMUX_TODO_ROLE=implementation "$BACKMUX_TEST_BIN" help) || return 1
  [[ $out == *"Active Todo Ticket: BM-42 (role: implementation)"* && $out == *"backmux todo show 42"* && $out == *"Next: backmux help todo"* ]] || { echo "todo impl help card missing: $out" >&2; return 1; }
  [ "$(printf '%s\n' "$out" | wc -l)" -le 24 ] || { echo "todo impl help card exceeds 24 lines" >&2; return 1; }
  python3 -c 'import sys; lines=sys.stdin.read().splitlines(); assert all(len(l)<=80 for l in lines), lines' <<<"$out" || return 1

  out=$(BACKMUX_TEST_HELP_READER=agent BACKMUX_ID="$id" BACKMUX_NAME=sleek_carbon BACKMUX_TODO_ID=42 BACKMUX_TODO_ROLE=review BACKMUX_TODO_REVIEW_TARGET=claude "$BACKMUX_TEST_BIN" help) || return 1
  [[ $out == *"Active Todo Review: BM-42 (target: claude)"* && $out == *"Merging"* ]] || { echo "todo review help card missing: $out" >&2; return 1; }
}

# The polite form help shows ("Sleek Carbon") resolves to the name, in any
# case, a space for an underscore; an exact name still wins.
test_friendly_names_resolve() {
  local rc err="$TEST_ROOT/friendly.err"
  "$BACKMUX_TEST_BIN" -dt --name sleek_carbon -- /bin/sh -c 'while :; do sleep 1; done' </dev/null >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --name Editor -- /bin/sh -c 'while :; do sleep 1; done' </dev/null >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --name editor -- /bin/sh -c 'while :; do sleep 1; done' </dev/null >/dev/null || return 1
  out_has 'name: *sleek_carbon' "$BACKMUX_TEST_BIN" info "Sleek Carbon" || { echo "Sleek Carbon did not resolve" >&2; return 1; }
  out_has 'name: *sleek_carbon' "$BACKMUX_TEST_BIN" info "sleek carbon" || { echo "sleek carbon did not resolve" >&2; return 1; }
  out_has 'name: *Editor$' "$BACKMUX_TEST_BIN" info Editor || { echo "the exact name lost" >&2; return 1; }
  out_has 'name: *editor$' "$BACKMUX_TEST_BIN" info EDITOR || { echo "EDITOR did not fall back to editor" >&2; return 1; }
  rc=0; "$BACKMUX_TEST_BIN" info "No Such" >/dev/null 2>"$err" || rc=$?
  [ "$rc" -eq 5 ] && grep -q "'No Such'" "$err" || { echo "not found: rc=$rc $(cat "$err")" >&2; return 1; }
  "$BACKMUX_TEST_BIN" msg "Sleek Carbon" polite-hello >/dev/null 2>&1 || { echo "msg to the polite name failed" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait sleek_carbon --match polite-hello --timeout 5000 >/dev/null || { echo "msg to the polite name not delivered" >&2; return 1; }
}
