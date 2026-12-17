//! Sanitize untrusted display text at ACP consumer boundaries.

/// The MIPS release compiler predates stable str::floor_char_boundary.
pub(crate) fn byte_limit(text: &str, limit: usize) -> usize {
    let mut end = limit.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    end
}

#[test]
fn byte_limits_preserve_utf8() {
    let text = "a界🦀";
    for (limit, end) in [0, 1, 1, 1, 4, 4, 4, 4, 8, 8].into_iter().enumerate() {
        assert_eq!(byte_limit(text, limit), end);
    }
}

const MAX_ESC_STRING_LEN: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum SanState {
    #[default]
    Normal,
    AfterEsc,
    InCsiParams,
    InCsiInter,
    InOsc {
        len: usize,
        saw_esc: bool,
    },
    InString {
        len: usize,
        saw_esc: bool,
    },
    SkipOne,
}

/// Stateful streaming sanitizer for untrusted agent text.
///
/// Strips ANSI/VT escape sequences (including sequences split across chunks and
/// C1 introducers such as `U+009B` / `U+009D`), bounds unterminated OSC/DCS
/// strings at newline or 4096 chars, drops C0/C1 controls except `\n`, and
/// expands `\t` to 4 spaces.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentTextSanitizer {
    state: SanState,
}

impl AgentTextSanitizer {
    /// Resets parser state between turns or sessions.
    pub fn reset(&mut self) {
        self.state = SanState::Normal;
    }

    fn push_normal(&mut self, ch: char, out: &mut String) {
        match ch {
            '\x1b' => self.state = SanState::AfterEsc,
            '\u{009B}' => self.state = SanState::InCsiParams,
            '\u{009D}' => {
                self.state = SanState::InOsc {
                    len: 0,
                    saw_esc: false,
                }
            }
            '\u{0090}' | '\u{0098}' | '\u{009E}' | '\u{009F}' => {
                self.state = SanState::InString {
                    len: 0,
                    saw_esc: false,
                };
            }
            '\t' => out.push_str("    "),
            '\n' => out.push('\n'),
            '\r' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }

    /// Sanitizes the next chunk, preserving escape-sequence state across calls.
    pub fn push(&mut self, s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        for ch in s.chars() {
            match self.state {
                SanState::Normal => self.push_normal(ch, &mut out),
                SanState::AfterEsc => match ch {
                    '[' => self.state = SanState::InCsiParams,
                    ']' => {
                        self.state = SanState::InOsc {
                            len: 0,
                            saw_esc: false,
                        }
                    }
                    'P' | 'X' | '^' | '_' => {
                        self.state = SanState::InString {
                            len: 0,
                            saw_esc: false,
                        };
                    }
                    '(' | ')' | '*' | '+' => self.state = SanState::SkipOne,
                    '\n' => {
                        self.state = SanState::Normal;
                        out.push('\n');
                    }
                    _ => self.state = SanState::Normal,
                },
                SanState::SkipOne => {
                    self.state = SanState::Normal;
                    if ch == '\n' {
                        out.push('\n');
                    }
                }
                SanState::InCsiParams => {
                    if ('0'..='?').contains(&ch) {
                        // ECMA-48 CSI parameter byte (0x30..=0x3F).
                    } else if (' '..='/').contains(&ch) {
                        self.state = SanState::InCsiInter;
                    } else if ('@'..='~').contains(&ch) {
                        self.state = SanState::Normal;
                    } else {
                        // Invalid/non-CSI char aborts CSI and is emitted normally.
                        self.state = SanState::Normal;
                        self.push_normal(ch, &mut out);
                    }
                }
                SanState::InCsiInter => {
                    if (' '..='/').contains(&ch) {
                        // ECMA-48 CSI intermediate byte (0x20..=0x2F).
                    } else if ('@'..='~').contains(&ch) {
                        self.state = SanState::Normal;
                    } else {
                        self.state = SanState::Normal;
                        self.push_normal(ch, &mut out);
                    }
                }
                SanState::InOsc { len, saw_esc } => {
                    if saw_esc {
                        self.state = SanState::Normal;
                        if ch == '\n' {
                            out.push('\n');
                        }
                    } else if ch == '\x07' || ch == '\u{009C}' {
                        self.state = SanState::Normal;
                    } else if ch == '\x1b' {
                        self.state = SanState::InOsc {
                            len: len + 1,
                            saw_esc: true,
                        };
                    } else if ch == '\n' {
                        self.state = SanState::Normal;
                        out.push('\n');
                    } else if len + 1 >= MAX_ESC_STRING_LEN {
                        self.state = SanState::Normal;
                    } else {
                        self.state = SanState::InOsc {
                            len: len + 1,
                            saw_esc: false,
                        };
                    }
                }
                SanState::InString { len, saw_esc } => {
                    if saw_esc {
                        self.state = SanState::Normal;
                        if ch == '\n' {
                            out.push('\n');
                        }
                    } else if ch == '\u{009C}' {
                        self.state = SanState::Normal;
                    } else if ch == '\x1b' {
                        self.state = SanState::InString {
                            len: len + 1,
                            saw_esc: true,
                        };
                    } else if ch == '\n' {
                        self.state = SanState::Normal;
                        out.push('\n');
                    } else if len + 1 >= MAX_ESC_STRING_LEN {
                        self.state = SanState::Normal;
                    } else {
                        self.state = SanState::InString {
                            len: len + 1,
                            saw_esc: false,
                        };
                    }
                }
            }
        }
        out
    }
}

/// Strips ANSI/VT escape sequences (CSI, OSC, DCS, C1 introducers, 2-byte ESC)
/// and C0/C1 control characters (except `\n`), expanding `\t` to 4 spaces.
/// Applied at every boundary where agent-supplied text enters the terminal UI.
pub fn sanitize_agent_text(s: &str) -> String {
    AgentTextSanitizer::default().push(s)
}
