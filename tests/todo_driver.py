"""Exercise the tracker through a real child process inside the ACP checkout."""
import json
from pathlib import Path
import subprocess
import sys


def advance(binary, prompt):
    issue = int(Path.cwd().name.removeprefix("BM-"))

    def call(name, **args):
        result = subprocess.run([binary, "api", "todo." + name, json.dumps(dict(id=issue, **args))],
                                capture_output=True, text=True, timeout=5)
        assert result.returncode == 0, (result.stdout, result.stderr)
        return json.loads(result.stdout)["data"]

    def move(state):
        call("update", action="state", state=state)

    data = call("show")
    state = data["issue"]["state"]
    exercise_git = "--fixture-change" in sys.argv and data["issue"]["title"] == "Resize loses edits"
    if exercise_git:
        from todo_intake import fixture_change, prepare_branch

    live = [c for c in data["comments"] if c["workpad"] and not c["resolved"]]
    if prompt.startswith("resume-test"):
        if state == "Todo":
            move("In Progress")
            return "Resuming later."
        if not Path("progress").exists():
            Path("progress").touch()
            return "Additional work."
        move("Human Review")
        return "Finished."
    if state == "Merging":
        assert data["attachments"] and len(live) == 1
        if exercise_git:
            fixture_change(state)
        move("Done")
        return "Simulated landing."
    if state in ("Todo", "Rework"):
        if state == "Todo":
            move("In Progress")
        else:
            call("update", action="remove-comment", comment_id=live[0]["id"])
        if exercise_git:
            prepare_branch(state)
        key = call("update", action="comment", note="## Codex Workpad\nPlan")["comment_id"]
        if exercise_git:
            fixture_change(state)
        call("update", action="edit-comment", comment_id=key, note="## Codex Workpad\nValidated")
        if state == "Todo" and "unattended orchestration" in prompt:
            return "Plan recorded."
    else:
        assert state == "In Progress" and len(live) == 1
        assert "continuation turn #2" in prompt
    number = 2 if exercise_git and state == "Rework" else 1
    call("update", action="attach", url=f"https://github.com/example/repo/pull/{number}", note="Fixture")
    move("Human Review")
    return "Submitted for review."
