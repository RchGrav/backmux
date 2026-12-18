//! Play the measured PTY recording with a virtual clock. A complete tick
//! sequence is required even when the child exited inside its first beat.
use std::path::Path;
use th::rec::native_player::{NativePlayer, PlayerConfig};
use th::{
    io::FileStorage,
    reader::{Reader, SeekTier},
    BEAT_NS,
};

pub fn verify(path: &Path, expected: &[u8]) {
    let config = PlayerConfig {
        initial_speed: 0.001,
        filter_enabled: false,
        ..Default::default()
    };
    let mut player = NativePlayer::open_files(path, None, config).unwrap();
    let mut reader = Reader::open(FileStorage::new(
        std::fs::File::open(path.with_extension("thst")).unwrap(),
    ))
    .unwrap();
    let pos = reader
        .position(reader.committed_through_ns(), SeekTier::Beat)
        .unwrap();
    let span = reader.span(pos.span_id).unwrap();
    player.seek_ns(span.start_ns).unwrap();
    let mut seen = Vec::new();
    while player.is_playing() {
        let before = player.position_ns();
        // A screen span can begin partway through a beat. Allow at
        // least two display frames per write within the available time.
        let beat = reader.beat_start(before).unwrap();
        let end = span.end_ns.min(beat + BEAT_NS);
        let interval = end - span.start_ns.max(beat);
        let step = (interval / 3072).clamp(1, 16_666).min(end - before);
        player.tick(step * 1000).unwrap();
        assert!(player.position_ns() > before);
        let state = player.state();
        let cell = state.cell(state.active_buffer(), 0, 0).unwrap();
        let g = cell.text.first().copied().unwrap_or(b' ');
        if (!seen.is_empty() || g != b' ') && seen.last() != Some(&g) {
            seen.push(g);
        }
    }
    assert_eq!(seen.len(), expected.len(), "spinner steps in {path:?}");
    assert_eq!(seen, expected);
    eprintln!("{} ordered spinner steps verified at 0.001x", seen.len());
}
