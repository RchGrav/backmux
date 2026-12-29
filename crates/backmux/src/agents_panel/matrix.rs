//! Multi-angle agent discovery matrix (`By Harness` / `By Model`) and Monty
//! `[Custom]` recipe hook for the floating Agents panel (`Ctrl-Space A`).
//!
//! Strictly filters entries to harnesses backed by an activated local account
//! or a key present in the Backmux Vault, showing credential type labels
//! without ever exposing secret values.

use crate::agent_registry::{
    all_harnesses, discover_access, find_on_path, load_manifest_cached_only, AccessKind,
};
use crate::api::{self, CallerScope};
use crate::vault::Vault;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentsView {
    Profiles = 0,
    ByHarness = 1,
    ByModel = 2,
    Leaderboard = 3,
}

impl AgentsView {
    pub fn next(self) -> Self {
        match self {
            Self::Profiles => Self::ByHarness,
            Self::ByHarness => Self::ByModel,
            Self::ByModel => Self::Leaderboard,
            Self::Leaderboard => Self::Profiles,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Profiles => "Profiles",
            Self::ByHarness => "By Harness",
            Self::ByModel => "By Model",
            Self::Leaderboard => "Leaderboard",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatrixRow {
    pub harness_id: String,
    pub harness_name: String,
    pub bin: String,
    pub model: String,
    pub settings: String,
    pub access_label: String,
    pub installed: bool,
}

/// Builds the filtered `By Harness` or `By Model` matrix from real local
/// accounts and Vault keys (never secret values).
pub fn build_matrix(home: &Path, vault: Option<&Vault>, view: AgentsView) -> Vec<MatrixRow> {
    if matches!(view, AgentsView::Profiles | AgentsView::Leaderboard) {
        return Vec::new();
    }
    let access = discover_access(home, vault);
    if access.is_empty() {
        return Vec::new();
    }
    let mut by_harness: BTreeMap<String, Vec<(AccessKind, String)>> = BTreeMap::new();
    for acc in access {
        by_harness
            .entry(acc.harness.to_ascii_lowercase())
            .or_default()
            .push((acc.kind, acc.label));
    }

    let path_var = std::env::var("PATH").unwrap_or_default();
    let manifest = load_manifest_cached_only(home);
    let mut rows = Vec::new();

    for spec in all_harnesses().iter().filter(|h| !h.is_legacy()) {
        let Some(creds) = by_harness.get(spec.id) else {
            continue;
        };
        let access_label = format_access_labels(creds);
        let installed = find_on_path(&path_var, spec.bin).is_some();
        let settings = if spec.login_args.is_empty() {
            "native CLI · auto-MCP".to_string()
        } else {
            format!("native CLI · auto-MCP · login: {}", spec.login_args.join(" "))
        };
        let owned_models: Vec<String>;
        let models: &[String] = if let Some(a) = manifest
            .agents
            .iter()
            .find(|a| a.id == spec.id && !a.models.is_empty())
        {
            &a.models
        } else {
            owned_models = spec.default_models.iter().map(|m| (*m).to_string()).collect();
            &owned_models
        };
        for model in models {
            rows.push(MatrixRow {
                harness_id: spec.id.to_string(),
                harness_name: spec.compact_name.to_string(),
                bin: spec.bin.to_string(),
                model: model.clone(),
                settings: settings.clone(),
                access_label: access_label.clone(),
                installed,
            });
        }
    }

    if view == AgentsView::ByModel {
        rows.sort_by(|a, b| {
            a.model
                .cmp(&b.model)
                .then_with(|| a.harness_name.cmp(&b.harness_name))
        });
    } else {
        rows.sort_by(|a, b| {
            a.harness_name
                .cmp(&b.harness_name)
                .then_with(|| a.model.cmp(&b.model))
        });
    }
    rows
}

fn format_access_labels(creds: &[(AccessKind, String)]) -> String {
    let mut parts = Vec::with_capacity(creds.len());
    for (_, label) in creds {
        if !parts.contains(label) {
            parts.push(label.clone());
        }
    }
    parts.join(", ")
}

/// Runs the `agent_plan` Monty recipe when available (so `.backmux/scripts/agent_plan.py`
/// overrides apply live in `Ctrl-Space A`), falling back to `build_matrix`.
pub fn build_matrix_for_panel(
    store: &Path,
    cwd: Option<&Path>,
    home: &Path,
    vault: Option<&Vault>,
    view: AgentsView,
) -> Vec<MatrixRow> {
    if matches!(view, AgentsView::Profiles | AgentsView::Leaderboard) {
        return Vec::new();
    }
    if let Some(rows) = run_plan_recipe(store, cwd, home, view) {
        return rows;
    }
    build_matrix(home, vault, view)
}

fn run_plan_recipe(
    store: &Path,
    cwd: Option<&Path>,
    home: &Path,
    view: AgentsView,
) -> Option<Vec<MatrixRow>> {
    let backmux_bin = crate::util::sys::resolve_backmux_bin();
    let cfg = api::Config {
        session_id: "agents-panel".into(),
        store_dir: store.to_path_buf(),
        vault_path: Some(store.join("vault")),
        control: false,
        verbs: vec!["list".into(), "manager".into(), "script".into()],
        backmux_bin,
        caller: CallerScope {
            operator: true,
            local_account: true,
            cwd: cwd.map(Path::to_path_buf),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut host = api::Host::open(cfg).ok()?;
    let reply = host
        .call("script.run", json!({"recipe": "agent_plan"}), Some(true))
        .ok()?;
    if reply.body["status"] != "ok" {
        return None;
    }
    let result = &reply.body["data"]["value"];
    let path_var = std::env::var("PATH").unwrap_or_default();
    let _ = home;
    let mut rows = Vec::new();
    let labels_of = |arr: &serde_json::Value| -> String {
        let mut out = Vec::new();
        if let Some(items) = arr.as_array() {
            for item in items {
                if let Some(l) = item["label"].as_str() {
                    if !out.contains(&l) {
                        out.push(l);
                    }
                }
            }
        }
        out.join(", ")
    };
    if view == AgentsView::ByModel {
        let by_model = result["by_model"].as_object()?;
        for (model, entries) in by_model {
            for ent in entries.as_array()? {
                let hid = ent["harness"].as_str()?;
                let spec = crate::agent_registry::find_harness(hid);
                let bin = spec.map_or(hid, |s| s.bin);
                let installed = find_on_path(&path_var, bin).is_some();
                let settings = spec
                    .filter(|s| !s.login_args.is_empty())
                    .map(|s| format!("native CLI · auto-MCP · login: {}", s.login_args.join(" ")))
                    .unwrap_or_else(|| "native CLI · auto-MCP".to_string());
                rows.push(MatrixRow {
                    harness_id: hid.to_string(),
                    harness_name: spec.map_or_else(|| hid.to_string(), |s| s.compact_name.to_string()),
                    bin: bin.to_string(),
                    model: model.clone(),
                    settings,
                    access_label: labels_of(&ent["access"]),
                    installed,
                });
            }
        }
        rows.sort_by(|a, b| a.model.cmp(&b.model).then_with(|| a.harness_name.cmp(&b.harness_name)));
    } else {
        let by_harness = result["by_harness"].as_array()?;
        for ent in by_harness {
            let hid = ent["harness"].as_str()?;
            let spec = crate::agent_registry::find_harness(hid);
            let bin = ent["bin"].as_str().or_else(|| spec.map(|s| s.bin)).unwrap_or(hid);
            let installed = find_on_path(&path_var, bin).is_some();
            let settings = spec
                .filter(|s| !s.login_args.is_empty())
                .map(|s| format!("native CLI · auto-MCP · login: {}", s.login_args.join(" ")))
                .unwrap_or_else(|| "native CLI · auto-MCP".to_string());
            let access_label = labels_of(&ent["access"]);
            if let Some(models) = ent["models"].as_array() {
                for m in models {
                    if let Some(ms) = m.as_str() {
                        rows.push(MatrixRow {
                            harness_id: hid.to_string(),
                            harness_name: spec.map_or_else(|| hid.to_string(), |s| s.compact_name.to_string()),
                            bin: bin.to_string(),
                            model: ms.to_string(),
                            settings: settings.clone(),
                            access_label: access_label.clone(),
                            installed,
                        });
                    }
                }
            }
        }
        rows.sort_by(|a, b| a.harness_name.cmp(&b.harness_name).then_with(|| a.model.cmp(&b.model)));
    }
    Some(rows)
}

/// Runs the built-in `agent_custom` Monty recipe (or `.backmux/scripts/agent_custom.py`
/// override when present) and returns a single-line summary without secrets.
pub fn run_custom_recipe(store: &Path, cwd: Option<&Path>) -> String {
    let backmux_bin = crate::util::sys::resolve_backmux_bin();
    let cfg = api::Config {
        session_id: "agents-panel".into(),
        store_dir: store.to_path_buf(),
        vault_path: Some(store.join("vault")),
        control: false,
        verbs: vec!["list".into(), "manager".into(), "script".into()],
        backmux_bin,
        caller: CallerScope {
            operator: true,
            local_account: true,
            cwd: cwd.map(Path::to_path_buf),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut host = match api::Host::open(cfg) {
        Ok(h) => h,
        Err(e) => return format!("Custom recipe error: {e}"),
    };
    let reply = match host.call("script.run", json!({"recipe": "agent_custom"}), Some(true)) {
        Ok(r) => r,
        Err(e) => return format!("Custom recipe failed: {e}"),
    };
    if reply.body["status"] != "ok" {
        let msg = reply.body["error"]["message"]
            .as_str()
            .unwrap_or("recipe failed");
        return format!("Custom recipe failed: {msg}");
    }
    let val = &reply.body["data"]["value"];
    if let Some(hint) = val["hint"].as_str() {
        let pc = val["profile_count"].as_u64().unwrap_or(0);
        let hc = val["harness_count"].as_u64().unwrap_or(0);
        return format!("Custom recipe ({pc} profiles, {hc} harnesses): {hint}");
    }
    let compact = serde_json::to_string(val).unwrap_or_else(|_| "ok".into());
    let clipped: String = compact.chars().take(120).collect();
    format!("Custom recipe: {clipped}")
}

/// Builds a shell-hosted argv launching a native CLI directly with auto-MCP
/// config and returning to the user's interactive shell when the CLI exits.
pub fn build_native_shell_argv(
    store: &Path,
    cwd: &Path,
    harness_id: &str,
    agent_name: &str,
    model: Option<&str>,
) -> Vec<String> {
    let bin = crate::agent_registry::find_harness(harness_id)
        .map(|h| h.bin)
        .unwrap_or(harness_id);
    let backmux_bin = crate::util::sys::resolve_backmux_bin();
    let mut base_argv = vec![bin.to_string()];
    if let Some(m) = model.filter(|s| !s.is_empty()) {
        if matches!(harness_id, "claude" | "codex" | "gemini" | "opencode" | "aider") {
            base_argv.push("--model".into());
            base_argv.push(m.to_string());
        }
    }
    let parent_id = std::env::var("BACKMUX_ID").ok().filter(|s| !s.is_empty());
    let shell_script = r#"if [ -n "${BACKMUX_PERSONA_BRIEFING:-}" ] && [ -r "$BACKMUX_PERSONA_BRIEFING" ]; then cat "$BACKMUX_PERSONA_BRIEFING"; printf '\n'; elif [ -n "${BACKMUX_MCP_BIN:-}" ]; then "$BACKMUX_MCP_BIN" agents dossier --self --brief 2>/dev/null || true; fi; "$@"; exec "${SHELL:-/bin/sh}" -i"#;
    let mut argv = vec![
        "/bin/sh".into(),
        "-c".into(),
        shell_script.into(),
        "--".into(),
        "env".into(),
        format!("BACKMUX_HARNESS={harness_id}"),
    ];
    if let Ok(inj) = crate::mcp::inject::prepare(
        &crate::mcp::inject::McpInjectOpts {
            harness: harness_id.to_string(),
            store_dir: store.to_path_buf(),
            backmux_bin: backmux_bin.clone(),
            session_id: None,
            agent_name: Some(agent_name.to_string()),
            parent_id,
            mcp_http_url: None,
            mcp_bearer_token: None,
        },
        &base_argv,
    ) {
        let reg_ver =
            crate::agent_registry::find_harness(harness_id).map_or("latest", |h| h.version);
        argv.push(format!(
            "BACKMUX_REGISTRY_ID=backmux-registry://native/{harness_id}@{reg_ver}"
        ));
        let dotenv = cwd.join(".env");
        if std::fs::symlink_metadata(&dotenv).is_ok_and(|m| m.is_file()) {
            if let Ok(text) = std::fs::read_to_string(&dotenv) {
                if !crate::vault::dotenv::parse_masked_dotenv(&text).is_empty() {
                    argv.push(format!("BACKMUX_DOTENV_PATH={}", dotenv.display()));
                }
            }
        }
        for (k, v) in inj.env {
            argv.push(format!("{k}={v}"));
        }
        argv.extend(base_argv);
        argv.extend(inj.extra_args);
    } else {
        argv.push(format!("BACKMUX_MCP_BIN={backmux_bin}"));
        argv.extend(base_argv);
    }
    argv
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matrix_filters_strictly_to_activated_accounts_and_vault_keys() {
        let dir = tempfile::tempdir().unwrap();
        // Empty home + no vault -> empty matrix.
        assert!(build_matrix(dir.path(), None, AgentsView::ByHarness).is_empty());

        let codex_auth = dir.path().join(".codex/auth.json");
        std::fs::create_dir_all(codex_auth.parent().unwrap()).unwrap();
        std::fs::write(&codex_auth, "{}").unwrap();
        let mut vault = Vault::open(dir.path().join("vault")).unwrap();
        vault
            .set("anthropic-api-key", "sk-ant-never-leak-99999")
            .unwrap();

        let by_h = build_matrix(dir.path(), Some(&vault), AgentsView::ByHarness);
        assert!(!by_h.is_empty());
        assert!(by_h.iter().any(|r| r.harness_id == "codex" && r.access_label.contains("OAuth account")));
        assert!(by_h.iter().any(|r| r.harness_id == "claude" && r.access_label.contains("Vault key: ANTHROPIC_API_KEY")));
        // Harnesses without matching auth or Vault key (e.g. Gemini/Antigravity) must be excluded.
        assert!(!by_h.iter().any(|r| r.harness_id == "gemini"));
        assert!(!by_h.iter().any(|r| r.harness_id == "agy"));
        assert!(!by_h.iter().any(|r| r.access_label.contains("99999")));

        let by_m = build_matrix(dir.path(), Some(&vault), AgentsView::ByModel);
        assert_eq!(by_m.len(), by_h.len());
        let sorted_models: Vec<&str> = by_m.iter().map(|r| r.model.as_str()).collect();
        let mut expected = sorted_models.clone();
        expected.sort();
        assert_eq!(sorted_models, expected);
    }
}
