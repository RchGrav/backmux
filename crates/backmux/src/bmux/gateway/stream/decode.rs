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
    glm_usage: bool,
    finish: Option<Finish>,
}

impl Stream {
    pub fn new(source: Dialect, target: Dialect, glm_usage: bool) -> Self {
        Self {
            state: Convert::default(),
            usage: json!({}),
            model: None,
            done: false,
            translated: String::new(),
            convert: (source != target).then_some(source),
            glm_usage,
            finish: None,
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
            if self.glm_usage {
                self.translated.push_str("data: [DONE]\n\n");
            }
            self.done = true;
            return Ok(());
        }
        let mut v: Value =
            serde_json::from_str(data).map_err(|_| "Invalid JSON in provider event.")?;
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
        if self.glm_usage {
            // OpenRouter can repeat the last finish reasons on its usage
            // event. GLM expects no more choices after the terminal one.
            if let Some(end) = &self.finish {
                if end.empty_usage_choice(&v) {
                    v["choices"] = json!([]);
                }
            } else {
                self.finish = Finish::from_frame(&v);
            }
            self.translated += &super::event(&v);
        } else if let Some(d) = self.convert {
            if v["choices"][0].is_object() {
                self.translated += &self.state.push(d, &v);
            }
        }
        Ok(())
    }
}

struct Finish {
    reason: String,
    native: Option<String>,
}

impl Finish {
    fn from_frame(frame: &Value) -> Option<Self> {
        let [choice] = frame["choices"].as_array()?.as_slice() else {
            return None;
        };
        let reason = choice["finish_reason"].as_str()?;
        if choice["index"] != 0 || reason.is_empty() {
            return None;
        }
        Some(Self {
            reason: reason.to_owned(),
            native: choice["native_finish_reason"].as_str().map(str::to_owned),
        })
    }

    fn empty_usage_choice(&self, frame: &Value) -> bool {
        let Some([choice]) = frame["choices"].as_array().map(Vec::as_slice) else {
            return false;
        };
        if !frame["usage"].is_object() || choice["index"] != 0 {
            return false;
        }
        let Some(delta) = choice["delta"].as_object() else {
            return false;
        };
        delta.iter().all(|(k, v)| {
            v.is_null()
                || (k == "role" && v == "assistant")
                || (matches!(k.as_str(), "content" | "reasoning" | "reasoning_content") && v == "")
                || (matches!(k.as_str(), "reasoning_details" | "tool_calls")
                    && v.as_array().is_some_and(Vec::is_empty))
        }) && choice.as_object().is_some_and(|fields| {
            fields.iter().all(|(k, v)| {
                v.is_null()
                    || match k.as_str() {
                        "index" | "delta" => true,
                        "finish_reason" => v == self.reason.as_str(),
                        "native_finish_reason" => self.native.as_deref().is_some_and(|r| v == r),
                        _ => false,
                    }
            })
        })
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
