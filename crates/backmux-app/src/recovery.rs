//! Post-crash Lost session discovery, atomic `crash_map.json` placement persistence,
//! batch recall selection model, and `[sudo]` re-elevation guidance.
#[path = "recovery_map.rs"]
mod map;

use libc::c_char;
use map::{
    atomic_write_0600, cbuf_to_string, copy_cstr, encode_crash_map, format_slot_label,
    format_workload, load_crash_map, record_is_lost, slot_from_zws, CrashSlot,
};
use serde_json::Value;
use std::ffi::CStr;
use std::fs;
use std::path::PathBuf;
use std::slice;

pub const REC_TERMINAL: u8 = 0x01;
pub const REC_SUDO: u8 = 0x02;
pub const REC_SELECTED: u8 = 0x04;

pub const ACT_NONE: u8 = 0;
pub const ACT_CLOSE: u8 = 1;
pub const ACT_DISMISS: u8 = 2;
pub const ACT_RECOVER_SELECTED: u8 = 3;
pub const ACT_RECOVER_ALL_USER: u8 = 4;
pub const ACT_SUDO_HINT: u8 = 5;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CrashSlotC {
    pub id: [c_char; 64],
    pub name: [c_char; 64],
    pub zone: u8,
    pub window: u8,
    pub subquad: u8,
    pub wide: bool,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RecoveryItemC {
    pub id: [c_char; 64],
    pub name: [c_char; 64],
    pub cwd: [c_char; 256],
    pub workload: [c_char; 128],
    pub slot_label: [c_char; 8],
    pub prior_slot: i16,
    pub wide: bool,
    pub flags: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RecoveryItem {
    pub id: String,
    pub name: String,
    pub cwd: String,
    pub workload: String,
    pub slot_label: String,
    pub prior_slot: i16,
    pub wide: bool,
    pub flags: u8,
}

pub struct BmRecovery {
    store_base: PathBuf,
    system_store_base: Option<PathBuf>,
    pub(crate) items: Vec<RecoveryItem>,
    pub(crate) selected: u16,
    pub(crate) sudo_hint: String,
    dismissed_boot_id: String,
    current_boot_id: String,
    last_saved_json: String,
    #[cfg(test)]
    boot_override: Option<String>,
}

#[cfg(not(test))]
extern "C" {
    fn backmux_current_boot_id(buf: *mut c_char, n: usize) -> bool;
}

impl BmRecovery {
    pub(crate) fn new(store_base: PathBuf, system_store_base: Option<PathBuf>) -> Self {
        Self {
            store_base,
            system_store_base,
            items: Vec::new(),
            selected: 0,
            sudo_hint: String::new(),
            dismissed_boot_id: String::new(),
            current_boot_id: String::new(),
            last_saved_json: String::new(),
            #[cfg(test)]
            boot_override: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn set_boot_override(&mut self, boot: &str) {
        self.boot_override = Some(boot.to_owned());
    }

    fn read_boot_id(&self) -> String {
        #[cfg(test)]
        if let Some(ref b) = self.boot_override {
            return b.clone();
        }
        #[cfg(not(test))]
        {
            let mut buf = [0 as c_char; 128];
            let ok = unsafe { backmux_current_boot_id(buf.as_mut_ptr(), buf.len()) };
            if ok {
                return cbuf_to_string(&buf);
            }
        }
        String::new()
    }

    fn map_path(&self) -> PathBuf {
        self.store_base.join("crash_map.json")
    }

    pub(crate) fn save_map(&mut self, slots: Vec<CrashSlot>) {
        let boot = self.read_boot_id();
        let path = self.map_path();
        let mut map = load_crash_map(&path);
        if !boot.is_empty() && map.boot_id != boot && !map.slots.is_empty() {
            map.prior_boot_id = map.boot_id.clone();
            map.prior_slots = map.slots.clone();
        }
        map.boot_id = boot;
        map.slots = slots;
        let payload = encode_crash_map(&map);
        if payload == self.last_saved_json {
            return;
        }
        if atomic_write_0600(&path, &payload).is_ok() {
            self.last_saved_json = payload;
        }
    }

    pub(crate) fn dismiss_for_boot(&mut self) {
        let boot = self.read_boot_id();
        self.current_boot_id = boot.clone();
        self.dismissed_boot_id = boot.clone();
        let path = self.map_path();
        let mut map = load_crash_map(&path);
        map.dismissed_boot_id = boot;
        let payload = encode_crash_map(&map);
        if atomic_write_0600(&path, &payload).is_ok() {
            self.last_saved_json = payload;
        }
    }

    pub(crate) fn scan(&mut self) {
        let boot = self.read_boot_id();
        self.current_boot_id = boot.clone();
        let map = load_crash_map(&self.map_path());
        self.dismissed_boot_id = map.dismissed_boot_id.clone();
        let mut found: Vec<RecoveryItem> = Vec::new();
        let mut dirs: Vec<(PathBuf, bool)> = vec![(self.store_base.clone(), false)];
        if let Some(ref sys) = self.system_store_base {
            if sys != &self.store_base {
                dirs.push((sys.join("runs"), true));
            }
        }
        for (dir, is_sys) in dirs {
            let Ok(rd) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                if stem.len() != 12 || !stem.bytes().all(|b| b.is_ascii_hexdigit()) {
                    continue;
                }
                let Ok(raw) = fs::read_to_string(&p) else {
                    continue;
                };
                let Ok(v) = serde_json::from_str::<Value>(&raw) else {
                    continue;
                };
                if !record_is_lost(&v, &boot) {
                    continue;
                }
                let id = v.get("id").and_then(Value::as_str).unwrap_or("").to_owned();
                if id.is_empty() || found.iter().any(|x| x.id == id) {
                    continue;
                }
                let name_raw = v.get("name").and_then(Value::as_str).unwrap_or("");
                let name = if name_raw.is_empty() {
                    id.chars().take(12).collect::<String>()
                } else {
                    name_raw.to_owned()
                };
                let cwd = v
                    .get("working")
                    .or_else(|| v.get("cwd"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let workload = format_workload(&v);
                let is_term = v.get("console_sock").and_then(Value::as_str).is_some_and(|s| !s.is_empty())
                    || v.get("shell").and_then(Value::as_str).is_some_and(|s| !s.is_empty())
                    || v.get("size_cols").and_then(Value::as_u64).unwrap_or(0) > 0;
                let needs_sudo = is_sys || v.get("invoked_via_sudo").and_then(Value::as_bool).unwrap_or(false);
                let rec_boot = v.get("boot_id").and_then(Value::as_str).unwrap_or("");
                let matched_slot = map
                    .prior_slots
                    .iter()
                    .find(|s| s.id == id)
                    .or_else(|| {
                        if !map.boot_id.is_empty() && map.boot_id == rec_boot {
                            map.slots.iter().find(|s| s.id == id)
                        } else {
                            None
                        }
                    });
                let (prior_slot, slot_label, wide) = match matched_slot {
                    Some(s) => (slot_from_zws(s.zone, s.window, s.subquad), format_slot_label(s.zone, s.window, s.subquad), s.wide),
                    None => (-1, "--".to_owned(), false),
                };
                let mut flags = 0u8;
                if is_term {
                    flags |= REC_TERMINAL;
                }
                if needs_sudo {
                    flags |= REC_SUDO;
                } else {
                    flags |= REC_SELECTED;
                }
                found.push(RecoveryItem { id, name, cwd, workload, slot_label, prior_slot, wide, flags });
            }
        }
        found.sort_by(|a, b| {
            let a_sudo = (a.flags & REC_SUDO) != 0;
            let b_sudo = (b.flags & REC_SUDO) != 0;
            let a_has_slot = a.prior_slot >= 0;
            let b_has_slot = b.prior_slot >= 0;
            a_sudo
                .cmp(&b_sudo)
                .then_with(|| (!a_has_slot).cmp(&(!b_has_slot)))
                .then_with(|| if a_has_slot && b_has_slot { a.prior_slot.cmp(&b.prior_slot) } else { std::cmp::Ordering::Equal })
                .then_with(|| a.name.cmp(&b.name))
        });
        self.items = found;
        self.selected = 0;
        self.sudo_hint = self
            .items
            .iter()
            .find(|i| (i.flags & REC_SUDO) != 0)
            .map(|i| format!("Requires elevation: sudo backmux recall {}", i.id))
            .unwrap_or_default();
    }

    pub(crate) fn should_auto_open(&self) -> bool {
        !self.items.is_empty() && (self.current_boot_id.is_empty() || self.dismissed_boot_id != self.current_boot_id)
    }

    pub(crate) fn place(&self, arows: u16, tcols: u16) -> (u16, u16, u16, u16) {
        let w = tcols.clamp(24, 92).min(tcols.max(1));
        let want_h = (self.items.len() as u16).clamp(1, 14) + 5;
        let h = want_h.min(arows.max(1));
        let y = arows.saturating_sub(h) / 2;
        let x = tcols.saturating_sub(w) / 2;
        (y, x, h, w)
    }

    fn first_sudo_id(&self, only_selected: bool) -> Option<String> {
        self.items
            .iter()
            .find(|i| (i.flags & REC_SUDO) != 0 && (!only_selected || (i.flags & REC_SELECTED) != 0))
            .map(|i| i.id.clone())
    }

    pub(crate) fn handle_key(&mut self, bytes: &[u8]) -> (u8, Option<String>) {
        if bytes == b"\x1b" || bytes == b"q" {
            return (ACT_CLOSE, None);
        }
        if self.items.is_empty() {
            return (ACT_CLOSE, None);
        }
        let n = self.items.len() as u16;
        if bytes == b"\x1b[A" || bytes == b"\x1bOA" || bytes == b"k" {
            self.selected = if self.selected == 0 { n - 1 } else { self.selected - 1 };
            self.sync_hint_to_selected();
            return (ACT_NONE, None);
        }
        if bytes == b"\x1b[B" || bytes == b"\x1bOB" || bytes == b"j" {
            self.selected = (self.selected + 1) % n;
            self.sync_hint_to_selected();
            return (ACT_NONE, None);
        }
        if bytes == b"\x1b[H" || bytes == b"\x1bOH" {
            self.selected = 0;
            self.sync_hint_to_selected();
            return (ACT_NONE, None);
        }
        if bytes == b"\x1b[F" || bytes == b"\x1bOF" {
            self.selected = n - 1;
            self.sync_hint_to_selected();
            return (ACT_NONE, None);
        }
        if bytes == b" " {
            let idx = self.selected as usize;
            let it = &mut self.items[idx];
            it.flags ^= REC_SELECTED;
            if (it.flags & REC_SUDO) != 0 {
                let id = it.id.clone();
                self.sudo_hint = format!("Requires elevation: sudo backmux recall {id}");
                return (ACT_NONE, Some(id));
            }
            return (ACT_NONE, None);
        }
        if bytes == b"d" || bytes == b"D" {
            self.dismiss_for_boot();
            return (ACT_DISMISS, None);
        }
        if bytes == b"a" || bytes == b"A" {
            let mut any_user = false;
            for it in &mut self.items {
                if (it.flags & REC_SUDO) == 0 {
                    it.flags |= REC_SELECTED;
                    any_user = true;
                }
            }
            if any_user {
                return (ACT_RECOVER_ALL_USER, self.first_sudo_id(false));
            }
            if let Some(sid) = self.first_sudo_id(false) {
                self.sudo_hint = format!("Requires elevation: sudo backmux recall {sid}");
                return (ACT_SUDO_HINT, Some(sid));
            }
            return (ACT_CLOSE, None);
        }
        if bytes == b"\r" || bytes == b"\n" {
            let any_user = self.items.iter().any(|i| (i.flags & REC_SELECTED) != 0 && (i.flags & REC_SUDO) == 0);
            if any_user {
                return (ACT_RECOVER_SELECTED, self.first_sudo_id(true).or_else(|| self.first_sudo_id(false)));
            }
            if let Some(sid) = self.first_sudo_id(true).or_else(|| {
                let cur = &self.items[self.selected as usize];
                ((cur.flags & REC_SUDO) != 0).then(|| cur.id.clone())
            }) {
                self.sudo_hint = format!("Requires elevation: sudo backmux recall {sid}");
                return (ACT_SUDO_HINT, Some(sid));
            }
            return (ACT_NONE, None);
        }
        (ACT_NONE, None)
    }

    fn sync_hint_to_selected(&mut self) {
        if let Some(it) = self.items.get(self.selected as usize) {
            if (it.flags & REC_SUDO) != 0 {
                self.sudo_hint = format!("Requires elevation: sudo backmux recall {}", it.id);
            }
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_recovery_open(store_base: *const c_char, system_store_base: *const c_char) -> *mut BmRecovery {
    if store_base.is_null() {
        return std::ptr::null_mut();
    }
    let base = CStr::from_ptr(store_base).to_string_lossy().into_owned();
    let sys = if !system_store_base.is_null() {
        let s = CStr::from_ptr(system_store_base).to_string_lossy().into_owned();
        if s.is_empty() { None } else { Some(PathBuf::from(s)) }
    } else {
        None
    };
    Box::into_raw(Box::new(BmRecovery::new(PathBuf::from(base), sys)))
}

#[no_mangle]
pub unsafe extern "C" fn bm_recovery_close(r: *mut BmRecovery) {
    if !r.is_null() {
        drop(Box::from_raw(r));
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_crash_map_save(r: *mut BmRecovery, slots: *const CrashSlotC, count: u16) {
    let Some(rec) = r.as_mut() else {
        return;
    };
    let slice = if count == 0 || slots.is_null() { &[] } else { slice::from_raw_parts(slots, count as usize) };
    let mapped: Vec<CrashSlot> = slice
        .iter()
        .map(|s| CrashSlot {
            id: cbuf_to_string(&s.id),
            name: cbuf_to_string(&s.name),
            zone: s.zone,
            window: s.window,
            subquad: s.subquad,
            wide: s.wide,
        })
        .filter(|s| !s.id.is_empty())
        .collect();
    rec.save_map(mapped);
}

#[no_mangle]
pub unsafe extern "C" fn bm_recovery_scan(r: *mut BmRecovery) {
    if let Some(rec) = r.as_mut() {
        rec.scan();
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_recovery_should_auto_open(r: *const BmRecovery) -> bool {
    r.as_ref().is_some_and(BmRecovery::should_auto_open)
}

#[no_mangle]
pub unsafe extern "C" fn bm_recovery_count(r: *const BmRecovery) -> u16 {
    r.as_ref().map_or(0, |rec| rec.items.len() as u16)
}

#[no_mangle]
pub unsafe extern "C" fn bm_recovery_selected_index(r: *const BmRecovery) -> u16 {
    r.as_ref().map_or(0, |rec| rec.selected)
}

#[no_mangle]
pub unsafe extern "C" fn bm_recovery_item(r: *const BmRecovery, index: u16, out: *mut RecoveryItemC) -> bool {
    let (Some(rec), Some(o)) = (r.as_ref(), out.as_mut()) else {
        return false;
    };
    let Some(it) = rec.items.get(index as usize) else {
        return false;
    };
    copy_cstr(&mut o.id, &it.id);
    copy_cstr(&mut o.name, &it.name);
    copy_cstr(&mut o.cwd, &it.cwd);
    copy_cstr(&mut o.workload, &it.workload);
    copy_cstr(&mut o.slot_label, &it.slot_label);
    o.prior_slot = it.prior_slot;
    o.wide = it.wide;
    o.flags = it.flags;
    true
}

#[no_mangle]
pub unsafe extern "C" fn bm_recovery_place(
    r: *const BmRecovery, arows: u16, tcols: u16,
    y: *mut u16, x: *mut u16, h: *mut u16, w: *mut u16,
) {
    let Some(rec) = r.as_ref() else {
        return;
    };
    let (my, mx, mh, mw) = rec.place(arows, tcols);
    if !y.is_null() { *y = my; }
    if !x.is_null() { *x = mx; }
    if !h.is_null() { *h = mh; }
    if !w.is_null() { *w = mw; }
}

#[no_mangle]
pub unsafe extern "C" fn bm_recovery_key(
    r: *mut BmRecovery, key: *const u8, len: usize, sudo_id: *mut c_char, sudo_cap: usize,
) -> u8 {
    let Some(rec) = r.as_mut() else {
        return ACT_NONE;
    };
    let bytes = if len == 0 || key.is_null() { &[] } else { slice::from_raw_parts(key, len) };
    let (act, sid) = rec.handle_key(bytes);
    if !sudo_id.is_null() && sudo_cap > 0 {
        let out = slice::from_raw_parts_mut(sudo_id, sudo_cap);
        copy_cstr(out, sid.as_deref().unwrap_or(""));
    }
    act
}

#[no_mangle]
pub unsafe extern "C" fn bm_recovery_click(
    r: *mut BmRecovery, row: u16, col: u16, arows: u16, tcols: u16, sudo_id: *mut c_char, sudo_cap: usize,
) -> u8 {
    let Some(rec) = r.as_mut() else {
        return ACT_NONE;
    };
    let (y, x, h, w) = rec.place(arows, tcols);
    if row < y || row >= y + h || col < x || col >= x + w {
        return ACT_CLOSE;
    }
    let body_top = y + 2;
    let body_bot = y + h.saturating_sub(2);
    if row >= body_top && row < body_bot {
        let idx = (row - body_top) as usize;
        if idx < rec.items.len() {
            rec.selected = idx as u16;
            return bm_recovery_key(r, b" ".as_ptr(), 1, sudo_id, sudo_cap);
        }
    }
    ACT_NONE
}

#[no_mangle]
pub unsafe extern "C" fn bm_recovery_dismiss(r: *mut BmRecovery) {
    if let Some(rec) = r.as_mut() {
        rec.dismiss_for_boot();
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_recovery_sudo_hint(r: *const BmRecovery, out: *mut c_char, cap: usize) -> usize {
    let Some(rec) = r.as_ref() else {
        return 0;
    };
    if !out.is_null() && cap > 0 {
        let buf = slice::from_raw_parts_mut(out, cap);
        copy_cstr(buf, &rec.sudo_hint);
    }
    rec.sudo_hint.len()
}

#[cfg(test)]
#[path = "recovery_tests.rs"]
mod tests;
