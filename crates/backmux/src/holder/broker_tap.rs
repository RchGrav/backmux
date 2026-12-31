//! Non-displacing `PNSTRM01` observer attached to a C broker (`bm_broker_tap`).
//!
//! Serves `<console_dir>/<run_id>.pinot.sock` (`0600`) with zero duplicate PTY,
//! zero VT query replies sent to the child, zero Vault secrets (fed only the
//! broker's already-masked output bytes), and zero second disk recording.
//! Serializes session resize authority (`SizeAuthority`, FluiTTY RC2 §6) across
//! native console attaches, CLI `backmux resize`, and `BrokerTap` / WebSocket views.

use crate::holder::broker_tap_loop::run_tap_loop;
use crate::holder::broker_tap_queue::{drain_pipe, ActionQueue, TapShared};
pub use crate::holder::broker_tap_queue::{TapAction, TapEvent, TapPeek};
use crate::holder::broker_tap_size::{broker_push_step_events, make_fixed_cmd, state_flags_for_console};
use crate::holder::hooks::make_wake_pipe;
use crate::holder::size_authority::{
    ProposeSize, SetResolution, SetResolutionTarget, SizeAuthority, SizeState, CONSOLE_VIEW_ID,
};
use std::collections::VecDeque;
use std::io::{self, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    mpsc, Arc, Mutex,
};
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};
use th::pinot::chunks::ChunkWriter;
use th::pinot::holder::HolderCore;
use th::pinot::input_encode::MouseDragState;
use th::pinot::wire::{caps, TimedFrameKind, WireFrame};
use th::pinot::wire_frag::WireReassembler;
#[cfg(test)]
use std::{io::Read, time::Duration};
#[cfg(test)]
use th::pinot::{Codec, BEAT_NS};

pub(crate) const MAX_TAP_CLIENTS: usize = 32;
const MAX_CLIENT_TX_BYTES: usize = 8 * 1024 * 1024;
static NEXT_BROKER_GEN: AtomicU64 = AtomicU64::new(1);

pub(crate) struct TapClient {
    pub(crate) stream: UnixStream,
    pub(crate) rx: Vec<u8>,
    pub(crate) tx: Vec<u8>,
    pub(crate) reasm: WireReassembler,
    pub(crate) client_caps: Option<u8>,
    pub(crate) scroll_up: usize,
    pub(crate) drag: MouseDragState,
    pub(crate) frag_id: u32,
    pub(crate) detached: bool,
    pub(crate) closed: bool,
    pub(crate) resync: bool,
}

impl TapClient {
    pub(crate) fn queue_frame(&mut self, frame: &WireFrame) {
        let update = matches!(
            frame,
            WireFrame::Frame(_) | WireFrame::TimedFrame { kind: TimedFrameKind::Live, .. }
        );
        if update && (self.resync || self.tx.len() >= MAX_CLIENT_TX_BYTES) {
            self.resync = true;
            return;
        }
        self.enqueue(frame);
    }

    pub(crate) fn enqueue(&mut self, frame: &WireFrame) {
        for pkt in frame.encode_packets(&mut self.frag_id) {
            self.tx.extend_from_slice(&pkt);
        }
    }

    pub(crate) fn flush_tx(&mut self, core: &HolderCore<()>) {
        loop {
            if self.tx.is_empty() {
                if !std::mem::take(&mut self.resync) {
                    break;
                }
                if self.client_caps.unwrap_or(0) & caps::WANT_TIMED_FRAMES != 0 {
                    self.enqueue(&core.timed_resync_frame(TimedFrameKind::LiveResync));
                } else if !self.detached {
                    let [_, dict, kf] = core.bootstrap_frames();
                    self.enqueue(&dict);
                    self.enqueue(&kf);
                } else {
                    break;
                }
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
    console_req_seq: AtomicU64,
    join: Option<JoinHandle<()>>,
}

impl BrokerTap {
    pub fn open(sock_path: &Path, rows: u16, cols: u16, is_pty: bool) -> io::Result<Self> {
        let fifo_only = std::env::var("BACKMUX_CONSOLE_TRANSPORT").ok().as_deref() == Some("fifo");
        let listener = if fifo_only {
            None
        } else {
            match crate::util::sys::bind_unix_listener_io(sock_path) {
                Ok(l) => {
                    l.set_nonblocking(true)?;
                    Some(l)
                }
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => None,
                Err(e) => return Err(e),
            }
        };
        let (to_tap_rd, to_tap_wr) = make_wake_pipe()?;
        let (to_broker_rd, to_broker_wr) = make_wake_pipe()?;
        let r = rows.max(1);
        let c = cols.max(1);
        let ts_sec = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let seq = NEXT_BROKER_GEN.fetch_add(1, Ordering::Relaxed) & 0xff;
        let pid_bits = u64::from(std::process::id()) & 0x0fff;
        let gen = (((ts_sec & 0x7fff_ffff) << 20) | (pid_bits << 8) | seq).max(1);
        let shared = Arc::new(TapShared {
            events: Default::default(),
            pending: Default::default(),
            actions: Mutex::new(ActionQueue {
                items: VecDeque::new(),
                queued_bytes: 0,
            }),
            size_auth: Mutex::new(SizeAuthority::new(gen, c, r, is_pty)),
            blood_chunks: Mutex::new(VecDeque::new()),
            to_tap_wr,
            to_broker_wr,
        });
        let thread_shared = Arc::clone(&shared);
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
            console_req_seq: AtomicU64::new(1),
            join: Some(join),
        })
    }

    pub fn backpressured(&self) -> bool {
        self.shared.backpressured()
    }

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
        self.shared
            .push_event(TapEvent::Resize(rows.max(1), cols.max(1)));
    }

    pub fn size_state(&self) -> SizeState {
        self.shared
            .size_auth
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .state()
            .clone()
    }

    pub fn query_console_tuple(&self) -> (u16, u16, u32, u32, u8) {
        let st = self.size_state();
        (
            st.committed_rows,
            st.committed_cols,
            st.control_epoch.min(u64::from(u32::MAX)) as u32,
            st.size_revision.min(u64::from(u32::MAX)) as u32,
            state_flags_for_console(&st),
        )
    }

    pub fn console_attach(&self) -> (u16, u16, u32, u32, u8) {
        let (st, changed) = {
            let mut auth = self.shared.size_auth.lock().unwrap_or_else(|p| p.into_inner());
            auth.register_view(CONSOLE_VIEW_ID, true)
        };
        if changed {
            self.shared.push_event(TapEvent::SizeNotify {
                state: Some(st.clone()),
                results: Vec::new(),
            });
        }
        (
            st.committed_rows,
            st.committed_cols,
            st.control_epoch.min(u64::from(u32::MAX)) as u32,
            st.size_revision.min(u64::from(u32::MAX)) as u32,
            state_flags_for_console(&st),
        )
    }

    pub fn console_detach(&self) {
        let updated = {
            let mut auth = self.shared.size_auth.lock().unwrap_or_else(|p| p.into_inner());
            auth.unregister_view(CONSOLE_VIEW_ID)
        };
        if let Some(st) = updated {
            self.shared.push_event(TapEvent::SizeNotify {
                state: Some(st),
                results: Vec::new(),
            });
        }
    }

    pub fn console_set_fit(&self) -> u32 {
        let req_id = self.console_req_seq.fetch_add(1, Ordering::Relaxed);
        let step = {
            let mut auth = self.shared.size_auth.lock().unwrap_or_else(|p| p.into_inner());
            auth.set_resolution(
                CONSOLE_VIEW_ID,
                SetResolution {
                    session_generation: None,
                    request_id: req_id,
                    target: SetResolutionTarget::Fit {
                        view_id: CONSOLE_VIEW_ID.into(),
                    },
                },
            )
        };
        broker_push_step_events(&self.shared, &step);
        self.size_state().control_epoch.min(u64::from(u32::MAX)) as u32
    }

    pub fn begin_console_propose(
        &self,
        rows: u16,
        cols: u16,
        epoch: u32,
        req_id: u32,
    ) -> Option<u64> {
        let step = {
            let mut auth = self.shared.size_auth.lock().unwrap_or_else(|p| p.into_inner());
            let eff_epoch = if epoch == 0 && auth.state().is_controller(CONSOLE_VIEW_ID) {
                auth.state().control_epoch
            } else {
                u64::from(epoch)
            };
            let _ = req_id;
            let eff_req = self.console_req_seq.fetch_add(1, Ordering::Relaxed);
            auth.propose_size(
                CONSOLE_VIEW_ID,
                ProposeSize {
                    session_generation: None,
                    view_id: CONSOLE_VIEW_ID.into(),
                    epoch: eff_epoch,
                    request_id: eff_req,
                    cols,
                    rows,
                    pixel_width: None,
                    pixel_height: None,
                },
            )
        };
        broker_push_step_events(&self.shared, &step);
        step.pending_ticket.map(|t| t.ticket_id)
    }

    pub fn begin_fixed_resize(&self, rows: u16, cols: u16) -> Option<u64> {
        let req_id = self.console_req_seq.fetch_add(1, Ordering::Relaxed);
        let step = {
            let mut auth = self.shared.size_auth.lock().unwrap_or_else(|p| p.into_inner());
            auth.set_resolution("cli", make_fixed_cmd(cols, rows, req_id))
        };
        broker_push_step_events(&self.shared, &step);
        step.pending_ticket.map(|t| t.ticket_id)
    }

    pub fn complete_resize(
        &self,
        ticket_id: u64,
        ok: bool,
        actual_rows: u16,
        actual_cols: u16,
        source_seq: u64,
        err_msg: Option<String>,
    ) {
        let done = {
            let mut auth = self.shared.size_auth.lock().unwrap_or_else(|p| p.into_inner());
            auth.complete_ticket(ticket_id, ok, actual_cols, actual_rows, source_seq, err_msg)
        };
        if let Some(done) = done {
            if let Some(committed) = done.committed {
                self.shared.push_event(TapEvent::SizeCommitted {
                    committed,
                    state: done.state,
                    result: Some(done.result),
                });
            } else {
                self.shared.push_event(TapEvent::SizeNotify {
                    state: Some(done.state),
                    results: vec![done.result],
                });
            }
        }
    }

    pub fn start_recording(&self, root: &Path, origin: u64) -> io::Result<()> {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = std::fs::DirBuilder::new();
        builder.mode(0o700);
        if let Err(e) = builder.create(root) {
            if e.kind() != io::ErrorKind::AlreadyExists || !root.symlink_metadata()?.is_dir() {
                return Err(e);
            }
        }
        let dir = root.join(format!("{origin:016x}"));
        builder.create(&dir)?;
        self.shared
            .push_event(TapEvent::Record(Box::new(ChunkWriter::new(&dir, origin)?)));
        Ok(())
    }

    pub fn push_exit(&self, exit_code: i32) -> bool {
        let (tx, rx) = mpsc::channel();
        self.shared.push_event(TapEvent::Exit(exit_code, tx));
        rx.recv().unwrap_or(false)
    }

    /// Snapshot of sealed in-memory `PNCH008`+`PNBM` chunks produced by `blood/pinot`.
    pub fn blood_sealed_chunks(&self) -> Vec<Vec<u8>> {
        self.shared
            .blood_chunks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    /// Run `1-bit/row/beat` center-out search over this session's `blood/pinot` v8 chunks.
    pub fn blood_search_center_out(
        &self,
        center_chunk: usize,
        query: &str,
        max_hits: usize,
    ) -> Vec<crate::pinot_blood::BloodCenterOutHit> {
        let chunks = self.blood_sealed_chunks();
        crate::pinot_blood::search_pnch008_center_out(&chunks, center_chunk, query, max_hits)
    }

    #[cfg(test)]
    pub(crate) fn test_push_raw_input(&self, data: Vec<u8>) -> bool {
        self.shared.push_action(TapAction::Input { data, offset: 0 })
    }

    pub fn peek_action(&self, cap: usize) -> Option<TapPeek> {
        let q = self.shared.actions.lock().unwrap_or_else(|p| p.into_inner());
        match q.items.front() {
            None => {
                drain_pipe(self.to_broker_rd);
                None
            }
            Some(TapAction::Input { data, offset }) => {
                let end = (*offset).saturating_add(cap).min(data.len());
                Some(TapPeek::Input(data[*offset..end].to_vec()))
            }
            Some(TapAction::Resize {
                ticket_id,
                rows,
                cols,
                by_agent,
            }) => Some(TapPeek::Resize {
                ticket_id: *ticket_id,
                rows: *rows,
                cols: *cols,
                by_agent: *by_agent,
            }),
            Some(TapAction::Signal(sig)) => Some(TapPeek::Signal(*sig)),
            Some(TapAction::SyncState) => Some(TapPeek::SyncState),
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
            Some(TapAction::Resize { .. } | TapAction::Signal(_) | TapAction::SyncState) => {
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

#[cfg(test)]
#[path = "broker_tap_test.rs"]
mod tests;
