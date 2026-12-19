//! A completed prompt must never return to the dispatch queue. Publish its
//! masked outcome in the queue first, then copy it to history under the same
//! lock. A restart can finish either step without sending another prompt.

use super::msgs_log::{append_msgs_history, MsgsIndex};
use super::queue::{FileStamp, MsgState, QueueError, QueueLock, QueuedMsg};
use super::server_state::BrokerState;
use std::collections::HashMap;
use std::path::Path;

pub(super) fn recover(store: &Path, id: &str, index: &mut MsgsIndex) {
    if let Err(err) = persist(store, id, &mut index.delivered_keys, None) {
        eprintln!("backmux: could not recover message history for {id}: {err}");
    }
    index
        .delivered_ids
        .extend(index.delivered_keys.values().cloned());
}

impl BrokerState {
    pub(super) fn save_receipt(&mut self, mut msg: QueuedMsg, masked: String, ok: bool) {
        msg.text = masked;
        msg.payload = None;
        msg.state = if ok {
            MsgState::Acknowledged
        } else {
            MsgState::Failed
        };
        self.delivered_ids.insert(msg.id.clone());
        match persist(
            &self.store_dir,
            &self.broker_id,
            &mut self.delivered_keys,
            Some(&msg),
        ) {
            Ok(stamp) => self.last_queue_stamp = stamp,
            Err(err) => {
                // Keep the live broker from resending even if neither file is writable.
                self.delivered_keys
                    .insert(msg.effective_idempotency_key().to_owned(), msg.id.clone());
                eprintln!("backmux: could not save message {}: {err}", msg.id);
            }
        }
    }
}

fn recorded(index: &HashMap<String, String>, msg: &QueuedMsg) -> bool {
    index.get(msg.effective_idempotency_key()) == Some(&msg.id)
}

fn persist(
    store: &Path,
    id: &str,
    index: &mut HashMap<String, String>,
    receipt: Option<&QueuedMsg>,
) -> Result<Option<FileStamp>, QueueError> {
    let lock = QueueLock::exclusive(store, id)?;
    let mut snap = lock.read_snapshot()?;
    let before = snap.entries.len();
    // A previous broker may have appended history but failed to rewrite the queue.
    if receipt.is_none() {
        snap.entries.retain(|m| !recorded(index, m));
    }
    let mut stamp = None;
    let mut queue_error = None;
    if let Some(msg) = receipt {
        snap.entries.retain(|m| m.id != msg.id);
        snap.receipts.push(msg.clone());
        match lock.write_snapshot(&snap) {
            Ok(s) => stamp = s,
            Err(err) => {
                // History may still be writable when the queue cannot be replaced.
                eprintln!(
                    "backmux: could not save the outcome of {} in the queue: {err}",
                    msg.id
                );
                queue_error = Some(err);
            }
        }
    }
    let mut count = 0;
    for msg in &snap.receipts {
        let key = msg.effective_idempotency_key();
        if !recorded(index, msg) {
            if let Err(err) = append_msgs_history(
                store,
                id,
                &msg.id,
                msg.ts_ms / 1000,
                !msg.operator && msg.from_id.is_some(),
                msg.from.as_deref(),
                &msg.text,
                Some(key),
                msg.state == MsgState::Acknowledged,
            ) {
                eprintln!(
                    "backmux: could not append message {} to history: {err}",
                    msg.id
                );
                break;
            }
            index.insert(key.to_owned(), msg.id.clone());
        }
        count += 1;
    }
    if count < snap.receipts.len() {
        if let Some(err) = queue_error {
            return Err(err);
        }
    }
    if count > 0 || (receipt.is_none() && before != snap.entries.len()) {
        snap.receipts.drain(..count);
        stamp = lock.write_snapshot(&snap)?;
    }
    Ok(stamp)
}
