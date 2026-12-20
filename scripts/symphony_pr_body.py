"""Port of OpenAI Symphony's mix pr_body.check (Apache-2.0)."""
import argparse
from pathlib import Path
import re
import sys


def section(doc, heading, headings):
    _, found, rest = doc.partition(heading)
    if not found:
        return None
    if not rest.startswith("\n\n"):
        return ""
    content = rest[2:]
    ends = [content.index("\n" + other) for other in headings
            if other != heading and "\n" + other in content]
    return content[:min(ends, default=len(content))]


def lint(template, body):
    headings = re.findall(r"^#{4,6}\s+.+$", template, re.M)
    if not headings:
        yield "No markdown headings found in the pull request template."
        return
    positions = [body.index(h) for h in headings if h in body]
    if positions != sorted(positions):
        yield "Required headings are out of order."
    if "<!--" in body:
        yield "PR description still contains template placeholder comments."
    for h in headings:
        actual = section(body, h, headings)
        expected = section(template, h, headings)
        if actual is None:
            yield f"Missing required heading: {h}"
        elif not actual.strip():
            yield f"Section cannot be empty: {h}"
        else:
            if re.search(r"^- ", expected, re.M) and not re.search(r"^- ", actual, re.M):
                yield f"Section must include at least one bullet item: {h}"
            if (re.search(r"^- \[ \] ", expected, re.M)
                    and not re.search(r"^- \[[ xX]\] ", actual, re.M)):
                yield f"Section must include at least one checkbox item: {h}"


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--file", required=True, type=Path)
    args = parser.parse_args()
    candidates = [Path(".github/pull_request_template.md"), Path("../.github/pull_request_template.md"),
                  Path(__file__).with_name("pull_request_template.md")]
    template = next(p for p in candidates if p.is_file())
    errors = list(lint(template.read_text(), args.file.read_text()))
    for error in errors:
        print("ERROR:", error, file=sys.stderr)
    if errors:
        sys.exit(f"PR body format invalid. Read {template} and follow it precisely.")
    print("PR body format OK")
