//! Recipient identities survive sorting, filtering, and changes to a process name.
use backmux::api::addressed_text;
use libc::{c_char, c_int};
use std::ffi::{CStr, CString};

#[derive(Clone)]
struct Member {
    inbox: bool,
    key: CString,
    label: CString,
    copy: bool,
}

#[derive(Clone, Default)]
pub struct Audience {
    members: Vec<Member>,
    channel: CString,
}

impl Audience {
    fn member(&self, inbox: bool, key: &CStr) -> Option<usize> {
        self.members
            .iter()
            .position(|m| m.inbox == inbox && m.key.as_c_str() == key)
    }

    fn names(&self, copy: bool) -> String {
        self.members
            .iter()
            .filter(|m| m.copy == copy)
            .map(|m| m.label.to_string_lossy())
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn summary(&self) -> String {
        let cc = self.names(true);
        let mut names = self.names(false);
        if !cc.is_empty() {
            names.push_str(&format!(" | Cc: {cc}"));
        }
        names
    }
}

#[no_mangle]
pub extern "C" fn bm_chat_new() -> *mut Audience {
    Box::into_raw(Box::default())
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_free(a: *mut Audience) {
    if !a.is_null() {
        drop(Box::from_raw(a));
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_assign(a: &mut Audience, other: *const Audience) {
    *a = other.as_ref().cloned().unwrap_or_default();
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_role(a: &Audience, inbox: bool, key: *const c_char) -> c_int {
    a.member(inbox, CStr::from_ptr(key))
        .map_or(0, |i| 1 + a.members[i].copy as c_int)
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_toggle(
    a: &mut Audience,
    inbox: bool,
    key: *const c_char,
    label: *const c_char,
    copy: bool,
) -> bool {
    let key = CStr::from_ptr(key);
    if let Some(i) = a.member(inbox, key) {
        if a.members[i].copy == copy {
            a.members.remove(i);
        } else {
            a.members[i].copy = copy;
        }
    } else {
        if a.members.len() >= 64 {
            return false;
        }
        a.members.push(Member {
            inbox,
            key: key.to_owned(),
            label: CStr::from_ptr(label).to_owned(),
            copy,
        });
    }
    true
}

#[no_mangle]
pub extern "C" fn bm_chat_count(a: &Audience) -> usize {
    a.members.len()
}

#[no_mangle]
pub extern "C" fn bm_chat_has_to(a: &Audience) -> bool {
    a.members.iter().any(|m| !m.copy)
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_channel(a: &mut Audience, name: *const c_char) {
    a.channel = CStr::from_ptr(name).to_owned();
}

#[no_mangle]
pub extern "C" fn bm_chat_name(a: &Audience) -> *const c_char {
    a.channel.as_ptr()
}

#[no_mangle]
pub extern "C" fn bm_chat_same(a: &Audience, b: &Audience) -> bool {
    if !a.channel.is_empty() || !b.channel.is_empty() {
        return a.channel == b.channel;
    }
    a.members.len() == b.members.len()
        && a.members.iter().all(|m| {
            b.member(m.inbox, &m.key)
                .is_some_and(|i| m.copy == b.members[i].copy)
        })
}

#[repr(C)]
pub struct Destination {
    key: *const c_char,
    label: *const c_char,
    inbox: bool,
    copy: bool,
}

#[no_mangle]
pub extern "C" fn bm_chat_member(a: &Audience, index: usize, out: &mut Destination) -> bool {
    let Some(m) = a.members.get(index) else {
        return false;
    };
    *out = Destination {
        key: m.key.as_ptr(),
        label: m.label.as_ptr(),
        inbox: m.inbox,
        copy: m.copy,
    };
    true
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_summary(a: &Audience, out: *mut c_char, cap: usize) {
    if cap == 0 {
        return;
    }
    let value = a.summary();
    let n = value.len().min(cap - 1);
    std::ptr::copy_nonoverlapping(value.as_ptr(), out.cast(), n);
    *out.add(n) = 0;
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_text(
    a: &Audience,
    copy: bool,
    text: *const c_char,
    len: usize,
) -> *mut c_char {
    let text = String::from_utf8_lossy(std::slice::from_raw_parts(text.cast(), len));
    let body = addressed_text(
        &a.names(false),
        &a.names(true),
        &a.channel.to_string_lossy(),
        copy,
        &text,
    );
    CString::new(body).map_or(std::ptr::null_mut(), |s| libc::strdup(s.as_ptr()))
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_matches(
    a: &Audience,
    inbox: bool,
    key: *const c_char,
    text: *const c_char,
    len: usize,
) -> bool {
    if a.channel.is_empty() || a.member(inbox, CStr::from_ptr(key)).is_none() {
        return false;
    }
    let bytes = std::slice::from_raw_parts(text.cast(), len);
    backmux::api::message_channel(bytes).is_some_and(|name| name.as_bytes() == a.channel.as_bytes())
}
