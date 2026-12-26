//! Non-displacing `PNSTRM01` observer attached to a C broker (`bm_broker_tap`).
//!
//! Serves `<console_dir>/<run_id>.pinot.sock` (`0600`) with zero duplicate PTY,
//! zero VT query replies sent to the child, zero Vault secrets (fed only the
//! broker's already-masked output bytes), and zero second disk recording.
//! Each attached socket client keeps independent `(detached, scroll_up, drag,
//! frag_id)` state and bounded TX backpressure.

use crate::holder::broker_tap_queue::{drain_pipe, ActionQueue, TapShared};
pub use crate::holder::broker_tap_queue::{TapAction, TapEvent, TapPeek};
use crate::holder::hooks::make_wake_pipe;
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{mpsc,Arc, Mutex};
use th::pinot::chunks::ChunkWriter;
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
    resync: bool,
}

impl TapClient {
    fn queue_frame(&mut self, frame: &WireFrame) {
        let update=matches!(frame,WireFrame::Frame(_)|WireFrame::TimedFrame{kind:TimedFrameKind::Live,..});
        if update && (self.resync || self.tx.len()>=MAX_CLIENT_TX_BYTES) {
            // Finish the bytes already handed to the socket, including any
            // fragment suffix. Replace all subsequent live updates together.
            self.resync=true;
            return
        }
        self.enqueue(frame);
    }
    fn enqueue(&mut self,frame:&WireFrame){
        for pkt in frame.encode_packets(&mut self.frag_id) {
            self.tx.extend_from_slice(&pkt);
        }
    }

    fn flush_tx(&mut self, core:&HolderCore<()>) {
        loop {
            if self.tx.is_empty(){
                if !std::mem::take(&mut self.resync){break}
                if self.client_caps.unwrap_or(0)&caps::WANT_TIMED_FRAMES!=0 {
                    self.enqueue(&core.timed_resync_frame(TimedFrameKind::LiveResync));
                } else if !self.detached {
                    let [_,dict,kf]=core.bootstrap_frames();
                    self.enqueue(&dict);
                    self.enqueue(&kf);
                }else{break}
            }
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
            events:Default::default(), pending:Default::default(),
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

    pub fn backpressured(&self)->bool {self.shared.backpressured()}

    pub fn action_fd(&self) -> i32 {
        self.to_broker_rd
    }

    pub fn push_output(&self, bytes: &[u8]) {
        if !bytes.is_empty() {
            self.shared.push_event(TapEvent::Output(bytes.to_vec()));
        }
    }

    pub fn observe_reports(&self, bytes: &[u8]) {
        let events = super::pointer::reports(bytes);
        if !events.is_empty() {
            self.shared.push_event(TapEvent::Pointer(events));
        }
    }

    pub fn push_resize(&self, rows: u16, cols: u16) {
        self.shared.push_event(TapEvent::Resize(rows.max(1), cols.max(1)));
    }

    pub fn start_recording(&self, root:&Path, origin:u64)->io::Result<()> {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder=std::fs::DirBuilder::new();
        builder.mode(0o700);
        if let Err(e)=builder.create(root) {
            if e.kind()!=io::ErrorKind::AlreadyExists || !root.symlink_metadata()?.is_dir() {return Err(e)}
        }
        let dir=root.join(format!("{origin:016x}"));
        builder.create(&dir)?;
        self.shared.push_event(TapEvent::Record(Box::new(ChunkWriter::new(&dir,origin)?)));
        Ok(())
    }

    pub fn flush(&self) -> bool {
        let (tx, rx) = mpsc::channel();
        self.shared.push_event(TapEvent::Flush(tx));
        rx.recv_timeout(Duration::from_millis(500)).unwrap_or(false)
    }

    pub fn push_exit(&self, exit_code: i32)->bool {
        // The final picture and bitmap must be visible before the broker
        // reports the end of this run to a waiting viewer.
        let (tx,rx)=mpsc::channel();
        self.shared.push_event(TapEvent::Exit(exit_code,tx));
        rx.recv().unwrap_or(false)
    }

    #[cfg(test)]
    pub(crate) fn test_push_raw_input(&self, data: Vec<u8>) -> bool {
        self.shared.push_action(TapAction::Input { data, offset: 0 })
    }

    pub fn peek_action(&self, cap: usize) -> Option<TapPeek> {
        let q = self.shared.actions.lock().unwrap_or_else(|p| p.into_inner());
        match q.items.front() {
            None => {
                // Drain wake pipe while holding `actions` so no concurrent push_action wake is lost.
                drain_pipe(self.to_broker_rd);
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
        if q.items.is_empty() {
            drain_pipe(self.to_broker_rd);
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
    let mut core = HolderCore::new(rows, cols, Codec::Stored, ());
    let mut writer=None;
    let mut failed=false;
    let mut clients: Vec<TapClient> = Vec::new();
    let mut beat_deadline: Option<Instant> = None;
    let mut buf = [0u8; 8192];

    loop {
        let mut stop = false;
        for ev in shared.take_events() {
            shared.consumed();
            match ev {
                TapEvent::Output(bytes) => {
                    if beat_deadline.is_some_and(|dl| Instant::now() >= dl) {
                        failed |= !publish(&mut core, &mut clients, &mut writer);
                        beat_deadline = None;
                    }
                    feed_observer_bytes(&mut core, &bytes, is_pty);
                    if core.needs_beat_timer() && beat_deadline.is_none() {
                        beat_deadline = Some(Instant::now() + Duration::from_nanos(BEAT_NS));
                    }
                }
                TapEvent::Pointer(events) => {
                    for ev in events { core.rec.push_mouse(ev); }
                    core.beat_dirty=true;
                    if core.needs_beat_timer() {
                        beat_deadline.get_or_insert_with(|| Instant::now()+Duration::from_nanos(BEAT_NS));
                    }
                }
                TapEvent::Resize(r, c) => {
                    if th::pinot::valid_terminal_size(r, c) {
                        if core.beat_dirty && !core.vt.sync_held() {
                            failed |= !publish(&mut core, &mut clients, &mut writer);
                            beat_deadline = None;
                        }
                        core.vt.on_resize(&mut core.rec, r, c);
                        core.snapshot_gen = core.snapshot_gen.saturating_add(1);
                        core.beat_dirty = true;
                        if core.needs_beat_timer() && beat_deadline.is_none() {
                            beat_deadline = Some(Instant::now() + Duration::from_nanos(BEAT_NS));
                        }
                    }
                }
                TapEvent::Record(sink)=>writer=Some(sink),
                TapEvent::Flush(done) => {
                    if (core.beat_dirty || core.rec.has_active_spinners()) && !core.vt.sync_held() {
                        failed |= !publish(&mut core, &mut clients, &mut writer);
                        beat_deadline = core.needs_beat_timer().then(|| Instant::now() + Duration::from_nanos(BEAT_NS));
                    }
                    let _ = done.send(!failed);
                }
                TapEvent::Exit(code,done) => {
                    core.vt.finish(&mut core.rec);
                    failed |= !publish(&mut core,&mut clients,&mut writer);
                    if let Some(mut w)=writer.take(){failed |= w.seal().is_err();}
                    let _=done.send(!failed);
                    let ev_f = WireFrame::Event(DnEvent::ChildExit(code));
                    for cl in &mut clients {
                        if cl.client_caps.is_some() {
                            cl.queue_frame(&ev_f);
                            cl.flush_tx(&core);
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

        if shared.pending.load(std::sync::atomic::Ordering::Acquire)>0 {shared.wake_tap();}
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
                    closed: false, resync:false,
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
                    for cf in core.catchup_frames() {
                        clients[i].enqueue(&cf);
                        clients[i].flush_tx(&core);
                    }
                } else if (c_caps & caps::WANT_TIMED_FRAMES) != 0 {
                    clients[i].queue_frame(&WireFrame::Welcome(core.welcome()));
                    clients[i].queue_frame(&core.timed_resync_frame(TimedFrameKind::LiveResync));
                } else {
                    for bf in core.bootstrap_frames() {
                        clients[i].queue_frame(&bf);
                    }
                }
                clients[i].flush_tx(&core);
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
                        let _ = shared.push_action(TapAction::Resize { rows, cols });
                    }
                    continue;
                }
                let mut scroll_up = clients[i].scroll_up;
                let mut drag = clients[i].drag;
                let res = core.handle_client_frame_with_drag(c_caps, &mut scroll_up, &mut drag, frame);
                clients[i].scroll_up = scroll_up;
                clients[i].drag = drag;
                if core.needs_beat_timer() && beat_deadline.is_none() {
                    beat_deadline=Some(Instant::now()+Duration::from_nanos(BEAT_NS));
                }
                if res.rejected_readonly {
                    continue;
                }
                let mut drained = Vec::new();
                core.input_ring.flush_with(|chunk| {
                    drained.extend_from_slice(chunk);
                    chunk.len() as isize
                });
                if !drained.is_empty() && !shared.push_action(TapAction::Input { data: drained, offset: 0 }) {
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
        clients.retain(|c| !c.closed);

        if beat_deadline.is_some_and(|dl| Instant::now() >= dl) {
            failed |= !publish(&mut core,&mut clients,&mut writer);
            beat_deadline = if core.needs_beat_timer() {
                beat_deadline.map(|dl| dl + Duration::from_nanos(BEAT_NS))
            } else {
                None
            };
        }
    }
}

fn publish(core:&mut HolderCore<()>, clients:&mut [TapClient], writer:&mut Option<Box<ChunkWriter>>)->bool {
    let Some(frame)=core.try_commit_beat() else{return true};
    if !clients.is_empty(){
    let mut enc=Vec::new();
    frame.encode(&mut enc);
    let wf=WireFrame::Frame(enc.clone());
    let tf=core.timed_live_frame(core.rec.beat,enc);
    for cl in clients {
        let Some(cb)=cl.client_caps else{continue};
        if cb & caps::WANT_TIMED_FRAMES != 0 {cl.queue_frame(&tf);}
        else if !cl.detached {cl.queue_frame(&wf);}
        cl.flush_tx(core);
    }
    }
    let failed=writer.as_mut().is_some_and(|w|w.append(&core.rec,&frame).is_err());
    if failed{*writer=None}
    !failed
}

#[cfg(test)]
#[path="broker_tap_test.rs"]
mod tests;
