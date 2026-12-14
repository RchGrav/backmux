//! Live ACP checklists and Markdown plans. Each turn commits its latest
//! revisions to scrollback. Ctrl-O follows named plans across turns.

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

/// V1 replaces the single anonymous checklist. V2 replaces or removes a
/// named document. Preserve insertion order across revisions.
#[derive(Debug, Default)]
pub struct Plan {
    documents: Vec<Document>,
}

#[derive(Debug, Default)]
struct Document {
    id: Option<String>,
    entries: Vec<PlanEntry>,
    markdown: Option<String>,
}

/// The checklist mark for a plan entry's status.
pub fn plan_mark(status: &str) -> &'static str {
    match status {
        "completed" => "☑",
        "in_progress" => "◐",
        _ => "☐",
    }
}

impl Document {
    fn parse(value: &Value) -> Option<Self> {
        let plan = value.get("plan").unwrap_or(value);
        let id = plan["planId"].as_str().map(str::to_string);
        let clean = super::format_ui::sanitize_agent_text;
        let markdown = match plan["type"].as_str() {
            Some("markdown") => Some(clean(plan["content"].as_str()?)),
            None | Some("items") => None,
            _ => return None,
        };
        let entries = plan["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| PlanEntry {
                content: clean(e["content"].as_str().unwrap_or_default()),
                status: e["status"].as_str().unwrap_or("pending").into(),
            })
            .collect();
        Some(Self {
            id,
            entries,
            markdown,
        })
    }

    fn text(&self) -> String {
        self.markdown.clone().unwrap_or_else(|| {
            self.entries
                .iter()
                .map(|e| format!("{} {}", plan_mark(&e.status), e.content))
                .collect::<Vec<_>>()
                .join("\n")
        })
    }

    fn markdown_lines(&self, width: usize) -> Vec<Line<'static>> {
        let Some(text) = &self.markdown else {
            return Vec::new();
        };
        let mut md = super::markdown::MarkdownStream::default();
        md.set_width(width as u16);
        let mut lines = Vec::new();
        for line in text.lines() {
            lines.extend(md.push_line(line));
        }
        lines.extend(md.finish());
        super::input_wrap::wrap_styled_lines(&lines, width as u16)
    }

    /// The checklist rows for the live area, wrapped to `width`.
    pub fn lines(&self, width: usize) -> Vec<Line<'static>> {
        if self.entries.is_empty() && self.markdown.is_none() {
            return Vec::new();
        }
        let max_w = width.max(1);
        let mut rows = vec![Line::from(Span::styled(
            "Plan",
            Style::default().add_modifier(Modifier::BOLD),
        ))];
        rows.extend(self.markdown_lines(width));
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
}

impl Plan {
    pub fn replace(&mut self, update: &Value) {
        if update["sessionUpdate"] == "plan_removed" {
            if let Some(id) = update["planId"].as_str() {
                self.documents.retain(|doc| doc.id.as_deref() != Some(id));
            }
            return;
        }
        let Some(next) = Document::parse(update) else {
            return;
        };
        if let Some(doc) = self.documents.iter_mut().find(|doc| doc.id == next.id) {
            *doc = next;
        } else {
            self.documents.push(next);
        }
    }

    pub fn entries(&self) -> &[PlanEntry] {
        self.documents.last().map_or(&[], |d| d.entries.as_slice())
    }

    pub fn lines(&self, width: usize) -> Vec<Line<'static>> {
        self.documents.iter().flat_map(|d| d.lines(width)).collect()
    }

    pub fn take_entries(&mut self) -> Vec<TranscriptEntry> {
        let mut out = Vec::new();
        for doc in self.documents.drain(..) {
            if doc.entries.is_empty() && doc.markdown.is_none() {
                continue;
            }
            out.push(TranscriptEntry::Heading("Plan".into()));
            out.extend(
                doc.markdown_lines(80)
                    .into_iter()
                    .map(TranscriptEntry::Styled),
            );
            out.extend(doc.entries.iter().map(|e| {
                TranscriptEntry::Plain(format!("  {} {}", plan_mark(&e.status), e.content))
            }));
        }
        out
    }
}

impl super::transcript_view::DetailedTranscript {
    pub(super) fn plan(&mut self, sid: &str, prefix: &str, update: &Value) {
        use super::transcript_view::DetailItem;
        let Some(doc) = Document::parse(update) else {
            return;
        };
        let Some(id) = doc.id.as_ref() else {
            return;
        };
        let key = (sid.to_owned(), id.clone());
        if update["sessionUpdate"] == "plan_removed" {
            if let Some(i) = self.plans.remove(&key) {
                if let DetailItem::Activity { text, .. } = &mut self.items[i] {
                    text.clear();
                }
            }
            return;
        }
        let item = DetailItem::Activity {
            label: format!("{prefix}Plan"),
            text: doc.text(),
        };
        if let Some(i) = self.plans.get(&key) {
            self.items[*i] = item;
        } else {
            self.plans.insert(key, self.items.len());
            self.items.push(item);
        }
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
        assert_eq!(
            p.entries(),
            [PlanEntry {
                content: "Read the code".into(),
                status: "completed".into()
            }]
        );
        let rows: Vec<String> = p.lines(80).iter().map(|l| l.to_string()).collect();
        assert_eq!(rows, ["Plan", "  ☑ Read the code"]);
        assert_eq!(
            p.take_entries(),
            vec![
                TranscriptEntry::Heading("Plan".into()),
                TranscriptEntry::Plain("  ☑ Read the code".into()),
            ]
        );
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
