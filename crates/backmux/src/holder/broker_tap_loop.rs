//! Background observer socket reactor loop (`run_tap_loop`) for `BrokerTap`.

use super::broker_tap::{TapClient, MAX_TAP_CLIENTS};
use super::broker_tap_queue::{drain_pipe, TapAction, TapEvent, TapShared, MAX_BLOOD_CHUNKS};
use super::broker_tap_size::{
    broadcast_size_committed, broadcast_size_state, deliver_result, handle_legacy_ctrl_resize,
    on_client_handshake, try_consume_size_ctrl, TapSizeTracker,
};
use crate::pinot_blood::BloodPinotSession;
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixListener;
use std::sync::{atomic::Ordering, Arc};
use std::time::{Duration, Instant};
use th::pinot::chunks::ChunkWriter;
use th::pinot::holder::HolderCore;
use th::pinot::input_encode::MouseDragState;
use th::pinot::live_seek::seek_recorder_tick;
use th::pinot::pty_unix::set_nonblocking;
use th::pinot::wire::{caps, decode_handshake, DnEvent, TimedFrameKind, WireFrame};
use th::pinot::wire_frag::WireReassembler;
use th::pinot::{Codec, Tick, BEAT_NS};

fn feed_observer_bytes(core: &mut HolderCore<()>, bytes: &[u8], is_pty: bool) {
    if is_pty {
        core.vt.feed(&mut core.rec, bytes);
    } else {
        let mut start = 0usize;
        for (i, &b) in bytes.iter().enumerate() {
            if b == b'\n' {
                if i > start {
                    core.vt.feed(&mut core.rec, &bytes[start..i]);
                }
                core.vt.feed(&mut core.rec, b"\r\n");
                start = i + 1;
            }
        }
        if start < bytes.len() {
            core.vt.feed(&mut core.rec, &bytes[start..]);
        }
    }
    let _ = core.vt.take_query_replies();
    core.beat_dirty = true;
}

pub(super) fn run_tap_loop(
    listener: Option<UnixListener>,
    wake_rd: i32,
    shared: Arc<TapShared>,
    rows: u16,
    cols: u16,
    is_pty: bool,
) {
    let mut core = HolderCore::new(rows, cols, Codec::Stored, ());
    let mut blood_pinot = BloodPinotSession::new(rows, cols, is_pty);
    let mut blood_chunk_idx = 0u32;
    let mut writer = None;
    let mut failed = false;
    let mut clients: Vec<TapClient> = Vec::new();
    let mut tracker = TapSizeTracker::default();
    let mut beat_deadline: Option<Instant> = None;
    let mut buf = [0u8; 8192];

    loop {
        let mut stop = false;
        for ev in shared.take_events() {
            shared.consumed();
            match ev {
                TapEvent::Output(bytes) => {
                    if beat_deadline.is_some_and(|dl| Instant::now() >= dl) {
                        failed |= !publish(
                            &mut core,
                            &mut blood_pinot,
                            &mut blood_chunk_idx,
                            &shared,
                            &mut clients,
                            &mut writer,
                        );
                        beat_deadline = None;
                    }
                    blood_pinot.feed(&bytes);
                    feed_observer_bytes(&mut core, &bytes, is_pty);
                    if core.needs_beat_timer() && beat_deadline.is_none() {
                        beat_deadline = Some(Instant::now() + Duration::from_nanos(BEAT_NS));
                    }
                }
                TapEvent::Pointer(events) => {
                    if beat_deadline.is_some_and(|dl| Instant::now() >= dl) {
                        failed |= !publish(
                            &mut core,
                            &mut blood_pinot,
                            &mut blood_chunk_idx,
                            &shared,
                            &mut clients,
                            &mut writer,
                        );
                        beat_deadline = None;
                    }
                    for ev in events {
                        core.rec.push_mouse(ev);
                    }
                    core.beat_dirty = true;
                    if core.needs_beat_timer() && beat_deadline.is_none() {
                        beat_deadline = Some(Instant::now() + Duration::from_nanos(BEAT_NS));
                    }
                }
                TapEvent::Resize(r, c) => {
                    if th::pinot::valid_terminal_size(r, c) {
                        if beat_deadline.is_some_and(|dl| Instant::now() >= dl) {
                            failed |= !publish(
                                &mut core,
                                &mut blood_pinot,
                                &mut blood_chunk_idx,
                                &shared,
                                &mut clients,
                                &mut writer,
                            );
                            beat_deadline = None;
                        }
                        blood_pinot.resize(r, c);
                        core.vt.on_resize(&mut core.rec, r, c);
                        core.snapshot_gen = core.snapshot_gen.saturating_add(1);
                        core.beat_dirty = true;
                        if core.needs_beat_timer() && beat_deadline.is_none() {
                            beat_deadline = Some(Instant::now() + Duration::from_nanos(BEAT_NS));
                        }
                    }
                }
                TapEvent::SizeCommitted {
                    committed,
                    state,
                    result,
                } => {
                    if th::pinot::valid_terminal_size(committed.rows, committed.cols) {
                        if beat_deadline.is_some_and(|dl| Instant::now() >= dl) {
                            failed |= !publish(
                                &mut core,
                                &mut blood_pinot,
                                &mut blood_chunk_idx,
                                &shared,
                                &mut clients,
                                &mut writer,
                            );
                            beat_deadline = None;
                        }
                        blood_pinot.resize(committed.rows, committed.cols);
                        core.vt.on_resize(&mut core.rec, committed.rows, committed.cols);
                        core.snapshot_gen = core.snapshot_gen.saturating_add(1);
                        core.beat_dirty = true;
                        if core.needs_beat_timer() && beat_deadline.is_none() {
                            beat_deadline = Some(Instant::now() + Duration::from_nanos(BEAT_NS));
                        }
                    }
                    broadcast_size_committed(
                        &mut clients,
                        &mut tracker,
                        &core,
                        &committed,
                        &state,
                        result.as_ref(),
                    );
                }
                TapEvent::SizeNotify { state, results } => {
                    for res in &results {
                        deliver_result(&mut clients, &tracker, &core, res);
                    }
                    if let Some(st) = state {
                        broadcast_size_state(&mut clients, &mut tracker, &core, &st);
                    }
                }
                TapEvent::Record(sink) => writer = Some(sink),
                TapEvent::Exit(code, done) => {
                    core.vt.finish(&mut core.rec);
                    failed |= !publish(
                        &mut core,
                        &mut blood_pinot,
                        &mut blood_chunk_idx,
                        &shared,
                        &mut clients,
                        &mut writer,
                    );
                    let _ = blood_pinot.record_beat(core.rec.beat.saturating_add(1));
                    seal_blood_chunk(&mut blood_pinot, &mut blood_chunk_idx, &shared, core.rec.beat);
                    if let Some(mut w) = writer.take() {
                        failed |= w.seal().is_err();
                    }
                    let _ = done.send(!failed);
                    let ev_f = WireFrame::Event(DnEvent::ChildExit(code));
                    for cl in &mut clients {
                        if cl.client_caps.is_some() {
                            cl.queue_frame(&ev_f);
                            cl.flush_tx(&core);
                        }
                    }
                }
                TapEvent::Stop => stop = true,
            }
        }
        if stop {
            break;
        }

        if shared.pending.load(Ordering::Acquire) > 0 {
            shared.wake_tap();
        }
        let mut pfds = Vec::with_capacity(2 + clients.len());
        pfds.push(libc::pollfd {
            fd: listener.as_ref().map_or(-1, AsRawFd::as_raw_fd),
            events: libc::POLLIN,
            revents: 0,
        });
        pfds.push(libc::pollfd {
            fd: wake_rd,
            events: libc::POLLIN,
            revents: 0,
        });
        for cl in &clients {
            let mut ev = libc::POLLIN;
            if !cl.tx.is_empty() {
                ev |= libc::POLLOUT;
            }
            pfds.push(libc::pollfd {
                fd: cl.stream.as_raw_fd(),
                events: ev,
                revents: 0,
            });
        }

        let timeout_ms = beat_deadline
            .map(|dl| {
                dl.saturating_duration_since(Instant::now())
                    .as_millis()
                    .clamp(1, i32::MAX as u128) as i32
            })
            .unwrap_or(-1);
        let pr = unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, timeout_ms) };
        if pr < 0 {
            continue;
        }
        if (pfds[1].revents & libc::POLLIN) != 0 {
            drain_pipe(wake_rd);
        }
        if let Some(l) = listener.as_ref().filter(|_| (pfds[0].revents & libc::POLLIN) != 0) {
            while let Ok((stream, _)) = l.accept() {
                if clients.len() >= MAX_TAP_CLIENTS {
                    drop(stream);
                    continue;
                }
                let _ = set_nonblocking(stream.as_raw_fd());
                tracker.on_accept();
                clients.push(TapClient {
                    stream,
                    rx: Vec::new(),
                    tx: Vec::new(),
                    reasm: WireReassembler::new(),
                    client_caps: None,
                    scroll_up: 0,
                    drag: MouseDragState::default(),
                    frag_id: 1,
                    detached: false,
                    closed: false,
                    resync: false,
                });
            }
        }

        let polled = (pfds.len() - 2).min(clients.len());
        for i in 0..polled {
            let rev = pfds[2 + i].revents;
            if (rev & libc::POLLOUT) != 0 {
                clients[i].flush_tx(&core);
            }
            if (rev & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) == 0 {
                continue;
            }
            match clients[i].stream.read(&mut buf) {
                Ok(0) => {
                    clients[i].closed = true;
                    continue;
                }
                Ok(n) => clients[i].rx.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                Err(_) => {
                    clients[i].closed = true;
                    continue;
                }
            }
            let mut changed_on_attach = None;
            if clients[i].client_caps.is_none() {
                let c_caps = match decode_handshake(&clients[i].rx) {
                    Ok(Some(c)) => c,
                    Ok(None) => {
                        if clients[i].rx.len() > 64 {
                            clients[i].closed = true;
                        }
                        continue;
                    }
                    Err(_) => {
                        clients[i].closed = true;
                        continue;
                    }
                };
                clients[i].rx.drain(..9);
                clients[i].client_caps = Some(c_caps);
                if (c_caps & (caps::WANT_TIMED_FRAMES | caps::WANT_CATCHUP))
                    == (caps::WANT_TIMED_FRAMES | caps::WANT_CATCHUP)
                {
                    let frames = core.catchup_frames();
                    for (f_idx, cf) in frames.into_iter().enumerate() {
                        clients[i].enqueue(&cf);
                        if f_idx == 0 {
                            changed_on_attach =
                                on_client_handshake(&shared, &mut clients[i], &mut tracker.meta[i], c_caps);
                        }
                        clients[i].flush_tx(&core);
                    }
                } else if (c_caps & caps::WANT_TIMED_FRAMES) != 0 {
                    clients[i].queue_frame(&WireFrame::Welcome(core.welcome()));
                    changed_on_attach =
                        on_client_handshake(&shared, &mut clients[i], &mut tracker.meta[i], c_caps);
                    clients[i].queue_frame(&core.timed_resync_frame(TimedFrameKind::LiveResync));
                } else {
                    let [wel, d, kf] = core.bootstrap_frames();
                    clients[i].queue_frame(&wel);
                    changed_on_attach =
                        on_client_handshake(&shared, &mut clients[i], &mut tracker.meta[i], c_caps);
                    clients[i].queue_frame(&d);
                    clients[i].queue_frame(&kf);
                }
                clients[i].flush_tx(&core);
            }
            if let Some(st) = changed_on_attach {
                broadcast_size_state(&mut clients, &mut tracker, &core, &st);
            }
            loop {
                match try_consume_size_ctrl(&shared, &mut clients, &mut tracker, i, &core) {
                    Ok(true) => continue,
                    Ok(false) => {}
                    Err(()) => {
                        clients[i].closed = true;
                        break;
                    }
                }
                let frame = {
                    let client = &mut clients[i];
                    client.reasm.decode_next(&mut client.rx)
                };
                let frame = match frame {
                    Ok(Some(f)) => f,
                    Ok(None) => break,
                    Err(_) => {
                        clients[i].closed = true;
                        break;
                    }
                };
                if let WireFrame::CtrlResize {
                    rows,
                    cols,
                    xpx,
                    ypx,
                } = frame
                {
                    handle_legacy_ctrl_resize(
                        &shared,
                        &mut clients,
                        &mut tracker,
                        i,
                        &core,
                        (rows, cols),
                        (xpx, ypx),
                    );
                    continue;
                }
                let c_caps = clients[i].client_caps.unwrap_or(0);
                let mut scroll_up = clients[i].scroll_up;
                let mut drag = clients[i].drag;
                let res = core.handle_client_frame_with_drag(c_caps, &mut scroll_up, &mut drag, frame);
                clients[i].scroll_up = scroll_up;
                clients[i].drag = drag;
                if core.needs_beat_timer() && beat_deadline.is_none() {
                    beat_deadline = Some(Instant::now() + Duration::from_nanos(BEAT_NS));
                }
                if res.rejected_readonly {
                    continue;
                }
                let mut drained = Vec::new();
                core.input_ring.flush_with(|chunk| {
                    drained.extend_from_slice(chunk);
                    chunk.len() as isize
                });
                if !drained.is_empty()
                    && !shared.push_action(TapAction::Input {
                        data: drained,
                        offset: 0,
                    })
                {
                    clients[i].queue_frame(&WireFrame::Event(DnEvent::InputBackpressure(u16::MAX)));
                }
                if let Some(sig) = res.signal {
                    let _ = shared.push_action(TapAction::Signal(sig));
                }
                if let Some(tick) = res.seek {
                    if (c_caps & caps::WANT_TIMED_FRAMES) != 0 {
                        if let Ok(tf) = core.timed_seek_frame(tick) {
                            clients[i].detached = true;
                            clients[i].queue_frame(&tf);
                        }
                    } else if let Ok(sf) = seek_recorder_tick(&core.rec, Tick(tick)) {
                        clients[i].detached = true;
                        clients[i].queue_frame(&WireFrame::Dict(sf.dict_bytes));
                        clients[i].queue_frame(&WireFrame::Frame(sf.frame_bytes));
                    }
                }
                if res.live {
                    clients[i].detached = false;
                    if (c_caps & caps::WANT_TIMED_FRAMES) != 0 {
                        clients[i].queue_frame(&core.timed_resync_frame(TimedFrameKind::LiveResync));
                    } else {
                        let [_, d, kf] = core.bootstrap_frames();
                        clients[i].queue_frame(&d);
                        clients[i].queue_frame(&kf);
                    }
                }
                if let Some((slot, before, count)) = res.history {
                    clients[i].queue_frame(&core.history_frame(slot, before, count));
                }
                clients[i].flush_tx(&core);
            }
        }
        let disc_state = tracker.retain_open(&shared, &clients);
        clients.retain(|c| !c.closed);
        if let Some(st) = disc_state {
            broadcast_size_state(&mut clients, &mut tracker, &core, &st);
            let _ = shared.push_action(TapAction::SyncState);
        }

        if beat_deadline.is_some_and(|dl| Instant::now() >= dl) {
            failed |= !publish(
                &mut core,
                &mut blood_pinot,
                &mut blood_chunk_idx,
                &shared,
                &mut clients,
                &mut writer,
            );
            beat_deadline = if core.needs_beat_timer() {
                beat_deadline.map(|dl| dl + Duration::from_nanos(BEAT_NS))
            } else {
                None
            };
        }
    }
}

fn seal_blood_chunk(
    blood_pinot: &mut BloodPinotSession,
    chunk_idx: &mut u32,
    shared: &TapShared,
    beat: u64,
) {
    if blood_pinot.beat_count() == 0 {
        return;
    }
    if let Some(chunk) = blood_pinot.seal_chunk(1, beat * BEAT_NS, 0, *chunk_idx, 0, true) {
        *chunk_idx = chunk_idx.saturating_add(1);
        let mut ring = shared
            .blood_chunks
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if ring.len() >= MAX_BLOOD_CHUNKS {
            ring.pop_front();
        }
        ring.push_back(chunk);
    }
}

fn publish(
    core: &mut HolderCore<()>,
    blood_pinot: &mut BloodPinotSession,
    blood_chunk_idx: &mut u32,
    shared: &TapShared,
    clients: &mut [TapClient],
    writer: &mut Option<Box<ChunkWriter>>,
) -> bool {
    let _ = blood_pinot.record_beat(core.rec.beat);
    if blood_pinot.beat_count() >= 240 {
        seal_blood_chunk(blood_pinot, blood_chunk_idx, shared, core.rec.beat);
    }
    let Some(frame) = core.try_commit_beat() else {
        return true;
    };
    if !clients.is_empty() {
        let mut enc = Vec::new();
        frame.encode(&mut enc);
        let wf = WireFrame::Frame(enc.clone());
        let tf = core.timed_live_frame(core.rec.beat, enc);
        for cl in clients {
            let Some(cb) = cl.client_caps else { continue };
            if cb & caps::WANT_TIMED_FRAMES != 0 {
                cl.queue_frame(&tf);
            } else if !cl.detached {
                cl.queue_frame(&wf);
            }
            cl.flush_tx(core);
        }
    }
    let failed = writer
        .as_mut()
        .is_some_and(|w| w.append(&core.rec, &frame).is_err());
    if failed {
        *writer = None;
    }
    !failed
}
