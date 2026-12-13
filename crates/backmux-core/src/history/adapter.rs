//! Read-only ACP clients for registry adapters. The registry describes launch
//! methods. The adapter itself advertises session discovery and replay.
use super::*;
use crate::acp::{
    probe::{spawn_probe_with_policy, CancelPipe, ProbeSandbox},
    probe_io::{read_with_notifications, set_nonblock, write_rpc},
    probe_proc::ProbeGuard,
    protocol::InitializeParams,
};
use crate::ffi_policy::{wrap_c_sandbox_spawner, BmAcpSandboxSpawnFn};
use std::{
    fs::File,
    os::fd::AsRawFd,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

static SPAWNER: OnceLock<BmAcpSandboxSpawnFn> = OnceLock::new();

#[no_mangle]
pub extern "C" fn bm_history_register_spawner(spawn: BmAcpSandboxSpawnFn) {
    let _ = SPAWNER.set(spawn);
}

#[derive(Clone)]
pub(super) struct Launch {
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
}
struct Client {
    stdin: File,
    stdout: File,
    _child: ProbeGuard,
    buf: Vec<u8>,
    id: u64,
    cancel: Arc<CancelPipe>,
    caps: Value,
}
impl Client {
    fn start(catalog: &Catalog, launch: &Launch, cwd: &Path) -> Result<Self, String> {
        let sandbox = ProbeSandbox {
            home: catalog.home.clone(),
            policy_name: None,
            sandbox_mode: catalog.sandboxed.then_some(true),
            spawner: SPAWNER
                .get()
                .map(|f| wrap_c_sandbox_spawner(*f, std::ptr::null_mut())),
            setup_cmd: String::new(),
        };
        let cancel = CancelPipe::new().map_err(|_| "Cannot create ACP pipe.")?;
        let (child, stdin, stdout) = spawn_probe_with_policy(
            &launch.argv,
            &launch.env,
            cwd,
            Some(&sandbox),
            Instant::now() + Duration::from_secs(10),
            &cancel,
        )
        .map_err(|_| "Cannot start the adapter under the current sandbox policy.")?;
        set_nonblock(stdout.as_raw_fd());
        set_nonblock(stdin.as_raw_fd());
        let mut client = Self {
            stdin,
            stdout,
            _child: child,
            buf: vec![],
            id: 0,
            cancel,
            caps: Value::Null,
        };
        let init = client.rpc(
            "initialize",
            json!(InitializeParams::new(
                1,
                "backmux-history",
                env!("CARGO_PKG_VERSION")
            )),
            |_| {},
        )?;
        client.caps = init["agentCapabilities"].clone();
        Ok(client)
    }
    fn rpc(
        &mut self,
        method: &str,
        params: Value,
        notify: impl FnMut(&Value),
    ) -> Result<Value, String> {
        self.id += 1;
        write_rpc(
            &mut self.stdin,
            &json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params}),
        )?;
        let mut msg = read_with_notifications(
            self.stdout.as_raw_fd(),
            &mut self.buf,
            self.id,
            Instant::now() + Duration::from_secs(12),
            &self.cancel,
            notify,
        )
        .map_err(|_| format!("The adapter did not complete {method}."))?;
        msg.get_mut("result")
            .map(Value::take)
            .ok_or_else(|| format!("The adapter refused {method}."))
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
        if !client.caps["sessionCapabilities"]["list"].is_object() {
            return Err("The adapter does not advertise session/list.".into());
        }
        let mut seen = std::collections::HashSet::new();
        let mut params = json!({"cwd":self.cwd});
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                break;
            }
            let page = client.rpc("session/list", params.clone(), |_| {})?;
            for item in page["sessions"]
                .as_array()
                .ok_or("Invalid ACP session list.")?
            {
                let (Some(key), Some(path)) = (item["sessionId"].as_str(), item["cwd"].as_str())
                else {
                    continue;
                };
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
        if client.caps["loadSession"] != true {
            return Err("The adapter does not advertise session/load.".into());
        }
        let params = json!({"sessionId":s.key(),"cwd":s.cwd,"mcpServers":[]});
        client.rpc("session/load", params, |msg| {
            if msg["method"] != "session/update" || msg["params"]["sessionId"] != s.key() {
                return;
            }
            let u = &msg["params"]["update"];
            let role = match u["sessionUpdate"].as_str() {
                Some("user_message_chunk") => "user",
                Some("agent_message_chunk") => "assistant",
                _ => return,
            };
            if let Some(t) = u.pointer("/content/text").and_then(Value::as_str) {
                turns.chunk(role, t)
            }
        })?;
        Ok(())
    }
}
