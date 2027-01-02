//! Rust facade over pure-Blood Pinot v8 (`PNCH008` + `PNBM`) recording,
//! `1-bit/row/beat` center-out search, and clean VT log extraction.

use crate::blood_ffi::{self, CPinotCenterOutHit, CPinotRecorderStats};

pub type BloodPinotStats = CPinotRecorderStats;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BloodCenterOutHit {
    pub chunk_idx: u32,
    pub beat: u64,
    pub row: u16,
}

/// Live Pinot v8 session driven by `blood/vt` (all 6 hooks active) + `blood/pinot`.
pub struct BloodPinotSession {
    handle: u64,
    pending_pty_bytes: u64,
}

unsafe impl Send for BloodPinotSession {}

impl BloodPinotSession {
    pub fn new(rows: u16, cols: u16, is_pty: bool) -> Self {
        let handle = unsafe { blood_ffi::bm_blood_pinot_session_new(rows.max(1), cols.max(1), is_pty) };
        Self {
            handle,
            pending_pty_bytes: 0,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        if self.handle == 0 || bytes.is_empty() {
            return;
        }
        self.pending_pty_bytes = self.pending_pty_bytes.saturating_add(bytes.len() as u64);
        unsafe {
            let _ = blood_ffi::bm_blood_pinot_session_feed(self.handle, bytes.as_ptr(), bytes.len());
        }
    }

    pub fn take_pending_pty_bytes(&mut self) -> u64 {
        std::mem::take(&mut self.pending_pty_bytes)
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        if self.handle == 0 || rows == 0 || cols == 0 {
            return;
        }
        unsafe {
            let _ = blood_ffi::bm_blood_pinot_session_resize(self.handle, rows, cols);
        }
    }

    pub fn record_beat(&mut self, beat: u64) -> u64 {
        if self.handle == 0 {
            return 0;
        }
        unsafe { blood_ffi::bm_blood_pinot_session_record_beat(self.handle, beat) }
    }

    pub fn beat_count(&self) -> u64 {
        if self.handle == 0 {
            return 0;
        }
        unsafe { blood_ffi::bm_blood_pinot_session_beat_count(self.handle) }
    }

    pub fn seal_chunk(
        &mut self,
        session: u64,
        ns: u64,
        window: u64,
        index: u32,
        base: u32,
        clear_beats: bool,
    ) -> Option<Vec<u8>> {
        if self.handle == 0 {
            return None;
        }
        let mut buf = vec![0u8; 65_536];
        let mut out_len = 0u64;
        let rc = unsafe {
            blood_ffi::bm_blood_pinot_session_seal_chunk(
                self.handle,
                session,
                ns,
                window,
                index,
                base,
                clear_beats,
                buf.as_mut_ptr(),
                buf.len(),
                &mut out_len,
            )
        };
        if out_len == 0 {
            return None;
        }
        if rc == 0 {
            buf.truncate(out_len as usize);
            return Some(buf);
        }
        buf.resize(out_len as usize, 0);
        let rc2 = unsafe {
            blood_ffi::bm_blood_pinot_session_seal_chunk(
                self.handle,
                session,
                ns,
                window,
                index,
                base,
                clear_beats,
                buf.as_mut_ptr(),
                buf.len(),
                &mut out_len,
            )
        };
        if rc2 == 0 {
            buf.truncate(out_len as usize);
            Some(buf)
        } else {
            None
        }
    }

    pub fn stats(&self) -> BloodPinotStats {
        let mut st = BloodPinotStats::default();
        if self.handle != 0 {
            unsafe {
                let _ = blood_ffi::bm_blood_pinot_session_stats(self.handle, &mut st);
            }
        }
        st
    }

    pub fn term_modes(&self) -> u16 {
        if self.handle == 0 {
            return 0;
        }
        unsafe { blood_ffi::bm_blood_pinot_session_term_modes(self.handle) }
    }

    pub fn sync_held(&self) -> bool {
        if self.handle == 0 {
            return false;
        }
        unsafe { blood_ffi::bm_blood_pinot_session_sync_held(self.handle) }
    }

    pub fn verify_replay(&self) -> bool {
        if self.handle == 0 {
            return false;
        }
        unsafe { blood_ffi::bm_blood_pinot_session_verify_replay(self.handle) == 1 }
    }

    fn fetch_bytes<F: Fn(*mut u8, usize, *mut u64) -> i32>(&self, f: F) -> Option<Vec<u8>> {
        if self.handle == 0 {
            return None;
        }
        let mut buf = vec![0u8; 65_536];
        let mut out_len = 0u64;
        let rc = f(buf.as_mut_ptr(), buf.len(), &mut out_len);
        if out_len == 0 {
            return None;
        }
        if rc == 0 {
            buf.truncate(out_len as usize);
            return Some(buf);
        }
        buf.resize(out_len as usize, 0);
        if f(buf.as_mut_ptr(), buf.len(), &mut out_len) == 0 {
            buf.truncate(out_len as usize);
            Some(buf)
        } else {
            None
        }
    }

    pub fn seal_canonical_chunk(
        &mut self,
        session: u64,
        index: u32,
        base: u32,
        min_beat: u64,
        max_beat: u64,
        promote_spare: bool,
        clear_beats: bool,
    ) -> Option<Vec<u8>> {
        let seal_flags = u32::from(clear_beats) | (u32::from(promote_spare) << 1);
        self.fetch_bytes(|ptr, len, out_len| unsafe {
            blood_ffi::bm_blood_pinot_session_seal_canonical(
                self.handle,
                session,
                index,
                base,
                min_beat,
                max_beat,
                seal_flags,
                ptr,
                len,
                out_len,
            )
        })
    }

    pub fn welcome_payload(&self) -> Option<Vec<u8>> {
        self.fetch_bytes(|ptr, len, out_len| unsafe {
            blood_ffi::bm_blood_pinot_session_welcome(self.handle, ptr, len, out_len)
        })
    }

    pub fn dict_payload(&self) -> Option<Vec<u8>> {
        self.fetch_bytes(|ptr, len, out_len| unsafe {
            blood_ffi::bm_blood_pinot_session_dict(self.handle, ptr, len, out_len)
        })
    }

    pub fn bootstrap_keyframe_wire(&self) -> Option<Vec<u8>> {
        self.fetch_bytes(|ptr, len, out_len| unsafe {
            blood_ffi::bm_blood_pinot_session_bootstrap_kf(self.handle, ptr, len, out_len)
        })
    }

    pub fn last_beat_wire(&self) -> Option<Vec<u8>> {
        self.fetch_bytes(|ptr, len, out_len| unsafe {
            blood_ffi::bm_blood_pinot_session_last_beat_wire(self.handle, ptr, len, out_len)
        })
    }
}

impl Drop for BloodPinotSession {
    fn drop(&mut self) {
        if self.handle != 0 {
            unsafe { blood_ffi::bm_blood_pinot_session_free(self.handle) };
            self.handle = 0;
        }
    }
}

/// Search sealed `PNCH008`+`PNBM` chunks outward from `center_chunk` using `1-bit/row/beat` bitmaps.
pub fn search_pnch008_center_out(
    chunks: &[Vec<u8>],
    center_chunk: usize,
    query: &str,
    max_hits: usize,
) -> Vec<BloodCenterOutHit> {
    if chunks.is_empty() || query.is_empty() || max_hits == 0 {
        return Vec::new();
    }
    let total_bytes: usize = chunks.iter().map(|c| 4 + c.len()).sum();
    let mut packed = Vec::with_capacity(total_bytes);
    for ch in chunks {
        packed.extend_from_slice(&(ch.len() as u32).to_le_bytes());
        packed.extend_from_slice(ch);
    }
    let mut out = vec![
        CPinotCenterOutHit {
            chunk_idx: 0,
            row: 0,
            pad: 0,
            beat: 0,
        };
        max_hits
    ];
    let mut out_count = 0u64;
    let rc = unsafe {
        blood_ffi::bm_blood_pinot_search_center_out(
            packed.as_ptr(),
            packed.len(),
            center_chunk as u64,
            query.as_ptr(),
            query.len(),
            max_hits as u64,
            out.as_mut_ptr(),
            out.len(),
            &mut out_count,
        )
    };
    if rc != 0 {
        return Vec::new();
    }
    out.truncate(out_count as usize);
    out.into_iter()
        .map(|h| BloodCenterOutHit {
            chunk_idx: h.chunk_idx,
            beat: h.beat,
            row: h.row,
        })
        .collect()
}

/// Strip ANSI CSI/OSC/ESC sequences and resolve `\r` overwrites / `\x08` backspaces via Blood.
pub fn strip_ansi(input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }
    let mut buf = vec![0u8; input.len().max(64)];
    let mut out_len = 0u64;
    let rc = unsafe {
        blood_ffi::bm_blood_pinot_strip_ansi(
            input.as_ptr(),
            input.len(),
            buf.as_mut_ptr(),
            buf.len(),
            &mut out_len,
        )
    };
    if rc != 0 && out_len > 0 {
        buf.resize(out_len as usize, 0);
        let _ = unsafe {
            blood_ffi::bm_blood_pinot_strip_ansi(
                input.as_ptr(),
                input.len(),
                buf.as_mut_ptr(),
                buf.len(),
                &mut out_len,
            )
        };
    }
    buf.truncate(out_len as usize);
    String::from_utf8(buf).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// Replay a raw VT log file through `blood/vt` + `SlidingDedup` and return `(line_no, text)` pairs.
pub fn clean_vt_log_lines(raw: &[u8], rows: u16, cols: u16) -> Vec<(u64, String)> {
    if raw.is_empty() {
        return Vec::new();
    }
    let mut buf = vec![0u8; raw.len().max(256) + 256];
    let mut out_len = 0u64;
    let rc = unsafe {
        blood_ffi::bm_blood_pinot_clean_log(
            raw.as_ptr(),
            raw.len(),
            rows,
            cols,
            buf.as_mut_ptr(),
            buf.len(),
            &mut out_len,
        )
    };
    if rc != 0 && out_len > 0 {
        buf.resize(out_len as usize, 0);
        let rc2 = unsafe {
            blood_ffi::bm_blood_pinot_clean_log(
                raw.as_ptr(),
                raw.len(),
                rows,
                cols,
                buf.as_mut_ptr(),
                buf.len(),
                &mut out_len,
            )
        };
        if rc2 != 0 {
            return Vec::new();
        }
    }
    buf.truncate(out_len as usize);
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 12 <= buf.len() {
        let line_no = u64::from_le_bytes(buf[pos..pos + 8].try_into().unwrap_or([0; 8]));
        let slen = u32::from_le_bytes(buf[pos + 8..pos + 12].try_into().unwrap_or([0; 4])) as usize;
        pos += 12;
        if pos + slen > buf.len() {
            break;
        }
        let s = String::from_utf8_lossy(&buf[pos..pos + slen]).into_owned();
        pos += slen;
        out.push((line_no, s));
    }
    out
}

/// Decode a standalone `PNCH008`+`PNBM` chunk in Blood and return `(beat, text)` lines.
pub fn extract_pnch008_lines(chunk: &[u8]) -> Result<Vec<(u64, String)>, String> {
    if chunk.is_empty() {
        return Ok(Vec::new());
    }
    let mut buf = vec![0u8; chunk.len().max(256) * 2];
    let mut out_len = 0u64;
    let rc = unsafe {
        blood_ffi::bm_blood_pinot_extract_chunk_lines(
            chunk.as_ptr(),
            chunk.len(),
            buf.as_mut_ptr(),
            buf.len(),
            &mut out_len,
        )
    };
    if rc == -2 {
        return Err("invalid PNCH008 chunk".into());
    }
    if rc != 0 && out_len > 0 {
        buf.resize(out_len as usize, 0);
        let rc2 = unsafe {
            blood_ffi::bm_blood_pinot_extract_chunk_lines(
                chunk.as_ptr(),
                chunk.len(),
                buf.as_mut_ptr(),
                buf.len(),
                &mut out_len,
            )
        };
        if rc2 != 0 {
            return Err("failed to decode PNCH008 chunk".into());
        }
    }
    buf.truncate(out_len as usize);
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 12 <= buf.len() {
        let beat = u64::from_le_bytes(buf[pos..pos + 8].try_into().unwrap_or([0; 8]));
        let slen = u32::from_le_bytes(buf[pos + 8..pos + 12].try_into().unwrap_or([0; 4])) as usize;
        pos += 12;
        if pos + slen > buf.len() {
            break;
        }
        let s = String::from_utf8_lossy(&buf[pos..pos + slen]).into_owned();
        pos += slen;
        out.push((beat, s));
    }
    Ok(out)
}
