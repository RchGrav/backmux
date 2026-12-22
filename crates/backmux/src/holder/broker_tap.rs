//! Non-displacing in-memory `PNSTRM01` observer attached to a C broker (`bm_broker_tap`).
//!
//! Serves `<console_dir>/<run_id>.pinot.sock` (`0600`) with zero duplicate PTY,
//! zero VT query replies sent to the child, zero Vault secrets (fed only the
//! broker's already-masked output bytes), and zero second disk recording.
//! Each attached socket client keeps independent `(detached, scroll_up, drag,
//! frag_id)` state and bounded TX backpressure.

use crate::holder::hooks::make_wake_pipe;
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use th::pinot::holder::HolderCore;
use th::pinot::input_encode::MouseDragState;
use th::pinot::live_seek::seek_recorder_tick;
use th::pinot::pty_unix::set_nonblocking;
use th::pinot::wire::{caps, decode_handshake, DnEvent, TimedFrameKind, WireFrame};
use th::pinot::wire_frag::WireReassembler;
use th::pinot::{Codec, Tick, BEAT_NS};

const MAX_TAP_CLIENTS: usize = 32;
const MAX_CLIENT_TX_BYTES: usize = 8 * 1024 * 1024;
const MAX_TAP_EVENTS: usize = 4096;
const MAX_TAP_ACTIONS: usize = 512;
const MAX_TAP_ACTION_BYTES: usize = 16 * 1024 * 1024;

pub enum TapEvent {
    Output(Vec<u8>),
    Resize(u16, u16),
    Exit(i32),
    Stop,
}

pub enum TapAction {
    Input { data: Vec<u8>, offset: usize },
    Resize { rows: u16, cols: u16 },
    Signal(u8),
}

pub enum TapPeek {
    Input(Vec<u8>),
    Resize { rows: u16, cols: u16 },
    Signal(u8),
}

struct ActionQueue {
    items: VecDeque<TapAction>,
    queued_bytes: usize,
}

struct TapShared {
    events: Mutex<VecDeque<TapEvent>>,
    actions: Mutex<ActionQueue>,
    to_tap_wr: i32,
    to_broker_wr: i32,
}

impl TapShared {
    fn wake_tap(&self) {
        let b = [1u8];
        unsafe {
            let _ = libc::write(self.to_tap_wr, b.as_ptr().cast(), 1);
        }
    }

    fn wake_broker(&self) {
        let b = [1u8];
        unsafe {
            let _ = libc::write(self.to_broker_wr, b.as_ptr().cast(), 1);
        }
    }

    fn push_event(&self, ev: TapEvent) {
        let mut q = self.events.lock().unwrap_or_else(|p| p.into_inner());
        if q.len() >= MAX_TAP_EVENTS && matches!(ev, TapEvent::Output(_)) {
            q.pop_front();
        }
        q.push_back(ev);
        drop(q);
        self.wake_tap();
    }

    fn push_action(&self, act: TapAction) {
        let mut q = self.actions.lock().unwrap_or_else(|p| p.into_inner());
        match act {
            TapAction::Input { data, .. } => {
                if data.is_empty() {
                    return;
                }
                let room = MAX_TAP_ACTION_BYTES.saturating_sub(q.queued_bytes);
                if room == 0 {
                    return;
                }
                let take = data.len().min(room);
                q.queued_bytes += take;
                if let Some(TapAction::Input { data: tail, .. }) = q.items.back_mut() {
                    tail.extend_from_slice(&data[..take]);
                } else {
                    if q.items.len() >= MAX_TAP_ACTIONS {
                        q.queued_bytes = q.queued_bytes.saturating_sub(take);
                        return;
                    }
                    q.items.push_back(TapAction::Input { data: data[..take].to_vec(), offset: 0 });
                }
            }
            other => {
                if q.items.len() >= MAX_TAP_ACTIONS {
                    return;
                }
                q.items.push_back(other);
            }
        }
        drop(q);
        self.wake_broker();
    }
}

struct TapClient {
    stream: UnixStream,
    rx: Vec<u8>,
    tx: Vec<u8>,
    reasm: WireReassembler,
    client_caps: Option<u8>,
    scroll_up: usize,
    drag: MouseDragState,
    frag_id: u32,
    detached: bool,
    closed: bool,
}

impl TapClient {
    fn queue_frame(&mut self, frame: &WireFrame) {
        if self.tx.len() >= MAX_CLIENT_TX_BYTES {
            self.closed = true;
            return;
        }
        for pkt in frame.encode_packets(&mut self.frag_id) {
            self.tx.extend_from_slice(&pkt);
        }
    }

    fn flush_tx(&mut self) {
        while !self.tx.is_empty() {
            match self.stream.write(&self.tx) {
                Ok(0) => {
                    self.closed = true;
                    break;
                }
                Ok(n) => {
                    self.tx.drain(..n);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(_) => {
                    self.closed = true;
                    break;
                }
            }
        }
    }
}

pub struct BrokerTap {
    sock_path: PathBuf,
    shared: Arc<TapShared>,
    to_broker_rd: i32,
    join: Option<JoinHandle<()>>,
}

impl BrokerTap {
    pub fn open(sock_path: &Path, rows: u16, cols: u16, is_pty: bool) -> io::Result<Self> {
        let _ = std::fs::remove_file(sock_path);
        let listener = UnixListener::bind(sock_path)?;
        let _ = std::fs::set_permissions(sock_path, std::fs::Permissions::from_mode(0o600));
        listener.set_nonblocking(true)?;
        let (to_tap_rd, to_tap_wr) = make_wake_pipe()?;
        let (to_broker_rd, to_broker_wr) = make_wake_pipe()?;
        let shared = Arc::new(TapShared {
            events: Mutex::new(VecDeque::new()),
            actions: Mutex::new(ActionQueue { items: VecDeque::new(), queued_bytes: 0 }),
            to_tap_wr,
            to_broker_wr,
        });
        let thread_shared = Arc::clone(&shared);
        let r = rows.max(1);
        let c = cols.max(1);
        let join = thread::Builder::new()
            .name("bm-broker-tap".into())
            .spawn(move || {
                run_tap_loop(listener, to_tap_rd, thread_shared, r, c, is_pty);
                unsafe {
                    libc::close(to_tap_rd);
                }
            })?;
        Ok(Self {
            sock_path: sock_path.to_path_buf(),
            shared,
            to_broker_rd,
            join: Some(join),
        })
    }

    pub fn action_fd(&self) -> i32 {
        self.to_broker_rd
    }

    pub fn push_output(&self, bytes: &[u8]) {
        if !bytes.is_empty() {
            self.shared.push_event(TapEvent::Output(bytes.to_vec()));
        }
    }

    pub fn push_resize(&self, rows: u16, cols: u16) {
        self.shared.push_event(TapEvent::Resize(rows.max(1), cols.max(1)));
    }

    pub fn push_exit(&self, exit_code: i32) {
        self.shared.push_event(TapEvent::Exit(exit_code));
    }

    pub fn peek_action(&self, cap: usize) -> Option<TapPeek> {
        let q = self.shared.actions.lock().unwrap_or_else(|p| p.into_inner());
        match q.items.front() {
            None => {
                drop(q);
                let mut drain = [0u8; 64];
                unsafe {
                    while libc::read(self.to_broker_rd, drain.as_mut_ptr().cast(), drain.len()) > 0 {}
                }
                None
            }
            Some(TapAction::Input { data, offset }) => {
                let end = (*offset).saturating_add(cap).min(data.len());
                Some(TapPeek::Input(data[*offset..end].to_vec()))
            }
            Some(TapAction::Resize { rows, cols }) => Some(TapPeek::Resize { rows: *rows, cols: *cols }),
            Some(TapAction::Signal(sig)) => Some(TapPeek::Signal(*sig)),
        }
    }

    pub fn consume_action(&self, consumed: usize) {
        let mut q = self.shared.actions.lock().unwrap_or_else(|p| p.into_inner());
        let mut sub_bytes = 0usize;
        let mut pop_front = false;
        match q.items.front_mut() {
            Some(TapAction::Input { data, offset }) => {
                let avail = data.len().saturating_sub(*offset);
                let take = consumed.min(avail);
                *offset += take;
                sub_bytes = take;
                if *offset >= data.len() {
                    pop_front = true;
                }
            }
            Some(TapAction::Resize { .. } | TapAction::Signal(_)) => {
                pop_front = true;
            }
            None => {}
        }
        q.queued_bytes = q.queued_bytes.saturating_sub(sub_bytes);
        if pop_front {
            q.items.pop_front();
        }
        let empty = q.items.is_empty();
        drop(q);
        if empty {
            let mut drain = [0u8; 64];
            unsafe {
                while libc::read(self.to_broker_rd, drain.as_mut_ptr().cast(), drain.len()) > 0 {}
            }
        } else {
            self.shared.wake_broker();
        }
    }
}

impl Drop for BrokerTap {
    fn drop(&mut self) {
        self.shared.push_event(TapEvent::Stop);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
        let _ = std::fs::remove_file(&self.sock_path);
        unsafe {
            libc::close(self.to_broker_rd);
            libc::close(self.shared.to_tap_wr);
            libc::close(self.shared.to_broker_wr);
        }
    }
}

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
    // Never emit VT query replies back to the child PTY — the broker/terminal owns them.
    let _ = core.vt.take_query_replies();
    core.beat_dirty = true;
}

fn run_tap_loop(
    listener: UnixListener,
    wake_rd: i32,
    shared: Arc<TapShared>,
    rows: u16,
    cols: u16,
    is_pty: bool,
) {
    let mut core = HolderCore::new(rows, cols, Codec::Zstd, ());
    let mut clients: Vec<TapClient> = Vec::new();
    let mut beat_deadline: Option<Instant> = None;
    let mut buf = [0u8; 8192];

    loop {
        let mut stop = false;
        let pending: Vec<TapEvent> = {
            let mut q = shared.events.lock().unwrap_or_else(|p| p.into_inner());
            q.drain(..).collect()
        };
        for ev in pending {
            match ev {
                TapEvent::Output(bytes) => {
                    feed_observer_bytes(&mut core, &bytes, is_pty);
                    if beat_deadline.is_none() {
                        beat_deadline = Some(Instant::now() + Duration::from_nanos(BEAT_NS));
                    }
                }
                TapEvent::Resize(r, c) => {
                    if th::pinot::valid_terminal_size(r, c) {
                        core.vt.on_resize(&mut core.rec, r, c);
                        core.snapshot_gen = core.snapshot_gen.saturating_add(1);
                        core.beat_dirty = true;
                        if beat_deadline.is_none() {
                            beat_deadline = Some(Instant::now() + Duration::from_nanos(BEAT_NS));
                        }
                    }
                }
                TapEvent::Exit(code) => {
                    core.vt.finish(&mut core.rec);
                    if let Some(rec) = core.try_commit_beat() {
                        let mut enc = Vec::new();
                        rec.encode(&mut enc);
                        let wf = WireFrame::Frame(enc.clone());
                        let tf = core.timed_live_frame(core.rec.beat, enc);
                        for cl in &mut clients {
                            let Some(cb) = cl.client_caps else { continue };
                            if (cb & caps::WANT_TIMED_FRAMES) != 0 {
                                cl.queue_frame(&tf);
                            } else if !cl.detached {
                                cl.queue_frame(&wf);
                            }
                        }
                    }
                    let ev_f = WireFrame::Event(DnEvent::ChildExit(code));
                    for cl in &mut clients {
                        if cl.client_caps.is_some() {
                            cl.queue_frame(&ev_f);
                            cl.flush_tx();
                        }
                    }
                }
                TapEvent::Stop => {
                    stop = true;
                }
            }
        }
        if stop {
            break;
        }

        let mut pfds = Vec::with_capacity(2 + clients.len());
        pfds.push(libc::pollfd {
            fd: listener.as_raw_fd(),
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
            let mut drain = [0u8; 64];
            unsafe {
                while libc::read(wake_rd, drain.as_mut_ptr().cast(), drain.len()) > 0 {}
            }
        }
        if (pfds[0].revents & libc::POLLIN) != 0 {
            while let Ok((stream, _)) = listener.accept() {
                if clients.len() >= MAX_TAP_CLIENTS {
                    drop(stream);
                    continue;
                }
                let _ = set_nonblocking(stream.as_raw_fd());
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
                });
            }
        }

        let polled = (pfds.len() - 2).min(clients.len());
        for i in 0..polled {
            let rev = pfds[2 + i].revents;
            if (rev & libc::POLLOUT) != 0 {
                clients[i].flush_tx();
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
                if (c_caps & caps::WANT_TIMED_FRAMES) != 0 {
                    clients[i].queue_frame(&WireFrame::Welcome(core.welcome()));
                    clients[i].queue_frame(&core.timed_resync_frame(TimedFrameKind::LiveResync));
                } else {
                    for bf in core.bootstrap_frames() {
                        clients[i].queue_frame(&bf);
                    }
                }
                clients[i].flush_tx();
            }
            loop {
                let frame = {
                    let cl = &mut clients[i];
                    cl.reasm.decode_next(&mut cl.rx)
                };
                let frame = match frame {
                    Ok(Some(f)) => f,
                    Ok(None) => break,
                    Err(_) => {
                        clients[i].closed = true;
                        break;
                    }
                };
                let c_caps = clients[i].client_caps.unwrap_or(0);
                // #44: Arbitrate resize through broker.c before mutating observer state.
                if let WireFrame::CtrlResize { rows, cols, .. } = frame {
                    if (c_caps & caps::ROLE_CONTROL) != 0 && th::pinot::valid_terminal_size(rows, cols) {
                        shared.push_action(TapAction::Resize { rows, cols });
                    }
                    continue;
                }
                let mut scroll_up = clients[i].scroll_up;
                let mut drag = clients[i].drag;
                let res = core.handle_client_frame_with_drag(c_caps, &mut scroll_up, &mut drag, frame);
                clients[i].scroll_up = scroll_up;
                clients[i].drag = drag;
                if res.rejected_readonly {
                    continue;
                }
                let mut drained = Vec::new();
                core.input_ring.flush_with(|chunk| {
                    drained.extend_from_slice(chunk);
                    chunk.len() as isize
                });
                if !drained.is_empty() {
                    shared.push_action(TapAction::Input { data: drained, offset: 0 });
                }
                if let Some(sig) = res.signal {
                    shared.push_action(TapAction::Signal(sig));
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
                if let Some((before, count)) = res.history {
                    clients[i].queue_frame(&core.history_frame(before, count));
                }
                clients[i].flush_tx();
            }
        }
        clients.retain(|c| !c.closed);

        if beat_deadline.is_some_and(|dl| Instant::now() >= dl) {
            if let Some(rec) = core.try_commit_beat() {
                let mut enc = Vec::new();
                rec.encode(&mut enc);
                let wf = WireFrame::Frame(enc.clone());
                let tf = core.timed_live_frame(core.rec.beat, enc);
                for cl in &mut clients {
                    let Some(cb) = cl.client_caps else { continue };
                    if (cb & caps::WANT_TIMED_FRAMES) != 0 {
                        cl.queue_frame(&tf);
                        cl.flush_tx();
                    } else if !cl.detached {
                        cl.queue_frame(&wf);
                        cl.flush_tx();
                    }
                }
            }
            beat_deadline = if core.beat_dirty {
                beat_deadline.map(|dl| dl + Duration::from_nanos(BEAT_NS))
            } else {
                None
            };
        }
    }
}
