//! Server-sent events end at a blank line. Network reads can split any
//! part of a field, UTF-8 code point or CRLF pair.
use super::{Convert, Dialect, Value};
use serde_json::json;

const MAX_EVENT: usize = 8 * 1024 * 1024;
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Default)]
pub(super) struct Decoder {
    line: Vec<u8>,
    data: Vec<u8>,
    cr: bool,
    started: bool,
    error: bool,
}

pub(super) struct Stream {
    pub state: Convert,
    pub usage: Value,
    pub model: Option<String>,
    pub done: bool,
    pub translated: String,
    convert: Option<Dialect>,
}

impl Stream {
    pub fn new(source: Dialect, target: Dialect) -> Self {
        Self {
            state: Convert::default(),
            usage: json!({}),
            model: None,
            done: false,
            translated: String::new(),
            convert: (source != target).then_some(source),
        }
    }

    fn event(&mut self, bytes: &[u8]) -> Result<()> {
        let data = std::str::from_utf8(bytes)
            .map_err(|_| "Invalid UTF-8 in provider event.")?
            .trim();
        if data.is_empty() {
            return Ok(());
        }
        if data == "[DONE]" {
            if self.convert.is_some() && !self.state.started {
                return Err("Provider ended the stream without a response.");
            }
            self.done = true;
            return Ok(());
        }
        let v: Value = serde_json::from_str(data).map_err(|_| "Invalid JSON in provider event.")?;
        if !v.is_object() {
            return Err("Expected a provider event object.");
        }
        let kind = v["type"].as_str();
        if !v["error"].is_null() || matches!(kind, Some("error" | "response.failed")) {
            return Err("The provider reported a stream error.");
        }
        let item = v.get("response").or_else(|| v.get("message")).unwrap_or(&v);
        if let Some(m) = item["model"].as_str() {
            self.model = Some(m.to_owned())
        }
        // Message deltas report cumulative usage. Keep counts from the
        // start event when a later delta supplies only output tokens.
        if let Some(map) = item["usage"].as_object() {
            self.usage.as_object_mut().unwrap().extend(map.clone());
        }
        if matches!(
            kind,
            Some("response.completed" | "response.incomplete" | "message_stop")
        ) {
            self.done = true;
        }
        if let Some(d) = self.convert {
            if v["choices"][0].is_object() {
                self.translated += &self.state.push(d, &v);
            }
        }
        Ok(())
    }
}

impl Decoder {
    pub(super) fn push(&mut self, bytes: &[u8], stream: &mut Stream) -> Result<()> {
        for &b in bytes {
            if std::mem::take(&mut self.cr) {
                self.end_line(stream)?;
                if stream.done {
                    break;
                }
                if b == b'\n' {
                    continue;
                }
            }
            match b {
                b'\r' => self.cr = true,
                b'\n' => {
                    self.end_line(stream)?;
                    if stream.done {
                        break;
                    }
                }
                _ if self.line.len() + self.data.len() >= MAX_EVENT => {
                    return Err("Provider event exceeds 8 MiB.")
                }
                _ => self.line.push(b),
            }
        }
        Ok(())
    }

    pub(super) fn eof(&mut self, stream: &mut Stream) -> Result<()> {
        if self.cr {
            self.end_line(stream)?;
        }
        if stream.done {
            Ok(())
        } else {
            Err("Interrupted provider stream.")
        }
    }

    fn end_line(&mut self, stream: &mut Stream) -> Result<()> {
        let mut line = self.line.as_slice();
        if !std::mem::replace(&mut self.started, true) {
            line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
        }
        if line.is_empty() {
            if self.error {
                return Err("The provider reported a stream error.");
            }
            if !self.data.is_empty() {
                stream.event(&self.data)?;
                self.data.clear();
            }
        } else {
            let mut fields = line.splitn(2, |b| *b == b':');
            let name = fields.next().unwrap_or_default();
            let value = fields.next().unwrap_or_default();
            let value = value.strip_prefix(b" ").unwrap_or(value);
            match name {
                b"data" => {
                    self.data.extend_from_slice(value);
                    self.data.push(b'\n');
                }
                b"event" => self.error = matches!(value, b"error" | b"response.failed"),
                _ => {}
            }
        }
        self.line.clear();
        Ok(())
    }
}
