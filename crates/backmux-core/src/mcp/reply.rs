use super::native::Output;
use serde_json::{json, Value};

pub(super) struct Reply {
    pub body: Value,
    pub image: Option<Value>,
}

impl Reply {
    pub fn new(status: &str, data: Value) -> Self {
        Self {
            body: json!({"status":status,"data":data}),
            image: None,
        }
    }
    pub fn ok(data: Value) -> Self {
        Self::new("ok", data)
    }
    pub fn fail(code: &str, message: &str, phase: &str) -> Self {
        let mut r = Self::new(
            if code == "timeout" {
                "timeout"
            } else {
                "error"
            },
            json!({}),
        );
        r.body["error"] = json!({"code":code,"message":message,"phase":phase});
        r
    }
    pub fn result(self, structured: bool) -> Value {
        let error = !matches!(
            self.body["status"].as_str(),
            Some("ok" | "accepted" | "queued")
        );
        let fallback = if structured {
            self.body["error"]["message"]
                .as_str()
                .or_else(|| self.body["status"].as_str())
                .unwrap_or("Backmux")
                .to_owned()
        } else {
            self.body.to_string()
        };
        let mut blocks = vec![json!({"type":"text","text":fallback})];
        if let Some(i) = self.image {
            blocks.push(i)
        }
        let mut result = json!({"content":blocks,"isError":error});
        if structured {
            result["structuredContent"] = self.body;
        }
        result
    }
}

impl Output {
    pub fn checked(self, phase: &str) -> Result<Self, Reply> {
        if self.code == 0 && !self.truncated {
            return Ok(self);
        }
        let code = match self.code {
            5 => "not_found",
            6 if phase != "remote.check" => "ambiguous",
            7 => "timeout",
            8 => "ended",
            9 => "mouse_disabled",
            10 => "no_console",
            11 if matches!(phase, "send" | "observe" | "wait" | "resize") => "run_changed",
            11 => "name_taken",
            _ if self.truncated => "output_limit",
            _ => "command_failed",
        };
        let mut r = Reply::fail(
            code,
            if self.truncated {
                "The output exceeded 8 MiB."
            } else if self.stderr.is_empty() {
                &self.stdout
            } else {
                &self.stderr
            },
            phase,
        );
        r.body["error"]["cli_status"] = json!(self.code);
        if self.code == 9 {
            r.body["next"] = json!({"action":"send","note":"Use a key event."})
        }
        Err(r)
    }
    pub fn json(&self) -> Result<Value, Reply> {
        serde_json::from_str(&self.stdout).map_err(|_| {
            Reply::fail(
                "invalid_output",
                "The command returned invalid JSON.",
                "decode",
            )
        })
    }
}
