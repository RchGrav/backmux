//! The adapter's negotiated session methods and foreground lifecycle.
//! The broker's durable replay is independent of the adapter's history.
use serde_json::{json, Value};

#[derive(Default, Clone, Copy, Debug)]
pub(crate) struct Support {
    pub version: u32,
    pub list: bool,
    pub load: bool,
    pub resume: bool,
    pub close: bool,
    pub stdio: bool,
    pub mcp: super::protocol::McpNamespace,
}

impl Support {
    pub fn from_init(result: &Value) -> Result<Self, String> {
        let version = match result["protocolVersion"].as_u64() {
            Some(v @ (1 | 2)) => v as u32,
            Some(v) => return Err(format!("Unsupported ACP protocol version {v}.")),
            None => return Err("The agent returned no valid ACP protocolVersion.".into()),
        };
        // Before the preview protocol, some adapters returned v1 fields with
        // protocolVersion 2. Require the session marker for preview agents.
        let preview =
            version == 2 && (result["info"].is_object() || result["capabilities"].is_object());
        let session_caps = &result["capabilities"]["session"];
        if preview && !session_caps.is_object() {
            return Err("The ACP agent does not advertise session support.".into());
        }
        let caps = &result["agentCapabilities"];
        let session = &caps["sessionCapabilities"];
        let supports = |name: &str| version == 2 || session[name].is_object();
        Ok(Self {
            version,
            list: supports("list"),
            load: version == 1 && caps["loadSession"] == true,
            resume: supports("resume"),
            close: supports("close"),
            mcp: super::protocol::McpNamespace::from_init(result),
            stdio: !preview || session_caps["mcp"]["stdio"].is_object(),
        })
    }

    pub fn recovery_methods(self) -> impl Iterator<Item = &'static str> {
        self.resume
            .then_some("session/resume")
            .into_iter()
            .chain(self.load.then_some("session/load"))
    }
}

/// Validate the session list before clients use IDs or forward a cursor.
pub(crate) fn session_page(page: &Value) -> Result<&[Value], &'static str> {
    const INVALID: &str = "The harness returned an invalid session/list page.";
    let sessions = page["sessions"].as_array().ok_or(INVALID)?;
    if !sessions
        .iter()
        .all(|s| s["sessionId"].as_str().is_some_and(|id| !id.is_empty()) && s["cwd"].is_string())
        || !(page["nextCursor"].is_null() || page["nextCursor"].is_string())
    {
        return Err(INVALID);
    }
    Ok(sessions)
}

/// Keep the entire snapshot, including background task IDs, for late joiners.
/// An unfamiliar state is busy until the adapter confirms idle.
#[derive(Default, Clone, Debug)]
pub(crate) struct Foreground {
    snapshot: Option<Value>,
}

#[derive(PartialEq, Eq, Debug)]
pub(crate) enum Transition {
    Started,
    Ended,
    Unchanged,
}

impl Foreground {
    pub fn state(&self) -> Option<&str> {
        self.snapshot.as_ref()?.get("state")?.as_str()
    }

    pub fn background_count(&self) -> usize {
        self.snapshot
            .as_ref()
            .and_then(|s| s["background"].as_array())
            .map_or(0, Vec::len)
    }

    pub fn busy(&self) -> bool {
        self.snapshot.as_ref().is_some_and(|v| v["state"] != "idle")
    }

    pub fn snapshot(&self) -> Value {
        self.snapshot
            .clone()
            .unwrap_or_else(|| json!({"sessionUpdate": "state_update", "state": "idle"}))
    }

    pub fn apply(&mut self, update: &Value) -> Transition {
        if update["sessionUpdate"] != "state_update" || !update["state"].is_string() {
            return Transition::Unchanged;
        }
        let was_busy = self.busy();
        self.snapshot = Some(update.clone());
        match (was_busy, self.busy()) {
            (false, true) => Transition::Started,
            (true, false) => Transition::Ended,
            _ => Transition::Unchanged,
        }
    }
}

/// Synchronous callers wait for both insertion and the end of foreground
/// work in v2. They can arrive in either order. A v1 reply is itself final.
#[derive(Default)]
pub(crate) struct PromptProgress {
    foreground: Foreground,
    accepted: bool,
    finished: Option<Value>,
}

impl PromptProgress {
    pub fn on_update(&mut self, update: &Value) -> Option<Value> {
        if self.foreground.apply(update) == Transition::Ended {
            self.finished = Some(update.clone());
        }
        self.take_result()
    }

    pub fn on_response(&mut self, version: u32, result: Value) -> Option<Value> {
        // Some pre-preview adapters return a v1 stopReason even on a v2 connection.
        if version < 2 || !result["messageId"].is_string() {
            return Some(result);
        }
        self.accepted = true;
        self.take_result()
    }

    fn take_result(&mut self) -> Option<Value> {
        if self.accepted {
            self.finished.take()
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_prefers_resume_and_only_uses_advertised_v1_methods() {
        let methods = |result: Value| {
            Support::from_init(&result)
                .unwrap()
                .recovery_methods()
                .collect::<Vec<_>>()
        };
        assert_eq!(methods(json!({"protocolVersion": 1})), Vec::<&str>::new());
        assert_eq!(
            methods(json!({"protocolVersion": 1, "agentCapabilities": {
                "loadSession": true, "sessionCapabilities": {"resume": {}, "close": null}
            }})),
            ["session/resume", "session/load"]
        );
        assert_eq!(methods(json!({"protocolVersion": 2})), ["session/resume"]);
        for v in [
            json!(null),
            json!("2"),
            json!(4294967297_u64),
            json!(3),
            json!(0),
        ] {
            assert!(Support::from_init(&json!({"protocolVersion": v})).is_err());
        }
    }

    #[test]
    fn explicit_session_and_stdio_capabilities_in_the_preview() {
        let support =
            |caps: Value| Support::from_init(&json!({"protocolVersion":2,"capabilities":caps}));
        assert!(support(json!({})).is_err());
        assert!(!support(json!({"session":{}})).unwrap().stdio);
        assert!(
            support(json!({"session":{"mcp":{"stdio":{}}}}))
                .unwrap()
                .stdio
        );
        assert!(
            Support::from_init(&json!({"protocolVersion":1}))
                .unwrap()
                .stdio
        );
    }

    #[test]
    fn distinguish_empty_session_lists_from_malformed_results() {
        assert!(session_page(&json!({"sessions":[]})).unwrap().is_empty());
        for bad in [
            json!({}),
            json!({"sessions":[{"sessionId":""}]}),
            json!({"sessions":[{"sessionId":"a","cwd":7}]}),
            json!({"sessions":[],"nextCursor":1}),
        ] {
            assert!(session_page(&bad).is_err());
        }
    }

    #[test]
    fn idle_snapshots_are_idempotent_and_unknown_is_busy() {
        let mut state = Foreground::default();
        let idle = json!({"sessionUpdate":"state_update","state":"idle","background":[{"type":"terminal","terminalId":"T"}]});
        assert_eq!(state.apply(&idle), Transition::Unchanged);
        assert!(!state.busy());
        let active = |s| json!({"sessionUpdate":"state_update","state":s});
        assert_eq!(state.apply(&active("unknown")), Transition::Started);
        assert_eq!(state.apply(&active("_future")), Transition::Unchanged);
        assert_eq!(
            state.apply(&active("requires_action")),
            Transition::Unchanged
        );
        assert!(state.busy());
        assert_eq!(state.apply(&idle), Transition::Ended);
        assert_eq!(state.apply(&idle), Transition::Unchanged);
        assert_eq!(state.snapshot(), idle);
    }

    #[test]
    fn acknowledgements_do_not_finish_work_and_idle_alone_does_not_accept_it() {
        let ack = json!({"messageId":"user-1"});
        let busy = json!({"sessionUpdate":"state_update","state":"running"});
        let idle = json!({"sessionUpdate":"state_update","state":"idle","stopReason":"cancelled"});
        let mut prompt = PromptProgress::default();
        assert!(prompt.on_update(&idle).is_none());
        assert!(prompt.on_response(2, ack.clone()).is_none());
        assert!(prompt.on_update(&busy).is_none());
        assert_eq!(prompt.on_update(&idle), Some(idle.clone()));
        let mut prompt = PromptProgress::default();
        assert!(prompt.on_update(&busy).is_none());
        assert!(prompt.on_update(&idle).is_none());
        assert_eq!(prompt.on_response(2, ack), Some(idle));
    }
}
