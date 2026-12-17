use std::path::{Path, PathBuf};

use super::*;

fn test_cwd() -> PathBuf {
    std::env::temp_dir()
}

fn submit(
    input: &str,
    cwd: &Path,
    agent: Option<&AgentStatus>,
    cmds: &[HarnessCommand],
    force: bool,
) -> CommandAction {
    handle_submission(input, cwd, agent, cmds, force, 80)
}

#[test]
fn exit_and_quit_return_exit() {
    let cwd = test_cwd();
    assert_eq!(submit("/exit", &cwd, None, &[], false), CommandAction::Exit);
    assert_eq!(submit("/quit", &cwd, None, &[], false), CommandAction::Exit);
    assert_eq!(
        submit("  /exit  ", &cwd, None, &[], false),
        CommandAction::Exit
    );
}

#[test]
fn help_lists_keys_and_commands() {
    let cwd = test_cwd();
    let CommandAction::Append(entries) = submit("/help", &cwd, None, &[], false) else {
        panic!("expected Append for /help");
    };
    let joined: String = entries
        .iter()
        .map(|e| match e {
            TranscriptEntry::Heading(s)
            | TranscriptEntry::Plain(s)
            | TranscriptEntry::Notice(s)
            | TranscriptEntry::UserMessage(s)
            | TranscriptEntry::Agent(s)
            | TranscriptEntry::Dim(s) => s.clone(),
            TranscriptEntry::Styled(l) => l.to_string(),
            TranscriptEntry::Tool(t) => t.title.clone(),
            TranscriptEntry::Separator => String::new(),
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(joined.contains("Enter"));
    assert!(joined.contains("Ctrl-J"));
    assert!(joined.contains("Esc Esc"));
    assert!(joined.contains("/ (at start)"));
    assert!(joined.contains(". (at start)"));
    assert!(joined.contains("Tab"));
    assert!(joined.contains("/help"));
    assert!(joined.contains("/clear"));
    assert!(joined.contains("/exit"));
    assert!(joined.contains("!<command>"));
}

#[test]
fn protocol_commands_print_guidance_without_hanging() {
    let cwd = test_cwd();
    for cmd in ["/acp", "/mcp"] {
        let CommandAction::Append(entries) = submit(cmd, &cwd, None, &[], false) else {
            panic!("expected Append for {cmd}");
        };
        assert!(
            matches!(entries.get(1), Some(TranscriptEntry::Notice(_))),
            "expected guidance notice for {cmd}, got {entries:?}"
        );
    }
}

#[test]
fn terminal_commands_run_on_the_terminal() {
    let cwd = test_cwd();
    for line in ["/shell", "/attach foo", "/console foo", "/manager", "/tail foo"] {
        assert!(
            matches!(
                submit(line, &cwd, None, &[], false),
                CommandAction::RunInTerminal { .. }
            ),
            "expected RunInTerminal for {line}"
        );
    }
    assert_eq!(
        submit("/attach 'my pane'", &cwd, None, &[], false),
        CommandAction::RunInTerminal {
            input: "/attach 'my pane'".to_string(),
            cmd: "attach".to_string(),
            args: vec!["my pane".to_string()],
        }
    );
}

#[test]
fn wizard_opens_the_wizard_and_help_lists_it() {
    let cwd = test_cwd();
    assert_eq!(
        submit(" /wizard ", &cwd, None, &[], false),
        CommandAction::Wizard("/wizard".to_string())
    );
    let CommandAction::Append(help) = submit("/help", &cwd, None, &[], false) else {
        panic!("expected Append for /help");
    };
    assert!(help
        .iter()
        .any(|e| matches!(e, TranscriptEntry::Styled(line) if line.to_string().contains("/wizard"))));
}

#[test]
fn plain_text_without_agent_returns_notice() {
    let cwd = test_cwd();
    let CommandAction::Append(entries) = submit("hello world", &cwd, None, &[], false) else {
        panic!("expected Append for plain text");
    };
    assert_eq!(
        entries[0],
        TranscriptEntry::UserMessage("hello world".to_string())
    );
    assert!(matches!(
        &entries[1],
        TranscriptEntry::Notice(m) if m.contains("No agent is attached")
    ));
}

#[test]
fn agent_commands_collisions_and_dot_commands_route_correctly() {
    let cwd = test_cwd();
    assert_eq!(
        submit("/agent claude", &cwd, None, &[], false),
        CommandAction::Agent {
            input: "/agent claude".into(),
            args: vec!["claude".into()]
        }
    );
    let fake = AgentStatus {
        harness: "fake".into(),
        provider: None,
        context: None,
        model: None,
        thinking: None,
        mode: None,
        speed: None,
        machine: None,
    };
    let cmds = vec![
        HarnessCommand {
            harness: "fake".into(),
            name: "help".into(),
            description: "Agent help".into(),
            usage: String::new(),
        },
        HarnessCommand {
            harness: "fake".into(),
            name: "review".into(),
            description: "Review".into(),
            usage: String::new(),
        },
    ];
    assert_eq!(
        submit("hi there ", &cwd, Some(&fake), &cmds, false),
        CommandAction::Prompt("hi there".into())
    );
    assert_eq!(
        submit("/review src", &cwd, Some(&fake), &cmds, false),
        CommandAction::Prompt("/review src".into())
    );
    assert!(matches!(
        submit("/help", &cwd, Some(&fake), &cmds, false),
        CommandAction::Append(_)
    ));
    assert!(matches!(
        submit("/help permissions", &cwd, Some(&fake), &cmds, false),
        CommandAction::Append(ref entries)
            if entries.iter().any(|e| matches!(e, TranscriptEntry::Plain(s) if s.contains("Related:")))
    ));
    assert_eq!(
        submit("/attach", &cwd, Some(&fake), &cmds, false),
        CommandAction::PickTarget { input: "/attach".into(), cmd: "attach".into() }
    );
    assert_eq!(
        crate::ui::help_topics::reformat_for_interface("Run backmux attach foo or backmux list"),
        "Run /attach foo or /list"
    );
    assert_eq!(
        crate::ui::help_topics::reformat_for_interface(
            "Open backmux interface or run backmux bmux or backmux acp --serve or backmux mcp ls"
        ),
        "Open backmux interface or run /bmux or backmux acp --serve or /mcp ls"
    );
    assert!(matches!(
        submit("/help", &cwd, Some(&fake), &cmds, true),
        CommandAction::Append(_)
    ));
    assert!(matches!(
        submit(".help", &cwd, Some(&fake), &cmds, false),
        CommandAction::Append(_)
    ));
    assert!(matches!(
        submit(".ps", &cwd, Some(&fake), &cmds, false),
        CommandAction::Append(_)
    ));
    assert_eq!(
        submit("./configure fails", &cwd, Some(&fake), &cmds, false),
        CommandAction::Prompt("./configure fails".into())
    );
    assert_eq!(
        submit(".env is missing", &cwd, Some(&fake), &cmds, false),
        CommandAction::Prompt(".env is missing".into())
    );
    assert_eq!(
        submit(".config/backmux is wrong", &cwd, Some(&fake), &cmds, false),
        CommandAction::Prompt(".config/backmux is wrong".into())
    );
    assert_eq!(
        submit(".exit code 2 from make", &cwd, Some(&fake), &cmds, false),
        CommandAction::Prompt(".exit code 2 from make".into())
    );
    assert_eq!(
        submit(".clear the cache", &cwd, Some(&fake), &cmds, false),
        CommandAction::Prompt(".clear the cache".into())
    );
    assert_eq!(
        submit(". ps", &cwd, Some(&fake), &cmds, false),
        CommandAction::Prompt(". ps".into())
    );
    assert_eq!(
        submit(".exit", &cwd, Some(&fake), &cmds, false),
        CommandAction::Exit
    );
    assert_eq!(
        submit("/clear", &cwd, Some(&fake), &cmds, false),
        CommandAction::Clear("/clear".into())
    );
}

#[test]
fn unknown_slash_command_reports_error() {
    let cwd = test_cwd();
    let CommandAction::Append(entries) = submit("/bogus", &cwd, None, &[], false) else {
        panic!("expected Append");
    };
    assert!(matches!(&entries[1], TranscriptEntry::Notice(m) if m.contains("/bogus")));
}

#[test]
fn command_errors_offer_recovery_without_executing_a_guess() {
    let cwd = test_cwd();
    for (input, hint) in [
        ("/agnte", "/agent"),
        ("/moddel", "/model"),
        ("/help models", "/model to change"),
        ("/scrollback", "PgUp"),
        ("/exit now", "without arguments"),
        ("/help agnet", "/agent"),
        ("/agent --help", "/agent list"),
        ("/agent --help", "Press p for providers"),
        ("/help context", ".context"),
    ] {
        let CommandAction::Append(entries) = submit(input, &cwd, None, &[], false) else {
            panic!("unexpected action for {input}");
        };
        assert!(entries.iter().any(|e| matches!(e,
            TranscriptEntry::Notice(s) | TranscriptEntry::Plain(s) if s.contains(hint)
        )), "{input}: {entries:?}");
    }
}

#[test]
fn provider_and_api_commands_keep_quoted_arguments_for_the_local_client() {
    let cwd = test_cwd();
    for (input, expected) in [
        ("/provider list", vec!["provider", "list"]),
        (".models --search 'deep code'", vec!["models", "--search", "deep code"]),
        (r#"/bmux bmux.providers.inspect '{"provider":"venice"}'"#,
         vec!["bmux", "bmux.providers.inspect", r#"{"provider":"venice"}"#]),
    ] {
        let CommandAction::Application {args, ..} = submit(input, &cwd, None, &[], false) else {
            panic!("expected a local API command for {input}");
        };
        assert_eq!(args, expected);
        crate::bmux::operations::parse(&args).unwrap();
    }
}
