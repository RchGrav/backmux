//! Full-compositor Format 6 (`THK6`) recording, live streaming, and bidirectional
//! mouse/keyboard backchannel control.
//!
//! Supports two capture modes:
//! 1. `CaptureMode::GuiNoFx` (`1`) — Captures the complete `backmux` GUI (all split
//!    panes, dividers, name bars, status bar, chat, panels, Record Manager, prompts)
//!    *before* `mux_fx` applies ANSI animation overlays. Even while effects play on
//!    the attached terminal, they do not enter the recording. Eligible for persistence
//!    via `record-compositor on|off`.
//! 2. `CaptureMode::WholeWithFx` (`2`) — Captures the entire composited output
//!    *after* `mux_fx` overlays. Strictly transient (session-only): never enabled by
//!    default and never persisted across relaunches.

mod archive;
use std::ffi::CStr;
use std::fs;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Mutex;

use backmux::th::rec::mouse::MouseStep;
use backmux::th::rec::recorder::CellIn;
use backmux::th::rec::save::FileRecorder;
use backmux::th::rec::stream::{
    encode_packet, MouseLink, StreamHost, Subscriber, CAP_COMPOSITOR,
    CAP_COMPOSITOR_NO_FX, CAP_INPUT_KEYS, CAP_INPUT_MOUSE, CAP_RESIZE,
};
use backmux::th::SECOND_NS;
use libc::{c_char, c_int, c_void};

const SESSION_UNSET: i32 = -1;
static SESSION_MODE_OVERRIDE: AtomicI32 = AtomicI32::new(SESSION_UNSET);
static SESSION_STREAM_PATH: Mutex<Option<String>> = Mutex::new(None);

#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaptureMode {
    #[default]
    Off = 0,
    GuiNoFx = 1,
    WholeWithFx = 2,
}

impl CaptureMode {
    fn from_i32(v: i32) -> Self {
        match v {
            1 => CaptureMode::GuiNoFx,
            2 => CaptureMode::WholeWithFx,
            _ => CaptureMode::Off,
        }
    }

    fn capabilities(self) -> u32 {
        let mode_cap = if self == CaptureMode::WholeWithFx {
            CAP_COMPOSITOR
        } else {
            CAP_COMPOSITOR_NO_FX
        };
        CAP_INPUT_KEYS | CAP_INPUT_MOUSE | CAP_RESIZE | mode_cap
    }
}

/// Exact `#[repr(C)]` match of `struct backmux_cell` (`include/backmux/screen.h`).
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct BackmuxCell {
    pub ch: u32,
    pub marks: u32,
    pub width: u8,
    pub attrs: u8,
    pub flags: u8,
    pub fg: [u8; 3],
    pub bg: [u8; 3],
    pub fg_idx: u8,
    pub bg_idx: u8,
    pub link: u16,
}

const BACKMUX_ATTR_BOLD: u8 = 0x01;
const BACKMUX_ATTR_ITALIC: u8 = 0x02;
const BACKMUX_ATTR_UNDERLINE: u8 = 0x04;
const BACKMUX_ATTR_REVERSE: u8 = 0x08;
const BACKMUX_ATTR_STRIKE: u8 = 0x10;
const BACKMUX_ATTR_BLINK: u8 = 0x20;
const BACKMUX_ATTR_CONCEAL: u8 = 0x40;
const BACKMUX_ATTR_DIM: u8 = 0x80;

const BACKMUX_CELL_FG_DEFAULT: u8 = 0x01;
const BACKMUX_CELL_BG_DEFAULT: u8 = 0x02;
const BACKMUX_CELL_FG_INDEXED: u8 = 0x04;
const BACKMUX_CELL_BG_INDEXED: u8 = 0x08;

extern "C" {
    fn backmux_cell_utf8(cell: *const BackmuxCell, buf: *mut c_char) -> usize;
    fn backmux_settings_get(
        home: *const c_char,
        name: *const c_char,
        value: *mut c_char,
        cap: usize,
    ) -> c_int;
    fn bm_console_inject_input(console: *mut c_void, bytes: *const u8, len: usize) -> c_int;
    fn bm_console_inject_resize(console: *mut c_void, rows: c_int, cols: c_int);
}

struct ClientConn {
    stream: UnixStream,
    sub: Subscriber,
    mouse_link: MouseLink,
    in_buf: Vec<u8>,
    out_buf: Vec<u8>,
    readonly: bool,
    closed: bool,
}

pub struct CompositorCapture {
    mode: CaptureMode,
    store_base: PathBuf,
    rec_path: PathBuf,
    sock_path: PathBuf,
    explicit_sock: bool,
    base_ns: u64,
    steady0_ns: u64,
    last_ns: u64,
    rows: u16,
    cols: u16,
    prev_cells: Vec<BackmuxCell>,
    prev_cursor: (u16, u16, u8),
    prev_title: String,
    file_rec: Option<FileRecorder>,
    index: Option<archive::Archive>,
    managed: bool,
    host: StreamHost,
    listener: Option<UnixListener>,
    clients: Vec<ClientConn>,
}

fn clock_ns(id: libc::clockid_t) -> u64 {
    unsafe {
        let mut ts: libc::timespec = std::mem::zeroed();
        if libc::clock_gettime(id, &mut ts) == 0 {
            (ts.tv_sec as u64) * SECOND_NS + (ts.tv_nsec as u64)
        } else {
            SECOND_NS
        }
    }
}

fn resolve_initial_mode(home: Option<&CStr>) -> CaptureMode {
    let ov = SESSION_MODE_OVERRIDE.load(Ordering::Relaxed);
    if ov != SESSION_UNSET {
        return CaptureMode::from_i32(ov);
    }
    if std::env::var("BACKMUX_RECORD_COMPOSITOR_FX")
        .ok()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("on") || v.eq_ignore_ascii_case("true"))
    {
        return CaptureMode::WholeWithFx;
    }
    if let Ok(v) = std::env::var("BACKMUX_RECORD_COMPOSITOR") {
        let t = v.trim();
        if t.eq_ignore_ascii_case("fx") || t.eq_ignore_ascii_case("with-fx") {
            return CaptureMode::WholeWithFx;
        }
        if t == "1" || t.eq_ignore_ascii_case("on") || t.eq_ignore_ascii_case("gui") {
            return CaptureMode::GuiNoFx;
        }
        if t == "0" || t.eq_ignore_ascii_case("off") {
            return CaptureMode::Off;
        }
    }
    // Check persisted config: ONLY `GuiNoFx` ("on") may ever come from saved config.
    // Even if someone hand-edited "fx" into ~/.config/backmux/config, ignore it so
    // whole-compositor-with-effects is NEVER restored across relaunches.
    if let Some(h) = home {
        let mut buf = [0 as c_char; 64];
        let rc = unsafe {
            backmux_settings_get(h.as_ptr(), c"record-compositor".as_ptr(), buf.as_mut_ptr(), buf.len())
        };
        if rc == 0 {
            let val = unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy();
            if val.trim() == "on" {
                return CaptureMode::GuiNoFx;
            }
        }
    }
    // Pane history runs independently. Screen capture requires an explicit choice.
    CaptureMode::default()
}

impl CompositorCapture {
    pub fn open(store_base: &Path, home: Option<&CStr>, rows: u16, cols: u16) -> Self {
        let pid = std::process::id();
        let mode = resolve_initial_mode(home);
        let custom_path = std::env::var("BACKMUX_COMPOSITOR_REC_PATH")
            .ok()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let managed = custom_path.is_none();
        let rec_path = custom_path.unwrap_or_default();

        let custom_sock = SESSION_STREAM_PATH
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .or_else(|| std::env::var("BACKMUX_COMPOSITOR_STREAM_SOCK").ok().filter(|s| !s.is_empty()));
        let explicit_sock = custom_sock.is_some();
        let sock_path = custom_sock
            .map(PathBuf::from)
            .unwrap_or_else(|| store_base.join(format!("compositor-{pid}.stream.sock")));

        let base_ns = clock_ns(libc::CLOCK_REALTIME).max(SECOND_NS);
        let steady0_ns = clock_ns(libc::CLOCK_MONOTONIC);
        let mut cap = Self {
            mode: CaptureMode::Off,
            store_base: store_base.to_path_buf(),
            rec_path,
            sock_path,
            explicit_sock,
            base_ns,
            steady0_ns,
            last_ns: base_ns,
            rows: rows.max(1),
            cols: cols.max(1),
            prev_cells: Vec::new(),
            prev_cursor: (0, 0, 0),
            prev_title: String::new(),
            file_rec: None,
            index: None,
            managed,
            host: StreamHost::new(mode.capabilities(), "backmux-compositor"),
            listener: None,
            clients: Vec::new(),
        };
        let target = if mode == CaptureMode::Off && explicit_sock {
            CaptureMode::GuiNoFx
        } else {
            mode
        };
        if target != CaptureMode::Off {
            let _ = cap.set_mode(target, rows, cols);
        }
    let _ = cap.explicit_sock;
    cap
    }

    fn now_ns(&mut self) -> u64 {
        let elapsed = clock_ns(libc::CLOCK_MONOTONIC).saturating_sub(self.steady0_ns);
        let now = self.base_ns.saturating_add(elapsed).max(self.last_ns);
        self.last_ns = now;
        now
    }

    pub fn set_mode(&mut self, next: CaptureMode, rows: u16, cols: u16) -> Result<(), String> {
        let rows = rows.max(1);
        let cols = cols.max(1);
        if next == self.mode {
            return Ok(());
        }
        if next == CaptureMode::Off {
            self.stop_active();
            self.mode = CaptureMode::Off;
            return Ok(());
        }
        self.rows = rows;
        self.cols = cols;
        self.prev_cells.clear();
        self.host = StreamHost::new(next.capabilities(), "backmux-compositor");
        if self.file_rec.is_none() {
            let now = self.now_ns();
            if self.managed && !self.rec_path.exists() {
                self.rec_path = archive::allocate(&self.store_base, now).map_err(|e| e.to_string())?;
            }
            if let Some(parent) = self.rec_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let fr = FileRecorder::append(&self.rec_path, rows, cols, now, 3)
                .map_err(|e| format!("open {}: {e:?}", self.rec_path.display()))?;
            // On a quick restart, advance the origin so the new run's clock
            // moves immediately even if the previous mouse beat ended later.
            self.base_ns = self.base_ns.saturating_add(fr.run_start_ns().saturating_sub(now));
            self.last_ns = fr.run_start_ns();
            if self.managed {
                self.index = Some(archive::Archive::open(&self.rec_path, fr.run_start_ns(), rows, cols)?);
                // Compatibility for tools following the old per-process filename.
                let alias = self.store_base.join(format!("compositor-{}.th5", std::process::id()));
                let _ = std::os::unix::fs::symlink(&self.rec_path, alias);
            }
            self.file_rec = Some(fr);
            let _ = fs::write(
                self.store_base.join("compositor-latest.path"),
                format!("{}\n{}\n", self.rec_path.display(), self.sock_path.display()),
            );
        }
        if self.listener.is_none() {
            if let Some(parent) = self.sock_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::remove_file(&self.sock_path);
            if let Ok(l) = UnixListener::bind(&self.sock_path) {
                let _ = l.set_nonblocking(true);
                self.listener = Some(l);
            }
        }
        self.mode = next;
        Ok(())
    }

    fn stop_active(&mut self) {
        let mut now = self.now_ns();
        if let Some(mut fr) = self.file_rec.take() {
            // A later action can extend the screen timeline beyond the stop
            // request. Use the same end for the run index and subscribers.
            now = fr.recorder().mouse_end_ns(now);
            // FileRecorder::finish normally consumes the last chunk privately.
            // Publish it through the same tap as every earlier chunk.
            if !self.clients.is_empty() {
                if fr.recorder().finish().is_ok() {
                    self.flush_and_broadcast(&mut fr);
                } else {
                    self.clients.clear();
                }
            }
            if fr.finish(now).is_err() { self.clients.clear(); }
        }
        if let Some(index) = self.index.take() { index.finish(now); }
        net::finish_clients(&mut self.clients, now);
        self.clients.clear();
        if self.listener.take().is_some() {
            let _ = fs::remove_file(&self.sock_path);
        }
        self.prev_cells.clear();
    }

    pub fn on_frame(
        &mut self,
        with_fx: bool,
        size: (u16, u16),
        cells: &[BackmuxCell],
        cursor: (u16, u16),
        cursor_flags: u8,
        title: &str,
    ) {
        let (rows, cols) = size;
        let want_fx = match self.mode {
            CaptureMode::Off => return,
            CaptureMode::GuiNoFx => false,
            CaptureMode::WholeWithFx => true,
        };
        if with_fx != want_fx || rows == 0 || cols == 0 {
            return;
        }
        let total = usize::from(rows) * usize::from(cols);
        if cells.len() < total {
            return;
        }
        let Some(mut fr) = self.file_rec.take() else { return };
        let resized = rows != self.rows || cols != self.cols || self.prev_cells.len() != total;
        let cursor_tuple = (cursor.0.min(rows - 1), cursor.1.min(cols - 1), cursor_flags);
        let meta_changed = cursor_tuple != self.prev_cursor || title != self.prev_title;

        let mut dirty_rows = false;
        if !resized {
            for r in 0..usize::from(rows) {
                let a = r * usize::from(cols);
                let b = a + usize::from(cols);
                if cells[a..b] != self.prev_cells[a..b] {
                    dirty_rows = true;
                    break;
                }
            }
        } else {
            dirty_rows = true;
        }

        if !dirty_rows && !meta_changed {
            self.file_rec = Some(fr);
            return;
        }

        let now = self.now_ns();
        if let Some(index) = &mut self.index { index.publish(now); }
        let rec = fr.recorder();
        rec.begin_change();
        if resized {
            let _ = rec.resize(now, rows, cols);
            self.rows = rows;
            self.cols = cols;
            self.prev_cells = vec![
                BackmuxCell {
                    ch: u32::MAX,
                    marks: 0,
                    width: 255,
                    attrs: 0,
                    flags: 0,
                    fg: [0; 3],
                    bg: [0; 3],
                    fg_idx: 0,
                    bg_idx: 0,
                    link: 0,
                };
                total
            ];
        }

        let c_usize = usize::from(cols);
        let mut texts: Vec<[u8; 128]> = vec![[0u8; 128]; c_usize];
        let mut lengths: Vec<usize> = vec![0usize; c_usize];

        for r in 0..usize::from(rows) {
            let a = r * c_usize;
            let b = a + c_usize;
            if cells[a..b] == self.prev_cells[a..b] {
                continue;
            }
            for (i, bc) in cells[a..b].iter().enumerate() {
                lengths[i] = encode_cell_text(bc, &mut texts[i]);
            }
            let row_out: Vec<CellIn<'_>> = cells[a..b]
                .iter()
                .enumerate()
                .map(|(i, bc)| convert_cell(bc, &texts[i][..lengths[i]]))
                .collect();
            let _ = rec.write(now, r as u16, 0, &row_out);
            self.prev_cells[a..b].copy_from_slice(&cells[a..b]);
        }

        // Set BM6T bit 1 (`mouse = true`), bits 3..4 (`10` = DEC 1003), and bit 5 (`32` = compositor_owned)
        // so per-pane regional spatial scrollback and mouse playback work across every split pane.
        let mut extra = Vec::with_capacity(6 + title.len().min(250));
        extra.extend_from_slice(&[0, b'B', b'M', b'6', b'T', 2 | 4 | (2 << 3) | 32]);
        extra.extend_from_slice(&title.as_bytes()[..title.len().min(250)]);
        let _ = rec.extra(now, &extra);
        let _ = rec.cursor(now, cursor_tuple.0, cursor_tuple.1);
        let _ = rec.cursor_flags(now, cursor_tuple.2);
        let _ = rec.try_end_change();

        self.prev_cursor = cursor_tuple;
        if self.prev_title != title {
            self.prev_title.clear();
            self.prev_title.push_str(title);
        }

        self.flush_and_broadcast(&mut fr);
        self.file_rec = Some(fr);
    }

    pub fn on_mouse(&mut self, sgr_b: i32, x1: i32, y1: i32, release: bool) {
        if self.mode == CaptureMode::Off {
            return;
        }
        let (Ok(cb), Ok(cx), Ok(cy)) = (u16::try_from(sgr_b.max(0)), u16::try_from(x1.max(1)), u16::try_from(y1.max(1))) else {
            return;
        };
        let Some(step) = MouseStep::from_sgr(cb, cx, cy, release) else { return };
        let now = self.now_ns();
        let Some(mut fr) = self.file_rec.take() else { return };
        let settled = fr.recorder().mouse_deadline_ns().is_some_and(|due| now >= due);
        let _ = fr.recorder().mouse(now, step.ctrl, step.x, step.y);
        if settled {
            self.flush_and_broadcast(&mut fr);
        }
        self.file_rec = Some(fr);
    }

    fn flush_and_broadcast(&mut self, fr: &mut FileRecorder) {
        let host = &mut self.host;
        if fr.flush_tap(|sealed| host.record_sealed_chunks(&[sealed.to_vec()])).is_err() {
            self.clients.clear();
            return;
        }
        for cli in &mut self.clients {
            if cli.closed {
                continue;
            }
            let Ok(pkts) = host.poll_subscriber(fr.recorder(), &mut cli.sub) else {
                cli.closed = true;
                continue;
            };
            for pkt in pkts {
                let Ok(wire) = encode_packet(&pkt, Some(1)) else {
                    cli.closed = true;
                    break;
                };
                cli.out_buf.extend_from_slice(&wire);
            }
            flush_client_out(cli);
        }
        self.clients.retain(|c| !c.closed);
    }
}

impl Drop for CompositorCapture {
    fn drop(&mut self) {
        self.stop_active();
    }
}

mod net;
use net::flush_client_out;

fn encode_cell_text(c: &BackmuxCell, buf: &mut [u8; 128]) -> usize {
    let shows = BACKMUX_ATTR_UNDERLINE | BACKMUX_ATTR_REVERSE | BACKMUX_ATTR_STRIKE;
    let blank = c.ch == 0 || c.width == 0 || (c.ch == b' ' as u32 && c.marks == 0);
    if blank && (c.attrs & shows) == 0 {
        return 0;
    }
    if blank {
        buf[0] = b' ';
        return 1;
    }
    if c.marks == 0 {
        if let Some(ch) = char::from_u32(c.ch) {
            return ch.encode_utf8(&mut buf[..4]).len();
        }
    }
    let n = unsafe { backmux_cell_utf8(c as *const BackmuxCell, buf.as_mut_ptr().cast()) };
    if n == 0 {
        buf[0] = b' ';
        1
    } else {
        n.min(128)
    }
}

fn convert_color(c: &BackmuxCell, is_fg: bool) -> u32 {
    let (def_bit, idx_bit, idx_val, rgb) = if is_fg {
        (BACKMUX_CELL_FG_DEFAULT, BACKMUX_CELL_FG_INDEXED, c.fg_idx, c.fg)
    } else {
        (BACKMUX_CELL_BG_DEFAULT, BACKMUX_CELL_BG_INDEXED, c.bg_idx, c.bg)
    };
    if c.flags & def_bit != 0 {
        0
    } else if c.flags & idx_bit != 0 {
        1 + u32::from(idx_val)
    } else {
        257 + ((u32::from(rgb[0]) << 16) | (u32::from(rgb[1]) << 8) | u32::from(rgb[2]))
    }
}

fn convert_cell<'a>(c: &BackmuxCell, text: &'a [u8]) -> CellIn<'a> {
    let bg = convert_color(c, false);
    if text.is_empty() {
        return CellIn { bg, ..Default::default() };
    }
    let mut attr = 0u32;
    if c.attrs & BACKMUX_ATTR_BOLD != 0 { attr |= 1; }
    if c.attrs & BACKMUX_ATTR_DIM != 0 { attr |= 2; }
    if c.attrs & BACKMUX_ATTR_ITALIC != 0 { attr |= 4; }
    if c.attrs & BACKMUX_ATTR_BLINK != 0 { attr |= 8; }
    if c.attrs & BACKMUX_ATTR_REVERSE != 0 { attr |= 16; }
    if c.attrs & BACKMUX_ATTR_CONCEAL != 0 { attr |= 32; }
    if c.attrs & BACKMUX_ATTR_STRIKE != 0 { attr |= 64; }
    if c.attrs & BACKMUX_ATTR_UNDERLINE != 0 { attr |= 1 << 8; }
    if c.width == 2 { attr |= 2 << 12; }
    CellIn {
        text,
        fg: convert_color(c, true),
        bg,
        attr,
        underline_color: 0,
        link: u32::from(c.link),
    }
}

mod ffi;
