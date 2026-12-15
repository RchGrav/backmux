"""Read a retained job from the side with no saved machine command."""
import os
from pathlib import Path
import sys

from mcp_driver import Client, cli
from mcp_peer_stream import read_until


host = sys.argv[2]
other = str(Path(os.environ["TEST_ROOT"]) / "there")
cli("run", "--name", "reversejob", "--", "sh", "-c", "echo REVERSE_LOG")
env = dict(os.environ, HOME=other, BACKMUX_ACTOR_HOME=other, BACKMUX_TEST_INVOKING_HOME=other)
client = Client("--control", env=env)
try:
    target = f"reversejob@{host}"
    snapshot = client.action("logs.read", target=target)
    assert snapshot["data"]["stdout"] == "REVERSE_LOG\n", snapshot
    accepted = client.action("logs.read", target=target, follow=True, expect="accepted")
    streams, _, done = read_until(client, accepted["data"]["id"])
    assert done["status"] == "ok" and streams["stdout"] == "REVERSE_LOG\n", (streams, done)
finally:
    client.close()
