#!/usr/bin/env python3
"""Native API regressions for reopened credit and invalidated acceptance."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(os.environ.get("BACKMUX_TEST_BIN", ROOT / "backmux-test")).resolve()


def exercise(case):
    with tempfile.TemporaryDirectory(prefix="bm-honor-review-edge-") as raw:
        home = Path(raw).resolve()
        project = home / "project"
        project.mkdir()
        env = dict(PATH=os.environ["PATH"], HOME=str(home),
                   BACKMUX_ACTOR_HOME=str(home), XDG_STATE_HOME=str(home / "state"),
                   XDG_CONFIG_HOME=str(home / "config"),
                   BACKMUX_TEST_SYSTEM_STATE_DIR=str(home / "system"),
                   BACKMUX_TEST_HELP_READER="person")
        subprocess.run(["git", "init", "-q", "-b", "dev"], cwd=project,
                       env=env, check=True, capture_output=True)

        def api(action, /, check=True, **args):
            proc = subprocess.run([str(BIN), "api", action, json.dumps(args)],
                                  cwd=project, env=env, capture_output=True,
                                  text=True, timeout=30)
            reply = json.loads(proc.stdout)
            if check:
                assert proc.returncode == 0 and reply["status"] == "ok", (action, reply)
                return reply["data"]
            assert proc.returncode != 0 or reply["status"] != "ok", (action, reply)
            return reply

        persona = api("persona.reincarnate", name="bright_muse", run_id="review-fixture")["persona"]["persona_id"]
        issue = api("todo.create", title="Honor review edge " + case, state="In Progress")["issue"]["id"]
        api("todo.update", id=issue, action="assign", note=persona)

        def review(score, revision, **extra):
            return api("todo.review", id=issue, review_score=score,
                       submission_rev=revision,
                       note="Verified the exact native API submission and recorded concrete regression evidence",
                       **extra)["review"]

        def account():
            return api("persona.dossier", target=persona)["persona"]

        first = review(4, "submission-a")
        initial = account()
        assert (initial["total_coins"], initial["evaluated_tickets"]) == (10, 1), initial
        if case == "reopen":
            api("todo.update", id=issue, action="state", state="Done")
            api("todo.update", id=issue, action="reopen")
            second = review(4, "submission-b")
            assert first["origin_ticket_id"] == second["origin_ticket_id"], (first, second)
            assert first["attempt_epoch"] != second["attempt_epoch"], (first, second)
            current = account()
            assert (current["total_coins"], current["evaluated_tickets"],
                    current["completed_tickets"]) == (10, 1, 1), current
            api("todo.update", id=issue, action="state", state="Done")
            assert account()["completed_tickets"] == 1
            assert account()["last_review_score"] == 4
        else:
            if case == "repeated-failure":
                review(2, "submission-a")
                review(1, "submission-a", invalidates_review_uid=first["review_uid"])
                repeated = account()
                assert (repeated["total_coins"], repeated["evaluated_tickets"]) == (8, 1), repeated
                assert repeated["mark_counts"][:3] == [0, 0, 1], repeated
            elif case == "invalidation":
                review(2, "submission-a", invalidates_review_uid=first["review_uid"])
            else:
                review(2, "submission-b")
            denied = api("todo.update", check=False, id=issue, action="state", state="Done")
            assert "passing_review_required" in json.dumps(denied), denied
            assert account()["completed_tickets"] == 0
            # A new reviewed repair can authorize acceptance without another award.
            repaired_score = 3 if case == "repeated-failure" else 4
            review(repaired_score, "submission-b")
            api("todo.update", id=issue, action="state", state="Done")
            repaired = account()
            assert (repaired["total_coins"], repaired["evaluated_tickets"],
                    repaired["completed_tickets"]) == (8, 1, 1), repaired
            assert repaired["last_review_score"] == repaired_score, repaired
        print("PASS:", case)


def main():
    failures = []
    for case in ("reopen", "invalidation", "stale-revision", "repeated-failure"):
        try:
            exercise(case)
        except AssertionError as error:
            failures.append((case, str(error)))
    assert not failures, failures


if __name__ == "__main__":
    main()
