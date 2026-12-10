//! Inline rendering for the first-run setup screen above the input rules.
//!
//! All lines wrap cleanly to the pane width (including narrow ~39-column split
//! panes at 80x24) without clipping headings, choices, or footer hints.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::first_run::{
    FirstRun, FirstRunScreen, NO_AGENTS_LABEL, PROBING_TEXT, SKIP_SIGN_IN_LABEL,
};
use super::format_ui::sanitize_agent_text;
use crate::acp::probe::{DiscoveredHarness, SignInState};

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
            if let Some(primary) = harnesses.first() {
                let tag = harness_status_tag(primary);
                let name = sanitize_agent_text(&primary.display_name);
                push_wrapped(&mut lines, &format!("Start with {name}? ({tag})"), "", max_w, bold);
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
                        | SignInState::SandboxUnavailable { .. } => dim,
                    };
                    (sanitize_agent_text(&h.display_name), Some((format!("({tag})"), st)))
                })
                .collect();
            rows.push((NO_AGENTS_LABEL.to_string(), None));
            push_choices(&mut lines, &rows, fr.selected(), 6, max_w, sel_style);
        }
        FirstRunScreen::SignIn {
            harnesses,
            unresponsive,
        } => {
            push_wrapped(&mut lines, "Installed agents need sign-in", "", max_w, bold);
            push_wrapped(
                &mut lines,
                "Select an agent to run its sign-in command and start it.",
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
            rows.push((SKIP_SIGN_IN_LABEL.to_string(), None));
            rows.push((NO_AGENTS_LABEL.to_string(), None));
            push_choices(&mut lines, &rows, fr.selected(), 6, max_w, sel_style);
            for h in unresponsive {
                let tag = harness_status_tag(h);
                let name = sanitize_agent_text(&h.display_name);
                push_wrapped(&mut lines, &format!("{name} ({tag})"), "  ", max_w, dim);
            }
        }
        FirstRunScreen::NoneInstalled { popular } => {
            push_wrapped(&mut lines, "No agent harnesses found", "", max_w, bold);
            push_wrapped(
                &mut lines,
                "Choose an agent to install, or start without agents:",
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
            rows.push((NO_AGENTS_LABEL.to_string(), None));
            push_choices(&mut lines, &rows, fr.selected(), 6, max_w, sel_style);
        }
        FirstRunScreen::AskStartWith { choice, .. } => {
            let name = sanitize_agent_text(choice.display_name());
            let prefix = sanitize_agent_text(fr.prefix_label());
            push_wrapped(&mut lines, "What should bare backmux open?", "", max_w, bold);
            push_wrapped(
                &mut lines,
                &format!("Default agent: {name}. Bare backmux keeps opening the shell unless changed."),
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
        FirstRunScreen::AskStartWith { .. } => {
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
        SignInState::SandboxUnavailable { setup_cmd, .. } => {
            format!("sandbox unavailable — run {}", sanitize_agent_text(setup_cmd))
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
mod tests {
    use std::path::PathBuf;

    use crossterm::event::KeyCode;

    use super::*;
    use crate::acp::probe::{DiscoveredHarness, DiscoveryReport};
    use crate::ui::first_run::{FirstRunAction, FirstRunChoice};

    fn mk_harness(
        id: &str,
        name: &str,
        display: &str,
        sign_in: SignInState,
        login_label: Option<&str>,
    ) -> DiscoveredHarness {
        DiscoveredHarness {
            id: id.into(),
            harness_name: name.into(),
            display_name: display.into(),
            cli_path: Some(PathBuf::from(format!("/usr/bin/{name}"))),
            adapter_argv: None,
            probe_env: Vec::new(),
            sign_in,
            login_label: login_label.map(str::to_string),
            adapter_install: None,
            allow_local_archive: false,
        }
    }

    #[test]
    fn signed_in_advances_to_ask_start_with_prefix_and_shows_signed_out_login_cmd() {
        let report = DiscoveryReport {
            harnesses: vec![
                mk_harness("claude-acp", "claude", "Claude Code", SignInState::SignedIn, Some("claude auth login")),
                mk_harness(
                    "antigravity-acp",
                    "agy",
                    "Google Antigravity",
                    SignInState::SignedOut { auth_methods: vec![] },
                    Some("agy login"),
                ),
            ],
            registry_entries: vec![],
            allow_local_archive: false,
        };
        let mut fr = FirstRun::from_report(report).with_prefix_label("Ctrl-A".into());
        let text: String = fr.render_lines(100).iter().map(ToString::to_string).collect::<Vec<_>>().join("\n");
        assert!(text.contains("Start with Claude Code? (installed, signed in)"), "{text}");
        assert!(text.contains("Google Antigravity (installed, signed out · agy login)"), "{text}");

        for c in "/wizard".chars() {
            assert_eq!(fr.handle_key(KeyCode::Char(c)), FirstRunAction::Stay);
        }
        assert_eq!(fr.handle_key(KeyCode::Enter), FirstRunAction::OpenWizard);

        assert_eq!(fr.handle_key(KeyCode::Enter), FirstRunAction::Stay);
        assert!(matches!(fr.screen(), FirstRunScreen::AskStartWith { .. }));
        let ask_text: String = fr.render_lines(100).iter().map(ToString::to_string).collect::<Vec<_>>().join("\n");
        assert!(ask_text.contains("Ctrl-A / opens interface"), "{ask_text}");

        assert_eq!(fr.handle_key(KeyCode::Down), FirstRunAction::Stay);
        assert!(matches!(
            fr.handle_key(KeyCode::Enter),
            FirstRunAction::ConfirmStart {
                choice: FirstRunChoice::StartHarness(h),
                start_with_interface: true,
            } if h.id == "claude-acp"
        ));
    }

    #[test]
    fn narrow_39col_split_wraps_all_setup_lines_without_clipping() {
        let report = DiscoveryReport {
            harnesses: vec![],
            registry_entries: vec![],
            allow_local_archive: false,
        };
        let fr = FirstRun::from_report(report);
        let lines = fr.render_lines(39);
        assert!(lines.iter().all(|l| l.width() <= 39), "overflowed 39 cols: {lines:?}");
        let joined: String = lines.iter().map(ToString::to_string).collect::<Vec<_>>().join(" ");
        assert!(joined.contains("Choose an agent to install, or start without agents:"), "{joined}");
        assert!(joined.contains("/wizard for settings"), "{joined}");
        assert!(!joined.contains('…'), "must wrap instead of clipping: {joined}");
    }

    #[test]
    fn sign_in_screen_shows_login_command_and_all_unresponsive_harnesses() {
        let report = DiscoveryReport {
            harnesses: vec![
                mk_harness(
                    "antigravity-acp",
                    "agy",
                    "Google Antigravity",
                    SignInState::SignedOut { auth_methods: vec![] },
                    Some("agy login"),
                ),
                mk_harness("gemini", "gemini", "Gemini CLI", SignInState::TimedOut, None),
                mk_harness("opencode", "opencode", "OpenCode", SignInState::Unknown("bad json".into()), None),
                mk_harness("codex-acp", "codex", "Codex", SignInState::TimedOut, None),
                mk_harness("claude-acp", "claude", "Claude Code", SignInState::Unknown("eof".into()), None),
            ],
            registry_entries: vec![],
            allow_local_archive: false,
        };
        let fr = FirstRun::from_report(report);
        let text: String = fr.render_lines(120).iter().map(ToString::to_string).collect::<Vec<_>>().join("\n");
        assert!(text.contains("Sign in to Google Antigravity (agy login)"), "{text}");
        assert!(text.contains(SKIP_SIGN_IN_LABEL), "{text}");
        assert!(text.contains("Gemini CLI (did not answer in time)"), "{text}");
        assert!(text.contains("OpenCode (sign-in check failed: bad json)"), "{text}");
        assert!(text.contains("Codex (did not answer in time)"), "{text}");
        assert!(text.contains("Claude Code (sign-in check failed: eof)"), "{text}");
    }

    #[test]
    fn login_header_masks_env_values_and_sanitizes_control_sequences() {
        use std::path::Path;
        use crate::ui::first_run_flow::format_login_header;

        let header = format_login_header(
            "\x1b[31mEvil\x1b]0;TITLE\x07Agent",
            Path::new("/usr/bin/agy"),
            &["login".into(), "\x1b[2J--web".into()],
            &[("SECRET_TOKEN".into(), "super-secret-value-123".into())],
        );
        assert!(!header.contains("super-secret-value-123"));
        assert!(header.contains("SECRET_TOKEN=[masked]"));
        assert!(!header.contains('\x1b') && !header.contains("TITLE"));
        assert!(header.contains("EvilAgent"));
    }
}
