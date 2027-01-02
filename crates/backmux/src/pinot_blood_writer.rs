//! Pure-Blood-driven canonical Pinot v8 (`PNCH008` + `PNBM`) chunk writer and
//! `PNSTRM02` live observer controller (`BloodTapCore`), replacing `libth::HolderCore`
//! and `libth::pinot::chunks::ChunkWriter` in `BrokerTap`.

use crate::pinot_blood::BloodPinotSession;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use th::pinot::input_encode::{
    encode_focus, encode_key, encode_paste, route_mouse_stateful, MouseDragState, MouseRoute,
};
use th::pinot::logical::Osc8Table;
use th::pinot::vt_modes::VtModes;
use th::pinot::wire::{caps, encode_history_slice, TimedFrameKind, Welcome, WireFrame};
use th::pinot::{put_varint, BEAT_NS};

const WINDOW_BEATS: u64 = 3_840;
const GRACE_BEAT: u64 = 3_360;
const MIN_ROTATE_BYTES: usize = 64 * 1024;
const SPLIT_BYTES: usize = 256 * 1024;
const HEADER_BYTES: usize = 48;
const FLAG_KEYFRAME: u8 = 1 << 0;

fn rotate_before(prev_beat: u64, beat: u64, bytes: usize) -> bool {
    beat / WINDOW_BEATS != prev_beat / WINDOW_BEATS && bytes >= MIN_ROTATE_BYTES
}

fn split_after(beat: u64, bytes: usize) -> bool {
    beat % WINDOW_BEATS < GRACE_BEAT && bytes >= SPLIT_BYTES
}

fn unique_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

fn write_pnch008_header(
    out: &mut impl Write,
    rows: u16,
    cols: u16,
    session: u64,
    first_beat: u64,
    index: u32,
    base: u32,
) -> io::Result<()> {
    let ns = first_beat.saturating_mul(BEAT_NS);
    let window = first_beat / WINDOW_BEATS;
    out.write_all(b"PNCH008")?;
    out.write_all(&[0u8])?;
    for n in [rows, cols, 0u16, 0u16] {
        out.write_all(&n.to_le_bytes())?;
    }
    for n in [session, ns, window] {
        out.write_all(&n.to_le_bytes())?;
    }
    for n in [index, base] {
        out.write_all(&n.to_le_bytes())?;
    }
    Ok(())
}

struct ActiveChunk {
    file: File,
    path: PathBuf,
    first_beat: u64,
    size: usize,
    has_keyframe: bool,
}

/// Clamp `pty_bytes - raw_recorded_bytes` into a signed 24-bit integer (`[-8,388,608 .. +8,388,607]`)
/// and serialize in 3 little-endian two's-complement bytes (`[b0, b1, b2]`).
fn encode_i24_le(diff: i64) -> [u8; 3] {
    let clamped = diff.clamp(-8_388_608, 8_388_607) as i32;
    let le = clamped.to_le_bytes();
    [le[0], le[1], le[2]]
}

struct Diff16Writer {
    file: Option<File>,
    cur_win16: Option<u64>,
    win_pty_bytes: u64,
    win_raw_bytes: u64,
}

impl Diff16Writer {
    fn open_for_run_dir(run_dir: &Path) -> Self {
        let mut os = run_dir.as_os_str().to_os_string();
        os.push(".diff16");
        let diff_path = PathBuf::from(os);
        let file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(diff_path)
            .ok();
        let active = file.is_some();
        Self {
            file,
            cur_win16: active.then_some(0),
            win_pty_bytes: 0,
            win_raw_bytes: 0,
        }
    }

    fn record_beat(&mut self, beat: u64, pty_delta: u64, raw_rec_delta: u64) {
        let win = beat >> 4;
        match self.cur_win16 {
            None => {
                self.cur_win16 = Some(win);
                self.win_pty_bytes = pty_delta;
                self.win_raw_bytes = raw_rec_delta;
                self.write_current_slot();
            }
            Some(cur) if win == cur => {
                self.win_pty_bytes = self.win_pty_bytes.saturating_add(pty_delta);
                self.win_raw_bytes = self.win_raw_bytes.saturating_add(raw_rec_delta);
                self.write_current_slot();
            }
            Some(mut cur) => {
                self.write_current_slot();
                cur += 1;
                while cur < win {
                    if let Some(f) = self.file.as_ref() {
                        let _ = f.write_all_at(&[0, 0, 0], cur * 3);
                    }
                    cur += 1;
                }
                self.cur_win16 = Some(win);
                self.win_pty_bytes = pty_delta;
                self.win_raw_bytes = raw_rec_delta;
                self.write_current_slot();
            }
        }
    }

    fn write_current_slot(&self) {
        let Some(cur) = self.cur_win16 else {
            return;
        };
        let diff = (self.win_pty_bytes as i128 - self.win_raw_bytes as i128)
            .clamp(-8_388_608, 8_388_607) as i64;
        if let Some(f) = self.file.as_ref() {
            let _ = f.write_all_at(&encode_i24_le(diff), cur * 3);
        }
    }

    fn flush_window(&mut self) {
        self.write_current_slot();
    }
}

/// On-disk canonical `PNCH008` + `PNBM` chunk writer powered by `blood/pinot`,
/// plus 3-byte signed `i24` 16-beat (`1.0 s`) PTY-vs-raw-recording differential stream.
pub struct BloodChunkWriter {
    _exclusive: File,
    root: PathBuf,
    session: u64,
    active: Option<ActiveChunk>,
    index: u32,
    base: u32,
    last_beat: Option<u64>,
    diff16: Diff16Writer,
}

impl BloodChunkWriter {
    pub fn create(path: &Path) -> io::Result<Self> {
        fs::DirBuilder::new().mode(0o700).create(path)?;
        let start = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?;
        Self::new(path, start.as_nanos() as u64)
    }

    pub fn new(root: &Path, session: u64) -> io::Result<Self> {
        let exclusive = File::open(root)?;
        exclusive.try_lock().map_err(io::Error::from)?;
        if fs::read_dir(root)?.next().is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let diff16 = Diff16Writer::open_for_run_dir(root);
        Ok(Self {
            _exclusive: exclusive,
            root: root.to_owned(),
            session,
            active: None,
            index: 0,
            base: 0,
            last_beat: None,
            diff16,
        })
    }

    pub fn append(
        &mut self,
        sess: &mut BloodPinotSession,
        beat: u64,
        rows: u16,
        cols: u16,
        beat_wire: &[u8],
    ) -> io::Result<()> {
        if beat_wire.is_empty() {
            return Ok(());
        }
        if self.last_beat.is_some_and(|prev| beat <= prev) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "non-monotonic beat in BloodChunkWriter",
            ));
        }
        let mut rotated = false;
        if let (Some(prev), Some(act)) = (self.last_beat, self.active.as_ref()) {
            if rotate_before(prev, beat, act.size + 16) {
                self.seal_active(sess, true)?;
                rotated = true;
            }
        }
        let refreshed_wire = if rotated { sess.last_beat_wire() } else { None };
        let beat_wire = refreshed_wire.as_deref().unwrap_or(beat_wire);
        let is_kf = (beat_wire[0] & FLAG_KEYFRAME) != 0;
        if is_kf {
            self.base = self.index;
        }
        if self.active.is_none() {
            // Every chunk starts in a Full Keyframe (`base == index`).
            self.base = self.index;
            let ns = beat.saturating_mul(BEAT_NS);
            let path = self.root.join(format!("{}_{:x}", self.index, ns));
            let mut file = unique_file(&path)?;
            write_pnch008_header(&mut file, rows, cols, self.session, beat, self.index, self.base)?;
            self.active = Some(ActiveChunk {
                file,
                path,
                first_beat: beat,
                size: HEADER_BYTES,
                has_keyframe: true,
            });
        }
        let act = self.active.as_mut().unwrap();
        let delta = beat.saturating_sub(act.first_beat);
        let mut frame = Vec::with_capacity(beat_wire.len() + 12);
        put_varint(&mut frame, delta);
        frame.push(0u8); // undo_len == 0
        frame.push(0u8); // new_links == 0
        frame.extend_from_slice(beat_wire);
        let mut len_buf = Vec::with_capacity(4);
        put_varint(&mut len_buf, frame.len() as u64);
        act.file.write_all(&len_buf)?;
        act.file.write_all(&frame)?;
        let raw_rec_bytes = (len_buf.len() + frame.len()) as u64;
        act.size += raw_rec_bytes as usize;
        act.has_keyframe |= is_kf;
        self.last_beat = Some(beat);
        let pty_delta = sess.take_pending_pty_bytes();
        self.diff16.record_beat(beat, pty_delta, raw_rec_bytes);

        if split_after(beat, act.size + 16) {
            self.seal_active(sess, true)?;
        }
        Ok(())
    }

    pub fn seal_active(&mut self, sess: &mut BloodPinotSession, clear_beats: bool) -> io::Result<()> {
        let Some(act) = self.active.take() else {
            return Ok(());
        };
        drop(act.file);
        let max_beat = self.last_beat.unwrap_or(act.first_beat);
        if let Some(sealed) = sess.seal_canonical_chunk(
            self.session,
            self.index,
            act.has_keyframe.then_some(self.index).unwrap_or(self.base),
            act.first_beat,
            max_beat,
            false,
            clear_beats,
        ) {
            let tmp = act
                .path
                .with_extension(format!("{}.{}.tmp", std::process::id(), self.index));
            let mut f = unique_file(&tmp)?;
            let res = f.write_all(&sealed).and_then(|()| {
                drop(f);
                fs::rename(&tmp, &act.path)
            });
            if res.is_err() {
                let _ = fs::remove_file(&tmp);
            }
            res?;
        }
        self.index = self.index.saturating_add(1);
        Ok(())
    }

    pub fn seal(mut self, sess: &mut BloodPinotSession) -> io::Result<()> {
        self.diff16.flush_window();
        self.seal_active(sess, false)
    }
}

/// Outcome of handling one upstream `PNSTRM02` client frame in `BloodTapCore`.
#[derive(Default)]
pub struct BloodClientOutcome {
    pub rejected_readonly: bool,
    pub input_bytes: Vec<u8>,
    pub signal: Option<u8>,
    pub seek: Option<u64>,
    pub history: Option<(u32, u64, u16)>,
    pub live: bool,
}

/// Single-parser live observer + recorder core backed exclusively by `blood/vt` + `blood/pinot`.
pub struct BloodTapCore {
    pub sess: BloodPinotSession,
    pub rows: u16,
    pub cols: u16,
    pub beat_seq: u64,
    pub last_beat: u64,
    pub snapshot_gen: u64,
    pub beat_dirty: bool,
    has_committed: bool,
    start_time: Instant,
}

impl BloodTapCore {
    pub fn new(rows: u16, cols: u16, is_pty: bool) -> Self {
        let r = rows.max(1);
        let c = cols.max(1);
        Self {
            sess: BloodPinotSession::new(r, c, is_pty),
            rows: r,
            cols: c,
            beat_seq: 0,
            last_beat: 0,
            snapshot_gen: 1,
            beat_dirty: false,
            has_committed: false,
            start_time: Instant::now(),
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.sess.feed(bytes);
        self.beat_dirty = true;
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        self.rows = rows.max(1);
        self.cols = cols.max(1);
        self.sess.resize(self.rows, self.cols);
        self.snapshot_gen = self.snapshot_gen.saturating_add(1);
        self.beat_dirty = true;
    }

    pub fn finish_eof(&mut self) {
        if self.sess.sync_held() {
            self.sess.feed(b"\x1b[?2026l");
            self.beat_dirty = true;
        }
    }

    pub fn needs_beat_timer(&self) -> bool {
        self.beat_dirty && !self.sess.sync_held()
    }

    pub fn try_commit_beat(&mut self) -> Option<(u64, Vec<u8>)> {
        let elapsed_ns = self.start_time.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        self.try_commit_beat_at(elapsed_ns)
    }

    pub fn try_commit_beat_at(&mut self, elapsed_ns: u64) -> Option<(u64, Vec<u8>)> {
        if !self.beat_dirty {
            return None;
        }
        let wall_beat = elapsed_ns / BEAT_NS;
        let beat = if self.has_committed {
            wall_beat.max(self.beat_seq)
        } else {
            wall_beat
        };
        let emitted = self.sess.record_beat(beat);
        if self.sess.sync_held() {
            return None;
        }
        self.beat_dirty = false;
        if emitted == 0 {
            return None;
        }
        let wire = self.sess.last_beat_wire()?;
        if (wire.first().copied().unwrap_or(0) & FLAG_KEYFRAME) != 0 {
            self.snapshot_gen = self.snapshot_gen.saturating_add(1);
        }
        self.has_committed = true;
        self.last_beat = beat;
        self.beat_seq = beat.saturating_add(1);
        Some((beat, wire))
    }

    pub fn welcome(&self) -> Welcome {
        self.sess
            .welcome_payload()
            .and_then(|b| Welcome::decode(&b).ok())
            .unwrap_or(Welcome {
                rows: self.rows,
                cols: self.cols,
                term_modes: self.sess.term_modes(),
                h_spatial: self.rows,
                logical_lines: 0,
                epoch: 1,
                active_thalt: 0,
            })
    }

    pub fn bootstrap_frames(&self) -> [WireFrame; 3] {
        let wel = WireFrame::Welcome(self.welcome());
        let dict = WireFrame::Dict(self.sess.dict_payload().unwrap_or_default());
        let kf = WireFrame::Frame(self.sess.bootstrap_keyframe_wire().unwrap_or_default());
        [wel, dict, kf]
    }

    pub fn timed_live_frame(&self, beat: u64, frame_bytes: Vec<u8>) -> WireFrame {
        WireFrame::TimedFrame {
            kind: TimedFrameKind::Live,
            abs_tick: beat,
            snapshot_gen: self.snapshot_gen,
            dict_bytes: Vec::new(),
            frame_bytes,
        }
    }

    pub fn timed_resync_frame(&self, kind: TimedFrameKind) -> WireFrame {
        WireFrame::TimedFrame {
            kind,
            abs_tick: self.last_beat,
            snapshot_gen: self.snapshot_gen,
            dict_bytes: self.sess.dict_payload().unwrap_or_default(),
            frame_bytes: self.sess.bootstrap_keyframe_wire().unwrap_or_default(),
        }
    }

    pub fn catchup_frames(&self) -> Vec<WireFrame> {
        vec![
            WireFrame::Welcome(self.welcome()),
            WireFrame::Dict(self.sess.dict_payload().unwrap_or_default()),
            self.timed_resync_frame(TimedFrameKind::LiveResync),
        ]
    }

    pub fn history_frame(&self, slot: u32, _before_line: u64, _count: u16) -> WireFrame {
        WireFrame::History(encode_history_slice(slot, 0, &Osc8Table::default(), &[]))
    }

    fn vt_modes(&self) -> VtModes {
        VtModes {
            bits: self.sess.term_modes(),
            ..Default::default()
        }
    }

    pub fn handle_client_frame(
        &mut self,
        client_caps: u8,
        client_scroll_up: &mut usize,
        client_drag: &mut MouseDragState,
        frame: WireFrame,
    ) -> BloodClientOutcome {
        let mut out = BloodClientOutcome::default();
        if frame.requires_control() && (client_caps & caps::ROLE_CONTROL) == 0 {
            out.rejected_readonly = true;
            return out;
        }
        let modes = self.vt_modes();
        match frame {
            WireFrame::UpText(bytes) => {
                out.input_bytes = bytes;
                *client_scroll_up = 0;
            }
            WireFrame::UpKey { code, mods, kind } => {
                out.input_bytes = encode_key(&modes, code, mods, kind);
                *client_scroll_up = 0;
            }
            WireFrame::UpPaste(raw) => {
                out.input_bytes = encode_paste(&modes, &raw);
                *client_scroll_up = 0;
            }
            WireFrame::UpMouse(ev) => {
                match route_mouse_stateful(client_drag, &modes, self.rows, 0, *client_scroll_up, ev) {
                    MouseRoute::LocalScroll(delta) => {
                        if delta > 0 {
                            *client_scroll_up = client_scroll_up.saturating_add(delta as usize);
                        } else {
                            *client_scroll_up = client_scroll_up.saturating_sub((-delta) as usize);
                        }
                    }
                    MouseRoute::ForwardPty(seq) => out.input_bytes = seq,
                    MouseRoute::RecordOnly => {}
                }
            }
            WireFrame::CtrlFocus(focused) => {
                out.input_bytes = encode_focus(&modes, focused);
            }
            WireFrame::CtrlSignal(sig) => out.signal = Some(sig),
            WireFrame::CtrlSeek(tick) => out.seek = Some(tick),
            WireFrame::CtrlHistory {
                thalt_slot,
                before_line,
                count,
            } => out.history = Some((thalt_slot, before_line, count)),
            WireFrame::CtrlLive => {
                *client_scroll_up = 0;
                out.live = true;
            }
            _ => {}
        }
        out
    }
}
