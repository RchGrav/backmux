//! Withdraw one pending queued delivery from a local ACP broker queue by ID.
use super::Runner;
use crate::{
    acp::{
        msgs_log::load_msgs_index,
        queue::{now_ms, withdraw_queued_msg, WithdrawOutcome},
    },
    api::{Host, ProcessRef, Reply, StoreRef},
};
use serde::Serialize;
use serde_json::json;

const ACTION: &str = "message.withdraw";

#[derive(Debug, Clone, Serialize)]
pub struct WithdrawReceipt {
    pub process: ProcessRef,
    pub store: StoreRef,
    pub id: String,
    pub withdrawn: bool,
    pub previous_state: String,
    pub remaining_queued: usize,
}

impl Host {
    pub fn withdraw_message(&mut self, target: &str, id: &str) -> Result<WithdrawReceipt, Reply> {
        let args = json!({"target": target, "id": id});
        self.config
            .validate(ACTION, &args)
            .map_err(|e| Reply::fail("invalid_argument", &e.to_string(), ACTION))?;
        self.refresh_mask()?;
        Runner::new(&self.config, Some(&self.masker)).withdraw_queued(target, id)
    }
}

impl Runner<'_> {
    pub(in crate::api) fn withdraw_action(&self, target: &str, id: &str) -> Result<Reply, Reply> {
        let receipt = self.withdraw_queued(target, id)?;
        Ok(Reply::ok(json!(receipt)))
    }

    fn withdraw_queued(&self, target: &str, id: &str) -> Result<WithdrawReceipt, Reply> {
        let source = self.local_processes(target).ok_or_else(|| {
            Reply::fail(
                "unsupported",
                "Queue withdrawal requires a local process store.",
                ACTION,
            )
        })?;
        let observed = self.process(target, "msg")?.observed;
        self.config
            .check(&["msg".into(), observed.id.id().into(), "--received".into()])
            .map_err(|_| {
                Reply::fail(
                    "access_denied",
                    "This session cannot manage queued messages for that process.",
                    ACTION,
                )
            })?;
        let dir = self.process_directory(source, &observed.store)?;
        let (outcome, remaining) = withdraw_queued_msg(&dir, observed.id.id(), id).map_err(|e| {
            Reply::fail("queue_error", &e.to_string(), ACTION)
        })?;
        match outcome {
            WithdrawOutcome::Withdrawn(_) => Ok(WithdrawReceipt {
                process: observed.id,
                store: observed.store,
                id: id.to_owned(),
                withdrawn: true,
                previous_state: "queued".into(),
                remaining_queued: remaining,
            }),
            WithdrawOutcome::AlreadySending(_) => {
                let mut err = Reply::fail(
                    "already_sending",
                    "The queued message is already being delivered and cannot be withdrawn.",
                    ACTION,
                );
                err.body["data"] = json!({
                    "process": observed.id,
                    "store": observed.store,
                    "id": id,
                    "withdrawn": false,
                    "state": "sending",
                    "remaining_queued": remaining,
                });
                Err(err)
            }
            WithdrawOutcome::NotQueued => {
                let idx = load_msgs_index(&dir, observed.id.id(), now_ms() / 1000);
                let (code, msg) = if idx.delivered_ids.contains(id) {
                    (
                        "already_delivered",
                        "The message was already recorded in message history and is no longer queued.",
                    )
                } else {
                    ("not_queued", "No pending queued message matches that delivery ID.")
                };
                let mut err = Reply::fail(code, msg, ACTION);
                err.body["data"] = json!({
                    "process": observed.id,
                    "store": observed.store,
                    "id": id,
                    "withdrawn": false,
                    "remaining_queued": remaining,
                });
                Err(err)
            }
        }
    }
}
