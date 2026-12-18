//! Run with run.sh. This experiment only accepts synthetic input.
mod address;
mod color;
mod console;
mod glyphs;
mod playback;
mod redraw;
mod scroll;
mod similarity;
mod spin;
use address::Grid;
use th::rec::recorder::{CellIn, Recorder};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cursor {
    Cell(u32),
    AfterMargin(u32),
}

struct Model {
    grid: Grid,
    cells: Vec<u8>,
    actual: Cursor,
    recorded: Cursor,
    body: Vec<u8>,
}

fn advance(grid: Grid, cell: u32) -> Cursor {
    if (cell + 1).is_multiple_of(u32::from(grid.cols)) {
        Cursor::AfterMargin(cell)
    } else {
        Cursor::Cell(cell + 1)
    }
}

impl Model {
    fn new(grid: Grid) -> Self {
        assert!(grid.cells() <= 1_000_000);
        Self {
            grid,
            cells: vec![0; grid.cells() as usize],
            actual: Cursor::Cell(0),
            recorded: Cursor::Cell(0),
            body: vec![],
        }
    }
    fn position(&mut self, row: u16, col: u16) {
        self.actual = Cursor::Cell(self.grid.index(row, col));
    }
    fn sync(&mut self) {
        if self.actual == self.recorded {
            return;
        }
        let Cursor::Cell(index) = self.actual else {
            panic!("unresolved wrap")
        };
        self.body.push(0);
        self.grid.encode(index, &mut self.body);
        self.recorded = self.actual;
    }
    fn put(&mut self, glyph: u8) {
        let Cursor::Cell(index) = self.actual else {
            panic!("resolve wrap before writing")
        };
        let delta = self.cells[index as usize] ^ glyph;
        let next = advance(self.grid, index);
        if delta != 0 {
            self.sync();
            self.body.push(delta);
            self.cells[index as usize] = glyph;
            self.recorded = next;
        }
        self.actual = next;
    }
}

// Check every mutation in arrival order, including changes that cancel within a beat.
fn verify(m: &Model, expected: &[(u32, u8)]) -> Vec<(u32, u8)> {
    let mut cells = vec![0; m.cells.len()];
    let mut cursor = Cursor::Cell(0);
    let mut log = vec![];
    let mut mutations = vec![];
    let mut data = &m.body[..];
    while let Some((&op, rest)) = data.split_first() {
        data = rest;
        if op == 0 {
            let (prefix, tail) = data.split_at(m.grid.width());
            let (r, c) = m.grid.decode(prefix).unwrap();
            cursor = Cursor::Cell(m.grid.index(r, c));
            data = tail;
        } else {
            let Cursor::Cell(i) = cursor else {
                panic!("address required")
            };
            cells[i as usize] ^= op;
            mutations.push((i, cells[i as usize]));
            log.push((i, op));
            cursor = advance(m.grid, i);
        }
    }
    assert_eq!(mutations, expected);
    assert_eq!(cells, m.cells);
    assert_eq!(cursor, m.recorded);
    for (i, delta) in log.into_iter().rev() {
        cells[i as usize] ^= delta;
    }
    assert!(cells.iter().all(|v| *v == 0));
    mutations
}

fn ascii(c: u8) -> u8 {
    assert!((0x20..=0x7e).contains(&c));
    c - 0x1f
}

fn check_cursor() {
    let mut m = Model::new(Grid::new(24, 80));
    let mut expected = vec![];
    for (i, c) in b"HELLO".iter().copied().enumerate() {
        m.put(ascii(c));
        expected.push((i as u32, ascii(c)));
    }
    let size = m.body.len();
    for _ in 0..1000 {
        m.position(0, 0);
        for &c in b"HELLO" {
            m.put(ascii(c));
        }
        m.sync();
    }
    assert_eq!(size, m.body.len());
    m.put(ascii(b'!'));
    expected.push((5, ascii(b'!')));
    assert_eq!(m.body.len() - size, 1);
    m.position(0, 0);
    m.put(ascii(b'H'));
    assert_eq!(m.body.len() - size, 1);
    m.sync();
    assert_eq!(m.body.len() - size, 4);
    m.position(18, 0);
    m.put(ascii(b'B'));
    m.position(2, 0);
    m.put(ascii(b'T'));
    m.position(8, 0);
    m.put(ascii(b'M'));
    expected.extend([(1440, ascii(b'B')), (160, ascii(b'T')), (640, ascii(b'M'))]);
    verify(&m, &expected);

    // The last column and the next row's first cell have different pending-wrap state.
    let mut edge = Model::new(Grid::new(128, 512));
    edge.position(0, 511);
    edge.put(255);
    assert_eq!(edge.recorded, Cursor::AfterMargin(511));
    edge.position(1, 0);
    edge.put(1);
    edge.position(127, 511);
    edge.put(255);
    verify(&edge, &[(511, 255), (512, 1), (65535, 255)]);
    println!("5,000 identical writes, 0 extra bytes. Appended !, 1 byte. Resting jump, 3 bytes.");
}

fn spinner() {
    let mut m = Model::new(Grid::new(24, 80));
    let mut expected = vec![];
    let mut current = Recorder::new(24, 80, 0);
    let mut start = 0;
    for (i, &c) in b"|/-\\|/-\\|/-\\".iter().enumerate() {
        m.position(0, 0);
        m.put(ascii(c));
        expected.push((0, ascii(c)));
        current.begin_change();
        current
            .write(
                1,
                0,
                0,
                &[CellIn {
                    text: &[c],
                    ..Default::default()
                }],
            )
            .unwrap();
        current.try_end_change().unwrap();
        if i == 0 {
            start = current.tail().unwrap().body.len();
        }
    }
    verify(&m, &expected);
    let baseline = current.tail().unwrap().body.len() - start;
    let trial = m.body.len() - 1;
    assert_eq!(trial, 44);
    println!("11 spinner replacements. Format 6 {baseline} bytes, experiment {trial} bytes.");
}
fn main() {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() == Some(std::ffi::OsStr::new("--spin")) {
        let path = args.next().expect("recording path");
        let expected = std::fs::read(args.next().expect("expected steps")).unwrap();
        spin::verify(std::path::Path::new(&path), &expected);
        return;
    }
    address::run();
    check_cursor();
    spinner();
    console::run();
    redraw::run();
    glyphs::run();
    color::run();
    scroll::run();
    similarity::run();
    playback::run();
}

// Use libth's existing packet compressor as a common size probe. These
// synthetic payloads stay in memory and are never sent to a stream client.
fn sizes(name: &str, bytes: Vec<u8>) {
    use th::rec::stream::{decode_packet, encode_packet, StreamPacket};
    let len = bytes.len();
    let packet = StreamPacket::TailDelta {
        chunk_start_ns: 0,
        base: None,
        offset: 0,
        bytes,
    };
    let encoded = encode_packet(&packet, Some(12)).unwrap();
    let (decoded, consumed) = decode_packet(&encoded).unwrap();
    assert_eq!(consumed, encoded.len());
    assert_eq!(decoded, packet);
    println!("{name}: {len} B payload, {} B packed packet", encoded.len());
}
