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
            "esc to ",
            "Esc to ",
            "Goal ",
            "← for agents",
        ]
        .iter()
        .any(|hint| row.starts_with(hint))
        || row.contains("(/goal")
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

fn unclipped(row: &str) -> Option<&str> {
    row.strip_suffix("...").or_else(|| row.strip_suffix('…'))
}

// The newest row carries the shortcut. On narrow screens agy can elide
// the end of the shortcut or truncate the preview before it even begins.
fn newest_preview(row: &str) -> Option<&str> {
    if let Some(text) = row.strip_suffix(SEND) {
        return Some(text);
    }
    let clipped = unclipped(row)?;
    if let Some(i) = clipped.rfind(" (") {
        if SEND.starts_with(&clipped[i..]) {
            return Some(&clipped[..i]);
        }
    }
    Some(row)
}

fn transient(row: &str) -> bool {
    row.is_empty()
        || row.starts_with("└ ")
        || row.starts_with("├ ")
        || row
            .strip_prefix(|c| ('\u{2800}'..='\u{28ff}').contains(&c))
            .is_some_and(|s| s.starts_with(' '))
}

fn queue(screen: &str) -> Option<impl Iterator<Item = &str>> {
    // Walk only the active UI from the bottom. A task strip may have its
    // own divider, but arbitrary output or a nonempty draft stops the scan.
    let mut rows = screen.lines().rev().map(str::trim);
    if !divider(rows.find(|row| !footer(row))?) {
        return None;
    }
    loop {
        let mut prompt = false;
        let mut status = false;
        loop {
            let row = rows.next()?;
            if divider(row) {
                break;
            }
            if row.is_empty() {
                continue;
            }
            if row == ">" && !prompt && !status {
                prompt = true;
            } else if !prompt && !row.starts_with('>') && footer(row) {
                status = true;
            } else {
                return None;
            }
        }
        if prompt {
            break;
        }
    }
    let newest = newest_preview(rows.find(|row| !transient(row))?.strip_prefix(ITEM)?)?;
    Some(std::iter::once(newest).chain(rows.map_while(|row| row.strip_prefix(ITEM))))
}

impl Delivery {
    fn new(header: &str, screen: &str) -> Self {
        Self {
            header: header.to_owned(),
            prior: queue(screen).map_or(0, Iterator::count),
            submitted: Instant::now(),
        }
    }

    fn matches(&self, screen: &str) -> bool {
        let Some(mut items) = queue(screen) else {
            return false;
        };
        // Newest first. A matched preview must still have at least the
        // entire pre-submission queue behind it, even on a batched redraw.
        let found = items.any(|text| {
            text.starts_with(&self.header)
                || unclipped(text).is_some_and(|prefix| {
                    prefix.len() > "[msg from ".len() && self.header.starts_with(prefix)
                })
        });
        found && items.take(self.prior).count() == self.prior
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
        assert!(next.matches(&frame(&format!("▸ Later task\n▸ {HEADER}update"))));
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
        assert!(delivery.matches(&format!("{mixed}● Swarm(worker) Done · 1 task\n────────")));
    }

    #[test]
    fn live_turn_has_a_spinner_before_the_composer_and_goal_below_it() {
        let header =
            "[msg from amber_sentinel to square_earth; reply: backmux msg amber_sentinel] ";
        let prior = frame("▸ My next task");
        let delivery = Delivery::new(header, &prior);
        let screen = format!(
            "▸ My next task\n▸ [msg from amber_sentinel to square_earth...{SEND}\n\
             ⠿ Reading file...\n────────\n>\n────────\n\
             ● Swarm(worker) Done · 95 posts · alt+s board · alt+x dismiss\n────────\n\
             Goal active (/goal pause)\nesc to cancel                  auto · Gemini Carbon · high"
        );
        assert!(delivery.matches(&screen));
        for status in [
            "⣟ Running command...",
            "⣾ Running command...\n└ Tip: Use /voice (or press f5) to record your prompt with your microphone.",
            "⣾ Running command...\n├ Active tool\n└ Tip: Use /voice",
            "⣿ Waiting",
            "",
            "  \n⠋ Reading...\n",
        ] {
            let paused = screen
                .replace("⠿ Reading file...", status)
                .replace(
                    "Goal active (/goal pause)",
                    "Goal paused (/goal resume)\n← for agents",
                )
                .replace("esc to cancel", "? for shortcuts");
            assert!(delivery.matches(&paused));
        }
        for output in [
            "⠿Transcript",
            "● Some tool",
            "○ Unknown",
            "ordinary history",
        ] {
            assert!(!delivery.matches(&screen.replace("⠿ Reading file...", output)));
        }
    }

    #[test]
    fn only_new_items_can_match_even_when_the_queue_is_mixed_or_clipped() {
        let old = frame("▸ [msg from ariel to wing…");
        let delivery = Delivery::new(HEADER, &old);
        assert!(!delivery.matches(&frame("▸ [msg from ariel to wing…\n▸ New human task")));
        assert!(delivery.matches(&frame(
            "▸ Old\n▸ [msg from ariel to wing…\n▸ New human task"
        )));
        for preview in [
            "[msg from ariel to wing…",
            "[msg from ariel to wing...",
            "[msg from ariel… (alt+m to sen...",
            "[msg from ariel... (alt+m to send immedi…",
        ] {
            let narrow = frame(&format!("▸ Prior\n▸ {preview}")).replace(SEND, "");
            assert!(delivery.matches(&narrow), "{preview}");
            assert!(!delivery.matches(&narrow.replace("ariel", "other")));
        }
        for invalid in ["[msg from …", "[msg from ariel", "[msg from ariel… (other…"] {
            assert!(!Delivery::new(HEADER, "")
                .matches(&frame(&format!("▸ {invalid}")).replace(SEND, "")));
        }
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
