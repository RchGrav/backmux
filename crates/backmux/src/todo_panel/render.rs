//! Adaptive terminal renderer for the native floating Todo panel.
use super::{
    DetailSubTab, EditorMode, HitTarget, TodoFrame, TodoPanel, TodoSpan, ViewTab, ROLE_ACCENT,
    ROLE_ADDED, ROLE_DIM, ROLE_ERR, ROLE_HUNK, ROLE_KEY, ROLE_NORMAL, ROLE_OK, ROLE_REMOVED,
    ROLE_SELECTED, ROLE_TAB_OFF, ROLE_TAB_ON, ROLE_WARN,
};
use serde_json::Value;
use unicode_width::UnicodeWidthStr;

impl TodoPanel {
    pub fn render(&mut self, body_rows: usize, body_cols: usize) -> TodoFrame {
        self.last_rows = body_rows.max(1);
        self.last_cols = body_cols.max(1);
        let summary = self.bar_summary();
        let title = format!("Todo · {} [P]", self.project_name);
        let title_right = format!(
            "{} working · {} reviews",
            summary.active_count, summary.attention_count
        );

        let mut spans = Vec::new();
        let mut cursor = (0i16, 0i16, false);

        if self.compact {
            self.render_compact(&mut spans, body_rows, body_cols);
        } else if self.show_help {
            self.render_help(&mut spans, body_rows);
        } else if let Some(prompt) = self.preview_text.clone() {
            push_span(&mut spans, 0, "Prompt preview (Esc/Enter to close)", ROLE_ACCENT, None);
            for (i, line) in prompt.lines().take(body_rows.saturating_sub(2)).enumerate() {
                push_span(&mut spans, (i + 1) as u16, clip(line, body_cols), ROLE_NORMAL, None);
            }
        } else if !matches!(self.editor, EditorMode::None) {
            cursor = self.render_editor(&mut spans, body_rows, body_cols);
        } else {
            self.render_tabs(&mut spans, body_cols, &summary);
            if body_rows > 2 {
                let wide = body_cols >= 74;
                if wide {
                    let list_w = (body_cols / 3).clamp(24, 34);
                    let detail_x = list_w + 1;
                    let detail_w = body_cols.saturating_sub(detail_x);
                    let content_rows = body_rows.saturating_sub(2);
                    let items = self.current_list();
                    let detail_lines = self.build_detail_lines(detail_w);
                    for r in 0..content_rows {
                        let y = (r + 1) as u16;
                        if r < items.len().saturating_sub(self.list_scroll) {
                            let idx = self.list_scroll + r;
                            let item = &items[idx];
                            let id = item["id"].as_i64().unwrap_or(0);
                            let selected = Some(id) == self.selected_id || idx == self.list_sel;
                            let marker = if selected { "› " } else { "  " };
                            let label = if id > 0 {
                                format!("{marker}BM-{id} {}", item["title"].as_str().unwrap_or(""))
                            } else {
                                format!("{marker}{}", item["title"].as_str().unwrap_or(""))
                            };
                            let text = pad_clip(&label, list_w);
                            push_span(
                                &mut spans,
                                y,
                                text,
                                if selected { ROLE_SELECTED } else { ROLE_NORMAL },
                                (id > 0).then_some(HitTarget::Issue(id)),
                            );
                        } else {
                            push_span(&mut spans, y, " ".repeat(list_w), ROLE_NORMAL, None);
                        }
                        push_span(&mut spans, y, "│", ROLE_DIM, None);
                        if let Some((text, role, hit)) = detail_lines.get(self.detail_scroll + r) {
                            push_span(&mut spans, y, clip(text, detail_w), *role, hit.clone());
                        }
                    }
                } else if self.narrow_detail {
                    push_span(&mut spans, 1, "← Back ", ROLE_KEY, Some(HitTarget::Back));
                    let lines = self.build_detail_lines(body_cols);
                    let content_rows = body_rows.saturating_sub(3);
                    for r in 0..content_rows {
                        if let Some((text, role, hit)) = lines.get(self.detail_scroll + r) {
                            push_span(&mut spans, (r + 2) as u16, clip(text, body_cols), *role, hit.clone());
                        }
                    }
                } else {
                    let items = self.current_list();
                    let content_rows = body_rows.saturating_sub(2);
                    for r in 0..content_rows {
                        if let Some(item) = items.get(self.list_scroll + r) {
                            let id = item["id"].as_i64().unwrap_or(0);
                            let selected = Some(id) == self.selected_id || self.list_scroll + r == self.list_sel;
                            let marker = if selected { "› " } else { "  " };
                            let label = if id > 0 {
                                format!("{marker}BM-{id}  {}  {}", item["state"].as_str().unwrap_or(""), item["title"].as_str().unwrap_or(""))
                            } else {
                                format!("{marker}{}", item["title"].as_str().unwrap_or(""))
                            };
                            push_span(
                                &mut spans,
                                (r + 1) as u16,
                                pad_clip(&label, body_cols),
                                if selected { ROLE_SELECTED } else { ROLE_NORMAL },
                                (id > 0).then_some(HitTarget::Issue(id)),
                            );
                        }
                    }
                }
            }
            if body_rows >= 2 {
                self.render_footer(&mut spans, (body_rows - 1) as u16, body_cols);
            }
        }

        self.last_hits = spans.clone();
        TodoFrame {
            title,
            title_right,
            spans,
            cursor_row: cursor.0,
            cursor_col: cursor.1,
            cursor_visible: cursor.2,
        }
    }

    fn render_compact(&self, spans: &mut Vec<TodoSpan>, body_rows: usize, body_cols: usize) {
        let running = self.status["running"].as_array();
        if let Some(first) = running.and_then(|a| a.first()) {
            let line = format!(
                "● {} · {} · attempt #{}",
                first["issue_identifier"].as_str().unwrap_or("BM-?"),
                first["worker_host"].as_str().unwrap_or("local"),
                first["attempt"].as_i64().unwrap_or(1)
            );
            push_span(spans, 0, clip(&line, body_cols), ROLE_OK, None);
        } else {
            push_span(spans, 0, clip("○ No active workers · compact pin", body_cols), ROLE_DIM, None);
        }
        if body_rows > 1 {
            let rev = self.review_items().len();
            let line = format!("Reviews: {rev}   [Ctrl-P Restore]");
            push_span(spans, 1, clip(&line, body_cols), ROLE_WARN, Some(HitTarget::Action("compact")));
        }
    }

    fn render_tabs(&self, spans: &mut Vec<TodoSpan>, body_cols: usize, summary: &super::TodoBarSummary) {
        let proj_badge = if body_cols >= 74 {
            format!("[Project: {} ▾]", clip(&self.project_name, 14))
        } else {
            format!("[{} ▾]", clip(&self.project_name, 10))
        };
        let mut used = 0usize;
        if proj_badge.width() + 1 <= body_cols {
            let pw = proj_badge.width();
            push_span(
                spans,
                0,
                proj_badge,
                ROLE_ACCENT,
                Some(HitTarget::ProjectSwitcher),
            );
            push_span(spans, 0, " ", ROLE_NORMAL, None);
            used += pw + 1;
        }
        let defs = [
            (ViewTab::Today, " Today ".to_string()),
            (ViewTab::Review, if summary.attention_count > 0 { format!(" Review {} ", summary.attention_count) } else { " Review ".into() }),
            (ViewTab::Live, if summary.active_count > 0 { format!(" Live {} ", summary.active_count) } else { " Live ".into() }),
            (ViewTab::Issues, " Issues ".into()),
            (ViewTab::History, " History ".into()),
            (ViewTab::Ops, " Ops ".into()),
        ];
        for (tab, label) in defs {
            let w = label.width();
            if used + w > body_cols {
                break;
            }
            let role = if self.tab == tab { ROLE_TAB_ON } else { ROLE_TAB_OFF };
            push_span(spans, 0, label, role, Some(HitTarget::Tab(tab)));
            push_span(spans, 0, " ", ROLE_NORMAL, None);
            used += w + 1;
        }
        if self.pending_updates > 0 && used + 14 <= body_cols {
            push_span(
                spans,
                0,
                format!(" {} new ", self.pending_updates),
                ROLE_WARN,
                Some(HitTarget::Action("apply_updates")),
            );
        }
    }

    fn render_footer(&self, spans: &mut Vec<TodoSpan>, y: u16, body_cols: usize) {
        if let Some((msg, is_err)) = &self.message {
            push_span(spans, y, clip(msg, body_cols), if *is_err { ROLE_ERR } else { ROLE_OK }, None);
            return;
        }
        let hint = if body_cols >= 68 {
            "↑↓ Sel  Tab Focus  P Project  / Find  n New  Ctrl-E Expand  ? Help"
        } else {
            "↑↓ Sel  P Project  / Find  n New  ? Help"
        };
        push_span(spans, y, clip(hint, body_cols), ROLE_KEY, None);
    }

    fn render_help(&self, spans: &mut Vec<TodoSpan>, body_rows: usize) {
        let rows = [
            "Backmux Todo Keyboard Shortcuts (Esc or ? to close)",
            "  1-6 / [ ]     Switch view (Today, Review, Live, Issues, History, Ops)",
            "  ↑/↓  PgUp/Dn  Select item or scroll detail",
            "  Tab / Enter   Focus detail / open selected / cycle sub-tabs",
            "  /             Search issues (or search recording in Replay tab)",
            "  n             New issue (checks duplicates as you type)",
            "  a             Approve proposal (rev-checked) or Approve merge",
            "  c / i / R     Request changes / Ask question / Reject proposal",
            "  p             Preview prompt (or Replay @ time in Activity)",
            "  P             Switch project or register a project directory",
            "  Ctrl-E        Expand / restore floating window",
            "  Ctrl-P        Compact pinned-run mode while typing in a pane",
            "  Alt-Arrows    Move window · Alt-Shift-Arrows resize window",
        ];
        for (i, line) in rows.iter().take(body_rows).enumerate() {
            push_span(spans, i as u16, (*line).to_string(), if i == 0 { ROLE_ACCENT } else { ROLE_NORMAL }, None);
        }
    }

    fn render_editor(&self, spans: &mut Vec<TodoSpan>, body_rows: usize, body_cols: usize) -> (i16, i16, bool) {
        match &self.editor {
            EditorMode::Feedback { issue_id, action, revision, is_fix } => {
                let hdr = if *is_fix {
                    format!("Feedback for BM-{issue_id} -> Rework (Enter submit, Esc cancel)")
                } else {
                    format!("Reason for '{action}' on BM-{issue_id} rev {revision} (Enter submit, Esc cancel)")
                };
                push_span(spans, 0, clip(&hdr, body_cols), ROLE_ACCENT, None);
                let val = self.drafts.get(&Self::draft_key(*issue_id, action)).map(String::as_str).unwrap_or("");
                push_span(spans, 2, clip(&format!("> {val}"), body_cols), ROLE_NORMAL, None);
                if let Some((msg, is_err)) = &self.message {
                    push_span(spans, 4, clip(msg, body_cols), if *is_err { ROLE_ERR } else { ROLE_OK }, None);
                }
                (2, (2 + val.width()).min(body_cols.saturating_sub(1)) as i16, true)
            }
            EditorMode::NewIssue { field } => {
                push_span(spans, 0, "Report Defect / New Ticket (Tab next field, Enter submit, Esc cancel)", ROLE_ACCENT, None);
                let prio = ["normal", "high", "critical", "low"][self.new_priority % 4];
                let dest = if self.new_dest_backlog { "Backlog (capture only)" } else { "Todo (queue for work)" };
                let lines = [
                    format!("Title:     {}", self.new_title),
                    format!("Evidence:  {}", self.new_note),
                    format!("BlockedBy: {}", self.new_blocked_by),
                    format!("Priority:  [{prio}] (Space cycle)"),
                    format!("Target:    [{dest}] (Space toggle)"),
                ];
                for (i, line) in lines.iter().enumerate() {
                    push_span(spans, (i + 1) as u16, clip(line, body_cols), if *field == i { ROLE_SELECTED } else { ROLE_NORMAL }, None);
                }
                if !self.new_dups.is_empty() && body_rows > 8 {
                    push_span(spans, 7, "Possible duplicates:", ROLE_WARN, None);
                    for (i, d) in self.new_dups.iter().take(body_rows.saturating_sub(9)).enumerate() {
                        push_span(spans, (8 + i) as u16, clip(&format!("  BM-{} {}", d["id"], d["title"].as_str().unwrap_or("")), body_cols), ROLE_DIM, None);
                    }
                }
                let cy = (1 + *field) as i16;
                (cy, 11, *field < 3)
            }
            EditorMode::Search => {
                push_span(spans, 0, "Search issues (Enter apply, Esc cancel)", ROLE_ACCENT, None);
                push_span(spans, 2, clip(&format!("/ {}", self.filter_query), body_cols), ROLE_NORMAL, None);
                (2, (2 + self.filter_query.width()).min(body_cols.saturating_sub(1)) as i16, true)
            }
            EditorMode::ReplaySearch { target } => {
                push_span(spans, 0, clip(&format!("Search recording {target} (Enter find, Esc cancel)"), body_cols), ROLE_ACCENT, None);
                push_span(spans, 2, clip(&format!("/ {}", self.replay_query), body_cols), ROLE_NORMAL, None);
                (2, (2 + self.replay_query.width()).min(body_cols.saturating_sub(1)) as i16, true)
            }
            EditorMode::ProjectSwitcher { .. } => {
                self.render_project_switcher(spans, body_rows, body_cols)
            }
            EditorMode::None => (0, 0, false),
        }
    }

    fn build_detail_lines(&self, width: usize) -> Vec<(String, u8, Option<HitTarget>)> {
        let mut out = Vec::new();
        if self.tab == ViewTab::Ops {
            let active = self.status["supervisor"]["active"] == true;
            out.push(("Supervisor & Operations".into(), ROLE_ACCENT, None));
            out.push((format!("State: {}", if active { "running" } else { "inactive" }), if active { ROLE_OK } else { ROLE_DIM }, None));
            out.push((format!("Integration branch: {}", self.integration_branch), ROLE_NORMAL, None));
            if let Some(err) = self.status["supervisor"]["workflow_error"].as_str() {
                out.push((format!("Workflow error: {err}"), ROLE_ERR, None));
            }
            out.push(("Note: concurrency limits do not cap attempts or spend.".into(), ROLE_WARN, None));
            out.push(("[Start supervisor]".into(), ROLE_TAB_ON, Some(HitTarget::Action("sup_start"))));
            out.push(("[Stop supervisor]".into(), ROLE_REMOVED, Some(HitTarget::Action("sup_stop"))));
            out.push(("[Switch / add project (P)]".into(), ROLE_KEY, Some(HitTarget::ProjectSwitcher)));
            self.append_ops_leaderboard(&mut out, width);
            return out;
        }
        let Some(id) = self.selected_id else {
            out.push(("No item selected. Press n to create a ticket.".into(), ROLE_DIM, None));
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
        out.push((format!("State: {state}  ·  branch: {}  ·  rev: {rev}", self.integration_branch), ROLE_DIM, None));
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
                    out.push(("[a] Approve work".into(), ROLE_ADDED, Some(HitTarget::Action("approve"))));
                    out.push(("[c] Request changes".into(), ROLE_WARN, Some(HitTarget::Action("revise"))));
                    out.push(("[i] Ask a question".into(), ROLE_KEY, Some(HitTarget::Action("needs-info"))));
                    out.push(("[R] Reject".into(), ROLE_REMOVED, Some(HitTarget::Action("reject"))));
                } else if state == "Agent Review" {
                    out.push(("Awaiting autonomous peer review by a distinct reviewer harness.".into(), ROLE_ACCENT, None));
                    out.push(("[a] Approve merge (Merging)".into(), ROLE_ADDED, Some(HitTarget::Action("approve_merge"))));
                    out.push(("[h] Escalate -> Human Review".into(), ROLE_KEY, Some(HitTarget::Action("human_review"))));
                    out.push(("[c] Request rework".into(), ROLE_REMOVED, Some(HitTarget::Action("rework"))));
                } else if state == "Supervisor Review" {
                    out.push(("Awaiting supervisor/orchestrator technical review.".into(), ROLE_ACCENT, None));
                    out.push(("[a] Approve merge (Merging)".into(), ROLE_ADDED, Some(HitTarget::Action("approve_merge"))));
                    out.push(("[h] Escalate -> Human Review".into(), ROLE_KEY, Some(HitTarget::Action("human_review"))));
                    out.push(("[c] Request rework".into(), ROLE_REMOVED, Some(HitTarget::Action("rework"))));
                } else if state == "Human Review" {
                    out.push(("[a] Approve merge (Merging)".into(), ROLE_ADDED, Some(HitTarget::Action("approve_merge"))));
                    out.push(("[c] Request rework".into(), ROLE_REMOVED, Some(HitTarget::Action("rework"))));
                }
                out.push(("[p] Preview worker prompt".into(), ROLE_KEY, Some(HitTarget::Action("preview"))));
            }
            DetailSubTab::Changes => {
                out.push(("Reported edits & diff status (see web view for full side-by-side git diff):".into(), ROLE_DIM, None));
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
                            time_ms: r["finished_ms"].as_i64().or_else(|| r["started_ms"].as_i64()),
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
                out.push(("Press / to search recording · [x] Hide similar · [u] Undo".into(), ROLE_KEY, None));
                out.push(("[Hide similar]".into(), ROLE_WARN, Some(HitTarget::Action("replay_exclude"))));
                out.push(("[Undo exclusion]".into(), ROLE_KEY, Some(HitTarget::Action("replay_undo"))));
                for line in self.replay_text.lines().take(20) {
                    out.push((clip(line, width), ROLE_NORMAL, None));
                }
            }
            DetailSubTab::Usage => {
                let tots = self.status.get("agent_totals").unwrap_or(&Value::Null);
                out.push((format!("Aggregate tokens: {tots}"), ROLE_NORMAL, None));
                out.push(("Missing per-run usage means unknown (not free).".into(), ROLE_DIM, None));
            }
        }
        out
    }
}

pub(super) fn push_span(spans: &mut Vec<TodoSpan>, row: u16, text: impl Into<String>, role: u8, hit: Option<HitTarget>) {
    spans.push(TodoSpan { text: text.into(), role, row, hit });
}

pub(super) fn clip(s: &str, max_cols: usize) -> String {
    let mut out = String::new();
    let mut w = 0usize;
    for ch in s.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if w + cw > max_cols {
            break;
        }
        out.push(ch);
        w += cw;
    }
    out
}

pub(super) fn pad_clip(s: &str, cols: usize) -> String {
    let c = clip(s, cols);
    let w = c.width();
    if w < cols {
        format!("{c}{}", " ".repeat(cols - w))
    } else {
        c
    }
}

fn wrap_text(s: &str, width: usize) -> Vec<String> {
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
