//! Repeatable Format 6 (`THK6`) compression vs uncompressed (`STORED`) benchmark.
//!
//! Run with:
//!   cargo run --release --locked -p backmux --example bench_f6_compression
//!
//! Measures identical deterministic workloads across:
//! 1. Idle (168 beats, zero writes after initial frame)
//! 2. Scrolling (5,000 lines of mixed terminal output)
//! 3. Agent transcript (incremental streaming prose, tool blocks, status bar)
//! 4. Full-screen rapid redraws (dense 120x40 TUI updates)
//! 5. Weather / effects (storm raindrops, Braille particles, background tints)

use backmux::th::rec::chunk::{pack, LeadIn};
use backmux::th::rec::file::Recording;
use backmux::th::rec::frame::Frame;
use backmux::th::rec::html::{Export, Theme};
use backmux::th::rec::recorder::{CellIn, Recorder};
use backmux::th::rec::stream::{
    encode_packet, StreamHost, StreamPacket, Subscriber, CAP_INPUT_KEYS, CAP_RESIZE,
};
use backmux::th::BEAT_NS;
use std::time::Instant;

const FILE_MAGIC: &[u8; 8] = b"THREC006";
const INDEX_MAGIC: &[u8; 4] = b"THIX";
const ORIGIN_NS: u64 = 1_700_000_000_000_000_000;

fn cell(ch: &[u8], fg: u32, bg: u32) -> CellIn<'_> {
    CellIn {
        text: ch,
        fg,
        bg,
        attr: 0,
        underline_color: 0,
        link: 0,
    }
}

fn write_line(rec: &mut Recorder, now: u64, row: u16, text: &str, fg: u32, bg: u32) {
    let mut bufs: Vec<[u8; 4]> = Vec::with_capacity(text.len());
    let mut lens: Vec<usize> = Vec::with_capacity(text.len());
    for c in text.chars() {
        let mut b = [0u8; 4];
        let s = c.encode_utf8(&mut b);
        lens.push(s.len());
        bufs.push(b);
    }
    let cells: Vec<CellIn<'_>> = bufs
        .iter()
        .zip(lens.iter())
        .map(|(b, &l)| cell(&b[..l], fg, bg))
        .collect();
    let _ = rec.write(now, row, 0, &cells);
}

fn build_archive(chunks: &[Vec<u8>], end_ns: u64) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(FILE_MAGIC);
    out.extend_from_slice(&ORIGIN_NS.to_le_bytes());
    let mut entries = Vec::with_capacity(chunks.len());
    let mut pos = out.len() as u64;
    for chunk in chunks {
        let l = LeadIn::parse(chunk).expect("valid chunk lead-in");
        entries.push((l.start_ns, pos, l.map));
        out.extend_from_slice(chunk);
        pos += chunk.len() as u64;
    }
    out.extend_from_slice(INDEX_MAGIC);
    for (start_ns, offset, map) in &entries {
        out.extend_from_slice(&start_ns.to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        out.extend_from_slice(&map.to_le_bytes());
    }
    out.extend_from_slice(&end_ns.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    out.extend_from_slice(INDEX_MAGIC);
    out
}

fn wire_bytes_for_chunks(
    rows: u16,
    cols: u16,
    chunks: &[Vec<u8>],
    end_ns: u64,
    zstd_level: Option<i32>,
) -> usize {
    let mut host = StreamHost::new(CAP_INPUT_KEYS | CAP_RESIZE, "bench-host");
    let mut sub = Subscriber::new();
    let rec = Recorder::new(rows, cols, ORIGIN_NS);
    let mut total = 0usize;
    total += encode_packet(&host.hello(&rec), zstd_level)
        .expect("encode hello")
        .len();
    total += encode_packet(&host.bootstrap(&rec, &mut sub), zstd_level)
        .expect("encode bootstrap")
        .len();
    for chunk in chunks {
        host.record_sealed_chunk(chunk).expect("record chunk");
        for p in host.poll_subscriber(&rec, &mut sub).expect("poll") {
            total += encode_packet(&p, zstd_level).expect("encode packet").len();
        }
        host.clear_sealed();
    }
    total += encode_packet(
        &StreamPacket::End {
            end_ns,
            exit_code: 0,
        },
        zstd_level,
    )
    .expect("encode end")
    .len();
    total
}

fn frames_equal(a: &Frame, b: &Frame) -> bool {
    if a.rows != b.rows || a.cols != b.cols || a.active != b.active || a.cursor != b.cursor {
        return false;
    }
    let sa = &a.screens[usize::from(a.active)];
    let sb = &b.screens[usize::from(b.active)];
    let n = usize::from(a.rows) * usize::from(a.cols);
    for i in 0..n {
        if sa.cell(i) != sb.cell(i) {
            return false;
        }
    }
    true
}

fn max_rss_kb() -> i64 {
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) } == 0 {
        #[cfg(target_os = "macos")]
        return ru.ru_maxrss / 1024;
        #[cfg(not(target_os = "macos"))]
        return ru.ru_maxrss;
    }
    0
}

struct ResultRow {
    name: &'static str,
    pty_est_bytes: usize,
    raw_chunk_bytes: usize,
    zstd_chunk_bytes: usize,
    stored_disk_bytes: usize,
    zstd_disk_bytes: usize,
    stored_wire_bytes: usize,
    zstd_wire_bytes: usize,
    record_ms: f64,
    pack_ms: f64,
    stored_seek_us: f64,
    zstd_seek_us: f64,
    parity_ok: bool,
    html_stored_ok: bool,
    chunks: usize,
    samples: usize,
}

fn run_workload<F>(name: &'static str, rows: u16, cols: u16, build: F) -> ResultRow
where
    F: FnOnce(&mut Recorder) -> (usize, u64, Vec<u64>),
{
    let t_rec = Instant::now();
    let mut rec = Recorder::new(rows, cols, ORIGIN_NS);
    let (pty_est_bytes, end_ns, sample_times) = build(&mut rec);
    rec.finish().expect("finish recorder");
    let record_ms = t_rec.elapsed().as_secs_f64() * 1000.0;
    let stored_chunks = rec.take_chunks();
    let raw_chunk_bytes: usize = stored_chunks.iter().map(Vec::len).sum();

    let t_pack = Instant::now();
    let zstd_chunks: Vec<Vec<u8>> = stored_chunks
        .iter()
        .map(|c| pack(c, 3).expect("pack zstd level 3"))
        .collect();
    let pack_ms = t_pack.elapsed().as_secs_f64() * 1000.0;
    let zstd_chunk_bytes: usize = zstd_chunks.iter().map(Vec::len).sum();

    let stored_disk = build_archive(&stored_chunks, end_ns);
    let zstd_disk = build_archive(&zstd_chunks, end_ns);
    let stored_wire_bytes = wire_bytes_for_chunks(rows, cols, &stored_chunks, end_ns, None);
    let zstd_wire_bytes = wire_bytes_for_chunks(rows, cols, &zstd_chunks, end_ns, Some(3));

    let mut r_stored = Recording::from_bytes(stored_disk.clone()).expect("open stored");
    let mut r_zstd = Recording::from_bytes(zstd_disk.clone()).expect("open zstd");

    let mut seek_times = sample_times.clone();
    let mut rev = sample_times.clone();
    rev.reverse();
    seek_times.extend(rev);

    let t_s = Instant::now();
    let mut stored_frames = Vec::with_capacity(seek_times.len());
    for &ts in &seek_times {
        stored_frames.push(r_stored.seek(ts, None).expect("stored seek"));
    }
    let stored_seek_us = t_s.elapsed().as_secs_f64() * 1_000_000.0 / seek_times.len().max(1) as f64;

    let t_z = Instant::now();
    let mut zstd_frames = Vec::with_capacity(seek_times.len());
    for &ts in &seek_times {
        zstd_frames.push(r_zstd.seek(ts, None).expect("zstd seek"));
    }
    let zstd_seek_us = t_z.elapsed().as_secs_f64() * 1_000_000.0 / seek_times.len().max(1) as f64;

    let parity_ok = stored_frames
        .iter()
        .zip(zstd_frames.iter())
        .all(|(a, b)| frames_equal(a, b));

    let mut html_buf = Vec::new();
    let export = Export {
        title: name,
        theme: &Theme::default(),
        range_ns: None,
        level: None,
        page: false,
        crt: false,
        cols: None,
        progress: None,
    };
    let html_stored_ok = r_stored.export_html(&export, &mut html_buf).is_ok() && !html_buf.is_empty();

    ResultRow {
        name,
        pty_est_bytes,
        raw_chunk_bytes,
        zstd_chunk_bytes,
        stored_disk_bytes: stored_disk.len(),
        zstd_disk_bytes: zstd_disk.len(),
        stored_wire_bytes,
        zstd_wire_bytes,
        record_ms,
        pack_ms,
        stored_seek_us,
        zstd_seek_us,
        parity_ok,
        html_stored_ok,
        chunks: stored_chunks.len(),
        samples: seek_times.len(),
    }
}

fn main() {
    let rows = vec![
        run_workload("idle_168_beats", 24, 80, |rec| {
            let line = "ready$ ";
            write_line(rec, ORIGIN_NS, 0, line, 0, 0);
            let _ = rec.cursor(ORIGIN_NS, 0, line.len() as u16);
            let end = ORIGIN_NS + 168 * BEAT_NS;
            (line.len(), end, vec![ORIGIN_NS, end])
        }),
        run_workload("scrolling_5000_lines", 24, 80, |rec| {
            let mut now = ORIGIN_NS;
            let mut pty = 0usize;
            let mut samples = vec![ORIGIN_NS];
            for i in 0..5000u32 {
                rec.begin_change();
                let _ = rec.scroll_rows(now, 0, 23, 1, None);
                let line = format!(
                    "[{i:04}] build worker: compiled module_{} ({} bytes) ok",
                    i % 37,
                    1024 + (i * 97) % 8192
                );
                pty += line.len() + 2;
                write_line(rec, now, 23, &line, 1 + (i % 6) + 1, 0);
                let _ = rec.cursor(now, 23, line.len().min(79) as u16);
                rec.end_change();
                if i % 250 == 0 {
                    samples.push(now);
                }
                now += BEAT_NS / 4;
            }
            samples.push(now);
            (pty, now, samples)
        }),
        run_workload("agent_transcript", 30, 100, |rec| {
            let mut now = ORIGIN_NS;
            let mut pty = 0usize;
            let mut samples = vec![ORIGIN_NS];
            let words = [
                "Inspecting ", "crates/backmux/", "src/api/", "matching ", "session ",
                "timeline ", "recording ", "verified ", "tests ", "passed. ",
            ];
            for turn in 0..250u32 {
                rec.begin_change();
                let _ = rec.scroll_rows(now, 0, 27, 1, None);
                let msg = format!(
                    "turn {turn:03}> {}{}{}{}",
                    words[turn as usize % words.len()],
                    words[(turn as usize + 3) % words.len()],
                    words[(turn as usize + 5) % words.len()],
                    words[(turn as usize + 7) % words.len()],
                );
                pty += msg.len() + 2;
                write_line(rec, now, 27, &msg, 8, 0);
                let status = format!("status: working | turn {turn}/250 | 0 errors");
                pty += status.len();
                write_line(rec, now, 29, &status, 15, 4);
                rec.end_change();
                if turn % 25 == 0 {
                    samples.push(now);
                }
                now += BEAT_NS;
            }
            samples.push(now);
            (pty, now, samples)
        }),
        run_workload("fullscreen_redraw_120x40", 40, 120, |rec| {
            let mut now = ORIGIN_NS;
            let mut pty = 0usize;
            let mut samples = vec![ORIGIN_NS];
            for frame in 0..120u32 {
                rec.begin_change();
                for r in 0..40u16 {
                    let row = format!(
                        "row={r:02} frame={frame:03} | {:<96}",
                        format!(
                            "metrics cpu={}% mem={}MB rate={}/s",
                            (frame + r as u32) % 95,
                            300 + frame * 2,
                            120 + (r as u32 * frame) % 400
                        )
                    );
                    pty += row.len() + 8;
                    let fg = 1 + ((r as u32 + frame) % 7) + 1;
                    let bg = if u32::from(r) == frame % 40 { 239 } else { 0 };
                    write_line(rec, now, r, &row, fg, bg);
                }
                rec.end_change();
                if frame % 15 == 0 {
                    samples.push(now);
                }
                now += BEAT_NS;
            }
            samples.push(now);
            (pty, now, samples)
        }),
        run_workload("weather_fx_storm", 30, 100, |rec| {
            let mut now = ORIGIN_NS;
            let mut pty = 0usize;
            let mut samples = vec![ORIGIN_NS];
            for r in 10..20u16 {
                let d = (r as i32 - 15).unsigned_abs() as u16;
                let n = (12 - d * 2).max(1) as usize;
                let cells: Vec<CellIn<'_>> = (0..n).map(|_| cell("⣿".as_bytes(), 240, 0)).collect();
                let _ = rec.write(now, r, 44 + d, &cells);
            }
            for tick in 0..240u32 {
                rec.begin_change();
                for k in 0..40u32 {
                    let x = ((tick * 13 + k * 29) % 100) as u16;
                    let y = ((tick * 3 + k * 7) % 30) as u16;
                    let g: &[u8] = match (tick + k) % 4 {
                        0 => "⠄".as_bytes(),
                        1 => "⠆".as_bytes(),
                        2 => "⠇".as_bytes(),
                        _ => "⡇".as_bytes(),
                    };
                    let fg = if tick % 30 == 0 { 220 } else { 75 };
                    let bg = if tick % 30 == 0 { 235 } else { 0 };
                    pty += 14;
                    let _ = rec.write(now, y, x, &[cell(g, fg, bg)]);
                }
                rec.end_change();
                if tick % 30 == 0 {
                    samples.push(now);
                }
                now += BEAT_NS / 2;
            }
            samples.push(now);
            (pty, now, samples)
        }),
    ];

    println!("| Workload | PTY est | Raw chunks | Zstd L3 | Ratio | Stored .th6 | Zstd .th6 | Stored wire | Zstd wire | Record ms | Zstd pack ms | Stored seek us | Zstd seek us | Parity | HTML stored |");
    println!("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :---: | :---: |");
    for r in &rows {
        let ratio = if r.zstd_chunk_bytes > 0 {
            r.raw_chunk_bytes as f64 / r.zstd_chunk_bytes as f64
        } else {
            1.0
        };
        println!(
            "| {} | {} | {} | {} | {:.2}x | {} | {} | {} | {} | {:.2} | {:.2} | {:.1} | {:.1} | {} | {} |",
            r.name,
            r.pty_est_bytes,
            r.raw_chunk_bytes,
            r.zstd_chunk_bytes,
            ratio,
            r.stored_disk_bytes,
            r.zstd_disk_bytes,
            r.stored_wire_bytes,
            r.zstd_wire_bytes,
            r.record_ms,
            r.pack_ms,
            r.stored_seek_us,
            r.zstd_seek_us,
            if r.parity_ok { "PASS" } else { "FAIL" },
            if r.html_stored_ok { "PASS" } else { "FAIL" },
        );
        assert!(r.parity_ok, "replay parity failed for {}", r.name);
        assert!(r.html_stored_ok, "HTML export failed for {}", r.name);
    }
    println!(
        "\nPeak RSS: {} KiB ({} chunks/samples verified)",
        max_rss_kb(),
        rows.iter().map(|r| r.chunks + r.samples).sum::<usize>()
    );
}
