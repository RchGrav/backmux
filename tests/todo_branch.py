"""Check the branch in the rendered prompt, real Git checkout and deployed skills."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

from todo_service import project_setup

root = Path(__file__).resolve().parents[1]
binary = Path(os.environ.get("BACKMUX_TEST_BIN", root / "backmux-test")).resolve()


def cli(*args, ok=True):
    r = subprocess.run([binary, *args], text=True, capture_output=True, timeout=40)
    assert (r.returncode == 0) == ok, (args, r.returncode, r.stdout[:600], r.stderr[:600])
    return r.stdout


def api(name, **args):
    result = json.loads(cli("api", name, json.dumps(args)))
    assert result["status"] == "ok", result
    return result["data"]


def ticket(title):
    return api("todo.create", title=title, note="Preserve the complete request")["issue"]["id"]


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


with tempfile.TemporaryDirectory(prefix="todo-branch-") as home:
    os.environ.update(HOME=home, BACKMUX_ACTOR_HOME=home, XDG_STATE_HOME=home + "/.local/state",
                      XDG_CONFIG_HOME=home + "/.config", BACKMUX_TEST_HELP_READER="person")
    project = Path(home) / "project"
    project.mkdir()
    os.chdir(project)
    project_setup()
    git("branch", "-M", "main")
    cli("todo", "init")
    issue = ticket("Test branch choice")
    assert "origin/main" in api("todo.preview", id=issue)["prompt"]
    git("switch", "-qc", "dev")
    manifest = Path(".backmux/project.toml")
    manifest.parent.mkdir(exist_ok=True)
    manifest.write_text('id = "branch-demo"\nintegration_branch = "dev"\n')
    git("add", str(manifest))
    git("-c", "user.name=Test", "-c", "user.email=test@example.org",
        "commit", "-qm", "Development branch")
    tip = git("rev-parse", "HEAD")
    git("switch", "-q", "main")
    # The project setting must select dev even when the clone defaults to main.
    manifest.parent.mkdir(exist_ok=True)
    manifest.write_text('id = "branch-demo"\nintegration_branch = "dev"\n')
    for args in ({}, {"attempt": 2}, {"workflow": "builtin"}):
        prompt = api("todo.preview", id=issue, **args)["prompt"]
        assert "origin/dev" in prompt and "origin/main" not in prompt, prompt
    checkout = Path(api("todo.deploy", id=issue)["workspace"])
    assert git("-C", checkout, "branch", "--show-current") == "dev"
    assert git("-C", checkout, "rev-parse", "HEAD") == tip
    for root in [".agents/skills", ".claude/skills"]:
        def skill(key):
            return (checkout / root / f"backmux-{key}" / "SKILL.md").read_text()
        for key in ["pull", "push", "land"]:
            assert "origin/dev" in skill(key) and "origin/main" not in skill(key)
        assert "gh pr create --base dev" in skill("push")
        assert "origin/main" in skill("release")
        helper = (checkout / root / "backmux-land/land_watch.py").read_text()
        assert "against dev and push" in helper and "against main and push" not in helper
    for branch in ["-x", "dev; echo unsafe", "bad..branch", "test/.hidden", ""]:
        manifest.write_text(f'id = "branch-demo"\nintegration_branch = "{branch}"\n')
        cli("todo", "preview", str(issue), ok=False)
        cli("todo", "skills", ok=False)
    print("Todo project checkout, branch prompts, PR base and release checks passed")
