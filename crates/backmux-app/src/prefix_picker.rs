//! Alternate prefix key picker model backed by `BmBar`.
//! Allows choosing from curated presets or capturing any valid Ctrl chord directly.
use crate::bar::{BmBar, F_PREFIX_OPEN};
use libc::c_char;
use std::ffi::CStr;
use std::slice;

struct PrefixPreset {
    byte: u8,
    label: &'static CStr,
}

const PRESETS: [PrefixPreset; 8] = [
    PrefixPreset { byte: 0x00, label: c"Ctrl-Space (default)" },
    PrefixPreset { byte: 0x01, label: c"Ctrl-A" },
    PrefixPreset { byte: 0x02, label: c"Ctrl-B" },
    PrefixPreset { byte: 0x07, label: c"Ctrl-G" },
    PrefixPreset { byte: 0x1c, label: c"Ctrl-\\" },
    PrefixPreset { byte: 0x1d, label: c"Ctrl-]" },
    PrefixPreset { byte: 0x1e, label: c"Ctrl-^" },
    PrefixPreset { byte: 0x1f, label: c"Ctrl-_" },
];

/// Reject keys that would break terminal line editing, interrupts, or modal escape.
fn is_valid_prefix(byte: u8) -> bool {
    byte < 0x20 && !matches!(byte, 0x03 | 0x08 | 0x09 | 0x0a | 0x0d | 0x1b)
}

fn canonical_name(lead: u8) -> &'static str {
    match lead {
        0x00 => "ctrl-space",
        0x01 => "ctrl-a",
        0x02 => "ctrl-b",
        0x04 => "ctrl-d",
        0x05 => "ctrl-e",
        0x06 => "ctrl-f",
        0x07 => "ctrl-g",
        0x0b => "ctrl-k",
        0x0c => "ctrl-l",
        0x0e => "ctrl-n",
        0x0f => "ctrl-o",
        0x10 => "ctrl-p",
        0x11 => "ctrl-q",
        0x12 => "ctrl-r",
        0x13 => "ctrl-s",
        0x14 => "ctrl-t",
        0x15 => "ctrl-u",
        0x16 => "ctrl-v",
        0x17 => "ctrl-w",
        0x18 => "ctrl-x",
        0x19 => "ctrl-y",
        0x1a => "ctrl-z",
        0x1c => "ctrl-\\",
        0x1d => "ctrl-]",
        0x1e => "ctrl-^",
        0x1f => "ctrl-_",
        _ => "",
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_prefix_open(bar: *mut BmBar, current_lead: u8) {
    if let Some(b) = bar.as_mut() {
        b.set_flag(F_PREFIX_OPEN, true);
        b.prefix_cur = current_lead;
        b.prefix_sel = PRESETS
            .iter()
            .position(|p| p.byte == current_lead)
            .unwrap_or(0) as u8;
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_prefix_close(bar: *mut BmBar) {
    if let Some(b) = bar.as_mut() {
        b.set_flag(F_PREFIX_OPEN, false);
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_prefix_is_open(bar: *const BmBar) -> bool {
    bar.as_ref().is_some_and(|b| b.has_flag(F_PREFIX_OPEN))
}

#[no_mangle]
pub extern "C" fn bm_prefix_count() -> u8 {
    PRESETS.len() as u8
}

#[no_mangle]
pub unsafe extern "C" fn bm_prefix_selected(bar: *const BmBar) -> u8 {
    bar.as_ref().map_or(0, |b| b.prefix_sel)
}

#[no_mangle]
pub unsafe extern "C" fn bm_prefix_set_selected(bar: *mut BmBar, sel: u8) {
    if let Some(b) = bar.as_mut() {
        if (sel as usize) < PRESETS.len() {
            b.prefix_sel = sel;
        }
    }
}

#[no_mangle]
pub extern "C" fn bm_prefix_byte_at(index: u8) -> u8 {
    PRESETS.get(index as usize).map_or(0, |p| p.byte)
}

#[no_mangle]
pub extern "C" fn bm_prefix_label_at(index: u8) -> *const c_char {
    PRESETS.get(index as usize).map_or(c"".as_ptr(), |p| p.label.as_ptr())
}

#[no_mangle]
pub unsafe extern "C" fn bm_prefix_canonical(lead: u8, out: *mut c_char, cap: usize) -> usize {
    let s = canonical_name(lead);
    let bytes = s.as_bytes();
    if !out.is_null() && cap > 0 {
        let n = bytes.len().min(cap - 1);
        if n > 0 {
            std::ptr::copy_nonoverlapping(bytes.as_ptr().cast::<c_char>(), out, n);
        }
        *out.add(n) = 0;
    }
    bytes.len()
}

#[no_mangle]
pub unsafe extern "C" fn bm_prefix_key(
    bar: *mut BmBar,
    key: *const u8,
    len: usize,
    ctrl_chord_byte: i32,
    out_lead: *mut u8,
    out_reset: *mut bool,
    out_close: *mut bool,
) -> bool {
    let Some(b) = bar.as_mut() else {
        return false;
    };
    if !out_reset.is_null() {
        *out_reset = false;
    }
    if !out_close.is_null() {
        *out_close = false;
    }
    let bytes = if len == 0 || key.is_null() {
        &[]
    } else {
        slice::from_raw_parts(key, len)
    };
    let count = PRESETS.len() as u8;
    if bytes == b"\x1b" {
        b.set_flag(F_PREFIX_OPEN, false);
        if !out_close.is_null() {
            *out_close = true;
        }
        return false;
    }
    if bytes == b"\x1b[A" || bytes == b"\x1bOA" || bytes == b"k" || bytes == b"K" {
        b.prefix_sel = (b.prefix_sel + count - 1) % count;
        return false;
    }
    if bytes == b"\x1b[B" || bytes == b"\x1bOB" || bytes == b"j" || bytes == b"J" {
        b.prefix_sel = (b.prefix_sel + 1) % count;
        return false;
    }
    if bytes == b"\r" || bytes == b"\n" {
        let lead = PRESETS[b.prefix_sel.min(count - 1) as usize].byte;
        b.prefix_cur = lead;
        b.set_flag(F_PREFIX_OPEN, false);
        if !out_lead.is_null() {
            *out_lead = lead;
        }
        if !out_close.is_null() {
            *out_close = true;
        }
        return true;
    }
    if bytes == b"r" || bytes == b"R" {
        b.prefix_cur = 0;
        b.set_flag(F_PREFIX_OPEN, false);
        if !out_lead.is_null() {
            *out_lead = 0;
        }
        if !out_reset.is_null() {
            *out_reset = true;
        }
        if !out_close.is_null() {
            *out_close = true;
        }
        return true;
    }
    let captured = if (0..0x20).contains(&ctrl_chord_byte) {
        Some(ctrl_chord_byte as u8)
    } else if bytes.len() == 1 && bytes[0] < 0x20 {
        Some(bytes[0])
    } else {
        None
    };
    if let Some(lead) = captured {
        if is_valid_prefix(lead) && !canonical_name(lead).is_empty() {
            b.prefix_cur = lead;
            b.set_flag(F_PREFIX_OPEN, false);
            if !out_lead.is_null() {
                *out_lead = lead;
            }
            if !out_close.is_null() {
                *out_close = true;
            }
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bar::{bm_bar_close, bm_bar_open};

    #[test]
    fn presets_and_ctrl_chord_capture_work_and_reject_unsafe_keys() {
        let bar = bm_bar_open();
        unsafe {
            let (mut lead, mut reset, mut close) = (0u8, false, false);
            bm_prefix_open(bar, 0x07);
            assert_eq!(bm_prefix_selected(bar), 3); // Ctrl-G

            // Unsafe keys are ignored and do not close the dialog.
            for bad in [0x03u8, 0x08, 0x09] {
                assert!(!bm_prefix_key(bar, &bad, 1, -1, &mut lead, &mut reset, &mut close));
                assert!(!close);
            }
            // Capture arbitrary valid Ctrl chord (Ctrl-T = 0x14).
            let ctrl_t = [0x14u8];
            assert!(bm_prefix_key(bar, ctrl_t.as_ptr(), 1, -1, &mut lead, &mut reset, &mut close));
            assert_eq!(lead, 0x14);
            assert!(!reset);
            assert!(close);

            // Multi-byte CSI-u Ctrl-Space chord via ctrl_chord_byte.
            bm_prefix_open(bar, 0x01);
            assert!(bm_prefix_key(bar, b"\x1b[32;5u".as_ptr(), 7, 0, &mut lead, &mut reset, &mut close));
            assert_eq!(lead, 0);
            assert!(close);

            // Reset via 'r'.
            bm_prefix_open(bar, 0x01);
            assert!(bm_prefix_key(bar, b"r".as_ptr(), 1, -1, &mut lead, &mut reset, &mut close));
            assert_eq!(lead, 0);
            assert!(reset);
            assert!(close);

            let mut buf = [0 as c_char; 32];
            assert_eq!(bm_prefix_canonical(0x00, buf.as_mut_ptr(), buf.len()), 10);
            assert_eq!(CStr::from_ptr(buf.as_ptr()).to_str().unwrap(), "ctrl-space");
            assert_eq!(bm_prefix_canonical(0x1c, buf.as_mut_ptr(), buf.len()), 6);
            assert_eq!(CStr::from_ptr(buf.as_ptr()).to_str().unwrap(), "ctrl-\\");
            bm_bar_close(bar);
        }
    }
}
