//! Active-user-typing detector for incoming PTY `backmux msg` delivery.
//! Holds incoming PTY messages while the user has an unsent line in progress
//! so a message never cuts off or auto-submits half-typed text.

pub const DEFAULT_HOLD_MS: i64 = 180_000;

const F_DIRTY: u8 = 1 << 0;
const F_CSI_PRIVATE: u8 = 1 << 1;
const F_CSI_PARAM_START: u8 = 1 << 2;
const F_CSI_INVALID: u8 = 1 << 3;

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EscKind {
    Ground = 0,
    Esc = 1,
    Csi = 2,
    X10Mouse = 3,
    Osc = 4,
    OscEsc = 5,
}

/// Compact exact-width typing state machine (`<= 24` bytes).
#[derive(Clone, Copy, Debug)]
pub struct PtyTyping {
    last_input_ms: i64, // -1 when unset
    approx_len: u16,
    csi_params: [u16; 3],
    csi_index: u8,
    csi_subparam: u8,
    csi_event: u8,
    flags: u8,
    esc_kind: EscKind,
    esc_rem: u8,
}

const _: () = {
    assert!(core::mem::size_of::<EscKind>() == 1);
    assert!(core::mem::size_of::<PtyTyping>() <= 24);
};

impl Default for PtyTyping {
    fn default() -> Self {
        Self::new()
    }
}

impl PtyTyping {
    pub const fn new() -> Self {
        Self {
            last_input_ms: -1,
            approx_len: 0,
            csi_params: [0; 3],
            csi_index: 0,
            csi_subparam: 0,
            csi_event: 0,
            flags: 0,
            esc_kind: EscKind::Ground,
            esc_rem: 0,
        }
    }

    #[inline]
    pub const fn is_dirty(&self) -> bool {
        (self.flags & F_DIRTY) != 0
    }

    #[inline]
    fn set_flag(&mut self, flag: u8, on: bool) {
        if on {
            self.flags |= flag;
        } else {
            self.flags &= !flag;
        }
    }

    fn clear(&mut self) {
        self.set_flag(F_DIRTY, false);
        self.approx_len = 0;
        self.last_input_ms = -1;
    }

    fn touch(&mut self, now_ms: i64, inc: u16) {
        self.set_flag(F_DIRTY, true);
        self.approx_len = self.approx_len.saturating_add(inc);
        self.last_input_ms = now_ms;
    }

    fn backspace(&mut self, now_ms: i64) {
        self.approx_len = self.approx_len.saturating_sub(1);
        if self.approx_len == 0 {
            self.clear();
        } else {
            self.last_input_ms = now_ms;
        }
    }

    pub fn on_detach(&mut self) {
        self.clear();
        self.esc_kind = EscKind::Ground;
        self.esc_rem = 0;
        self.reset_csi();
    }

    fn reset_csi(&mut self) {
        self.csi_params = [0; 3];
        self.csi_index = 0;
        self.csi_subparam = 0;
        self.csi_event = 0;
        self.set_flag(F_CSI_PRIVATE | F_CSI_INVALID, false);
        self.set_flag(F_CSI_PARAM_START, true);
    }

    fn csi_digit(&mut self, byte: u8) {
        let digit = u16::from(byte - b'0');
        if self.csi_subparam == 0 {
            if let Some(param) = self.csi_params.get_mut(usize::from(self.csi_index)) {
                *param = param.saturating_mul(10).saturating_add(digit);
            }
        } else if self.csi_index == 1 && self.csi_subparam == 1 {
            self.csi_event = self
                .csi_event
                .saturating_mul(10)
                .saturating_add(digit as u8);
        }
    }

    fn csi_enter(&mut self, now_ms: i64, final_byte: u8) -> bool {
        if self.flags & (F_CSI_PRIVATE | F_CSI_INVALID) != 0 {
            return false;
        }
        let enter = (final_byte == b'u' && self.csi_params[0] == 13)
            || (final_byte == b'~'
                && self.csi_params[0] == 27
                && self.csi_index == 2
                && self.csi_params[2] == 13);
        if !enter {
            return false;
        }
        // CSI-u defaults omitted modifiers/events to an unmodified key press.
        // Releases and unknown event types must neither submit nor extend a hold.
        if self.csi_event <= 2 {
            match self.csi_params[1] {
                0 | 1 => self.clear(),
                2 => self.touch(now_ms, 1), // Shift+Enter inserts a newline.
                _ => {}
            }
        }
        true
    }

    pub fn on_input(&mut self, bytes: &[u8], now_ms: i64) {
        for &b in bytes {
            match self.esc_kind {
                EscKind::Ground => match b {
                    0x1b => self.esc_kind = EscKind::Esc,
                    b'\r' | b'\n' | 0x03 | 0x04 | 0x15 => self.clear(),
                    0x7f | 0x08 => self.backspace(now_ms),
                    b'\t' | 0x20..=0x7e | 0xc0..=0xff => self.touch(now_ms, 1),
                    0x80..=0xbf if self.is_dirty() => self.last_input_ms = now_ms,
                    0x01 | 0x02 | 0x05 | 0x06 | 0x0b | 0x0e | 0x10 | 0x17 | 0x19
                        if self.is_dirty() =>
                    {
                        self.last_input_ms = now_ms;
                    }
                    _ => {}
                },
                EscKind::Esc => match b {
                    b'[' => {
                        self.esc_kind = EscKind::Csi;
                        self.reset_csi();
                    }
                    b']' => self.esc_kind = EscKind::Osc,
                    // ESC-prefixed printable keys are Alt shortcuts, not draft text.
                    0x20..=0x7e => self.esc_kind = EscKind::Ground,
                    0x1b => {}
                    _ => self.esc_kind = EscKind::Ground,
                },
                EscKind::Csi => {
                    let param_start = (self.flags & F_CSI_PARAM_START) != 0;
                    let private = (self.flags & F_CSI_PRIVATE) != 0;
                    if param_start && b == b'M' {
                        self.esc_kind = EscKind::X10Mouse;
                        self.esc_rem = 3;
                    } else if param_start && (b == b'<' || b == b'?' || b == b'>') {
                        self.set_flag(F_CSI_PRIVATE, true);
                        self.set_flag(F_CSI_PARAM_START, false);
                    } else if b.is_ascii_digit() {
                        self.set_flag(F_CSI_PARAM_START, false);
                        self.csi_digit(b);
                    } else if b == b';' {
                        self.set_flag(F_CSI_PARAM_START, false);
                        self.csi_index = self.csi_index.saturating_add(1);
                        self.csi_subparam = 0;
                        if self.csi_index > 2 {
                            self.set_flag(F_CSI_INVALID, true);
                        }
                    } else if b == b':' {
                        self.set_flag(F_CSI_PARAM_START, false);
                        self.csi_subparam = self.csi_subparam.saturating_add(1);
                        if (self.csi_index == 0 && self.csi_subparam > 2)
                            || (self.csi_index == 1 && self.csi_subparam > 1)
                        {
                            self.set_flag(F_CSI_INVALID, true);
                        }
                    } else if (0x20..=0x3f).contains(&b) {
                        self.set_flag(F_CSI_PARAM_START, false);
                        self.set_flag(F_CSI_INVALID, true);
                    } else if (0x40..=0x7e).contains(&b) {
                        self.esc_kind = EscKind::Ground;
                        let param = self.csi_params[0];
                        if self.csi_enter(now_ms, b) || self.csi_event == 3 {
                            continue;
                        }
                        let ignored = private && matches!(b, b'M' | b'm' | b'R' | b'c' | b'n')
                            || matches!(b, b'I' | b'O' | b'R' | b'c' | b'n')
                            || (b == b'~' && param == 201);
                        if !ignored
                            && matches!(b, b'A'..=b'D' | b'H' | b'F' | b'~')
                            && ((b == b'~' && param == 200) || self.is_dirty())
                        {
                            self.touch(now_ms, 0);
                        }
                    } else if b == 0x1b {
                        self.esc_kind = EscKind::Esc;
                    } else {
                        self.esc_kind = EscKind::Ground;
                    }
                }
                EscKind::X10Mouse => {
                    if self.esc_rem <= 1 {
                        self.esc_kind = EscKind::Ground;
                        self.esc_rem = 0;
                    } else {
                        self.esc_rem -= 1;
                    }
                }
                EscKind::Osc => {
                    if b == 0x07 {
                        self.esc_kind = EscKind::Ground;
                    } else if b == 0x1b {
                        self.esc_kind = EscKind::OscEsc;
                    }
                }
                EscKind::OscEsc => {
                    if b == b'\\' {
                        self.esc_kind = EscKind::Ground;
                    } else if b == 0x1b {
                        self.esc_kind = EscKind::OscEsc;
                    } else {
                        self.esc_kind = EscKind::Osc;
                    }
                }
            }
        }
    }

    #[inline]
    pub fn delay_ms(&self, now_ms: i64, hold_ms: i64) -> i64 {
        if !self.is_dirty() || hold_ms <= 0 || self.last_input_ms < 0 {
            return 0;
        }
        let deadline = self.last_input_ms.saturating_add(hold_ms);
        (deadline - now_ms).max(0)
    }

    #[inline]
    pub fn should_hold(&self, now_ms: i64, hold_ms: i64) -> bool {
        self.delay_ms(now_ms, hold_ms) > 0
    }
}

/// Read `BACKMUX_PTY_MSG_HOLD_MS` (default 180,000 ms / 3 min; <= 0 disables hold).
pub fn env_hold_ms() -> i64 {
    match std::env::var("BACKMUX_PTY_MSG_HOLD_MS") {
        Ok(val) => val.trim().parse::<i64>().unwrap_or(DEFAULT_HOLD_MS).max(0),
        Err(_) => DEFAULT_HOLD_MS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split_inputs(sequence: &[u8], mut check: impl FnMut(PtyTyping)) {
        for split in 0..=sequence.len() {
            let mut typing = PtyTyping::new();
            typing.on_input(b"draft", 1000);
            typing.on_input(&sequence[..split], 2000);
            typing.on_input(&sequence[split..], 2000);
            check(typing);
        }
        let mut typing = PtyTyping::new();
        typing.on_input(b"draft", 1000);
        for byte in sequence {
            typing.on_input(&[*byte], 2000);
        }
        check(typing);
    }

    #[test]
    fn plain_enter_encodings_submit_across_every_read_boundary() {
        for sequence in [
            &b"\x1b[13u"[..],
            b"\x1b[13;1u",
            b"\x1b[13;1:1u",
            b"\x1b[13;:1u",
            b"\x1b[13;1:2u",
            b"\x1b[27;1;13~",
        ] {
            split_inputs(sequence, |typing| {
                assert!(!typing.is_dirty(), "{sequence:?}");
                assert_eq!(typing.delay_ms(2000, DEFAULT_HOLD_MS), 0);
            });
        }
    }

    #[test]
    fn shifted_enter_keeps_a_draft_and_refreshes_hold() {
        for sequence in [&b"\x1b[13;2u"[..], b"\x1b[13;2:1u", b"\x1b[27;2;13~"] {
            split_inputs(sequence, |typing| {
                assert!(typing.is_dirty(), "{sequence:?}");
                assert_eq!(typing.delay_ms(2000, DEFAULT_HOLD_MS), DEFAULT_HOLD_MS);
            });
            let mut typing = PtyTyping::new();
            typing.on_input(sequence, 2000);
            assert!(typing.is_dirty(), "newline creates a draft: {sequence:?}");
        }
    }

    #[test]
    fn releases_neither_submit_nor_refresh_nor_create_a_draft() {
        for sequence in [
            &b"\x1b[13;1:3u"[..],
            b"\x1b[13;2:3u",
            b"\x1b[97;1:3u",
            b"\x1b[3;1:3~",
        ] {
            split_inputs(sequence, |typing| {
                assert!(typing.is_dirty(), "{sequence:?}");
                assert_eq!(
                    typing.delay_ms(2000, DEFAULT_HOLD_MS),
                    DEFAULT_HOLD_MS - 1000
                );
            });
            let mut typing = PtyTyping::new();
            typing.on_input(sequence, 2000);
            assert!(!typing.is_dirty(), "{sequence:?}");
        }
    }

    #[test]
    fn alt_shortcuts_neither_create_nor_refresh_a_draft() {
        for sequence in [&b"\x1bm"[..], b"\x1bs", b"\x1bx", b"\x1bM"] {
            split_inputs(sequence, |typing| {
                assert!(typing.is_dirty());
                assert_eq!(
                    typing.delay_ms(2000, DEFAULT_HOLD_MS),
                    DEFAULT_HOLD_MS - 1000
                );
            });
            let mut typing = PtyTyping::new();
            for byte in sequence {
                typing.on_input(&[*byte], 2000);
            }
            assert!(!typing.is_dirty(), "{sequence:?}");
            typing.on_input(b"x", 2100);
            assert!(typing.is_dirty());
            typing.on_input(b"\x7f", 2200);
            assert!(!typing.is_dirty(), "shortcut was not counted as text");
        }
    }

    #[test]
    fn unrelated_or_malformed_csi_never_submits_a_draft() {
        for sequence in [
            &b"\x1b[131u"[..],
            b"\x1b[13;5u",
            b"\x1b[27;2;13~",
            b"\x1b[?13u",
            b"\x1b[>13u",
            b"\x1b[13$u",
            b"\x1b[13;1:9u",
            b"\x1b[999999999999999u",
            b"\x1b[27;1;113~",
        ] {
            split_inputs(sequence, |typing| {
                assert!(typing.is_dirty(), "{sequence:?}")
            });
        }
    }

    #[test]
    fn terminal_reports_leave_hold_unchanged_and_paste_still_holds() {
        for sequence in [
            &b"\x1b[I\x1b[O"[..],
            b"\x1b[<35;12;34M",
            b"\x1b[M !#",
            b"\x1b]11;rgb:0000/0000/0000\x07",
            b"\x1b[12;34R",
            b"\x1b[201~",
        ] {
            split_inputs(sequence, |typing| {
                assert!(typing.is_dirty());
                assert_eq!(
                    typing.delay_ms(2000, DEFAULT_HOLD_MS),
                    DEFAULT_HOLD_MS - 1000
                );
            });
        }
        let mut typing = PtyTyping::new();
        typing.on_input(b"\x1b[200~", 1000);
        assert!(typing.is_dirty());
        typing.on_input(b"\x1b[201~", 2000);
        assert_eq!(
            typing.delay_ms(2000, DEFAULT_HOLD_MS),
            DEFAULT_HOLD_MS - 1000
        );
        typing.on_input(b"\x1b[13;1u", 3000);
        assert!(!typing.is_dirty());
    }

    #[test]
    fn sequential_sequences_reset_parameters_and_detach_resets_parser() {
        let mut typing = PtyTyping::new();
        typing.on_input(b"draft\x1b[13;2u\x1b[13u", 1000);
        assert!(!typing.is_dirty());
        typing.on_input(b"draft\x1b[13;1:", 2000);
        typing.on_detach();
        typing.on_input(b"x", 3000);
        assert!(typing.is_dirty());
        typing.on_input(b"\x7f", 3000);
        assert!(!typing.is_dirty());
        assert!(core::mem::size_of::<PtyTyping>() <= 24);
    }
}
