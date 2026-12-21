//! Active-user-typing detector for incoming PTY `backmux msg` delivery.
//! Holds incoming PTY messages while the user has an unsent line in progress
//! so a message never cuts off or auto-submits half-typed text.

pub const DEFAULT_HOLD_MS: i64 = 180_000;

const F_DIRTY: u8 = 1 << 0;
const F_CSI_PRIVATE: u8 = 1 << 1;
const F_CSI_PARAM_START: u8 = 1 << 2;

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
    csi_param: u16,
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
            csi_param: 0,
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
        self.csi_param = 0;
        self.set_flag(F_CSI_PRIVATE | F_CSI_PARAM_START, false);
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
                        self.csi_param = 0;
                        self.set_flag(F_CSI_PRIVATE, false);
                        self.set_flag(F_CSI_PARAM_START, true);
                    }
                    b']' => self.esc_kind = EscKind::Osc,
                    0x20..=0x7e => {
                        self.esc_kind = EscKind::Ground;
                        self.touch(now_ms, 1);
                    }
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
                        self.csi_param = 0;
                    } else if b.is_ascii_digit() {
                        self.set_flag(F_CSI_PARAM_START, false);
                        self.csi_param = self
                            .csi_param
                            .saturating_mul(10)
                            .saturating_add(u16::from(b - b'0'));
                    } else if (0x30..=0x3f).contains(&b) || (0x20..=0x2f).contains(&b) {
                        self.set_flag(F_CSI_PARAM_START, false);
                    } else if (0x40..=0x7e).contains(&b) {
                        self.esc_kind = EscKind::Ground;
                        let param = self.csi_param;
                        if !private && b == b'u' && param == 13 {
                            self.clear();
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
