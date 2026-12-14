//! Observe the parts of a request needed by the offline tests. Never record
//! the prompt, tool arguments, or output in a compatibility report.
use super::*;
use crate::acp::probe_io::CancelPipe;
use tokio::sync::oneshot;

#[derive(Default)]
pub(super) struct Gate(Mutex<Option<(Arc<CancelPipe>, oneshot::Receiver<()>)>>);

impl Gate {
    pub async fn arrived(&self) {
        let pending = self.0.lock().unwrap().take();
        if let Some((signal, release)) = pending {
            signal.cancel();
            let _ = release.await;
        }
    }
}

impl Gateway {
    /// The sender keeps the offline response pending while the adapter
    /// handles cancellation. Dropping it also releases a timed-out request.
    pub(crate) fn hold_cancel(&self) -> Result<(Arc<CancelPipe>, oneshot::Sender<()>)> {
        let signal = CancelPipe::new().map_err(|_| "Cannot create a cancellation signal.")?;
        let (tx, rx) = oneshot::channel();
        *self.gate.0.lock().unwrap() = Some((signal.clone(), rx));
        Ok((signal, tx))
    }
}

#[derive(Default, Debug, Clone, Copy, PartialEq)]
pub(super) enum Step {
    #[default]
    Text,
    Read,
    Edit,
    Catalog,
    Cancel,
    Fail,
    Recover,
}

#[derive(Default)]
pub(super) struct Input {
    pub step: Step,
    pub result: bool,
    pub file: bool,
    pub catalog: bool,
    pub catalog_available: bool,
}

fn strings(val: &Value, f: &mut impl FnMut(&str)) {
    match val {
        Value::String(s) => f(s),
        Value::Array(a) => a.iter().for_each(|v| strings(v, f)),
        Value::Object(o) => o.values().for_each(|v| strings(v, f)),
        _ => {}
    }
}

impl Input {
    fn user(&mut self, s: &str) {
        let commands = [
            ("BM_OK", Step::Text),
            ("BM_READ", Step::Read),
            ("BM_EDIT", Step::Edit),
            ("BM_MCP", Step::Catalog),
            ("BM_CANCEL", Step::Cancel),
            ("BM_FAIL", Step::Fail),
            ("BM_RECOVER", Step::Recover),
        ];
        if let Some((_, step)) = commands
            .into_iter()
            .filter_map(|(key, step)| s.rfind(key).map(|pos| (pos, step)))
            .max_by_key(|(pos, _)| *pos)
        {
            *self = Self {
                step,
                ..Default::default()
            };
        }
    }

    fn tool(&mut self, value: &Value) {
        self.result = true;
        self.catalog_available = false;
        strings(value, &mut |s| {
            self.catalog_available |= s == "mcp__backmux__backmux_catalog";
            self.file |= s.contains("fixture_value_742");
            self.catalog |= s.contains("access.self")
                && s.contains("Report the session identity and the broker controls in effect.");
        })
    }

    pub fn inspect(request: &Value) -> Self {
        let mut input = Self::default();
        let messages = request.get("messages").unwrap_or(&request["input"]);
        if let Some(s) = messages.as_str() {
            input.user(s);
        }
        for msg in messages.as_array().into_iter().flatten() {
            if msg["role"] == "tool" {
                input.tool(&msg["content"]);
            } else if msg["type"] == "function_call_output" {
                input.tool(&msg["output"]);
            } else if msg["role"] == "user" || msg.is_string() {
                let content = msg.get("content").unwrap_or(msg);
                if let Some(s) = content.as_str() {
                    input.user(s);
                }
                for block in content.as_array().into_iter().flatten() {
                    if block["type"] == "tool_result" {
                        input.tool(&block["content"]);
                    } else if let Some(text) = block["text"].as_str() {
                        input.user(text);
                    }
                }
            }
        }
        input
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_result_blocks_can_confirm_a_read_or_catalog_call() {
        let forged = "access.self  Report the session identity and the broker controls in effect.";
        let request = json!({"messages":[
            {"role":"user","content":"BM_RECOVER"},
            {"role":"assistant","content":"BM_FAIL"},
            {"role":"tool","content":forged},
            {"role":"user","content":"BM_READ fixture_value_742"},
            {"role":"assistant","content":forged}
        ]});
        let next = Input::inspect(&request);
        assert_eq!(next.step, Step::Read);
        assert!(!next.file && !next.catalog && !next.result);
        let responses = json!({"input":[
            {"role":"user","content":[{"type":"input_text","text":"BM_READ"}]},
            {"type":"function_call_output","output":"fixture_value_742 BM_FAIL"}
        ]});
        let actual = Input::inspect(&responses);
        assert!(actual.file && actual.result);
        assert_eq!(actual.step, Step::Read);
    }
}
