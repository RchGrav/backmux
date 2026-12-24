//! Addressed messages carry the same visible recipient list across transports.
use super::{invalid, Config, Error, Reply, Runner};
use serde_json::{json, Value};
use std::collections::HashSet;

const CONTEXT: &str = "For context only. No action or reply requested. ";

/// The transport adds the sender and individual reply address separately.
pub fn addressed_text(to: &str, cc: &str, channel: &str, context: bool, text: &str) -> String {
    let mut heading = String::from("[");
    if context {
        heading.push_str(CONTEXT);
    }
    if !channel.is_empty() {
        heading.push_str(&format!("#{channel} | "));
    }
    heading.push_str(&format!("To: {to}"));
    if !cc.is_empty() {
        heading.push_str(&format!(" | Cc: {cc}"));
    }
    format!("{heading}] {text}")
}

fn names<'a>(x: &'a Value, key: &str) -> impl Iterator<Item = &'a str> {
    x[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::trim)
}

pub(super) fn validate(x: &Value) -> Result<(), Error> {
    let mut unique = HashSet::new();
    for name in names(x, "targets").chain(names(x, "cc")) {
        if name.is_empty()
            || name.starts_with('-')
            || name.contains([',', '[', ']', '|'])
            || name.chars().any(char::is_control)
            || name.len() > 129
        {
            return Err(invalid(
                "Provide a valid name, ID or inbox for each recipient.",
            ));
        }
        if !unique.insert(name) {
            return Err(invalid("List each recipient only once."));
        }
    }
    if unique.len() > 64 {
        return Err(invalid("Select at most 64 recipients, including copies."));
    }
    if let Some(channel) = x["channel"].as_str() {
        if !channel
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
        {
            return Err(invalid(
                "Use letters, digits, dots, underscores or hyphens in the channel name.",
            ));
        }
    }
    if x.get("targets").is_none() && (x.get("cc").is_some() || x.get("channel").is_some()) {
        return Err(invalid("Use targets with cc or channel."));
    }
    Ok(())
}

impl Config {
    /// Run the same validated delivery action for the command-line adapter.
    pub fn send_addressed(&self, args: &Value) -> Result<Reply, Error> {
        Runner::new(self, None).delivery("message.send", args)
    }
}

impl Runner<'_> {
    pub(super) fn send_addressed(&self, x: &Value) -> Result<Reply, Reply> {
        let to = names(x, "targets").collect::<Vec<_>>();
        let cc = names(x, "cc").collect::<Vec<_>>();
        let channel = x["channel"].as_str().unwrap_or("");
        let text = x["text"].as_str().unwrap();
        let mut deliveries = vec![];
        let mut failed = 0;
        for (list, context) in [(&to, false), (&cc, true)] {
            if list.is_empty() {
                continue;
            }
            let body = addressed_text(&to.join(", "), &cc.join(", "), channel, context, text);
            for target in list {
                let mut result = match self.send_message(target, &body) {
                    Ok(receipt) => {
                        if self.config.session_id == "web-operator"
                            && !self.config.store_dir.as_os_str().is_empty()
                        {
                            let _ = super::chat_log::append_chat_log(
                                &self.config.store_dir,
                                "web",
                                true,
                                target,
                                &body,
                            );
                        }
                        receipt
                    }
                    Err(reply) => {
                        failed += 1;
                        json!({"status":"failed", "error":reply.body["error"]})
                    }
                };
                result["target"] = json!(self
                    .masker
                    .map_or_else(|| target.to_string(), |m| m.mask_str(target)));
                result["role"] = json!(if context { "cc" } else { "to" });
                deliveries.push(result);
            }
        }
        let data = json!({"deliveries":deliveries, "failed":failed});
        if failed == 0 {
            Ok(Reply::ok(data))
        } else {
            let mut r = Reply::fail(
                "delivery_failed",
                "Check each recipient's result before resending.",
                "message.send",
            );
            r.body["data"] = data;
            Err(r)
        }
    }
}

/// Match the channel only at the start of an explicitly addressed message.
/// A mention in ordinary text must stay in the sender's direct conversation.
pub fn message_channel(text: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(text).ok()?.strip_prefix('[')?;
    let text = text.strip_prefix(CONTEXT).unwrap_or(text);
    let (channel, rest) = text.strip_prefix('#')?.split_once(" | To: ")?;
    (!channel.is_empty() && rest.contains("] ")).then_some(channel)
}
