//! Gate 1 Deterministic Head-to-Head Benchmark:
//! Rust `crates/libth` (`HolderCore` + `ChunkWriter` Zstd) vs.
//! Blood `blood/vt` + `blood/pinot` (`BloodPinotSession` Zstd) across 4 workloads.

use backmux::pinot_blood::{search_pnch008_center_out, BloodPinotSession};
use std::fs;
use std::path::Path;
use std::time::Instant;
use th::pinot::block::BeatOp;
use th::pinot::chunks::{read_chunks, ChunkWriter};
use th::pinot::holder::HolderCore;
use th::pinot::{Codec, BEAT_NS};

#[derive(Clone)]
enum Step {
    Feed(Vec<u8>),
    Resize(u16, u16),
    Silent,
}

struct Workload {
    name: &'static str,
    rows: u16,
    cols: u16,
    steps: Vec<(u64, Step)>,
    needle: &'static str,
}

#[derive(Default)]
struct BenchResult {
    raw_bytes: usize,
    uncompressed_bytes: usize,
    compressed_bytes: usize,
    keyframes: u64,
    spatial_xor: u64,
    spatial_rotate: u64,
    logical_lines: u64,
    glyph_entries: u64,
    mib_per_sec: f64,
}

fn dir_bytes(dir: &Path) -> usize {
    let mut total = 0usize;
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            if let Ok(m) = e.metadata() {
                if m.is_file() {
                    total += m.len() as usize;
                }
            }
        }
    }
    total
}

fn build_workloads() -> Vec<Workload> {
    // 1. Pouring shell / build log (>= 1 MiB of colored compiler output)
    let mut w1 = Vec::new();
    let mut raw1 = 0usize;
    for beat in 1u64..=64 {
        let mut chunk = String::with_capacity(18_000);
        for i in 0..250 {
            let line_no = (beat - 1) * 250 + i;
            if beat == 64 && i == 240 {
                chunk.push_str("\x1b[32m   Compiling\x1b[0m GATE1_BUILD_NEEDLE_42 v0.7.2 (/src/pinot/v8.rs)\r\n");
            } else {
                chunk.push_str(&format!(
                    "\x1b[32m   Compiling\x1b[0m backmux-mod-{:04} v0.7.2 (/workspace/crates/mod_{:02}/src/lib.rs:{})\r\n",
                    line_no % 512,
                    line_no % 32,
                    line_no
                ));
            }
        }
        let b = chunk.into_bytes();
        raw1 += b.len();
        w1.push((beat, Step::Feed(b)));
    }
    assert!(raw1 >= 1_048_576, "Workload 1 must exceed 1 MiB, got {raw1}");

    // 2. In-place \r spinner / progress bar storm at 16 Hz
    let mut w2 = Vec::new();
    let frames = ["|", "/", "-", "\\"];
    w2.push((
        1,
        Step::Feed(b"\x1b[1;36mGATE1_SPINNER_HEADER\x1b[0m\r\n".to_vec()),
    ));
    for beat in 2u64..=120 {
        let pct = ((beat - 2) * 100) / 118;
        let fill = (pct / 2) as usize;
        let bar = format!(
            "\r\x1b[33m{}\x1b[0m [{}{}] {:3}% ({}/118)",
            frames[(beat as usize) % 4],
            "#".repeat(fill),
            "-".repeat(50 - fill),
            pct,
            beat - 1
        );
        w2.push((beat, Step::Feed(bar.into_bytes())));
    }
    w2.push((121, Step::Feed(b"\r\nGATE1_SPINNER_DONE\r\n".to_vec())));

    // 3. Full-screen TUI / alt-screen churn + ScrollMove + wide/combining + ?2026h + resize
    let mut w3 = Vec::new();
    w3.push((1, Step::Feed(b"primary shell before tui\r\n".to_vec())));
    w3.push((
        2,
        Step::Feed(
            b"\x1b[?1049h\x1b[2J\x1b[1;1H\x1b[1;44;37m TUI DASHBOARD \x1b[0m\x1b[2;22r".to_vec(),
        ),
    ));
    for beat in 3u64..=40 {
        let mut s = String::new();
        if beat == 20 {
            // Synchronized output hold (?2026h .. ?2026l): hidden intermediate must not appear
            s.push_str("\x1b[?2026h\x1b[5;1HHIDDEN_MID_FRAME\x1b[5;1HGATE1_TUI_NEEDLE_99 \x1b[0m");
            w3.push((beat, Step::Feed(s.into_bytes())));
            w3.push((beat + 1, Step::Feed(b"\x1b[?2026l".to_vec())));
            continue;
        } else if beat == 21 {
            continue;
        } else if beat == 30 {
            w3.push((beat, Step::Resize(32, 100)));
            continue;
        } else if beat % 5 == 0 {
            // Multi-line ScrollMove inside DECSTBM [2..22]
            s.push_str("\x1b[22;1H\r\n\x1b[32mrow-scroll-a\x1b[0m\r\n\x1b[36mrow-scroll-b\x1b[0m");
        } else {
            // Wide CJK + combining mark + cursor jumps
            s.push_str(&format!(
                "\x1b[{};1H\x1b[38;2;120;200;255mItem {:02} 日本語 cafe\u{0301} status=OK\x1b[0m",
                2 + (beat % 18),
                beat
            ));
        }
        w3.push((beat, Step::Feed(s.into_bytes())));
    }
    w3.push((41, Step::Feed(b"\x1b[?1049lreturned-primary\r\n".to_vec())));

    // 4. Idle / sparse typing (200 beats, 175 completely silent -> 0 B silence)
    let mut w4 = Vec::new();
    let msg = b"echo GATE1_IDLE_TOKEN_7\r\n";
    for beat in 1u64..=200 {
        if beat % 8 == 0 && ((beat / 8) as usize) <= msg.len() {
            let idx = (beat / 8) as usize - 1;
            w4.push((beat, Step::Feed(vec![msg[idx]])));
        } else {
            w4.push((beat, Step::Silent));
        }
    }

    vec![
        Workload { name: "1. Pouring build log (1.1 MiB)", rows: 24, cols: 80, steps: w1, needle: "GATE1_BUILD_NEEDLE_42" },
        Workload { name: "2. \\r spinner / progress storm", rows: 24, cols: 80, steps: w2, needle: "GATE1_SPINNER_DONE" },
        Workload { name: "3. Full-screen TUI / alt-screen", rows: 24, cols: 80, steps: w3, needle: "GATE1_TUI_NEEDLE_99" },
        Workload { name: "4. Idle / sparse typing (175 silent)", rows: 24, cols: 80, steps: w4, needle: "GATE1_IDLE_TOKEN_7" },
    ]
}

fn run_libth(w: &Workload) -> BenchResult {
    let dir = std::env::temp_dir().join(format!(
        "bm_gate1_libth_{}_{}",
        std::process::id(),
        w.name.as_bytes()[0]
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let mut core = HolderCore::new(w.rows, w.cols, Codec::Zstd, ());
    let mut cw = ChunkWriter::new(&dir, 1).unwrap();
    let mut res = BenchResult::default();
    let t0 = Instant::now();
    for (beat, step) in &w.steps {
        match step {
            Step::Feed(b) => {
                res.raw_bytes += b.len();
                core.vt.feed(&mut core.rec, b);
                let _ = core.vt.take_query_replies();
                core.beat_dirty = true;
            }
            Step::Resize(r, c) => {
                core.vt.on_resize(&mut core.rec, *r, *c);
                core.beat_dirty = true;
            }
            Step::Silent => {}
        }
        if let Some(frame) = core.try_commit_beat_at(beat * BEAT_NS) {
            let mut enc = Vec::new();
            frame.encode(&mut enc);
            res.uncompressed_bytes += enc.len();
            if frame.is_keyframe() {
                res.keyframes += 1;
            }
            for op in &frame.ops {
                match op {
                    BeatOp::SpatialXor(_) => res.spatial_xor += 1,
                    BeatOp::SpatialRotate { .. } => res.spatial_rotate += 1,
                    BeatOp::LogicalAppend(ls) => res.logical_lines += ls.len() as u64,
                    BeatOp::LogicalExtend { .. } => res.logical_lines += 1,
                    _ => {}
                }
            }
            cw.append(&core.rec, &frame).unwrap();
        }
    }
    cw.seal().unwrap();
    let secs = t0.elapsed().as_secs_f64().max(1e-6);
    res.glyph_entries = core.rec.glyphs.snapshot().entries.len() as u64;
    res.compressed_bytes = dir_bytes(&dir);
    res.mib_per_sec = (res.raw_bytes as f64 / 1_048_576.0) / secs;
    let _ = fs::remove_dir_all(&dir);
    res
}

fn run_blood(w: &Workload) -> BenchResult {
    let mut sess = BloodPinotSession::new(w.rows, w.cols, true);
    let mut res = BenchResult::default();
    let mut silent_nonzero = 0usize;
    let t0 = Instant::now();
    for (beat, step) in &w.steps {
        match step {
            Step::Feed(b) => {
                res.raw_bytes += b.len();
                sess.feed(b);
            }
            Step::Resize(r, c) => {
                sess.resize(*r, *c);
            }
            Step::Silent => {}
        }
        let emitted = sess.record_beat(*beat);
        if matches!(step, Step::Silent) && emitted != 0 {
            silent_nonzero += 1;
        }
    }
    assert_eq!(silent_nonzero, 0, "Blood must emit 0 B on every silent beat");
    assert!(sess.verify_replay(), "Blood lossless PinotPlayer replay failed on {}", w.name);

    let canon_chunk = sess
        .seal_canonical_chunk(1, 0, 0, 0, u64::MAX, false, false)
        .expect("Blood canonical PNCH008 chunk");
    let secs = t0.elapsed().as_secs_f64().max(1e-6);

    let st = sess.stats();
    res.uncompressed_bytes = st.uncompressed_bytes as usize;
    res.compressed_bytes = canon_chunk.len();
    res.keyframes = st.keyframes;
    res.spatial_xor = st.spatial_xor;
    res.spatial_rotate = st.spatial_rotate;
    res.logical_lines = st.logical_lines;
    res.glyph_entries = st.glyph_entries;
    res.mib_per_sec = (res.raw_bytes as f64 / 1_048_576.0) / secs;

    // Cross-decode verification: confirm crates/libth::chunks::read_chunks decodes Blood's canonical PNCH008!
    let dir = std::env::temp_dir().join(format!(
        "bm_gate1_blood_xdec_{}_{}",
        std::process::id(),
        w.name.as_bytes()[0]
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let ns = u64::from_le_bytes(canon_chunk[24..32].try_into().unwrap());
    let chunk_path = dir.join(format!("0_{ns:x}"));
    fs::write(&chunk_path, &canon_chunk).unwrap();
    let archive = read_chunks(&dir).unwrap_or_else(|e| {
        panic!("libth::read_chunks failed to cross-decode Blood canonical PNCH008 on {}: {e}", w.name)
    });
    assert!(archive.total_beats > 0, "cross-decoded archive must have beats");
    let _ = fs::remove_dir_all(&dir);

    // 1-bit/row/beat center-out search verification on Blood's PNCH008 chunk
    let search_chunk = sess
        .seal_chunk(1, BEAT_NS, 0, 0, 0, false)
        .expect("Blood search PNCH008 chunk");
    let hits = search_pnch008_center_out(&[search_chunk], 0, w.needle, 16);
    assert!(
        !hits.is_empty(),
        "1-bit/row/beat center-out search missed '{}' on {}",
        w.needle,
        w.name
    );

    res
}

#[test]
fn gate1_pinot_head_to_head_benchmark() {
    let workloads = build_workloads();
    println!(
        "\n| Workload | Engine | Raw PTY (B) | Uncomp (B) | Comp Disk (B) | Ratio | KF | XOR | Rot | LogLines | Glyphs | MiB/s |"
    );
    println!("|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|");
    for w in &workloads {
        let lt = run_libth(w);
        let bl = run_blood(w);
        let lt_ratio = lt.raw_bytes as f64 / lt.compressed_bytes.max(1) as f64;
        let bl_ratio = bl.raw_bytes as f64 / bl.compressed_bytes.max(1) as f64;
        println!(
            "| {} | Rust `libth` | {} | {} | {} | {:.1}x | {} | {} | {} | {} | {} | {:.1} |",
            w.name,
            lt.raw_bytes,
            lt.uncompressed_bytes,
            lt.compressed_bytes,
            lt_ratio,
            lt.keyframes,
            lt.spatial_xor,
            lt.spatial_rotate,
            lt.logical_lines,
            lt.glyph_entries,
            lt.mib_per_sec
        );
        println!(
            "| {} | Blood `pinot` | {} | {} | {} | {:.1}x | {} | {} | {} | {} | {} | {:.1} |",
            w.name,
            bl.raw_bytes,
            bl.uncompressed_bytes,
            bl.compressed_bytes,
            bl_ratio,
            bl.keyframes,
            bl.spatial_xor,
            bl.spatial_rotate,
            bl.logical_lines,
            bl.glyph_entries,
            bl.mib_per_sec
        );
    }
}
