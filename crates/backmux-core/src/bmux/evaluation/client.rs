//! A disposable ACP connection has its own adapter process and temporary home.
use super::*;
use crate::acp::{
    auth::{parse_auth_methods, parse_auth_status_result, supports_auth_status},
    config::ConfigOptions,
    lifecycle::session_page,
    messages::Answer,
    probe::SignInState,
    probe_session::{Scope, Session},
};
use std::{
    collections::HashSet,
    os::fd::OwnedFd,
    process::{Child, Stdio},
};

pub(super) struct Client {
    child: Child,
    pub session: Session,
    pub calls: usize,
    pub chunks: usize,
}

#[derive(Default)]
struct Observation {
    calls: HashSet<String>,
    answer: Answer,
    chunks: usize,
    complete: bool,
}

impl Observation {
    fn observe(&mut self, update: &Value) {
        if update["sessionUpdate"] == "replay_complete" {
            self.complete = true;
        }
        if self.complete {
            return;
        }
        if self.answer.update(update, 16 * 1024) && update["sessionUpdate"] == "agent_message_chunk"
        {
            self.chunks += 1;
        }
        if let Some(id) = update["toolCallId"].as_str().filter(|id| id.len() < 256) {
            if self.calls.len() < 1024 {
                self.calls.insert(id.to_owned());
            }
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Client {
    pub fn start(
        entry: &AgentEntry,
        root: &Path,
        token: &str,
        cancel: Arc<CancelPipe>,
    ) -> Result<Self> {
        if cancel.is_cancelled() {
            return Err("Cancelled.".into());
        }
        let mut child = super::super::test_sandbox::sandbox(entry, root, token)?
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Test sandbox unavailable. {e}"))?;
        let input = OwnedFd::from(child.stdin.take().unwrap()).into();
        let output = OwnedFd::from(child.stdout.take().unwrap()).into();
        let session = Session::new(input, output, cancel, Scope::IsolatedTest);
        Ok(Self {
            child,
            session,
            calls: 0,
            chunks: 0,
        })
    }

    pub fn initialize(&mut self, report: &mut Value) -> Result<()> {
        let init = self.session.initialize(20)?;
        let support = self.session.support;
        report["acp"] = json!(true);
        report["protocol_version"] = json!(support.version);
        let info = init.get("info").unwrap_or(&init["agentInfo"]);
        report["reported_version"] = json!(info["version"]
            .as_str()
            .filter(|s| s.len() <= 128 && !s.contains(char::is_control)));
        report["list_advertised"] = json!(support.list);
        report["load_advertised"] = json!(support.load);
        report["resume_advertised"] = json!(support.resume);
        report["mcp_stdio"] = json!(support.stdio);
        let methods = parse_auth_methods(&init);
        report["auth_methods"] = json!(methods
            .iter()
            .map(|m| match m.kind.as_str() {
                "agent" | "terminal" | "env_var" => m.kind.as_str(),
                _ => "other",
            })
            .collect::<Vec<_>>());
        if supports_auth_status(&init) {
            let status = self.session.call("auth/status", json!({}), 5, |_| {});
            let state = status
                .as_ref()
                .ok()
                .and_then(|s| parse_auth_status_result(s, &methods));
            report["auth_status"] = json!(match state {
                Some(SignInState::SignedIn) => "authenticated",
                Some(SignInState::SignedOut { .. }) => "unauthenticated",
                Some(SignInState::NotRequired) => "not_required",
                _ => "unknown",
            });
            if let Err(e) = status {
                report["auth_status_error"] = json!(e);
            }
        }
        Ok(())
    }

    fn environment(&self) -> Value {
        let servers = if self.session.support.stdio {
            json!([{"name":"backmux","type":"stdio","command":"/tools/backmux","args":["mcp","--control"],"env":[]}])
        } else {
            json!([])
        };
        json!({"cwd":"/project","mcpServers":servers})
    }

    pub fn create(&mut self, id: &str, report: &mut Value) -> Result<String> {
        let sess = self
            .session
            .call("session/new", self.environment(), 15, |_| {})?;
        let sid = sess["sessionId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("No ACP session ID.")?;
        report["session"] = json!(true);
        let mut config = ConfigOptions::default();
        config.replace_from_result(&sess);
        report["model_selection"] = json!(config
            .list()
            .iter()
            .any(|c| c.category.as_deref() == Some("model") && !c.values.is_empty()));
        if id == "claude-acp"
            && sess["modes"]["availableModes"]
                .as_array()
                .is_some_and(|m| m.iter().any(|m| m["id"] == "default"))
        {
            report["manual_mode"] = json!(self
                .session
                .call(
                    "session/set_mode",
                    json!({"sessionId":sid,"modeId":"default"}),
                    5,
                    |_| {}
                )
                .is_ok());
        }
        Ok(sid.to_owned())
    }

    pub fn discover(&mut self, sid: &str, report: &mut Value) {
        if !self.session.support.list {
            return;
        }
        let page = self
            .session
            .call("session/list", json!({"cwd":"/project"}), 5, |_| {})
            .and_then(|v| {
                session_page(&v)
                    .map(|rows| rows.iter().any(|s| s["sessionId"] == sid))
                    .map_err(String::from)
            });
        report["list"] = json!(page.is_ok());
        match page {
            Ok(found) => report["list_contains_session"] = json!(found),
            Err(e) => report["list_error"] = json!(e),
        }
    }

    pub fn turn(&mut self, sid: &str, text: &str, seconds: u64) -> Result<String> {
        let mut output = Observation::default();
        let result = self
            .session
            .prompt(sid, text, seconds, None, |u| output.observe(u));
        self.chunks = output.chunks;
        self.calls += output.calls.len();
        let outcome = result?;
        if !outcome["error"].is_null() || outcome["stopReason"] == "error" {
            return Err("The adapter reported a failed turn.".into());
        }
        Ok(output.answer.text().trim().to_owned())
    }

    pub fn restore(&mut self, sid: &str, report: &mut Value) {
        for method in self.session.support.recovery_methods() {
            let key = method.trim_start_matches("session/");
            let mut params = self.environment();
            params["sessionId"] = json!(sid);
            let preview = self.session.support.version == 2;
            if preview {
                params["replayFrom"] = json!({"type":"start"});
            }
            let mut history = Observation::default();
            let result = self
                .session
                .call(method, params, 8, |u| history.observe(u))
                .and_then(|r| {
                    if r.is_object() && (r["sessionId"].is_null() || r["sessionId"] == sid) {
                        Ok(())
                    } else {
                        Err(format!("{method} · invalid result"))
                    }
                });
            report[key] = json!(result.is_ok());
            if let Err(e) = result {
                report[format!("{key}_error")] = json!(e);
            } else if preview || method == "session/load" {
                report["replayed_text"] = json!(history.answer.text().contains("BM_OK"));
                if preview {
                    report["replay_complete"] = json!(history.complete);
                }
            }
        }
    }
}
