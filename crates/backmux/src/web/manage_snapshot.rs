//! Live web, Todo and MCP status snapshot shared by API and native panel clients.
use super::manage::{active_bound_open_url, local_base_url, read_operator_token_path};
use super::state::{read_live_status, WebConfigFile, WebStatusFile};
use crate::project::Project;
use serde_json::{json, Value};
use std::path::Path;

pub fn read_status_snapshot(store_dir: &Path, project_root: Option<&Path>) -> Value {
    let cfg = WebConfigFile::load(store_dir);
    let mut st = read_live_status(store_dir);
    if st.operator_token_path.is_none() {
        let op = read_operator_token_path(store_dir);
        if op.exists() {
            st.operator_token_path = Some(op.display().to_string());
        }
    }
    if st.viewer_token_path.is_none() {
        let vp = store_dir.join("web").join("viewer.token");
        if vp.exists() {
            st.viewer_token_path = Some(vp.display().to_string());
        }
    }
    let clean_url = active_bound_open_url(&st).ok();
    let todo_summary = project_root
        .and_then(Project::resolve)
        .map(|proj| {
            let api_cfg = crate::api::Config {
                store_dir: store_dir.to_path_buf(),
                caller: crate::api::CallerScope {
                    operator: true,
                    local_account: true,
                    cwd: Some(proj.root.clone()),
                    ..Default::default()
                },
                ..Default::default()
            };
            crate::api::Host::open(api_cfg)
                .ok()
                .and_then(|mut host| {
                    host.call("todo.status", json!({"limit": 1}), None)
                        .ok()
                        .map(|r| {
                            json!({
                                "project": proj.root.file_name().and_then(|n| n.to_str()).unwrap_or("project"),
                                "counts": r.body["data"]["counts"],
                                "supervisor_active": r.body["data"]["supervisor"]["active"],
                                "running": r.body["data"]["running"].as_array().map(|a| a.len()).unwrap_or(0),
                            })
                        })
                })
                .unwrap_or(Value::Null)
        })
        .unwrap_or(Value::Null);

    json!({
        "running": st.running,
        "pid": st.pid,
        "mode": if st.running { st.mode.as_str() } else { cfg.mode.as_str() },
        "tls": st.tls,
        "url": clean_url,
        "public_url": st.public_url,
        "status": st,
        "config": cfg,
        "todo": todo_summary,
        "todo_mcp": build_todo_mcp_snapshot(store_dir, project_root, &cfg, &st, clean_url.as_deref().unwrap_or(&local_base_url(&st, &cfg))),
        "mcp_tunnel": build_mcp_tunnel_snapshot(store_dir),
    })
}

#[cfg(feature = "ai")]
fn build_todo_mcp_snapshot(
    store_dir: &Path,
    project_root: Option<&Path>,
    cfg: &WebConfigFile,
    st: &WebStatusFile,
    clean_url: &str,
) -> Value {
    let base = st
        .public_url
        .as_deref()
        .unwrap_or(clean_url)
        .trim_end_matches('/');
    let proj = cfg
        .todo_mcp_project
        .clone()
        .or_else(|| st.todo_mcp_project.clone())
        .or_else(|| project_root.map(|p| p.display().to_string()));
    json!({
        "enabled": cfg.todo_mcp_enabled,
        "running": st.running && cfg.todo_mcp_enabled,
        "path": "/mcp/todo",
        "endpoint": format!("{base}/mcp/todo"),
        "local_endpoint": format!("{clean_url}/mcp/todo"),
        "protected_resource_metadata": format!("{base}/.well-known/oauth-protected-resource"),
        "authorization_server_metadata": format!("{base}/.well-known/oauth-authorization-server"),
        "project": proj,
        "active_oauth_grants": super::mcp_oauth::count_saved_oauth_grants(store_dir),
    })
}

#[cfg(not(feature = "ai"))]
fn build_todo_mcp_snapshot(
    _store_dir: &Path,
    _project_root: Option<&Path>,
    _cfg: &WebConfigFile,
    _st: &WebStatusFile,
    _clean_url: &str,
) -> Value {
    Value::Null
}

#[cfg(feature = "ai")]
fn build_mcp_tunnel_snapshot(store_dir: &Path) -> Value {
    serde_json::to_value(crate::mcp::tunnel::read_live_tunnel_status(store_dir))
        .unwrap_or(Value::Null)
}

#[cfg(not(feature = "ai"))]
fn build_mcp_tunnel_snapshot(_store_dir: &Path) -> Value {
    Value::Null
}
