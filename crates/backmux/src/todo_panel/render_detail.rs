//! Ticket detail and operations content for the floating Todo panel.
use super::render::clip;
use super::{
    DetailSubTab, HitTarget, TodoPanel, ViewTab, ROLE_ACCENT, ROLE_ADDED, ROLE_DIM, ROLE_ERR,
    ROLE_HUNK, ROLE_KEY, ROLE_NORMAL, ROLE_OK, ROLE_REMOVED, ROLE_TAB_ON, ROLE_WARN,
};
use unicode_width::UnicodeWidthStr;

impl TodoPanel {
    pub(super) fn build_detail_lines(&self, width: usize) -> Vec<(String, u8, Option<HitTarget>)> {
        let mut out = Vec::new();
        if self.tab == ViewTab::Ops {
            let active = self.status["supervisor"]["active"] == true;
            out.push(("Supervisor & Operations".into(), ROLE_ACCENT, None));
            out.push((
                format!("State: {}", if active { "running" } else { "inactive" }),
                if active { ROLE_OK } else { ROLE_DIM },
                None,
            ));
            out.push((
                format!("Integration branch: {}", self.integration_branch),
                ROLE_NORMAL,
                None,
            ));
            if let Some(err) = self.status["supervisor"]["workflow_error"].as_str() {
                out.push((format!("Workflow error: {err}"), ROLE_ERR, None));
            }
            out.push((
                "Note: concurrency limits do not cap attempts or spend.".into(),
                ROLE_WARN,
                None,
            ));
            out.push((
                "[Start supervisor]".into(),
                ROLE_TAB_ON,
                Some(HitTarget::Action("sup_start")),
            ));
            out.push((
                "[Stop supervisor]".into(),
                ROLE_REMOVED,
                Some(HitTarget::Action("sup_stop")),
            ));
            out.push((
                "[Switch / add project (P)]".into(),
                ROLE_KEY,
                Some(HitTarget::ProjectSwitcher),
            ));
            self.append_ops_leaderboard(&mut out, width);
            return out;
        }
        let Some(id) = self.selected_id else {
            out.push((
                "No item selected. Press n to create a ticket.".into(),
                ROLE_DIM,
                None,
            ));
            return out;
        };
        let show = self.show_cache.get(&id);
        let iss = show.and_then(|s| s.get("issue").or(Some(s)));
        let title = iss.and_then(|i| i["title"].as_str()).unwrap_or("Loading…");
        let state = iss.and_then(|i| i["state"].as_str()).unwrap_or("unknown");
        let rev = iss
            .and_then(|i| i["revision"].as_i64())
            .or_else(|| show.and_then(|s| s["revision"].as_i64()))
            .unwrap_or(0);
        let desc = show
            .and_then(|s| s["description"].as_str().or_else(|| s["note"].as_str()))
            .or_else(|| {
                show.and_then(|s| s["events"].as_array())
                    .into_iter()
                    .flatten()
                    .find(|e| e["action"].as_str() == Some("create"))
                    .and_then(|e| e["note"].as_str())
            });
        let investigation = show
            .and_then(|s| s["latest"]["investigate"].as_str())
            .or_else(|| show.and_then(|s| s["investigation"].as_str()));
        let proposal = show
            .and_then(|s| s["latest"]["propose"].as_str())
            .or_else(|| show.and_then(|s| s["proposal"].as_str()));

        out.push((format!("BM-{id}  {title}"), ROLE_ACCENT, None));
        out.push((
            format!(
                "State: {state}  ·  branch: {}  ·  rev: {rev}",
                self.integration_branch
            ),
            ROLE_DIM,
            None,
        ));
        out.push((
            "Overview  Changes  Activity  Replay  Usage".to_string(),
            ROLE_HUNK,
            Some(HitTarget::DetailTab(self.detail_tab.next())),
        ));
        match self.detail_tab {
            DetailSubTab::Overview => {
                if let Some(d) = desc.filter(|s| !s.is_empty()) {
                    out.push(("Problem & evidence:".into(), ROLE_ACCENT, None));
                    for line in wrap_text(d, width) {
                        out.push((line, ROLE_NORMAL, None));
                    }
                }
                if let Some(inv) = investigation.filter(|s| !s.is_empty()) {
                    out.push(("Investigation:".into(), ROLE_ACCENT, None));
                    for line in wrap_text(inv, width) {
                        out.push((line, ROLE_NORMAL, None));
                    }
                }
                if let Some(prop) = proposal.filter(|s| !s.is_empty()) {
                    out.push((format!("Proposal (rev {rev}):"), ROLE_WARN, None));
                    for line in wrap_text(prop, width) {
                        out.push((line, ROLE_NORMAL, None));
                    }
                }
                if state == "proposed" {
                    out.push((
                        "[a] Approve work".into(),
                        ROLE_ADDED,
                        Some(HitTarget::Action("approve")),
                    ));
                    out.push((
                        "[c] Request changes".into(),
                        ROLE_WARN,
                        Some(HitTarget::Action("revise")),
                    ));
                    out.push((
                        "[i] Ask a question".into(),
                        ROLE_KEY,
                        Some(HitTarget::Action("needs-info")),
                    ));
                    out.push((
                        "[R] Reject".into(),
                        ROLE_REMOVED,
                        Some(HitTarget::Action("reject")),
                    ));
                } else if state == "Agent Review" {
                    out.push((
                        "Awaiting autonomous peer review by a distinct reviewer harness.".into(),
                        ROLE_ACCENT,
                        None,
                    ));
                    out.push((
                        "[a] Approve merge (Merging)".into(),
                        ROLE_ADDED,
                        Some(HitTarget::Action("approve_merge")),
                    ));
                    out.push((
                        "[h] Escalate -> Human Review".into(),
                        ROLE_KEY,
                        Some(HitTarget::Action("human_review")),
                    ));
                    out.push((
                        "[c] Request rework".into(),
                        ROLE_REMOVED,
                        Some(HitTarget::Action("rework")),
                    ));
                } else if state == "Supervisor Review" {
                    out.push((
                        "Awaiting supervisor/orchestrator technical review.".into(),
                        ROLE_ACCENT,
                        None,
                    ));
                    out.push((
                        "[a] Approve merge (Merging)".into(),
                        ROLE_ADDED,
                        Some(HitTarget::Action("approve_merge")),
                    ));
                    out.push((
                        "[h] Escalate -> Human Review".into(),
                        ROLE_KEY,
                        Some(HitTarget::Action("human_review")),
                    ));
                    out.push((
                        "[c] Request rework".into(),
                        ROLE_REMOVED,
                        Some(HitTarget::Action("rework")),
                    ));
                } else if state == "Human Review" {
                    out.push((
                        "[a] Approve merge (Merging)".into(),
                        ROLE_ADDED,
                        Some(HitTarget::Action("approve_merge")),
                    ));
                    out.push((
                        "[c] Request rework".into(),
                        ROLE_REMOVED,
                        Some(HitTarget::Action("rework")),
                    ));
                }
                out.push((
                    "[p] Preview worker prompt".into(),
                    ROLE_KEY,
                    Some(HitTarget::Action("preview")),
                ));
            }
            DetailSubTab::Changes => {
                out.push((
                    "Reported edits & diff status (see web view for full side-by-side git diff):"
                        .into(),
                    ROLE_DIM,
                    None,
                ));
                let runs = self.runs_cache.get(&id).cloned().unwrap_or_default();
                if let Some(ws) = runs.last().and_then(|r| r["workspace"].as_str()) {
                    out.push((format!("Workspace: {ws}"), ROLE_NORMAL, None));
                } else {
                    out.push(("No workspace checkout recorded yet.".into(), ROLE_DIM, None));
                }
            }
            DetailSubTab::Activity => {
                let runs = self.runs_cache.get(&id).cloned().unwrap_or_default();
                for r in runs.iter().rev() {
                    let msg = format!(
                        "Attempt #{} · {} · {}",
                        r["attempt"].as_i64().unwrap_or(1),
                        r["status"].as_str().unwrap_or(""),
                        r["worker_host"].as_str().unwrap_or("local")
                    );
                    out.push((msg, ROLE_HUNK, None));
                    out.push((
                        "  [Replay @ time]".into(),
                        ROLE_KEY,
                        Some(HitTarget::ReplayAt {
                            event_seq: None,
                            run: r["run"].as_i64(),
                            time_ms: r["finished_ms"]
                                .as_i64()
                                .or_else(|| r["started_ms"].as_i64()),
                        }),
                    ));
                    if let Some(fm) = r["final_message"].as_str().or_else(|| r["reason"].as_str()) {
                        for line in wrap_text(fm, width).into_iter().take(4) {
                            out.push((line, ROLE_NORMAL, None));
                        }
                    }
                }
                if let Some(evs) = show.and_then(|s| s["events"].as_array()) {
                    for e in evs.iter().rev().take(12) {
                        let seq = e["seq"].as_i64();
                        let tms = e["time_ms"].as_i64();
                        let line = format!(
                            "#{} {} {}",
                            seq.unwrap_or(0),
                            e["action"].as_str().unwrap_or(""),
                            e["state"].as_str().unwrap_or("")
                        );
                        out.push((
                            format!("{line} [Replay @ time]"),
                            ROLE_DIM,
                            Some(HitTarget::ReplayAt {
                                event_seq: seq,
                                run: None,
                                time_ms: tms,
                            }),
                        ));
                    }
                }
            }
            DetailSubTab::Replay => {
                out.push((
                    "Press / to search recording · [x] Hide similar · [u] Undo".into(),
                    ROLE_KEY,
                    None,
                ));
                out.push((
                    "[Hide similar]".into(),
                    ROLE_WARN,
                    Some(HitTarget::Action("replay_exclude")),
                ));
                out.push((
                    "[Undo exclusion]".into(),
                    ROLE_KEY,
                    Some(HitTarget::Action("replay_undo")),
                ));
                for line in self.replay_text.lines().take(20) {
                    out.push((clip(line, width), ROLE_NORMAL, None));
                }
            }
            DetailSubTab::Usage => {
                self.append_usage_detail(&mut out, id, width);
            }
        }
        out
    }
}

pub(super) fn wrap_text(s: &str, width: usize) -> Vec<String> {
    let w = width.max(8);
    let mut lines = Vec::new();
    for raw in s.lines() {
        if raw.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut cur = String::new();
        let mut cw = 0usize;
        for word in raw.split_whitespace() {
            let ww = word.width();
            if cw > 0 && cw + 1 + ww > w {
                lines.push(std::mem::take(&mut cur));
                cw = 0;
            }
            if cw > 0 {
                cur.push(' ');
                cw += 1;
            }
            cur.push_str(word);
            cw += ww;
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
    }
    lines
}
