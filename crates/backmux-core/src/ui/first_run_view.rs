//! Inline rendering for the first-run setup screen above the input rules.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::first_run::{
    FirstRun, FirstRunScreen, NO_AGENTS_LABEL, PROBING_TEXT, SKIP_SIGN_IN_LABEL,
};
use super::first_run_flow::login_command_label;
use super::format_ui::sanitize_agent_text;
use crate::acp::probe::SignInState;

/// Renders compact lines fitting within `width` columns.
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
            lines.push(Line::from(Span::styled(
                truncate_str(PROBING_TEXT, max_w),
                yellow,
            )));
            return lines;
        }
        FirstRunScreen::Reprobing { display_name } => {
            let clean = sanitize_agent_text(display_name);
            let msg = format!("Verifying sign-in for {clean}… (Esc to cancel)");
            lines.push(Line::from(Span::styled(truncate_str(&msg, max_w), yellow)));
            return lines;
        }
        FirstRunScreen::QuickStart { harnesses } => {
            if let Some(primary) = harnesses.first() {
                let tag = harness_status_tag(&primary.sign_in);
                let name = sanitize_agent_text(&primary.display_name);
                let q = format!("Start with {name}? ({tag})");
                lines.push(Line::from(Span::styled(truncate_str(&q, max_w), bold)));
            }
            let mut rows: Vec<(String, Option<(String, Style)>)> = harnesses
                .iter()
                .map(|h| {
                    let tag = harness_status_tag(&h.sign_in);
                    let st = match h.sign_in {
                        SignInState::SignedIn => green,
                        SignInState::NeedsAdapter | SignInState::SignedOut { .. } => yellow,
                        SignInState::TimedOut | SignInState::Unknown(_) => dim,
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
            lines.push(Line::from(Span::styled(
                truncate_str("Installed agents need sign-in", max_w),
                bold,
            )));
            lines.push(Line::from(Span::styled(
                truncate_str("Select an agent to run its sign-in command and start it.", max_w),
                dim,
            )));
            let mut rows: Vec<(String, Option<(String, Style)>)> = harnesses
                .iter()
                .map(|h| {
                    let name = sanitize_agent_text(&h.display_name);
                    let label = match login_command_label(h) {
                        Some(cmd) => format!("Sign in to {name} ({cmd})"),
                        None => format!("Sign in to {name}"),
                    };
                    (label, Some(("(installed, signed out)".to_string(), yellow)))
                })
                .collect();
            rows.push((SKIP_SIGN_IN_LABEL.to_string(), None));
            rows.push((NO_AGENTS_LABEL.to_string(), None));
            push_choices(&mut lines, &rows, fr.selected(), 6, max_w, sel_style);
            for h in unresponsive {
                let tag = harness_status_tag(&h.sign_in);
                let name = sanitize_agent_text(&h.display_name);
                let info = format!("  {name} ({tag})");
                lines.push(Line::from(Span::styled(truncate_str(&info, max_w), dim)));
            }
        }
        FirstRunScreen::NoneInstalled { popular } => {
            lines.push(Line::from(Span::styled(
                truncate_str("No agent harnesses found", max_w),
                bold,
            )));
            lines.push(Line::from(Span::styled(
                truncate_str("Choose an agent to install, or start without agents:", max_w),
                dim,
            )));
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
            lines.push(Line::from(Span::styled(
                truncate_str("What should bare backmux open?", max_w),
                bold,
            )));
            lines.push(Line::from(Span::styled(
                truncate_str(
                    &format!("Default agent: {name}. Bare backmux keeps opening the shell unless changed."),
                    max_w,
                ),
                dim,
            )));
            let rows = vec![
                (
                    "The shell (panes)".to_string(),
                    Some(("(default · Ctrl-Space / opens interface)".to_string(), dim)),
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
        lines.push(Line::from(vec![
            Span::styled("  Command: ", dim),
            Span::styled(truncate_str(fr.slash_input(), max_w.saturating_sub(11)), sel_style),
        ]));
    }
    if let Some(err) = fr.error() {
        let clean = sanitize_agent_text(err);
        lines.push(Line::from(Span::styled(
            truncate_str(&format!("  {clean}"), max_w),
            red,
        )));
    }
    let hint = match fr.screen() {
        FirstRunScreen::SignIn { .. } => {
            "Enter sign in · Up/Down select · Esc skip · /wizard for settings"
        }
        FirstRunScreen::NoneInstalled { .. } => {
            "Enter choose · Up/Down select · Esc skip · /wizard for settings"
        }
        FirstRunScreen::AskStartWith { .. } => {
            "Enter confirm · Up/Down select · Esc back · /wizard for settings"
        }
        _ => "Enter continue · Up/Down select · Esc skip · /wizard for settings",
    };
    lines.push(Line::from(Span::styled(truncate_str(hint, max_w), dim)));
    lines
}

fn harness_status_tag(state: &SignInState) -> String {
    match state {
        SignInState::SignedIn => "installed, signed in".into(),
        SignInState::NeedsAdapter => "installed · downloads its adapter when started".into(),
        SignInState::SignedOut { .. } => "installed, signed out".into(),
        SignInState::TimedOut => "did not answer in time".into(),
        SignInState::Unknown(reason) => {
            let clean = sanitize_agent_text(reason).trim().to_string();
            if clean.is_empty() {
                "probe failed".into()
            } else {
                format!("probe failed: {clean}")
            }
        }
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
    for (idx, (label, tag)) in rows.iter().enumerate().skip(start).take(max_visible) {
        let prefix = if idx == selected { "▸ " } else { "  " };
        let style = if idx == selected { sel_style } else { Style::default() };
        match tag {
            Some((t, tag_style))
                if prefix.chars().count() + label.chars().count() + 1 + t.chars().count() <= max_w =>
            {
                lines.push(Line::from(vec![
                    Span::styled(format!("{prefix}{label}"), style),
                    Span::raw(" "),
                    Span::styled(t.clone(), *tag_style),
                ]));
            }
            Some((t, _)) => {
                let combined = format!("{prefix}{label} {t}");
                lines.push(Line::from(Span::styled(truncate_str(&combined, max_w), style)));
            }
            None => {
                let combined = format!("{prefix}{label}");
                lines.push(Line::from(Span::styled(truncate_str(&combined, max_w), style)));
            }
        }
    }
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    if max_chars <= 1 {
        return "…".to_string();
    }
    let mut out: String = s.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crossterm::event::KeyCode;

    use super::*;
    use crate::acp::probe::{DiscoveredHarness, DiscoveryReport};
    use crate::ui::first_run::{FirstRunAction, FirstRunChoice};

    fn mk_harness(id: &str, name: &str, display: &str, sign_in: SignInState) -> DiscoveredHarness {
        DiscoveredHarness {
            id: id.into(),
            harness_name: name.into(),
            display_name: display.into(),
            cli_path: Some(PathBuf::from(format!("/usr/bin/{name}"))),
            adapter_argv: None,
            probe_env: Vec::new(),
            sign_in,
            adapter_install: None,
            allow_local_archive: false,
        }
    }

    #[test]
    fn signed_in_advances_to_ask_start_with_shell_default_and_typing_wizard_opens_wizard() {
        let report = DiscoveryReport {
            harnesses: vec![
                mk_harness("claude-acp", "claude", "Claude Code", SignInState::SignedIn),
                mk_harness(
                    "antigravity-acp",
                    "agy",
                    "Google Antigravity",
                    SignInState::SignedOut { auth_methods: vec![] },
                ),
            ],
            registry_entries: vec![],
            allow_local_archive: false,
        };
        let mut fr = FirstRun::from_report(report);
        let text: String = fr.render_lines(80).iter().map(ToString::to_string).collect::<Vec<_>>().join("\n");
        assert!(text.contains("Start with Claude Code? (installed, signed in)"), "{text}");
        assert!(text.contains("Google Antigravity (installed, signed out)"), "{text}");

        for c in "/wizard".chars() {
            assert_eq!(fr.handle_key(KeyCode::Char(c)), FirstRunAction::Stay);
        }
        assert_eq!(fr.handle_key(KeyCode::Enter), FirstRunAction::OpenWizard);

        for c in "/other".chars() {
            assert_eq!(fr.handle_key(KeyCode::Char(c)), FirstRunAction::Stay);
        }
        assert_eq!(fr.handle_key(KeyCode::Enter), FirstRunAction::Stay);

        // Enter on index 0 moves to final AskStartWith step (shell preselected).
        assert_eq!(fr.handle_key(KeyCode::Enter), FirstRunAction::Stay);
        assert!(matches!(fr.screen(), FirstRunScreen::AskStartWith { .. }));
        assert_eq!(fr.selected(), 0);
        let ask_text: String = fr.render_lines(80).iter().map(ToString::to_string).collect::<Vec<_>>().join("\n");
        assert!(ask_text.contains("What should bare backmux open?"), "{ask_text}");
        assert!(ask_text.contains("▸ The shell (panes)"), "{ask_text}");

        // Esc goes back to QuickStart.
        assert_eq!(fr.handle_key(KeyCode::Esc), FirstRunAction::Stay);
        assert!(matches!(fr.screen(), FirstRunScreen::QuickStart { .. }));

        // Enter -> Down -> Enter chooses start_with_interface = true.
        assert_eq!(fr.handle_key(KeyCode::Enter), FirstRunAction::Stay);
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
    fn timed_out_probe_is_never_labeled_signed_out_or_offered_for_sign_in() {
        let report = DiscoveryReport {
            harnesses: vec![mk_harness(
                "antigravity-acp",
                "agy",
                "Google Antigravity",
                SignInState::TimedOut,
            )],
            registry_entries: vec![],
            allow_local_archive: false,
        };
        let fr = FirstRun::from_report(report);
        assert!(matches!(fr.screen(), FirstRunScreen::QuickStart { .. }));
        let text: String = fr.render_lines(80).iter().map(ToString::to_string).collect::<Vec<_>>().join("\n");
        assert!(text.contains("did not answer in time"), "{text}");
        assert!(!text.contains("signed out"), "{text}");
        assert!(!text.contains("Sign in to"), "{text}");
    }

    #[test]
    fn sign_in_screen_names_harness_login_command_and_shows_all_unresponsive_harnesses() {
        let report = DiscoveryReport {
            harnesses: vec![
                mk_harness(
                    "antigravity-acp",
                    "agy",
                    "Google Antigravity",
                    SignInState::SignedOut { auth_methods: vec![] },
                ),
                mk_harness("gemini", "gemini", "Gemini CLI", SignInState::TimedOut),
                mk_harness("opencode", "opencode", "OpenCode", SignInState::Unknown("bad json".into())),
                mk_harness("codex-acp", "codex", "Codex", SignInState::TimedOut),
                mk_harness("claude-acp", "claude", "Claude Code", SignInState::Unknown("eof".into())),
            ],
            registry_entries: vec![],
            allow_local_archive: false,
        };
        let fr = FirstRun::from_report(report);
        assert!(matches!(fr.screen(), FirstRunScreen::SignIn { .. }));
        let text: String = fr.render_lines(120).iter().map(ToString::to_string).collect::<Vec<_>>().join("\n");
        assert!(text.contains("Sign in to Google Antigravity (agy login)"), "{text}");
        // All 4 unresponsive harnesses must be shown (no `.take(2)` cap).
        assert!(text.contains("Gemini CLI (did not answer in time)"), "{text}");
        assert!(text.contains("OpenCode (probe failed: bad json)"), "{text}");
        assert!(text.contains("Codex (did not answer in time)"), "{text}");
        assert!(text.contains("Claude Code (probe failed: eof)"), "{text}");
        assert!(!text.contains("Sign in to Gemini CLI"), "{text}");
    }

    #[test]
    fn none_installed_shows_five_builtin_harnesses_and_no_agents() {
        let report = DiscoveryReport {
            harnesses: vec![],
            registry_entries: vec![],
            allow_local_archive: false,
        };
        let mut fr = FirstRun::from_report(report);
        assert!(matches!(
            fr.screen(),
            FirstRunScreen::NoneInstalled { popular } if popular.len() == 5
        ));
        let lines = fr.render_lines(80);
        assert!(lines.len() <= 10, "fits 80x24: {}", lines.len());
        let text: String = lines.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n");
        for name in [
            "Claude Code",
            "Codex",
            "Google Antigravity",
            "Gemini CLI",
            "OpenCode",
            NO_AGENTS_LABEL,
        ] {
            assert!(text.contains(name), "missing {name} in:\n{text}");
        }
        assert_eq!(fr.handle_key(KeyCode::Esc), FirstRunAction::Skip);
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
        assert!(!header.contains("super-secret-value-123"), "secret leaked: {header}");
        assert!(header.contains("SECRET_TOKEN=[masked]"), "{header}");
        assert!(!header.contains('\x1b') && !header.contains("TITLE"), "{header}");
        assert!(header.contains("EvilAgent"), "{header}");
        assert!(header.contains("/usr/bin/agy login --web"), "{header}");
    }
}
