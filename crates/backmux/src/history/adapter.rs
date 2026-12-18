//! Read-only ACP clients for registry adapters. The registry describes launch
//! methods. The adapter itself advertises session discovery and replay.
use super::conversation::Messages;
use super::*;
use crate::acp::{
    lifecycle::session_page,
    probe::spawn_probe_guarded,
    probe_proc::ProbeGuard,
    probe_session::{Scope, Session as Connection},
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone)]
pub(super) struct Launch {
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
}
struct Client {
    session: Connection,
    _child: ProbeGuard,
}
impl Client {
    fn start(catalog: &Catalog, launch: &Launch, cwd: &Path) -> Result<Self, String> {
        let cancel = Arc::clone(catalog.cancel);
        let (child, stdin, stdout) = spawn_probe_guarded(
            &launch.argv,
            &launch.env,
            cwd,
            Instant::now() + Duration::from_secs(10),
            &cancel,
            false,
        )
        .map_err(|_| "Cannot start the adapter.")?;
        let mut session = Connection::new(stdin, stdout, cancel, Scope::History);
        session.initialize(12)?;
        Ok(Self {
            session,
            _child: child,
        })
    }
}

impl Catalog<'_> {
    pub(super) fn list_adapter(
        &mut self,
        name: &str,
        harness: &str,
        launch: Launch,
    ) -> Result<(), String> {
        let mut client = Client::start(self, &launch, &self.cwd)?;
        if !client.session.support.list {
            return Err("The adapter does not advertise session/list.".into());
        }
        let mut seen = std::collections::HashSet::new();
        let mut params = json!({"cwd":self.cwd});
        loop {
            if self.cancel.is_cancelled() {
                break;
            }
            let page = client
                .session
                .call("session/list", params.clone(), 12, |_| {})?;
            for item in session_page(&page)? {
                let key = item["sessionId"].as_str().unwrap();
                let path = item["cwd"].as_str().unwrap();
                self.push(
                    (name, key),
                    harness,
                    Path::new(path),
                    item["title"].as_str().unwrap_or(key),
                    time(item["updatedAt"].as_str().unwrap_or("")),
                    Source::Adapter(launch.clone()),
                );
            }
            let Some(cursor) = page["nextCursor"].as_str().filter(|c| !c.is_empty()) else {
                break;
            };
            if !seen.insert(cursor.to_string()) || seen.len() > 500 {
                return Err("Incomplete ACP session list.".into());
            }
            params["cursor"] = json!(cursor);
        }
        Ok(())
    }
    pub(super) fn replay(
        &self,
        s: &Session,
        launch: &Launch,
        turns: &mut Turns,
    ) -> Result<(), String> {
        let mut client = Client::start(self, launch, &s.cwd)?;
        let mut params = json!({"sessionId":s.key(),"cwd":s.cwd,"mcpServers":[]});
        let method = if client.session.support.load {
            "session/load"
        } else if client.session.support.version == 2 {
            params["replayFrom"] = json!({"type":"start"});
            "session/resume"
        } else {
            return Err("The adapter does not advertise session/load.".into());
        };
        let mut messages = Messages::default();
        let mut complete = false;
        client.session.call(method, params, 12, |update| {
            if update["sessionUpdate"] == "replay_complete" {
                complete = true;
            }
            if !complete {
                messages.apply(turns, update, true);
            }
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};

    const CHILD: &str = "BACKMUX_HISTORY_TEST_CHILD";
    const ACP_SESSION: &str = "acp:codex-acp:shared:42";

    #[test]
    fn adapter_session_survives_a_matching_native_id() {
        if std::env::var_os(CHILD).is_some() {
            check_catalog();
            return;
        }
        // Keep HOME and the registry override local to this test process.
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let sessions = home.join(".codex/sessions");
        fs::create_dir_all(&sessions).unwrap();
        let meta = json!({"type":"session_meta","payload":{"cwd":home,"id":"shared:42"}});
        let turn =
            json!({"type":"event_msg","payload":{"type":"user_message","message":"Local text"}});
        fs::write(sessions.join("local.jsonl"), format!("{meta}\n{turn}\n")).unwrap();
        let registry = home.join("registry.json");
        fs::write(
            &registry,
            r#"{"agents":[{"id":"codex-acp"},{"id":"unrelated"}]}"#,
        )
        .unwrap();
        let adapter = home.join(".cache/backmux/agents/codex-acp/acp-run");
        fs::create_dir_all(adapter.parent().unwrap()).unwrap();
        fs::write(&adapter, r#"#!/bin/sh
set -eu
read -r init
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true,"sessionCapabilities":{"list":{}}}}}'
read -r request
case "$request" in
  *session/list*)
    echo list >> calls
    echo '{"jsonrpc":"2.0","id":2,"result":{"sessions":[{"sessionId":"shared:42","cwd":"'"$PWD"'"}]}}'
    ;;
  *session/load*shared:42*)
    echo load >> calls
    echo '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"shared:42","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"ACP text"}}}}'
    echo '{"jsonrpc":"2.0","id":2,"result":{}}'
    ;;
esac
"#).unwrap();
        fs::set_permissions(&adapter, fs::Permissions::from_mode(0o700)).unwrap();
        let unrelated = home.join(".cache/backmux/agents/unrelated/acp-run");
        fs::create_dir_all(unrelated.parent().unwrap()).unwrap();
        fs::write(&unrelated, "#!/bin/sh\necho unrelated >> calls\n").unwrap();
        fs::set_permissions(&unrelated, fs::Permissions::from_mode(0o700)).unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "history::adapter::tests::adapter_session_survives_a_matching_native_id",
            ])
            .env(CHILD, "1")
            .env("HOME", &home)
            .env("CODEX_HOME", home.join(".codex"))
            .env("BACKMUX_ACP_REGISTRY_FILE", registry)
            .current_dir(&home)
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(
            fs::read_to_string(home.join("calls")).unwrap(),
            "list\nlist\nlist\nload\n"
        );
    }

    fn check_catalog() {
        let store = std::env::current_dir().unwrap();
        let cancel = CancelPipe::new().unwrap();
        let open = || Catalog::open(&store, &store, &cancel).unwrap();
        let mut local = open();
        local.scan(&store, None, None);
        assert_eq!(local.sessions.len(), 1);
        assert_eq!(local.sessions[0].source, "conversation");
        let mut native = open();
        native.scan_source(&store, Some("codex"), None, Some("conversation"));
        let session = &native.sessions[0];
        assert_eq!(session.id, "codex:shared:42");
        assert_eq!(session.source, "conversation");
        assert_eq!(
            native.page(session, false, 0, 0, 1).unwrap()["messages"][0]["text"],
            "Local text"
        );
        let mut missing = open();
        missing.scan(&store, None, Some("codex:missing"));
        assert!(missing.sessions.is_empty());
        let mut recordings = open();
        recordings.scan_source(&store, None, None, Some("recording"));
        assert!(!store.join("calls").exists());

        let mut all = open();
        all.scan_source(&store, Some("codex"), None, Some("all"));
        assert_eq!(all.sessions.len(), 2);
        let mut explicit = open();
        explicit.scan_source(&store, Some("codex"), None, Some("acp"));
        assert!(explicit.warnings.is_empty(), "{:?}", explicit.warnings);
        assert_eq!(explicit.sessions.len(), 1);
        assert_eq!(explicit.sessions[0].source, "acp");
        assert_eq!(explicit.sessions[0].id, ACP_SESSION);
        let mut restored = open();
        restored.scan(&store, None, Some(ACP_SESSION));
        assert_eq!(restored.sessions.len(), 1);
        let page = restored
            .page(&restored.sessions[0], false, 0, 0, 5)
            .unwrap();
        assert_eq!(page["messages"][0]["text"], "ACP text");
    }
}
