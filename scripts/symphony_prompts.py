#!/usr/bin/env python3
"""Regenerate the Backmux workflow from the vendored OpenAI Symphony prompts.

Read only Markdown. Never run upstream hooks, scripts or git commands.
Each edit names a unique boundary so a changed upstream anchor fails loudly.
"""
import argparse
import difflib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "third_party/symphony"
TARGET = ROOT / "WORKFLOW.md"


def cut(text, start, end=None):
    if text.count(start) != 1:
        raise ValueError(f"Expected exactly one {start!r}. Review the upstream change.")
    part = text[text.index(start):]
    if end is None:
        return part
    if part.count(end) != 1:
        raise ValueError(f"Expected exactly one {end!r} after {start!r}.")
    return part[:part.index(end)]


def generate():
    original = (SOURCE / "elixir/WORKFLOW.md").read_text()
    skills = {p.parent.name: p.read_text() for p in (SOURCE / ".codex/skills").glob("*/SKILL.md")}
    if set(skills) != {"commit", "debug", "land", "linear", "pull", "push", "release"}:
        raise ValueError("The upstream skill set changed. Review the mapping.")
    # Keep the upstream prompt body intact apart from literal adapter names.
    # The host creates a linked Git worktree in place of Symphony's Elixir
    # checkout hooks. The ACP harness owns the model and sandbox settings.
    header, body = original[4:].split("\n---\n", 1)
    header = header.replace(cut(header, "  kind: linear", "  required_labels:"), "  kind: backmux\n")
    header = header.replace(cut(header, "workspace:", "\nagent:"), "")
    header = header.replace(cut(header, "codex:"), "acp:\n  harness: codex-acp")
    for old, new in [
        ("a Linear ticket", "a Backmux ticket"),
        ("Linear", "Backmux"),
        ("injected `linear_graphql` tool", "`backmux api` CLI"),
        ("`linear_graphql` tool", "`backmux api`"),
        ("update_issue(..., state: ", "backmux todo state {{ issue.id }} "),
        ('"In Progress")`', '"In Progress"`'),
        ("the update script", "`backmux api todo.update`"),
        (".codex/skills/land/", ".agents/skills/backmux-land/"),
        ("`linear`", "`backmux-todo`"),
        *[(f"`{key}`", f"`backmux-{key}`") for key in ("commit", "pull", "push", "land")],
    ]:
        if old not in body:
            raise ValueError(f"Missing upstream binding {old!r}")
        body = body.replace(old, new)
    return "---\n# OpenAI Symphony, Apache-2.0. See third_party/symphony/NOTICE.\n" + header + "\n---\n" + body


def continuation():
    from textwrap import dedent
    runner = (SOURCE / "elixir/lib/symphony_elixir/agent_runner.ex").read_text()
    prompt = dedent(cut(runner, "    Continuation guidance:", '    """'))
    return prompt.replace("Codex turn", "ACP turn").replace(
        "#{turn_number}", "{turn_number}").replace("#{max_turns}", "{max_turns}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="Show drift without writing")
    args = parser.parse_args()
    drift = False
    for target, result in [(TARGET, generate()), (ROOT / "scripts/symphony_continuation.txt", continuation())]:
        if args.check:
            old = target.read_text()
            if result != old:
                drift = True
                print("".join(difflib.unified_diff(old.splitlines(True), result.splitlines(True))))
        else:
            target.write_text(result)
    raise SystemExit(int(drift))
