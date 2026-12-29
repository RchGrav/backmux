//! Async tail-first bounded chat log loader for `chat/<me>.log` and
//! `links/chat-*.log`. Parses on a background thread and wakes the compositor
//! via a non-blocking Unix pipe so opening chat with a 10+ MiB log never stalls.
use super::BmChatHistory;
use libc::c_char;
use std::collections::VecDeque;
use std::ffi::CStr;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, MutexGuard,
};
use std::thread::{self, JoinHandle};

/// Maximum bytes read from the tail of each chat log during initial async open.
/// Covers far more than `CHAT_MAX_MSGS` (300) while bounding 10+ MiB logs to ~1 ms.
const TAIL_PAGE_BYTES: u64 = 256 * 1024;
/// Maximum total historical lines delivered to the compositor in one initial batch.
const MAX_BATCH_LINES: usize = 2_048;

#[derive(Clone, Debug)]
pub(super) struct LogSource {
    pub(super) peer_id: Option<String>,
    pub(super) path: PathBuf,
    pub(super) limit: Option<u64>,
    pub(super) machine: Option<String>,
    pub(super) known_as: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ParsedLine {
    pub(super) at: i64,
    pub(super) order: usize,
    pub(super) mine: bool,
    pub(super) peer_id: Option<String>,
    pub(super) line_offset: u64,
    pub(super) peer: String,
    pub(super) text: Vec<u8>,
}

fn lock_queue(m: &Mutex<VecDeque<ParsedLine>>) -> MutexGuard<'_, VecDeque<ParsedLine>> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn make_nonblock_pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [-1i32; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    for fd in fds {
        unsafe {
            let fl = libc::fcntl(fd, libc::F_GETFL);
            if fl >= 0 {
                let _ = libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK);
            }
            let _ = libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
    }
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

fn drain_fd(fd: i32) {
    let mut buf = [0u8; 64];
    loop {
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n > 0 {
            continue;
        }
        if n < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        break;
    }
}

fn signal_fd(fd: i32) {
    let b = [1u8; 1];
    loop {
        let n = unsafe { libc::write(fd, b.as_ptr().cast(), 1) };
        if n < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        break;
    }
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn normalize_peer(raw: &str, machine: Option<&str>, known_as: Option<&str>) -> String {
    match (raw.split_once('@'), machine) {
        (None, Some(m)) => format!("{raw}@{m}"),
        (Some((name, host)), Some(_)) if known_as == Some(host) => name.to_owned(),
        _ => raw.to_owned(),
    }
}

fn parse_log_line(
    raw_line: &str,
    line_offset: u64,
    order: usize,
    src: &LogSource,
) -> Option<ParsedLine> {
    let line = raw_line.strip_suffix('\n')?;
    let mut parts = line.splitn(4, ' ');
    let at = parts.next()?.parse::<i64>().ok()?;
    let dir = parts.next()?;
    if dir.len() != 1 {
        return None;
    }
    let dir_byte = dir.as_bytes()[0];
    let peer_raw = parts.next()?;
    let hex_str = parts.next().unwrap_or("").trim_start_matches(' ');
    let hex_bytes = hex_str.as_bytes();
    let mut text = Vec::with_capacity(hex_bytes.len() / 2);
    for pair in hex_bytes.as_chunks::<2>().0 {
        let (Some(hi), Some(lo)) = (hex_nibble(pair[0]), hex_nibble(pair[1])) else {
            break;
        };
        text.push((hi << 4) | lo);
    }
    Some(ParsedLine {
        at,
        order,
        mine: dir_byte == b'>',
        peer_id: src.peer_id.clone(),
        line_offset,
        peer: normalize_peer(peer_raw, src.machine.as_deref(), src.known_as.as_deref()),
        text,
    })
}

fn read_tail_page(
    src: &LogSource,
    tail_bytes: u64,
    cancel: &AtomicBool,
    out: &mut Vec<ParsedLine>,
) {
    let Ok(mut file) = File::open(&src.path) else {
        return;
    };
    let Ok(meta) = file.metadata() else {
        return;
    };
    let file_len = meta.len();
    let end = src.limit.map_or(file_len, |lim| lim.min(file_len));
    if end == 0 {
        return;
    }
    let mut off = end.saturating_sub(tail_bytes);
    if file.seek(SeekFrom::Start(off)).is_err() {
        return;
    }
    let mut reader = BufReader::new(file);
    let mut buf = Vec::<u8>::new();
    // Byte-oriented read_until avoids failing on split multibyte UTF-8 when
    // discarding a partial first line after seeking into the middle of a log.
    if off > 0 {
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                off = off.saturating_add(n as u64);
                buf.clear();
            }
        }
    }
    while off < end {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        buf.clear();
        let Ok(n) = reader.read_until(b'\n', &mut buf) else {
            break;
        };
        if n == 0 {
            break;
        }
        let line_off = off;
        off = off.saturating_add(n as u64);
        if off > end {
            break;
        }
        if let Ok(line_str) = std::str::from_utf8(&buf) {
            if let Some(parsed) = parse_log_line(line_str, line_off, out.len(), src) {
                out.push(parsed);
            }
        }
    }
}

pub(super) struct AsyncLoader {
    staged: Vec<LogSource>,
    wake_r: Option<OwnedFd>,
    cancel: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    ready: Arc<Mutex<VecDeque<ParsedLine>>>,
    worker: Option<JoinHandle<()>>,
    /// Scratch buffer keeping the last popped line alive across one FFI borrow.
    current_peer: Vec<u8>,
    current_text: Vec<u8>,
}

impl Default for AsyncLoader {
    fn default() -> Self {
        Self {
            staged: Vec::new(),
            wake_r: None,
            cancel: Arc::new(AtomicBool::new(false)),
            done: Arc::new(AtomicBool::new(true)),
            ready: Arc::new(Mutex::new(VecDeque::new())),
            worker: None,
            current_peer: Vec::new(),
            current_text: Vec::new(),
        }
    }
}

impl AsyncLoader {
    pub(super) fn stage(&mut self, src: LogSource) {
        self.staged.push(src);
    }

    pub(super) fn fd(&self) -> i32 {
        self.wake_r.as_ref().map_or(-1, AsRawFd::as_raw_fd)
    }

    pub(super) fn start(&mut self) -> bool {
        self.stop_worker();
        lock_queue(&self.ready).clear();
        let sources = std::mem::take(&mut self.staged);
        if sources.is_empty() {
            return false;
        }
        let Ok((wake_r, wake_w)) = make_nonblock_pipe() else {
            return false;
        };
        self.wake_r = Some(wake_r);
        self.cancel = Arc::new(AtomicBool::new(false));
        self.done = Arc::new(AtomicBool::new(false));
        let cancel = Arc::clone(&self.cancel);
        let done = Arc::clone(&self.done);
        let ready = Arc::clone(&self.ready);
        let handle = thread::Builder::new()
            .name("chat-hist-load".into())
            .spawn(move || {
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    let mut lines = Vec::new();
                    for src in &sources {
                        if cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        read_tail_page(src, TAIL_PAGE_BYTES, &cancel, &mut lines);
                    }
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    lines.sort_by(|a, b| a.at.cmp(&b.at).then(a.order.cmp(&b.order)));
                    if lines.len() > MAX_BATCH_LINES {
                        let drop_n = lines.len() - MAX_BATCH_LINES;
                        lines.drain(..drop_n);
                    }
                    lock_queue(&ready).extend(lines);
                }));
                done.store(true, Ordering::Release);
                signal_fd(wake_w.as_raw_fd());
            });
        match handle {
            Ok(h) => {
                self.worker = Some(h);
                true
            }
            Err(_) => {
                self.done.store(true, Ordering::Release);
                self.wake_r = None;
                false
            }
        }
    }

    pub(super) fn drain_wake(&self) {
        if let Some(fd) = &self.wake_r {
            drain_fd(fd.as_raw_fd());
        }
    }

    pub(super) fn pop(&mut self) -> Option<ParsedLine> {
        lock_queue(&self.ready).pop_front()
    }

    pub(super) fn finish_if_empty(&mut self) {
        // Only tear down the worker once it has finished producing its batch;
        // a premature take_line while the worker is still running must not cancel it.
        if self.done.load(Ordering::Acquire) && lock_queue(&self.ready).is_empty() {
            self.stop_worker();
        }
    }

    fn stop_worker(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
        self.done.store(true, Ordering::Release);
        self.wake_r = None;
    }
}

impl Drop for AsyncLoader {
    fn drop(&mut self) {
        self.stop_worker();
    }
}

#[repr(C)]
pub struct BmChatHistoryLine {
    pub at: i64,
    pub mine: bool,
    pub peer: *const c_char,
    pub text: *const c_char,
    pub text_len: usize,
}

unsafe fn opt_str<'a>(ptr: *const c_char) -> Option<&'a str> {
    if ptr.is_null() {
        return None;
    }
    CStr::from_ptr(ptr).to_str().ok().filter(|s| !s.is_empty())
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_history_stage_source(
    h: *mut BmChatHistory,
    peer_id: *const c_char,
    path: *const c_char,
    limit: i64,
    machine: *const c_char,
    known_as: *const c_char,
) {
    let Some(h) = h.as_mut() else { return };
    let Some(path) = opt_str(path) else { return };
    h.loader.stage(LogSource {
        peer_id: opt_str(peer_id).map(str::to_owned),
        path: PathBuf::from(path),
        limit: (limit >= 0).then_some(limit as u64),
        machine: opt_str(machine).map(str::to_owned),
        known_as: opt_str(known_as).map(str::to_owned),
    });
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_history_start_async(h: *mut BmChatHistory) -> bool {
    h.as_mut().is_some_and(|h| h.loader.start())
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_history_fd(h: *const BmChatHistory) -> i32 {
    h.as_ref().map_or(-1, |h| h.loader.fd())
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_history_take_line(
    h: *mut BmChatHistory,
    out: *mut BmChatHistoryLine,
) -> bool {
    let (Some(h), Some(out)) = (h.as_mut(), out.as_mut()) else {
        return false;
    };
    h.loader.drain_wake();
    while let Some(line) = h.loader.pop() {
        if let Some(pid) = &line.peer_id {
            if !h.admit_line(pid, line.line_offset) {
                continue;
            }
        }
        h.loader.current_peer.clear();
        h.loader.current_peer.extend_from_slice(line.peer.as_bytes());
        h.loader.current_peer.push(0);
        h.loader.current_text.clear();
        h.loader.current_text.extend_from_slice(&line.text);
        h.loader.current_text.push(0);
        *out = BmChatHistoryLine {
            at: line.at,
            mine: line.mine,
            peer: h.loader.current_peer.as_ptr().cast(),
            text: h.loader.current_text.as_ptr().cast(),
            text_len: line.text.len(),
        };
        return true;
    }
    h.loader.finish_if_empty();
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn async_tail_loader_handles_12mib_log_bounded_and_premature_take() {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "bm-chat-biglog-{}-{}.log",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        {
            let mut f = File::create(&path).unwrap();
            let payload_hex = "68656c6c6f20776f726c6420".repeat(4);
            for i in 0..100_000i64 {
                writeln!(f, "{} < peer_a {}", 1_700_000_000 + i, payload_hex).unwrap();
            }
            writeln!(f, "1700999999 > peer_b 66696e616c").unwrap();
        }
        assert!(fs::metadata(&path).unwrap().len() > 10 * 1024 * 1024);

        let mut h = BmChatHistory::new();
        h.loader.stage(LogSource {
            peer_id: None,
            path: path.clone(),
            limit: None,
            machine: None,
            known_as: None,
        });
        assert!(h.loader.start());
        let fd = h.loader.fd();
        assert!(fd >= 0);

        let mut line = BmChatHistoryLine {
            at: 0,
            mine: false,
            peer: std::ptr::null(),
            text: std::ptr::null(),
            text_len: 0,
        };
        // Premature take_line before worker completion must NOT cancel the worker.
        let mut count = 0usize;
        let mut last_at = 0i64;
        let mut last_text = Vec::new();
        unsafe {
            while bm_chat_history_take_line(&mut h, &mut line) {
                last_at = line.at;
                last_text =
                    std::slice::from_raw_parts(line.text.cast::<u8>(), line.text_len).to_vec();
                count += 1;
            }
            if h.loader.fd() >= 0 {
                let mut pfd = libc::pollfd {
                    fd: h.loader.fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                assert!(libc::poll(&mut pfd, 1, 5000) > 0, "wake pipe timed out");
                while bm_chat_history_take_line(&mut h, &mut line) {
                    assert!(line.at >= last_at);
                    last_at = line.at;
                    last_text =
                        std::slice::from_raw_parts(line.text.cast::<u8>(), line.text_len).to_vec();
                    count += 1;
                }
            }
        }
        assert!(count > 0 && count <= MAX_BATCH_LINES);
        assert_eq!(last_at, 1_700_999_999);
        assert_eq!(last_text, b"final");
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn tail_seek_survives_split_multibyte_utf8_on_discarded_first_line() {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "bm-chat-utf8-{}-{}.log",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        {
            let mut f = File::create(&path).unwrap();
            // Fill prefix with 4-byte emoji bytes so seeking to `end - 48` lands
            // directly inside a multibyte UTF-8 sequence on the discarded line.
            f.write_all(&[0xf0, 0x9f, 0x9a, 0x80].repeat(40)).unwrap();
            writeln!(f).unwrap();
            writeln!(f, "1700000100 < peer_u 6f6b").unwrap();
        }
        let src = LogSource {
            peer_id: None,
            path: path.clone(),
            limit: None,
            machine: None,
            known_as: None,
        };
        let mut out = Vec::new();
        read_tail_page(&src, 48, &AtomicBool::new(false), &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].at, 1_700_000_100);
        assert_eq!(out[0].text, b"ok");
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn peer_normalization_matches_linked_rules() {
        let src = LogSource {
            peer_id: Some("0123456789abcdef".into()),
            path: PathBuf::new(),
            limit: None,
            machine: Some("remote".into()),
            known_as: Some("local".into()),
        };
        let p1 = parse_log_line("100 < agent1 6869\n", 0, 0, &src).unwrap();
        assert_eq!(p1.peer, "agent1@remote");
        assert_eq!(p1.text, b"hi");
        let p2 = parse_log_line("101 > agent2@local 6f6b\n", 20, 1, &src).unwrap();
        assert_eq!(p2.peer, "agent2");
        assert!(p2.mine);
        assert_eq!(p2.text, b"ok");
    }
}
