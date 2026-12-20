"""Reverse only the Backmux bindings and compare the full Symphony prompts."""
from pathlib import Path
import subprocess
from textwrap import dedent

root = Path(__file__).resolve().parents[1]
source = root / "third_party/symphony/elixir"


def check():
    original = (source / "WORKFLOW.md").read_text()
    actual = (root / "WORKFLOW.md").read_text()
    header, prompt = actual[4:].split("\n---\n", 1)
    reference, body = original[4:].split("\n---\n", 1)
    assert "  root: ~/code/symphony-workspaces" in header
    for literal in ("gpt-5.5", "xhigh", "approval_policy: never", "workspace-write"):
        assert literal in reference and literal in header
    cleanup = dedent(header.split("  before_remove: |\n")[1].split("\nagent:")[0])
    stub = """
git() { echo feature/test; }
gh() {
    case "$1 $2" in
        "auth status") return 0 ;;
        "pr list") printf '13\\n24\\n' ;;
        "pr close") echo "$3 $5" ;;
        *) exit 3 ;;
    esac
}
"""
    closed = subprocess.check_output(["sh", "-c", stub + cleanup], text=True)
    assert closed.splitlines() == [
        f"{pr} Closing because the tracker issue for branch feature/test entered a terminal state without merge."
        for pr in [13, 24]]
    for start, end in [("  required_labels:", "workspace:"), ("agent:", "codex:")]:
        section = reference[reference.index(start):reference.index(end)]
        assert section in header, section
    binding = "origin/{{ integration_branch }}"
    assert prompt.count(binding) == body.count("origin/main") > 0
    prompt = prompt.replace(binding, "origin/main")
    for key in ["commit", "land", "push", "pull"]:
        prompt = prompt.replace(f"`backmux-{key}`", f"`{key}`")
    prompt = (prompt.replace("`backmux-todo`", "`linear`")
              .replace(".agents/skills/backmux-land/", ".codex/skills/land/")
              .replace('backmux todo state {{ issue.id }} "In Progress"', 'update_issue(..., state: "In Progress")')
              .replace("`backmux api todo.update`", "the update script")
              .replace("`backmux api` CLI", "injected `linear_graphql` tool")
              .replace("`backmux api`", "`linear_graphql` tool")
              .replace("Backmux", "Linear"))
    assert prompt == body, "Symphony workflow text changed beyond tracker and skill references"
    runner = (source / "lib/symphony_elixir/agent_runner.ex").read_text()
    continuation = runner[runner.index("    Continuation guidance:"):].split('    """')[0]
    actual = (root / "scripts/symphony_continuation.txt").read_text()
    assert (actual.replace("ACP turn", "Codex turn").replace("{turn_number}", "#{turn_number}")
            .replace("{max_turns}", "#{max_turns}")) == dedent(continuation)


if __name__ == "__main__":
    check()
