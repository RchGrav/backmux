use super::setup::{Found, Harness};
use super::wizard::{Outcome, StartWith, Step, Wizard, WizardAgent, WizardKey};
use WizardKey::*;

fn wizard() -> Wizard {
    Wizard::new(Vec::new(), "alice".to_string())
}

fn press(w: &mut Wizard, keys: &[WizardKey]) -> Outcome {
    keys.iter().fold(Outcome::Stay, |_, k| w.handle_key(*k))
}

fn type_text(w: &mut Wizard, s: &str) {
    s.chars().for_each(|c| {
        w.handle_key(Char(c));
    });
}

#[test]
fn defaults_walk_every_step_in_order_and_default_to_shell() {
    let mut w = wizard();
    let mut seen = vec![w.step()];
    for _ in 0..5 {
        w.handle_key(Enter);
        seen.push(w.step());
    }
    use Step::*;
    assert_eq!(seen, [Harnesses, Usage, ChatName, Remote, Start, Summary]);
    assert_eq!(w.handle_key(Enter), Outcome::Save);
    let a = w.answers();
    assert!(a.agents);
    assert_eq!(a.chat_name, "alice");
    assert_eq!(a.connect, None);
    assert_eq!(a.start, StartWith::Shell);
}

#[test]
fn esc_on_first_step_leaves_and_elsewhere_goes_back() {
    let mut w = wizard();
    assert_eq!(w.handle_key(Esc), Outcome::Leave);
    press(&mut w, &[Enter, Down, Enter]);
    assert_eq!(w.step(), Step::ChatName);
    assert_eq!(press(&mut w, &[Esc]), Outcome::Stay);
    assert_eq!(w.step(), Step::Usage);
    assert_eq!(w.selected(), 1, "back shows the answer given");
    press(&mut w, &[Esc]);
    assert_eq!(w.step(), Step::Harnesses);
    assert_eq!(w.handle_key(Esc), Outcome::Leave);
}

#[test]
fn no_agents_path_with_a_chat_name_and_shell_choice() {
    let mut w = wizard().with_saved(true, StartWith::Interface);
    press(&mut w, &[Enter, Down, Enter]);
    press(&mut w, &[Backspace; 5]);
    type_text(&mut w, "rich-9");
    press(&mut w, &[Enter, Enter, Enter]);
    assert_eq!(w.step(), Step::Summary);
    assert_eq!(w.progress(), None);
    let a = w.answers();
    assert!(!a.agents);
    assert_eq!(a.chat_name, "rich-9");
    assert_eq!(a.start, StartWith::Shell, "choosing No agents defaults start to shell");
    press(&mut w, &[Esc]);
    assert_eq!(w.step(), Step::Start);
    assert_eq!(w.selected(), 0);
}

#[test]
fn invalid_chat_name_stays_with_an_error() {
    let mut w = wizard();
    press(&mut w, &[Enter, Enter, Backspace, Backspace, Backspace, Backspace, Backspace]);
    assert_eq!(w.handle_key(Enter), Outcome::Stay);
    assert_eq!(w.step(), Step::ChatName);
    assert!(w.error().is_some());
    type_text(&mut w, "a b");
    assert!(w.error().is_none(), "typing clears the error");
    w.handle_key(Enter);
    assert_eq!(w.step(), Step::ChatName);
    assert!(w.error().is_some());
}

#[test]
fn remote_now_asks_an_address_with_sequential_step_numbers() {
    let mut w = wizard();
    press(&mut w, &[Enter, Enter, Enter, Down]);
    assert_eq!(w.progress(), Some((4, 6)));
    press(&mut w, &[Enter]);
    assert_eq!(w.step(), Step::Address);
    assert_eq!(w.progress(), Some((5, 6)));
    w.handle_key(Enter);
    assert!(w.error().is_some(), "an empty address is refused");
    type_text(&mut w, "pi@nas");
    press(&mut w, &[Enter]);
    assert_eq!(w.step(), Step::Start);
    assert_eq!(w.progress(), Some((6, 6)));
    assert_eq!(w.answers().connect.as_deref(), Some("pi@nas"));
    press(&mut w, &[Esc]);
    assert_eq!(w.step(), Step::Address);
    assert_eq!(w.text(), "pi@nas");
    press(&mut w, &[Esc]);
    assert_eq!(w.step(), Step::Remote);
    assert_eq!(w.selected(), 1);
    press(&mut w, &[Up, Enter]);
    assert_eq!(w.step(), Step::Start);
    assert_eq!(w.progress(), Some((5, 5)));
    assert_eq!(w.answers().connect, None, "Later drops the address");
}

#[test]
fn choices_wrap_and_text_keys_are_ignored_on_choice_steps() {
    let mut w = wizard();
    press(&mut w, &[Enter, Up]);
    assert_eq!(w.selected(), 1);
    press(&mut w, &[Down]);
    assert_eq!(w.selected(), 0);
    press(&mut w, &[Char('x'), Backspace]);
    assert_eq!(w.text(), "");
    assert_eq!(w.step(), Step::Usage);
}

#[test]
fn saved_settings_preselect_their_choices() {
    let mut w = wizard().with_saved(false, StartWith::Shell);
    press(&mut w, &[Enter]);
    assert_eq!(w.selected(), 1, "no agents preselected");
    press(&mut w, &[Enter, Enter, Enter]);
    assert_eq!(w.step(), Step::Start);
    assert_eq!(w.selected(), 0, "shell preselected when saved");
}

#[test]
fn default_agent_includes_installed_cli_harnesses_and_never_preselects_none() {
    let hs = vec![
        Harness { name: "claude", found: Some(Found::Path("/bin/claude".into())) },
        Harness { name: "codex", found: Some(Found::Path("/bin/codex".into())) },
    ];
    let mut w = Wizard::new(hs, "alice".into());
    let mut marks = Vec::new();
    while w.step() != Step::Summary {
        marks.push(w.progress().unwrap());
        if w.step() == Step::DefaultAgent {
            let labels = w.choice_labels();
            assert!(labels[0].contains("Claude Code (installed"), "{labels:?}");
            assert!(labels[1].contains("Codex (installed"), "{labels:?}");
            assert_eq!(labels[2], "None (start idle)");
            assert_eq!(w.selected(), 0, "must never preselect None when agents are installed");
        }
        w.handle_key(Enter);
    }
    assert_eq!(marks, [(1, 6), (2, 6), (3, 6), (4, 6), (5, 6), (6, 6)]);
    assert_eq!(w.answers().default_agent.as_deref(), Some("claude-acp"));
}

#[test]
fn registry_agents_with_installed_never_preselect_none() {
    let mut w = wizard().with_registry_agents(vec![
        WizardAgent { id: "avail-one".into(), name: "Avail".into(), installed: false, needs_adapter: false },
        WizardAgent { id: "antigravity-acp".into(), name: "Google Antigravity".into(), installed: true, needs_adapter: false },
    ]);
    press(&mut w, &[Enter, Enter]);
    assert_eq!(w.step(), Step::DefaultAgent);
    assert_eq!(w.selected(), 0);
    assert_eq!(w.choice_labels()[0], "Google Antigravity (installed)");
    assert_eq!(w.choice_labels()[1], "None (start idle)");
    assert_eq!(w.choice_labels()[2], "Avail (available)");
    // Choosing None still works when explicitly selected.
    press(&mut w, &[Down, Enter]);
    assert_eq!(w.answers().default_agent, None);
}

#[test]
fn agents_off_reply_covers_plain_text_and_agent_commands_only() {
    use super::commands::TranscriptEntry;
    use super::wizard_flow::agents_off_reply;

    assert!(agents_off_reply("hello").is_some());
    assert!(agents_off_reply("/mcp ls").is_some());
    for name in ["acp", "models", "provider", "bmux", "view", "changes", "context", "activity"] {
        assert!(agents_off_reply(&format!("/{name}")).is_some());
        assert!(agents_off_reply(&format!(".{name}")).is_some());
        assert!(agents_off_reply(&format!("/{name} --help")).is_none());
    }
    assert!(agents_off_reply("/mcp --help").is_none());
    assert!(agents_off_reply("/list").is_none());
    assert!(agents_off_reply("/wizard").is_none());
    assert!(agents_off_reply("!echo hi").is_none());
    let entries = agents_off_reply("/mcp ls").unwrap();
    assert!(matches!(&entries[1], TranscriptEntry::Notice(m) if m.contains("agent features are off")));
}

#[test]
fn first_run_shows_only_while_the_wizard_setting_is_unset_and_agents_enabled() {
    use std::path::Path;
    use super::setup::UiSettings;
    use super::wizard_flow::SetupState;

    assert!(!SetupState::new(&UiSettings::default(), Path::new("/tmp"), None, "Ctrl-Space".into(), None, None, true).is_first_run_active());
    let answered = UiSettings {
        wizard: Some("skipped".into()),
        ..UiSettings::default()
    };
    assert!(!SetupState::new(&answered, Path::new("/tmp"), None, "Ctrl-Space".into(), None, None, false).is_first_run_active());

    let agents_off = UiSettings {
        agents_off: true,
        ..UiSettings::default()
    };
    assert!(!SetupState::new(&agents_off, Path::new("/tmp"), None, "Ctrl-Space".into(), None, None, false).is_first_run_active());

    let has_default = UiSettings {
        default_agent: Some("antigravity-acp".into()),
        ..UiSettings::default()
    };
    assert!(!SetupState::new(&has_default, Path::new("/tmp"), None, "Ctrl-Space".into(), None, None, false).is_first_run_active());
}

#[test]
fn reprobe_failure_wording_is_grammatical_and_sanitized() {
    use super::first_run_flow::format_reprobe_failure;
    use crate::acp::probe::SignInState;

    let out = format_reprobe_failure(
        "Google Antigravity",
        &SignInState::SignedOut { auth_methods: vec![] },
    );
    assert_eq!(out, "Google Antigravity is still signed out. Try again or press Esc to skip.");

    let to = format_reprobe_failure("Google Antigravity", &SignInState::TimedOut);
    assert_eq!(
        to,
        "Google Antigravity did not answer in time after sign-in. Try again or press Esc to skip."
    );

    let unk = format_reprobe_failure(
        "Google Antigravity",
        &SignInState::Unknown("\x1b[31mbad json".into()),
    );
    assert_eq!(
        unk,
        "Could not verify sign-in for Google Antigravity (bad json). Try again or press Esc to skip."
    );
}

#[test]
fn cancel_reprobe_restores_previous_screen_cleanly() {
    use std::sync::mpsc;
    use super::first_run::{FirstRun, FirstRunScreen};
    use super::first_run_flow::PendingReprobe;
    use super::wizard_flow::SetupState;
    use crate::acp::probe::{CancelPipe, DiscoveredHarness, DiscoveryReport, SignInState};

    let harness = DiscoveredHarness {
        id: "antigravity-acp".into(),
        harness_name: "agy".into(),
        display_name: "Google Antigravity".into(),
        cli_path: None,
        adapter_argv: None,
        probe_env: vec![],
        sign_in: SignInState::SignedOut { auth_methods: vec![] },
        login_label: Some("agy login".into()),
        adapter_install: None,
        allow_local_archive: false,
    };
    let prev = FirstRun::from_report(DiscoveryReport {
        harnesses: vec![harness.clone()],
        registry_entries: vec![],
        allow_local_archive: false,
        sandbox_error: None,
    });
    let (_tx, rx) = mpsc::channel();
    let mut state = SetupState::default();
    state.first_run = Some(FirstRun::reprobing("Google Antigravity".into()));
    state.pending_reprobe = Some(PendingReprobe {
        harness,
        previous_screen: prev,
        rx,
        cancel: CancelPipe::new().unwrap(),
        handle: None,
    });
    state.cancel_reprobe_to_screen(Some("Sign-in check cancelled.".into()));
    let fr = state.first_run.as_ref().unwrap();
    assert!(matches!(fr.screen(), FirstRunScreen::SignIn { .. }));
    assert_eq!(fr.error(), Some("Sign-in check cancelled."));
    assert!(fr.slash_input().is_empty());
}
