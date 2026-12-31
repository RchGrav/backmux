//! Antigravity CLI queues Enter during a turn. Alt+M sends the entire queue.
//! Implemented in Blood (`blood/console/src/agy_delivery.blood` + `blood/cabi/src/zoom_peek_abi.blood`).

#[cfg(test)]
mod tests {
    use crate::blood_abi;
    use std::ffi::CString;

    const SEND: &str = " (alt+m to send immediately)";
    const EDIT: &str = "Press up to edit queued messages";
    const HEADER: &str = "[msg from ariel to wing; reply: backmux msg ariel] ";

    struct Delivery(u64);

    impl Delivery {
        fn new(header: &str, screen: &str) -> Self {
            let h = CString::new(header).unwrap();
            let s = CString::new(screen).unwrap();
            Self(unsafe { blood_abi::bm_agy_submit(h.as_ptr(), s.as_ptr()) })
        }

        fn matches(&self, screen: &str) -> bool {
            let s = CString::new(screen).unwrap();
            unsafe { blood_abi::bm_blood_agy_matches(self.0, s.as_ptr()) }
        }
    }

    impl Drop for Delivery {
        fn drop(&mut self) {
            unsafe { blood_abi::bm_blood_agy_free(self.0) };
        }
    }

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
        let header = CString::new(HEADER).unwrap();
        let empty = CString::new("").unwrap();
        let screen = CString::new(frame("▸ [msg from ariel to wing; rep...")).unwrap();
        for mode in ["cancel", "expire", "send"] {
            let mut slot = unsafe {
                if mode == "expire" {
                    blood_abi::bm_blood_agy_submit_expired(header.as_ptr(), empty.as_ptr())
                } else {
                    blood_abi::bm_agy_submit(header.as_ptr(), empty.as_ptr())
                }
            };
            unsafe {
                if mode == "cancel" {
                    assert!(!blood_abi::bm_agy_update(&mut slot, std::ptr::null()));
                }
                assert_eq!(blood_abi::bm_agy_update(&mut slot, screen.as_ptr()), mode == "send");
                assert_eq!(slot, 0);
                assert!(!blood_abi::bm_agy_update(&mut slot, screen.as_ptr()));
            }
        }
    }
}
