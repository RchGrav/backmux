//! Unit tests for first-run setup rendering, wrapping, sandbox failure rows,
//! sign-in command resolution, and header sanitization.

use std::path::{Path, PathBuf};

use crossterm::event::KeyCode;

use crate::ui::first_run::{
    FirstRun, FirstRunAction, FirstRunChoice, FirstRunScreen, SKIP_SIGN_IN_LABEL,
};
use crate::ui::first_run_flow::{format_login_header, resolve_login_command};
use crate::acp::probe::{
    sandbox_unavailable_hint_for, AuthMethodInfo, DiscoveredHarness, DiscoveryReport, SignInState,
};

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
            mk_harness(
                "claude-acp",
                "claude",
                "Claude Code",
                SignInState::SignedIn,
                Some("claude auth login"),
            ),
            mk_harness(
                "antigravity-acp",
                "agy",
                "Google Antigravity",
                SignInState::SignedOut {
                    auth_methods: vec![],
                },
                Some("agy login"),
            ),
        ],
        registry_entries: vec![],
        allow_local_archive: false,
        sandbox_error: None,
    };
    let mut fr = FirstRun::from_report(report).with_prefix_label("Ctrl-A".into());
    let text: String = fr
        .render_lines(100)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("Welcome to Backmux"),
        "{text}"
    );
    assert!(
        text.contains("Start with Claude Code? (installed, signed in)"),
        "{text}"
    );
    assert!(
        text.contains("Google Antigravity (installed, signed out · agy login)"),
        "{text}"
    );
    assert!(text.contains(crate::ui::first_run::OTHER_AGENTS_LABEL), "{text}");

    for c in "/wizard".chars() {
        assert_eq!(fr.handle_key(KeyCode::Char(c)), FirstRunAction::Stay);
    }
    assert_eq!(fr.handle_key(KeyCode::Enter), FirstRunAction::OpenWizard);

    assert_eq!(fr.handle_key(KeyCode::Enter), FirstRunAction::Stay);
    assert!(matches!(fr.screen(), FirstRunScreen::AskAccess { .. }));
    assert_eq!(fr.handle_key(KeyCode::Enter), FirstRunAction::Stay);
    assert!(matches!(fr.screen(), FirstRunScreen::AskStartWith { .. }));
    let ask_text: String = fr
        .render_lines(100)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(ask_text.contains("Ctrl-A / opens interface"), "{ask_text}");

    assert_eq!(fr.handle_key(KeyCode::Down), FirstRunAction::Stay);
    assert!(matches!(
        fr.handle_key(KeyCode::Enter),
        FirstRunAction::ConfirmStart {
            choice: FirstRunChoice::StartHarness(h),
            default_policy,
            start_with_interface: true,
        } if h.id == "claude-acp" && default_policy == "default"
    ));
}

#[test]
fn narrow_39col_split_wraps_all_setup_lines_without_clipping() {
    let report = DiscoveryReport {
        harnesses: vec![],
        registry_entries: vec![],
        allow_local_archive: false,
        sandbox_error: None,
    };
    let fr = FirstRun::from_report(report);
    let lines = fr.render_lines(39);
    assert!(
        lines.iter().all(|l| l.width() <= 39),
        "overflowed 39 cols: {lines:?}"
    );
    let joined: String = lines
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        joined.contains("Select an agent to install or use Backmux"),
        "{joined}"
    );
    assert!(joined.contains("/wizard for settings"), "{joined}");
    assert!(
        !joined.contains('…'),
        "must wrap instead of clipping: {joined}"
    );
}

#[test]
fn sign_in_screen_shows_login_command_and_all_unresponsive_harnesses() {
    let report = DiscoveryReport {
        harnesses: vec![
            mk_harness(
                "antigravity-acp",
                "agy",
                "Google Antigravity",
                SignInState::SignedOut {
                    auth_methods: vec![],
                },
                Some("agy login"),
            ),
            mk_harness("gemini", "gemini", "Gemini CLI", SignInState::TimedOut, None),
            mk_harness(
                "opencode",
                "opencode",
                "OpenCode",
                SignInState::Unknown("bad json".into()),
                None,
            ),
            mk_harness("codex-acp", "codex", "Codex", SignInState::TimedOut, None),
            mk_harness(
                "claude-acp",
                "claude",
                "Claude Code",
                SignInState::Unknown("eof".into()),
                None,
            ),
        ],
        registry_entries: vec![],
        allow_local_archive: false,
        sandbox_error: None,
    };
    let fr = FirstRun::from_report(report);
    let text: String = fr
        .render_lines(120)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("Sign in to Google Antigravity (agy login)"),
        "{text}"
    );
    assert!(text.contains(SKIP_SIGN_IN_LABEL), "{text}");
    assert!(
        text.contains("Gemini CLI (did not answer in time)"),
        "{text}"
    );
    assert!(
        text.contains("OpenCode (sign-in check failed: bad json)"),
        "{text}"
    );
    assert!(text.contains("Codex (did not answer in time)"), "{text}");
    assert!(
        text.contains("Claude Code (sign-in check failed: eof)"),
        "{text}"
    );
}

#[test]
fn login_header_masks_env_values_and_sanitizes_control_sequences() {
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

#[test]
fn terminal_auth_method_preserves_full_interpreter_adapter_argv() {
    let mut h = mk_harness(
        "custom-js-acp",
        "custom-js",
        "Custom JS Agent",
        SignInState::SignedOut {
            auth_methods: vec![AuthMethodInfo {
                id: "term".into(),
                name: "Terminal login".into(),
                kind: "terminal".into(),
                args: vec!["--login".into(), "--device".into()],
                env: vec![],
            }],
        },
        None,
    );
    h.adapter_argv = Some(vec![
        "/usr/bin/node".into(),
        "/opt/agents/adapter.js".into(),
        "--acp".into(),
    ]);
    let (prog, args, env) = resolve_login_command(&h).expect("resolved login command");
    assert_eq!(prog, PathBuf::from("/usr/bin/node"));
    assert_eq!(
        args,
        vec![
            "/opt/agents/adapter.js".to_string(),
            "--acp".to_string(),
            "--login".to_string(),
            "--device".to_string(),
        ]
    );
    assert!(env.is_empty());
}

#[test]
fn sandbox_unavailable_and_failed_rows_cannot_start_and_root_uses_own_user_message() {
    assert_eq!(
        sandbox_unavailable_hint_for(
            "userns blocked",
            "sudo /usr/bin/backmux sandbox setup",
            false
        ),
        "sandbox unavailable — run sudo /usr/bin/backmux sandbox setup"
    );
    assert_eq!(
        sandbox_unavailable_hint_for("userns blocked", "sudo /usr/bin/backmux sandbox setup", true),
        "the sandbox does not run as root; start Backmux as your own user"
    );
    assert_eq!(
        sandbox_unavailable_hint_for(
            "cannot be used as root",
            "sudo /usr/bin/backmux sandbox setup",
            false
        ),
        "the sandbox does not run as root; start Backmux as your own user"
    );

    let report = DiscoveryReport {
        harnesses: vec![
            mk_harness(
                "antigravity-acp",
                "agy",
                "Google Antigravity",
                SignInState::SandboxUnavailable {
                    reason: "userns blocked".into(),
                    setup_cmd: "sudo /usr/bin/backmux sandbox setup".into(),
                },
                None,
            ),
            mk_harness(
                "claude-acp",
                "claude",
                "Claude Code",
                SignInState::SandboxUnavailable {
                    reason: "--sandbox cannot be used as root".into(),
                    setup_cmd: "sudo /usr/bin/backmux sandbox setup".into(),
                },
                None,
            ),
            mk_harness(
                "codex-acp",
                "codex",
                "Codex",
                SignInState::SandboxFailed(
                    "sandbox volume host path '/no/such': No such file".into(),
                ),
                None,
            ),
        ],
        registry_entries: vec![],
        allow_local_archive: false,
        sandbox_error: None,
    };
    let mut fr = FirstRun::from_report(report);
    let text: String = fr
        .render_lines(140)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    if unsafe { libc::geteuid() } != 0 {
        assert!(text.contains("sudo /usr/bin/backmux sandbox setup"), "{text}");
    }
    assert!(
        text.contains("the sandbox does not run as root; start Backmux as your own user"),
        "{text}"
    );
    assert!(
        text.contains("sandbox failed: sandbox volume host path '/no/such'"),
        "{text}"
    );
    assert_eq!(fr.handle_key(KeyCode::Enter), FirstRunAction::Stay);
    assert!(matches!(fr.screen(), FirstRunScreen::QuickStart { .. }));
    if unsafe { libc::geteuid() } != 0 {
        assert!(fr.error().is_some_and(|e| e.contains("sandbox setup")));
    }
    // Selecting root row shows the root message and stays on QuickStart.
    fr.handle_key(KeyCode::Down);
    assert_eq!(fr.handle_key(KeyCode::Enter), FirstRunAction::Stay);
    assert!(matches!(fr.screen(), FirstRunScreen::QuickStart { .. }));
    assert!(fr
        .error()
        .is_some_and(|e| e.contains("start Backmux as your own user")));
    // Selecting SandboxFailed row shows the real sandbox failure and refuses Enter.
    fr.handle_key(KeyCode::Down);
    assert_eq!(fr.handle_key(KeyCode::Enter), FirstRunAction::Stay);
    assert!(matches!(fr.screen(), FirstRunScreen::QuickStart { .. }));
    assert!(fr
        .error()
        .is_some_and(|e| e.contains("sandbox volume host path")));
}

#[test]
fn going_back_restores_both_the_policy_and_the_agent_selection() {
    let mut fr = FirstRun::from_report(DiscoveryReport {
        harnesses: vec![],
        registry_entries: vec![],
        allow_local_archive: false,
        sandbox_error: None,
    });
    for key in [KeyCode::Down, KeyCode::Down, KeyCode::Enter, KeyCode::Down, KeyCode::Enter] {
        assert_eq!(fr.handle_key(key), FirstRunAction::Stay);
    }
    assert_eq!(fr.handle_key(KeyCode::Esc), FirstRunAction::Stay);
    assert!(matches!(fr.screen(), FirstRunScreen::AskAccess { .. }));
    assert_eq!(fr.selected(), 1);
    assert_eq!(fr.handle_key(KeyCode::Esc), FirstRunAction::Stay);
    assert!(matches!(fr.screen(), FirstRunScreen::NoneInstalled { .. }));
    assert_eq!(fr.selected(), 2);
}
