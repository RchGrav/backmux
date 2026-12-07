"""Terminal workloads for scripts/recorder_battery.py.

Each workload writes to its terminal the way one kind of program does: a
spinner, progress bars, an animation, an editor, a build log, a coding
agent, a dashboard, a pager, a person typing at a shell, an idle prompt,
or as much output as the terminal takes. The battery runs each workload
under each Backmux build and compares the recordings.

    recorder_workloads.py NAME --seconds S --sync DIR [--seed N]

The workload waits for DIR/go before it writes. At a checkpoint it stops
writing, creates DIR/cp-K, and waits for DIR/ack-K: the battery reads the
live screen in between. The workload then holds the screen still for HOLD
seconds, so the recording can be read at a moment when the screen is
known. At the end it writes its own processor time to DIR/cpu, so the
battery can take it out of the terminal's total. Text comes from a seeded
random generator, so every build gets the same output.

Most workloads show a counter that changes with each frame or step (the
battery's WITNESS lists them) and write every value they show to
DIR/witness, one a line. The battery counts how many of those values each
recording can show. A counter's field is erased before its value is
written, so a value written partway is a prefix of the new value, which
is always an earlier value of the counter.
"""
import argparse
import os
import random
import resource
import sys
import time

CHECK_EVERY = 6.0  # seconds between checkpoints; a keyframe comes every 15 s
HOLD = 0.25
ESC = "\x1b"
WORDS = ("the recorder screen move beat chunk keyframe terminal pane write scroll cell "
         "program output buffer index frame cursor line text update session agent "
         "build module test result value change order time file").split()
SPIN = "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏"


class Term:
    def __init__(self, args):
        self.out = sys.stdout.buffer
        self.rng = random.Random(args.seed)
        self.sync = args.sync
        self.cols, self.rows = os.get_terminal_size()
        while not os.path.exists(os.path.join(self.sync, "go")):
            time.sleep(0.01)
        self.start = time.monotonic()
        self.end = self.start + args.seconds
        self.next_check = self.start + CHECK_EVERY
        self.k = 0
        self.last_tick = self.start
        self.shown = []

    def saw(self, value):
        """Notes a value of the workload's counter as it goes on screen."""
        self.shown.append(str(value))

    def write(self, text):
        self.out.write(text.encode())

    def show(self, text=""):
        self.write(text)
        self.out.flush()

    def running(self):
        """True until the workload's time is up; checkpoints on the way."""
        if time.monotonic() >= self.next_check:
            self.checkpoint()
        return time.monotonic() < self.end

    def tick(self, period):
        """Sleeps until the next frame. A frame late by more than a period
        (after a checkpoint) starts the schedule again from now."""
        self.last_tick += period
        now = time.monotonic()
        if self.last_tick < now - period:
            self.last_tick = now
        time.sleep(max(0.0, self.last_tick - now))

    def checkpoint(self):
        self.out.flush()
        self.k += 1
        paused = time.monotonic()
        path = os.path.join(self.sync, "cp-%d" % self.k)
        open(path, "w").close()
        ack = os.path.join(self.sync, "ack-%d" % self.k)
        give_up = time.monotonic() + 10
        while not os.path.exists(ack) and time.monotonic() < give_up:
            time.sleep(0.005)
        time.sleep(HOLD)
        paused = time.monotonic() - paused
        self.end += paused  # the workload runs its full time between pauses
        self.next_check = time.monotonic() + CHECK_EVERY

    def finish(self):
        self.checkpoint()
        r, c = resource.getrusage(resource.RUSAGE_SELF), resource.getrusage(resource.RUSAGE_CHILDREN)
        with open(os.path.join(self.sync, "witness"), "w") as f:
            f.write("".join(v + "\n" for v in self.shown))
        with open(os.path.join(self.sync, "cpu"), "w") as f:
            f.write(repr(r.ru_utime + r.ru_stime + c.ru_utime + c.ru_stime))

    def words(self, n):
        return " ".join(self.rng.choice(WORDS) for _ in range(n))

    def at(self, row, col):
        return "%s[%d;%dH" % (ESC, row, col)


def spinner(t):
    """A build tool: a status line redrawn 12.5 times a second, and a log
    line above it every one to three seconds."""
    t.show("$ make -j8\n")
    n, next_log = 0, time.monotonic() + 1
    while t.running():
        if time.monotonic() >= next_log:
            t.write("\r%s[2K  CC src/%s/%s.c\n" % (ESC, t.rng.choice(WORDS), t.rng.choice(WORDS)))
            next_log = time.monotonic() + t.rng.uniform(1, 3)
        n += 1
        t.show("\r%s[2K%s[36m%s%s[0m Building step %d  %.1fs" % (
            ESC, ESC, SPIN[n % len(SPIN)], ESC, n, time.monotonic() - t.start))
        t.saw(n)
        t.tick(0.08)
    t.show("\n")


def progress(t):
    """Downloads: three progress bars redrawn in place 20 times a second;
    a finished bar stays, and a new one starts below it."""
    bars = [[t.rng.choice(WORDS), 0.0, t.rng.uniform(0.004, 0.02)] for _ in range(3)]
    t.show("\n" * 3)
    while t.running():
        t.write("%s[3A" % ESC)
        for i, bar in enumerate(bars):
            bar[1] = min(1.0, bar[1] + bar[2])
            width = 40
            full = int(bar[1] * width)
            t.write("\r%s[2K%-10s %s[32m%s%s[0m%s %3d%% %.1fMB/s\n" % (
                ESC, bar[0], ESC, "█" * full, ESC, "·" * (width - full), bar[1] * 100, bar[2] * 500))
            if bar[1] >= 1.0:
                bars[i] = [t.rng.choice(WORDS), 0.0, t.rng.uniform(0.004, 0.02)]
        if any(b[1] == 0.0 for b in bars):
            t.write("\n")  # the finished bar scrolls up and stays
        t.show()
        t.tick(0.05)


def animation(t, fps=30):
    """A full-screen animation at 30 frames a second: six bouncing blocks
    and a moving wave on the bottom line, under a frame counter."""
    t.show("%s[?1049h%s[?25l%s[2J" % (ESC, ESC, ESC))
    balls = [[t.rng.uniform(1, t.rows - 3), t.rng.uniform(1, t.cols - 5), t.rng.uniform(-0.6, 0.6),
              t.rng.uniform(-1.5, 1.5), 31 + i] for i in range(6)]
    frame = 0
    while t.running():
        for b in balls:
            t.write(t.at(int(b[0]) + 1, int(b[1]) + 1) + "    ")
            b[0] += b[2]
            b[1] += b[3]
            if not 0 <= b[0] < t.rows - 2:
                b[2] = -b[2]
                b[0] += 2 * b[2]
            if not 0 <= b[1] < t.cols - 4:
                b[3] = -b[3]
                b[1] += 2 * b[3]
            t.write(t.at(int(b[0]) + 1, int(b[1]) + 1) + "%s[%dm████%s[0m" % (ESC, b[4], ESC))
        frame += 1
        wave = "".join("▁▂▃▄▅▆▇█"[(i + frame) % 8] for i in range(t.cols - 20))
        t.show(t.at(t.rows, 1) + "%s[2Kframe %d  %s" % (ESC, frame, wave))
        t.saw(frame)
        t.tick(1 / fps)
    t.show("%s[?25h%s[?1049l" % (ESC, ESC))


def animation_60(t):
    """The same animation at 60 frames a second."""
    animation(t, fps=60)


def counter(t):
    """A file scan in a full-screen tool: the count and the current file
    change about 500 times a second, a bar below them every 100 files."""
    t.show("%s[?1049h%s[2J%s[?25l" % (ESC, ESC, ESC))
    n = 0
    while t.running():
        n += 1
        t.write(t.at(2, 3) + "%s[2Kscanned %d files  src/%s/%s.c" % (ESC, n, t.rng.choice(WORDS), t.rng.choice(WORDS)))
        if n % 100 == 0:
            t.write(t.at(4, 3) + "%s[34m%s%s[0m" % (ESC, "█" * (n // 100 % (t.cols - 6)), ESC))
        t.show()
        t.saw(n)
        t.tick(0.002)
    t.show("%s[?25h%s[?1049l" % (ESC, ESC))


def plasma(t):
    """The worst case: every cell's colour changes, 20 frames a second."""
    t.show("%s[?1049h%s[?25l" % (ESC, ESC))
    frame = 0
    while t.running():
        rows = []
        for r in range(t.rows):
            rows.append(t.at(r + 1, 1) + "".join(
                "%s[48;5;%dm " % (ESC, 16 + (r * 3 + c + frame * 2) % 216) for c in range(t.cols)))
        t.show("".join(rows) + ESC + "[0m")
        frame += 1
        t.tick(0.05)
    t.show("%s[?25h%s[?1049l" % (ESC, ESC))


def editor(t):
    """A person in a full-screen editor: typing about ten keys a second,
    moving the cursor, opening and deleting lines, scrolling the file in
    a scroll region, and the status line after every key."""
    t.show("%s[?1049h%s[2J" % (ESC, ESC))
    height = t.rows - 1
    lines = ["    %s(%s);" % (t.rng.choice(WORDS), t.words(3)) for _ in range(400)]
    top, row, col, mode, keys = 0, 0, 4, "NORMAL", 0

    def draw(i):
        n = top + i
        text = lines[n] if n < len(lines) else "~"
        t.write(t.at(i + 1, 1) + "%s[33m%4d%s[0m %s%s[K" % (ESC, n + 1, ESC, text[:t.cols - 6], ESC))

    def redraw():
        for i in range(height):
            draw(i)

    def status():
        t.write(t.at(t.rows, 1) + "%s[2K%s[7m -- %s --  %d,%d  %d keys %s[0m" % (
            ESC, ESC, mode, top + row + 1, col + 1, keys, ESC))
        t.show(t.at(row + 1, min(col, t.cols - 1) + 6))
        t.saw(keys)

    t.write("%s[1;%dr" % (ESC, height))
    redraw()
    status()
    while t.running():
        roll = t.rng.random()
        n = top + row
        keys += 1
        if roll < 0.55:  # type a character
            mode = "INSERT"
            ch = t.rng.choice("abcdefghijklmnopqrstuvwxyz _();")
            lines[n] = lines[n][:col] + ch + lines[n][col:]
            col += 1
            draw(row)
        elif roll < 0.62:  # Enter: open a line below
            lines.insert(n + 1, "    ")
            if row + 1 < height:
                t.write(t.at(row + 2, 1) + "%s[L" % ESC)
                row += 1
            else:
                t.write(t.at(height, 1) + "\n")
                top += 1
            col = 4
            draw(row)
        elif roll < 0.66 and len(lines) > height:  # dd: delete the line
            del lines[n]
            t.write(t.at(row + 1, 1) + "%s[M" % ESC)
            draw(height - 1)
        elif roll < 0.86:  # j or k: move, scrolling at an edge
            mode = "NORMAL"
            if t.rng.random() < 0.7 and n + 1 < len(lines):
                if row + 1 < height:
                    row += 1
                else:
                    top += 1
                    t.write(t.at(height, 1) + "\n")
                    draw(height - 1)
            elif n > 0:
                if row > 0:
                    row -= 1
                else:
                    top -= 1
                    t.write(t.at(1, 1) + ESC + "M")
                    draw(0)
            col = min(col, len(lines[top + row]))
        elif roll < 0.88:  # Ctrl-F: a page down, redrawn whole
            top = min(top + height, max(0, len(lines) - height))
            redraw()
        else:  # w or b: move along the line
            col = max(0, min(len(lines[n]), col + t.rng.choice((-5, -1, 1, 5))))
        status()
        t.tick(t.rng.uniform(0.06, 0.16))
    t.show("%s[r%s[?1049l" % (ESC, ESC))


def build_log(t):
    """A build log: bursts of 50 to 1500 lines as fast as the terminal
    takes them, some long enough to wrap, with quiet between bursts."""
    n = 0
    while t.running():
        burst = []
        for _ in range(t.rng.randint(50, 1500)):
            n += 1
            colour = t.rng.choice(("32", "32", "32", "33", "36"))
            words = t.words(t.rng.choice((4, 6, 9, 30)))
            burst.append("%s[%sm[%5d]%s[0m %s\n" % (ESC, colour, n, ESC, words))
        text = "".join(burst)
        for i in range(0, len(text), 4096):
            t.write(text[i:i + 4096])
            t.show()
        time.sleep(t.rng.uniform(0.3, 2.5))


def agent(t):
    """A coding agent's interface: text streams in at about 40 words a
    second above a live region (a spinner line, a bordered input box and a
    footer) that is erased and drawn again 10 times a second."""
    live, partial, tokens, n = 0, "", 0, 0
    width = t.cols - 2
    words_due = 0.0
    while t.running():
        words_due += 4 * t.rng.uniform(0.5, 1.5)
        done = []
        while words_due >= 1:
            words_due -= 1
            tokens += 1
            word = t.rng.choice(WORDS)
            if len(partial) + len(word) + 1 > width - 2 or t.rng.random() < 0.02:
                done.append(partial)
                partial = ""
            partial += ("  " if not partial else " ") + word
        frame = []
        if live:
            frame.append("%s[%dA\r%s[J" % (ESC, live, ESC))
        frame += [line + "\n" for line in done]
        box = "─" * (width - 2)
        region = [partial,
                  "%s[35m%s%s[0m Working… (%ds · ↓ %d tokens · esc to interrupt)" % (
                      ESC, SPIN[n % len(SPIN)], ESC, time.monotonic() - t.start, tokens),
                  "╭%s╮" % box, "│ > %s│" % (" " * (width - 5)), "╰%s╯" % box,
                  "%s[2m  ? for shortcuts%s[0m" % (ESC, ESC)]
        frame.append("\n".join(region))
        live = len(region) - 1
        t.show("".join(frame))
        t.saw(tokens)
        n += 1
        t.tick(0.1)
    t.show("\n")


def dashboard(t):
    """A system monitor: a clock, eight meters and 30 table rows; once a
    second it writes the lines that changed, as curses does."""
    t.show("%s[?1049h%s[2J%s[?25l" % (ESC, ESC, ESC))
    shown, refresh = {}, 0
    procs = [[t.rng.randint(100, 99999), t.rng.choice(WORDS), 0.0] for _ in range(60)]
    while t.running():
        refresh += 1
        lines = {1: "%s[1mmonitor%s[0m  up %ds  refresh %d " % (ESC, ESC, time.monotonic() - t.start, refresh)}
        for i in range(8):
            load = t.rng.random()
            lines[2 + i] = "cpu%d [%s[32m%-30s%s[0m] %5.1f%%" % (i, ESC, "|" * int(load * 30), ESC, load * 100)
        for p in procs:
            p[2] = max(0.0, p[2] * 0.7 + t.rng.random() * t.rng.choice((0, 0, 1, 10)))
        procs.sort(key=lambda p: -p[2])
        lines[11] = "%s[7m  PID COMMAND          CPU%%%s[0m" % (ESC, ESC)
        for i, p in enumerate(procs[:30]):
            lines[12 + i] = "%5d %-16s %5.1f" % (p[0], p[1], p[2])
        for row, text in lines.items():
            if row <= t.rows and shown.get(row) != text:
                t.write(t.at(row, 1) + ESC + "[2K" + text)
                shown[row] = text
        t.show()
        t.saw(refresh)
        t.tick(1.0)
    t.show("%s[?25h%s[?1049l" % (ESC, ESC))


def pager(t):
    """A pager: runs of single-line scrolls forward and back (reverse index
    at the top of a scroll region) 15 times a second, and page jumps."""
    t.show("%s[?1049h%s[2J" % (ESC, ESC))
    height = t.rows - 1
    text = ["%5d  %s" % (i + 1, t.words(t.rng.randint(3, 14))) for i in range(3000)]
    top = 0
    t.write("%s[1;%dr" % (ESC, height))

    def page():
        for i in range(height):
            t.write(t.at(i + 1, 1) + text[top + i][:t.cols] + ESC + "[K")

    page()
    direction, run, step = 1, 0, 0
    while t.running():
        step += 1
        if run <= 0:
            direction, run = t.rng.choice((1, 1, -1)), t.rng.randint(5, 60)
            if t.rng.random() < 0.15:
                top = t.rng.randint(0, len(text) - height - 1)
                page()
        run -= 1
        if direction > 0 and top + height < len(text):
            top += 1
            t.write(t.at(height, 1) + "\n" + text[top + height - 1][:t.cols])
        elif direction < 0 and top > 0:
            top -= 1
            t.write(t.at(1, 1) + ESC + "M" + text[top][:t.cols])
        t.show(t.at(t.rows, 1) + ESC + "[2K:step %d " % step)
        t.saw(step)
        t.tick(1 / 15)
    t.show("%s[r%s[?1049l" % (ESC, ESC))


def typing(t):
    """A person at a shell: commands typed about six keys a second, each
    followed by a few lines of output and a new prompt."""
    while t.running():
        t.show("%s[32muser@host%s[0m:%s[34m~/src%s[0m$ " % (ESC, ESC, ESC, ESC))
        command = "%s %s" % (t.rng.choice(("ls", "git status", "grep -n", "cat", "make")), t.rng.choice(WORDS))
        for ch in command:
            t.show(ch)
            time.sleep(t.rng.uniform(0.08, 0.25))
            if not t.running():
                break
        t.show("\r\n")
        for _ in range(t.rng.randint(0, 12)):
            t.write(t.words(t.rng.randint(2, 12)) + "\r\n")
        t.show()
        time.sleep(t.rng.uniform(0.5, 2))


def idle_clock(t):
    """An idle prompt with a clock at the top right that changes once a
    second, drawn with the cursor saved and restored."""
    t.show("user@host:~$ ")
    while t.running():
        clock = time.strftime("%H:%M:%S")
        t.show("%s7%s[1;%dH%s[K%s[2m%s%s[0m%s8" % (ESC, ESC, t.cols - len(clock) + 1, ESC, ESC, clock, ESC, ESC))
        t.saw(clock)
        t.tick(1.0)


def idle(t):
    """A prompt, and nothing more."""
    t.show("user@host:~$ ")
    while t.running():
        time.sleep(0.2)


def flood(t):
    """100,000 lines as fast as the terminal takes them."""
    text = "".join("%d some text to fill the line a little more\n" % i for i in range(1, 100001))
    for i in range(0, len(text), 16384):
        t.write(text[i:i + 16384])
    t.show()


WORKLOADS = {f.__name__.replace("_", "-"): f for f in (
    spinner, progress, animation, animation_60, counter, plasma, editor, build_log, agent, dashboard, pager, typing,
    idle_clock, idle, flood)}

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Runs one terminal workload for recorder_battery.py.")
    parser.add_argument("name", choices=sorted(WORKLOADS))
    parser.add_argument("--seconds", type=float, default=30)
    parser.add_argument("--sync", required=True)
    parser.add_argument("--seed", type=int, default=1)
    args = parser.parse_args()
    term = Term(args)
    WORKLOADS[args.name](term)
    term.finish()
