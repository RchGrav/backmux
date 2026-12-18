//! Process-local adapters. Native launches do not enter this module.
use super::{Gateway, Result, Route};
use serde_json::json;
use std::{path::Path, process::Command};
mod dimcode;
pub const RELAY: &str = "_bmux_relay";
pub(crate) const MINION_VOCAB: &str = "fb374d419588a4632f3f557e76b4b70aebbca790";
/// Whether Backmux has a verified local-proxy adapter for a harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxySupport {
    /// End-to-end verified through Backmux's local loopback proxy (`_bmux_relay`).
    Verified,
    /// Experimental env/config hook present, but live proxy routing currently fails or is unproven.
    Unverified,
    /// Harness runs directly with its own login/config; no Backmux proxy adapter exists.
    DirectOnly,
}

pub fn proxy_support(id: &str) -> ProxySupport {
    match id {
        "opencode" | "opencode-v2" | "kilo" | "claude-acp" | "claude" | "codex-acp" | "codex"
        | "gemini" | "qwen-code" | "goose" | "pi-acp" | "fast-agent" | "sigit" | "vtcode" | "cline"
        | "dirac" | "github-copilot-cli" | "kimi-code" | "autohand" | "crow-cli" | "mistral-vibe"
        | "minion-code" | "dimcode" | "glm-acp-agent" => ProxySupport::Verified,
        "kimi" | "deepagents" | "stakpak" | "corust-agent" | "harn" => ProxySupport::Unverified,
        _ => ProxySupport::DirectOnly,
    }
}

pub fn verified_proxy(id: &str) -> bool {
    proxy_support(id) == ProxySupport::Verified
}

/// Plain-English description of how Backmux connects to this harness.
pub fn proxy_summary(id: &str) -> &'static str {
    match proxy_support(id) {
        ProxySupport::Verified if matches!(id, "claude-acp" | "claude") => {
            "Custom gateway available. Anthropic does not support non-Claude models."
        }
        ProxySupport::Verified if matches!(id, "minion-code" | "crow-cli") => {
            "Venice and OpenRouter replied. Some tool checks reached test limits."
        }
        ProxySupport::Verified if id == "dimcode" => {
            "Replies and file reads passed. File edits and Backmux tools failed verification."
        }
        ProxySupport::Verified => "Choose a provider and model or use the agent's own login.",
        ProxySupport::Unverified => "Use the agent's login. Provider support is unverified.",
        ProxySupport::DirectOnly => "Use the agent's login. Provider selection is unavailable.",
    }
}

pub fn method(id: &str) -> &'static str {
    match id {
        "opencode" | "opencode-v2" | "kilo" => "OPENCODE_CONFIG_CONTENT · Chat",
        "claude-acp" | "claude" => "ANTHROPIC_BASE_URL · Messages",
        "codex-acp" | "codex" => "CODEX_HOME · Responses",
        "gemini" => "GOOGLE_GEMINI_BASE_URL · GenAI",
        "cline" => "Cline provider settings · Chat",
        "dirac" => "DIRAC_BASE_URL · Chat",
        "github-copilot-cli" => "COPILOT_PROVIDER_BASE_URL · Chat",
        "kimi-code" => "KIMI_CODE_HOME · Chat",
        "mistral-vibe" => "VIBE_HOME · Chat",
        "autohand" => "Autohand provider settings · Chat",
        "crow-cli" => "Crow provider settings · Chat",
        "minion-code" => "Minion model settings · Chat",
        "dimcode" => "DimCode provider settings · Chat",
        "glm-acp-agent" => "ACP_GLM_BASE_URL · Chat",
        "qwen-code" => "OPENAI_BASE_URL · Chat",
        "goose" => "GOOSE_PROVIDER · Chat",
        "pi-acp" => "PI_CODING_AGENT_DIR · Chat",
        "kimi" => "KIMI_CONFIG_FILE · Chat",
        "fast-agent" => "FAST_AGENT_MODEL · Chat",
        "sigit" | "vtcode" => "OpenAI environment · Chat",
        "deepagents" | "stakpak"
        | "corust-agent" | "harn" => "OpenAI environment · experimental",
        _ => "No verified route",
    }
}
pub fn supported(id: &str) -> bool {
    method(id) != "No verified route"
}

// Cline 3 reads its private MCP settings before the first model request.
// Mirror the ACP server exactly, including broker identity and role.
pub(crate) const CLINE_MCP: &str = "BMUX_CLINE_MCP_SETTINGS";

pub(crate) fn cline_settings(server: &crate::acp::protocol::McpServerConfig) -> String {
    let env: std::collections::BTreeMap<_, _> =
        server.env.iter().map(|v| (&v.name, &v.value)).collect();
    json!({"mcpServers":{&server.name:{
        "command":server.command, "args":server.args, "env":env, "disabled":false
    }}}).to_string()
}

// Claude Code selects request features by model family. The gateway still
// sends the original provider model ID upstream.
pub(crate) fn claude_model(id: &str, model: &str) -> Option<String> {
    let name = model.strip_prefix("anthropic/").unwrap_or(model);
    (matches!(id, "claude" | "claude-acp")
        && name.starts_with("claude-")
        && !name.contains(['/', ':']))
    .then(|| name.replace('.', "-"))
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
            // Keep the harness permission checks enabled for custom endpoints.
            config(".claude/settings.json", "{}".into())?;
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
        "dirac" => {
            isolate_home(cmd);
            cmd.env("DIRAC_PROVIDER", "openai")
                .env("DIRAC_MODEL", "gpt-4o-mini")
                .env("DIRAC_BASE_URL", &api)
                .env("DIRAC_API_KEY", key);
        }
        "autohand" => {
            isolate_home(cmd);
            config(
                ".autohand/config.json",
                json!({
                    "provider":"openai",
                    "openai":{"baseUrl":api,"apiKey":key,"model":"gpt-4o-mini"}
                }).to_string(),
            )?;
        }
        "crow-cli" => {
            isolate_home(cmd);
            config(
                ".agents/crow/config.yaml",
                format!(
                    r#"providers:
  backmux:
    api_key: ${{BACKMUX_LOCAL_KEY}}
    base_url: {api}
models:
  bmux:
    provider: backmux
    model: gpt-4o-mini
"#
                ),
            )?;
            cmd.env("BACKMUX_LOCAL_KEY", key);
        }
        "minion-code" => {
            isolate_home(cmd);
            // Without a configured model, Minion Code accepts the session
            // but answers with its setup instructions.
            let model = json!({
                "api_type":"openai", "api_key":key, "base_url":api, "model":"gpt-4o-mini"
            });
            config(
                ".minion/config.yaml",
                json!({"models":{"default":model,"gpt-4o-mini":model},"llm":model}).to_string(),
            )?;
            config(".minion/minion-code.json", json!({"model":"gpt-4o-mini"}).to_string())?;
            cmd.env("OPENAI_API_KEY", key)
                .env("OPENAI_BASE_URL", &api)
                .env("OPENAI_API_BASE", &api)
                .env("OPENAI_MODEL", "gpt-4o-mini");
        }
        "mistral-vibe" => {
            config(
                ".vibe/config.toml",
                format!(
                    r#"active_model = "bmux"
[[providers]]
name = "backmux"
api_base = "{api}"
api_key_env_var = "BACKMUX_LOCAL_KEY"
[[models]]
name = "gpt-4o-mini"
provider = "backmux"
alias = "bmux"
"#
                ),
            )?;
            cmd.env("VIBE_HOME", home.join(".vibe"))
                .env("BACKMUX_LOCAL_KEY", key);
        }
        "github-copilot-cli" => {
            isolate_home(cmd);
            cmd.env("COPILOT_PROVIDER_TYPE", "openai")
                .env("COPILOT_PROVIDER_BASE_URL", &api)
                .env("COPILOT_PROVIDER_API_KEY", key)
                .env("COPILOT_MODEL", "gpt-4o-mini");
        }
        "kimi-code" => {
            // Kimi Code 2 reads a different configuration from Kimi CLI 1.
            config(
                ".kimi-code/config.toml",
                format!(
                    r#"default_model = "bmux"
[providers.proxy]
type = "openai"
base_url = "{api}"
api_key_env = "BACKMUX_LOCAL_KEY"
[models.bmux]
provider = "proxy"
model = "gpt-4o-mini"
max_context_size = 128000
"#
                ),
            )?;
            cmd.env("KIMI_CODE_HOME", home.join(".kimi-code"))
                .env("BACKMUX_LOCAL_KEY", key);
        }
        "cline" => {
            isolate_home(cmd);
            cmd.env("CLINE_DATA_DIR", home.join(".cline/data"));
            cmd.env_remove(CLINE_MCP);
            if let Ok(settings) = std::env::var(CLINE_MCP) {
                config(".cline/data/settings/cline_mcp_settings.json", settings)?;
            }
            // Cline 3 validates updatedAt even for a single provider. This
            // ephemeral configuration has no user edit history.
            config(
                ".cline/data/settings/providers.json",
                json!({
                    "version": 1,
                    "lastUsedProvider": "openai-compatible",
                    "modes": {},
                    "providers": {
                        "openai-compatible": {
                            "settings": {
                                "provider": "openai-compatible",
                                "apiKey": key,
                                "model": "bmux",
                                "baseUrl": api
                            },
                            "updatedAt": "1970-01-01T00:00:00.000Z",
                            "tokenSource": "manual"
                        }
                    }
                }).to_string(),
            )?;
            // ACP checks the environment before opening a session. Only
            // the local relay token is passed to Cline.
            cmd.env("CLINE_PROVIDER", "openai-compatible")
                .env("CLINE_API_KEY", key)
                .env("CLINE_MODEL", "bmux");
        }
        "dimcode" => {
            isolate_home(cmd);
            dimcode::configure(cmd, home, &api, key)?;
        }
        "glm-acp-agent" => {
            // A GLM family name enables vendor-specific reasoning options.
            // The gateway selects the actual model for the provider.
            cmd.env("Z_AI_API_KEY", key)
                .env("ACP_GLM_BASE_URL", &api)
                .env("ACP_GLM_MODEL", "bmux")
                .env("ACP_GLM_AVAILABLE_MODELS", "bmux");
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

#[cfg(test)]
mod adapter_tests;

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

pub(crate) fn is_routed_llm_env_var(k: &str) -> bool {
    const EXACT: &[&str] = &[
        "BMUX_SESSION_TOKEN",
        "BACKMUX_LOCAL_KEY",
        "OPENAI_HOST",
        "OPENAI_ORG_ID",
        "OPENAI_PROJECT",
        "OPENAI_MODEL",
        "OPENAI_MODEL_NAME",
        "ANTHROPIC_CUSTOM_HEADERS",
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_VERTEX",
    ];
    if EXACT.contains(&k) {
        return true;
    }
    const SUFFIXES: &[&str] = &["_API_KEY", "_AUTH_TOKEN", "_BASE_URL", "_API_BASE", "_OAUTH_TOKEN"];
    const PREFIXES: &[&str] = &[
        "OPENAI_", "ANTHROPIC_", "CLAUDE_", "OPENROUTER_", "VENICE_", "GEMINI_",
        "GOOGLE_GEMINI_", "GOOGLE_GENERATIVE_AI_", "VERTEX_", "MISTRAL_", "CODESTRAL_",
        "DEEPSEEK_", "GROQ_", "TOGETHER_", "FIREWORKS_", "PERPLEXITY_", "COHERE_", "XAI_",
        "CEREBRAS_", "SAMBANOVA_", "MOONSHOT_", "KIMI_", "DASHSCOPE_", "QWEN_", "ZHIPU_",
        "Z_AI_", "GLM_", "ACP_GLM_", "MINIMAX_", "SILICONFLOW_", "NOVITA_", "HUGGINGFACE_",
        "HF_", "OLLAMA_", "LITELLM_", "AZURE_OPENAI_", "COPILOT_", "DIRAC_", "KILO_",
        "OPENCODE_", "CLINE_", "VIBE_", "AUTOHAND_", "GOOSE_", "DIMCODE_", "CROW_",
        "MINION_", "FAST_AGENT_", "AMP_",
    ];
    SUFFIXES.iter().any(|s| k.ends_with(s)) && PREFIXES.iter().any(|p| k.starts_with(p))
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
        if crate::acp::provider_setup::private_env(&k) {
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
    let home = resolve_home_dir()?;
    let cache = home.join(".cache/backmux/eval").join(id);
    if id == "minion-code" {
        if let Some(exe) = crate::acp::prepared::minion_launcher(&home, &cache, argv) {
            *argv = vec![exe.to_str().ok_or("Use a UTF-8 adapter path.")?.into(), "acp".into()];
        }
        let data = cache.join(".cache/tiktoken");
        let vocab = data.join(MINION_VOCAB);
        if vocab.symlink_metadata().is_ok_and(|m| m.is_file())
            && std::env::var_os("TIKTOKEN_CACHE_DIR").is_none()
            && !env.iter().any(|(k, _)| k == "TIKTOKEN_CACHE_DIR")
        {
            env.push(("TIKTOKEN_CACHE_DIR".into(), data.to_str().ok_or("Use a UTF-8 cache path.")?.into()));
        }
    }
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
    let exe = backmux_bin.ok_or("Missing local Backmux executable.")?;
    if id == "cline" {
        let path = crate::acp::transport::resolve_local_backmux_bin(Some(exe))
            .ok_or("Cannot resolve the local Backmux executable for Cline.")?;
        let role = env.iter().rev().find(|(k, _)| k == "BACKMUX_ROLE").map(|(_, v)| v.as_str());
        let server = crate::acp::protocol::backmux_mcp_server_config_with_role(&path, broker, role);
        env.push((CLINE_MCP.into(), cline_settings(&server)));
    }
    if let Some(model) = claude_model(id, &route.model) {
        env.push(("ANTHROPIC_MODEL".into(), model));
    }
    let gateway = Gateway::start_for_harness(store, &socket, broker, route.clone(), None, false, id)?;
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
