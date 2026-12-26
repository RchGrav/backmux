//! Pinot v7 terminal history verification probe (run via `run.sh`).
use std::path::Path;
use th::pinot::{
    chunks,
    layers::CursorState,
    player::PinotPlayer,
    recorder::PinotRecorder,
    search_pinot::dump_view_text,
    vt::PinotVt,
    Codec,
};

fn verify_spinner_roundtrip() {
    let mut vt = PinotVt::new(16, 80);
    let mut rec = PinotRecorder::new(16, 80, Codec::Zstd);
    let frames = ['|', '/', '-', '\\'];
    let mut expected = Vec::new();
    for beat in 0..12u64 {
        let ch = frames[(beat as usize) % frames.len()];
        vt.feed(&mut rec, format!("\r{ch}").as_bytes());
        if let Some(_f) = rec.commit_beat(beat) {
            expected.push((beat, ch));
        }
    }
    let arch = rec.finish();
    let mut player = PinotPlayer::from_archive(arch);
    for &(beat, ch) in &expected {
        player.seek_beat(beat).unwrap();
        let text = dump_view_text(&player.compose_native(), &player.glyphs);
        assert!(text.starts_with(ch), "beat {beat}: expected {ch}, got {text:?}");
    }
    for &(beat, ch) in expected.iter().rev() {
        player.seek_beat(beat).unwrap();
        let text = dump_view_text(&player.compose_native(), &player.glyphs);
        assert!(text.starts_with(ch), "rev beat {beat}: expected {ch}, got {text:?}");
    }
    println!("Pinot v7 spinner round-trip: {} frames verified forward & backward.", expected.len());
}

fn verify_cursor_defaults() {
    let mut rec = PinotRecorder::new(24, 80, Codec::Stored);
    let mut vt = PinotVt::new(24, 80);
    vt.feed(&mut rec, b"\x1b[?1049h\x1b[3;5HX");
    assert_eq!(
        rec.spatial_curr.cursor,
        CursorState::Spatial { row: 2, col: 5, flags: 3 }
    );
}

fn verify_spin_recording(path: &Path, expected_steps: &[u8]) {
    let (archive, _) = chunks::open(path).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let mut player = PinotPlayer::from_archive(archive);
    let total = player.archive.total_beats;
    let mut seen = Vec::new();
    for beat in 0..=total {
        if player.seek_beat(beat).is_err() {
            continue;
        }
        let text = dump_view_text(&player.compose_native(), &player.glyphs);
        if let Some(&b) = text.as_bytes().first() {
            if b != b' ' && b != b'\n' && seen.last().copied() != Some(b) {
                seen.push(b);
            }
        }
    }
    assert!(
        !seen.is_empty() && seen.iter().all(|b| expected_steps.contains(b)),
        "spin mismatch for {}: seen={:?} expected={:?}",
        path.display(),
        String::from_utf8_lossy(&seen),
        String::from_utf8_lossy(expected_steps)
    );
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() == Some(std::ffi::OsStr::new("--spin")) {
        let path = args.next().expect("recording path");
        let expected = std::fs::read(args.next().expect("expected steps")).unwrap();
        verify_spin_recording(Path::new(&path), &expected);
        return;
    }
    verify_cursor_defaults();
    verify_spinner_roundtrip();
}
