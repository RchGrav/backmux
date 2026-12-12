"""Draw two scrolling regions inside a terminal with 60 columns and 16 rows."""
import sys


def send(data):
    sys.stdout.write(data)


send("\033[?1049h\033[?1000h\033[2J\033[HLEFT\033[1;31HRIGHT\033[?69h\033[2;11r")
for side, col in [("L", 1), ("R", 31)]:
    send(f"\033[{col};{col + 27}s\033[2;{col}H")
    for number in range(40):
        send(f"\033[{col}G{side}{number:02}")
        if number != 39:
            send("\n")
send("\033[?69l\033[r\033[13;1HDONE")
sys.stdout.flush()
input()
