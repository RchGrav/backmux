//! Backmux `HolderHooks` implementation:
//!   - Vault `SecretMasker` (`MaskStream`) output redaction before VT/record/stream
//!   - Idle-typing `pty_msg` queue with optional non-blocking wake pipe fd
//!   - Atomic `0600` process metadata & exit-code stamp

use super::pty_typing::{env_hold_ms, PtyTyping};
use crate::vault::mask::{MaskStream, SecretMasker};
use serde_json::json;
use std::collections::VecDeque;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use th::pinot::hooks::HolderHooks;

/// Optional metadata exit stamp written atomically (`0600`) when the child exits.
#[derive(Clone, Debug)]
pub struct MetaStampConfig {
    pub path: PathBuf,
    pub session_id: String,
}

/// Unified Backmux hooks plugged into `th::pinot::holder::run_holder` and `run_wss_holder`.
pub struct BackmuxHolderHooks {
    mask_stream: Option<MaskStream>,
    typing: PtyTyping,
    hold_ms: i64,
    queue: Arc<Mutex<VecDeque<Vec<u8>>>>,
    wake_wr: Option<i32>,
    meta: Option<MetaStampConfig>,
    tombstoned: Arc<AtomicBool>,
    clock_fn: fn() -> i64,
}

fn default_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl BackmuxHolderHooks {
    pub fn new(
        masker: Option<Arc<SecretMasker>>,
        meta: Option<MetaStampConfig>,
    ) -> Self {
        let mask_stream = masker.filter(|m| !m.is_empty()).map(MaskStream::new);
        Self {
            mask_stream,
            typing: PtyTyping::new(),
            hold_ms: env_hold_ms(),
            queue: Arc::new(Mutex::new(VecDeque::new())),
            wake_wr: None,
            meta,
            tombstoned: Arc::new(AtomicBool::new(false)),
            clock_fn: default_now_ms,
        }
    }

    pub fn with_hold_ms(mut self, hold_ms: i64) -> Self {
        self.hold_ms = hold_ms.max(0);
        self
    }

    pub fn with_wake_fd(mut self, wake_wr: i32) -> Self {
        self.wake_wr = Some(wake_wr);
        self
    }

    #[cfg(test)]
    pub(crate) fn with_clock(mut self, f: fn() -> i64) -> Self {
        self.clock_fn = f;
        self
    }

    /// Handle for external producers (e.g. `backmux msg`) to enqueue messages
    /// and wake the holder's `poll()` loop without polling timers.
    pub fn msg_sender(&self) -> MsgQueueHandle {
        MsgQueueHandle {
            queue: Arc::clone(&self.queue),
            wake_wr: self.wake_wr,
        }
    }

    pub fn tombstone_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.tombstoned)
    }

    pub fn set_tombstoned(&self, on: bool) {
        self.tombstoned.store(on, Ordering::SeqCst);
    }

    pub fn is_tombstoned(&self) -> bool {
        self.tombstoned.load(Ordering::SeqCst)
    }

    pub fn is_typing_dirty(&self) -> bool {
        self.typing.is_dirty()
    }

    pub(crate) fn take_mask_stream(&mut self) -> Option<MaskStream> {
        self.mask_stream.take()
    }

    pub fn flush_masker_tail(&mut self) -> Option<Vec<u8>> {
        let ms = self.mask_stream.as_mut()?;
        let tail = ms.finish();
        (!tail.is_empty()).then_some(tail)
    }

    pub fn queued_len(&self) -> usize {
        self.queue.lock().unwrap_or_else(|p| p.into_inner()).len()
    }
}

/// Cloneable producer handle feeding a holder's idle-typing message queue.
#[derive(Clone)]
pub struct MsgQueueHandle {
    queue: Arc<Mutex<VecDeque<Vec<u8>>>>,
    wake_wr: Option<i32>,
}

impl MsgQueueHandle {
    pub fn enqueue(&self, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        self.queue
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push_back(bytes);
        if let Some(fd) = self.wake_wr {
            let b = [1u8];
            let _ = unsafe { libc::write(fd, b.as_ptr().cast(), 1) };
        }
    }
}

impl HolderHooks for BackmuxHolderHooks {
    fn filter_pty_output(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        let ms = self.mask_stream.as_mut()?;
        Some(ms.push(data))
    }

    fn on_user_input(&mut self, bytes: &[u8]) {
        let now = (self.clock_fn)();
        self.typing.on_input(bytes, now);
    }

    fn poll_queued_input(&mut self) -> Option<Vec<u8>> {
        let now = (self.clock_fn)();
        if self.typing.should_hold(now, self.hold_ms) {
            return None;
        }
        self.queue
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pop_front()
    }

    fn on_child_exit(&mut self, code: i32) {
        if let Some(meta) = &self.meta {
            let body = json!({
                "session_id": meta.session_id,
                "exit_code": code,
                "exited_ms": default_now_ms(),
                "tombstoned": self.tombstoned.load(Ordering::SeqCst),
            });
            if let Ok(bytes) = serde_json::to_vec_pretty(&body) {
                let _ = write_private_atomic(&meta.path, &bytes);
            }
        }
    }
}

/// Write `data` atomically to `path` with mode `0600` (`O_NOFOLLOW`).
pub fn write_private_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    drop(f);
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Load a `SecretMasker` from `KEY=VAL` strings and/or Vault credential names.
pub fn build_masker_from_pairs(pairs: &[(String, String)]) -> Result<Option<Arc<SecretMasker>>, String> {
    if pairs.is_empty() {
        return Ok(None);
    }
    let iter = pairs.iter().map(|(k, v)| (k.as_str(), v.as_str()));
    let m = SecretMasker::from_pairs(iter).map_err(|e| e.to_string())?;
    Ok((!m.is_empty()).then(|| Arc::new(m)))
}

/// Create a non-blocking `O_CLOEXEC` wakeup pipe `(read_fd, write_fd)`.
pub fn make_wake_pipe() -> std::io::Result<(i32, i32)> {
    let mut fds = [0i32; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    for fd in fds {
        unsafe {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            let fl = libc::fcntl(fd, libc::F_GETFL, 0);
            libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK);
        }
    }
    Ok((fds[0], fds[1]))
}
