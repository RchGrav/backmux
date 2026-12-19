"""Read both runs by name after purge removes the process record."""
import sys

from mcp_driver import Client


client = Client("--control")
action = client.action
try:
    target = "editor"
    runs = action("record.runs", target=target)["data"]["runs"]
    assert [r["run"] for r in runs] == [1, 2], runs
    for run, text, absent in [(runs[0], "Editor run", "Second run"), (runs[1], "Second run", "Editor run")]:
        assert run["recording"]["process"] == sys.argv[2]
        elapsed = int(run["duration_ns"]) // 1_000_000
        frame = action("recording.screenshot", target=target, run=run["run"], at_ms=elapsed)["data"]
        assert frame["target"] == sys.argv[2] and text in frame["lines"] and absent not in frame["lines"], frame
        search = action("recording.search.open", target=target, run=run["run"], query=text)["data"]
        assert search["recording"] == run["recording"]
        page = action("recording.search.read", id=search["id"], until="complete", wait_ms=5000)["data"]
        assert page["done"] and page["matches"] == 1, page
        action("recording.search.close", id=search["id"])
finally:
    client.close()
