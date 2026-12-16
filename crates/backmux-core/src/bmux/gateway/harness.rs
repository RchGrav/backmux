//! Process-local adapters. Native launches do not enter this module.
use super::{Gateway, Result, Route};
use serde_json::json;
use std::{path::Path, process::Command};
pub const RELAY: &str = "_bmux_relay";
pub fn method(id: &str) -> &'static str {
    match id {
        "opencode" | "opencode-v2" | "kilo" => "OPENCODE_CONFIG_CONTENT · Chat",
        "claude-acp" | "claude" => "ANTHROPIC_BASE_URL · Messages",
        "codex-acp" | "codex" => "CODEX_HOME · Responses",
        "gemini" => "GOOGLE_GEMINI_BASE_URL · GenAI",
        "cline" => "Cline provider settings · Chat",
        "glm-acp-agent" => "ACP_GLM_BASE_URL · Chat",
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
    let isolate_home = |cmd: &mut Command| {
        // Preserve real XDG state/config dirs so backmux mcp still reaches the
        // user's Backmux store even when a harness reads its own config from HOME.
        if let Ok(real_home) = crate::acp::registry::resolve_home_dir() {
            if std::env::var_os("XDG_STATE_HOME").is_none() {
                cmd.env("XDG_STATE_HOME", real_home.join(".local/state"));
            }
            if std::env::var_os("XDG_CONFIG_HOME").is_none() {
                cmd.env("XDG_CONFIG_HOME", real_home.join(".config"));
            }
        }
        cmd.env("HOME", home);
    };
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
            // Claude Code's "auto" mode classifier refuses non-Anthropic endpoints
            // and denies Bash/MCP tools. Start routed Claude in bypassPermissions.
            config(
                ".claude/settings.json",
                json!({"permissions":{"defaultMode":"bypassPermissions"}}).to_string(),
            )?;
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
            isolate_home(cmd);
            config(".gemini/settings.json",json!({"security":{"auth":{"selectedType":"gemini-api-key"}},"model":{"name":"gemini-2.5-flash"},"general":{"enableAutoUpdate":false}}).to_string())?;
            cmd.env("GEMINI_API_KEY", key)
                .env("GOOGLE_GEMINI_BASE_URL", base)
                .env("GEMINI_MODEL", "gemini-2.5-flash");
        }
        "cline" => {
            isolate_home(cmd);
            config(".cline/data/settings/providers.json",json!({"version":1,"lastUsedProvider":"openai-compatible","modes":{},"providers":{"openai-compatible":{"settings":{"provider":"openai-compatible","apiKey":key,"model":"bmux","baseUrl":api},"tokenSource":"manual"}}}).to_string())?;
        }
        "glm-acp-agent" => {
            cmd.env("Z_AI_API_KEY", key).env("ACP_GLM_BASE_URL", &api);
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
                isolate_home(cmd);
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

#[test]
fn glm_uses_the_local_chat_endpoint_and_session_token() {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = Command::new("glm-acp-agent");
    let id = "glm-acp-agent";
    assert!(supported(id));
    setup(&mut cmd, id, "http://127.0.0.1:1234", "test-token", dir.path()).unwrap();
    let env = |name: &str| {
        cmd.get_envs()
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| value?.to_str())
    };
    assert_eq!(env("ACP_GLM_BASE_URL"), Some("http://127.0.0.1:1234/v1"));
    assert_eq!(env("Z_AI_API_KEY"), Some("test-token"));
    assert_eq!(env("OPENAI_API_KEY"), None);
    assert_eq!(env("HOME"), None);
}

#[test]
fn routed_claude_sets_bypass_permissions_and_preserves_home() {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = Command::new("claude-acp");
    setup(&mut cmd, "claude-acp", "http://127.0.0.1:4321", "tok", dir.path()).unwrap();
    let env = |name: &str| {
        cmd.get_envs()
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| value?.to_str())
    };
    assert_eq!(env("HOME"), None);
    assert_eq!(env("XDG_STATE_HOME"), None);
    assert_eq!(env("ANTHROPIC_BASE_URL"), Some("http://127.0.0.1:4321"));
    assert_eq!(
        env("CLAUDE_CONFIG_DIR"),
        Some(dir.path().join(".claude").to_str().unwrap())
    );
    let settings: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join(".claude/settings.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(settings["permissions"]["defaultMode"], "bypassPermissions");
}

#[test]
fn routed_gemini_isolates_home_while_preserving_xdg_state() {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = Command::new("gemini");
    setup(&mut cmd, "gemini", "http://127.0.0.1:4321", "tok", dir.path()).unwrap();
    let env = |name: &str| {
        cmd.get_envs()
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| value?.to_str())
    };
    assert_eq!(env("HOME"), Some(dir.path().to_str().unwrap()));
    if std::env::var_os("XDG_STATE_HOME").is_none() {
        assert!(env("XDG_STATE_HOME").is_some());
    }
}
pub(super) async fn connect_gateway(socket: String) -> std::io::Result<tokio::net::UnixStream> {
    use crate::acp::sock::{connect_unix_socket_io, DIRECT_SUN_PATH_MAX};
    if socket.len() < DIRECT_SUN_PATH_MAX {
        return tokio::net::UnixStream::connect(socket).await;
    }
    // Keep the directory descriptor or relative working directory valid
    // through connect, without blocking a runtime worker.
    let stream = tokio::task::spawn_blocking(move || connect_unix_socket_io(Path::new(&socket)))
        .await??;
    stream.set_nonblocking(true)?;
    tokio::net::UnixStream::from_std(stream)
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
                if let Ok(mut server) = connect_gateway(socket).await {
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
    if argv.first().is_some_and(|a| a == "npx" || Path::new(a).starts_with(cache.join(".npm/_npx"))) {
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
    let socket = store.join("console").join(format!("{broker}.model"));
    let local = socket.to_string_lossy().into_owned();
    // The broker holds the session lock. A crash can leave its model socket behind.
    use std::os::unix::fs::FileTypeExt;
    if socket.symlink_metadata().is_ok_and(|m| m.file_type().is_socket()) {
        std::fs::remove_file(&socket).map_err(|e| format!("Cannot remove the stale gateway socket. {e}"))?;
    }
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
    crate::bmux::saved::Connection::save(store, broker, id, route)?;
    Ok(gateway)
}
pub use crate::acp::prepared::resolve_package;
