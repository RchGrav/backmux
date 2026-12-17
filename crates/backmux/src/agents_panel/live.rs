//! A running row and its editable profile come from the same broker record.
use super::AgentProfile;
use crate::acp::records::{broker_record, read_broker_record_json};
use crate::bmux::{gateway::Route, profiles::ConnectionMode};
use std::path::Path;

#[derive(Clone)]
pub(super) struct LiveBrokerRow {
    pub id: String,
    pub profile: AgentProfile,
    pub note: Option<String>,
}

impl LiveBrokerRow {
    pub fn load(store: &Path, id: &str) -> Option<Self> {
        let socket = store.join("console").join(format!("{id}.acp.sock"));
        let (_, _, record) = read_broker_record_json(&socket)?;
        let broker = broker_record(&record)?;
        let args = record["argv"].as_array()?;
        let mut options = args[3..].iter().filter_map(|v| v.as_str());
        let mut policy = None;
        let mut custom = false;
        let mut connection = ConnectionMode::Direct;
        // Never copy arbitrary command arguments, prompts or environment values
        // into a profile. The route is Backmux's own typed launch argument.
        while let Some(flag) = options.next() {
            match flag {
                "--" => {
                    if options.next() == Some("@backmux-route") {
                        let route: Route = serde_json::from_str(options.next()?).ok()?;
                        route.validate().ok()?;
                        connection = ConnectionMode::Proxy(route);
                    } else {
                        custom = true;
                    }
                    break;
                }
                "--policy" => policy = options.next().map(str::to_owned),
                "--vault" => custom = true,
                "--agent" | "--cwd" | "--role" | "--host" => {
                    options.next();
                }
                _ => {
                    custom = true;
                    options.next();
                }
            }
        }
        let name = record["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(id);
        let note = if let Some(host) = broker.host {
            Some(format!(
                "This agent runs on {host}. The profile starts a local harness."
            ))
        } else if custom {
            Some("The profile saves the harness settings. Custom commands and extra launch arguments stay with this session.".into())
        } else {
            None
        };
        Some(Self {
            id: broker.id,
            profile: AgentProfile {
                name: name.to_owned(),
                harness: broker.harness,
                cwd: broker.cwd,
                policy,
                connection,
                keep: false,
            },
            note,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents_panel::{AgentsMode, AgentsPanel, InboxAction};
    use crate::bmux::profiles;
    use serde_json::json;

    #[test]
    fn edit_a_running_proxy_preserves_the_recipe_without_starting_or_overwriting() {
        let tmp = tempfile::tempdir().unwrap();
        let store = tmp.path();
        let id = "abcdef123456";
        let route = Route {
            provider: "venice".into(),
            model: "vendor/model".into(),
            credential: Some("alternate".into()),
            offline: true,
            budget: Some(1.25),
        };
        let mut args = vec![
            "backmux",
            "acp",
            "_serve",
            "--agent",
            "claude-acp",
            "--cwd",
            "/project",
            "--policy",
            "ask",
            "--",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
        args.extend(route.command());
        let record = json!({"id":id,"name":"reviewer","argv":args});
        std::fs::write(store.join(format!("{id}.json")), record.to_string()).unwrap();
        let live = LiveBrokerRow::load(store, id).unwrap();
        let expected = live.profile.clone();
        assert_eq!(expected.connection.to_route(), Some(route));
        assert_eq!(expected.policy.as_deref(), Some("ask"));
        assert_eq!(expected.cwd.as_deref(), Some("/project"));
        let mut panel = AgentsPanel::new(store.into());
        panel.toggle(None, true);
        panel.live.push(live);
        panel.handle_key(b"e", 24, None);
        panel.handle_key(b"\x1b", 24, None);
        assert!(!profiles::profiles_path(store).exists());
        panel.handle_key(b"e", 24, None);
        assert!(matches!(
            panel.handle_key(b"s", 24, None),
            InboxAction::Redraw
        ));
        assert_eq!(profiles::load_profiles(store), vec![expected.clone()]);
        panel.selected = 1;
        panel.handle_key(b"e", 24, None);
        let AgentsMode::Form(form) = &mut panel.mode else {
            panic!()
        };
        assert_ne!(form.name, expected.name);
        form.name = expected.name.clone();
        panel.handle_key(b"s", 24, None);
        assert!(matches!(panel.mode, AgentsMode::Form(_)));
        assert_eq!(profiles::load_profiles(store), vec![expected]);
    }

    #[test]
    fn edit_registry_default_works_without_a_running_broker() {
        let tmp = tempfile::tempdir().unwrap();
        let mut panel = AgentsPanel::new(tmp.path().into());
        panel.toggle(None, true);
        panel.global = Some("my-harness".into());
        panel.handle_key(b"e", 24, None);
        let AgentsMode::Form(form) = &panel.mode else {
            panic!()
        };
        assert!(form.global);
        assert_eq!(form.to_profile().unwrap().harness, "my-harness");
        panel.handle_key(b"g", 24, None);
        let AgentsMode::Form(form) = &panel.mode else {
            panic!()
        };
        assert_eq!(form.global_change("my-harness"), Some(None));
        panel.handle_key(b"\x1b", 24, None);
        assert!(panel.selected_global());
        assert!(panel.profiles.is_empty());
    }
}
