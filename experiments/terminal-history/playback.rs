//! Compare ordinary terminal output, explicit recorder calls and the XOR trial.
//! Virtual wall time lets the real player run at 0.001x without waiting a minute.
use super::{ascii, verify, Grid, Model};
use std::path::Path;
use std::process::Command;
use th::rec::{
    file::Recording,
    native_player::{NativePlayer, PlayerConfig, PlayerKey},
    recorder::CellIn,
    save::FileRecorder,
    L_GLYPH,
};
use th::BEAT_NS;

const COLS: u16 = 32;
const ROWS: u16 = 6;
const SPIN: &[u8] = b"|/-\\|/-\\|/-\\";
type Write = (u16, u16, u8);

struct Case {
    name: &'static str,
    writes: Vec<Write>,
    bytes: Vec<u8>,
}

fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for (name, control) in [("return", b'\r'), ("backspace", 8)] {
        let mut bytes = b"\x1b[1;1H".to_vec();
        for &glyph in SPIN {
            bytes.extend([glyph, control]);
        }
        bytes.pop();
        cases.push(Case {
            name,
            writes: SPIN.iter().map(|&g| (0, 0, g)).collect(),
            bytes,
        });
    }
    cases.push(Case {
        name: "line",
        writes: b"abcdefghijkl"
            .iter()
            .enumerate()
            .map(|(i, &g)| (0, i as u16, g))
            .collect(),
        bytes: b"\x1b[1;1Habcdefghijkl".to_vec(),
    });
    cases.push(Case {
        name: "rows",
        writes: vec![(4, 0, b'B'), (0, 0, b'T'), (2, 0, b'M')],
        bytes: b"\x1b[5;1HB\x1b[1;1HT\x1b[3;1HM".to_vec(),
    });
    cases
}

// A snapshot includes each distinct destination in order of first use.
fn destinations(case: &Case) -> Vec<(u16, u16)> {
    let mut cells = vec![];
    for &(r, c, _) in &case.writes {
        if !cells.contains(&(r, c)) {
            cells.push((r, c));
        }
    }
    cells
}

// Only the cursor controls in these fixtures. Keep incomplete sequences
// across byte boundaries so a split inside CSI also exercises the trial.
fn feed(m: &mut Model, pending: &mut Vec<u8>, bytes: &[u8]) {
    for &b in bytes {
        if b == 27 || !pending.is_empty() {
            pending.push(b);
            if b == b'H' {
                let s = std::str::from_utf8(pending).unwrap();
                let (r, c) = s
                    .strip_prefix("\x1b[")
                    .unwrap()
                    .strip_suffix('H')
                    .unwrap()
                    .split_once(';')
                    .unwrap();
                m.position(r.parse::<u16>().unwrap() - 1, c.parse::<u16>().unwrap() - 1);
                pending.clear();
            }
            continue;
        }
        let super::Cursor::Cell(i) = m.actual else {
            panic!("unexpected wrap")
        };
        match b {
            b'\r' => m.position((i / u32::from(COLS)) as u16, 0),
            8 => m.position(
                (i / u32::from(COLS)) as u16,
                (i % u32::from(COLS)) as u16 - 1,
            ),
            _ => m.put(ascii(b)),
        }
    }
}

fn trial(case: &Case) -> Vec<Vec<u8>> {
    let grid = Grid::new(ROWS, COLS);
    let mut expected = vec![];
    let mut oracle = vec![];
    let positions = destinations(case);
    let mut state = vec![b' '; positions.len()];
    for &(r, c, g) in &case.writes {
        state[positions.iter().position(|p| *p == (r, c)).unwrap()] = g;
        oracle.push(state.clone());
        expected.push((grid.index(r, c), ascii(g)));
    }
    let mut baseline = None;
    for batch in 1..=case.bytes.len() {
        let mut m = Model::new(grid);
        let mut pending = vec![];
        for group in case.bytes.chunks(batch) {
            feed(&mut m, &mut pending, group);
        }
        assert!(pending.is_empty());
        m.sync();
        let mutations = verify(&m, &expected);
        if batch == 1 {
            for duration in [BEAT_NS, BEAT_NS / 4] {
                check_timeline(&mutations, &positions, &oracle, duration);
            }
        }
        assert_eq!(baseline.get_or_insert_with(|| m.body.clone()), &m.body);
    }
    println!(
        "{} XOR moves {} B, {} intermediate/final states",
        case.name,
        baseline.unwrap().len(),
        oracle.len()
    );
    oracle
}

// Trial policy: one time slot per changed cell. Distribute slots over the
// available interval, including a final beat shortened by process exit.
fn check_timeline(writes: &[(u32, u8)], cells: &[(u16, u16)], oracle: &[Vec<u8>], duration: u64) {
    let grid = Grid::new(ROWS, COLS);
    let seek = |t: u64| {
        let mut state = vec![b' '; cells.len()];
        let count = (t * writes.len() as u64 / duration) as usize;
        for &(index, glyph) in &writes[..count] {
            let i = cells
                .iter()
                .position(|&(r, c)| grid.index(r, c) == index)
                .unwrap();
            state[i] = glyph + 0x1f;
        }
        state
    };
    let mut seen = vec![];
    let mut prior = seek(0);
    for t in (0..duration).step_by(16_000).chain([duration]) {
        let state = seek(t);
        if state != prior {
            prior = state.clone();
            seen.push((t, state));
        }
    }
    assert!(seen.iter().map(|(_, state)| state).eq(oracle));
    for (t, state) in seen.into_iter().rev() {
        assert_eq!(seek(t), state);
    }
}

fn record(path: &Path, case: &Case, group: usize, duration: u64) {
    let mut file = FileRecorder::create(path, ROWS, COLS, 0, 12).unwrap();
    let rec = file.recorder();
    for batch in case.writes.chunks(group) {
        rec.begin_change();
        for &(row, col, g) in batch {
            rec.write(
                1,
                row,
                col,
                &[CellIn {
                    text: &[g],
                    ..Default::default()
                }],
            )
            .unwrap();
        }
        rec.try_end_change().unwrap();
    }
    file.finish(duration).unwrap();
}

// Each process writes the entire escape stream in one syscall. The optional
// trailing hold extends the recording past the beat without spacing its writes.
pub(super) fn capture(home: &Path, bytes: &[u8], hold: bool) -> std::path::PathBuf {
    capture_rows(home, bytes, hold, ROWS)
}

pub(super) fn capture_rows(home: &Path, bytes: &[u8], hold: bool, rows: u16) -> std::path::PathBuf {
    std::fs::create_dir(home).unwrap();
    let bin = std::env::var_os("BACKMUX_TEST_BIN").unwrap_or_else(|| "backmux".into());
    let invoke = |args: &[&str]| {
        let out = Command::new(&bin)
            .env_clear()
            .env("HOME", home)
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("TERM", "xterm-256color")
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let code = "import os,sys,time\nb=bytes.fromhex(sys.argv[1])\nn=os.write(1,b)\nassert n==len(b)\nif sys.argv[2]=='hold': time.sleep(0.15)";
    let hex: String = bytes.iter().map(|v| format!("{v:02x}")).collect();
    invoke(&[
        "detach",
        "--size",
        "32",
        &rows.to_string(),
        "--name",
        "probe",
        "--",
        "python3",
        "-c",
        code,
        &hex,
        if hold { "hold" } else { "exit" },
    ]);
    assert_eq!(
        invoke(&["wait", "probe", "--exit", "--timeout", "5000"]).trim(),
        "0"
    );
    let paths: Vec<_> = std::fs::read_dir(home.join(".local/state/backmux"))
        .unwrap()
        .map(|p| p.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "th6"))
        .collect();
    assert_eq!(paths.len(), 1);
    paths[0].clone()
}

fn snapshot(player: &NativePlayer, cells: &[(u16, u16)]) -> Vec<u8> {
    let s = player.state();
    cells
        .iter()
        .map(|&(r, c)| {
            let cell = s.cell(s.active_buffer(), r.into(), c.into()).unwrap();
            cell.text.first().copied().unwrap_or(b' ')
        })
        .collect()
}

fn measure(path: &Path, label: &str, case: &Case, oracle: &[Vec<u8>]) -> bool {
    let cells = destinations(case);
    let open = || {
        NativePlayer::open_files(
            path,
            None,
            PlayerConfig {
                initial_speed: 0.001,
                filter_enabled: false,
                ..Default::default()
            },
        )
        .unwrap()
    };
    let mut player = open();
    let mut trace = vec![];
    let mut last = vec![b' '; cells.len()];
    while player.is_playing() {
        player.tick(16_000_000).unwrap();
        let next = snapshot(&player, &cells);
        if last != next {
            last = next.clone();
            trace.push((player.position_ns(), next));
        }
    }
    assert_eq!(Some(&last), oracle.last(), "{label} final screen");
    // A companion span may begin partway through the first beat. Its
    // clock starts there. A standalone screen starts at the beat boundary.
    let paired = path.with_extension("runs").exists();
    let mut rec = Recording::open(path).unwrap();
    let spread = if paired {
        None
    } else {
        Some(screen_trace(&mut rec, &cells, player.end_ns()))
    };
    let mut seek = open();
    for (t, expected) in trace.iter().rev() {
        seek.seek_ns(*t).unwrap();
        assert_eq!(&snapshot(&seek, &cells), expected, "{label} reverse seek");
        if !paired && *t < player.end_ns() {
            let f = rec.seek_spread(*t, None).unwrap();
            for (&(r, c), &g) in cells.iter().zip(expected) {
                let id = f.screens[f.active as usize].cell(f.index(r, c))[L_GLYPH];
                assert_eq!(rec.text(id).unwrap().first().copied().unwrap_or(b' '), g);
            }
        }
    }
    let mut paused = open();
    let (t, first) = &trace[0];
    let stable = if *t < player.end_ns() {
        paused.seek_ns(*t).unwrap();
        paused.handle_key(PlayerKey::Char(' ')).unwrap();
        !paused.is_playing() && snapshot(&paused, &cells) == *first
    } else {
        true
    };
    let ordered = trace.iter().map(|(_, s)| s).eq(oracle);
    println!(
        "  {label}: {} B, {}/{} played, ordered={ordered}, first pause={}",
        path.metadata().unwrap().len() + path.with_extension("runs").metadata().map_or(0, |m| m.len()),
        trace.len(),
        oracle.len(),
        if *t == player.end_ns() {
            "at end"
        } else if stable {
            "stable"
        } else {
            "changed"
        }
    );
    ordered && stable && spread.is_none_or(|s| s == oracle)
}

fn screen_trace(rec: &mut Recording, cells: &[(u16, u16)], end: u64) -> Vec<Vec<u8>> {
    // Read through the last beat even if the file ends partway through it.
    // These tiny fixtures contain at most 12 writes in any one beat.
    let mut spread = vec![];
    let mut prior = vec![b' '; cells.len()];
    let mut t = rec.origin_ns();
    while t <= end + BEAT_NS {
        let f = rec.seek_spread(t, None).unwrap();
        let next: Vec<_> = cells
            .iter()
            .map(|&(r, c)| {
                let id = f.screens[f.active as usize].cell(f.index(r, c))[L_GLYPH];
                rec.text(id).unwrap().first().copied().unwrap_or(b' ')
            })
            .collect();
        if prior != next {
            prior = next.clone();
            spread.push(next);
        }
        t += BEAT_NS / 256;
    }
    spread
}

pub fn run() {
    let mut args = std::env::args().skip(1);
    let out = args.next().unwrap();
    let out = Path::new(&out);
    let flags = args.collect::<Vec<_>>();
    assert!(
        flags
            .iter()
            .all(|s| matches!(s.as_str(), "--capture" | "--strict")),
        "usage: run.sh [--capture] [--strict]"
    );
    let mut gaps = if flags.iter().any(|s| s == "--capture") {
        super::color::capture(out);
        super::scroll::capture_wraps(out)
    } else {
        0
    };
    for case in cases() {
        let oracle = trial(&case);
        let n = case.writes.len();
        for (label, batch, duration) in [
            ("per cell", 1, BEAT_NS * 2),
            ("atomic control", n, BEAT_NS * 2),
            ("short", 1, BEAT_NS / 4),
        ] {
            let path = out.join("fixture.th6");
            record(&path, &case, batch, duration);
            let matches = measure(&path, label, &case, &oracle);
            // Explicit atomic updates are the negative control for ordinary output.
            if batch == 1 {
                gaps += usize::from(!matches);
            }
        }
        if flags.iter().any(|s| s == "--capture") {
            for hold in [true, false] {
                let path = capture(
                    &out.join(format!("{}-{hold}", case.name)),
                    &case.bytes,
                    hold,
                );
                let label = if hold {
                    "screen only, held"
                } else {
                    "screen only, immediate exit"
                };
                // Check the raw screen against Recording::seek_spread and
                // the combined files against the same input-order oracle.
                let screen = path.with_file_name("screen.th6");
                std::fs::hard_link(&path, &screen).unwrap();
                gaps += usize::from(!measure(&screen, label, &case, &oracle));
                gaps += usize::from(!measure(&path, "with spans", &case, &oracle));
                if let Some(bytes) = case.bytes.strip_prefix(b"\x1b[1;1H") {
                    let plain = capture(&out.join(format!("plain-{}-{hold}", case.name)), bytes, hold);
                    assert!(!Recording::open(&plain).unwrap().chunks().is_empty());
                    gaps += usize::from(!measure(&plain, "plain output", &case, &oracle));
                }
            }
        }
    }
    println!("Production cases missing order, pause or wrap fidelity: {gaps}");
    if gaps != 0 && flags.iter().any(|s| s == "--strict") {
        std::process::exit(1);
    }
}
