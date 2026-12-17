//! The broker accepts one bounded request per channel. The sequence on a
//! send reply precedes the input, even if the program has already echoed it.
use super::{Condition, Delivery, Input, MouseAction, Reason};
use std::fmt::Write;

/// Check a local expression with the broker's POSIX flags before sending
/// any input. A peer may use another implementation of regcomp.
pub(super) fn valid_regex(pattern: &str) -> bool {
    let Ok(pattern) = std::ffi::CString::new(pattern) else {
        return false;
    };
    let mut compiled = std::mem::MaybeUninit::<libc::regex_t>::uninit();
    let flags = libc::REG_EXTENDED | libc::REG_NOSUB | libc::REG_NEWLINE;
    // regcomp initializes the storage on success. Only then may regfree read it.
    unsafe {
        if libc::regcomp(compiled.as_mut_ptr(), pattern.as_ptr(), flags) != 0 {
            return false;
        }
        libc::regfree(compiled.as_mut_ptr());
    }
    true
}

const MAX_REQUEST: usize = 1 << 20;
const MAX_MS: u64 = 86_400_000;

impl MouseAction {
    fn name(self) -> &'static str {
        match self {
            Self::Click => "click",
            Self::Press => "press",
            Self::Release => "release",
            Self::Move => "move",
            Self::Drag => "drag",
            Self::ScrollUp => "scroll-up",
            Self::ScrollDown => "scroll-down",
        }
    }
}

const TOO_LARGE: &str = "The encoded request exceeds the broker limit of 1 MiB.";

fn hex(buf: &mut String, data: &[u8]) -> Result<(), &'static str> {
    if data.len() > MAX_REQUEST.saturating_sub(buf.len()) / 2 {
        return Err(TOO_LARGE);
    }
    const DIGITS: &[u8] = b"0123456789abcdef";
    buf.reserve(2 * data.len());
    for b in data {
        buf.push(DIGITS[(b >> 4) as usize] as char);
        buf.push(DIGITS[(b & 15) as usize] as char);
    }
    Ok(())
}

pub(super) fn input(events: &[Input]) -> Result<String, &'static str> {
    let mut buf = String::from("send\n");
    for event in events {
        match event {
            Input::Text { text } => {
                buf.push_str("text ");
                hex(&mut buf, text.as_bytes())?;
            }
            Input::Paste { paste } => {
                buf.push_str("paste ");
                hex(&mut buf, paste.as_bytes())?;
            }
            Input::Key { key } => {
                if key.is_empty() || key.contains(['\n', '\r', '\0']) {
                    return Err("Use one key name per event.");
                }
                if key.len() > MAX_REQUEST.saturating_sub(buf.len()) {
                    return Err(TOO_LARGE);
                }
                buf.push_str("key ");
                buf.push_str(key);
            }
            Input::Mouse {
                mouse,
                row,
                col,
                button,
            } => {
                if !(1..=3).contains(button) || (*col).max(*row) > i32::MAX as u32 {
                    return Err("Check the mouse button and coordinates.");
                }
                let _ = write!(buf, "mouse {} {button} {row} {col}", mouse.name());
            }
        }
        buf.push('\n');
        if buf.len() > MAX_REQUEST {
            return Err(TOO_LARGE);
        }
    }
    Ok(buf)
}

pub(super) fn wait(condition: &Condition) -> Result<String, &'static str> {
    if condition.literal.is_some() && condition.regex.is_some() {
        return Err("Use either match or regex.");
    }
    let timeout = condition.timeout_ms.unwrap_or(30_000);
    if timeout > MAX_MS || condition.idle_ms.is_some_and(|ms| ms > MAX_MS) {
        return Err("A wait duration cannot exceed 24 hours.");
    }
    let mut request = String::from("wait");
    if let Some(idle) = condition.idle_ms {
        let _ = write!(request, " idle={}", idle.max(1));
    }
    if let Some(since) = condition.since {
        let _ = write!(request, " since={since}");
    }
    if let Some(pattern) = condition.regex.as_ref().or(condition.literal.as_ref()) {
        if pattern.contains('\0') {
            return Err("A screen pattern cannot contain a null byte.");
        }
        if condition.regex.is_some() {
            request.push_str(" regex=1");
        }
        request.push_str(" match=");
        hex(&mut request, pattern.as_bytes())?;
    }
    if condition.exit {
        request.push_str(" exit=1");
    }
    let _ = write!(request, " timeout={timeout}");
    if request.len() > MAX_REQUEST {
        return Err(TOO_LARGE);
    }
    Ok(request)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Status {
    Ok,
    Busy,
    Timeout,
    Ended,
    Closed,
    Error,
    Invalid,
}

#[derive(Debug)]
pub(super) struct Answer {
    pub status: Status,
    pub sequence: Option<u64>,
    pub reason: Option<Reason>,
    pub exit_code: Option<u8>,
    pub mouse_off: bool,
    pub clamped: bool,
}

impl Answer {
    pub fn parse(wire: &[u8]) -> Self {
        let mut words = std::str::from_utf8(wire)
            .unwrap_or_default()
            .split_ascii_whitespace();
        let status = match words.next() {
            Some("ok") => Status::Ok,
            Some("timeout") => Status::Timeout,
            Some("ended") => Status::Ended,
            Some("error") if wire == b"error busy\n" => Status::Busy,
            Some("error") if wire.starts_with(b"error the process has ended") => Status::Closed,
            Some("error") => Status::Error,
            _ => Status::Invalid,
        };
        let mut result = Self {
            status,
            sequence: None,
            reason: None,
            exit_code: None,
            mouse_off: false,
            clamped: false,
        };
        if !matches!(result.status, Status::Ok | Status::Timeout | Status::Ended) {
            return result;
        }
        for word in words {
            match word.split_once('=') {
                Some(("reason", "idle")) => result.reason = Some(Reason::Idle),
                Some(("reason", "match")) => result.reason = Some(Reason::Match),
                Some(("reason", "exit")) => result.reason = Some(Reason::Exit),
                Some(("seq", seq)) => result.sequence = seq.parse().ok(),
                Some(("exit_code", code)) => result.exit_code = code.parse().ok(),
                Some(("mouse", "off")) => result.mouse_off = true,
                Some(("mouse", "clamped")) => result.clamped = true,
                _ => {}
            }
        }
        result
    }

    pub fn delivery(&self, events: &[Input]) -> Delivery {
        match self.status {
            Status::Ok if !self.mouse_off => Delivery::Sent,
            Status::Ok if events.iter().any(|e| !matches!(e, Input::Mouse { .. })) => {
                Delivery::Partial
            }
            Status::Ok | Status::Busy | Status::Closed => Delivery::Undelivered,
            _ => Delivery::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payloads_do_not_create_extra_operations() {
        let events = [
            Input::Text { text: "a\n".into() },
            Input::Paste { paste: "λ".into() },
            Input::Key {
                key: "Enter".into(),
            },
            Input::Mouse {
                mouse: MouseAction::Click,
                col: 2,
                row: 5,
                button: 3,
            },
        ];
        assert_eq!(
            input(&events).unwrap(),
            "send\ntext 610a\npaste cebb\nkey Enter\nmouse click 3 5 2\n"
        );
        assert!(input(&[Input::Key {
            key: "Enter\nkey Up".into()
        }])
        .is_err());
        assert!(input(&[Input::Paste {
            paste: "x".repeat(MAX_REQUEST / 2)
        }])
        .is_err());
    }

    #[test]
    fn match_since_and_idle_follow_the_broker_grammar() {
        assert!(!valid_regex("unfinished["));
        assert!(valid_regex("^File [[:digit:]]+$"));
        let when = Condition {
            regex: Some("x+".into()),
            idle_ms: Some(0),
            since: Some(7),
            exit: true,
            timeout_ms: Some(150),
            ..Condition::default()
        };
        assert_eq!(
            wait(&when).unwrap(),
            "wait idle=1 since=7 regex=1 match=782b exit=1 timeout=150"
        );
        let timeout = Answer::parse(b"timeout seq=28\n");
        assert_eq!(timeout.status, Status::Timeout);
        assert_eq!(timeout.sequence, Some(28));
        let ended = Answer::parse(b"ended reason=exit seq=39 exit_code=7\n");
        assert_eq!(ended.status, Status::Ended);
        assert_eq!(ended.reason, Some(Reason::Exit));
        assert_eq!(ended.exit_code, Some(7));
    }
}
