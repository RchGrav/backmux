//! Outside senders share a retained inbox and an unread position with the CLI.
use crate::{
    api::{native::Runner, Host, Reply},
    events::Notification,
};
use serde::Serialize;
use serde_json::json;
use std::os::fd::AsFd;

#[derive(Debug, Serialize)]
pub struct InboxMessage {
    pub timestamp: i64,
    pub from: String,
    pub text: String,
}

#[derive(Debug, Default, Serialize)]
pub struct InboxReceipt {
    pub inbox: String,
    pub messages: Vec<InboxMessage>,
    pub count: usize,
    pub stdout: String,
    pub stderr: String,
    pub cli_status: i32,
}

/// The reader announces the inbox with None. Rejecting a row leaves it unread.
pub type InboxSink<'a> = dyn FnMut(&str, Option<InboxMessage>, &str) -> bool + 'a;

#[derive(Debug)]
pub enum InboxFailure {
    Missing,
    Managed,
    Expired,
    Read,
    Mark,
    Stopped,
}

impl InboxFailure {
    fn reply(self, phase: &str, mut receipt: InboxReceipt) -> Reply {
        let (code, message, status) = match self {
            Self::Missing => (
                "not_found",
                "Send a message first to create a reply inbox.",
                5,
            ),
            Self::Managed => (
                "managed_sender",
                "Use message.received to read messages for a managed process.",
                1,
            ),
            Self::Expired => (
                "expired",
                "The reply inbox expired. Send a new message to open an inbox.",
                8,
            ),
            Self::Read => ("read_failed", "Cannot read the reply inbox.", 1),
            Self::Mark => (
                "mark_failed",
                "Cannot save the read position. The next monitor may repeat messages.",
                1,
            ),
            Self::Stopped => (
                "interrupted",
                "The inbox reader stopped before accepting a message.",
                1,
            ),
        };
        let mut reply = Reply::fail(code, message, phase);
        receipt.cli_status = status;
        receipt.stderr = message.into();
        reply.body["error"]["cli_status"] = json!(status);
        reply.body["data"] = json!(receipt);
        reply
    }
}

impl Host {
    pub fn read_inbox(&mut self) -> Result<InboxReceipt, Reply> {
        self.refresh_mask()?;
        let result = Runner::new(&self.config, Some(&self.masker)).inbox(false);
        self.output_guard().check()?;
        result
    }
}

impl Runner<'_> {
    pub(crate) fn inbox(&self, monitor: bool) -> Result<InboxReceipt, Reply> {
        let (verb, phase) = if monitor {
            ("monitor", "message.monitor")
        } else {
            ("inbox", "inbox.read")
        };
        self.config
            .check(&[verb.into()])
            .map_err(|e| Reply::fail("denied", &e.to_string(), phase))?;
        let source = self.local_processes("").ok_or_else(|| {
            Reply::fail(
                "unsupported",
                "The local inbox reader is unavailable.",
                phase,
            )
        })?;
        let mut receipt = InboxReceipt::default();
        if !matches!(self.config.session_id.as_str(), "" | "default") {
            return Err(InboxFailure::Managed.reply(phase, receipt));
        }
        let stream = if monitor {
            let op = self.operation.ok_or_else(|| {
                Reply::fail(
                    "operation_required",
                    "Start message.monitor as an operation.",
                    phase,
                )
            })?;
            let wake = Notification::new().map_err(|_| {
                Reply::fail(
                    "unavailable",
                    "Cannot create a monitor notification.",
                    phase,
                )
            })?;
            let sender = wake.sender();
            op.on_cancel(move || sender.wake());
            Some((op, wake))
        } else {
            None
        };
        let mask = |s: &str| self.masker.map_or_else(|| s.to_owned(), |m| m.mask_str(s));
        let mut rejected = None;
        let result = source.read_inbox(
            &self.config.store_dir,
            stream.as_ref().map(|(_, wake)| wake.as_fd()),
            &mut |name, row, rendered| {
                if row.is_none() {
                    receipt.inbox = mask(name);
                    if !monitor {
                        return self.operation.is_none_or(|op| op.admit_effect(phase));
                    }
                }
                let message = row.map(|mut msg| {
                    msg.from = mask(&msg.from);
                    msg.text = mask(&msg.text);
                    msg
                });
                let line = mask(rendered);
                if let Some((op, _)) = &stream {
                    let event = if let Some(msg) = &message {
                        json!({"stream":"stdout","text":line,"inbox":receipt.inbox,"message":msg})
                    } else {
                        json!({"phase":"monitoring","inbox":receipt.inbox})
                    };
                    match op.publish(event) {
                        Ok(true) => {}
                        Ok(false) => {
                            rejected = Some(Reply::fail(
                                "output_limit",
                                "Start another monitor to continue from the unread message.",
                                phase,
                            ));
                            return false;
                        }
                        Err(e) => {
                            rejected = Some(e);
                            return false;
                        }
                    }
                } else if let Some(msg) = message {
                    if receipt.stdout.len() + line.len() > 8 * 1024 * 1024 {
                        rejected = Some(Reply::fail(
                            "output_limit",
                            "Use message.monitor to follow unread messages.",
                            phase,
                        ));
                        return false;
                    }
                    receipt.stdout.push_str(&line);
                    receipt.messages.push(msg);
                }
                if !rendered.is_empty() {
                    receipt.count += 1;
                }
                true
            },
        );
        match result {
            Ok(()) => Ok(receipt),
            Err(InboxFailure::Stopped) if self.operation.is_some_and(|op| op.cancelled()) => {
                Err(Reply::new("cancelled", json!(receipt)))
            }
            Err(e) => Err(rejected.unwrap_or_else(|| e.reply(phase, receipt))),
        }
    }
}
