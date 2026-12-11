//! Inline rendering for the first-run setup screen above the input rules.
//!
//! All lines wrap cleanly to the pane width (including narrow ~39-column split
//! panes at 80x24) without clipping headings, choices, or footer hints.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::first_run::{
    FirstRun, FirstRunScreen, NO_AGENTS_LABEL, OTHER_AGENTS_LABEL, PROBING_TEXT, SKIP_SIGN_IN_LABEL,
};
use super::format_ui::sanitize_agent_text;
use crate::acp::probe::{sandbox_unavailable_hint, DiscoveredHarness, SignInState};

/// Renders wrapped lines fitting within `width` columns.
pub fn render_first_run_lines(fr: &FirstRun, width: u16) -> Vec<Line<'static>> {
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let dim = Style::default().fg(Color::DarkGray);
    let sel_style = Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD);
    let green = Style::default().fg(Color::Green);
    let yellow = Style::default().fg(Color::Yellow);
    let red = Style::default().fg(Color::Red);

    let max_w = width.max(20) as usize;
    let mut lines = Vec::new();

    match fr.screen() {
        FirstRunScreen::Probing => {
            push_wrapped(&mut lines, PROBING_TEXT, "", max_w, yellow);
            return lines;
        }
        FirstRunScreen::Reprobing { display_name } => {
            let clean = sanitize_agent_text(display_name);
            let msg = format!("Checking sign-in for {clean}… (Esc to cancel)");
            push_wrapped(&mut lines, &msg, "", max_w, yellow);
            return lines;
        }
        FirstRunScreen::QuickStart { harnesses } => {
            push_wrapped(&mut lines, "Welcome to Backmux", "", max_w, bold);
            if let Some(primary) = harnesses.first() {
                let tag = harness_status_tag(primary);
                let name = sanitize_agent_text(&primary.display_name);
                push_wrapped(&mut lines, &format!("Start with {name}? ({tag})"), "", max_w, dim);
            }
            let mut rows: Vec<(String, Option<(String, Style)>)> = harnesses
                .iter()
                .map(|h| {
                    let tag = harness_status_tag(h);
                    let st = match h.sign_in {
                        SignInState::SignedIn => green,
                        SignInState::NeedsAdapter | SignInState::SignedOut { .. } => yellow,
                        SignInState::TimedOut
                        | SignInState::Unknown(_)
                        | SignInState::SandboxUnavailable { .. }
                        | SignInState::SandboxFailed(_) => dim,
                    };
                    (sanitize_agent_text(&h.display_name), Some((format!("({tag})"), st)))
                })
                .collect();
            rows.push((OTHER_AGENTS_LABEL.to_string(), None));
            rows.push((NO_AGENTS_LABEL.to_string(), None));
            push_choices(&mut lines, &rows, fr.selected(), 7, max_w, sel_style);
        }
        FirstRunScreen::SignIn {
            harnesses,
            unresponsive,
        } => {
            push_wrapped(&mut lines, "Welcome to Backmux — installed agents need sign-in", "", max_w, bold);
            push_wrapped(
                &mut lines,
                "Select an agent to sign in, browse other agents, or use Backmux without agents.",
                "",
                max_w,
                dim,
            );
            let mut rows: Vec<(String, Option<(String, Style)>)> = harnesses
                .iter()
                .map(|h| {
                    let name = sanitize_agent_text(&h.display_name);
                    let label = match h.login_label.as_deref() {
                        Some(cmd) => format!("Sign in to {name} ({})", sanitize_agent_text(cmd)),
                        None => format!("Sign in to {name}"),
                    };
                    (label, Some(("(installed, signed out)".to_string(), yellow)))
                })
                .collect();
            rows.push((OTHER_AGENTS_LABEL.to_string(), None));
            rows.push((SKIP_SIGN_IN_LABEL.to_string(), None));
            rows.push((NO_AGENTS_LABEL.to_string(), None));
            push_choices(&mut lines, &rows, fr.selected(), 7, max_w, sel_style);
            for h in unresponsive {
                let tag = harness_status_tag(h);
                let name = sanitize_agent_text(&h.display_name);
                push_wrapped(&mut lines, &format!("{name} ({tag})"), "  ", max_w, dim);
            }
        }
        FirstRunScreen::NoneInstalled { popular } => {
            push_wrapped(&mut lines, "Welcome to Backmux — No agent harnesses found", "", max_w, bold);
            push_wrapped(
                &mut lines,
                "Pick an agent to install, browse the full registry, or use Backmux as a terminal multiplexer:",
                "",
                max_w,
                dim,
            );
            let mut rows: Vec<(String, Option<(String, Style)>)> = popular
                .iter()
                .map(|p| {
                    let name = sanitize_agent_text(&p.display_name);
                    let tag = p
                        .install_tag
                        .as_ref()
                        .map(|t| (format!("({})", sanitize_agent_text(t)), yellow));
                    (name, tag)
                })
                .collect();
            rows.push((OTHER_AGENTS_LABEL.to_string(), None));
            rows.push((NO_AGENTS_LABEL.to_string(), None));
            push_choices(&mut lines, &rows, fr.selected(), 7, max_w, sel_style);
        }
        FirstRunScreen::AskAccess { choice, .. } => {
            let name = sanitize_agent_text(choice.display_name());
            push_wrapped(&mut lines, &format!("How should {name} run by default?"), "", max_w, bold);
            push_wrapped(
                &mut lines,
                "You can switch modes at any time with /permissions.",
                "",
                max_w,
                dim,
            );
            let rows = vec![
                (
                    "Sandboxed (recommended)".to_string(),
                    Some(("(works freely in sandbox; asks before host access)".to_string(), green)),
                ),
                (
                    "Unrestricted (system)".to_string(),
                    Some(("(full user access in your launch folder)".to_string(), yellow)),
                ),
            ];
            push_choices(&mut lines, &rows, fr.selected(), 4, max_w, sel_style);
        }
        FirstRunScreen::AskStartWith { choice, default_policy, .. } => {
            let name = sanitize_agent_text(choice.display_name());
            let pol = sanitize_agent_text(default_policy);
            let prefix = sanitize_agent_text(fr.prefix_label());
            push_wrapped(&mut lines, "What should bare backmux open?", "", max_w, bold);
            push_wrapped(
                &mut lines,
                &format!("Default agent: {name} ({pol}). Bare backmux keeps opening the shell unless changed."),
                "",
                max_w,
                dim,
            );
            let rows = vec![
                (
                    "The shell (panes)".to_string(),
                    Some((format!("(default · {prefix} / opens interface)"), dim)),
                ),
                (
                    "The interface".to_string(),
                    Some(("(open backmux interface on bare backmux)".to_string(), yellow)),
                ),
            ];
            push_choices(&mut lines, &rows, fr.selected(), 4, max_w, sel_style);
        }
    }

    if !fr.slash_input().is_empty() {
        let cmd = sanitize_agent_text(fr.slash_input());
        lines.push(Line::from(vec![
            Span::styled("  Command: ", dim),
            Span::styled(cmd, sel_style),
        ]));
    }
    if let Some(err) = fr.error() {
        let clean = sanitize_agent_text(err);
        push_wrapped(&mut lines, &clean, "  ", max_w, red);
    }
    let hint = match fr.screen() {
        FirstRunScreen::SignIn { .. } => {
            "Enter sign in · Up/Down select · Esc skip setup · /wizard for settings"
        }
        FirstRunScreen::NoneInstalled { .. } => {
            "Enter choose · Up/Down select · Esc skip setup · /wizard for settings"
        }
        FirstRunScreen::AskAccess { .. } | FirstRunScreen::AskStartWith { .. } => {
            "Enter confirm · Up/Down select · Esc back · /wizard for settings"
        }
        _ => "Enter continue · Up/Down select · Esc skip setup · /wizard for settings",
    };
    push_wrapped(&mut lines, hint, "", max_w, dim);
    lines
}

fn harness_status_tag(h: &DiscoveredHarness) -> String {
    match &h.sign_in {
        SignInState::SignedIn => "installed, signed in".into(),
        SignInState::NeedsAdapter => "installed · downloads its adapter when started".into(),
        SignInState::SignedOut { .. } => match h.login_label.as_deref() {
            Some(cmd) => format!("installed, signed out · {}", sanitize_agent_text(cmd)),
            None => "installed, signed out".into(),
        },
        SignInState::SandboxUnavailable { reason, setup_cmd } => {
            sanitize_agent_text(&sandbox_unavailable_hint(reason, setup_cmd))
        }
        SignInState::SandboxFailed(reason) => {
            let clean = sanitize_agent_text(reason).trim().to_string();
            if clean.is_empty() {
                "sandbox failed".into()
            } else {
                format!("sandbox failed: {clean}")
            }
        }
        SignInState::TimedOut => "did not answer in time".into(),
        SignInState::Unknown(reason) => {
            let clean = sanitize_agent_text(reason).trim().to_string();
            if clean.is_empty() {
                "sign-in check failed".into()
            } else {
                format!("sign-in check failed: {clean}")
            }
        }
    }
}

fn wrap_words(text: &str, max_w: usize) -> Vec<String> {
    let w = max_w.max(8);
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut cur_len = 0usize;
    for word in text.split_whitespace() {
        let wl = word.chars().count();
        if cur_len == 0 {
            if wl <= w {
                cur.push_str(word);
                cur_len = wl;
            } else {
                for ch in word.chars() {
                    if cur_len == w {
                        out.push(std::mem::take(&mut cur));
                        cur_len = 0;
                    }
                    cur.push(ch);
                    cur_len += 1;
                }
            }
        } else if cur_len + 1 + wl <= w {
            cur.push(' ');
            cur.push_str(word);
            cur_len += 1 + wl;
        } else {
            out.push(std::mem::take(&mut cur));
            cur_len = 0;
            if wl <= w {
                cur.push_str(word);
                cur_len = wl;
            } else {
                for ch in word.chars() {
                    if cur_len == w {
                        out.push(std::mem::take(&mut cur));
                        cur_len = 0;
                    }
                    cur.push(ch);
                    cur_len += 1;
                }
            }
        }
    }
    if !cur.is_empty() || out.is_empty() {
        out.push(cur);
    }
    out
}

fn push_wrapped(
    lines: &mut Vec<Line<'static>>,
    text: &str,
    indent: &str,
    max_w: usize,
    style: Style,
) {
    let ind_len = indent.chars().count();
    let body_w = max_w.saturating_sub(ind_len).max(8);
    for seg in wrap_words(text, body_w) {
        lines.push(Line::from(Span::styled(format!("{indent}{seg}"), style)));
    }
}

fn push_choices(
    lines: &mut Vec<Line<'static>>,
    rows: &[(String, Option<(String, Style)>)],
    selected: usize,
    max_visible: usize,
    max_w: usize,
    sel_style: Style,
) {
    let start = if rows.len() > max_visible && selected >= max_visible {
        (selected + 1 - max_visible).min(rows.len() - max_visible)
    } else {
        0
    };
    let body_w = max_w.saturating_sub(2).max(8);
    for (idx, (label, tag)) in rows.iter().enumerate().skip(start).take(max_visible) {
        let prefix = if idx == selected { "▸ " } else { "  " };
        let style = if idx == selected { sel_style } else { Style::default() };
        match tag {
            Some((t, tag_style))
                if 2 + label.chars().count() + 1 + t.chars().count() <= max_w =>
            {
                lines.push(Line::from(vec![
                    Span::styled(format!("{prefix}{label}"), style),
                    Span::raw(" "),
                    Span::styled(t.clone(), *tag_style),
                ]));
            }
            Some((t, tag_style)) => {
                let label_lines = wrap_words(label, body_w);
                for (i, seg) in label_lines.into_iter().enumerate() {
                    let p = if i == 0 { prefix } else { "  " };
                    lines.push(Line::from(Span::styled(format!("{p}{seg}"), style)));
                }
                for seg in wrap_words(t, body_w) {
                    lines.push(Line::from(Span::styled(format!("  {seg}"), *tag_style)));
                }
            }
            None => {
                for (i, seg) in wrap_words(label, body_w).into_iter().enumerate() {
                    let p = if i == 0 { prefix } else { "  " };
                    lines.push(Line::from(Span::styled(format!("{p}{seg}"), style)));
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "first_run_tests.rs"]
mod tests;
