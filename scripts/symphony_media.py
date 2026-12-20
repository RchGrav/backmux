"""Transfer a local clip to the ticket's private project store."""
import argparse
import base64
import json
import mimetypes
from pathlib import Path
import subprocess


def upload(issue, path):
    def send(**values):
        args = json.dumps(dict(id=issue, **values))
        result = subprocess.check_output(["backmux", "api", "todo.upload", args], text=True)
        return json.loads(result)["data"]

    with path.open("rb") as clip:
        media = mimetypes.guess_type(path)[0] or "application/octet-stream"
        state = send(name=path.name, media_type=media, size=path.stat().st_size)
        while chunk := clip.read(24 * 1024):
            state = send(asset=state["asset"], offset=state["offset"],
                         content=base64.b64encode(chunk).decode("ascii"))
    if not state["complete"]:
        raise ValueError("The file changed during upload.")
    return state["assetUrl"]


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("id", type=int)
    parser.add_argument("path", type=Path)
    options = parser.parse_args()
    print(upload(options.id, options.path))
