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
    let mut xor_reference = None;
    let reference = ordered(&bars, &shifted, N, &mut xor_reference);
    for batch in [1, 13, 128] {
        let timeline = ordered(&bars, &shifted, batch, &mut xor_reference);
        let different = timeline
            .iter()
            .zip(&reference)
            .filter(|(a, b)| a != b)
            .count();
        println!("  {different}/2048 sampled states differ from the 512-cell batch");
    }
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
    for (name, rows, n, expected) in [
        ("mixed", 6, 3, 0b101u128),
        ("long", 68, 65, (1u128 << 65) - 1),
    ] {
        let mut bytes = b"\x1b[1;1H".to_vec();
        if name == "mixed" {
            bytes.extend([b'a'; 33]);
            bytes.extend(b"\r\n");
            bytes.extend([b'b'; 33]);
        } else {
            bytes.extend(vec![b'a'; n * 32 + 1]);
        }
        bytes.extend(format!("\x1b[{n}S").as_bytes());
        let path = super::playback::capture_rows(&out.join(name), &bytes, false, rows);
        let (_, records) = th::rec::replay::load_chunk_records(&path).unwrap();
        let (mut bits, mut count) = (0u128, 0);
        for record in records {
            let (chunk, _) = Chunk::parse(&record).unwrap();
            for r in chunk.scrolls().iter().filter(|r| r.k > 0) {
                assert!(r.explicit);
                bits |= u128::from(r.wrap_bits) << count;
                count += r.k as usize;
            }
        }
        assert_eq!((count,bits),(n,expected),"{name} scroll");
    }
    gaps
}

// Let the direct writer keep arrival order. Analyze the completed beat
// independently, without substituting a scroll for the ordered writes.
fn ordered(
    before: &[Cell],
    after: &[Cell],
    batch: usize,
    xor_reference: &mut Option<Vec<u8>>,
) -> Vec<(usize, (u16, u16))> {
    use th::rec::motion_rect::find_all_scrolls;
    let mut rec = Recorder::new(HEIGHT as u16, WIDTH as u16, 0);
    draw(&mut rec, before, WIDTH, 1, HEIGHT);
    let old = rec.frame().clone();
    let start = rec.tail().unwrap().body.len();
    // Visit rows from bottom to top to distinguish arrival order from a scan.
    let order: Vec<_> = (0..HEIGHT)
        .rev()
        .flat_map(|r| r * WIDTH..(r + 1) * WIDTH)
        .collect();
    let mut changed = vec![];
    let mut xor = super::Model::new(super::Grid::new(HEIGHT as u16, WIDTH as u16));
    let mut expected = vec![];
    for (i, c) in before.iter().enumerate() {
        xor.position((i / WIDTH) as u16, (i % WIDTH) as u16);
        xor.put(super::ascii(c.glyph));
        expected.push((i as u32, super::ascii(c.glyph)));
    }
    let xor_start = xor.body.len();
    for group in order.chunks(batch) {
        let mut rest = group;
        while !rest.is_empty() {
            let i = rest[0];
            let n = (WIDTH - i % WIDTH).min(rest.len());
            let row: Vec<_> = after[i..i + n]
                .iter()
                .map(|cell| CellIn {
                    text: std::slice::from_ref(&cell.glyph),
                    attr: cell.attr.into(),
                    ..Default::default()
                })
                .collect();
            rec.write(BEAT_NS, (i / WIDTH) as u16, (i % WIDTH) as u16, &row)
                .unwrap();
            rest = &rest[n..];
        }
        for &i in group {
            assert_eq!(before[i].attr, after[i].attr);
            xor.position((i / WIDTH) as u16, (i % WIDTH) as u16);
            xor.put(super::ascii(after[i].glyph));
            if before[i] != after[i] {
                changed.push(i);
                expected.push((i as u32, super::ascii(after[i].glyph)));
            }
        }
    }
    xor.sync();
    super::verify(&xor, &expected);
    let suffix = &xor.body[xor_start..];
    assert_eq!(xor_reference.get_or_insert_with(|| suffix.to_vec()), suffix);
    rec.cursor(BEAT_NS, 0, WIDTH as u16).unwrap();
    let bytes = rec.tail().unwrap().body.len() - start;
    if batch == N {
        let mut beat = vec![];
        th::rec::moves::MoveWriter::default().beats(&mut beat, 1);
        let moves = rec.tail().unwrap().body[start..]
            .strip_prefix(&beat[..])
            .unwrap();
        super::sizes(
            "Direct bottom-up moves excluding beat marker",
            moves.to_vec(),
        );
        super::sizes("XOR bottom-up moves excluding beat marker", suffix.to_vec());
    }
    let new = rec.frame();
    let rows: Vec<_> = (0..HEIGHT)
        .map(|r| {
            let indices = r * WIDTH..(r + 1) * WIDTH;
            indices
                .clone()
                .any(|i| old.screens[0].cell(i) != new.screens[0].cell(i))
                .then(|| indices.map(|i| new.screens[0].cell(i)).collect())
        })
        .collect();
    let dirty: Vec<_> = rows.iter().map(Option::is_some).collect();
    let regions = find_all_scrolls(
        &old.screens[0],
        old.rows,
        old.cols,
        rec.glyphs(),
        &rows,
        &dirty,
    );
    let [r] = &regions[..] else {
        panic!("unexpected regions {regions:?}")
    };
    assert_eq!((r.top, r.bottom, r.left, r.right, r.k), (0, 15, 0, 31, 1));
    print!("Ordered batch size {batch}: {bytes} B update, ");
    let chunk = seal(&mut rec);
    compare(&chunk, 0, before);
    compare(&chunk, 1, after);
    assert!(chunk.scrolls().is_empty());
    let mut timeline = vec![];
    let mut prior = old;
    let mut seen = 0;
    // At most one cursor move and one glyph per destination in this fixture.
    for part in 1..=2048 {
        let f = chunk
            .seek_part(1, part as f64 / 2048.0, None, None)
            .unwrap();
        let mut updates = 0;
        for i in 0..N {
            let cell = f.screens[0].cell(i);
            if cell == prior.screens[0].cell(i) {
                continue;
            }
            assert_eq!(changed[seen], i);
            assert_eq!(
                chunk.glyphs().text(cell[L_GLYPH]).unwrap(),
                [after[i].glyph]
            );
            assert_eq!(cell[L_ATTR], u32::from(after[i].attr));
            assert_eq!(f.cursor, ((i / WIDTH) as u16, (i % WIDTH + 1) as u16));
            seen += 1;
            updates += 1;
        }
        assert!(updates <= 1, "two cells appeared at once");
        timeline.push((seen, f.cursor));
        prior = f;
    }
    assert_eq!(seen, changed.len());
    println!(", {seen} ordered mutations, one inferred region in memory");
    timeline
}
