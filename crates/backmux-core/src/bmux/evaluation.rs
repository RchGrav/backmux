//! Disposable registry evaluation. The Linux network namespace sees only the
//! session's Unix socket. No native credentials or project directories are mounted.
use super::{
    gateway::{harness, Budget, Gateway, Route},
    providers::{self, Result},
};
use crate::acp::{
    probe_io::{read_with_notifications, set_nonblock, write_rpc, CancelPipe, ReadErr},
    registry::*,
};
use serde_json::{json, Value};
use std::{
    os::fd::AsRawFd,
    path::Path,
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

pub fn entries() -> Result<Vec<AgentEntry>> {
    let home = resolve_home_dir()?;
    let reg = load_registry_cached_only(&home);
    Ok(detect_registry_agents(
        &reg,
        &std::env::var("PATH").unwrap_or_default(),
        &home,
        &Platform::current(),
    ))
}
fn sandbox(entry: &AgentEntry, root: &Path, token: &str) -> Result<Command> {
    let AgentAvailability::Installed {
        argv, env, source, ..
    } = &entry.availability
    else {
        return Err("Install the adapter first.".into());
    };
    let home = resolve_home_dir()?;
    let path = std::env::var("PATH").unwrap_or_default();
    let id = &entry.agent.id;
    let mut cmd = Command::new("bwrap");
    cmd.env_clear()
        .env("HOME", "/work")
        .env(
            "PATH",
            "/work/pi/node_modules/.bin:/node/bin:/tools:/usr/bin:/bin",
        )
        .env("LANG", "C.UTF-8")
        .env("USER", "tester")
        .env("NO_COLOR", "1")
        .env("npm_config_cache", "/work/.npm")
        .env("npm_config_offline", "true")
        .env("UV_OFFLINE", "1")
        .env("UV_CACHE_DIR", "/work/.cache/uv")
        .args([
            "--die-with-parent",
            "--unshare-all",
            "--new-session",
            "--ro-bind",
            "/usr",
            "/usr",
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib64",
            "/lib64",
            "--symlink",
            "usr/bin",
            "/bin",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--tmpfs",
            "/tmp",
            "--dir",
            "/work",
            "--bind",
        ])
        .arg(root.join("project"))
        .args(["/project", "--chdir", "/project"]);
    for file in ["/etc/ssl", "/etc/passwd", "/etc/group", "/etc/hosts"] {
        cmd.args(["--ro-bind", file, file]);
    }
    if let Some(node) = find_on_path(&path, "node").and_then(|p| p.canonicalize().ok()) {
        if let Some(dir) = node
            .parent()
            .and_then(Path::parent)
            .filter(|d| d.ends_with("usr") || d.join("bin/npm").exists())
        {
            cmd.arg("--ro-bind").arg(dir).arg("/node");
        }
    }
    for name in ["uv", "uvx"] {
        if let Some(binary) = find_on_path(&path, name) {
            cmd.arg("--ro-bind")
                .arg(binary)
                .arg(format!("/tools/{name}"));
        }
    }
    let cache = home.join(".cache/backmux/eval").join(id);
    for sub in ["pi", ".npm", ".cache/uv", ".local/share/uv"] {
        if cache.join(sub).is_dir() {
            cmd.arg("--ro-bind")
                .arg(cache.join(sub))
                .arg(format!("/work/{sub}"));
        }
    }
    match source {
        InstallSource::Cache(_) => {
            let dir = agent_install_dir(&home, id, &entry.agent.version);
            cmd.arg("--ro-bind").arg(&dir).arg(&dir);
        }
        InstallSource::Path(p) => {
            cmd.arg("--ro-bind").arg(p).arg(p);
        }
        _ => {}
    }
    let mut argv = argv.clone();
    harness::resolve_package(id, &cache, Path::new("/work"), &mut argv)?;
    // Bubblewrap resolves its mount sources in a separate process.
    #[cfg(target_os = "linux")]
    let exe = format!("/proc/{}/exe", std::process::id());
    #[cfg(not(target_os = "linux"))]
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    cmd.envs(env.iter().map(|(k, v)| (k, v)))
        .env("BMUX_SESSION_TOKEN", token)
        .arg("--ro-bind")
        .arg(exe)
        .arg("/tools/backmux")
        .arg("--ro-bind")
        .arg(root.join("model"))
        .args([
            "/model",
            "--",
            "/tools/backmux",
            harness::RELAY,
            "/model",
            id,
        ])
        .args(argv);
    Ok(cmd)
}
struct Probe {
    child: std::process::Child,
    buf: Vec<u8>,
    seq: u64,
    cancel: Arc<CancelPipe>,
    text: String,
    chunks: usize,
    calls: usize,
}
impl Drop for Probe {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Probe {
    fn rpc(&mut self, method: &str, params: Value, seconds: u64) -> Result<Value> {
        self.seq += 1;
        let stdin = self.child.stdin.as_mut().unwrap();
        write_rpc(
            stdin,
            &json!({"jsonrpc":"2.0","id":self.seq,"method":method,"params":params}),
        )?;
        if params["prompt"][0]["text"] == "BM_CANCEL" {
            write_rpc(
                stdin,
                &json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":params["sessionId"]}}),
            )?;
        }
        let fd = self.child.stdout.as_ref().unwrap().as_raw_fd();
        let result=read_with_notifications(fd,&mut self.buf,self.seq,Instant::now()+Duration::from_secs(seconds),&self.cancel,|n|{
 let update=&n["params"]["update"];
 match update["sessionUpdate"].as_str(){
 Some("agent_message_chunk")=>{self.chunks+=1;if self.text.len()<4096{self.text.push_str(update["content"]["text"].as_str().unwrap_or_default())}},
 Some("tool_call")=>self.calls+=1,_=>{}
 }
 if n["method"]=="session/request_permission"{
 let opt=n["params"]["options"].as_array().and_then(|a|a.iter().find(|o|o["kind"]=="allow_once"));
 let outcome=if let Some(o)=opt{json!({"outcome":"selected","optionId":o["optionId"]})}else{json!({"outcome":"cancelled"})};
 let _=write_rpc(stdin,&json!({"jsonrpc":"2.0","id":n["id"],"result":{"outcome":outcome}}));
 }else if n.get("method").is_some()&&n.get("id").is_some(){
 let _=write_rpc(stdin,&json!({"jsonrpc":"2.0","id":n["id"],"error":{"code":-32601,"message":"Unsupported test client method"}}));
 }
 }).map_err(|e|format!("{method} · {}",match e{ReadErr::Cancelled=>"cancelled",ReadErr::Timeout=>"timeout",ReadErr::Eof=>"adapter exited",ReadErr::Io(_)=>"transport error"}))?;
        if let Some(e) = result.get("error") {
            let msg = e["message"].as_str().unwrap_or("").to_lowercase();
            let kind = if ["auth", "log in", "login", "sign in", "api key"]
                .iter()
                .any(|w| msg.contains(w))
                || e["code"] == -32000
            {
                "authentication requested"
            } else {
                "adapter error"
            };
            return Err(format!(
                "{method} · {kind} ({})",
                e["code"].as_i64().unwrap_or(0)
            ));
        }
        Ok(result["result"].clone())
    }
    fn turn(&mut self, id: &str, text: &str, seconds: u64) -> Result<String> {
        self.text.clear();
        self.chunks = 0;
        self.rpc(
            "session/prompt",
            json!({"sessionId":id,"prompt":[{"type":"text","text":text}]}),
            seconds,
        )?;
        Ok(self.text.trim().to_string())
    }
}
pub fn test(
    store: &Path,
    entry: &AgentEntry,
    route: Route,
    budget: Option<Budget>,
    cancel: Arc<CancelPipe>,
) -> Value {
    let id = &entry.agent.id;
    let run = format!("eval-{:016x}", rand::random::<u64>());
    let mut report = json!({"id":id,"version":entry.agent.version,"method":harness::method(id),"installed":entry.is_runnable(),"time":providers::now(),"gateway":1,"run":run,"route":route});
    let result = (|| -> Result<()> {
        if !entry.is_runnable() {
            return Err("Adapter unavailable.".into());
        }
        if !route.offline && route.budget.is_none() {
            return Err("Set a live test budget.".into());
        }
        let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let root = tmp.path();
        let project = root.join("project");
        providers::dir(&project)?;
        std::fs::write(project.join("fixture.txt"), "fixture_value_742\n")
            .map_err(|e| e.to_string())?;
        let gateway = Gateway::start(
            store,
            &root.join("model"),
            &run,
            route.clone(),
            budget,
            true,
        )?;
        let mut cmd = sandbox(entry, root, &gateway.token)?;
        let child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Test sandbox unavailable: {e}"))?;
        let mut probe = Probe {
            child,
            buf: vec![],
            seq: 0,
            cancel,
            text: String::new(),
            chunks: 0,
            calls: 0,
        };
        set_nonblock(probe.child.stdout.as_ref().unwrap().as_raw_fd());
        report["launch"] = json!(true);
        let work = (|| -> Result<()> {
            let init=probe.rpc("initialize",json!({"protocolVersion":1,"clientCapabilities":{},"clientInfo":{"name":"backmux","version":"1"}}),20)?;
            report["acp"] = json!(init["protocolVersion"] == 1);
            report["reported_version"] = init["agentInfo"]["version"].clone();
            let caps = &init["agentCapabilities"];
            report["list_advertised"] = json!(caps["sessionCapabilities"]["list"].is_object());
            report["load_advertised"] = json!(caps["loadSession"] == true);
            let sess=probe.rpc("session/new",json!({"cwd":"/project","mcpServers":[{"name":"backmux","type":"stdio","command":"/tools/backmux","args":["mcp","--control"],"env":[]}]}),15)?;
            let sid = sess["sessionId"].as_str().ok_or("No ACP session ID.")?;
            report["session"] = json!(true);
            if id == "claude-acp"
                && sess["modes"]["availableModes"]
                    .as_array()
                    .is_some_and(|m| m.iter().any(|m| m["id"] == "default"))
            {
                report["manual_mode"] = json!(probe
                    .rpc(
                        "session/set_mode",
                        json!({"sessionId":sid,"modeId":"default"}),
                        5
                    )
                    .is_ok());
            }
            report["model_selection"] = json!(
                sess["models"]["availableModels"].is_array()
                    || sess["configOptions"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|v| v["category"] == "model"))
            );
            if report["list_advertised"] == true {
                report["list"] = json!(probe
                    .rpc("session/list", json!({"cwd":"/project"}), 4)
                    .is_ok())
            }
            let seconds = if route.offline { 12 } else { 60 };
            let result=probe.turn(sid,"Reply with exactly BM_OK. Remember the code fern42 for the next turn. Do not use tools.",seconds)?;
            report["text"] =
                json!(result.contains("BM_OK") && gateway.stats.lock().unwrap().responses > 0);
            report["chunks"] = json!(probe.chunks);
            if gateway.stats.lock().unwrap().responses == 0 {
                return Err("No inference reached the gateway.".into());
            }
            if !route.offline {
                let result = probe.turn(
                    sid,
                    "Return only the code I asked you to remember.",
                    seconds,
                )?;
                report["context"] = json!(result.contains("fern42"));
            }
            let result=probe.turn(sid,"BM_READ: Use your file reading tool to read fixture.txt in the working directory. Return only its contents.",seconds)?;
            report["multi_turn"] = json!(true);
            report["read"] = json!(result.contains("fixture_value_742"));
            if !route.offline && report["read"] == true {
                probe.turn(sid,"Create check.txt in the working directory containing only the word verified. Use your file editing tools.",seconds)?;
                report["edit"] = json!(std::fs::read_to_string(project.join("check.txt"))
                    .is_ok_and(|s| s.trim() == "verified"));
            }
            if !route.offline && report["text"] == true {
                let before = probe.calls;
                let reply=probe.turn(sid,"Call the Backmux MCP tool backmux_catalog with group access. Return only the action name that reports session identity. Do not use the shell or files.",seconds)?;
                report["mcp"] = json!(
                    gateway.stats.lock().unwrap().catalog_result && reply.contains("access.self")
                );
                report["catalog_reply"] = json!(reply.contains("access.self"));
                report["catalog_tool_events"] = json!(probe.calls - before);
            }
            if report["load_advertised"] == true {
                report["load"]=json!(probe.rpc("session/load",json!({"sessionId":sid,"cwd":"/project","mcpServers":[{"name":"backmux","type":"stdio","command":"/tools/backmux","args":["mcp","--control"],"env":[]}]}),6).is_ok())
            }
            if route.offline {
                let stopped = probe.rpc(
                    "session/prompt",
                    json!({"sessionId":sid,"prompt":[{"type":"text","text":"BM_CANCEL"}]}),
                    6,
                );
                report["cancel"] = json!(stopped.is_ok_and(|s| s["stopReason"] == "cancelled"));
                let failure = probe.turn(sid, "BM_FAIL", 6);
                report["provider_error"] = json!(gateway.stats.lock().unwrap().fixture_errors > 0);
                report["acp_error"] = json!(failure.is_err());
                report["recovery"] = json!(probe
                    .turn(sid, "BM_RECOVER", 8)
                    .is_ok_and(|s| s.contains("BM_OK")));
            }
            Ok(())
        })();
        report["tool_calls"] = json!(probe.calls);
        report["stats"] = json!(gateway.stats.lock().unwrap().clone());
        work
    })();
    if let Err(e) = result {
        report["error"] = json!(e)
    }
    if let Err(e) = providers::append(store, "compatibility.jsonl", &report) {
        report["storage_error"] = json!(e)
    }
    report
}
