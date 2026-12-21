//! The host verifies sender identity before delivering to a local recipient.
//! Linked transports and hosts without native bindings use the command adapter.
pub mod audience;
pub mod chat_log;
pub mod delivery;
pub mod inbox;
pub mod received;
pub mod withdraw;
use super::{
    catalog::invalid,
    launch::{BrokerLaunch, BrokerPlan},
    native::{Output, Runner},
    Config, Error, Reply,
};
use crate::acp::harnesses::find_harness;
use serde_json::{json, Value};

fn fields(name: &str) -> (&'static str, &'static str) {
    if name == "agent.delegate" {
        ("agent", "message")
    } else {
        ("target", "text")
    }
}

impl Config {
    pub(super) fn validate_delivery(&self, name: &str, x: &Value) -> Result<(), Error> {
        let (recipient, text) = fields(name);
        if name == "message.send" {
            audience::validate(x)?;
        }
        let target = x[recipient].as_str().unwrap_or_default().trim();
        if x.get("targets").is_none() && (target.is_empty() || target.starts_with('-')) {
            return Err(invalid(format!(
                "Invalid {recipient}. Specify a recipient without a leading hyphen."
            )));
        }
        if x.as_object()
            .unwrap()
            .values()
            .any(|v| v.as_str().is_some_and(|s| s.contains('\0')))
        {
            return Err(invalid("Message arguments cannot contain a NUL byte."));
        }
        if x[text].as_str().unwrap().trim().is_empty() {
            return Err(invalid(format!("Provide nonblank {text}.")));
        }
        if name == "agent.delegate" {
            if let Some(harness) = x["harness"].as_str() {
                self.check_harness(harness, x.get("host").is_some())?;
            }
            for key in ["host", "cwd"] {
                if let Some(value) = x[key].as_str() {
                    if !self.control || x.get("harness").is_none() {
                        return Err(invalid("Use host and cwd with a harness."));
                    }
                    if value.trim().is_empty() || value.starts_with('-') {
                        return Err(invalid(format!("Invalid {key}.")));
                    }
                }
            }
        }
        Ok(())
    }
}

impl Runner<'_> {
    pub(crate) fn delivery(&self, name: &str, args: &Value) -> Result<Reply, Error> {
        self.config.validate(name, args)?;
        Ok(self.collaborate(name, args).unwrap_or_else(|r| r))
    }

    // Only use this path for arguments constructed here. The public command
    // interface cannot choose a sender or an inherited policy.
    fn delivery_command(
        &self,
        args: &[String],
        input: Option<&str>,
        phase: &str,
    ) -> Result<Output, Reply> {
        self.command_result(self.execute(args, input), phase)
    }

    fn send_message(&self, target: &str, text: &str) -> Result<Value, Reply> {
        if self.local_processes(target).is_some() {
            return self
                .local_message(target, text)
                .map(|receipt| json!(receipt));
        }
        let mut args = vec!["msg".to_owned()];
        let id = &self.config.session_id;
        if !matches!(id.as_str(), "" | "default") {
            args.extend(["--as".into(), id.clone()]);
        }
        args.extend([target.into(), "--stdin".into()]);
        let out = self.delivery_command(&args, Some(text), "message.send")?;
        Ok(parse_msg_output(&out.stdout, &out.stderr))
    }

    pub(super) fn collaborate(&self, name: &str, x: &Value) -> Result<Reply, Reply> {
        if name == "message.send" && x.get("targets").is_some() {
            return self.send_addressed(x);
        }
        let (recipient, text) = fields(name);
        let target = x[recipient].as_str().unwrap().trim();
        let message = x[text].as_str().unwrap();
        let Some(harness) = x["harness"].as_str() else {
            let delivery = self.send_message(target, message)?;
            if !self.config.store_dir.as_os_str().is_empty() && name == "message.send" {
                let _ = chat_log::append_chat_log(&self.config.store_dir, "web", true, target, message);
            }
            return Ok(Reply::ok(json!({"delivery":delivery})));
        };

        let caller = &self.config.caller;
        let plan = BrokerPlan {
            name: Some(target.to_owned()),
            harness: Some(find_harness(harness).map_or(harness, |spec| spec.name).to_owned()),
            host: x["host"].as_str().map(str::to_owned),
            cwd: x["cwd"].as_str().map(str::to_owned),
            ..Default::default()
        };
        let receipt = self.broker(BrokerLaunch::delegate(plan))?;
        let id = receipt.broker.id().to_owned();
        caller.record_delegated_id(&id);
        if let Some(op) = self.operation {
            op.update(json!({"phase":"started","broker":id,"execution":receipt.execution}));
        }

        // A failed pane request leaves the broker available for delivery.
        let pane = match self.delegated_pane(&receipt) {
            Ok(Some(placement)) => placement,
            Ok(None) => match self.delivery_command(&["open".into(), id.clone()], None, "open") {
                Ok(_) => json!({"opened":true}),
                Err(reply) => json!({"opened":false,"error":reply.body["error"]}),
            },
            Err(reply) => json!({"opened":false,"error":reply.body["error"]}),
        };
        if let Some(op) = self.operation {
            op.update(json!({"phase":"pane","broker":id,"pane":pane}));
        }
        let mut data = json!(receipt);
        data["pane"] = pane;
        match self.send_message(&id, message) {
            Ok(delivery) => {
                data["delivery"] = delivery;
                Ok(Reply::ok(data))
            }
            Err(mut reply) => {
                if let Some(delivery) = reply.body["data"].get("delivery") {
                    data["delivery"] = delivery.clone();
                }
                reply.body["data"] = data;
                reply.body["next"]["note"] =
                    json!(format!("Check /resume {id} before resending the task."));
                Err(reply)
            }
        }
    }
}

// Older peers return only the delivery ID and a queue diagnostic.
fn parse_msg_output(stdout: &str, stderr: &str) -> Value {
    if let Some(line) = stdout.lines().find_map(|s| s.strip_prefix("@msg ")) {
        let mut words = line.split_ascii_whitespace();
        let status = words.next().unwrap_or("");
        let mut data = json!({"status":status});
        if let Some(n) = words.next().and_then(|n| n.parse::<u32>().ok()) {
            data["position"] = json!(n);
        }
        if let Some(reason) = words.next() {
            data["reason"] = json!(reason);
        }
        if let Some(id) = stdout
            .lines()
            .find(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            data["id"] = json!(id);
        }
        if status == "inbox" {
            data["note"] = json!("delivered to inbox (target pane is not an agent harness)");
        }
        return data;
    }
    let id = stdout
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_string);
    let position = parse_queued_position(stderr);
    let mut out = if stderr.contains("delivered to inbox") {
        let note = stderr
            .lines()
            .find(|l| l.contains("delivered to inbox"))
            .map(str::trim)
            .unwrap_or("delivered to inbox (target pane is not an agent harness)");
        json!({"status": "inbox", "note": note})
    } else if let Some(pos) = position {
        json!({"status": "queued", "position": pos})
    } else if stderr.contains("queued for ") {
        json!({"status": "queued"})
    } else {
        json!({"status": "sent"})
    };
    if let Some(id_val) = id {
        out["id"] = json!(id_val);
    }
    out
}

fn parse_queued_position(stderr: &str) -> Option<u64> {
    let idx = stderr.find("(position ")?;
    let rest = &stderr[idx + "(position ".len()..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<u64>().ok()
}

// Project activity and request recovery retain the same delivery evidence.
// Preserve order for addressed sends. Never copy nicknames or diagnostic text.
pub(super) fn delivery_evidence(data: &Value, out: &mut Value) {
    fn one(delivery: &Value) -> Value {
        let mut item = json!({});
        for key in ["status", "process", "store", "id", "role"] {
            if let Some(value) = delivery.get(key) {
                item[key] = value.clone();
            }
        }
        if let Some(code) = delivery["error"].get("code") {
            item["error"] = json!({"code":code});
        }
        item
    }
    if let Some(delivery) = data.get("delivery") {
        out["delivery"] = if delivery.is_string() {
            delivery.clone()
        } else {
            one(delivery)
        };
    }
    if let Some(rows) = data["deliveries"].as_array() {
        out["deliveries"] = Value::Array(rows.iter().map(one).collect());
        out["failed"] = data["failed"].clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delegation_marks_launch_as_delegated() {
        let launch = BrokerLaunch::delegate(BrokerPlan::default());
        assert_eq!(launch.policy, None);
        assert!(launch.delegated && !launch.operator && !launch.administrative);
    }
}
