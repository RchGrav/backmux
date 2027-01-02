//! Bomgar-style outbound `ws://` / `wss://` holder backchannel (`run_wss_holder`).
//!
//! Reconnects automatically on drops, spools every offline beat/block/scrollback
//! into `SpoolDir`, replays pending `DN_SPOOL_CHUNK` frames on reconnect, prunes
//! only `<= confirmed_offset` on `CTRL_SPOOL_ACK`, and honors `CTRL_TOMBSTONE_REAP`.

pub use super::ws_proto::{WsConn, WsConnectError, WsStream, WsUrl};

use super::hooks::BackmuxHolderHooks;
use crate::pinot_blood_writer::{BloodChunkWriter, BloodTapCore};
use crate::vault::mask::MaskStream;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use th::pinot::holder::HolderCore;
use th::pinot::hooks::HolderHooks;
use th::pinot::input_encode::MouseDragState;
use th::pinot::live_seek::seek_recorder_tick;
use th::pinot::pty_unix::PtyChild;
use th::pinot::spool::{SpoolChunk, SpoolDir};
use th::pinot::wire::{caps, DnEvent, TimedFrameKind, WireFrame};
use th::pinot::wire_frag::WireReassembler;
use th::pinot::{Codec, Tick, BEAT_NS};

/// Configuration for the Bomgar-style outbound `ws://` / `wss://` holder.
#[derive(Clone, Debug)]
pub struct WssHolderConfig {
    pub url: String,
    pub token: String,
    pub ca_cert: Option<PathBuf>,
    pub spool_dir: PathBuf,
    pub out_path: Option<PathBuf>,
    pub command: Vec<String>,
    pub rows: u16,
    pub cols: u16,
    pub codec: Codec,
}

/// Run the unified `th::pinot` holder connected outbound to a Backmux Hub
/// over `ws://` or `wss://` with persistent local `PNK2`/`PNLG`/`PNUN` spooling,
/// reconnect replay, monotonic `CTRL_SPOOL_ACK` pruning, and `CTRL_TOMBSTONE_REAP`.
pub fn run_wss_holder(cfg: &WssHolderConfig, mut hooks: BackmuxHolderHooks) -> io::Result<i32> {
    let mut local_blood = cfg
        .out_path
        .as_deref()
        .map(|p| Ok::<_, io::Error>((BloodChunkWriter::create(p)?, BloodTapCore::new(cfg.rows, cfg.cols, true))))
        .transpose()?;
    let child = PtyChild::spawn(&cfg.command, cfg.rows, cfg.cols)?;
    let mut spool = SpoolDir::open_or_create(&cfg.spool_dir, cfg.rows, cfg.cols, cfg.codec)?;
    let tombstone_flag = hooks.tombstone_flag();
    let mut mask_stream = hooks.take_mask_stream();
    let mut core = HolderCore::new(cfg.rows, cfg.cols, cfg.codec, hooks);

    let mut ws: Option<WsConn> = None;
    let mut backoff = Duration::from_millis(200);
    let mut next_dial = Instant::now();
    let mut beat_deadline: Option<Instant> = None;
    let mut last_sealed = 0usize;
    let mut last_lg_gen = 0u64;
    let mut last_un_gen = 0u64;
    let mut last_cur_records = 0usize;
    let mut last_cur_block_idx = 0u32;
    let mut buf = [0u8; 8192];
    let mut exit_code = 0i32;
    let mut tombstoned = false;
    let mut scroll_up = 0usize;
    let mut drag = MouseDragState::default();
    let mut next_frag_id = 1u32;
    let mut reasm = WireReassembler::new();
    let mut ws_rx = Vec::<u8>::new();
    let ctrl_caps = caps::ROLE_CONTROL | caps::WANT_MOUSE_OVERLAY | caps::WANT_SUBBEAT;

    loop {
        if let Some(code) = child.try_wait() {
            exit_code = code;
            break;
        }
        // Dial outbound hub when disconnected and backoff expired.
        if ws.is_none() && Instant::now() >= next_dial {
            match WsConn::connect(&cfg.url, &cfg.token, cfg.ca_cert.as_deref()) {
                Ok(mut conn) => {
                    let _ = conn.set_nonblocking(true);
                    let mut ok = true;
                    let boot = [
                        WireFrame::Welcome(core.welcome()),
                        core.timed_resync_frame(TimedFrameKind::LiveResync),
                    ];
                    for bf in &boot {
                        if send_wire(&mut conn, bf, &mut next_frag_id).is_err() {
                            ok = false;
                            break;
                        }
                    }
                    if ok {
                        if let Ok(pending) = spool.pending_since(spool.confirmed_offset()) {
                            for ch in pending {
                                if send_wire(&mut conn, &spool_wire(ch), &mut next_frag_id).is_err() {
                                    ok = false;
                                    break;
                                }
                            }
                        }
                    }
                    if ok {
                        ws = Some(conn);
                        ws_rx.clear();
                        reasm.reset();
                        backoff = Duration::from_millis(200);
                    } else {
                        next_dial = Instant::now() + backoff;
                        backoff = (backoff * 2).min(Duration::from_secs(5));
                    }
                }
                Err(WsConnectError::AuthRejected(code)) => {
                    child.signal(libc::SIGTERM);
                    let _ = child.try_wait();
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        format!("hub rejected holder token (HTTP {code})"),
                    ));
                }
                Err(_) => {
                    next_dial = Instant::now() + backoff;
                    backoff = (backoff * 2).min(Duration::from_secs(5));
                }
            }
        }

        // Service incoming hub/controller frames.
        if let Some(conn) = ws.as_mut() {
            let mut dropped = false;
            loop {
                match conn.try_recv_binary() {
                    Ok(Some(raw)) => {
                        ws_rx.extend_from_slice(&raw);
                        loop {
                            let frame = match reasm.decode_next(&mut ws_rx) {
                                Ok(Some(f)) => f,
                                Ok(None) => break,
                                Err(_) => {
                                    dropped = true;
                                    break;
                                }
                            };
                            let res = core.handle_client_frame_with_drag(ctrl_caps, &mut scroll_up, &mut drag, frame);
                            if let Some((r, c, x, y)) = res.resize {
                                child.resize(r, c, x, y);
                                if let Some((_, tap)) = &mut local_blood {
                                    tap.resize(r, c);
                                }
                            }
                            if let Some(sig) = res.signal {
                                child.signal(i32::from(sig));
                            }
                            if let Some(off) = res.spool_ack {
                                let _ = spool.ack_durable(off);
                            }
                            if res.tombstone_reap.is_some() {
                                tombstoned = true;
                                tombstone_flag.store(true, std::sync::atomic::Ordering::SeqCst);
                                break;
                            }
                            if let Some(tick) = res.seek {
                                if let Ok(sf) = seek_recorder_tick(&core.rec, Tick(tick)) {
                                    let _ = send_wire(conn, &WireFrame::Dict(sf.dict_bytes), &mut next_frag_id);
                                    let _ = send_wire(conn, &WireFrame::Frame(sf.frame_bytes), &mut next_frag_id);
                                }
                            }
                            if res.live {
                                let [_, d, kf] = core.bootstrap_frames();
                                let _ = send_wire(conn, &d, &mut next_frag_id);
                                let _ = send_wire(conn, &kf, &mut next_frag_id);
                            }
                            if let Some((slot, before, count)) = res.history {
                                let _ = send_wire(conn, &core.history_frame(slot, before, count), &mut next_frag_id);
                            }
                            core.input_ring.flush_with(|chunk| child.write_nonblocking(chunk));
                            if core.needs_beat_timer() && beat_deadline.is_none() {
                                beat_deadline = Some(Instant::now() + Duration::from_nanos(BEAT_NS));
                            }
                        }
                        if tombstoned {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(_) => {
                        dropped = true;
                        break;
                    }
                }
            }
            if dropped {
                ws = None;
                ws_rx.clear();
                reasm.reset();
                next_dial = Instant::now() + backoff;
                backoff = (backoff * 2).min(Duration::from_secs(5));
            }
        }
        if tombstoned {
            child.signal(libc::SIGTERM);
            std::thread::sleep(Duration::from_millis(80));
            if child.try_wait().is_none() {
                child.signal(libc::SIGKILL);
                let _ = child.try_wait();
            }
            exit_code = 143;
            break;
        }

        // Block on PTY fd + connected WS fd (+ beat/reconnect deadline only when armed).
        let now = Instant::now();
        let next_dl = match (beat_deadline, if ws.is_none() { Some(next_dial) } else { None }) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let timeout_ms: i32 = match next_dl {
            Some(dl) => dl.saturating_duration_since(now).as_millis().clamp(1, i32::MAX as u128) as i32,
            None => -1,
        };
        let mut fds = [
            libc::pollfd {
                fd: child.master,
                events: libc::POLLIN | if core.input_ring.needs_pollout() { libc::POLLOUT } else { 0 },
                revents: 0,
            },
            libc::pollfd {
                fd: ws.as_ref().map_or(-1, WsConn::raw_fd),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let nfds = if ws.is_some() { 2 } else { 1 };
        let _ = unsafe { libc::poll(fds.as_mut_ptr(), nfds, timeout_ms) };
        if (fds[0].revents & libc::POLLOUT) != 0 {
            core.input_ring.flush_with(|chunk| child.write_nonblocking(chunk));
        }
        if (fds[0].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) != 0 {
            match child.read_nonblocking(&mut buf) {
                Ok(None) => {
                    exit_code = child.wait_exit();
                    break;
                }
                Ok(Some(0)) => {}
                Ok(Some(n)) => {
                    feed_masked(&mut mask_stream, &mut core, &mut local_blood, &buf[..n]);
                    let need_beat = core.needs_beat_timer()
                        || local_blood.as_ref().is_some_and(|(_, tap)| tap.needs_beat_timer());
                    if need_beat && beat_deadline.is_none() {
                        beat_deadline = Some(Instant::now() + Duration::from_nanos(BEAT_NS));
                    }
                    core.input_ring.flush_with(|chunk| child.write_nonblocking(chunk));
                }
                Err(_) => break,
            }
        }
        while let Some(queued) = core.hooks.poll_queued_input() {
            let _ = core.input_ring.enqueue(&queued);
        }
        core.input_ring.flush_with(|chunk| child.write_nonblocking(chunk));

        // Commit beat & spool sealed blocks/scrollback (even while disconnected!).
        if beat_deadline.is_some_and(|dl| Instant::now() >= dl) {
            if let Some(rec) = core.try_commit_beat() {
                let mut enc = Vec::new();
                rec.encode(&mut enc);
                let tf = core.timed_live_frame(core.rec.beat, enc);
                if let Some(conn) = ws.as_mut() {
                    if send_wire(conn, &tf, &mut next_frag_id).is_err() {
                        ws = None;
                        ws_rx.clear();
                        reasm.reset();
                        next_dial = Instant::now() + backoff;
                    }
                }
            }
            if let Some((w, tap)) = &mut local_blood {
                if let Some((b, wire)) = tap.try_commit_beat() {
                    w.append(&mut tap.sess, b, tap.rows, tap.cols, &wire)?;
                }
            }
            let mut sync_st = SpoolSyncState {
                last_sealed: &mut last_sealed,
                last_lg_gen: &mut last_lg_gen,
                last_un_gen: &mut last_un_gen,
                last_cur_records: &mut last_cur_records,
                last_cur_block_idx: &mut last_cur_block_idx,
            };
            let frames = spool_sync(&core, &mut spool, &mut sync_st, ws.is_none());
            flush_spool_ws(&mut ws, frames, &mut next_frag_id);
            let need_beat = core.needs_beat_timer()
                || local_blood.as_ref().is_some_and(|(_, tap)| tap.needs_beat_timer());
            beat_deadline = if need_beat {
                beat_deadline.map(|dl| dl + Duration::from_nanos(BEAT_NS))
            } else {
                None
            };
        }
    }

    // Drain any final child PTY bytes before committing & spooling the last beat.
    drain_pty_final_masked(&child, &mut mask_stream, &mut core, &mut local_blood);
    core.vt.finish(&mut core.rec);
    if let Some(rec) = core.try_commit_beat() {
        let mut enc = Vec::new();
        rec.encode(&mut enc);
        let tf = core.timed_live_frame(core.rec.beat, enc);
        if let Some(conn) = ws.as_mut() {
            let _ = send_wire(conn, &tf, &mut next_frag_id);
        }
    }
    if let Some((mut w, mut tap)) = local_blood {
        tap.finish_eof();
        if let Some((b, wire)) = tap.try_commit_beat() {
            w.append(&mut tap.sess, b, tap.rows, tap.cols, &wire)?;
        }
        w.seal(&mut tap.sess)?;
    }
    if tombstoned {
        let _ = std::fs::remove_dir_all(spool.dir());
    } else {
        let mut sync_st = SpoolSyncState {
            last_sealed: &mut last_sealed,
            last_lg_gen: &mut last_lg_gen,
            last_un_gen: &mut last_un_gen,
            last_cur_records: &mut last_cur_records,
            last_cur_block_idx: &mut last_cur_block_idx,
        };
        let frames = spool_sync(&core, &mut spool, &mut sync_st, true);
        flush_spool_ws(&mut ws, frames, &mut next_frag_id);
    }
    core.hooks.on_child_exit(exit_code);
    if let Some(conn) = ws.as_mut() {
        let _ = send_wire(conn, &WireFrame::Event(DnEvent::ChildExit(exit_code)), &mut next_frag_id);
        conn.send_close();
    }
    Ok(exit_code)
}

fn feed_masked(
    mask_stream: &mut Option<MaskStream>,
    core: &mut HolderCore<BackmuxHolderHooks>,
    local_blood: &mut Option<(BloodChunkWriter, BloodTapCore)>,
    raw: &[u8],
) {
    if raw.is_empty() {
        return;
    }
    if let Some(ms) = mask_stream.as_mut() {
        let masked = ms.push(raw);
        if !masked.is_empty() {
            core.on_pty_output(&masked);
            if let Some((_, tap)) = local_blood.as_mut() {
                tap.feed(&masked);
            }
        }
    } else {
        core.on_pty_output(raw);
        if let Some((_, tap)) = local_blood.as_mut() {
            tap.feed(raw);
        }
    }
}

fn drain_pty_final_masked(
    child: &PtyChild,
    mask_stream: &mut Option<MaskStream>,
    core: &mut HolderCore<BackmuxHolderHooks>,
    local_blood: &mut Option<(BloodChunkWriter, BloodTapCore)>,
) {
    let mut buf = [0u8; 8192];
    loop {
        match child.read_nonblocking(&mut buf) {
            Ok(Some(n)) if n > 0 => feed_masked(mask_stream, core, local_blood, &buf[..n]),
            _ => break,
        }
    }
    if let Some(ms) = mask_stream.as_mut() {
        let tail = ms.finish();
        if !tail.is_empty() {
            core.on_pty_output(&tail);
            if let Some((_, tap)) = local_blood.as_mut() {
                tap.feed(&tail);
            }
        }
    }
}

fn send_wire(conn: &mut WsConn, frame: &WireFrame, next_frag_id: &mut u32) -> io::Result<()> {
    for pkt in frame.encode_packets(next_frag_id) {
        conn.send_binary(&pkt)?;
    }
    Ok(())
}

fn spool_wire(ch: SpoolChunk) -> WireFrame {
    WireFrame::SpoolChunk {
        offset: ch.offset,
        kind: ch.kind as u8,
        data: ch.data,
    }
}

fn flush_spool_ws(ws: &mut Option<WsConn>, frames: Vec<WireFrame>, next_frag_id: &mut u32) {
    if let Some(conn) = ws.as_mut() {
        for f in frames {
            if send_wire(conn, &f, next_frag_id).is_err() {
                *ws = None;
                break;
            }
        }
    }
}

struct SpoolSyncState<'a> {
    last_sealed: &'a mut usize,
    last_lg_gen: &'a mut u64,
    last_un_gen: &'a mut u64,
    last_cur_records: &'a mut usize,
    last_cur_block_idx: &'a mut u32,
}

fn spool_sync(
    core: &HolderCore<BackmuxHolderHooks>,
    spool: &mut SpoolDir,
    st: &mut SpoolSyncState<'_>,
    include_current: bool,
) -> Vec<WireFrame> {
    let mut frames = Vec::new();
    let sealed = core.rec.sealed_block_count();
    let cur_lg = core.rec.logical_generation();
    let cur_un = core.rec.undo_generation();
    let cur_blk = core.rec.current_block();
    let cur_recs = cur_blk.records.len();

    while *st.last_sealed < sealed {
        if let Some(blk) = core.rec.sealed_block(*st.last_sealed) {
            match spool.append_seal(Some(blk), &core.rec.logical, &core.rec.undo) {
                Ok(ch) => {
                    frames.push(spool_wire(ch));
                    *st.last_lg_gen = cur_lg;
                    *st.last_un_gen = cur_un;
                    *st.last_sealed += 1;
                }
                Err(_) => return frames,
            }
        } else {
            *st.last_sealed += 1;
        }
    }
    let arenas_dirty = cur_lg != *st.last_lg_gen || cur_un != *st.last_un_gen;
    let cur_changed = cur_blk.block_index != *st.last_cur_block_idx || cur_recs > *st.last_cur_records;
    let has_cur = include_current && cur_recs > 0 && (cur_changed || arenas_dirty);
    if has_cur || arenas_dirty {
        let blk = (cur_recs > 0).then_some(cur_blk);
        if let Ok(ch) = spool.append_seal(blk, &core.rec.logical, &core.rec.undo) {
            frames.push(spool_wire(ch));
            *st.last_lg_gen = cur_lg;
            *st.last_un_gen = cur_un;
            if blk.is_some() {
                *st.last_cur_block_idx = cur_blk.block_index;
                *st.last_cur_records = cur_recs;
            }
        }
    }
    frames
}
