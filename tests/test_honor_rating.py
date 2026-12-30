#!/usr/bin/env python3
"""Native persona reviews, free returns, and 80x24 help in an isolated store."""
import json
import os
from pathlib import Path
import re
import selectors
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(os.environ.get("BACKMUX_TEST_BIN", ROOT / "backmux-test")).resolve()
NAME = re.compile(r"[a-z]{1,7}_[a-z]{1,7}\Z")

# The native harness remains alive between commands. Input and acknowledgements
# use the real managed PTY; no external polling or ledger writes are involved.
WORKER = r'''#!/usr/bin/env python3
import json, os, pathlib, subprocess, sys, tty
tty.setraw(0)
results = pathlib.Path(os.environ["HONOR_RESULTS"])
binary = os.environ["HONOR_BIN"]
def draw(text):
    os.write(1, ("\x1b[2J\x1b[H" + text.replace("\n", "\r\n")).encode())
draw("HONOR_READY")
pending = b""
while True:
    data = os.read(0, 65536)
    if not data:
        break
    pending += data
    while b"\r" in pending or b"\n" in pending:
        indices = [pending.find(x) for x in (b"\r", b"\n") if x in pending]
        pos = min(indices)
        line, pending = pending[:pos], pending[pos+1:]
        if not line:
            continue
        request = json.loads(line)
        if request.get("exit"):
            sys.exit(0)
        env = os.environ.copy()
        for key in ("BACKMUX_TODO_ID", "BACKMUX_TODO_ROLE", "BACKMUX_TODO_REVIEW_TARGET"):
            env.pop(key, None)
        env.update(request.get("env", {}))
        if request.get("help"):
            env["BACKMUX_TEST_HELP_READER"] = "agent"
        proc = subprocess.run([binary, *request["args"]], env=env,
                              capture_output=True, text=True, timeout=25)
        response = {"rc": proc.returncode, "out": proc.stdout, "err": proc.stderr}
        (results / (request["tag"] + ".json")).write_text(json.dumps(response))
        if request.get("help"):
            draw(proc.stdout)
            # The acknowledgement is placed in the last row, after the child
            # exits, without moving or concealing the identity/statistics rows.
            os.write(1, ("\x1b[24;60HDONE_" + request["tag"]).encode())
        else:
            draw("DONE_" + request["tag"])
'''


def main():
    with tempfile.TemporaryDirectory(prefix="bm-honor-native-") as raw:
        home = Path(raw).resolve()
        project = home / "project"
        project.mkdir()
        results = home / "results"
        results.mkdir()
        artifacts = Path(os.environ.get("BACKMUX_TEST_ARTIFACTS", results)).resolve()
        artifacts.mkdir(parents=True, exist_ok=True)
        env = dict(PATH=os.environ["PATH"], HOME=str(home),
                   BACKMUX_ACTOR_HOME=str(home), XDG_STATE_HOME=str(home / "state"),
                   XDG_CONFIG_HOME=str(home / "config"),
                   BACKMUX_TEST_SYSTEM_STATE_DIR=str(home / "system"),
                   BACKMUX_TEST_HELP_READER="person", TERM="xterm-256color",
                   HONOR_BIN=str(BIN), HONOR_RESULTS=str(results))
        if "BACKMUX_CONSOLE_TRANSPORT" in os.environ:
            env["BACKMUX_CONSOLE_TRANSPORT"] = os.environ["BACKMUX_CONSOLE_TRANSPORT"]
        active = set()
        executions = {}
        mcp = subprocess.Popen([str(BIN), "mcp", "--control"], cwd=project, env=env,
                               stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        sequence = 0

        def rpc(method, **params):
            nonlocal sequence
            sequence += 1
            mcp.stdin.write(json.dumps(dict(jsonrpc="2.0", id=sequence,
                                            method=method, params=params)) + "\n")
            mcp.stdin.flush()
            with selectors.DefaultSelector() as ready:
                ready.register(mcp.stdout, selectors.EVENT_READ)
                assert ready.select(timeout=30), (method, "MCP response timed out")
            reply = json.loads(mcp.stdout.readline())
            assert reply["id"] == sequence and "result" in reply, reply
            return reply["result"]

        rpc("initialize")
        rpc("ping")

        def launch(**arguments):
            result = rpc("tools/call", name="backmux_call", arguments=dict(
                target="backmux", action="process.launch", arguments=arguments))
            reply = json.loads(result["content"][0]["text"])
            assert reply["status"] == "ok", reply
            return reply["data"]

        def run(*args, check=True):
            proc = subprocess.run([str(BIN), *map(str, args)], cwd=project, env=env,
                                  capture_output=True, text=True, timeout=40)
            if check:
                assert proc.returncode == 0, (args, proc.returncode, proc.stdout, proc.stderr)
            return proc

        def api(action, /, **args):
            reply = json.loads(run("api", action, json.dumps(args)).stdout)
            assert reply["status"] == "ok", (action, reply)
            return reply["data"]

        def command(target, tag, args, *, help_screen=False, child_env=None, check=True):
            request = {"tag": tag, "args": args, "help": help_screen, "env": child_env or {}}
            run("send", target, json.dumps(request), "--enter")
            run("wait", target, "--match", "DONE_" + tag, "--timeout", "25000")
            response = json.loads((results / (tag + ".json")).read_text())
            if check:
                assert response["rc"] == 0, (tag, response)
            return response

        def start():
            launched = launch(mode="pty", name="codex", cwd=str(project),
                           argv=[str(worker)], cols=80, rows=24,
                           env={"HONOR_BIN": str(BIN), "HONOR_RESULTS": str(results)})
            target = launched["target"]
            assert target not in executions, ("execution identity reused", target)
            active.add(target)
            executions[target] = api("process.info", target=target)["name"]
            run("resize", target, "80", "24")
            run("wait", target, "--match", "HONOR_READY", "--timeout", "15000")
            return target

        def exit_worker(target):
            run("send", target, json.dumps({"exit": True}), "--enter")
            run("wait", target, "--exit", "--timeout", "15000")
            active.remove(target)

        def dossier(persona):
            return api("persona.dossier", target=persona)["persona"]

        def screen(target, tag, expected, ticket=None):
            extra = {} if ticket is None else {"BACKMUX_TODO_ID": str(ticket),
                                                "BACKMUX_TODO_ROLE": "implementation"}
            response = command(target, tag, ["help"], help_screen=True, child_env=extra)
            assert expected in response["out"], response
            capture = json.loads(run("screenshot", target, "--json").stdout)
            assert (capture["cols"], capture["rows"]) == (80, 24), capture
            lines = capture["lines"]
            text = "\n".join(lines)
            assert "Hello, bright_muse" in text, (tag, "identity scrolled off 80x24", text)
            assert expected in text, (tag, "stats scrolled off 80x24", text)
            assert all(len(line) <= 80 for line in lines), lines
            if ticket is not None:
                assert f"Active Todo Ticket: BM-{ticket}" in text, text
            else:
                assert "Active Todo Ticket:" not in text, text
            (artifacts / f"{tag}.txt").write_text(text + "\n")
            run("screenshot", target, "--image", artifacts / f"{tag}.png")

        def ticket(persona, title):
            issue = api("todo.create", title=title, state="In Progress")["issue"]["id"]
            api("todo.update", id=issue, action="assign", note=persona)
            return issue

        subprocess.run(["git", "init", "-q", "-b", "dev"], cwd=project,
                       check=True, capture_output=True, env=env)
        subprocess.run(["git", "-c", "user.name=Test", "-c", "user.email=test@example.org",
                        "commit", "--allow-empty", "-qm", "honor fixture"], cwd=project,
                       check=True, capture_output=True, env=env)
        revision = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=project,
                                           env=env, text=True).strip()
        worker = home / "codex"
        worker.write_text(WORKER)
        worker.chmod(0o755)
        run("config", "set", "wizard", "skipped")
        try:
            first = start()
            rows = api("persona.leaderboard", all=True)["leaderboard"]
            assert len(rows) == 1, rows
            initial = rows[0]
            persona = initial["persona_id"]
            assert NAME.fullmatch(initial["display_name"]), initial
            assert (initial["total_coins"], initial["evaluated_tickets"], initial["reincarnations"]) == (0, 0, 0)
            command(first, "rename", ["agents", "rename", "bright_muse"])
            renamed = dossier(persona)
            assert renamed["display_name"] == "bright_muse" and renamed["total_coins"] == 0, renamed
            invalid = command(first, "badname", ["agents", "rename", "abcdefgh_muse"], check=False)
            assert invalid["rc"] != 0 and dossier(persona)["display_name"] == "bright_muse", invalid
            unrated = "Score: — · Tickets: 0 · Rating: — · Total Coins: 0"
            screen(first, "help_plain", unrated)
            one = ticket(persona, "First independently reviewed fixture ticket")
            screen(first, "help_todo", unrated, one)
            denied = run("todo", "state", one, "Done", check=False)
            assert denied.returncode != 0 and "Record a passing review" in denied.stdout + denied.stderr, denied
            self_review = command(first, "selfreview", ["api", "todo.review", json.dumps({
                "id": one, "review_score": 4, "note": "Self-certified work must be rejected",
                "submission_rev": revision})], check=False)
            assert "review_forbidden" in self_review["out"] + self_review["err"], self_review
            short_note = run("todo", "review", one, "--score", "5", "--note", "nice",
                             "--submission-rev", revision, check=False)
            assert short_note.returncode != 0, short_note
            review_args = ("todo", "review", one, "--score", "4", "--note",
                           "Verified native identity, isolation, and terminal rendering",
                           "--submission-rev", revision)
            run(*review_args)
            run(*review_args)  # Same attempt cannot mint twice under a new review UID.
            accepted = dossier(persona)
            assert (accepted["total_coins"], accepted["evaluated_tickets"], accepted["last_review_score"]) == (10, 1, 4), accepted
            assert accepted["reincarnations"] == 0 and accepted["completed_tickets"] == 0, accepted
            run("todo", "state", one, "Done")
            assert dossier(persona)["completed_tickets"] == 1
            exit_worker(first)
            returned = start()
            assert api("persona.leaderboard", all=True)["leaderboard"][0]["persona_id"] == persona
            account = dossier(persona)
            assert (account["total_coins"], account["reincarnations"]) == (10, 0), account
            assert account["is_returned_session"], account
            # A zero-work returned session earns no experience and spends no coins.
            exit_worker(returned)
            returned = start()
            account = dossier(persona)
            assert (account["total_coins"], account["reincarnations"]) == (10, 0), account
            retained = {row["id"]: row for row in api("process.list", all=True)["records"]}
            assert len(executions) == 3 and executions.keys() <= retained.keys(), retained
            assert len(set(executions.values())) == 3, executions
            for proc_id, name in executions.items():
                assert retained[proc_id]["name"] == name, ("retained record renamed", retained)
                assert retained[proc_id]["state"] == ("running" if proc_id == returned else "exited"), retained
            two = ticket(persona, "Fresh verified work in returned session")
            api("todo.review", id=two, review_score=5, submission_rev=revision,
                note="Verified all native lifecycle and 80-column help invariants with deterministic regression evidence")
            final = dossier(persona)
            assert (final["total_coins"], final["evaluated_tickets"], final["reincarnations"]) == (36, 2, 1), final
            run("todo", "state", two, "Done")
            final = dossier(persona)
            assert final["completed_tickets"] == 2 and final["last_review_score"] == 5, final
            screen(returned, "help_rated", "Score: 5/5 · Tickets: 2 · Rating: 18.0 · Total Coins: 36", two)
            print("PASS: native review CLI/API, no self-credit, Done gate, free rename/returns, verified experience, 80x24 help")
            print(f"Terminal captures: {artifacts}")
        finally:
            for target in active:
                run("stop", target, check=False)
                run("wait", target, "--exit", "--timeout", "10000", check=False)
            mcp.stdin.close()
            assert mcp.wait(timeout=10) == 0


if __name__ == "__main__":
    main()
