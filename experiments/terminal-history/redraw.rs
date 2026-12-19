//! Compare raw moves from a common starting state, without keyframes or atomic
//! update markers. Both encoders finish each redraw at the same cursor.
use super::{ascii, sizes, verify, Grid, Model};
use th::rec::{
    chunk::Chunk,
    color_indexed, color_rgb,
    recorder::{CellIn, Recorder},
    L_ATTR, L_BG, L_FG, L_GLYPH,
};

fn compare(name: &str, frames: &[Vec<u8>]) {
    let grid = Grid::new(1, 80);
    let mut model = Model::new(grid);
    let mut rec = Recorder::new(grid.rows, grid.cols, 0);
    let mut expected = vec![];
    let mut last = vec![0; grid.cols as usize];
    let mut start = (0, 0);
    for (i, line) in frames.iter().enumerate() {
        model.position(0, 0);
        for (col, &g) in line.iter().enumerate() {
            model.put(ascii(g));
            if last[col] != g {
                expected.push((col as u32, ascii(g)));
                last[col] = g;
            }
        }
        model.sync();
        let incoming: Vec<_> = line
            .iter()
            .map(|g| CellIn {
                text: std::slice::from_ref(g),
                ..Default::default()
            })
            .collect();
        rec.write(1, 0, 0, &incoming).unwrap();
        rec.cursor(1, 0, line.len() as u16).unwrap();
        let f = rec.frame();
        let (r, c) = f.cursor;
        assert_eq!(model.recorded, super::Cursor::Cell(grid.index(r, c)));
        for (col, &g) in model.cells.iter().enumerate() {
            assert_eq!(f.screens[0].cell(col)[L_GLYPH], u32::from(g));
        }
        if i == 0 {
            start = (rec.tail().unwrap().body.len(), model.body.len());
        }
    }
    verify(&model, &expected);
    let v6 = rec.tail().unwrap().body[start.0..].to_vec();
    let xor = model.body[start.1..].to_vec();
    println!(
        "{name}: {} redraws, {} changed cells",
        frames.len() - 1,
        expected.len() - frames[0].len()
    );
    if xor.is_empty() {
        assert!(v6.is_empty());
        println!("Both encoders emitted zero bytes.");
    } else {
        sizes("  Format 6 direct", v6);
        let runs = repeats(grid, &xor);
        assert_eq!(expand(grid, &runs), xor);
        if runs != xor {
            sizes("  XOR with repeats", runs);
        }
        sizes("  XOR", xor);
    }
}

// Wrapping is excluded from this trial. Leave one cell after the longest line.
pub fn run() {
    check_repeats();
    compare("Unchanged", &vec![b"HELLO".to_vec(); 1001]);
    compare(
        "Spinner",
        &(0..=1024)
            .map(|i| vec![b"|/-\\"[i % 4]])
            .collect::<Vec<_>>(),
    );
    for gap in 0..=3 {
        let frames: Vec<_> = (0..=256)
            .map(|i| {
                let mut row = b"A".repeat(gap + 2);
                row[0] = b'a' + (i % 26) as u8;
                row[gap + 1] = b'0' + (i % 10) as u8;
                row
            })
            .collect();
        compare(&format!("Gap {gap}"), &frames);
    }
    compare(
        "Repeated run",
        &(0..=256)
            .map(|i| vec![b'A' + (i % 2) as u8; 64])
            .collect::<Vec<_>>(),
    );
    layer_changes();
}

// Map literal red to index 196. Keep index 255 distinct. An attribute-only change,
// a return to the previous state and a color-only change each survive.
fn layer_changes() {
    let red = color_rgb(255, 0, 0);
    assert_eq!(red, color_indexed(196));
    let idx = color_indexed(255);
    let mut rec = Recorder::new(1, 8, 0);
    let mut expected = vec![];
    let mut last = None;
    for (fg, bg, attr) in [
        (idx, 0, 0),
        (idx, 0, 0),
        (red, 0, 0),
        (red, 0, 16),
        (red, 0, 0),
        (red, idx, 0),
        (idx, 0, 0),
    ] {
        let cell = CellIn {
            text: b"X",
            fg,
            bg,
            attr,
            ..Default::default()
        };
        let changed = rec.write(1, 0, 0, &[cell]).unwrap();
        let value = (fg, bg, attr);
        assert_eq!(changed, last != Some(value));
        if changed {
            expected.push(value);
        }
        last = Some(value);
    }
    rec.finish().unwrap();
    let records = rec.take_chunks();
    let (chunk, _) = Chunk::parse(&records[0]).unwrap();
    let mut states = vec![];
    for n in 0..=256 {
        let f = chunk.seek_part(0, n as f64 / 256.0, None, None).unwrap();
        let cell = f.screens[0].cell(0);
        if cell[L_GLYPH] != 0 {
            let value = (cell[L_FG], cell[L_BG], cell[L_ATTR]);
            if states.last() != Some(&value) {
                states.push(value);
            }
        }
    }
    assert_eq!(states, expected);
    println!("Format 6 direct: six distinct transitions including color and style, one identical redraw omitted.");
}

// A trial escape followed by count and delta. Escaping a lone 255
// costs two extra bytes. A jump always interrupts the run.
fn repeats(grid: Grid, mut input: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    while !input.is_empty() {
        let delta = input[0];
        let n = if delta == 0 {
            1 + grid.width()
        } else {
            input.iter().take(255).take_while(|&&d| d == delta).count()
        };
        if delta == 255 || (delta != 0 && n > 3) {
            out.extend([255, n as u8, delta]);
        } else {
            out.extend(&input[..n]);
        }
        input = &input[n..];
    }
    out
}

fn expand(grid: Grid, mut input: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    while !input.is_empty() {
        if input[0] == 255 {
            let count = usize::from(input[1]);
            assert!(count > 0 && input[2] != 0);
            out.extend(std::iter::repeat_n(input[2], count));
            input = &input[3..];
        } else {
            let n = if input[0] == 0 { grid.width() + 1 } else { 1 };
            out.extend(&input[..n]);
            input = &input[n..];
        }
    }
    out
}

fn check_repeats() {
    for grid in [
        Grid::new(2, 512),
        Grid::new(513, 512),
        Grid::new(65535, 65535),
    ] {
        for count in [1, 2, 3, 4, 254, 255, 256, 512] {
            let mut body = vec![255, 0];
            grid.encode(255, &mut body);
            body.extend(std::iter::repeat_n(255, count));
            body.push(0);
            grid.encode(0, &mut body);
            body.extend(std::iter::repeat_n(1, count));
            assert_eq!(expand(grid, &repeats(grid, &body)), body);
        }
    }
}
