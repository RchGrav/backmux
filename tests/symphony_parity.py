"""Reverse only the Backmux bindings and compare the full Symphony prompts."""
from pathlib import Path
from textwrap import dedent

root = Path(__file__).resolve().parents[1]
source = root / "third_party/symphony/elixir"


def check():
    original = (source / "WORKFLOW.md").read_text()
    actual = (root / "WORKFLOW.md").read_text()
    header, prompt = actual[4:].split("\n---\n", 1)
    reference, body = original[4:].split("\n---\n", 1)
    for start, end in [("  required_labels:", "workspace:"), ("agent:", "codex:")]:
        section = reference[reference.index(start):reference.index(end)]
        assert section in header, section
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
