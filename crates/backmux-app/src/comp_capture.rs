//! Full-compositor Pinot v7 (`PNCH007` + `PNSTRM02`) recording, live streaming,
//! and bidirectional keyboard/mouse backchannel control.
//!
//! 1. `CaptureMode::GuiNoFx` (`1`) — captures the complete `backmux` GUI before
//!    `mux_fx` applies animation overlays. Persisted via `record-compositor on|off`.
//! 2. `CaptureMode::WholeWithFx` (`2`) — captures composited output after `mux_fx`
//!    overlays. Strictly transient (session-only).

mod archive;
mod ffi;
mod net;

use crate::cell::*;
use backmux::th::pinot::block::BeatRecord;
use backmux::th::pinot::chunks::ChunkWriter;
use backmux::th::pinot::color::{attr as p_attr, encode_indexed, encode_rgb};
use backmux::th::pinot::holder::HolderCore;
use backmux::th::pinot::layers::{spatial_flags, Cell as PinotCell, CursorState};
use backmux::th::pinot::mouse::{MouseButton, MouseEvent, MouseKind};
use backmux::th::pinot::vt_modes::mode as vt_mode;
use backmux::th::pinot::wire::{DnEvent, WireFrame};
use backmux::th::pinot::wire_frag::WireReassembler;
use backmux::th::pinot::{Codec, BEAT_NS};
use backmux::th::SECOND_NS;
use libc::{c_char, c_int, c_void};
use std::ffi::CStr;
use std::fs;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Mutex;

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
}

const BACKMUX_ATTR_ITALIC: u8 = 0x02;
const BACKMUX_ATTR_UNDERLINE: u8 = 0x04;
const BACKMUX_ATTR_STRIKE: u8 = 0x10;
const BACKMUX_ATTR_BLINK: u8 = 0x20;
const BACKMUX_ATTR_CONCEAL: u8 = 0x40;
const BACKMUX_ATTR_DIM: u8 = 0x80;
const COMP_MOUSE_MODE: u8 = 0x04 | 0x08; // ?1003h (any-event) | ?1006h (SGR)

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
    client_caps: Option<u8>,
    reasm: WireReassembler,
    scroll_up: usize,
    next_frag_id: u32,
    in_buf: Vec<u8>,
    out_buf: Vec<u8>,
    closed: bool,
}

impl ClientConn {
    fn queue_frame(&mut self, frame: &WireFrame) {
        for pkt in frame.encode_packets(&mut self.next_frag_id) {
            if self.out_buf.len() + pkt.len() > 32 * 1024 * 1024 {
                self.closed = true;
                return;
            }
            self.out_buf.extend_from_slice(&pkt);
        }
    }
}

pub struct CompositorCapture {
    mode: CaptureMode,
    store_base: PathBuf,
    rec_path: PathBuf,
    sock_path: PathBuf,
    base_ns: u64,
    steady0_ns: u64,
    origin_ns: u64,
    last_ns: u64,
    last_beat: Option<u64>,
    pending_beat: bool,
    rows: u16,
    cols: u16,
    prev_cells: Vec<BackmuxCell>,
    prev_cursor: (u16, u16, u8),
    prev_title: String,
    core: Option<HolderCore<()>>,
    writer: Option<ChunkWriter>,
    index: Option<archive::Archive>,
    managed: bool,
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
            .or_else(|| {
                std::env::var("BACKMUX_COMPOSITOR_STREAM_SOCK")
                    .ok()
                    .filter(|s| !s.is_empty())
            });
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
            base_ns,
            steady0_ns,
            origin_ns: base_ns,
            last_ns: base_ns,
            last_beat: None,
            pending_beat: false,
            rows: rows.max(1),
            cols: cols.max(1),
            prev_cells: Vec::new(),
            prev_cursor: (0, 0, 0),
            prev_title: String::new(),
            core: None,
            writer: None,
            index: None,
            managed,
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
        if self.writer.is_none() {
            let now = self.now_ns();
            if self.managed && self.rec_path.as_os_str().is_empty() {
                self.rec_path = archive::allocate(&self.store_base, now).map_err(|e| e.to_string())?;
            }
            if let Some(parent) = self.rec_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let writer = ChunkWriter::create(&self.rec_path)
                .or_else(|e| {
                    if e.kind() == std::io::ErrorKind::AlreadyExists {
                        let ts = now;
                        let unique = self.rec_path.with_file_name(format!(
                            "{}-{ts}.pinot",
                            self.rec_path.file_stem().and_then(|s| s.to_str()).unwrap_or("comp")
                        ));
                        self.rec_path = unique;
                        ChunkWriter::create(&self.rec_path)
                    } else {
                        Err(e)
                    }
                })
                .map_err(|e| format!("open {}: {e}", self.rec_path.display()))?;
            let mut core = HolderCore::new(rows, cols, Codec::Zstd, ());
            core.vt.modes.bits |= vt_mode::ALT_SCREEN | vt_mode::MOUSE_1003 | vt_mode::MOUSE_SGR_1006;
            core.rec.mouse_mode = COMP_MOUSE_MODE;
            core.rec.resize_spatial(cols, rows, rows, spatial_flags::ALT_SCREEN, true);
            self.origin_ns = now;
            self.last_beat = None;
            self.pending_beat = false;
            if self.managed {
                self.index = Some(archive::Archive::open(&self.rec_path, now)?);
            }
            self.core = Some(core);
            self.writer = Some(writer);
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

    fn commit_if_due(&mut self, force_next: bool) {
        let now = self.now_ns();
        let target = now.saturating_sub(self.origin_ns) / BEAT_NS;
        let beat = match self.last_beat {
            None => target,
            Some(prev) if target > prev => target,
            Some(prev) if force_next => prev + 1,
            Some(_) => {
                self.pending_beat = true;
                return;
            }
        };
        self.commit_at(beat);
    }

    fn commit_at(&mut self, beat: u64) {
        let (Some(core), Some(writer)) = (self.core.as_mut(), self.writer.as_mut()) else {
            return;
        };
        core.rec.beat = beat;
        if let Some(rec) = core.rec.commit_beat(beat) {
            if writer.append(&core.rec, &rec).is_err() {
                self.clients.clear();
                return;
            }
            self.last_beat = Some(beat);
            self.pending_beat = false;
            Self::broadcast_beat(core, &mut self.clients, beat, &rec);
        } else {
            self.pending_beat = false;
        }
    }

    fn broadcast_beat(core: &HolderCore<()>, clients: &mut Vec<ClientConn>, beat: u64, rec: &BeatRecord) {
        if clients.is_empty() {
            return;
        }
        let mut encoded = Vec::new();
        rec.encode(&mut encoded);
        let timed = core.timed_live_frame(beat, encoded.clone());
        let plain = WireFrame::Frame(encoded);
        let dict_frame = if !rec.glyph_adds.is_empty() || rec.is_keyframe() {
            let mut db = Vec::new();
            core.rec.glyphs.snapshot().encode(&mut db);
            Some(WireFrame::Dict(db))
        } else {
            None
        };
        for cli in clients.iter_mut() {
            let Some(c) = cli.client_caps else { continue };
            if cli.closed {
                continue;
            }
            if (c & backmux::th::pinot::wire::caps::WANT_TIMED_FRAMES) != 0 {
                cli.queue_frame(&timed);
            } else {
                if let Some(ref df) = dict_frame {
                    cli.queue_frame(df);
                }
                cli.queue_frame(&plain);
            }
            net::flush_client_out(cli);
        }
        clients.retain(|c| !c.closed);
    }

    fn stop_active(&mut self) {
        if self.pending_beat {
            let next_beat = self.last_beat.map_or(0, |b| b + 1);
            self.commit_at(next_beat);
        }
        let end_ns = match self.last_beat {
            Some(b) => self.origin_ns.saturating_add((b + 1) * BEAT_NS),
            None => self.now_ns(),
        };
        if let Some(mut w) = self.writer.take() {
            let _ = w.seal();
        }
        self.core = None;
        if let Some(index) = self.index.take() {
            index.finish(end_ns);
        }
        net::finish_clients(&mut self.clients);
        self.clients.clear();
        if self.listener.take().is_some() {
            let _ = fs::remove_file(&self.sock_path);
        }
        self.prev_cells.clear();
        self.last_beat = None;
        self.pending_beat = false;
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
        if cells.len() < total || self.core.is_none() {
            return;
        }
        let resized = rows != self.rows || cols != self.cols || self.prev_cells.len() != total;
        let cur = (cursor.0.min(rows - 1), cursor.1.min(cols - 1), cursor_flags);
        let title_changed = title != self.prev_title;
        let cursor_changed = cur != self.prev_cursor;
        let dirty_rows = resized
            || (0..usize::from(rows)).any(|r| {
                let a = r * usize::from(cols);
                cells[a..a + usize::from(cols)] != self.prev_cells[a..a + usize::from(cols)]
            });
        if !dirty_rows && !cursor_changed && !title_changed {
            return;
        }
        let core = self.core.as_mut().unwrap();
        if resized {
            core.rec.resize_spatial(cols, rows, rows, spatial_flags::ALT_SCREEN, true);
            core.vt.modes.bits |= vt_mode::ALT_SCREEN | vt_mode::MOUSE_1003 | vt_mode::MOUSE_SGR_1006;
            core.rec.mouse_mode = COMP_MOUSE_MODE;
            self.rows = rows;
            self.cols = cols;
            self.prev_cells = vec![sentinel_cell(); total];
        }
        let c_usize = usize::from(cols);
        let mut utf8 = [0u8; 128];
        for r in 0..usize::from(rows) {
            let a = r * c_usize;
            if !resized && cells[a..a + c_usize] == self.prev_cells[a..a + c_usize] {
                continue;
            }
            for (c, bc) in cells[a..a + c_usize].iter().enumerate() {
                let pc = convert_cell(bc, core, &mut utf8);
                core.rec.spatial_curr.grid.set_cell(r as u16, c as u16, pc);
            }
            core.rec.mark_dirty_rows(r as u16, r as u16);
            self.prev_cells[a..a + c_usize].copy_from_slice(&cells[a..a + c_usize]);
        }
        core.rec.spatial_curr.cursor = CursorState::Spatial {
            row: cur.0,
            col: cur.1,
            flags: cur.2,
        };
        self.prev_cursor = cur;
        if title_changed {
            self.prev_title.clear();
            self.prev_title.push_str(title);
            core.vt.modes.title = self.prev_title.clone();
            let ev = WireFrame::Event(DnEvent::Title(self.prev_title.clone()));
            for cli in &mut self.clients {
                if cli.client_caps.is_some() && !cli.closed {
                    cli.queue_frame(&ev);
                    net::flush_client_out(cli);
                }
            }
        }
        self.commit_if_due(false);
    }

    pub fn on_mouse(&mut self, sgr_b: i32, x1: i32, y1: i32, release: bool) {
        if self.mode == CaptureMode::Off {
            return;
        }
        let Some(ev) = sgr_to_mouse_event(sgr_b, x1, y1, release) else { return };
        if let Some(core) = self.core.as_mut() {
            core.rec.mouse.push(ev);
        }
        self.commit_if_due(false);
    }
}

impl Drop for CompositorCapture {
    fn drop(&mut self) {
        self.stop_active();
    }
}

fn sentinel_cell() -> BackmuxCell {
    BackmuxCell {
        ch: u32::MAX, marks: 0, width: 255, attrs: 0, flags: 0,
        fg: [0; 3], bg: [0; 3], fg_idx: 0, bg_idx: 0, link: 0,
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
        encode_indexed(idx_val)
    } else {
        encode_rgb(rgb[0], rgb[1], rgb[2])
    }
}

fn convert_cell(c: &BackmuxCell, core: &mut HolderCore<()>, buf: &mut [u8; 128]) -> PinotCell {
    let bg = convert_color(c, false);
    if c.width == 0 {
        return [0, convert_color(c, true), bg, p_attr::WIDE_TRAIL, 0, u32::from(c.link)];
    }
    let shows = BACKMUX_ATTR_UNDERLINE | BACKMUX_ATTR_REVERSE | BACKMUX_ATTR_STRIKE;
    let blank = c.ch == 0 || (c.ch == b' ' as u32 && c.marks == 0);
    let glyph = if blank && (c.attrs & shows) == 0 {
        0
    } else if blank {
        1
    } else if c.marks == 0 && (0x20..=0x7e).contains(&c.ch) {
        c.ch - 31
    } else {
        let len = if c.marks == 0 {
            char::from_u32(c.ch).map_or(0, |ch| ch.encode_utf8(&mut buf[..4]).len())
        } else {
            unsafe { backmux_cell_utf8(c as *const BackmuxCell, buf.as_mut_ptr().cast()) }.min(128)
        };
        if len == 0 {
            1
        } else {
            let s = std::str::from_utf8(&buf[..len]).unwrap_or(" ");
            core.rec.glyphs.intern(s)
        }
    };
    let mut attr = 0u32;
    if c.attrs & BACKMUX_ATTR_BOLD != 0 { attr |= p_attr::BOLD; }
    if c.attrs & BACKMUX_ATTR_DIM != 0 { attr |= p_attr::DIM; }
    if c.attrs & BACKMUX_ATTR_ITALIC != 0 { attr |= p_attr::ITALIC; }
    if c.attrs & BACKMUX_ATTR_UNDERLINE != 0 { attr |= p_attr::UNDERLINE | p_attr::UL_SINGLE; }
    if c.attrs & BACKMUX_ATTR_BLINK != 0 { attr |= p_attr::BLINK; }
    if c.attrs & BACKMUX_ATTR_REVERSE != 0 { attr |= p_attr::REVERSE; }
    if c.attrs & BACKMUX_ATTR_CONCEAL != 0 { attr |= p_attr::HIDDEN; }
    if c.attrs & BACKMUX_ATTR_STRIKE != 0 { attr |= p_attr::STRIKE; }
    if c.width == 2 { attr |= p_attr::WIDE_LEAD; }
    let fg = if glyph == 0 { 0 } else { convert_color(c, true) };
    [glyph, fg, bg, attr, 0, u32::from(c.link)]
}

fn sgr_to_mouse_event(sgr_b: i32, x1: i32, y1: i32, release: bool) -> Option<MouseEvent> {
    if sgr_b < 0 || x1 < 1 || y1 < 1 {
        return None;
    }
    let b = sgr_b as u32;
    let mut mods = 0u8;
    if b & 4 != 0 { mods |= 1; }
    if b & 8 != 0 { mods |= 2; }
    if b & 16 != 0 { mods |= 4; }
    let motion = (b & 32) != 0;
    let wheel = (b & 64) != 0;
    let low = (b & 3) as u8;
    let (kind, button) = if wheel {
        let k = match low {
            0 => MouseKind::WheelUp,
            1 => MouseKind::WheelDown,
            2 => MouseKind::WheelLeft,
            _ => MouseKind::WheelRight,
        };
        (k, MouseButton::None)
    } else if motion {
        let btn = MouseButton::from_u8(low).unwrap_or(MouseButton::None);
        (MouseKind::Move, btn)
    } else if release {
        let btn = MouseButton::from_u8(low).unwrap_or(MouseButton::None);
        (MouseKind::Release, btn)
    } else {
        let btn = MouseButton::from_u8(low).unwrap_or(MouseButton::None);
        (MouseKind::Press, btn)
    };
    Some(MouseEvent {
        kind,
        button,
        mods,
        subcell_q4: 0,
        col: (x1 - 1).min(u16::MAX as i32) as u16,
        row: (y1 - 1).min(u16::MAX as i32) as u16,
    })
}
