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

fn divider(row: &str) -> bool {
    row.starts_with("────") && row.chars().all(|c| c == '─')
}

fn footer(row: &str) -> bool {
    row.is_empty()
        || [
            EDIT,
            "? for shortcuts",
            "esc to interrupt",
            "Esc to interrupt",
            "esc to cancel",
            "Esc to cancel",
        ]
        .iter()
        .any(|hint| row.starts_with(hint))
        || task_strip(row)
}

fn task_strip(row: &str) -> bool {
    if ["● Swarm(", "● Task("].iter().any(|prefix| {
        row.strip_prefix(prefix)
            .and_then(|task| task.split_once(") "))
            .is_some_and(|(_, status)| !status.is_empty())
    }) {
        return true;
    }
    let Some((time, status)) = row.strip_prefix("● [").and_then(|s| s.split_once("] ")) else {
        return false;
    };
    time.len() == 8
        && !status.is_empty()
        && time.bytes().enumerate().all(|(i, byte)| {
            if i == 2 || i == 5 {
                byte == b':'
            } else {
                byte.is_ascii_digit()
            }
        })
}

fn queue(screen: &str) -> Option<Vec<&str>> {
    // Only known status/footer rows may follow the active composer. Do not
    // search arbitrary output for an old queue preview or a quoted screen.
    let rows: Vec<_> = screen.lines().map(str::trim).collect();
    let mut bottom = rows.iter().rposition(|row| !footer(row))?;
    if !divider(rows[bottom]) {
        return None;
    }
    loop {
        let top = rows[..bottom].iter().rposition(|row| divider(row))?;
        let inside = &rows[top + 1..bottom];
        if inside.iter().any(|row| row.starts_with('>')) {
            // Padding is harmless, but every other composer row is a draft,
            // including one that happens to resemble a status or footer.
            let mut content = inside.iter().filter(|row| !row.is_empty());
            if content.next().copied() != Some(">") || content.next().is_some() {
                return None;
            }
            let mut previews = rows[..top].iter().rev();
            let newest = previews.next()?.strip_prefix(ITEM)?.strip_suffix(SEND)?;
            let mut items = vec![newest];
            items.extend(previews.map_while(|row| row.strip_prefix(ITEM)));
            return Some(items);
        }
        // A task strip may have its own divider below the composer. Only
        // cross that extra boundary when all intervening rows are known UI.
        if !inside.iter().all(|row| footer(row)) {
            return None;
        }
        bottom = top;
    }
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
    fn finds_the_composer_above_task_strips_and_footer_variants() {
        let delivery = Delivery::new(HEADER, "");
        let preview = "▸ [msg from ariel to wing; rep...";
        for suffix in [
            "● Swarm(reviewer) Done · 2 tasks\n────────\n? for shortcuts",
            "● [12:34:56] Review running\n────────\nesc to interrupt",
            "● Swarm(reviewer) Done · 2 tasks\n● [12:34:56] Build running",
            "────────\nPress up to edit queued messages · auto\n? for shortcuts",
        ] {
            assert!(
                delivery.matches(&format!("{}{}\n", frame(preview), suffix)),
                "{suffix}"
            );
        }
        for hint in ["esc to cancel", "Esc to cancel", "? for shortcuts"] {
            let screen = frame(preview).replace(EDIT, hint);
            assert!(delivery.matches(&screen), "{hint}");
        }
        let with_status = format!("{}● Swarm(worker) Done · 1 task\n────────", frame(preview));
        assert!(!Delivery::new(HEADER, &with_status).matches(&with_status));
        let padded = frame(preview).replace("\n>\n", "\n\n>   \n\n");
        assert!(delivery.matches(&padded));
    }

    #[test]
    fn never_searches_past_drafts_or_a_newer_composer() {
        let delivery = Delivery::new(HEADER, "");
        let preview = "▸ [msg from ariel to wing; rep...";
        let active = frame(preview);
        for composer in [
            "> draft",
            ">\nsecond draft line",
            ">\n● Swarm(draft) Done · still a draft",
            ">\nPress up to edit queued messages",
            ">\n>",
        ] {
            let screen = active.replace("\n>\n", &format!("\n{composer}\n"));
            assert!(!delivery.matches(&screen), "{composer}");
        }
        for suffix in [
            "New response text",
            "────────\n>\n────────\nPress up to edit queued messages",
            "────────\n> draft\n────────\n● Swarm(worker) Done · 1 task",
            "● [not a timestamp] quoted output",
        ] {
            assert!(
                !delivery.matches(&format!("{active}{suffix}\n")),
                "{suffix}"
            );
        }
        let detached = active.replace("\n────────\n>", "\nUnrelated output\n────────\n>");
        assert!(!delivery.matches(&detached));
        let mixed = frame(&format!("▸ Human task\n▸ {HEADER}update"));
        assert!(!delivery.matches(&format!("{mixed}● Swarm(worker) Done · 1 task\n────────")));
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
