//! Automatic Backmux MCP configuration and concierge env injection for native
//! agent CLIs (`claude`, `codex`, `gemini`, `agy`, `opencode`, etc.).
//!
//! Writes a private `0600` JSON MCP configuration under
//! `<store_dir>/mcp-launch/` so both `Ctrl-Space /` launches and `backmux todo`
//! native CLI runs automatically expose Backmux's MCP tools alongside caller
//! identity env vars (`BACKMUX_ID`, `BACKMUX_NAME`, `BACKMUX_PARENT`).
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use crate::AtomicU64;
use std::sync::atomic::Ordering;

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub const CONCIERGE_HINT: &str =
    "Backmux MCP is configured. Start with access.self (via backmux_call), use backmux_catalog/backmux_describe to discover tools, backmux_msg for agent/user messaging, and web.open to launch the browser UI.";

/// Inputs used to synthesize a harness-specific Backmux MCP launch config.
#[derive(Clone, Debug, Default)]
pub struct McpInjectOpts {
    pub harness: String,
    pub store_dir: PathBuf,
    pub backmux_bin: String,
    pub session_id: Option<String>,
    pub agent_name: Option<String>,
    pub parent_id: Option<String>,
    pub mcp_http_url: Option<String>,
    pub mcp_bearer_token: Option<String>,
}

/// Generated CLI flags, env vars, and private config file path.
#[derive(Clone, Debug)]
pub struct McpInjection {
    pub extra_args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub config_path: PathBuf,
}

fn sanitize_stem(raw: &str) -> String {
    let mut out: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .take(40)
        .collect();
    if out.is_empty() {
        out.push_str("agent");
    }
    out
}

fn canonical_harness(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "claude-code" | "claude-acp" => "claude".into(),
        "codex-acp" => "codex".into(),
        "antigravity" | "antigravity-acp" => "agy".into(),
        "gemini-cli" => "gemini".into(),
        other => other.into(),
    }
}

fn build_config_json(opts: &McpInjectOpts, canonical: &str) -> Value {
    let server = if let Some(url) = opts.mcp_http_url.as_deref().filter(|s| !s.is_empty()) {
        let mut s = json!({ "type": "http", "url": url });
        if let Some(tok) = opts.mcp_bearer_token.as_deref().filter(|s| !s.is_empty()) {
            s["headers"] = json!({ "Authorization": format!("Bearer {tok}") });
        }
        s
    } else {
        let mut args = vec!["mcp".to_string()];
        if let Some(sid) = opts.session_id.as_deref().filter(|s| !s.is_empty()) {
            args.push("--session".into());
            args.push(sid.into());
        }
        json!({
            "command": opts.backmux_bin,
            "args": args,
        })
    };

    let mut root = json!({ "mcpServers": { "backmux": server.clone() } });
    if canonical == "opencode" {
        let opencode_entry = if let Some(url) = opts.mcp_http_url.as_deref().filter(|s| !s.is_empty()) {
            let mut e = json!({ "type": "remote", "url": url, "enabled": true });
            if let Some(tok) = opts.mcp_bearer_token.as_deref().filter(|s| !s.is_empty()) {
                e["headers"] = json!({ "Authorization": format!("Bearer {tok}") });
            }
            e
        } else {
            let mut cmd = vec![opts.backmux_bin.clone(), "mcp".into()];
            if let Some(sid) = opts.session_id.as_deref().filter(|s| !s.is_empty()) {
                cmd.push("--session".into());
                cmd.push(sid.into());
            }
            json!({ "type": "local", "command": cmd, "enabled": true })
        };
        root["mcp"] = json!({ "backmux": opencode_entry });
    }
    root
}

fn write_private_json(dir: &Path, stem: &str, value: &Value) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("Cannot create MCP launch dir {}: {e}", dir.display()))?;
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let final_path = dir.join(format!("{stem}-{pid}-{seq}.json"));
    let tmp_path = dir.join(format!(".{stem}-{pid}-{seq}.tmp"));
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|e| format!("Cannot encode MCP config: {e}"))?;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp_path)
        .map_err(|e| format!("Cannot create temp MCP config: {e}"))?;
    let res = f
        .write_all(&bytes)
        .and_then(|()| f.write_all(b"\n"))
        .and_then(|()| f.sync_all());
    drop(f);
    if let Err(e) = res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("Cannot write MCP config: {e}"));
    }
    std::fs::rename(&tmp_path, &final_path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        format!("Cannot publish MCP config: {e}")
    })?;
    let _ = std::fs::set_permissions(&final_path, std::fs::Permissions::from_mode(0o600));
    Ok(final_path)
}

fn toml_quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// Write a `0600` MCP config file and compute per-harness CLI flags and env vars.
/// Flags already present in `base_argv` are skipped so explicit overrides win.
pub fn prepare(opts: &McpInjectOpts, base_argv: &[String]) -> Result<McpInjection, String> {
    let canonical = canonical_harness(&opts.harness);
    let stem = sanitize_stem(
        opts.agent_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&canonical),
    );
    let cfg = build_config_json(opts, &canonical);
    let config_path = write_private_json(&opts.store_dir.join("mcp-launch"), &stem, &cfg)?;
    let cfg_str = config_path.display().to_string();

    let mut extra_args = Vec::new();
    match canonical.as_str() {
        "claude" => {
            if !base_argv.iter().any(|a| a == "--mcp-config") {
                extra_args.push("--mcp-config".into());
                extra_args.push(cfg_str.clone());
            }
        }
        "codex" => {
            let already = base_argv.iter().any(|a| a.contains("mcp_servers.backmux"));
            if !already {
                if let Some(url) = opts.mcp_http_url.as_deref().filter(|s| !s.is_empty()) {
                    extra_args.push("-c".into());
                    extra_args.push(format!("mcp_servers.backmux.url={}", toml_quote(url)));
                } else {
                    extra_args.push("-c".into());
                    extra_args.push(format!(
                        "mcp_servers.backmux.command={}",
                        toml_quote(&opts.backmux_bin)
                    ));
                    let args_toml = if let Some(sid) = opts.session_id.as_deref().filter(|s| !s.is_empty()) {
                        format!("[\"mcp\", \"--session\", {}]", toml_quote(sid))
                    } else {
                        "[\"mcp\"]".to_string()
                    };
                    extra_args.push("-c".into());
                    extra_args.push(format!("mcp_servers.backmux.args={args_toml}"));
                }
            }
        }
        _ => {}
    }

    let mut env = BTreeMap::new();
    env.insert("BACKMUX_MCP_CONFIG".into(), cfg_str.clone());
    env.insert("BACKMUX_MCP_BIN".into(), opts.backmux_bin.clone());
    env.insert("BACKMUX_CONCIERGE_HINT".into(), CONCIERGE_HINT.into());
    if let Some(url) = opts.mcp_http_url.as_deref().filter(|s| !s.is_empty()) {
        env.insert("BACKMUX_MCP_URL".into(), url.into());
    }
    if let Some(name) = opts.agent_name.as_deref().filter(|s| !s.is_empty()) {
        env.insert("BACKMUX_NAME".into(), name.into());
    }
    if let Some(parent) = opts.parent_id.as_deref().filter(|s| !s.is_empty()) {
        env.insert("BACKMUX_PARENT".into(), parent.into());
    }
    if let Some(sid) = opts.session_id.as_deref().filter(|s| !s.is_empty()) {
        env.insert("BACKMUX_ID".into(), sid.into());
    }
    if canonical == "opencode" {
        env.insert("OPENCODE_CONFIG".into(), cfg_str);
    }

    Ok(McpInjection {
        extra_args,
        env,
        config_path,
    })
}

/// Compute harness-specific CLI flags and env vars for a **remote** launch
/// without touching the local filesystem or leaking local host paths.
pub fn prepare_remote(
    harness: &str,
    backmux_bin: &str,
    agent_name: Option<&str>,
    parent_id: Option<&str>,
    base_argv: &[String],
) -> (Vec<String>, BTreeMap<String, String>) {
    let canonical = canonical_harness(harness);
    let mut extra_args = Vec::new();
    if canonical == "codex" && !base_argv.iter().any(|a| a.contains("mcp_servers.backmux")) {
        extra_args.push("-c".into());
        extra_args.push(format!(
            "mcp_servers.backmux.command={}",
            toml_quote(backmux_bin)
        ));
        extra_args.push("-c".into());
        extra_args.push("mcp_servers.backmux.args=[\"mcp\"]".to_string());
    }
    let mut env = BTreeMap::new();
    env.insert("BACKMUX_MCP_BIN".into(), backmux_bin.into());
    env.insert("BACKMUX_CONCIERGE_HINT".into(), CONCIERGE_HINT.into());
    if let Some(name) = agent_name.filter(|s| !s.is_empty()) {
        env.insert("BACKMUX_NAME".into(), name.into());
    }
    if let Some(parent) = parent_id.filter(|s| !s.is_empty()) {
        env.insert("BACKMUX_PARENT".into(), parent.into());
    }
    (extra_args, env)
}

/// Prepare auto-MCP config file, env vars (without overwriting caller-supplied
/// keys), and harness-specific CLI flags for a `todo` native CLI PTY launch.
pub fn prepare_native_launch(
    env_map: &mut serde_json::Map<String, Value>,
    harness: &str,
    store_dir: &Path,
    backmux_bin: &str,
    agent_name: &str,
    base_argv: &[String],
) -> Option<McpInjection> {
    let opts = McpInjectOpts {
        harness: harness.to_string(),
        store_dir: store_dir.to_path_buf(),
        backmux_bin: backmux_bin.to_string(),
        agent_name: Some(agent_name.to_string()),
        ..Default::default()
    };
    let inj = prepare(&opts, base_argv).ok()?;
    for (k, v) in &inj.env {
        env_map.entry(k.clone()).or_insert_with(|| Value::String(v.clone()));
    }
    Some(inj)
}

/// Inject auto-MCP config env vars into a `serde_json::Map` without overwriting
/// caller-supplied keys. Used by `todo`'s native CLI PTY runner.
pub fn prepare_native_env(
    env_map: &mut serde_json::Map<String, Value>,
    harness: &str,
    store_dir: &Path,
    backmux_bin: &str,
    agent_name: &str,
) {
    let _ = prepare_native_launch(env_map, harness, store_dir, backmux_bin, agent_name, &[]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_private_stdio_and_http_configs_per_harness() {
        let dir = tempfile::tempdir().unwrap();
        let claude = prepare(
            &McpInjectOpts {
                harness: "claude-code".into(),
                store_dir: dir.path().into(),
                backmux_bin: "/usr/local/bin/backmux".into(),
                session_id: Some("abc123def456".into()),
                agent_name: Some("builder".into()),
                parent_id: Some("parent000001".into()),
                ..Default::default()
            },
            &["claude".into()],
        )
        .unwrap();
        assert_eq!(claude.extra_args.len(), 2);
        assert_eq!(claude.extra_args[0], "--mcp-config");
        assert_eq!(claude.env["BACKMUX_ID"], "abc123def456");
        assert_eq!(claude.env["BACKMUX_NAME"], "builder");
        assert_eq!(claude.env["BACKMUX_PARENT"], "parent000001");
        let mode = std::fs::metadata(&claude.config_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let parsed: Value = serde_json::from_slice(&std::fs::read(&claude.config_path).unwrap()).unwrap();
        assert_eq!(parsed["mcpServers"]["backmux"]["command"], "/usr/local/bin/backmux");
        assert_eq!(parsed["mcpServers"]["backmux"]["args"], json!(["mcp", "--session", "abc123def456"]));

        // Existing --mcp-config suppresses duplicate flag injection.
        let skipped = prepare(
            &McpInjectOpts {
                harness: "claude".into(),
                store_dir: dir.path().into(),
                backmux_bin: "backmux".into(),
                ..Default::default()
            },
            &["claude".into(), "--mcp-config".into(), "custom.json".into()],
        )
        .unwrap();
        assert!(skipped.extra_args.is_empty());

        // Codex uses -c overrides for stdio and HTTP.
        let codex = prepare(
            &McpInjectOpts {
                harness: "codex".into(),
                store_dir: dir.path().into(),
                backmux_bin: "/bin/backmux".into(),
                mcp_http_url: Some("https://box.local/mcp".into()),
                mcp_bearer_token: Some("tok-example".into()),
                ..Default::default()
            },
            &["codex".into()],
        )
        .unwrap();
        assert_eq!(codex.extra_args[0], "-c");
        assert!(codex.extra_args[1].contains("mcp_servers.backmux.url=\"https://box.local/mcp\""));
        assert_eq!(codex.env["BACKMUX_MCP_URL"], "https://box.local/mcp");

        // OpenCode emits both mcpServers and opencode `mcp` stanza plus OPENCODE_CONFIG.
        let oc = prepare(
            &McpInjectOpts {
                harness: "opencode".into(),
                store_dir: dir.path().into(),
                backmux_bin: "/bin/backmux".into(),
                ..Default::default()
            },
            &["opencode".into()],
        )
        .unwrap();
        assert_eq!(oc.env["OPENCODE_CONFIG"], oc.config_path.display().to_string());
        let oc_json: Value = serde_json::from_slice(&std::fs::read(&oc.config_path).unwrap()).unwrap();
        assert_eq!(oc_json["mcp"]["backmux"]["type"], "local");
    }
}
