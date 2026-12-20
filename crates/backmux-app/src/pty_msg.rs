//! Active-user-typing detector for incoming PTY `backmux msg` delivery.
//! Holds incoming PTY messages while the user has an unsent line in progress
//! so a message never cuts off or auto-submits half-typed text.
use libc::{c_char, c_int};
use std::ffi::CStr;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::slice;

const DEFAULT_HOLD_MS: i64 = 15_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EscState {
    Ground,
    Esc,
    Csi {
        private: bool,
        param_start: bool,
        param: u32,
    },
    /// Legacy X10 mouse report (`ESC [ M` followed by 3 raw bytes).
    X10Mouse {
        remaining: u8,
    },
    Osc,
    OscEsc,
}

pub struct BmPtyTyping {
    dirty: bool,
    approx_len: usize,
    last_input_ms: Option<i64>,
    esc: EscState,
}

impl BmPtyTyping {
    fn new() -> Self {
        Self {
            dirty: false,
            approx_len: 0,
            last_input_ms: None,
            esc: EscState::Ground,
        }
    }

    fn clear(&mut self) {
        self.dirty = false;
        self.approx_len = 0;
        self.last_input_ms = None;
    }

    fn touch(&mut self, now_ms: i64, inc: usize) {
        self.dirty = true;
        self.approx_len = self.approx_len.saturating_add(inc);
        self.last_input_ms = Some(now_ms);
    }

    fn backspace(&mut self, now_ms: i64) {
        self.approx_len = self.approx_len.saturating_sub(1);
        if self.approx_len == 0 {
            self.clear();
        } else {
            self.last_input_ms = Some(now_ms);
        }
    }

    pub fn on_detach(&mut self) {
        self.clear();
        self.esc = EscState::Ground;
    }

    pub fn on_input(&mut self, bytes: &[u8], now_ms: i64) {
        for &b in bytes {
            match self.esc {
                EscState::Ground => match b {
                    0x1b => self.esc = EscState::Esc,
                    b'\r' | b'\n' | 0x03 | 0x04 | 0x15 => self.clear(),
                    0x7f | 0x08 => self.backspace(now_ms),
                    b'\t' => self.touch(now_ms, 1),
                    0x20..=0x7e => self.touch(now_ms, 1),
                    // UTF-8 lead bytes count as one character; continuation bytes do not double-count.
                    0xc0..=0xff => self.touch(now_ms, 1),
                    0x80..=0xbf => {
                        if self.dirty {
                            self.last_input_ms = Some(now_ms);
                        }
                    }
                    // Other Ctrl keys (Ctrl-A/E/W/K/etc.): editing if already dirty.
                    0x01 | 0x02 | 0x05 | 0x06 | 0x0b | 0x0e | 0x10 | 0x17 | 0x19
                        if self.dirty =>
                    {
                        self.last_input_ms = Some(now_ms);
                    }
                    _ => {}
                },
                EscState::Esc => match b {
                    b'[' => {
                        self.esc = EscState::Csi {
                            private: false,
                            param_start: true,
                            param: 0,
                        }
                    }
                    b']' => self.esc = EscState::Osc,
                    // Alt + printable key counts as editing; Esc alone returns to ground.
                    0x20..=0x7e => {
                        self.esc = EscState::Ground;
                        if b == b'\x1b' {
                            self.esc = EscState::Esc;
                        } else {
                            self.touch(now_ms, 1);
                        }
                    }
                    0x1b => {}
                    _ => self.esc = EscState::Ground,
                },
                EscState::Csi {
                    private,
                    param_start,
                    param,
                } => {
                    if param_start && b == b'M' {
                        self.esc = EscState::X10Mouse { remaining: 3 };
                    } else if param_start && (b == b'<' || b == b'?' || b == b'>') {
                        self.esc = EscState::Csi {
                            private: true,
                            param_start: false,
                            param: 0,
                        };
                    } else if b.is_ascii_digit() {
                        self.esc = EscState::Csi {
                            private,
                            param_start: false,
                            param: param.saturating_mul(10).saturating_add((b - b'0') as u32),
                        };
                    } else if (0x30..=0x3f).contains(&b) || (0x20..=0x2f).contains(&b) {
                        self.esc = EscState::Csi {
                            private,
                            param_start: false,
                            param,
                        };
                    } else if (0x40..=0x7e).contains(&b) {
                        self.esc = EscState::Ground;
                        // CSI-u plain Enter (\x1b[13u) clears the active line just like \r/\n.
                        if !private && b == b'u' && param == 13 {
                            self.clear();
                            continue;
                        }
                        // Ignore focus (I/O), mouse (M/m), DSR/DA replies (R/c/n),
                        // and bracketed paste end (201~).
                        let ignored = private && matches!(b, b'M' | b'm' | b'R' | b'c' | b'n')
                            || matches!(b, b'I' | b'O' | b'R' | b'c' | b'n')
                            || (b == b'~' && param == 201);
                        if !ignored
                            && matches!(b, b'A'..=b'D' | b'H' | b'F' | b'~')
                            && ((b == b'~' && param == 200) || self.dirty)
                        {
                            self.touch(now_ms, 0);
                        }
                    } else if b == 0x1b {
                        self.esc = EscState::Esc;
                    } else {
                        self.esc = EscState::Ground;
                    }
                }
                EscState::X10Mouse { remaining } => {
                    if remaining <= 1 {
                        self.esc = EscState::Ground;
                    } else {
                        self.esc = EscState::X10Mouse {
                            remaining: remaining - 1,
                        };
                    }
                }
                EscState::Osc => {
                    if b == 0x07 {
                        self.esc = EscState::Ground;
                    } else if b == 0x1b {
                        self.esc = EscState::OscEsc;
                    }
                }
                EscState::OscEsc => {
                    if b == b'\\' {
                        self.esc = EscState::Ground;
                    } else if b == 0x1b {
                        self.esc = EscState::OscEsc;
                    } else {
                        self.esc = EscState::Osc;
                    }
                }
            }
        }
    }

    pub fn delay_ms(&self, now_ms: i64, hold_ms: i64) -> i64 {
        if !self.dirty || hold_ms <= 0 {
            return 0;
        }
        let Some(last) = self.last_input_ms else {
            return 0;
        };
        let deadline = last.saturating_add(hold_ms);
        (deadline - now_ms).max(0)
    }
}

#[no_mangle]
pub extern "C" fn bm_pty_typing_open() -> *mut BmPtyTyping {
    Box::into_raw(Box::new(BmPtyTyping::new()))
}

#[no_mangle]
pub unsafe extern "C" fn bm_pty_typing_close(t: *mut BmPtyTyping) {
    if !t.is_null() {
        drop(Box::from_raw(t));
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_pty_typing_on_input(
    t: *mut BmPtyTyping,
    bytes: *const u8,
    len: usize,
    now_ms: i64,
) {
    if t.is_null() || bytes.is_null() || len == 0 {
        return;
    }
    (*t).on_input(slice::from_raw_parts(bytes, len), now_ms);
}

#[no_mangle]
pub unsafe extern "C" fn bm_pty_typing_on_detach(t: *mut BmPtyTyping) {
    if !t.is_null() {
        (*t).on_detach();
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_pty_typing_delay_ms(
    t: *const BmPtyTyping,
    now_ms: i64,
    hold_ms: i64,
) -> i64 {
    if t.is_null() {
        return 0;
    }
    (*t).delay_ms(now_ms, hold_ms)
}

#[no_mangle]
pub unsafe extern "C" fn bm_pty_typing_is_dirty(t: *const BmPtyTyping) -> bool {
    !t.is_null() && (*t).dirty
}

/// Read `BACKMUX_PTY_MSG_HOLD_MS` (default 15,000 ms; <= 0 disables hold).
#[no_mangle]
pub extern "C" fn bm_pty_msg_hold_ms() -> i64 {
    match std::env::var("BACKMUX_PTY_MSG_HOLD_MS") {
        Ok(val) => val.trim().parse::<i64>().unwrap_or(DEFAULT_HOLD_MS).max(0),
        Err(_) => DEFAULT_HOLD_MS,
    }
}

fn valid_run_id_component(run_id: &str) -> bool {
    !run_id.is_empty()
        && !run_id.contains('/')
        && !run_id.contains('\\')
        && !run_id.contains("..")
        && !run_id.contains('\0')
}

/// Sync `<console_dir>/<run_id>.queued`: unlink when `count <= 0`, or write
/// `"<count>\n"` atomically (0600) when `count > 0`.
#[no_mangle]
pub unsafe extern "C" fn bm_pty_queued_sync(
    console_dir: *const c_char,
    run_id: *const c_char,
    count: c_int,
) {
    if console_dir.is_null() || run_id.is_null() {
        return;
    }
    let (Ok(dir), Ok(id)) = (
        CStr::from_ptr(console_dir).to_str(),
        CStr::from_ptr(run_id).to_str(),
    ) else {
        return;
    };
    if dir.is_empty() || !valid_run_id_component(id) {
        return;
    }
    let path = Path::new(dir).join(format!("{id}.queued"));
    if count <= 0 {
        let _ = std::fs::remove_file(&path);
        return;
    }
    let tmp = Path::new(dir).join(format!("{id}.queued.tmp.{}", std::process::id()));
    let body = format!("{count}\n");
    let ok = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp)
        .and_then(|mut f| std::io::Write::write_all(&mut f, body.as_bytes()))
        .is_ok();
    if ok {
        if std::fs::rename(&tmp, &path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printable_holds_and_submit_or_cancel_clears() {
        let mut t = BmPtyTyping::new();
        assert_eq!(t.delay_ms(1000, 15_000), 0);
        t.on_input(b"hello", 1000);
        assert!(t.dirty);
        assert_eq!(t.delay_ms(5000, 15_000), 11_000);
        assert_eq!(t.delay_ms(16_000, 15_000), 0);
        // hold_ms == 0 disables hold immediately.
        assert_eq!(t.delay_ms(1000, 0), 0);

        for terminator in [b"\r", b"\n", b"\x03", b"\x04", b"\x15"] {
            t.on_input(b"draft", 2000);
            assert!(t.dirty);
            t.on_input(terminator, 2100);
            assert!(!t.dirty);
            assert_eq!(t.delay_ms(2100, 15_000), 0);
        }
    }

    #[test]
    fn backspace_to_zero_clears_dirty() {
        let mut t = BmPtyTyping::new();
        t.on_input(b"ab", 1000);
        assert!(t.dirty);
        t.on_input(b"\x7f", 1100);
        assert!(t.dirty);
        assert_eq!(t.delay_ms(1200, 15_000), 14_900);
        t.on_input(b"\x08", 1300);
        assert!(!t.dirty);
        assert_eq!(t.delay_ms(1300, 15_000), 0);
    }

    #[test]
    fn ignores_focus_mouse_osc_and_dsr_even_split_across_reads() {
        let mut t = BmPtyTyping::new();
        t.on_input(b"\x1b[I\x1b[O", 1000);
        t.on_input(b"\x1b[<35;12;", 1100);
        t.on_input(b"34M", 1150);
        t.on_input(b"\x1b[M !#", 1200);
        t.on_input(b"\x1b]11;rgb:0000/0000/0000\x07", 1300);
        t.on_input(b"\x1b]10;rgb:ffff/ffff/ffff\x1b\\", 1350);
        t.on_input(b"\x1b[12;34R", 1400);
        assert!(!t.dirty);
        assert_eq!(t.delay_ms(1400, 15_000), 0);
    }

    #[test]
    fn detach_clears_dirty_and_escape_state() {
        let mut t = BmPtyTyping::new();
        t.on_input(b"abc\x1b[<12;", 1000);
        assert!(t.dirty);
        t.on_detach();
        assert!(!t.dirty);
        t.on_input(b"x", 1100);
        assert!(t.dirty);
    }

    #[test]
    fn utf8_multibyte_counts_as_one_character() {
        let mut t = BmPtyTyping::new();
        t.on_input("é".as_bytes(), 1000);
        assert!(t.dirty);
        t.on_input(b"\x7f", 1100);
        assert!(!t.dirty);
    }

    #[test]
    fn bracketed_paste_start_sets_dirty_and_end_alone_is_ignored() {
        let mut t = BmPtyTyping::new();
        t.on_input(b"\x1b[201~", 1000);
        assert!(!t.dirty);
        t.on_input(b"\x1b[200~", 1100);
        assert!(t.dirty);
        assert_eq!(t.delay_ms(1200, 15_000), 14_900);
    }

    #[test]
    fn queued_sync_writes_updates_and_unlinks() {
        use std::ffi::CString;
        let dir = std::env::temp_dir().join(format!(
            "backmux-pty-queued-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("0123456789ab.queued");
        let cdir = CString::new(dir.to_str().unwrap()).unwrap();
        let cid = CString::new("0123456789ab").unwrap();
        unsafe {
            bm_pty_queued_sync(cdir.as_ptr(), cid.as_ptr(), 2);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "2\n");
            bm_pty_queued_sync(cdir.as_ptr(), cid.as_ptr(), 1);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "1\n");
            bm_pty_queued_sync(cdir.as_ptr(), cid.as_ptr(), 0);
            assert!(!path.exists());
            // Reject traversal in run_id.
            let bad = CString::new("../escape").unwrap();
            bm_pty_queued_sync(cdir.as_ptr(), bad.as_ptr(), 1);
            assert!(!dir.join("../escape.queued").exists());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn csi_u_plain_enter_clears_dirty() {
        let mut t = BmPtyTyping::new();
        t.on_input(b"draft", 1000);
        assert!(t.dirty);
        t.on_input(b"\x1b[13u", 1100);
        assert!(!t.dirty);
        assert_eq!(t.delay_ms(1100, 15_000), 0);
    }
}
