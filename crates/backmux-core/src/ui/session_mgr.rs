//! Session discovery and turn previewing for `backmux interface` (`-c`, `-r`,
//! `/resume`, `/continue`). Naming, sanitization, terminal titles, and atomic
//! sole-client shutdown live in `session_name.rs`.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use super::agent_cmd::backmux_output;
pub use super::session_name::{
    is_valid_record_alias, load_session_name, rename_session, request_shutdown_if_sole,
    sanitize_session_name, sanitize_terminal_title, save_session_name, write_terminal_title,
    SoleShutdown,
};
pub use crate::acp::records::{
    find_session_target, list_folder_sessions, parse_rfc3339_ms, FolderSession,
};
use crate::acp::{
    event_log::{latest_segment, segment_path},
    probe::CancelPipe,
    records::compact_one_line,
    sock::broker_event_log_path,
};
use std::sync::{
    mpsc::{self, Receiver, TryRecvError},
    Arc,
};

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Formats `ts_ms` relative to `now` for `/resume` rows.
pub fn format_relative_time(ts_ms: u64, now: u64) -> String {
    if ts_ms == 0 || now <= ts_ms {
        return "just now".to_string();
    }
    let secs = (now - ts_ms) / 1000;
    if secs < 60 {
        "just now".to_string()
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else if secs < 86_400 {
        format!("{}h ago", secs / 3600)
    } else {
        format!("{}d ago", secs / 86_400)
    }
}

/// Loads a compact preview of recent turns from `broker_id`'s latest event log.
pub fn load_session_preview(store: &Path, broker_id: &str, max_lines: usize) -> Vec<String> {
    match CancelPipe::new() {
        Ok(cancel) => preview(store, broker_id, max_lines, &cancel),
        Err(_) => vec!["Cannot start the preview.".into()],
    }
}

fn preview(store: &Path, broker_id: &str, max_lines: usize, cancel: &CancelPipe) -> Vec<String> {
    let Ok(base) = broker_event_log_path(store, broker_id) else {
        return vec!["Invalid broker ID.".into()];
    };
    let empty = || vec!["(No recorded turns yet)".to_owned()];
    let seg = match latest_segment(&base) {
        Ok(Some(n)) => n,
        Ok(None) => return empty(),
        Err(_) => return vec!["Cannot list the broker logs.".into()],
    };
    let Ok(turns) = crate::history::preview(&segment_path(&base, seg), cancel, max_lines) else {
        return vec!["Cannot read the broker log.".into()];
    };
    if turns.is_empty() {
        return empty();
    }
    turns
        .into_iter()
        .map(|turn| {
            let marker = if turn.role == "user" { "> " } else { "  " };
            format!("{marker}{}", compact_one_line(&turn.text, 96))
        })
        .collect()
}

pub(super) struct Preview {
    rx: Receiver<Vec<String>>,
    cancel: Arc<CancelPipe>,
}

impl Preview {
    pub(super) fn start(
        store: &Path,
        id: &str,
        wake: super::wakeup::WakeSender,
    ) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let cancel = CancelPipe::new()?;
        let flag = cancel.clone();
        let store = store.to_path_buf();
        let id = id.to_owned();
        std::thread::Builder::new()
            .name("session-preview".into())
            .spawn(move || {
                let lines = preview(&store, &id, 6, &flag);
                if tx.send(lines).is_ok() {
                    wake.wake();
                }
            })?;
        Ok(Self { rx, cancel })
    }

    pub(super) fn take(&self) -> Option<Vec<String>> {
        match self.rx.try_recv() {
            Ok(lines) => Some(lines),
            Err(TryRecvError::Empty) => None,
            Err(_) => Some(vec!["Could not load the preview.".into()]),
        }
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Restarts an ended ACP broker record so its event log and agent session resume.
pub fn restart_ended_broker(broker_id: &str, cwd: &Path) -> Result<(), String> {
    backmux_output(&["start", broker_id], cwd).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::event_log::{EventDir, EventLog};
    use crate::vault::mask::SecretMasker;
    use serde_json::json;

    #[test]
    fn preview_skips_echoes_and_child_output_and_applies_message_revisions() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path();
        let id = "aa0123456789";
        let base = broker_event_log_path(store, id).unwrap();
        let mask = SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>()).unwrap();
        let mut log = EventLog::open_latest_segment(&base, Arc::new(mask)).unwrap();
        let marker = json!({"type":"session_started","sessionId":"root"});
        log.append(EventDir::Broker, marker.clone()).unwrap();
        log.append(
            EventDir::C2a,
            json!({"method":"session/prompt","params":{"sessionId":"root",
            "prompt":[{"type":"text","text":"write"}]}}),
        )
        .unwrap();
        for (sid, kind, msg, text) in [
            ("root", "user_message", "1", "write"),
            ("root", "agent_message_chunk", "1", "draft"),
            ("child", "agent_message", "1", "other"),
            ("root", "agent_message", "2", "last"),
            ("root", "agent_message", "1", "final"),
            ("root", "agent_message_chunk", "1", "!"),
            ("child", "agent_message_chunk", "1", "hidden"),
        ] {
            log.append(
                EventDir::A2c,
                json!({"method":"session/update",
                "params":{"sessionId":sid,"update":{"sessionUpdate":kind,
                "messageId":msg,"content":{"type":"text","text":text}}}}),
            )
            .unwrap();
        }
        assert_eq!(
            load_session_preview(store, id, 6),
            ["> write", "  final!", "  last"]
        );
        assert_eq!(load_session_preview(store, id, 2), ["  final!", "  last"]);
        assert_eq!(load_session_preview(store, id, 1), ["  last"]);
        log.start_next_segment().unwrap();
        log.append(EventDir::Broker, marker).unwrap();
        assert_eq!(
            load_session_preview(store, id, 6),
            ["(No recorded turns yet)"]
        );
    }
}
