//! Message history belongs to the process record across executions.
use super::Runner;
use crate::api::{Host, ProcessRef, Reply, StoreRef};
use serde::Serialize;
use serde_json::{json, Value};
use std::{io, time::Instant};

const ACTION: &str = "message.received";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageStatus {
    Queued,
    Sending,
    Acknowledged,
    Failed,
    /// A history entry may contain a rejection or delivery failure.
    Recorded,
}

#[derive(Serialize)]
pub struct ReceivedMessage {
    pub id: String,
    pub from: Option<String>,
    pub timestamp: i64,
    pub status: MessageStatus,
    /// The receiving agent requested this message by ID through Backmux.
    pub fetched: bool,
    #[serde(flatten)]
    pub content: MessageContent,
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum MessageContent {
    Preview { preview: String, truncated: bool },
    Full { text: String },
}

pub struct MessageHistory {
    pub process: ProcessRef,
    pub store: StoreRef,
    pub messages: Vec<ReceivedMessage>,
    stdout: String,
}

/// None checks for cancellation while scanning for a specific ID.
pub type MessageSink<'a> = dyn FnMut(Option<(ReceivedMessage, &str)>) -> io::Result<()> + 'a;

impl Host {
    pub fn received_messages(
        &mut self,
        target: &str,
        id: Option<&str>,
    ) -> Result<MessageHistory, Reply> {
        let mut args = json!({"target":target});
        if let Some(id) = id {
            args["id"] = json!(id);
        }
        self.config
            .validate(ACTION, &args)
            .map_err(|e| Reply::fail("invalid_argument", &e.to_string(), ACTION))?;
        self.refresh_mask()?;
        let history = Runner::new(&self.config, Some(&self.masker)).read_messages(target, id)?;
        self.output_guard().check()?;
        Ok(history)
    }
}

impl Runner<'_> {
    fn read_messages(&self, target: &str, id: Option<&str>) -> Result<MessageHistory, Reply> {
        let source = self.local_processes(target).ok_or_else(|| {
            Reply::fail(
                "unsupported",
                "Message history requires a local process store.",
                ACTION,
            )
        })?;
        let observed = self.process(target, "msg")?.observed;
        self.config
            .check(&["msg".into(), observed.id.id().into(), "--received".into()])
            .map_err(|_| {
                Reply::fail(
                    "access_denied",
                    "This session cannot read that process’s messages.",
                    ACTION,
                )
            })?;
        let dir = self.process_directory(source, &observed.store)?;
        let deadline = Instant::now() + self.timeout;
        let mut stdout = String::new();
        let mut messages = Vec::new();
        let mut sink = |row: Option<(ReceivedMessage, &str)>| {
            if self.operation.is_some_and(|op| op.cancelled()) {
                return Err(io::Error::from_raw_os_error(libc::ECANCELED));
            }
            if Instant::now() >= deadline {
                return Err(io::Error::from_raw_os_error(libc::ETIMEDOUT));
            }
            if let Some((mut message, rendered)) = row {
                if stdout.len() + rendered.len() > 8 * 1024 * 1024 {
                    return Err(io::Error::from_raw_os_error(libc::EFBIG));
                }
                stdout.push_str(rendered);
                if let Some(mask) = self.masker {
                    message.from = message.from.map(|s| mask.mask_str(&s));
                    let text = match &mut message.content {
                        MessageContent::Preview { preview, .. } => preview,
                        MessageContent::Full { text } => text,
                    };
                    *text = mask.mask_str(text);
                }
                messages.push(message);
            }
            Ok(())
        };
        source
            .messages(&dir, &self.config.store_dir, &observed, id, &mut sink)
            .map_err(|e| match e.raw_os_error() {
                Some(libc::ECANCELED) => {
                    Reply::fail("cancelled", "Message history read cancelled.", ACTION)
                }
                Some(libc::ETIMEDOUT) => {
                    Reply::fail("timeout", "Message history read timed out.", ACTION)
                }
                Some(libc::EFBIG) => {
                    Reply::fail("output_limit", "Message history exceeded 8 MiB.", ACTION)
                }
                _ => Reply::fail(
                    "history_read",
                    "Cannot read this process’s message history.",
                    ACTION,
                ),
            })?;
        if id.is_some() && messages.len() != 1 {
            let mut failure = if messages.is_empty() {
                Reply::fail(
                    "not_found",
                    "The process has no message with that ID.",
                    ACTION,
                )
            } else {
                Reply::fail(
                    "ambiguous",
                    "Several messages have that ID. List the process’s messages.",
                    ACTION,
                )
            };
            failure.body["error"]["cli_status"] = json!(1);
            return Err(failure);
        }
        if let Some(mask) = self.masker {
            stdout = mask.mask_str(&stdout);
        }
        Ok(MessageHistory {
            process: observed.id,
            store: observed.store,
            messages,
            stdout,
        })
    }

    pub(in crate::api) fn received(&self, target: &str, id: Option<&str>) -> Result<Reply, Reply> {
        let mut history = self.read_messages(target, id)?;
        let mut data =
            json!({"process":history.process,"store":history.store,"stderr":"","cli_status":0});
        data["stdout"] = Value::String(history.stdout);
        if id.is_some() {
            data["message"] = json!(history.messages.pop());
        } else {
            data["messages"] = json!(history.messages);
        }
        Ok(Reply::ok(data))
    }
}
