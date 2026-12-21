//! Active-user-typing detector C ABI shim wrapping `backmux::holder::pty_typing::PtyTyping`.
use backmux::holder::pty_typing::{env_hold_ms, PtyTyping};
#[cfg(test)]
use backmux::holder::pty_typing::DEFAULT_HOLD_MS;
use libc::c_char;
use std::ffi::CStr;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::slice;

pub struct BmPtyTyping(PtyTyping);

impl BmPtyTyping {
    fn new() -> Self {
        Self(PtyTyping::new())
    }

    #[inline]
    fn is_dirty(&self) -> bool {
        self.0.is_dirty()
    }

    #[inline]
    pub fn on_detach(&mut self) {
        self.0.on_detach();
    }

    #[inline]
    pub fn on_input(&mut self, bytes: &[u8], now_ms: i64) {
        self.0.on_input(bytes, now_ms);
    }

    #[inline]
    pub fn delay_ms(&self, now_ms: i64, hold_ms: i64) -> i64 {
        self.0.delay_ms(now_ms, hold_ms)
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
    !t.is_null() && (*t).is_dirty()
}

/// Read `BACKMUX_PTY_MSG_HOLD_MS` (default 180,000 ms / 3 min; <= 0 disables hold).
#[no_mangle]
pub extern "C" fn bm_pty_msg_hold_ms() -> i64 {
    env_hold_ms()
}

fn valid_run_id_component(run_id: &str) -> bool {
    !run_id.is_empty()
        && !run_id.contains('/')
        && !run_id.contains('\\')
        && !run_id.contains("..")
        && !run_id.contains('\0')
}

/// Sync `<console_dir>/<run_id>.queued`: unlink when `count == 0`, or write
/// `"<count>\n"` atomically (0600) when `count > 0`.
#[no_mangle]
pub unsafe extern "C" fn bm_pty_queued_sync(
    console_dir: *const c_char,
    run_id: *const c_char,
    count: u16,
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
    if count == 0 {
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
    fn default_hold_is_three_minutes() {
        assert_eq!(DEFAULT_HOLD_MS, 180_000);
        assert!(core::mem::size_of::<BmPtyTyping>() <= 24);
    }

    #[test]
    fn printable_holds_and_submit_or_cancel_clears() {
        let mut t = BmPtyTyping::new();
        assert_eq!(t.delay_ms(1000, DEFAULT_HOLD_MS), 0);
        t.on_input(b"hello", 1000);
        assert!(t.is_dirty());
        assert_eq!(t.delay_ms(5000, DEFAULT_HOLD_MS), 176_000);
        assert_eq!(t.delay_ms(181_000, DEFAULT_HOLD_MS), 0);
        assert_eq!(t.delay_ms(1000, 0), 0);

        for terminator in [b"\r", b"\n", b"\x03", b"\x04", b"\x15"] {
            t.on_input(b"draft", 2000);
            assert!(t.is_dirty());
            t.on_input(terminator, 2100);
            assert!(!t.is_dirty());
            assert_eq!(t.delay_ms(2100, DEFAULT_HOLD_MS), 0);
        }
    }

    #[test]
    fn backspace_to_zero_clears_dirty() {
        let mut t = BmPtyTyping::new();
        t.on_input(b"ab", 1000);
        assert!(t.is_dirty());
        t.on_input(b"\x7f", 1100);
        assert!(t.is_dirty());
        assert_eq!(t.delay_ms(1200, 15_000), 14_900);
        t.on_input(b"\x08", 1300);
        assert!(!t.is_dirty());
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
        assert!(!t.is_dirty());
        assert_eq!(t.delay_ms(1400, 15_000), 0);
    }

    #[test]
    fn detach_clears_dirty_and_escape_state() {
        let mut t = BmPtyTyping::new();
        t.on_input(b"abc\x1b[<12;", 1000);
        assert!(t.is_dirty());
        t.on_detach();
        assert!(!t.is_dirty());
        t.on_input(b"x", 1100);
        assert!(t.is_dirty());
    }

    #[test]
    fn utf8_multibyte_counts_as_one_character() {
        let mut t = BmPtyTyping::new();
        t.on_input("é".as_bytes(), 1000);
        assert!(t.is_dirty());
        t.on_input(b"\x7f", 1100);
        assert!(!t.is_dirty());
    }

    #[test]
    fn bracketed_paste_start_sets_dirty_and_end_alone_is_ignored() {
        let mut t = BmPtyTyping::new();
        t.on_input(b"\x1b[201~", 1000);
        assert!(!t.is_dirty());
        t.on_input(b"\x1b[200~", 1100);
        assert!(t.is_dirty());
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
        assert!(t.is_dirty());
        t.on_input(b"\x1b[13u", 1100);
        assert!(!t.is_dirty());
        assert_eq!(t.delay_ms(1100, 15_000), 0);
    }
}
