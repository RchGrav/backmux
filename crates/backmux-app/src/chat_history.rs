//! Linked-machine chat history cursor tracking, deduplication, async tail
//! loading, event-driven record cache, and remote target parsing (`:user@<machine>`).
mod cache;
mod loader;
mod proc_mux;

use libc::c_char;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::CStr;

const MAX_SEEN_LINES: usize = 16_384;
const ALIAS_MAX_LEN: usize = 64;
const ID_HEX_LEN: usize = 12;

const F_LOADED: u8 = 1 << 0;
const F_LOOKED: u8 = 1 << 1;

/// Raw 16-byte peer key (zero-padded). Fits 16-hex linked store IDs with no
/// heap allocation and no NUL terminator required since it is never lent to C.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct PeerKey([u8; 16]);

const _: () = {
    assert!(core::mem::size_of::<PeerKey>() == 16);
    assert!(core::mem::align_of::<PeerKey>() == 1);
};

impl PeerKey {
    fn from_str(s: &str) -> Self {
        let mut buf = [0u8; 16];
        let bytes = s.as_bytes();
        let n = bytes.len().min(16);
        buf[..n].copy_from_slice(&bytes[..n]);
        Self(buf)
    }
}

#[derive(Clone, Copy, Debug)]
struct PeerCursor {
    initial_end: u64,
    live_seen: u64,
}

pub struct BmChatHistory {
    flags: u8,
    peers: HashMap<PeerKey, PeerCursor>,
    seen: HashSet<(PeerKey, u64)>,
    seen_order: VecDeque<(PeerKey, u64)>,
    loader: loader::AsyncLoader,
}

impl BmChatHistory {
    pub(super) fn new() -> Self {
        Self {
            flags: 0,
            peers: HashMap::new(),
            seen: HashSet::new(),
            seen_order: VecDeque::new(),
            loader: loader::AsyncLoader::default(),
        }
    }

    fn begin_peer(&mut self, peer_id: &str, file_size: u64, past: bool) -> (u64, i64) {
        let key = PeerKey::from_str(peer_id);
        let looked = (self.flags & F_LOOKED) != 0;
        let cursor = self.peers.entry(key).or_insert_with(|| {
            let s0 = if past || !looked { file_size } else { 0 };
            PeerCursor {
                initial_end: s0,
                live_seen: s0,
            }
        });
        if past {
            (0, cursor.initial_end.min(i64::MAX as u64) as i64)
        } else {
            (cursor.live_seen, -1)
        }
    }

    fn set_live_offset(&mut self, peer_id: &str, offset: u64) {
        let key = PeerKey::from_str(peer_id);
        if let Some(cursor) = self.peers.get_mut(&key) {
            cursor.live_seen = cursor.live_seen.max(offset);
        } else {
            self.peers.insert(
                key,
                PeerCursor {
                    initial_end: offset,
                    live_seen: offset,
                },
            );
        }
    }

    fn admit_line(&mut self, peer_id: &str, offset: u64) -> bool {
        let key = (PeerKey::from_str(peer_id), offset);
        if !self.seen.insert(key) {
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

use backmux::chat_addresses::ChatAddresses;

const CHAT_ADDRESS_CAP: usize = 160;

#[no_mangle]
pub unsafe extern "C" fn bm_chat_addresses_open(store: *const c_char) -> *mut ChatAddresses {
    let Some(store) = cstr_to_str(store) else { return std::ptr::null_mut() };
    Box::into_raw(Box::new(ChatAddresses::load(std::path::Path::new(store))))
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_address(
    snapshot: *const ChatAddresses,
    address: *const c_char,
    key: *mut c_char,
    label: *mut c_char,
) -> bool {
    let (Some(snapshot), Some(address)) = (snapshot.as_ref(), cstr_to_str(address)) else { return false };
    let Some((id, name)) = snapshot.resolve(address) else { return false };
    write_cstr(key, CHAT_ADDRESS_CAP, id) && write_cstr(label, CHAT_ADDRESS_CAP, name)
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_addresses_close(snapshot: *mut ChatAddresses) {
    if !snapshot.is_null() {
        drop(Box::from_raw(snapshot));
    }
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
    !h.is_null() && ((*h).flags & F_LOADED) != 0
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_history_mark_loaded(h: *mut BmChatHistory) {
    if !h.is_null() {
        (*h).flags |= F_LOADED;
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_history_mark_looked(h: *mut BmChatHistory) {
    if !h.is_null() {
        (*h).flags |= F_LOOKED;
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
        assert_eq!(h.begin_peer("peer1", 100, false), (100, -1));
        h.flags |= F_LOOKED;
        assert!(h.admit_line("peer1", 100));
        assert!(h.admit_line("peer1", 150));
        h.set_live_offset("peer1", 220);
        assert_eq!(h.begin_peer("peer1", 220, true), (0, 100));
        assert!(!h.admit_line("peer1", 100));
        assert!(h.admit_line("peer1", 40));
    }

    #[test]
    fn replay_before_look_splits_at_s0() {
        let mut h = BmChatHistory::new();
        assert_eq!(h.begin_peer("peer1", 120, true), (0, 120));
        h.flags |= F_LOADED;
        assert_eq!(h.begin_peer("peer1", 180, false), (120, -1));
    }

    #[test]
    fn full_16_hex_peer_ids_remain_distinct() {
        let mut h = BmChatHistory::new();
        let a = "0123456789abcdef";
        let b = "0123456789abcde0";
        assert!(h.admit_line(a, 10));
        assert!(h.admit_line(b, 10));
        assert!(!h.admit_line(a, 10));
    }

    #[test]
    fn new_peer_after_first_look_does_not_double_replay() {
        let mut h = BmChatHistory::new();
        h.flags |= F_LOOKED;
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

    #[test]
    fn chat_address_buffer_fits_max_129_byte_name_at_machine() {
        let mut buf = [0 as c_char; CHAT_ADDRESS_CAP];
        let long_label = format!("{}@{}", "n".repeat(64), "m".repeat(64));
        assert_eq!(long_label.len(), 129);
        assert!(unsafe { write_cstr(buf.as_mut_ptr(), CHAT_ADDRESS_CAP, &long_label) });
        let out = unsafe { CStr::from_ptr(buf.as_ptr()) }.to_str().unwrap();
        assert_eq!(out, long_label);
    }
}
