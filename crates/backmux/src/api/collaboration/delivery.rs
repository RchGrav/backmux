//! Local senders are resolved by the native host, never supplied by a tool.
use crate::{
    api::{
        native::Runner, terminal::Limit, Host, ProcessObservation, ProcessRef, ProcessSource,
        ProcessState, Reply, StoreRef,
    },
    events::Notification,
    util::sys::is_valid_msg_id,
};
use serde::Serialize;
use serde_json::json;
use std::{os::fd::AsFd, path::Path};

const ACTION: &str = "message.send";

pub struct MessageRoute {
    pub from_id: Option<String>,
    pub label: Option<String>,
    pub console_from: Option<String>,
    pub console_operator: bool,
    pub inbox: Option<String>,
    pub operator: bool,
    pub reply: bool,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DeliveryStatus {
    Sent,
    Queued,
    Inbox,
}

#[derive(Debug, Serialize)]
pub struct MessageReceipt {
    pub status: DeliveryStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_inbox: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub process: Option<ProcessRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub store: Option<StoreRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

fn failure(code: &str, message: &str) -> Reply {
    let mut reply = Reply::fail(code, message, ACTION);
    let status = match code {
        "not_found" => 5,
        "ambiguous" => 6,
        "ended" => 8,
        "no_console" => 10,
        "cancelled" | "delivery_unknown" | "invalid_argument" | "unsupported" => return reply,
        _ => 1,
    };
    reply.body["error"]["cli_status"] = json!(status);
    reply
}

impl Host {
    #[cfg(feature = "http")]
    pub(crate) fn receive_peer_message(
        &mut self,
        target: &str,
        text: &str,
        from: &str,
    ) -> Result<MessageReceipt, Reply> {
        self.config
            .validate(ACTION, &json!({"target":target,"text":text}))
            .map_err(|e| failure("invalid_argument", &e.to_string()))?;
        self.refresh_mask()?;
        let runner = Runner::new(&self.config, Some(&self.masker));
        let source = runner
            .local_processes(target)
            .ok_or_else(|| failure("unsupported", "Peer messages require a local destination."))?;
        let inbox = source
            .message_destination(&self.config.store_dir, target)
            .map_err(|_| failure("no_inbox", "Cannot resolve a live destination inbox."))?;
        // Keep the local SSH link / TUI chat reply target stable even if the
        // linked process changes its display name before the inbox is read,
        // while returning the canonical peer-mesh `from` in `reply_inbox`.
        let links = crate::chat_addresses::ChatAddresses::load(&self.config.store_dir);
        let linked_from = links.resolve(from).map_or(from, |(key, _)| key);
        let route = MessageRoute {
            from_id: None,
            label: Some(linked_from.to_owned()),
            console_from: Some(linked_from.to_owned()),
            console_operator: true,
            inbox,
            operator: true,
            reply: true,
        };
        let mut receipt = runner.deliver(source, target, text, route)?;
        receipt.reply_inbox = Some(self.masker.mask_str(from));
        self.output_guard().check()?;
        Ok(receipt)
    }

    pub fn send_message(&mut self, target: &str, text: &str) -> Result<MessageReceipt, Reply> {
        self.config
            .validate(ACTION, &json!({"target":target,"text":text}))
            .map_err(|e| failure("invalid_argument", &e.to_string()))?;
        self.refresh_mask()?;
        let receipt =
            Runner::new(&self.config, Some(&self.masker)).local_message(target.trim(), text)?;
        self.output_guard().check()?;
        Ok(receipt)
    }
}

impl Runner<'_> {
    fn admit_message(&self) -> Result<(), Reply> {
        if self
            .operation
            .is_some_and(|op| !op.admit_effect("delivering"))
        {
            return Err(failure(
                "cancelled",
                "Delivery was cancelled before submission.",
            ));
        }
        Ok(())
    }

    fn delivery_failure(&self, code: &str, message: &str) -> Reply {
        let masked = self.masker.map(|m| m.mask_str(message));
        failure(code, masked.as_deref().unwrap_or(message))
    }

    pub(super) fn local_message(&self, target: &str, text: &str) -> Result<MessageReceipt, Reply> {
        let source = self
            .local_processes(target)
            .ok_or_else(|| failure("unsupported", "Use a local message target."))?;
        let dir = &self.config.store_dir;
        let session = self.config.session_id.as_str();
        let claim = (!matches!(session, "" | "default")).then_some(session);
        let route =
            source
                .message_route(dir, claim, target)
                .map_err(|e| match e.raw_os_error() {
                    Some(libc::ENOENT) => failure("no_inbox", "The user has no active chat inbox."),
                    Some(libc::EACCES) => failure(
                        "invalid_sender",
                        "Cannot verify the sending process for this session.",
                    ),
                    _ => failure("sender_unavailable", "Cannot resolve the message sender."),
                })?;
        self.deliver(source, target, text, route)
    }

    fn deliver(
        &self,
        source: &dyn ProcessSource,
        target: &str,
        text: &str,
        route: MessageRoute,
    ) -> Result<MessageReceipt, Reply> {
        let dir = &self.config.store_dir;
        let mut receipt = MessageReceipt {
            status: DeliveryStatus::Sent,
            reply_inbox: route
                .console_from
                .as_ref()
                .filter(|_| route.console_operator)
                .map(|s| self.masker.map_or_else(|| s.clone(), |m| m.mask_str(s))),
            process: None,
            store: None,
            id: None,
            position: None,
            reason: None,
            note: None,
        };
        if let Some(name) = route.inbox {
            self.admit_message()?;
            source
                .message_inbox(
                    dir,
                    &name,
                    route.label.as_deref().unwrap_or("outside backmux"),
                    text,
                )
                .map_err(|e| match e.raw_os_error() {
                    Some(libc::EMSGSIZE) => failure(
                        "message_too_large",
                        "An inbox message can contain at most 65,536 bytes.",
                    ),
                    Some(libc::ENOENT) => {
                        failure("no_inbox", "The destination inbox is no longer active.")
                    }
                    _ => failure("inbox_write", "Cannot write the message to the inbox."),
                })?;
            receipt.status = DeliveryStatus::Inbox;
            return Ok(receipt);
        }
        let record = self.process(target, "msg").map_err(|r| {
            let error = &r.body["error"];
            failure(
                error["code"].as_str().unwrap_or("resolve"),
                error["message"]
                    .as_str()
                    .unwrap_or("Cannot resolve the message target."),
            )
        })?;
        let observed = record.observed;
        let store = self.process_directory(source, &observed.store)?;
        receipt.process = Some(observed.id.clone());
        receipt.store = Some(observed.store.clone());
        if record.acp {
            return Err(failure(
                "unsupported",
                "Legacy ACP brokers were removed in BM-61. Message the native terminal process directly.",
            ));
        }
        self.send_to_console(source, &store, &observed, route, text, receipt)
    }

    fn send_to_console(
        &self,
        source: &dyn ProcessSource,
        store: &Path,
        observed: &ProcessObservation,
        route: MessageRoute,
        text: &str,
        mut receipt: MessageReceipt,
    ) -> Result<MessageReceipt, Reply> {
        if !observed.console {
            return Err(failure(
                "no_console",
                "This process has no terminal or agent broker.",
            ));
        }
        if matches!(
            observed.state,
            ProcessState::Exited | ProcessState::Failed | ProcessState::Lost
        ) {
            return Err(failure("ended", "The destination process has ended."));
        }
        let endpoint = source.terminal(store, observed).map_err(|_| {
            failure(
                "run_changed",
                "The destination console is no longer available.",
            )
        })?;
        let wire = source
            .message_wire(&route, false, text)
            .map_err(|_| failure("message_encode", "Cannot encode the console message."))?;
        let wake = Notification::new()
            .map_err(|_| failure("unavailable", "Cannot create a delivery notification."))?;
        self.admit_message()?;
        if let Some(op) = self.operation {
            let signal = wake.sender();
            op.on_cancel(move || signal.wake());
        }
        let limit = Limit {
            duration: self.timeout,
            cancel: wake.as_fd(),
        };
        let response = endpoint.exchange(&wire, limit).map_err(|err| {
            if err.submitted {
                return unknown(&observed.id);
            }
            match err.error.raw_os_error() {
                Some(libc::ECANCELED) => {
                    failure("cancelled", "Delivery was cancelled before submission.")
                }
                Some(libc::ETIMEDOUT) => {
                    failure("timeout", "The message timed out before submission.")
                }
                Some(libc::ESTALE) => {
                    failure("run_changed", "The console changed before delivery.")
                }
                Some(libc::EMSGSIZE) => failure(
                    "message_too_large",
                    "The encoded message exceeds the console limit.",
                ),
                _ => failure(
                    "console_unavailable",
                    "Cannot reach the destination console.",
                ),
            }
        })?;
        let reply = String::from_utf8_lossy(response.as_ref().as_ref());
        if let Some(detail) = reply.strip_prefix("error ") {
            return Err(self.delivery_failure("console_rejected", detail.trim()));
        }
        let mut fields = reply.split_ascii_whitespace();
        match (fields.next(), fields.next()) {
            (Some("ok"), Some("inbox")) => {
                receipt.status = DeliveryStatus::Inbox;
                receipt.note =
                    Some("delivered to inbox (target pane is not an agent harness)".into());
            }
            (Some("ok"), Some("queued")) => {
                receipt.status = DeliveryStatus::Queued;
                receipt.note = Some("queued until the user finishes typing in the terminal".into());
            }
            (Some("ok"), Some("delivered")) => {}
            _ => return Err(unknown(&observed.id)),
        }
        let id = fields
            .next()
            .and_then(|s| s.strip_prefix("id="))
            .filter(|s| is_valid_msg_id(s))
            .ok_or_else(|| unknown(&observed.id))?;
        receipt.id = Some(id.to_owned());
        Ok(receipt)
    }
}

fn unknown(process: &ProcessRef) -> Reply {
    let mut r = failure(
        "delivery_unknown",
        "The recipient did not confirm delivery. Check the message history before sending again.",
    );
    r.body["data"]["delivery"] = json!({"status":"unknown","process":process});
    r.body["next"] = json!({"action":"message.received","arguments":{"target":process}});
    r
}
