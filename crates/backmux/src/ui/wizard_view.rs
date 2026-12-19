//! Draws the `/wizard` setup screens in the area above the input rules,
//! as the command menu is drawn.

use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::format_ui::sanitize_agent_text;
use super::setup::{Found, Harness};
use super::wizard::{Step, Wizard};
use crate::acp::harnesses::{find_harness, same_harness_or_id};

const LABEL_WIDTH: usize = 17;

fn dim() -> Style {
    Style::default().fg(Color::DarkGray)
}

fn plain(text: impl Into<String>) -> Line<'static> {
    Line::from(text.into())
}

fn note(text: impl Into<String>) -> Line<'static> {
    Line::from(Span::styled(text.into(), dim()))
}

fn row(label: &str, value: impl Into<String>) -> Line<'static> {
    Line::from(format!("  {label:<LABEL_WIDTH$}{}", value.into()))
}

/// Width of a harness-name list after its label, so a row fits 80 columns.
const NAMES_WIDTH: usize = 58;

fn name_list_rows(lines: &mut Vec<Line<'static>>, label: &str, names: &[&str]) {
    let mut rows: Vec<String> = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let item = if i + 1 < names.len() { format!("{name}, ") } else { (*name).to_string() };
        match rows.last_mut() {
            Some(r) if r.len() + item.trim_end().len() <= NAMES_WIDTH => r.push_str(&item),
            _ => rows.push(item),
        }
    }
    if rows.is_empty() {
        rows.push("none".to_string());
    }
    for (i, r) in rows.into_iter().enumerate() {
        lines.push(row(if i == 0 { label } else { "" }, r.trim_end().to_string()));
    }
}

/// Adds `label` and the harness names, comma-separated and wrapped under the
/// first row; `none` when there are none.
fn name_rows(lines: &mut Vec<Line<'static>>, label: &str, hs: &[&Harness]) {
    let names: Vec<&str> = hs.iter().map(|h| h.name).collect();
    name_list_rows(lines, label, &names);
}

/// The wizard's lines for its current step, and the row and column of the
/// text cursor on a text step.
pub fn wizard_lines(w: &Wizard) -> (Vec<Line<'static>>, Option<(usize, usize)>) {
    let progress = match w.progress() {
        Some((n, total)) => format!("Step {n} of {total}"),
        None => "Summary".to_string(),
    };
    let mut lines = vec![Line::from(vec![
        Span::styled("Set up Backmux", Style::default().add_modifier(Modifier::BOLD)),
        Span::styled(format!(" · {progress}"), dim()),
    ])];
    let mut cursor = None;
    let mut text_field = |lines: &mut Vec<Line<'static>>, label: &str| {
        let prefix = format!("  {label:<LABEL_WIDTH$}");
        cursor = Some((lines.len(), prefix.chars().count() + w.text().chars().count()));
        lines.push(Line::from(vec![
            Span::raw(prefix),
            Span::styled(w.text().to_string(), Style::default().fg(Color::Cyan)),
        ]));
    };

    match w.step() {
        Step::Harnesses => {
            lines.push(plain("Agent harnesses on PATH or in ~/.cache/backmux/agents:"));
            let selectable = w.selectable_agents();
            let mut installed_names: Vec<String> = selectable
                .iter()
                .filter(|a| a.installed)
                .map(|a| sanitize_agent_text(a.display_name()))
                .collect();
            for h in w.harnesses().iter().filter(|h| h.found.is_some()) {
                if !selectable.iter().any(|a| a.installed && same_harness_or_id(&a.id, h.name))
                    && !installed_names.iter().any(|n| n.eq_ignore_ascii_case(h.name))
                {
                    installed_names.push(crate::acp::harnesses::harness_label(h.name).to_string());
                }
            }
            let installed_refs: Vec<&str> = installed_names.iter().map(String::as_str).collect();
            name_list_rows(&mut lines, "Installed", &installed_refs);
            let more_count = w.registry_agents().iter().filter(|a| !a.installed).count();
            if more_count > 0 {
                lines.push(row("Available", format!("{more_count} more in /agent")));
            }
            let missing: Vec<&Harness> = w
                .harnesses()
                .iter()
                .filter(|h| {
                    h.found.is_none()
                        && find_harness(h.name).is_some()
                        && !selectable.iter().any(|a| a.installed && same_harness_or_id(&a.id, h.name))
                })
                .collect();
            if !missing.is_empty() {
                name_rows(&mut lines, "Not found", &missing);
            }
            if w.harnesses().iter().any(|h| matches!(h.found, Some(Found::Cache(_)))) {
                lines.push(note("  Some are installed by Backmux in ~/.cache/backmux/agents."));
            }
            lines.push(note("  Sign-in is checked when an agent starts."));
        }
        Step::Usage => {
            lines.push(plain("How will you use Backmux?"));
            if w.selected() == 0 {
                lines.push(note(
                    "  With agents: chat, ACP agents, and /agent stay on. /wizard changes it.",
                ));
            } else {
                lines.push(note(
                    "  No agents: hides agent commands; panes work as usual. /wizard changes it.",
                ));
            }
        }
        Step::DefaultAgent => {
            lines.push(plain("Default agent: started or attached when backmux interface opens."));
            lines.push(note("  /agent default <id> changes this at any time."));
        }
        Step::ChatName => {
            lines.push(plain("Your chat name: the sender name of your messages."));
            text_field(&mut lines, "Chat name");
        }
        Step::Remote => {
            lines.push(plain("Remote machines: sign in to one now?"));
            lines.push(note("  Later: backmux connect [<user>@]<address>, or /connect here."));
        }
        Step::Address => {
            lines.push(plain("Machine to sign in to, as [<user>@]<address>:"));
            text_field(&mut lines, "Address");
            lines.push(note("  backmux connect runs on this terminal after you save."));
        }
        Step::Start => {
            lines.push(plain("What should bare backmux open on a terminal?"));
            lines.push(note("  backmux shell and backmux interface open either one at any time."));
        }
        Step::Summary => {
            let a = w.answers();
            lines.push(row("Agent features", if a.agents { "on" } else { "off (no agents)" }));
            if a.agents {
                lines.push(row(
                    "Default agent",
                    a.default_agent.as_deref().map(crate::acp::harnesses::harness_label).unwrap_or("none (start idle)").to_string(),
                ));
            }
            lines.push(row("Chat name", a.chat_name.clone()));
            lines.push(row(
                "Remote machine",
                match &a.connect {
                    Some(addr) => format!("sign in to {addr} after saving"),
                    None => "later".to_string(),
                },
            ));
            lines.push(row(
                "Start with",
                if a.start.value() == "shell" {
                    "the shell (panes)"
                } else {
                    "the interface"
                },
            ));
            lines.push(note("  Backmux saves defaults in ~/.config/backmux/config."));
            lines.push(note("  Writes default policy to ~/.config/backmux/policies/default.txt if absent."));
        }
    }

    let choices = w.choice_labels();
    let max_choices = 7usize;
    let start = if choices.len() > max_choices && w.selected() >= max_choices {
        (w.selected() + 1 - max_choices).min(choices.len() - max_choices)
    } else {
        0
    };
    for (idx, choice) in choices.iter().enumerate().skip(start).take(max_choices) {
        let clean = sanitize_agent_text(choice);
        lines.push(if idx == w.selected() {
            Line::from(Span::styled(
                format!("▸ {clean}"),
                Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
            ))
        } else {
            plain(format!("  {clean}"))
        });
    }
    if let Some(err) = w.error() {
        lines.push(Line::from(Span::styled(
            format!("  {err}"),
            Style::default().fg(Color::Red),
        )));
    }
    let leave = if w.step() == Step::Harnesses { "Leave" } else { "Back" };
    let hint_str = match w.step() {
        Step::Summary => "Enter Save · Esc Back".to_string(),
        _ if w.is_text_step() => "Enter Next · Esc Back".to_string(),
        _ if choices.len() == 1 => format!("Enter Continue · Esc {leave}"),
        _ => format!("Up/Down Select · Enter Choose · Esc {leave}"),
    };
    lines.push(super::format_ui::styled_key_hints(&hint_str, " · "));
    (lines, cursor)
}

/// Rows the wizard needs, at most `max_rows`.
pub fn wizard_height(w: &Wizard, max_rows: u16) -> u16 {
    (wizard_lines(w).0.len() as u16).min(max_rows)
}

/// Draws the wizard into `area`; returns where the text cursor goes on a
/// text step.
pub fn render_wizard(frame: &mut Frame<'_>, area: Rect, w: &Wizard) -> Option<Position> {
    let (lines, cursor) = wizard_lines(w);
    frame.render_widget(Paragraph::new(lines), area);
    let (row, col) = cursor?;
    let y = area.y.checked_add(row as u16).filter(|y| *y < area.y + area.height)?;
    let x = area.x.saturating_add(col as u16).min(area.x + area.width.saturating_sub(1));
    Some(Position::new(x, y))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::wizard::WizardKey;

    fn text(lines: &[Line<'_>]) -> String {
        lines.iter().map(|l| l.to_string()).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn harness_step_lists_installed_and_missing() {
        let hs = vec![
            Harness { name: "claude", found: Some(Found::Path("/bin/claude".into())) },
            Harness { name: "codex", found: None },
        ];
        let w = Wizard::new(hs, "alice".into());
        let (lines, cursor) = wizard_lines(&w);
        let t = text(&lines);
        assert!(t.contains("Set up Backmux · Step 1 of 6"), "{t}");
        assert!(t.contains("Installed        Claude Code"), "{t}");
        assert!(t.contains("Not found        codex"), "{t}");
        assert!(t.contains("▸ Continue"));
        assert!(t.contains("Enter Continue · Esc Leave"));
        assert!(cursor.is_none());
    }

    #[test]
    fn long_name_lists_wrap_within_80_columns() {
        let hs: Vec<_> = crate::ui::setup::HARNESS_PROGRAMS
            .iter()
            .map(|&name| Harness { name, found: None })
            .collect();
        let (lines, _) = wizard_lines(&Wizard::new(hs, String::new()));
        assert!(lines.iter().all(|l| l.width() <= 80), "{lines:?}");
        let t = text(&lines);
        assert!(t.contains("Installed        none"));
    }

    #[test]
    fn usage_step_explanation_tracks_selected_option() {
        let mut w = Wizard::new(Vec::new(), "al".into());
        w.handle_key(WizardKey::Enter);
        assert_eq!(w.step(), Step::Usage);
        let t0 = text(&wizard_lines(&w).0);
        assert!(t0.contains("With agents:"), "selected=0 should describe with-agents: {t0}");
        w.handle_key(WizardKey::Down);
        let t1 = text(&wizard_lines(&w).0);
        assert!(t1.contains("No agents:"), "selected=1 should describe no-agents: {t1}");
    }

    #[test]
    fn chat_name_step_places_the_cursor_after_the_text() {
        let mut w = Wizard::new(Vec::new(), "al".into());
        w.handle_key(WizardKey::Enter);
        w.handle_key(WizardKey::Enter);
        let (lines, cursor) = wizard_lines(&w);
        let (row, col) = cursor.unwrap();
        assert_eq!(lines[row].to_string(), "  Chat name        al");
        assert_eq!(col, 2 + LABEL_WIDTH + 2);
    }

    #[test]
    fn summary_lists_answers() {
        let mut w = Wizard::new(Vec::new(), "al".into());
        for k in [
            WizardKey::Enter,
            WizardKey::Down,
            WizardKey::Enter,
            WizardKey::Enter,
            WizardKey::Enter,
            WizardKey::Enter,
        ] {
            w.handle_key(k);
        }
        let t = text(&wizard_lines(&w).0);
        assert!(t.contains("Summary"));
        assert!(t.contains("off (no agents)"));
        assert!(t.contains("Chat name        al"));
        assert!(t.contains("Start with       the shell (panes)"));
        assert!(t.contains("~/.config/backmux/policies/default.txt"));
        assert!(t.contains("Enter Save · Esc Back"));
    }

    #[test]
    fn start_step_defaults_to_shell_and_shows_progress() {
        let mut w = Wizard::new(Vec::new(), "al".into());
        for _ in 0..4 {
            w.handle_key(WizardKey::Enter);
        }
        let t = text(&wizard_lines(&w).0);
        assert!(t.contains("Set up Backmux · Step 5 of 5"), "{t}");
        assert!(t.contains("▸ The shell (panes)"), "{t}");
        assert!(t.contains("  The interface"), "{t}");
        assert!(
            t.find("The shell (panes)").unwrap() < t.find("The interface").unwrap(),
            "shell must be listed before interface: {t}"
        );
    }

    #[test]
    fn default_agent_sanitizes_control_sequences_in_registry_names() {
        use crate::ui::wizard::WizardAgent;
        let mut w = Wizard::new(Vec::new(), "al".into()).with_registry_agents(vec![WizardAgent {
            id: "evil-acp".into(),
            name: "\x1b[31mEvil\x1b]0;TITLE\x07Agent".into(),
            installed: true,
            needs_adapter: false,
        }]);
        w.handle_key(WizardKey::Enter);
        w.handle_key(WizardKey::Enter);
        let t = text(&wizard_lines(&w).0);
        assert!(!t.contains('\x1b') && !t.contains("TITLE"), "{t}");
        assert!(t.contains("EvilAgent (installed)"), "{t}");
    }

    #[test]
    fn default_agent_step_summarizes_available_count_and_preselects_installed() {
        use crate::ui::wizard::WizardAgent;
        let mut w = Wizard::new(Vec::new(), "al".into())
            .with_default_agent(Some("agy".into()))
            .with_registry_agents(vec![
                WizardAgent { id: "claude-acp".into(), name: "Claude Agent".into(), installed: false, needs_adapter: false },
                WizardAgent { id: "antigravity-acp".into(), name: "Google Antigravity".into(), installed: true, needs_adapter: false },
                WizardAgent { id: "plain-id".into(), name: String::new(), installed: false, needs_adapter: false },
            ]);
        let step1 = text(&wizard_lines(&w).0);
        assert!(step1.contains("Installed        Google Antigravity"), "{step1}");
        assert!(step1.contains("Available        2 more in /agent"), "{step1}");
        assert!(!step1.contains("Claude Code"), "must not show full available wall: {step1}");
        w.handle_key(WizardKey::Enter);
        w.handle_key(WizardKey::Enter);
        assert_eq!(w.step(), Step::DefaultAgent);
        // Saved `default-agent agy` preselects `Google Antigravity` (index 0).
        assert_eq!(w.selected(), 0);
        let t = text(&wizard_lines(&w).0);
        assert!(t.contains("Step 3 of 6"), "{t}");
        assert!(t.contains("Google Antigravity (installed)"));
        assert!(t.contains("None (start idle)"));
        assert!(t.contains("Claude Code (available)"));
        assert!(t.contains("plain-id (available)"));
        for k in [
            WizardKey::Enter,
            WizardKey::Enter,
            WizardKey::Enter,
            WizardKey::Enter,
        ] {
            w.handle_key(k);
        }
        assert_eq!(w.step(), Step::Summary);
        assert_eq!(w.answers().default_agent.as_deref(), Some("antigravity-acp"));
        let sum = text(&wizard_lines(&w).0);
        assert!(sum.contains("Default agent    Google Antigravity"));
    }
}
