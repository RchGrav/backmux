//! Process-local adapters. Native launches do not enter this module.
use super::{Gateway, Result, Route};
use serde_json::{json, Value};
use std::{path::Path, process::Command};
pub const RELAY: &str = "_bmux_relay";
pub fn method(id: &str) -> &'static str {
    match id {
        "opencode" | "opencode-v2" | "kilo" => "OPENCODE_CONFIG_CONTENT · Chat",
        "claude-acp" | "claude" => "ANTHROPIC_BASE_URL · Messages",
        "codex-acp" | "codex" => "CODEX_HOME · Responses",
        "gemini" => "GOOGLE_GEMINI_BASE_URL · GenAI",
        "cline" => "Cline provider settings · Chat",
        "qwen-code" => "OPENAI_BASE_URL · Chat",
        "goose" => "GOOSE_PROVIDER · Chat",
        "pi-acp" => "PI_CODING_AGENT_DIR · Chat",
        "kimi" => "KIMI_CONFIG_FILE · Chat",
        "fast-agent" => "FAST_AGENT_MODEL · Chat",
        "sigit" | "deepagents" | "crow-cli" | "vtcode" | "mistral-vibe" | "stakpak"
        | "corust-agent" | "harn" | "dimcode" | "autohand" => "OpenAI environment · experimental",
        _ => "No verified route",
    }
}
pub fn supported(id: &str) -> bool {
    method(id) != "No verified route"
}
fn setup(cmd: &mut Command, id: &str, base: &str, key: &str, home: &Path) -> Result<()> {
    let api = format!("{base}/v1");
    let config = |file: &str, content: String| -> Result<()> {
        let p = home.join(file);
        std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(p, content).map_err(|e| e.to_string())
    };
    cmd.env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_STATE_HOME", home.join(".local/state"))
        .env("XDG_CACHE_HOME", home.join(".cache"));
    match id {
        "opencode" | "opencode-v2" | "kilo" => {
            let cfg = json!({"enabled_providers":["backmux"],"model":"backmux/bmux","small_model":"backmux/bmux","autoupdate":false,
 "provider":{"backmux":{"npm":"@ai-sdk/openai-compatible","name":"Backmux","options":{"baseURL":api,"apiKey":key},"models":{"bmux":{"name":"Backmux","tool_call":true,"limit":{"context":128000,"output":8192}}}}}});
            cmd.env("OPENCODE_CONFIG_CONTENT", cfg.to_string())
                .env("OPENCODE_DISABLE_AUTOUPDATE", "1")
                .env("OPENCODE_DISABLE_MODELS_FETCH", "1")
                .env("OPENCODE_DISABLE_DEFAULT_PLUGINS", "1")
                .env("KILO_CONFIG_CONTENT", cfg.to_string());
        }
        "claude-acp" | "claude" => {
            cmd.env("CLAUDE_CONFIG_DIR", home.join(".claude"))
                .env("ANTHROPIC_BASE_URL", base)
                .env("ANTHROPIC_AUTH_TOKEN", key)
                .env("ANTHROPIC_API_KEY", key)
                .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
                .env("DISABLE_AUTOUPDATER", "1");
        }
        "codex-acp" | "codex" => {
            config(
                ".codex/config.toml",
                format!(
                    r#"model_provider = "backmux"
model = "gpt-5.4"
model_reasoning_effort = "low"
[model_providers.backmux]
name = "Backmux"
base_url = "{api}"
env_key = "BACKMUX_LOCAL_KEY"
wire_api = "responses"
request_max_retries = 0
stream_max_retries = 0
"#
                ),
            )?;
            cmd.env("CODEX_HOME", home.join(".codex"))
                .env("BACKMUX_LOCAL_KEY", key)
                .env("OPENAI_API_KEY", key)
                .env("OPENAI_BASE_URL", &api);
        }
        "gemini" => {
            config(".gemini/settings.json",json!({"security":{"auth":{"selectedType":"gemini-api-key"}},"model":{"name":"gemini-2.5-flash"},"general":{"enableAutoUpdate":false}}).to_string())?;
            cmd.env("GEMINI_API_KEY", key)
                .env("GOOGLE_GEMINI_BASE_URL", base)
                .env("GEMINI_MODEL", "gemini-2.5-flash");
        }
        "cline" => {
            config(".cline/data/settings/providers.json",json!({"version":1,"lastUsedProvider":"openai-compatible","modes":{},"providers":{"openai-compatible":{"settings":{"provider":"openai-compatible","apiKey":key,"model":"bmux","baseUrl":api},"tokenSource":"manual"}}}).to_string())?;
        }
        "pi-acp" => {
            config(".pi/agent/models.json",json!({"providers":{"backmux":{"baseUrl":api,"api":"openai-completions","apiKey":key,"models":[{"id":"bmux","name":"Backmux","contextWindow":128000,"maxTokens":8192}]}}}).to_string())?;
            config(
                ".pi/agent/settings.json",
                json!({"defaultProvider":"backmux","defaultModel":"bmux"}).to_string(),
            )?;
            cmd.env("PI_CODING_AGENT_DIR", home.join(".pi/agent"));
        }
        _ => {
            cmd.env("OPENAI_BASE_URL", &api)
                .env("OPENAI_API_BASE", &api)
                .env("OPENAI_HOST", base)
                .env("OPENAI_API_KEY", key)
                .env("OPENAI_MODEL", "gpt-4o-mini")
                .env("OPENAI_MODEL_NAME", "gpt-4o-mini");
            if id == "goose" {
                cmd.env("GOOSE_PROVIDER", "openai")
                    .env("GOOSE_MODEL", "gpt-4o-mini")
                    .env("GOOSE_DISABLE_KEYRING", "1");
            }
            if id == "fast-agent" {
                cmd.env("FAST_AGENT_MODEL", "openai.gpt-4o-mini");
            }
            if id == "qwen-code" {
                config(".qwen/settings.json",json!({"security":{"auth":{"selectedType":"openai"}},"model":{"name":"gpt-4o-mini"}}).to_string())?;
            }
            if id == "kimi" {
                config("kimi.toml",format!("[providers.backmux]\ntype = \"openai_legacy\"\nbase_url = \"{api}\"\napi_key = \"{key}\"\n[models.bmux]\nprovider = \"backmux\"\nmodel = \"gpt-4o-mini\"\nmax_context_size = 128000\n"))?;
                cmd.env("KIMI_CONFIG_FILE", home.join("kimi.toml"))
                    .env("KIMI_MODEL", "bmux");
            }
        }
    }
    Ok(())
}
pub fn relay(args: &[String]) -> Result<i32> {
    let [socket, id, exe, rest @ ..] = args else {
        return Err("Missing relay parameters.".into());
    };
    let token = std::env::var("BMUX_SESSION_TOKEN").map_err(|_| "Missing local token.")?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let _scope = runtime.enter();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let base = format!(
        "http://{}",
        listener.local_addr().map_err(|e| e.to_string())?
    );
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let listener = tokio::net::TcpListener::from_std(listener).map_err(|e| e.to_string())?;
    let socket = socket.clone();
    runtime.spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let socket = socket.clone();
            tokio::spawn(async move {
                if let Ok(mut server) = tokio::net::UnixStream::connect(socket).await {
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
                }
            });
        }
    });
    let home = tempfile::Builder::new()
        .prefix("bmux-session-")
        .tempdir()
        .map_err(|e| e.to_string())?;
    let mut cmd = Command::new(exe);
    cmd.args(rest);
    for (key, _) in std::env::vars_os() {
        let k = key.to_string_lossy();
        if k.ends_with("_API_KEY")
            || k.ends_with("_AUTH_TOKEN")
            || k.ends_with("_BASE_URL")
            || k == "BMUX_SESSION_TOKEN"
        {
            cmd.env_remove(key);
        }
    }
    if let Some(path) = std::env::var_os("BMUX_NODE_PATH") {
        cmd.env(
            "PATH",
            format!(
                "{}:{}",
                path.to_string_lossy(),
                std::env::var("PATH").unwrap_or_default()
            ),
        );
    }
    setup(&mut cmd, id, &base, &token, home.path())?;
    #[cfg(target_os = "linux")]
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    let status = cmd
        .status()
        .map_err(|e| format!("Cannot start {id}: {e}"))?;
    Ok(status.code().unwrap_or(1))
}
pub fn attach(
    store: &Path,
    broker: &str,
    id: &str,
    backmux_bin: Option<&str>,
    bridge: Option<&str>,
    route: Route,
    argv: &mut Vec<String>,
    env: &mut Vec<(String, String)>,
) -> Result<Gateway> {
    if !supported(id) {
        return Err(
            "No provider configuration for this harness. Use native authentication.".into(),
        );
    }
    use crate::acp::registry::{find_on_path, resolve_home_dir};
    let cache = resolve_home_dir()?.join(".cache/backmux/eval").join(id);
    if argv.first().is_some_and(|a| a == "npx") {
        let node = find_on_path(&std::env::var("PATH").unwrap_or_default(), "node")
            .and_then(|p| p.canonicalize().ok())
            .ok_or("Install Node.js for this adapter.")?;
        let mut path = node.parent().unwrap().display().to_string();
        if id == "pi-acp" {
            path = format!("{}/pi/node_modules/.bin:{path}", cache.display())
        }
        env.push(("BMUX_NODE_PATH".into(), path));
    }
    resolve_package(id, &cache, &cache, argv)?;
    let host = bridge
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| store.join("console"));
    let socket = host.join(format!("{broker}.model"));
    let local = if bridge.is_some() && cfg!(target_os = "linux") {
        format!("/tmp/.backmux-mcp/{broker}.model")
    } else {
        socket.to_string_lossy().into_owned()
    };
    let gateway = Gateway::start(store, &socket, broker, route.clone(), None, false)?;
    let exe = backmux_bin.ok_or("Missing local Backmux executable.")?;
    argv.splice(
        0..0,
        [
            exe.to_string(),
            RELAY.into(),
            local,
            id.into(),
        ],
    );
    env.push(("BMUX_SESSION_TOKEN".into(), gateway.token.clone()));
    super::providers::write(
        &store
            .join("inference/connections")
            .join(format!("{broker}.json")),
        &json!({"session":broker,"agent":id,"route":route,"time":super::providers::now()}),
    )?;
    Ok(gateway)
}
pub fn resolve_package(id: &str, cache: &Path, mount: &Path, argv: &mut Vec<String>) -> Result<()> {
    if argv.is_empty() {
        return Err("The registry entry has no command.".into());
    }
    if argv[0] == "npx" {
        let (pkg, pin) = argv
            .get(3)
            .ok_or("Missing package.")?
            .rsplit_once('@')
            .ok_or("Expected pinned package.")?;
        let mut target = None;
        for dir in std::fs::read_dir(cache.join(".npm/_npx"))
            .into_iter()
            .flatten()
            .flatten()
        {
            let package = dir.path().join("node_modules").join(pkg);
            let Some(meta) = std::fs::read(package.join("package.json"))
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            else {
                continue;
            };
            if meta["version"] != pin {
                continue;
            }
            let Some(bins) = meta["bin"].as_object() else {
                continue;
            };
            let default = pkg.rsplit('/').next().unwrap();
            if let Some(bin) = bins
                .get(default)
                .or_else(|| bins.values().next())
                .and_then(|v| v.as_str())
            {
                target = Some(
                    mount
                        .join(package.strip_prefix(&cache).unwrap())
                        .join(bin)
                        .to_string_lossy()
                        .into_owned(),
                );
                break;
            }
        }
        argv.splice(
            0..4,
            [target.ok_or("Prepare the pinned npm package before testing offline.")?],
        );
    }
    if matches!(id, "minion-code" | "fast-agent") {
        let exe = if id == "minion-code" {
            "minion-code"
        } else {
            "fast-agent-acp"
        };
        let dir = cache.join(".cache/uv/archive-v0");
        let path = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|d| d.path().join("bin").join(exe))
            .find(|p| p.is_file())
            .ok_or("Prepare the pinned uv package before testing offline.")?;
        *argv = vec![
            mount
                .join(path.strip_prefix(&cache).unwrap())
                .to_string_lossy()
                .into_owned(),
            if id == "minion-code" {
                "acp".into()
            } else {
                "-x".into()
            },
        ];
    }
    Ok(())
}
