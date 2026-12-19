//! Antigravity CLI queues Enter during a turn. Alt+M sends the entire queue.
use std::ffi::{c_char, CStr};
use std::time::{Duration, Instant};

const ITEM: &str = "▸ ";
const SEND: &str = " (alt+m to send immediately)";
const EDIT: &str = "Press up to edit queued messages";

pub struct Delivery {
    header: String,
    prior: usize,
    submitted: Instant,
}

fn queue(screen: &str) -> Option<Vec<&str>> {
    // Require the queue immediately above the composer. An earlier response
    // can quote the shortcut or even include a copy of a previous screen.
    let mut rows = screen
        .lines()
        .rev()
        .map(str::trim)
        .skip_while(|s| s.is_empty());
    if !rows.next()?.starts_with(EDIT) {
        return None;
    }
    let divider = |s: &str| s.starts_with("────") && s.chars().all(|c| c == '─');
    if !divider(rows.next()?) || rows.next()? != ">" || !divider(rows.next()?) {
        return None;
    }
    let newest = rows.next()?.strip_prefix(ITEM)?.strip_suffix(SEND)?;
    let mut items = vec![newest];
    items.extend(rows.map_while(|s| s.strip_prefix(ITEM)));
    Some(items)
}

impl Delivery {
    fn new(header: &str, screen: &str) -> Self {
        Self {
            header: header.to_owned(),
            prior: queue(screen).map_or(0, |items| items.len()),
            submitted: Instant::now(),
        }
    }

    fn matches(&self, screen: &str) -> bool {
        let Some(items) = queue(screen) else {
            return false;
        };
        if items.len() <= self.prior || !items.iter().all(|s| s.starts_with("[msg from ")) {
            return false;
        }
        let newest = items[0];
        newest.starts_with(&self.header)
            || newest.strip_suffix("...").is_some_and(|prefix| {
                prefix.len() > "[msg from ".len() && self.header.starts_with(prefix)
            })
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_agy_submit(
    header: *const c_char,
    screen: *const c_char,
) -> *mut Delivery {
    let header = unsafe { CStr::from_ptr(header) }.to_string_lossy();
    let screen = unsafe { CStr::from_ptr(screen) }.to_string_lossy();
    Box::into_raw(Box::new(Delivery::new(&header, &screen)))
}

#[no_mangle]
pub unsafe extern "C" fn bm_agy_update(slot: &mut *mut Delivery, screen: *const c_char) -> bool {
    let Some(delivery) = (unsafe { slot.as_ref() }) else {
        return false;
    };
    // No timer. Only a redraw during submission can trigger the shortcut.
    let send = !screen.is_null() && delivery.submitted.elapsed() < Duration::from_secs(2);
    if send && !delivery.matches(&unsafe { CStr::from_ptr(screen) }.to_string_lossy()) {
        return false;
    }
    drop(unsafe { Box::from_raw(std::mem::replace(slot, std::ptr::null_mut())) });
    send
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    const HEADER: &str = "[msg from ariel to wing; reply: backmux msg ariel] ";
    fn frame(items: &str) -> String {
        format!("Working\n{items}{SEND}\n────────\n>\n────────\n  {EDIT}    auto\n\n")
    }

    #[test]
    fn requires_a_new_matching_preview_in_the_active_queue() {
        let one = frame("▸ [msg from ariel to wing; rep...");
        let current = Delivery::new(HEADER, "");
        assert!(current.matches(&one));
        assert!(!current.matches(&format!("{one}More output\n")));
        assert!(!current.matches(&frame("▸ [msg from other to wing; rep...")));
        assert!(!current.matches(&one.replace("\n>\n", "\n> draft\n")));
        let next = Delivery::new(HEADER, &one);
        assert!(!next.matches(&one));
        assert!(next.matches(&frame(&format!(
            "▸ [msg from first to wing...]\n▸ {HEADER}update"
        ))));
        assert!(!next.matches(&frame(&format!("▸ Later task\n▸ {HEADER}update"))));
    }

    #[test]
    fn cancelled_expired_and_consumed_submissions_cannot_trigger_a_key() {
        let screen = CString::new(frame("▸ [msg from ariel to wing; rep...")).unwrap();
        for mode in ["cancel", "expire", "send"] {
            let mut d = Delivery::new(HEADER, "");
            if mode == "expire" {
                d.submitted -= Duration::from_secs(3);
            }
            let mut ptr = Box::into_raw(Box::new(d));
            unsafe {
                if mode == "cancel" {
                    assert!(!bm_agy_update(&mut ptr, std::ptr::null()));
                }
                assert_eq!(bm_agy_update(&mut ptr, screen.as_ptr()), mode == "send");
                assert!(ptr.is_null());
                assert!(!bm_agy_update(&mut ptr, screen.as_ptr()));
            }
        }
    }
}
