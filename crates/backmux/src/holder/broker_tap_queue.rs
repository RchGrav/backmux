//! Thread-safe bounded event & action queues for `BrokerTap`.
//!
//! Invariant: `wake_broker()` and `drain_pipe(to_broker_rd)` are ALWAYS executed
//! while holding the `actions` mutex so a concurrent enqueue + wake byte can never
//! be drained away leaving pending input stranded until another event arrives.

use super::size_authority::{SizeAuthority, SizeCommitted, SizeResult, SizeState};
use std::collections::VecDeque;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Mutex,
};

pub(crate) const MAX_TAP_EVENTS: usize = 4096;
pub(crate) const MAX_TAP_ACTIONS: usize = 512;
pub(crate) const MAX_TAP_ACTION_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const MAX_BLOOD_CHUNKS: usize = 64;

pub enum TapEvent {
    Output(Vec<u8>),
    Resize(u16, u16),
    SizeCommitted {
        committed: SizeCommitted,
        state: SizeState,
        result: Option<SizeResult>,
    },
    SizeNotify {
        state: Option<SizeState>,
        results: Vec<SizeResult>,
    },
    Pointer(Vec<th::pinot::mouse::MouseEvent>),
    Record(Box<crate::pinot_blood_writer::BloodChunkWriter>),
    Exit(i32, std::sync::mpsc::Sender<bool>),
    Stop,
}

pub enum TapAction {
    Input {
        data: Vec<u8>,
        offset: usize,
    },
    Resize {
        ticket_id: u64,
        rows: u16,
        cols: u16,
        by_agent: bool,
    },
    Signal(u8),
    SyncState,
}

pub enum TapPeek {
    Input(Vec<u8>),
    Resize {
        ticket_id: u64,
        rows: u16,
        cols: u16,
        by_agent: bool,
    },
    Signal(u8),
    SyncState,
}

pub(crate) struct ActionQueue {
    pub(crate) items: VecDeque<TapAction>,
    pub(crate) queued_bytes: usize,
}

pub(crate) struct TapShared {
    pub(crate) events: Mutex<VecDeque<TapEvent>>,
    pub(crate) pending: AtomicUsize,
    pub(crate) actions: Mutex<ActionQueue>,
    pub(crate) size_auth: Mutex<SizeAuthority>,
    pub(crate) blood_chunks: Mutex<VecDeque<Vec<u8>>>,
    pub(crate) to_tap_wr: i32,
    pub(crate) to_broker_wr: i32,
}

pub(crate) fn drain_pipe(fd: i32) {
    let mut drain = [0u8; 64];
    unsafe { while libc::read(fd, drain.as_mut_ptr().cast(), drain.len()) > 0 {} }
}

impl TapShared {
    pub(crate) fn wake_tap(&self) {
        let b = [1u8];
        unsafe {
            let _ = libc::write(self.to_tap_wr, b.as_ptr().cast(), 1);
        }
    }

    pub(crate) fn wake_broker(&self) {
        let b = [1u8];
        unsafe {
            let _ = libc::write(self.to_broker_wr, b.as_ptr().cast(), 1);
        }
    }

    // Backpressure stops PTY reads in poll, never the broker input loop.
    pub(crate) fn backpressured(&self) -> bool {
        self.pending.load(Ordering::Acquire) >= MAX_TAP_EVENTS
    }
    pub(crate) fn consumed(&self) {
        if self.pending.fetch_sub(1, Ordering::AcqRel) == MAX_TAP_EVENTS {
            self.wake_broker();
        }
    }
    pub(crate) fn push_event(&self, ev: TapEvent) {
        let mut q = self.events.lock().unwrap_or_else(|p| p.into_inner());
        let wake = q.is_empty();
        self.pending.fetch_add(1, Ordering::AcqRel);
        q.push_back(ev);
        if wake {
            self.wake_tap();
        }
    }
    pub(crate) fn take_events(&self) -> VecDeque<TapEvent> {
        let mut q = self.events.lock().unwrap_or_else(|p| p.into_inner());
        std::mem::take(&mut *q)
    }

    /// Atomically enqueue an action all-or-nothing (never truncating `?2004h` brackets).
    /// Replaces any older unconsumed `TapAction::Resize` when a newer resize ticket supersedes it.
    pub(crate) fn push_action(&self, act: TapAction) -> bool {
        let mut q = self.actions.lock().unwrap_or_else(|p| p.into_inner());
        match act {
            TapAction::Input { data, .. } => {
                if data.is_empty() {
                    return true;
                }
                if data.len() > MAX_TAP_ACTION_BYTES.saturating_sub(q.queued_bytes) {
                    return false;
                }
                if let Some(TapAction::Input { data: tail, .. }) = q.items.back_mut() {
                    tail.extend_from_slice(&data);
                    q.queued_bytes += data.len();
                } else {
                    if q.items.len() >= MAX_TAP_ACTIONS {
                        return false;
                    }
                    q.queued_bytes += data.len();
                    q.items.push_back(TapAction::Input { data, offset: 0 });
                }
            }
            TapAction::Resize { .. } => {
                q.items.retain(|it| !matches!(it, TapAction::Resize { .. }));
                if q.items.len() >= MAX_TAP_ACTIONS {
                    return false;
                }
                q.items.push_back(act);
            }
            TapAction::SyncState => {
                if !q.items.iter().any(|it| matches!(it, TapAction::SyncState)) {
                    if q.items.len() >= MAX_TAP_ACTIONS {
                        return false;
                    }
                    q.items.push_back(TapAction::SyncState);
                }
            }
            other => {
                if q.items.len() >= MAX_TAP_ACTIONS {
                    return false;
                }
                q.items.push_back(other);
            }
        }
        self.wake_broker();
        true
    }
}
