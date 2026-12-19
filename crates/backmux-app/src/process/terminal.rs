//! The console client borrows a native process observation. The renderer
//! returns an owned buffer. No borrowed pointer escapes this adapter.
use super::{invalid, ok, Snapshot};
use backmux::api::terminal::{
    Capture, Condition, Cursor, Endpoint, ExchangeError, Format, Frame, Limit, Point, SavedMatch,
};
use libc::{c_char, c_int, c_void};
use std::{
    ffi::{CStr, CString},
    io,
    mem::MaybeUninit,
    os::fd::AsRawFd,
    ptr, slice,
    sync::Arc,
};

#[repr(C)]
struct Options {
    masker: *mut c_void,
    alt: bool,
    png: bool,
    ruler: bool,
    grid: bool,
    cursor_ring: bool,
    no_ruler: bool,
    no_mouse_marker: bool,
    no_footer: bool,
    scale: c_int,
    timeout_ms: c_int,
    wake: c_int,
}

#[repr(C)]
struct Data {
    bytes: *mut u8,
    len: usize,
    seq: u64,
    idle_ms: u32,
    exit_code: c_int,
    mouse: c_int,
    mouse_row: c_int,
    mouse_col: c_int,
    rows: u16,
    cols: u16,
    cursor_row: u16,
    cursor_col: u16,
    running: bool,
    cursor_visible: bool,
    alt_screen: bool,
    paste: bool,
    cursor_keys: bool,
    size_by_agent: bool,
    title: [c_char; 256],
}

extern "C" {
    fn bm_terminal_keys(keys: *const *const c_char, count: usize) -> c_int;
    fn bm_terminal_exchange(
        target: *mut c_void,
        request: *const u8,
        len: usize,
        timeout_ms: c_int,
        wake: c_int,
        reply: *mut *mut u8,
        reply_len: *mut usize,
        submitted: *mut bool,
    ) -> c_int;
    fn bm_terminal_frame(
        target: *mut c_void,
        wire: *const u8,
        len: usize,
        options: *const Options,
        out: *mut Data,
    ) -> c_int;
    fn bm_terminal_match(
        target: *mut c_void,
        pattern: *const c_char,
        regex: bool,
        since: *const c_char,
        timeout_ms: c_int,
        wake: c_int,
        hit: *mut bool,
        seq: *mut u64,
        exit_code: *mut c_int,
    ) -> c_int;
}

struct Buffer(*mut u8, usize);

impl AsRef<[u8]> for Buffer {
    fn as_ref(&self) -> &[u8] {
        unsafe { slice::from_raw_parts(self.0, self.1) }
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        unsafe { libc::free(self.0.cast()) }
    }
}

fn millis(limit: Limit<'_>) -> c_int {
    limit
        .duration
        .as_nanos()
        .div_ceil(1_000_000)
        .clamp(1, c_int::MAX as u128) as c_int
}

impl Endpoint for Snapshot {
    fn keys(&self, keys: &[&str]) -> io::Result<()> {
        let names: Vec<_> = keys
            .iter()
            .map(|s| CString::new(*s))
            .collect::<Result<_, _>>()?;
        let pointers: Vec<_> = names.iter().map(|key| key.as_ptr()).collect();
        ok(unsafe { bm_terminal_keys(pointers.as_ptr(), pointers.len()) })
    }

    fn exchange(
        &self,
        request: &[u8],
        limit: Limit<'_>,
    ) -> Result<Box<dyn AsRef<[u8]>>, ExchangeError> {
        let mut buffer = ptr::null_mut();
        let mut len = 0;
        let mut submitted = false;
        let code = unsafe {
            bm_terminal_exchange(
                self.0,
                request.as_ptr(),
                request.len(),
                millis(limit),
                limit.cancel.as_raw_fd(),
                &mut buffer,
                &mut len,
                &mut submitted,
            )
        };
        ok(code).map_err(|error| ExchangeError { error, submitted })?;
        Ok(Box::new(Buffer(buffer, len)))
    }

    fn capture(
        &self,
        wire: Option<&[u8]>,
        request: &Capture,
        masker: &Arc<backmux::vault::mask::SecretMasker>,
        limit: Limit<'_>,
    ) -> io::Result<Frame> {
        let mut mask = backmux::ffi_mask::bm_masker_t::shared(masker);
        let options = Options {
            masker: mask
                .as_mut()
                .map_or(ptr::null_mut(), |m| ptr::from_mut(m).cast()),
            alt: request.last_alt,
            png: request.format == Format::Png,
            ruler: request.format == Format::Ruler,
            grid: request.format == Format::Text,
            cursor_ring: request.cursor_ring.unwrap_or(true),
            no_ruler: request.no_ruler,
            no_mouse_marker: request.no_mouse_marker,
            no_footer: request.no_footer,
            scale: request.scale.unwrap_or_default().into(),
            timeout_ms: millis(limit),
            wake: limit.cancel.as_raw_fd(),
        };
        let mut out = MaybeUninit::<Data>::uninit();
        let (p, n) = wire.map_or((ptr::null(), 0), |data| (data.as_ptr(), data.len()));
        let frame = unsafe {
            ok(bm_terminal_frame(self.0, p, n, &options, out.as_mut_ptr()))?;
            out.assume_init()
        };
        let bytes = Buffer(frame.bytes, frame.len);
        if frame.len > 8 << 20 {
            return Err(io::Error::from_raw_os_error(libc::EFBIG));
        }
        let mut result = Frame {
            rows: frame.rows,
            cols: frame.cols,
            cursor: Cursor {
                position: Point {
                    row: frame.cursor_row,
                    col: frame.cursor_col,
                },
                visible: frame.cursor_visible,
            },
            last_mouse: match (frame.mouse_col.try_into(), frame.mouse_row.try_into()) {
                (Ok(col), Ok(row)) => Some(Point { col, row }),
                _ => None,
            },
            mouse: match frame.mouse {
                0 => "none",
                1 => "click",
                2 => "drag",
                3 => "move",
                _ => return Err(invalid(())),
            },
            size_set_by: if frame.size_by_agent {
                "resize"
            } else {
                "terminal"
            },
            cursor_keys: if frame.cursor_keys {
                "application"
            } else {
                "normal"
            },
            bracketed_paste: frame.paste,
            alt_screen: frame.alt_screen,
            output_seq: frame.seq,
            idle_ms: frame.idle_ms,
            running: frame.running,
            exit_code: (frame.exit_code >= 0).then_some(frame.exit_code),
            title: unsafe { CStr::from_ptr(frame.title.as_ptr()) }
                .to_string_lossy()
                .into_owned(),
            format: request.format,
            text: None,
            lines: None,
            image: None,
        };
        if options.png {
            let payload = bytes.as_ref();
            let end = payload.iter().position(|&b| b == 0).ok_or_else(|| invalid(()))?;
            result.text = Some(String::from_utf8_lossy(&payload[..end]).into_owned());
            result.image = Some(Arc::from(&payload[end + 1..]));
        } else {
            let text = String::from_utf8_lossy(bytes.as_ref());
            if request.format == Format::Json {
                result.lines = Some(text.split_terminator('\n').map(str::to_owned).collect());
            } else {
                result.text = Some(text.into_owned());
            }
        }
        Ok(result)
    }

    fn saved(&self, condition: &Condition, limit: Limit<'_>) -> io::Result<SavedMatch> {
        let pattern = condition
            .literal
            .as_ref()
            .or(condition.regex.as_ref())
            .map(|s| CString::new(s.as_bytes()))
            .transpose()?;
        let since = condition
            .since
            .map(|seq| CString::new(seq.to_string()))
            .transpose()?;
        let (mut matched, mut sequence, mut code) = (false, 0, -1);
        let pointer = |s: &Option<CString>| s.as_ref().map_or(ptr::null(), |s| s.as_ptr());
        ok(unsafe {
            bm_terminal_match(
                self.0,
                pointer(&pattern),
                condition.regex.is_some(),
                pointer(&since),
                millis(limit),
                limit.cancel.as_raw_fd(),
                &mut matched,
                &mut sequence,
                &mut code,
            )
        })?;
        Ok(SavedMatch {
            matched,
            sequence,
            exit_code: code.try_into().ok(),
        })
    }
}
