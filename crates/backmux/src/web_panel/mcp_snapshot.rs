//! Offload status queries (including tunnel health HTTP) from the compositor.
use super::WebPanel;
use serde_json::Value;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use tokio::sync::oneshot;

struct Job {
    ready: UnixStream,
    result: oneshot::Receiver<Value>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Default)]
pub(super) struct Snapshot {
    job: Option<Job>,
    dirty: bool,
}

impl Snapshot {
    pub(super) fn fd(&self) -> Option<RawFd> {
        self.job.as_ref().map(|job| job.ready.as_raw_fd())
    }
}

impl WebPanel {
    pub(super) fn request_mcp_snapshot(&mut self) {
        if self.mcp_snapshot.job.is_some() {
            self.mcp_snapshot.dirty = true;
            return;
        }
        let Ok((ready, done)) = UnixStream::pair() else {
            self.notice = Some("Cannot watch MCP status updates".into());
            return;
        };
        // One pending snapshot, coalescing subsequent refresh requests.
        let (tx, result) = oneshot::channel();
        let store = self.store_dir.clone();
        let project = self.project_root.clone();
        let task = crate::http_client::runtime().spawn_blocking(move || {
            if !tx.is_closed() {
                let snapshot = crate::web::manage::read_status_snapshot(&store, project.as_deref());
                let _ = tx.send(snapshot);
            }
            drop(done);
        });
        self.mcp_snapshot.job = Some(Job { ready, result, task });
    }

    pub(super) fn finish_mcp_snapshot(&mut self) -> bool {
        let Some(job) = self.mcp_snapshot.job.as_mut() else { return false };
        let snapshot = match job.result.try_recv() {
            Ok(value) => Some(value),
            Err(oneshot::error::TryRecvError::Empty) => return false,
            Err(_) => None,
        };
        self.mcp_snapshot.job = None;
        if std::mem::take(&mut self.mcp_snapshot.dirty) {
            self.request_mcp_snapshot();
        } else if let Some(snapshot) = snapshot {
            self.todo_summary = snapshot["todo"].clone();
            self.mcp_summary = snapshot["todo_mcp"].clone();
            self.tunnel_summary = snapshot["mcp_tunnel"].clone();
        } else {
            self.notice = Some("MCP status update interrupted; press r to retry".into());
        }
        self.open
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web_panel::{Page, WebAction};
    use serde_json::json;

    #[test]
    fn pending_snapshot_keeps_keyboard_responsive_and_applies_on_completion() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = WebPanel::new(dir.path().into(), None);
        panel.open = true;
        let (ready, done) = UnixStream::pair().unwrap();
        let (tx, result) = oneshot::channel();
        let task = crate::http_client::runtime().spawn(async {});
        panel.mcp_snapshot.job = Some(Job { ready, result, task });
        assert_eq!(panel.watch_fd(), panel.mcp_snapshot.fd().unwrap());
        assert_eq!(panel.handle_key(b"5"), WebAction::Redraw);
        assert_eq!(panel.page, Page::Mcp);
        assert!(!panel.on_ready(), "an unfinished snapshot must not block for its result");
        tx.send(json!({"todo_mcp":{"project":"/example"},
            "mcp_tunnel":{"running":{"active":true},"connected":{"active":false}}})).unwrap();
        drop(done);
        assert!(panel.on_ready());
        assert!(panel.mcp_snapshot.job.is_none());
        assert_eq!(panel.mcp_summary["project"], "/example");
        assert_eq!(panel.tunnel_summary["running"]["active"], true);
    }
}
