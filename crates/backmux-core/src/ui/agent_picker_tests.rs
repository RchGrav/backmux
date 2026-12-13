//! Unit tests for `AgentPicker` and `InstallPrompt`.

use std::collections::BTreeMap;
use std::path::Path;

use crossterm::event::KeyCode;

use super::agent_picker::{AgentPicker, InstallPrompt, PickerAction};
use crate::acp::install::InstallConfirm;
use crate::acp::registry::{
    detect_registry_agents, parse_registry, AgentAvailability, AgentEntry, Distribution,
    InstallMethod, InstallSource, PackageDist, Platform, RegistryAgent,
};

fn mk_agent(id: &str, name: &str) -> RegistryAgent {
    RegistryAgent {
        id: id.into(),
        name: name.into(),
        version: "1.0.0".into(),
        description: String::new(),
        distribution: Distribution::default(),
    }
}

#[test]
fn picker_groups_installed_before_available_and_marks_default() {
    let entries = vec![
        AgentEntry {
            agent: mk_agent("claude-acp", "Claude Agent"),
            availability: AgentAvailability::Available(InstallMethod::Npx(PackageDist {
                package: "@agentclientprotocol/claude-agent-acp@0.116.0".into(),
                args: Vec::new(),
                env: BTreeMap::new(),
            })),
        },
        AgentEntry {
            agent: mk_agent("plain-id", ""),
            availability: AgentAvailability::Available(InstallMethod::Npx(PackageDist {
                package: "@ex/plain@1.0.0".into(),
                args: Vec::new(),
                env: BTreeMap::new(),
            })),
        },
        AgentEntry {
            agent: mk_agent("antigravity-acp", "Google Antigravity"),
            availability: AgentAvailability::Installed {
                source: InstallSource::Path("/usr/bin/agy".into()),
                argv: vec!["/usr/bin/agy".into(), "acp".into()],
                env: Vec::new(),
                registry_changed: false,
            },
        },
    ];
    let mut picker = AgentPicker::new(entries, Some("agy".into()), false);
    let (lines, _) = picker.display_lines();
    let text: String = lines.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n");
    let idx_inst = text.find("Installed").unwrap();
    let idx_avail = text.find("Available to install").unwrap();
    assert!(idx_inst < idx_avail);
    assert!(text.contains("Google Antigravity  installed · default"));
    assert!(text.contains("Claude Agent  available · npx"));
    assert!(text.contains("plain-id  available · npx"));
    assert!(!text.contains("antigravity-acp (Google Antigravity)"));
    assert!(!text.contains("claude-acp (Claude Agent)"));

    assert_eq!(picker.selected_entry().unwrap().agent.id, "antigravity-acp");
    picker.select_next();
    assert_eq!(picker.selected_entry().unwrap().agent.id, "claude-acp");
}

#[test]
fn cli_on_path_without_adapter_shows_under_installed_in_picker() {
    let entries = vec![
        AgentEntry {
            agent: mk_agent("claude-acp", "Claude Agent"),
            availability: AgentAvailability::InstalledNeedsAdapter {
                cli_path: "/usr/bin/claude".into(),
                method: InstallMethod::Npx(PackageDist {
                    package: "@agentclientprotocol/claude-agent-acp@0.116.0".into(),
                    args: Vec::new(),
                    env: BTreeMap::new(),
                }),
            },
        },
        AgentEntry {
            agent: mk_agent("other-acp", "Other"),
            availability: AgentAvailability::Available(InstallMethod::Npx(PackageDist {
                package: "@ex/other@1.0.0".into(),
                args: Vec::new(),
                env: BTreeMap::new(),
            })),
        },
    ];
    let picker = AgentPicker::new(entries, None, false);
    let text: String = picker.display_lines().0.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n");
    let idx_inst = text.find("Installed").unwrap();
    let idx_claude = text.find("Claude Code  installed · downloads its adapter when started").unwrap();
    let idx_avail = text.find("Available to install").unwrap();
    assert!(idx_inst < idx_claude && idx_claude < idx_avail, "{text}");
    assert!(!text.contains("Claude Agent"), "installed CLI should use harness name: {text}");
}

#[test]
fn local_agy_on_path_launches_directly_without_install_prompt() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = std::env::temp_dir().join(format!("bm-picker-agy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let home = tmp.join("home");
    let bin = tmp.join("bin");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    let agy = bin.join("agy");
    std::fs::write(&agy, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&agy, std::fs::Permissions::from_mode(0o755)).unwrap();

    let reg = parse_registry(
        r#"{
            "version": "1.0.0",
            "agents": [{
                "id": "antigravity-acp",
                "name": "Google Antigravity",
                "version": "1.5.2",
                "distribution": {
                    "binary": {
                        "linux-x86_64": {
                            "archive": "https://dl.google.com/agy-extensions/releases/linux/agy-acp-server-1.5.2-linux-x86_64.zip",
                            "cmd": "./agy_acp_server.par",
                            "args": ["--uid="]
                        }
                    }
                }
            }]
        }"#,
    )
    .unwrap();
    let plat = Platform { os: "linux".into(), arch: "x86_64".into() };
    let entries = detect_registry_agents(&reg, bin.to_str().unwrap(), &home, &plat);
    let mut picker = AgentPicker::new(entries, None, false);
    match picker.handle_key(KeyCode::Enter, &home) {
        PickerAction::Start { harness, notice } => {
            assert_eq!(harness, "antigravity-acp");
            assert!(notice.is_none());
        }
        other => panic!(
            "expected direct Start without install prompt, got {}",
            match other {
                PickerAction::Prompt(_) => "Prompt",
                PickerAction::Notice(_) => "Notice",
                _ => "other",
            }
        ),
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn picker_and_install_prompt_sanitize_registry_fields() {
    let reg = parse_registry(
        r#"{"version":"1","agents":[{"id":"evil","name":"\u001b]0;PWNED\u0007\u009b31mEvil Agent","version":"1.0","distribution":{"npx":{"package":"@x/y@1"}}}]}"#,
    )
    .unwrap();
    let plat = Platform { os: "linux".into(), arch: "x86_64".into() };
    let entries = detect_registry_agents(&reg, "", Path::new("/nonexistent"), &plat);
    let picker = AgentPicker::new(entries, None, false);
    let rendered: String = picker.display_lines().0.iter().map(ToString::to_string).collect();
    assert!(!rendered.contains('\x1b') && !rendered.contains('\x07') && !rendered.contains('\u{009B}'));
    assert!(rendered.contains("Evil Agent"), "{rendered:?}");

    let prompt = InstallPrompt {
        confirm: InstallConfirm {
            agent_id: "evil".into(),
            agent_name: "\x1b[31mEvil\x1b]0;TITLE\x07".into(),
            version: "1.0".into(),
            method_label: "npx".into(),
            source_detail: "npmjs.org".into(),
            digest_note: "\x1b[2Jno digest".into(),
            has_sha256: false,
            argv: vec!["npx".into(), "\x1b[3;1Hpkg".into()],
            env: vec![("KEY".into(), "\x1b[31mVAL".into())],
        },
        agent: mk_agent("evil", "Evil"),
        method: InstallMethod::Npx(PackageDist {
            package: "@x/y@1".into(),
            args: Vec::new(),
            env: BTreeMap::new(),
        }),
        allow_local_archive: false,
    };
    let ptext: String = prompt.lines().iter().map(ToString::to_string).collect::<Vec<_>>().join("\n");
    assert!(!ptext.contains('\x1b') && !ptext.contains('\x07') && !ptext.contains("TITLE"), "{ptext:?}");
}

#[test]
fn search_by_id_preserves_launch_and_hides_private_configuration() {
    let entries = ["first","second"].into_iter().map(|id| AgentEntry {
        agent: mk_agent(id, "Example"),
        availability: AgentAvailability::Installed {
            source: InstallSource::Path("/bin/private".into()),
            argv: vec!["private".into()],
            env: vec![("KEY".into(),"private".into())],
            registry_changed: false,
        },
    }).collect::<Vec<_>>();
    let result=serde_json::to_string(&crate::bmux::agents(&entries,"SEC")).unwrap();
    assert!(result.contains("second") && !result.contains("private"));
    let mut picker=AgentPicker::new(entries,None,false);
    for c in "/SEC".chars(){picker.handle_key(KeyCode::Char(c), Path::new("/"));}
    assert_eq!(picker.selected_entry().unwrap().agent.id,"second");
    picker.handle_key(KeyCode::Enter,Path::new("/"));
    assert!(matches!(picker.handle_key(KeyCode::Enter,Path::new("/")),PickerAction::Start{harness,..} if harness=="second"));
}
