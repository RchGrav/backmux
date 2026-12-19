//! Synthetic cursor positions. A grid describes the address space without allocating cells.
#[derive(Clone, Copy, Debug)]
pub struct Grid {
    pub rows: u16,
    pub cols: u16,
}

impl Grid {
    pub fn new(rows: u16, cols: u16) -> Self {
        assert!(rows > 0 && cols > 0);
        Self { rows, cols }
    }

    pub fn cells(self) -> u32 {
        u32::from(self.rows) * u32::from(self.cols)
    }

    pub fn width(self) -> usize {
        match self.cells() {
            ..=65_536 => 2,
            65_537..=16_777_216 => 3,
            _ => 4,
        }
    }

    pub fn index(self, row: u16, col: u16) -> u32 {
        assert!(row < self.rows && col < self.cols);
        u32::from(row) * u32::from(self.cols) + u32::from(col)
    }

    pub fn encode(self, index: u32, out: &mut Vec<u8>) {
        assert!(index < self.cells());
        out.extend_from_slice(&index.to_le_bytes()[..self.width()]);
    }

    pub fn decode(self, bytes: &[u8]) -> Option<(u16, u16)> {
        if bytes.len() != self.width() {
            return None;
        }
        let mut raw = [0; 4];
        raw[..self.width()].copy_from_slice(bytes);
        let index = u32::from_le_bytes(raw);
        let cols = u32::from(self.cols);
        (index < self.cells()).then(|| ((index / cols) as u16, (index % cols) as u16))
    }
}

pub fn run() {
    let mut bytes = Vec::new();
    let mut checked = 0u64;
    for (rows, cols, width) in [
        (1, 1, 2),
        (1, 65535, 2),
        (65535, 1, 2),
        (128, 512, 2),
        (256, 256, 2),
        (135, 480, 2),
        (136, 480, 2),
        (137, 480, 3),
        (128, 513, 3),
        (2, 32769, 3),
        (200, 500, 3),
        (400, 1000, 3),
        (500, 1200, 3),
        (1000, 1000, 3),
        (1000, 2000, 3),
        (2000, 4000, 3),
        (4096, 4096, 3),
        (512, 32768, 3),
        (257, 65281, 4),
        (512, 32769, 4),
        (65535, 65535, 4),
    ] {
        let g = Grid::new(rows, cols);
        assert_eq!(g.width(), width);
        let mut check = |index| {
            bytes.clear();
            g.encode(index, &mut bytes);
            let (r, c) = g.decode(&bytes).unwrap();
            assert_eq!(g.index(r, c), index);
            checked += 1;
        };
        if width <= 3 {
            for i in 0..g.cells() {
                check(i)
            }
        } else {
            for i in [0, 1, 65535, 65536, 16777215, 16777216, g.cells() - 1] {
                check(i)
            }
        }
        assert_eq!(g.decode(&[]), None);
        if u64::from(g.cells()) < 1u64 << (8 * width) {
            assert_eq!(g.decode(&g.cells().to_le_bytes()[..width]), None);
        }
        println!(
            "{rows} rows x {cols} columns, {} cells, {width} bytes",
            g.cells()
        );
    }
    // A resize changes the interpretation of the next address, in either direction.
    let grids = [(128, 512), (400, 1000), (257, 65281), (135, 480)]
        .map(|(rows, cols)| Grid::new(rows, cols));
    bytes.clear();
    for grid in grids {
        grid.encode(grid.cells() - 1, &mut bytes);
    }
    assert_eq!(bytes.len(), 11);
    let mut stream = &bytes[..];
    for grid in grids {
        let (address, tail) = stream.split_at(grid.width());
        assert_eq!(grid.decode(address), Some((grid.rows - 1, grid.cols - 1)));
        stream = tail;
    }
    assert!(stream.is_empty());
    println!("{checked} cursor round trips");
}
