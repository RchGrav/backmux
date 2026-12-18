//! Synthetic terminal rows. Compare Format 6 motion inference with a trial
//! that tests shifts in an unwrapped glyph sequence and repairs attributes.
use th::rec::{
    chunk::{pack, Chunk},
    recorder::{CellIn, Recorder},
    L_ATTR, L_GLYPH,
};
use th::BEAT_NS;

const WIDTH: usize = 32;
const HEIGHT: usize = 16;
const N: usize = WIDTH * HEIGHT;
const REVERSE: u8 = 16;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Cell {
    glyph: u8,
    attr: u8,
}

fn stream() -> Vec<u8> {
    let mut seed = 7u32;
    (0..N * 2)
        .map(|_| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            b'a' + ((seed >> 24) % 26) as u8
        })
        .collect()
}

fn screen(text: &[u8], offset: usize, bars: bool) -> Vec<Cell> {
    text[offset..offset + N]
        .iter()
        .enumerate()
        .map(|(i, &glyph)| {
            let reverse = bars && matches!(i / WIDTH, 3 | 7 | 11);
            Cell {
                glyph,
                attr: if reverse { REVERSE } else { 0 },
            }
        })
        .collect()
}

fn draw(rec: &mut Recorder, screen: &[Cell], cols: usize, time: u64, batch_rows: usize) {
    let rows = screen.chunks_exact(cols);
    assert!(rows.remainder().is_empty());
    for (r, row) in rows.enumerate() {
        if r % batch_rows == 0 {
            rec.begin_change();
        }
        let cells: Vec<_> = row
            .iter()
            .map(|c| CellIn {
                text: std::slice::from_ref(&c.glyph),
                attr: c.attr.into(),
                ..Default::default()
            })
            .collect();
        rec.write(time, r as u16, 0, &cells).unwrap();
        if (r + 1) % batch_rows == 0 {
            rec.try_end_change().unwrap();
        }
    }
    rec.try_end_change().unwrap();
}

fn seal(rec: &mut Recorder) -> Chunk {
    rec.finish().unwrap();
    let chunks = rec.take_chunks();
    assert_eq!(chunks.len(), 1);
    let packed = pack(&chunks[0], 12).unwrap();
    print!("chunk {} / {} B", chunks[0].len(), packed.len());
    let (chunk, used) = Chunk::parse(&packed).unwrap();
    assert_eq!(used, packed.len());
    chunk
}

fn compare(chunk: &Chunk, beat: u32, screen: &[Cell]) {
    let f = chunk.seek(beat, None, None).unwrap();
    assert_eq!(f.cells(), screen.len());
    for (i, expected) in screen.iter().enumerate() {
        let cell = f.screens[0].cell(i);
        assert_eq!(
            chunk.glyphs().text(cell[L_GLYPH]).unwrap(),
            [expected.glyph]
        );
        assert_eq!(cell[L_ATTR], u32::from(expected.attr));
    }
}

fn measure(name: &str, before: &[Cell], after: &[Cell], batch: usize) {
    let cols = before.len() / HEIGHT;
    let mut rec = Recorder::new(HEIGHT as u16, cols as u16, 0);
    draw(&mut rec, before, cols, 1, HEIGHT);
    let start = rec.tail().unwrap().body.len();
    draw(&mut rec, after, cols, BEAT_NS, batch);
    let bytes = rec.tail().unwrap().body.len() - start;
    let regions: Vec<_> = rec
        .motion_inferred_scrolls()
        .iter()
        .filter(|r| r.time_ns == BEAT_NS)
        .map(|r| (r.top, r.bottom, r.left, r.right, r.k))
        .collect();
    print!("{name}: {bytes} B update, ");
    let chunk = seal(&mut rec);
    compare(&chunk, 1, after);
    compare(&chunk, 0, before);
    println!(", inferred {regions:?}");
}

// The input band is known here. The sample rejects most offsets cheaply.
// A hash match alone never justifies dropping a single glyph.
fn sample(cells: &[Cell]) -> u64 {
    (0..HEIGHT / 2)
        .flat_map(|r| [0, WIDTH / 2, WIDTH - 1].map(move |c| r * WIDTH + c))
        .fold(0u64, |hash, i| {
            hash.wrapping_mul(257) ^ u64::from(cells[i].glyph)
        })
}

fn shift(old: &[Cell], new: &[Cell], wraps: &[bool]) -> Option<usize> {
    assert_eq!((old.len(), new.len(), wraps.len()), (N, N, HEIGHT - 1));
    if old == new {
        return None;
    }
    let hash = sample(new);
    let mut found = None;
    for k in 1..=N / 2 {
        if k % WIDTH != 0 && wraps.iter().any(|&w| !w) {
            continue;
        }
        if sample(&old[k..]) != hash {
            continue;
        }
        if old[k..].iter().zip(new).all(|(a, b)| a.glyph == b.glyph) {
            if found.is_some() {
                return None;
            } // Periodic input is ambiguous.
            found = Some(k);
        }
    }
    found
}

// For a known band, store a two-byte shift, one glyph byte per new cell,
// then (start, length, XOR) attribute runs. The enclosing length ends the runs.
fn encode(old: &[Cell], new: &[Cell], k: usize) -> Vec<u8> {
    let mut out = (k as u16).to_le_bytes().to_vec();
    out.extend(new[N - k..].iter().map(|c| c.glyph));
    let deltas: Vec<_> = new
        .iter()
        .enumerate()
        .map(|(i, c)| c.attr ^ old.get(i + k).map_or(0, |v| v.attr))
        .collect();
    let mut i = 0;
    while i < N {
        let delta = deltas[i];
        let start = i;
        while i < N && deltas[i] == delta {
            i += 1;
        }
        if delta != 0 {
            out.extend((start as u16).to_le_bytes());
            out.extend(((i - start) as u16).to_le_bytes());
            out.push(delta);
        }
    }
    out
}

fn decode(old: &[Cell], bytes: &[u8]) -> Vec<Cell> {
    let k = u16::from_le_bytes(bytes[..2].try_into().unwrap()) as usize;
    let mut next = old[k..].to_vec();
    next.extend(bytes[2..2 + k].iter().map(|&glyph| Cell { glyph, attr: 0 }));
    let runs = bytes[2 + k..].chunks_exact(5);
    assert!(runs.remainder().is_empty());
    for run in runs {
        let start = u16::from_le_bytes([run[0], run[1]]) as usize;
        let len = u16::from_le_bytes([run[2], run[3]]) as usize;
        for cell in &mut next[start..start + len] {
            cell.attr ^= run[4];
        }
    }
    next
}

fn two_panes(left: &[Cell], right: &[Cell]) -> Vec<Cell> {
    let mut out = vec![];
    for (a, b) in left.chunks(WIDTH).zip(right.chunks(WIDTH)) {
        out.extend(a);
        out.push(Cell {
            glyph: b'|',
            attr: 0,
        });
        out.extend(b);
    }
    out
}

fn explicit_wraps(old: &[Cell]) {
    let mut rec = Recorder::new(HEIGHT as u16, WIDTH as u16, 0);
    draw(&mut rec, old, WIDTH, 1, HEIGHT);
    rec.scroll_rows(BEAT_NS, 0, HEIGHT as u16 - 1, 3, Some(0b101))
        .unwrap();
    print!("Explicit three-row scroll: ");
    let chunk = seal(&mut rec);
    let [reference] = chunk.scrolls() else {
        panic!("missing displacement")
    };
    assert_eq!((reference.k, reference.wrap_bits), (3, 0b101));
    assert!(reference.explicit);
    compare(&chunk, 0, old);
    println!(", restored wrap mask {:03b}", reference.wrap_bits);
}

pub fn run() {
    let text = stream();
    let wraps = [true; HEIGHT - 1];
    let old = screen(&text, 0, false);
    let next = screen(&text, WIDTH, false);
    let bars = screen(&text, 0, true);
    let shifted = screen(&text, WIDTH, true);
    measure("Whole band", &old, &next, HEIGHT);
    measure("Four rows per change", &old, &next, 4);
    measure("One row per change", &old, &next, 1);
    measure("Fixed reverse video", &bars, &shifted, HEIGHT);
    measure(
        "Two panes",
        &two_panes(&old, &old),
        &two_panes(&next, &screen(&text, WIDTH * 2, false)),
        HEIGHT,
    );
    measure(
        "Soft wrap plus seven cells",
        &old,
        &screen(&text, 7, false),
        HEIGHT,
    );
    explicit_wraps(&old);
    for (before, after, k) in [
        (&old, &next, WIDTH),
        (&bars, &shifted, WIDTH),
        (&old, &screen(&text, 7, false), 7),
    ] {
        assert_eq!(shift(before, after, &wraps), Some(k));
        let patch = encode(before, after, k);
        assert_eq!(decode(before, &patch), *after);
        println!(
            "Trial shift {k} cells, {} B including attribute repairs",
            patch.len()
        );
    }
    let mut breaks = wraps;
    breaks[7] = false;
    assert_eq!(shift(&old, &screen(&text, 7, false), &breaks), None);
    let mut altered = next.clone();
    altered[WIDTH + 2].glyph = b'!';
    assert_eq!(sample(&altered), sample(&next));
    assert_eq!(shift(&old, &altered, &wraps), None);
    let periodic = b"abcd".repeat(N / 2);
    assert_eq!(
        shift(
            &screen(&periodic, 0, false),
            &screen(&periodic, 1, false),
            &wraps
        ),
        None
    );
    assert_eq!(shift(&old, &old, &wraps), None);
}

// The same 129 printable cells automatically wrap four times in a 32-column
// terminal. Compare evicting three rows together with three single scrolls.
pub fn capture_wraps(out: &std::path::Path) -> usize {
    let mut gaps = 0;
    for (name, scroll) in [
        ("single", b"\x1b[S".repeat(3)),
        ("triple", b"\x1b[3S".to_vec()),
    ] {
        let mut bytes = b"\x1b[1;1H".to_vec();
        bytes.extend(&stream()[..129]);
        bytes.extend(scroll);
        let path = super::playback::capture(&out.join(name), &bytes, false);
        let (_, records) = th::rec::replay::load_chunk_records(&path).unwrap();
        let mut bits = 0;
        let mut count = 0;
        for record in records {
            let (chunk, _) = Chunk::parse(&record).unwrap();
            for r in chunk.scrolls().iter().filter(|r| r.k > 0) {
                assert!(r.explicit);
                bits |= r.wrap_bits << count;
                count += r.k;
            }
        }
        assert_eq!(count, 3);
        gaps += usize::from(bits != 7);
        println!("PTY {name} scrolls: evicted-row wrap mask {bits:03b}, expected 111");
    }
    gaps
}
