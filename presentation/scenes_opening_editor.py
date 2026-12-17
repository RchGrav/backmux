#!/usr/bin/env python3
"""Scene 1 (Opening) generator for the Backmux presentation.

Runs inside a real Backmux terminal (80x26) so the Format 6 recorder captures
the exact ANSI sweep animation, verified use-case bullets, and timing.
Every printed line is strictly <= 78 columns inside the 80-column grid.
"""
import sys
import time

ESC = "\033["
RESET = f"{ESC}0m"
BOLD = f"{ESC}1m"
DIM = f"{ESC}2m"
CYAN = f"{ESC}38;5;51m"
MINT = f"{ESC}38;5;48m"
GOLD = f"{ESC}38;5;221m"
WHITE = f"{ESC}38;5;255m"
SLATE = f"{ESC}38;5;245m"
BRIGHT = f"{ESC}38;5;159m"

BANNER = [
    "██████╗  █████╗  ██████╗██╗  ██╗███╗   ███╗██╗   ██╗██╗  ██╗",
    "██╔══██╗██╔══██╗██╔════╝██║ ██╔╝████╗ ████║██║   ██║╚██╗██╔╝",
    "██████╔╝███████║██║     █████╔╝ ██╔████╔██║██║   ██║ ╚███╔╝ ",
    "██╔══██╗██╔══██║██║     ██╔═██╗ ██║╚██╔╝██║██║   ██║ ██╔██╗ ",
    "██████╔╝██║  ██║╚██████╗██║  ██╗██║ ╚═╝ ██║╚██████╔╝██╔╝ ██╗",
    "╚═════╝ ╚═╝  ╚═╝ ╚═════╝╚═╝  ╚═╝╚═╝     ╚═╝ ╚═════╝ ╚═╝  ╚═╝",
]

PALETTE = [
    f"{ESC}38;5;39m",
    f"{ESC}38;5;45m",
    f"{ESC}38;5;51m",
    f"{ESC}38;5;50m",
    f"{ESC}38;5;49m",
    f"{ESC}38;5;48m",
]

# Col 4 + "▸ " (2) + label (13) + " " (1) = 19 cols used -> detail <= 58 cols (max col 77).
BULLETS = [
    ("Write & run", "Edit in split panes; run durable managed processes"),
    ("Editor pages", "Live-validated Record Manager forms for records"),
    ("Agents & MCP", "Durable ACP brokers, MCP actions, and messaging"),
    ("Scripting", "Drive terminals via CLI or JSON-RPC (step & wait)"),
    ("Remote peers", "Register named transports, probe, and run jobs"),
    ("Recording", "Format 6 capture, search, and offline HTML export"),
]

COLS = 80


def move(row: int, col: int) -> str:
    return f"{ESC}{row};{col}H"


def assert_fits_80_cols() -> None:
    banner_w = max(len(line) for line in BANNER)
    banner_col = (COLS - banner_w) // 2 + 1
    assert banner_col >= 1 and banner_col + banner_w - 1 <= COLS
    for label, detail in BULLETS:
        # 1-based col 4 + 2 ("▸ ") + 13 (label) + 1 (" ") + len(detail) - 1
        end_col = 4 + 2 + 13 + 1 + len(detail) - 1
        assert end_col <= COLS, f"Bullet overflows {COLS} cols ({end_col}): {label}: {detail}"


def run_opening() -> None:
    assert_fits_80_cols()
    out = sys.stdout
    out.write(f"{ESC}?25l{ESC}2J{ESC}H")
    out.flush()
    time.sleep(0.25)

    width = max(len(line) for line in BANNER)
    start_col = (COLS - width) // 2 + 1

    # Horizontal phosphor-sweep reveal across the centered Backmux wordmark.
    for col_limit in range(5, width + 5, 5):
        buf = []
        for idx, line in enumerate(BANNER):
            seg = line[:col_limit]
            lead = seg[:-5]
            tip = seg[-5:]
            buf.append(
                f"{move(2 + idx, start_col)}{BOLD}{PALETTE[idx]}{lead}{BRIGHT}{tip}{RESET}"
            )
        out.write("".join(buf))
        out.flush()
        time.sleep(0.07)

    # Settle banner into its steady gradient palette.
    buf = [
        f"{move(2 + idx, start_col)}{BOLD}{PALETTE[idx]}{line}{RESET}"
        for idx, line in enumerate(BANNER)
    ]
    out.write("".join(buf))
    out.flush()
    time.sleep(0.2)

    # Centered subtitle and divider rule strictly within 80 columns.
    subtitle = "Terminal platform for writing, running, and orchestrating programs"
    sub_col = (COLS - len(subtitle)) // 2 + 1
    out.write(f"{move(9, sub_col)}{BOLD}{WHITE}{subtitle}{RESET}")
    out.write(f"{move(10, 4)}{SLATE}{'─' * 72}{RESET}")
    out.flush()
    time.sleep(0.35)

    # Six concise verified use-case bullets (rows 12, 14, 16, 18, 20, 22).
    for idx, (label, detail) in enumerate(BULLETS):
        row = 12 + idx * 2
        out.write(
            f"{move(row, 4)}{BOLD}{MINT}▸{RESET} "
            f"{BOLD}{GOLD}{label:<13}{RESET} {WHITE}{detail}{RESET}"
        )
        out.flush()
        time.sleep(0.38)

    footer = "backmux v0.6.7 · Real recordings · Format 6 offline presentation"
    foot_col = (COLS - len(footer)) // 2 + 1
    out.write(f"{move(25, foot_col)}{DIM}{CYAN}{footer}{RESET}")
    out.flush()
    time.sleep(1.4)
    out.write(f"{ESC}?25h")
    out.flush()


if __name__ == "__main__":
    mode = sys.argv[1] if len(sys.argv) > 1 else "opening"
    if mode == "opening":
        run_opening()
    else:
        print(f"Unknown mode: {mode}", file=sys.stderr)
        sys.exit(2)
