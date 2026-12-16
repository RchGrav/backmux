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
                    name,
                    key,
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
