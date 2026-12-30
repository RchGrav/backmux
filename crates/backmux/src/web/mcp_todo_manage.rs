//! Operator management for Todo MCP and the private tunnel.
use super::*;
use serde::Deserialize;

fn require_operator_mutation(state: &WebState, headers: &HeaderMap) -> Result<(), Response> {
    if headers.contains_key(header::ORIGIN) && !check_same_origin(headers) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"ok": false, "error": "Cross-origin request rejected."})),
        )
            .into_response());
    }
    if state.auth.session_role(headers) != Some(Role::Operator) {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"ok": false, "error": "Operator authentication required."})),
        )
            .into_response());
    }
    if let Err(msg) = state.auth.verify_mutation_csrf(headers) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"ok": false, "error": msg})),
        )
            .into_response());
    }
    Ok(())
}

pub(super) async fn todo_mcp_status_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
) -> Response {
    if state.auth.session_role(&headers).is_none() {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"ok": false, "error": "Sign in required."})),
        )
            .into_response();
    }
    let cfg = WebConfigFile::load(&state.store_dir);
    let origin = request_origin(&state, &headers);
    let proj_root = match TodoMcpHttpState::resolve_default_project(&state, &cfg) {
        Ok(project) => project,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"ok": false, "error": error})),
            )
                .into_response()
        }
    };
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "enabled": cfg.todo_mcp_enabled,
            "endpoint": format!("{origin}/mcp/todo"),
            "path": "/mcp/todo",
            "protected_resource_metadata": format!("{origin}/.well-known/oauth-protected-resource"),
            "authorization_server_metadata": format!("{origin}/.well-known/oauth-authorization-server"),
            "project_root": proj_root.display().to_string(),
            "active_grants": state.todo_mcp.oauth.active_grant_count(),
            "grants": state.todo_mcp.oauth.list_grants_sanitized(),
        })),
    )
        .into_response()
}

#[derive(Deserialize, Default)]
pub(super) struct TodoMcpConfigPatch {
    enabled: Option<bool>,
    project: Option<String>,
    revoke_grant_id: Option<String>,
}

pub(super) async fn todo_mcp_config_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
    Json(req): Json<TodoMcpConfigPatch>,
) -> Response {
    if let Err(resp) = require_operator_mutation(&state, &headers) {
        return resp;
    }
    if let Some(gid) = req.revoke_grant_id.as_deref().filter(|s| !s.is_empty()) {
        if state.todo_mcp.oauth.revoke_grant_by_id(gid).is_err() {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not persist OAuth revocation.",
            )
                .into_response();
        }
        state.todo_mcp.evict_grant_sessions(gid);
    }
    let mut cfg = WebConfigFile::load(&state.store_dir);
    if let Some(en) = req.enabled {
        cfg.todo_mcp_enabled = en;
    }
    if let Some(proj) = req.project {
        let trimmed = proj.trim();
        if trimmed.is_empty() {
            cfg.todo_mcp_project = None;
        } else {
            match crate::api::projects::resolve_registered_project_strict(
                &state.store_dir,
                Some(&state.project_root),
                trimmed,
            ) {
                Ok(entry) => cfg.todo_mcp_project = Some(entry.root.display().to_string()),
                Err(msg) => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({"ok": false, "error": msg})),
                    )
                        .into_response()
                }
            }
        }
    }
    if let Err(e) = cfg.save(&state.store_dir) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"ok": false, "error": e})),
        )
            .into_response();
    }
    state
        .todo_mcp
        .sessions
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clear();
    state.todo_mcp.changes.send_replace(());
    state.events.publish("todo_mcp_config");
    state.status.update(|st| {
        st.todo_mcp_enabled = cfg.todo_mcp_enabled;
        st.todo_mcp_path = cfg.todo_mcp_enabled.then(|| "/mcp/todo".into());
        st.todo_mcp_project = cfg.todo_mcp_project.clone();
    });
    (
        StatusCode::OK,
        Json(json!({"ok": true, "enabled": cfg.todo_mcp_enabled, "project": cfg.todo_mcp_project})),
    )
        .into_response()
}

pub(super) async fn tunnel_status_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
) -> Response {
    if state.auth.session_role(&headers).is_none() {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"ok": false, "error": "Sign in required."})),
        )
            .into_response();
    }
    match tokio::task::spawn_blocking(move || {
        let status = read_live_tunnel_status(&state.store_dir);
        let config = TunnelConfigFile::load(&state.store_dir);
        json!({"ok": true, "status": status, "config": config})
    })
    .await
    {
        Ok(value) => (StatusCode::OK, Json(value)).into_response(),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"ok": false, "error": error.to_string()})),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
pub(super) struct TunnelControlReq {
    action: String,
    #[serde(default)]
    arguments: Value,
}

pub(super) async fn tunnel_control_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
    Json(req): Json<TunnelControlReq>,
) -> Response {
    if let Err(resp) = require_operator_mutation(&state, &headers) {
        return resp;
    }
    let store = state.store_dir.clone();
    let proj = state.project_root.clone();
    let action = req.action.clone();
    let args = req.arguments.clone();
    let res = tokio::task::spawn_blocking(move || match action.as_str() {
        "configure" => {
            let cfg = apply_tunnel_config_patch(&store, &args)?;
            let st = read_live_tunnel_status(&store);
            Ok(json!({"ok": true, "config": cfg, "status": st}))
        }
        "start" => {
            let st = start_tunnel_service(&store, Some(&proj))?;
            Ok(json!({"ok": true, "status": st}))
        }
        "stop" => {
            let st = stop_tunnel_service(&store)?;
            Ok(json!({"ok": true, "status": st}))
        }
        "restart" => {
            let st = restart_tunnel_service(&store, Some(&proj))?;
            Ok(json!({"ok": true, "status": st}))
        }
        other => Err(format!("Unknown tunnel action '{other}'.")),
    })
    .await;
    match res {
        Ok(Ok(val)) => (StatusCode::OK, Json(val)).into_response(),
        Ok(Err(msg)) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"ok": false, "error": msg})),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"ok": false, "error": e.to_string()})),
        )
            .into_response(),
    }
}
