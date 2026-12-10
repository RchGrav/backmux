//! The agent's plan (ACP `plan` update) as a checklist.
//!
//! Each `plan` update replaces the whole plan. The checklist is shown in the
//! live area above the input and printed to the transcript when the turn
//! ends.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::Value;

use super::commands::TranscriptEntry;

/// One plan entry: its text and its status (pending, in_progress, completed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanEntry {
    pub content: String,
    pub status: String,
}

/// The latest plan; empty when the agent sent none or it was printed.
#[derive(Debug, Default)]
pub struct Plan {
    entries: Vec<PlanEntry>,
}

/// The checklist mark for a plan entry's status.
pub fn plan_mark(status: &str) -> &'static str {
    match status {
        "completed" => "☑",
        "in_progress" => "◐",
        _ => "☐",
    }
}

impl Plan {
    /// Replaces the plan with the update's entries.
    pub fn replace(&mut self, update: &Value) {
        self.entries = update["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| PlanEntry {
                content: super::format_ui::sanitize_agent_text(
                    e["content"].as_str().unwrap_or_default(),
                ),
                status: e["status"].as_str().unwrap_or("pending").to_string(),
            })
            .collect();
    }

    pub fn entries(&self) -> &[PlanEntry] {
        &self.entries
    }

    /// The checklist rows for the live area, wrapped to `width`.
    pub fn lines(&self, width: usize) -> Vec<Line<'static>> {
        if self.entries.is_empty() {
            return Vec::new();
        }
        let max_w = width.max(1);
        let mut rows = vec![Line::from(Span::styled("Plan", Style::default().add_modifier(Modifier::BOLD)))];
        for e in &self.entries {
            let style = match e.status.as_str() {
                "completed" => Style::default().fg(Color::DarkGray),
                "in_progress" => Style::default().add_modifier(Modifier::BOLD),
                _ => Style::default(),
            };
            let prefix = format!("  {} ", plan_mark(&e.status));
            let body_w = max_w.saturating_sub(4).max(1);
            let parts = super::tool_view::wrap(&e.content, body_w);
            for (i, part) in parts.into_iter().enumerate() {
                let text = if i == 0 {
                    format!("{prefix}{part}")
                } else {
                    format!("    {part}")
                };
                rows.push(Line::from(Span::styled(text, style)));
            }
        }
        rows
    }

    /// The checklist as transcript entries; the plan is then empty.
    pub fn take_entries(&mut self) -> Vec<TranscriptEntry> {
        let entries = std::mem::take(&mut self.entries);
        if entries.is_empty() {
            return Vec::new();
        }
        let mut out = vec![TranscriptEntry::Heading("Plan".to_string())];
        out.extend(entries.iter().map(|e| TranscriptEntry::Plain(format!("  {} {}", plan_mark(&e.status), e.content))));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn each_update_replaces_the_plan_and_the_turn_end_prints_it_once() {
        let mut p = Plan::default();
        p.replace(&json!({"entries": [
            {"content": "Read the code", "priority": "high", "status": "in_progress"},
            {"content": "Fix the test", "priority": "medium", "status": "pending"}
        ]}));
        assert_eq!(p.entries().len(), 2);
        p.replace(&json!({"entries": [{"content": "Read the code", "status": "completed"}]}));
        assert_eq!(p.entries(), [PlanEntry { content: "Read the code".into(), status: "completed".into() }]);
        let rows: Vec<String> = p.lines(80).iter().map(|l| l.to_string()).collect();
        assert_eq!(rows, ["Plan", "  ☑ Read the code"]);
        assert_eq!(p.take_entries(), vec![
            TranscriptEntry::Heading("Plan".into()),
            TranscriptEntry::Plain("  ☑ Read the code".into()),
        ]);
        assert!(p.take_entries().is_empty());
        assert!(p.lines(80).is_empty());
    }

    #[test]
    fn marks_follow_the_status() {
        assert_eq!(plan_mark("pending"), "☐");
        assert_eq!(plan_mark("in_progress"), "◐");
        assert_eq!(plan_mark("completed"), "☑");
    }
}
