//! In-place UTF-8 cursor editing, bracketed paste, and separate-or-combined
//! host/port parsing for the Server window (`#93` + `#197` / `A1`).
use super::{WebAction, WebPanel};
use std::net::{IpAddr, SocketAddr};
use unicode_width::UnicodeWidthChar;

pub(super) const PASTE_START: &[u8] = b"\x1b[200~";
pub(super) const PASTE_END: &[u8] = b"\x1b[201~";

/// Strip terminal bracketed-paste wrappers (`\x1b[200~` and `\x1b[201~`) while tracking
/// split-chunk paste state across `handle_key` calls. Returns `(cleaned_bytes, was_paste)`.
pub(super) fn strip_bracketed_paste(raw: &[u8], in_paste: &mut bool) -> (Vec<u8>, bool) {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    let mut pasted = *in_paste;
    while i < raw.len() {
        if raw[i..].starts_with(PASTE_START) {
            *in_paste = true;
            pasted = true;
            i += PASTE_START.len();
        } else if raw[i..].starts_with(PASTE_END) {
            *in_paste = false;
            pasted = true;
            i += PASTE_END.len();
        } else {
            out.push(raw[i]);
            i += 1;
        }
    }
    (out, pasted)
}

/// Parse an IP field edit that may be either a bare IPv4/IPv6 address (`127.0.0.2`,
/// `0.0.0.0`, `::1`, `[::1]`) preserving `fallback_port`, OR a full pasted endpoint
/// (`0.0.0.0:8787`, `[::1]:8787`) updating both IP and port together.
pub(super) fn parse_host_or_endpoint(raw: &str, fallback_port: u16) -> Result<SocketAddr, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("Enter an IPv4/IPv6 address or host:port endpoint.".into());
    }
    if let Ok(sa) = s.parse::<SocketAddr>() {
        if sa.port() == 0 {
            return Err("Invalid port 0. Use 1 to 65535.".into());
        }
        return Ok(sa);
    }
    if let Some(inner) = s.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
        let ip = inner
            .parse::<IpAddr>()
            .map_err(|_| "Invalid bracketed IPv6 address (example: [::1] or [::1]:8787).")?;
        return Ok(SocketAddr::new(ip, fallback_port));
    }
    let ip = s.parse::<IpAddr>().map_err(|_| {
        "Invalid IP or endpoint. Use IPv4 (0.0.0.0), IPv6 (::1), or [::1]:8787.".to_string()
    })?;
    Ok(SocketAddr::new(ip, fallback_port))
}

impl WebPanel {
    pub(super) fn edit_text(&mut self, key: &[u8]) -> WebAction {
        let (clean, was_paste) = strip_bracketed_paste(key, &mut self.in_bracketed_paste);
        if clean.is_empty() {
            return if was_paste {
                WebAction::Redraw
            } else {
                WebAction::None
            };
        }
        let key = clean.as_slice();
        let text = &mut self.edit_buf;
        let pos = self.edit_cursor.min(text.len());
        let prev = || text[..pos].char_indices().next_back().map_or(0, |(i, _)| i);
        let next = || pos + text[pos..].chars().next().map_or(0, char::len_utf8);
        self.edit_cursor = match key {
            b"\x1b[D" | b"\x1bOD" | b"\x02" if !was_paste => prev(),
            b"\x1b[C" | b"\x1bOC" | b"\x06" if !was_paste => next(),
            b"\x1b[H" | b"\x1bOH" | b"\x1b[1~" | b"\x1b[7~" | b"\x01" if !was_paste => 0,
            b"\x1b[F" | b"\x1bOF" | b"\x1b[4~" | b"\x1b[8~" | b"\x05" if !was_paste => text.len(),
            b"\x7f" | b"\x08" if !was_paste => {
                let start = prev();
                text.replace_range(start..pos, "");
                start
            }
            b"\x1b[3~" | b"\x04" if !was_paste => {
                let end = next();
                text.replace_range(pos..end, "");
                pos
            }
            b"\x15" if !was_paste => {
                text.clear();
                0
            }
            _ => {
                let Ok(raw_input) = std::str::from_utf8(key) else {
                    return WebAction::None;
                };
                let input = if was_paste {
                    raw_input.trim()
                } else {
                    raw_input
                };
                if input.is_empty() || input.chars().any(char::is_control) {
                    return WebAction::None;
                }
                let start = if self.setup.replace {
                    text.clear();
                    0
                } else {
                    pos
                };
                text.insert_str(start, input);
                start + input.len()
            }
        };
        self.setup.replace = false;
        self.notice = None;
        WebAction::Redraw
    }

    pub(super) fn edit_view(&self, width: usize) -> (String, usize) {
        let cur = self.edit_cursor.min(self.edit_buf.len());
        let (left, right) = self.edit_buf.split_at(cur);
        let mut start = left.len();
        let mut col = 0;
        for (i, ch) in left.char_indices().rev() {
            let cells = ch.width().unwrap_or(0);
            if col + cells >= width {
                break;
            }
            col += cells;
            start = i;
        }
        let mut visible = left[start..].to_owned();
        let mut used = col;
        for ch in right.chars() {
            used += ch.width().unwrap_or(0);
            if used > width {
                break;
            }
            visible.push(ch);
        }
        (visible, col)
    }
}
