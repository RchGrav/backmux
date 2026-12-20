//! Linked-machine chat history cursor tracking, deduplication, and remote
//! target parsing (`:user@<machine>`).
use libc::c_char;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::CStr;

const MAX_SEEN_LINES: usize = 16_384;
const ALIAS_MAX_LEN: usize = 64;
const ID_HEX_LEN: usize = 12;

#[derive(Clone, Copy, Debug)]
struct PeerCursor {
    initial_end: Option<u64>,
    live_seen: u64,
}

pub struct BmChatHistory {
    loaded: bool,
    looked: bool,
    peers: HashMap<String, PeerCursor>,
    seen: HashSet<(String, u64)>,
    seen_order: VecDeque<(String, u64)>,
}

impl BmChatHistory {
    fn new() -> Self {
        Self {
            loaded: false,
            looked: false,
            peers: HashMap::new(),
            seen: HashSet::new(),
            seen_order: VecDeque::new(),
        }
    }

    fn begin_peer(&mut self, peer_id: &str, file_size: u64, past: bool) -> (u64, i64) {
        let looked = self.looked;
        let cursor = self
            .peers
            .entry(peer_id.to_owned())
            .or_insert_with(|| {
                let s0 = if past || !looked { file_size } else { 0 };
                PeerCursor {
                    initial_end: Some(s0),
                    live_seen: s0,
                }
            });
        let initial_end = *cursor.initial_end.get_or_insert_with(|| {
            let s0 = if past || !looked { file_size } else { 0 };
            cursor.live_seen = cursor.live_seen.max(s0);
            s0
        });
        if past {
            (0, initial_end.min(i64::MAX as u64) as i64)
        } else {
            (cursor.live_seen, -1)
        }
    }

    fn set_live_offset(&mut self, peer_id: &str, offset: u64) {
        if let Some(cursor) = self.peers.get_mut(peer_id) {
            cursor.live_seen = cursor.live_seen.max(offset);
        } else {
            self.peers.insert(
                peer_id.to_owned(),
                PeerCursor {
                    initial_end: Some(offset),
                    live_seen: offset,
                },
            );
        }
    }

    fn admit_line(&mut self, peer_id: &str, offset: u64) -> bool {
        let key = (peer_id.to_owned(), offset);
        if !self.seen.insert(key.clone()) {
            return false;
        }
        self.seen_order.push_back(key);
        while self.seen_order.len() > MAX_SEEN_LINES {
            if let Some(old) = self.seen_order.pop_front() {
                self.seen.remove(&old);
            }
        }
        true
    }
}

fn is_valid_id(s: &str) -> bool {
    s.len() == ID_HEX_LEN && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_valid_alias(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= ALIAS_MAX_LEN
        && !s.starts_with('-')
        && !is_valid_id(s)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn split_target(target: &str) -> Option<(&str, &str)> {
    let (name, machine) = target.split_once('@')?;
    if machine.contains('@') || !is_valid_alias(machine) {
        return None;
    }
    if name == ":user" || is_valid_alias(name) || is_valid_id(name) {
        Some((name, machine))
    } else {
        None
    }
}

unsafe fn cstr_to_str<'a>(ptr: *const c_char) -> Option<&'a str> {
    if ptr.is_null() {
        return None;
    }
    CStr::from_ptr(ptr).to_str().ok()
}

unsafe fn write_cstr(dst: *mut c_char, cap: usize, value: &str) -> bool {
    if dst.is_null() {
        return true;
    }
    let bytes = value.as_bytes();
    if bytes.len() + 1 > cap {
        return false;
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr().cast::<c_char>(), dst, bytes.len());
    *dst.add(bytes.len()) = 0;
    true
}

#[no_mangle]
pub extern "C" fn bm_chat_history_open() -> *mut BmChatHistory {
    Box::into_raw(Box::new(BmChatHistory::new()))
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_history_close(h: *mut BmChatHistory) {
    if !h.is_null() {
        drop(Box::from_raw(h));
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_history_is_loaded(h: *const BmChatHistory) -> bool {
    !h.is_null() && (*h).loaded
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_history_mark_loaded(h: *mut BmChatHistory) {
    if !h.is_null() {
        (*h).loaded = true;
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_history_mark_looked(h: *mut BmChatHistory) {
    if !h.is_null() {
        (*h).looked = true;
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_history_begin_peer(
    h: *mut BmChatHistory,
    peer_id: *const c_char,
    file_size: u64,
    past: bool,
    out_from: *mut u64,
    out_limit: *mut i64,
) -> bool {
    if h.is_null() || out_from.is_null() || out_limit.is_null() {
        return false;
    }
    let Some(id) = cstr_to_str(peer_id) else {
        return false;
    };
    let (from, limit) = (*h).begin_peer(id, file_size, past);
    *out_from = from;
    *out_limit = limit;
    true
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_history_set_live_offset(
    h: *mut BmChatHistory,
    peer_id: *const c_char,
    offset: u64,
) {
    if h.is_null() {
        return;
    }
    if let Some(id) = cstr_to_str(peer_id) {
        (*h).set_live_offset(id, offset);
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_history_admit_line(
    h: *mut BmChatHistory,
    peer_id: *const c_char,
    offset: u64,
) -> bool {
    if h.is_null() {
        return true;
    }
    match cstr_to_str(peer_id) {
        Some(id) => (*h).admit_line(id, offset),
        None => false,
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_target_split(
    target: *const c_char,
    name_out: *mut c_char,
    name_cap: usize,
    machine_out: *mut c_char,
    machine_cap: usize,
) -> bool {
    let Some(s) = cstr_to_str(target) else {
        return false;
    };
    let Some((name, machine)) = split_target(s) else {
        return false;
    };
    write_cstr(name_out, name_cap, name) && write_cstr(machine_out, machine_cap, machine)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn look_before_replay_uses_initial_end_not_live_seen() {
        let mut h = BmChatHistory::new();
        // First live look sees S0 = 100.
        assert_eq!(h.begin_peer("peer1", 100, false), (100, -1));
        h.looked = true;
        // Live lines S0..S3 arrive.
        assert!(h.admit_line("peer1", 100));
        assert!(h.admit_line("peer1", 150));
        h.set_live_offset("peer1", 220);
        // Replay must stop at S0 = 100, NOT S3 = 220.
        assert_eq!(h.begin_peer("peer1", 220, true), (0, 100));
        // Duplicate live offset is rejected.
        assert!(!h.admit_line("peer1", 100));
        assert!(h.admit_line("peer1", 40));
    }

    #[test]
    fn replay_before_look_splits_at_s0() {
        let mut h = BmChatHistory::new();
        assert_eq!(h.begin_peer("peer1", 120, true), (0, 120));
        h.loaded = true;
        assert_eq!(h.begin_peer("peer1", 180, false), (120, -1));
    }

    #[test]
    fn new_peer_after_first_look_does_not_double_replay() {
        let mut h = BmChatHistory::new();
        h.looked = true;
        assert_eq!(h.begin_peer("peer2", 300, false), (0, -1));
        h.set_live_offset("peer2", 300);
        assert_eq!(h.begin_peer("peer2", 300, true), (0, 0));
    }

    #[test]
    fn admit_line_evicts_oldest_when_full() {
        let mut h = BmChatHistory::new();
        for i in 0..=MAX_SEEN_LINES as u64 {
            assert!(h.admit_line("p", i));
        }
        // Entry 0 was evicted; entry MAX_SEEN_LINES is still present.
        assert!(h.admit_line("p", 0));
        assert!(!h.admit_line("p", MAX_SEEN_LINES as u64));
    }

    #[test]
    fn split_target_accepts_user_alias_and_id() {
        assert_eq!(split_target(":user@mac"), Some((":user", "mac")));
        assert_eq!(split_target("rustic_hatch@DESKTOP-S529G96"), Some(("rustic_hatch", "DESKTOP-S529G96")));
        assert_eq!(split_target("0123456789ab@wsl"), Some(("0123456789ab", "wsl")));
        assert_eq!(split_target(":other@mac"), None);
        assert_eq!(split_target(":user@bad@mac"), None);
        assert_eq!(split_target("-bad@mac"), None);
        assert_eq!(split_target(":user@-mac"), None);
        assert_eq!(split_target("plain"), None);
        assert_eq!(split_target(":user@"), None);
    }
}
