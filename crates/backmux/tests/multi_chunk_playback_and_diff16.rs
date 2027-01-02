//! End-to-end regression test for:
//! 1. Multi-chunk `BloodTapCore` + `BloodChunkWriter` rotation (`rotate_before` across
//!    `3,840`-beat 4-minute windows with `>= 64 KiB` chunks AND `split_after` `>= 256 KiB`),
//!    verifying every chunk (`0..N`) opens and seeks start-to-finish (both while live/unsealed
//!    and after `seal()`) with zero `Error::Corrupt` filename/header mismatch.
//! 2. Exact 3-byte signed `i24` 16-beat (`1.0 s`) `<run_dir>.diff16` differential stream and
//!    `bm_blood_ratio_overlay_*` 60fps 1-second-delayed sliding-window C ABI + `±48` clamp peg.

use backmux::pinot_blood_writer::{BloodChunkWriter, BloodTapCore};
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use th::pinot::chunks::{open as open_pinot_dir, read_chunks};
use th::pinot::glyphs::GlyphTable;
use th::pinot::player::PinotPlayer;
use th::pinot::BEAT_NS;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CRatioOverlaySample {
    sec_flt: u64,
    sec_pty: u64,
    min_flt: u64,
    min_pty: u64,
    tot_flt: u64,
    tot_pty: u64,
    sec_ratio_pct: u16,
    min_ratio_pct: u16,
    tot_ratio_pct: u16,
    gauge_subcells: i16,
    has_diff16: u32,
    pad: u32,
}

unsafe extern "C" {
    fn bm_blood_ratio_overlay_new() -> u64;
    fn bm_blood_ratio_overlay_free(h: u64);
    fn bm_blood_ratio_overlay_ingest_chunk(
        h: u64,
        chunk_idx: u32,
        ptr: *const u8,
        len: usize,
    ) -> i32;
    fn bm_blood_ratio_overlay_set_diff16(
        h: u64,
        has_file: bool,
        ptr: *const u8,
        len: usize,
    ) -> i32;
    fn bm_blood_ratio_overlay_sample(
        h: u64,
        rel_ns: u64,
        total_ns: u64,
        out: *mut CRatioOverlaySample,
    ) -> i32;
}

fn unique_temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "backmux_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .unwrap();
    dir
}

#[test]
fn multi_chunk_rotate_and_split_plays_end_to_end_with_exact_diff16_and_60fps_overlay() {
    let tmp = unique_temp_dir("multichunk_diff16");
    let pinot_dir = tmp.join("testpane.pinot");
    let origin: u64 = 0x1815_5cd7_37bd_490a;
    let run_dir = pinot_dir.join(format!("{origin:016x}"));
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&run_dir)
        .unwrap();

    let rows = 40u16;
    let cols = 100u16;
    let mut core = BloodTapCore::new(rows, cols, true);
    let mut writer = BloodChunkWriter::new(&run_dir, origin).expect("open BloodChunkWriter");
    let mut total_pty_bytes: u64 = 0;

    // Helper feeding a unique full-screen 40x100 burst per beat (~4.5 KiB raw pre-Zstd per beat)
    // so raw pre-Zstd chunk size crosses 64 KiB before beat 3840 (triggering `rotate_before`
    // into Chunk 1), crosses 256 KiB inside Window 1 (triggering `split_after` into Chunk 2),
    // and crosses 64 KiB again before beat 7680 (`rotate_before` into Chunk 3).
    let mut feed_burst = |core: &mut BloodTapCore,
                          writer: &mut BloodChunkWriter,
                          beat: u64,
                          marker: &str| {
        let mut buf = Vec::with_capacity(6000);
        buf.extend_from_slice(b"\x1b[H");
        for r in 0..rows {
            let mut line = format!("\x1b[38;5;{}m{marker}_R{r:02}_B{beat:05}_", 16 + ((beat as usize + r as usize * 7) % 200));
            for c in 0..68u64 {
                let ch = (33 + ((beat.wrapping_mul(131) + (r as u64) * 37 + c * 53) % 90)) as u8 as char;
                line.push(ch);
            }
            if r + 1 < rows {
                line.push_str("\x1b[0m\r\n");
            } else {
                line.push_str("\x1b[0m");
            }
            buf.extend_from_slice(line.as_bytes());
        }
        total_pty_bytes += buf.len() as u64;
        core.feed(&buf);
        let (committed_beat, wire) = core
            .try_commit_beat_at(beat * BEAT_NS)
            .expect("expected committed beat");
        assert_eq!(committed_beat, beat);
        writer
            .append(&mut core.sess, beat, rows, cols, &wire)
            .expect("append beat");
    };

    // Window 0 (`0..3840`): 25 full-screen bursts (~110 KiB > 64 KiB) -> `rotate_before` at 3840.
    for i in 0..25u64 {
        let beat = i * 16;
        feed_burst(&mut core, &mut writer, beat, "WIN0_ALPHA");
    }

    // Window 1 (`3840..7680`): first beat crosses 3840 (`rotate_before` -> Chunk 1), then push
    // 75 full-screen bursts (~330 KiB > 256 KiB) to trigger `split_after` -> Chunk 2!
    for i in 0..75u64 {
        let beat = 3840 + i * 16;
        feed_burst(&mut core, &mut writer, beat, "WIN1_SPLIT");
    }

    // Window 1 tail (`5600..7680`): 25 full-screen bursts (~110 KiB > 64 KiB) after split,
    // then cross 7680 (`rotate_before` -> Chunk 3).
    for i in 0..25u64 {
        let beat = 5600 + i * 16;
        feed_burst(&mut core, &mut writer, beat, "WIN1_TAIL");
    }
    for i in 0..6u64 {
        let beat = 7680 + i * 16;
        feed_burst(&mut core, &mut writer, beat, "WIN2_OMEGA");
    }
    let last_beat = 7680 + 5 * 16;

    // 1. BEFORE final seal: verify live/unsealed multi-chunk directory reads cleanly!
    let live_archive = read_chunks(&pinot_dir).expect("live unsealed multi-chunk read_chunks");
    assert!(!live_archive.blocks.is_empty());

    // 2. Seal final chunk and verify chunk files on disk (`>= 4` chunks: 0, 1, 2, 3+).
    writer.seal(&mut core.sess).expect("seal writer");

    let mut chunk_files: Vec<(u32, PathBuf)> = fs::read_dir(&run_dir)
        .unwrap()
        .filter_map(|e| {
            let e = e.ok()?;
            let name = e.file_name().into_string().ok()?;
            let (idx_s, hex_s) = name.split_once('_')?;
            let idx: u32 = idx_s.parse().ok()?;
            u64::from_str_radix(hex_s, 16).ok()?;
            Some((idx, e.path()))
        })
        .collect();
    chunk_files.sort_by_key(|(idx, _)| *idx);
    assert!(
        chunk_files.len() >= 4,
        "expected >= 4 chunks across rotate_before + split_after, got {}",
        chunk_files.len()
    );

    // 3. Full `open_pinot_dir` + `PinotPlayer` seek across Window 0, Window 1, Split tail, and Window 2!
    let (archive, _disk_bytes) =
        open_pinot_dir(&pinot_dir).expect("sealed multi-chunk open_pinot_dir failed");
    let mut player = PinotPlayer::from_archive(archive);
    let ascii = GlyphTable::default();
    let dump_ascii = |pl: &mut PinotPlayer| -> String {
        let view = pl.compose_native();
        let mut s = String::with_capacity(view.screen.data.len());
        for c in &view.screen.data {
            let g = ascii.resolve(c[0]);
            s.push_str(if g.is_empty() { " " } else { g });
        }
        s
    };

    player.seek_beat(0).expect("seek chunk 0");
    let t0 = dump_ascii(&mut player);
    assert!(t0.contains("WIN0_ALPHA"), "chunk 0 screen mismatch: {t0:?}");

    player.seek_beat(3840).expect("seek chunk 1 boundary");
    let t1 = dump_ascii(&mut player);
    assert!(t1.contains("WIN1_SPLIT"), "chunk 1 screen mismatch: {t1:?}");

    player.seek_beat(5600).expect("seek post-split chunk");
    let t2 = dump_ascii(&mut player);
    assert!(t2.contains("WIN1_TAIL"), "post-split screen mismatch: {t2:?}");

    player.seek_beat(last_beat).expect("seek final chunk");
    let t3 = dump_ascii(&mut player);
    assert!(t3.contains("WIN2_OMEGA"), "final chunk screen mismatch: {t3:?}");

    // Reverse seek back to chunk 0 after visiting final chunk!
    player.seek_beat(16).expect("reverse seek chunk 0");
    assert!(dump_ascii(&mut player).contains("WIN0_ALPHA"));

    // 4. Verify `<run_dir>.diff16` + `bm_blood_ratio_overlay_*` exact byte accounting & 60fps lerp!
    let mut diff_os = run_dir.as_os_str().to_os_string();
    diff_os.push(".diff16");
    let diff_path = PathBuf::from(diff_os);
    let diff_bytes = fs::read(&diff_path).expect("read .diff16");
    assert_eq!(diff_bytes.len() % 3, 0, ".diff16 must be packed 3-byte i24 records");
    assert!(!diff_bytes.is_empty());

    unsafe {
        let h = bm_blood_ratio_overlay_new();
        assert_ne!(h, 0);
        for (idx, cpath) in &chunk_files {
            let cbytes = fs::read(cpath).unwrap();
            assert_eq!(
                bm_blood_ratio_overlay_ingest_chunk(h, *idx, cbytes.as_ptr(), cbytes.len()),
                0
            );
        }
        assert_eq!(
            bm_blood_ratio_overlay_set_diff16(h, true, diff_bytes.as_ptr(), diff_bytes.len()),
            0
        );

        let total_ns = last_beat * BEAT_NS;
        let mut end_sample = CRatioOverlaySample::default();
        assert_eq!(
            bm_blood_ratio_overlay_sample(h, total_ns, total_ns, &mut end_sample),
            0
        );
        assert_eq!(end_sample.has_diff16, 1);
        assert_eq!(
            end_sample.tot_pty, total_pty_bytes,
            "3-byte i24 differential + raw pre-Zstd chunks must reconstruct exact PTY byte total!"
        );
        assert!(end_sample.tot_flt > 0);

        // Verify 1-second-delayed 60fps sub-second linear interpolation:
        // [0..1s) holds at 0 waiting for bucket 0; [1.25s, 1.50s, 1.75s] ramps smoothly (1/60th per frame)!
        let mut s_lead = CRatioOverlaySample::default();
        let mut s1250 = CRatioOverlaySample::default();
        let mut s1500 = CRatioOverlaySample::default();
        let mut s1750 = CRatioOverlaySample::default();
        assert_eq!(bm_blood_ratio_overlay_sample(h, 500_000_000, total_ns, &mut s_lead), 0);
        assert_eq!(s_lead.tot_pty, 0, "1-second delay buffer must hold 0 during [0..1s)");
        assert_eq!(bm_blood_ratio_overlay_sample(h, 1_250_000_000, total_ns, &mut s1250), 0);
        assert_eq!(bm_blood_ratio_overlay_sample(h, 1_500_000_000, total_ns, &mut s1500), 0);
        assert_eq!(bm_blood_ratio_overlay_sample(h, 1_750_000_000, total_ns, &mut s1750), 0);
        assert!(
            s1250.tot_pty < s1500.tot_pty && s1500.tot_pty < s1750.tot_pty,
            "expected smooth 1s-delayed 60fps sub-second interpolation: 1.25s={} 1.50s={} 1.75s={}",
            s1250.tot_pty,
            s1500.tot_pty,
            s1750.tot_pty
        );

        // Verify Zero-Center Bipolar Rate-of-Change Delta Gauge (2^block octave velocity):
        // - Steady differential across consecutive 1s intervals (+2000 -> +2000) => 0 (empty center)!
        // - 2x increase (+2000 -> +4000) => -8 (1 full green block)!
        // - 2x decrease (+4000 -> +2000) => +8 (1 full red block)!
        let mut octave_seq = Vec::new();
        for d in [2000i32, 2000i32, 4000i32, 2000i32] {
            let le = d.to_le_bytes();
            octave_seq.extend_from_slice(&le[..3]);
        }
        assert_eq!(
            bm_blood_ratio_overlay_set_diff16(h, true, octave_seq.as_ptr(), octave_seq.len()),
            0
        );
        let mut s_mid_to_steady = CRatioOverlaySample::default();
        let mut s_steady = CRatioOverlaySample::default();
        let mut s_mid_to_up2x = CRatioOverlaySample::default();
        let mut s_up2x = CRatioOverlaySample::default();
        let mut s_zero_cross = CRatioOverlaySample::default();
        let mut s_dn2x = CRatioOverlaySample::default();
        assert_eq!(bm_blood_ratio_overlay_sample(h, 2_500_000_000, total_ns, &mut s_mid_to_steady), 0);
        assert_eq!(bm_blood_ratio_overlay_sample(h, 3_000_000_000, total_ns, &mut s_steady), 0);
        assert_eq!(bm_blood_ratio_overlay_sample(h, 3_500_000_000, total_ns, &mut s_mid_to_up2x), 0);
        assert_eq!(bm_blood_ratio_overlay_sample(h, 4_000_000_000, total_ns, &mut s_up2x), 0);
        assert_eq!(bm_blood_ratio_overlay_sample(h, 4_500_000_000, total_ns, &mut s_zero_cross), 0);
        assert_eq!(bm_blood_ratio_overlay_sample(h, 5_000_000_000, total_ns, &mut s_dn2x), 0);
        assert_eq!(s_mid_to_steady.gauge_subcells, -24, "2.5s must be halfway (-24) from -48 to 0!");
        assert_eq!(s_steady.gauge_subcells, 0, "steady +2000 -> +2000 must center at 0 (at 3.0s = 2.0s + 1s delay)!");
        assert_eq!(s_mid_to_up2x.gauge_subcells, -4, "3.5s must be halfway (-4) from 0 to -8!");
        assert_eq!(s_up2x.gauge_subcells, -8, "2x increase +2000 -> +4000 must deflect -8 (1 green block)!");
        assert_eq!(s_zero_cross.gauge_subcells, 0, "4.5s must cross 0 smoothly halfway from -8 to +8!");
        assert_eq!(s_dn2x.gauge_subcells, 8, "2x decrease +4000 -> +2000 must deflect +8 (1 red block)!");

        // Verify clamp pegging rule: +MAX_I24 (+8,388,607 = [0xFF, 0xFF, 0x7F]) -> solid -48 green,
        // MIN_I24 (-8,388,608 = [0x00, 0x00, 0x80]) -> solid +48 red (settled after 1s delay at t = 2.0s)!
        let clamp_green: [u8; 3] = [0xFF, 0xFF, 0x7F];
        assert_eq!(
            bm_blood_ratio_overlay_set_diff16(h, true, clamp_green.as_ptr(), clamp_green.len()),
            0
        );
        let mut sg = CRatioOverlaySample::default();
        assert_eq!(bm_blood_ratio_overlay_sample(h, 2_000_000_000, total_ns, &mut sg), 0);
        assert_eq!(sg.gauge_subcells, -48, "+MAX_I24 clamp must peg solid -48 green!");

        let clamp_red: [u8; 3] = [0x00, 0x00, 0x80];
        assert_eq!(
            bm_blood_ratio_overlay_set_diff16(h, true, clamp_red.as_ptr(), clamp_red.len()),
            0
        );
        let mut sr = CRatioOverlaySample::default();
        assert_eq!(bm_blood_ratio_overlay_sample(h, 2_000_000_000, total_ns, &mut sr), 0);
        assert_eq!(sr.gauge_subcells, 48, "MIN_I24 clamp must peg solid +48 red!");

        bm_blood_ratio_overlay_free(h);
    }

    let _ = fs::remove_dir_all(&tmp);
}
