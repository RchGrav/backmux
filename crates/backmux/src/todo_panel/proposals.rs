//! Persistent proposal-awaiting-review tracking and one-time notifications.
use serde_json::Value;
use std::collections::HashMap;

/// Tracks proposals awaiting human review per project scope so the bottom bar
/// stays accurate and each new or revised proposal triggers one notice.
#[derive(Clone, Debug, Default)]
pub(super) struct ProposalNotifier {
    seen_revisions: HashMap<(String, i64), i64>,
    counts: HashMap<String, usize>,
    pending_notice: Option<String>,
    active_scope: String,
}

impl ProposalNotifier {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reconcile the current project's issues snapshot against previously
    /// notified `(project_scope, issue_id) -> revision` entries.
    pub fn sync(&mut self, project_scope: &str, issues: &[Value]) {
        self.active_scope = project_scope.to_string();
        let mut proposed: Vec<(i64, i64, String)> = Vec::new();
        for item in issues {
            if item["state"].as_str() != Some("proposed") {
                continue;
            }
            let Some(id) = item["id"].as_i64().filter(|&v| v > 0) else {
                continue;
            };
            let rev = item["revision"].as_i64().unwrap_or(0);
            let title = item["title"].as_str().unwrap_or("").trim().to_string();
            proposed.push((id, rev, title));
        }

        let count = proposed.len();
        self.counts.insert(self.active_scope.clone(), count);
        if count == 0 {
            self.pending_notice = None;
            return;
        }

        let mut newly_ready: Vec<(i64, i64, String)> = Vec::new();
        for (id, rev, title) in proposed {
            let key = (self.active_scope.clone(), id);
            match self.seen_revisions.get(&key).copied() {
                Some(prev) if prev >= rev => {}
                _ => {
                    self.seen_revisions.insert(key, rev);
                    newly_ready.push((id, rev, title));
                }
            }
        }

        if newly_ready.is_empty() {
            return;
        }

        let notice = if newly_ready.len() == 1 {
            let (id, rev, title) = &newly_ready[0];
            if title.is_empty() {
                format!("Proposal ready for review: BM-{id} (rev {rev}) — open Proposals")
            } else {
                let short: String = title.chars().take(48).collect();
                let ell = if title.chars().count() > 48 { "…" } else { "" };
                format!("Proposal ready: BM-{id} (rev {rev}) {short}{ell}")
            }
        } else {
            format!(
                "{} proposals ready for review ({count} awaiting decision)",
                newly_ready.len()
            )
        };
        self.pending_notice = Some(notice);
    }

    pub fn count(&self) -> usize {
        self.counts.get(&self.active_scope).copied().unwrap_or(0)
    }

    pub fn take_notice(&mut self) -> Option<String> {
        self.pending_notice.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn notifies_once_per_revision_and_clears_when_reviewed() {
        let mut n = ProposalNotifier::new();
        let p1 = vec![json!({"id": 12, "revision": 1, "state": "proposed", "title": "Fix PTY split"})];
        n.sync("proj-a", &p1);
        assert_eq!(n.count(), 1);
        let msg = n.take_notice().expect("first proposal notifies");
        assert!(msg.contains("BM-12") && msg.contains("rev 1"), "{msg}");
        assert!(n.take_notice().is_none());

        // Repeat refresh / reconnect must not duplicate notice for same revision.
        n.sync("proj-a", &p1);
        assert_eq!(n.count(), 1);
        assert!(n.take_notice().is_none());

        // New revision triggers a fresh one-time notification.
        let p1_v2 = vec![json!({"id": 12, "revision": 2, "state": "proposed", "title": "Fix PTY split"})];
        n.sync("proj-a", &p1_v2);
        assert_eq!(n.count(), 1);
        let msg2 = n.take_notice().expect("revised proposal notifies");
        assert!(msg2.contains("rev 2"), "{msg2}");

        // Older / stale revision snapshot must not re-notify or regress seen map.
        n.sync("proj-a", &p1);
        assert!(n.take_notice().is_none());

        // Approving / clearing proposals drops count and clears any queued notice.
        n.sync("proj-a", &p1_v2);
        assert!(n.take_notice().is_none());
        let p1_v3 = vec![json!({"id": 12, "revision": 3, "state": "proposed"})];
        n.sync("proj-a", &p1_v3);
        n.sync("proj-a", &[json!({"id": 12, "revision": 3, "state": "approved"})]);
        assert_eq!(n.count(), 0);
        assert!(n.take_notice().is_none());
    }

    #[test]
    fn isolates_counts_and_seen_revisions_per_project() {
        let mut n = ProposalNotifier::new();
        let a = vec![json!({"id": 7, "revision": 1, "state": "proposed", "title": "Alpha"})];
        let b = vec![
            json!({"id": 7, "revision": 1, "state": "proposed", "title": "Beta"}),
            json!({"id": 8, "revision": 1, "state": "proposed", "title": "Gamma"}),
        ];

        n.sync("scope-alpha", &a);
        assert_eq!(n.count(), 1);
        assert!(n.take_notice().unwrap().contains("Alpha"));

        n.sync("scope-beta", &b);
        assert_eq!(n.count(), 2);
        assert!(n.take_notice().unwrap().contains("2 proposals ready"));

        // Switching back to alpha keeps its count and does not re-notify BM-7 rev 1.
        n.sync("scope-alpha", &a);
        assert_eq!(n.count(), 1);
        assert!(n.take_notice().is_none());
    }
}
