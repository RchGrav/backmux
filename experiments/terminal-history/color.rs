//! Synthetic 64-cell keyframes for one foreground or background layer.
type Rgb = [u8; 3];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Color {
    Default,
    Indexed(u8),
    Literal(Rgb),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Plane {
    literal: u64,
    values: [Rgb; 64],
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Layer {
    pen: Color,
    indices: [u8; 64],
    defaults: u64,
    rgb: Option<Box<Plane>>,
    seen: bool,
}

impl Layer {
    fn new() -> Self {
        Self {
            pen: Color::Default,
            indices: [0; 64],
            defaults: u64::MAX,
            rgb: None,
            seen: false,
        }
    }

    fn select(&mut self, pen: Color) {
        if matches!(pen, Color::Literal(_)) {
            self.seen = true;
            self.rgb.get_or_insert_with(|| {
                Box::new(Plane {
                    literal: 0,
                    values: [[0; 3]; 64],
                })
            });
        }
        self.pen = pen;
    }

    fn paint(&mut self, cell: usize) {
        let bit = 1u64 << cell;
        self.defaults &= !bit;
        self.indices[cell] = 0;
        if let Some(rgb) = &mut self.rgb {
            rgb.literal &= !bit;
            rgb.values[cell] = [0; 3];
        }
        match self.pen {
            Color::Default => self.defaults |= bit,
            Color::Indexed(i) => self.indices[cell] = i,
            Color::Literal(value) => {
                let rgb = self.rgb.as_mut().unwrap();
                rgb.literal |= bit;
                rgb.values[cell] = value;
            }
        }
    }

    fn read(&self, cell: usize) -> Color {
        let bit = 1u64 << cell;
        if self.defaults & bit != 0 {
            return Color::Default;
        }
        if let Some(rgb) = &self.rgb {
            if rgb.literal & bit != 0 {
                return Color::Literal(rgb.values[cell]);
            }
        }
        Color::Indexed(self.indices[cell])
    }

    // Each boundary closes one test frame. A quiet frame can still use
    // the previous pen or retain pixels from earlier output.
    fn keyframe(&mut self) -> Vec<u8> {
        if !self.seen
            && !matches!(self.pen, Color::Literal(_))
            && self.rgb.as_ref().is_some_and(|rgb| rgb.literal == 0)
        {
            self.rgb = None;
        }
        self.seen = false;
        let mut out = Vec::from(self.indices);
        out.extend(self.defaults.to_le_bytes());
        out.extend(match self.pen {
            Color::Default => [0; 4],
            Color::Indexed(i) => [1, i, 0, 0],
            Color::Literal([r, g, b]) => [2, r, g, b],
        });
        if let Some(rgb) = &self.rgb {
            out.extend(rgb.literal.to_le_bytes());
            out.extend(rgb.values.as_flattened());
        }
        assert_eq!(Self::restore(&out), *self);
        out
    }

    // The fixture uses the enclosing payload length to identify the RGB plane.
    fn restore(bytes: &[u8]) -> Self {
        let pen = match bytes[72..76] {
            [0, 0, 0, 0] => Color::Default,
            [1, i, 0, 0] => Color::Indexed(i),
            [2, r, g, b] => Color::Literal([r, g, b]),
            _ => panic!("invalid fixture pen"),
        };
        let rgb = match bytes.len() {
            76 => None,
            276 => Some(Box::new(Plane {
                literal: u64::from_le_bytes(bytes[76..84].try_into().unwrap()),
                values: std::array::from_fn(|i| bytes[84 + 3 * i..87 + 3 * i].try_into().unwrap()),
            })),
            _ => panic!("invalid fixture size"),
        };
        Self {
            pen,
            indices: bytes[..64].try_into().unwrap(),
            defaults: u64::from_le_bytes(bytes[64..72].try_into().unwrap()),
            rgb,
            seen: false,
        }
    }
}

#[derive(Default)]
struct Fixture {
    pending: Vec<u8>,
}

// Only the synthetic semicolon-separated SGR fixtures below. Production
// capture should consume color selections from the terminal parser.
impl Fixture {
    fn feed(&mut self, bytes: &[u8], fg: &mut Layer, bg: &mut Layer) {
        for &b in bytes {
            self.pending.push(b);
            if b != b'm' {
                continue;
            }
            let seq = std::str::from_utf8(&self.pending).unwrap();
            let fields: Vec<u8> = seq
                .strip_prefix("\x1b[")
                .unwrap()
                .strip_suffix('m')
                .unwrap()
                .split(';')
                .map(|v| v.parse().unwrap())
                .collect();
            let layer = match fields[0] {
                38 | 39 => &mut *fg,
                48 | 49 => &mut *bg,
                _ => panic!("unsupported fixture"),
            };
            layer.select(match fields[..] {
                [38 | 48, 2, r, g, b] => Color::Literal([r, g, b]),
                [38 | 48, 5, i] => Color::Indexed(i),
                [39 | 49] => Color::Default,
                _ => panic!("unsupported fixture"),
            });
            self.pending.clear();
        }
    }
}

pub fn run() {
    occupancy();
    let (mut fg, mut bg) = (Layer::new(), Layer::new());
    let mut input = Fixture::default();
    for i in 0..=255 {
        fg.select(Color::Indexed(i));
        fg.paint(0);
        assert_eq!(fg.read(0), Color::Indexed(i));
    }
    input.feed(b"\x1b[38;5;196m", &mut fg, &mut bg);
    fg.paint(0);
    assert_eq!(fg.keyframe().len(), 76);
    input.feed(b"\x1b[38;2;255;0;0", &mut fg, &mut bg);
    assert!(fg.rgb.is_none());
    input.feed(b"m", &mut fg, &mut bg);
    assert!(fg.rgb.is_some() && bg.rgb.is_none());
    assert_eq!(fg.read(0), Color::Indexed(196));
    let selected = fg.keyframe();
    assert_eq!(selected.len(), 276);
    fg = Layer::restore(&selected);
    assert_eq!(fg.keyframe(), selected);
    fg.paint(0);
    assert_eq!(fg.read(0), Color::Literal([255, 0, 0]));
    let red = fg.keyframe();
    input.feed(
        b"\x1b[38;2;255;0;0m\x1b[39m\x1b[48;2;12;34;56m",
        &mut fg,
        &mut bg,
    );
    bg.paint(63);
    assert_eq!(fg.keyframe().len(), 276);
    assert_eq!(fg.keyframe().len(), 276);
    fg.paint(0);
    assert_eq!(fg.keyframe().len(), 76);
    assert_eq!(bg.keyframe().len(), 276);
    assert_eq!(bg.read(63), Color::Literal([12, 34, 56]));
    input.feed(b"\x1b[49m", &mut fg, &mut bg);
    bg.paint(63);
    assert_eq!(bg.keyframe().len(), 76);
    // The sequence alone must trigger capture even when immediately reset.
    input.feed(b"\x1b[38;2;255;0;0m\x1b[39m", &mut fg, &mut bg);
    assert_eq!(fg.keyframe().len(), 276);
    assert_eq!(fg.keyframe().len(), 76);
    assert_eq!(Layer::restore(&red).read(0), Color::Literal([255, 0, 0]));
    println!("64-cell color layer, 76 bytes indexed, 276 bytes with RGB. Sequence detection, retention, release and keyframe restore passed.");
}

// Keep the full plane in memory. On disk, try storing one RGB triple for
// each set bit. A present, empty mask still records a sequence-only frame.
fn sparse(layer: &Layer, dense: &[u8]) -> Vec<u8> {
    let Some(plane) = &layer.rgb else {
        return dense.to_vec();
    };
    let mut bytes = dense[..84].to_vec();
    for i in 0..64 {
        if plane.literal & (1 << i) != 0 {
            bytes.extend(plane.values[i]);
        }
    }
    bytes
}

fn expand(bytes: &[u8]) -> Layer {
    if bytes.len() == 76 {
        return Layer::restore(bytes);
    }
    let mask = u64::from_le_bytes(bytes[76..84].try_into().unwrap());
    let mut triples = bytes[84..].chunks_exact(3);
    let mut dense = bytes[..84].to_vec();
    for i in 0..64 {
        dense.extend(if mask & (1 << i) == 0 {
            &[0; 3]
        } else {
            triples.next().unwrap()
        });
    }
    assert!(triples.next().is_none() && triples.remainder().is_empty());
    Layer::restore(&dense)
}

fn occupancy() {
    for count in [0, 1, 8, 32, 64] {
        let mut base = vec![];
        let mut compact = vec![];
        let mut layer = Layer::new();
        for frame in 0..64u8 {
            // Hold the other cells at indexed values, including palette entry zero.
            for i in 0..64 {
                layer.select(Color::Indexed(i as u8));
                layer.paint(i);
            }
            for i in 0..count {
                layer.select(Color::Literal([frame, i as u8, frame ^ i as u8]));
                layer.paint((i * 17 + frame as usize) % 64);
            }
            // Trigger the plane even in the zero-painted-cell workload.
            layer.select(Color::Literal([0; 3]));
            layer.select(Color::Default);
            let full = layer.keyframe();
            let packed = sparse(&layer, &full);
            assert_eq!(packed.len(), 84 + 3 * count);
            assert_eq!(expand(&packed), layer);
            base.extend(full);
            compact.extend(packed);
        }
        super::sizes(&format!("RGB {count}/64 dense"), base);
        super::sizes(&format!("RGB {count}/64 sparse"), compact);
    }
}
