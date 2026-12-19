#!/usr/bin/env python3
"""Start a new Boat demo, or pass an existing sandbox ID to reuse it."""

from boat_demo_support import boat_demo


with boat_demo() as demo:
    demo.deploy()
    demo.open_agent()

    print("Ask Claude for its hostname and public IP. Approve the lookup if asked.")
    print("When Claude finishes, click back here. Leave the agent pane open.")
    input("Press Enter to send a short test prompt and disconnect SSH. ")

    demo.send_test_prompt()
    with demo.disconnected():
        input("Give Claude a few seconds. Press Enter to reconnect. ")

    demo.verify()

    print("End jumps to the latest frame. Press ? to rewind and . to advance.")
    print("Press Space to pause and Esc to leave playback.")
    input("Press Enter to open playback here. ")
    demo.play()
