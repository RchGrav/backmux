use super::native::Output;
use serde_json::{json, Value};

/// Machine-readable status, data, errors and cursors. PNG bytes are separate
/// so local consumers do not encode and decode an image for each frame.
#[derive(Clone, Debug)]
pub struct Reply {
    pub body: Value,
    pub image: Option<std::sync::Arc<[u8]>>,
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
}

impl Output {
    pub fn checked(self, phase: &str) -> Result<Self, Reply> {
        if self.code == 0 && !self.truncated {
            return Ok(self);
        }
        let code = match self.code {
            5 => "not_found",
            6 if matches!(phase, "record.launch" | "record.relaunch") => "running",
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
            } else if self.stderr.is_empty() && self.stdout.is_empty() {
                "The command ended without a diagnostic. Check the exit status."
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
