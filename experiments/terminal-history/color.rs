//! Exercise the recorder's palette, including the default and palette slot 255.
use th::rec::{
    chunk::Chunk,
    color_indexed, color_rgb,
    recorder::{CellIn, Recorder},
    L_BG, L_FG,
};
use th::BEAT_NS;

pub fn run() {
    let mut rec = Recorder::new(1, 257, 0);
    let mut states = Vec::new();
    for n in [0u32, 1, 2, 4, 8, 16, 32, 64, 256, 0] {
        let row: Vec<_> = (0u32..=256)
            .map(|i| CellIn {
                text: b"X",
                fg: i,
                bg: if i < n { 257 + (i << 16) } else { 0 },
                ..Default::default()
            })
            .collect();
        let time = states.len() as u64 * BEAT_NS;
        assert!(rec.write(time, 0, 0, &row).unwrap());
        assert!(!rec.write(time, 0, 0, &row).unwrap());
        let frame = rec.frame();
        assert!(frame.screens[0].layers[L_FG].bytes() <= 2 * 257);
        assert!(frame.screens[0].layers[L_BG].bytes() <= 2 * 257);
        for i in 0..=256 {
            let cell = frame.screens[0].cell(i);
            assert_eq!(
                cell[L_FG],
                if i == 0 {
                    0
                } else {
                    color_indexed((i - 1) as u8)
                }
            );
            assert_eq!(
                cell[L_BG],
                if i < n as usize {
                    color_rgb(i as u8, 0, 0)
                } else {
                    0
                }
            );
        }
        states.push(frame.clone());
    }
    rec.finish().unwrap();
    let records = rec.take_chunks();
    assert_eq!(records.len(), 1);
    let chunk = Chunk::parse(&records[0]).unwrap().0;
    for (i, frame) in states.into_iter().enumerate().rev() {
        assert_eq!(chunk.seek(i as u32, None, None).unwrap(), frame);
    }
    println!("Default plus all 256 palette entries, mapped RGB input and reset verified");
}

// Send ANSI color selections through a real PTY and inspect the published beat.
// A reset must restore the default without rewriting previously drawn cells.
pub fn capture(out: &std::path::Path) {
    use th::rec::file::Recording;
    let path = super::playback::capture(
        &out.join("palette"),
        b"\x1b[38;5;196mA\x1b[38;2;255;0;0mB\x1b[39mC\x1b[48;2;12;34;56mD\x1b[49mE\x1b[38;5;255mF\x1b[38;5;0mG",
        false,
    );
    let mut rec = Recording::open(&path).unwrap();
    let end = rec.end_ns().unwrap();
    let frame = rec.seek(end, None).unwrap();
    for (i, (fg, bg)) in [
        (color_indexed(196), 0),
        (color_rgb(255, 0, 0), 0),
        (0, 0),
        (0, color_rgb(12, 34, 56)),
        (0, 0),
        (color_indexed(255), 0),
        (color_indexed(0), 0),
    ]
    .into_iter()
    .enumerate()
    {
        let cell = frame.screens[0].cell(i);
        assert_eq!(rec.text(cell[th::rec::L_GLYPH]).unwrap(), &[b'A' + i as u8]);
        assert_eq!((cell[L_FG], cell[L_BG]), (fg, bg), "PTY color {i}");
    }
    println!("PTY indexed and mapped RGB foreground, background and default resets verified");
}
