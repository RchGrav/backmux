//! Split routes from `web/api.rs`: git diff and recording HTML player export.
use super::api::WebState;
use super::auth::Role;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path as FsPath, PathBuf};
use std::process::Command;
#[cfg(feature = "player")]
use th::rec::file::Recording;
#[cfg(feature = "player")]
use th::rec::html::{Export, HtmlOptions, Theme, HTML_CTRL_ALL, HTML_STREAM};

#[derive(Deserialize)]
pub(super) struct GitDiffQuery {
    workspace: Option<String>,
    #[serde(default)]
    base: Option<String>,
}

pub(super) async fn handle_git_diff(
    State(state): State<WebState>,
    headers: HeaderMap,
    Query(q): Query<GitDiffQuery>,
) -> Response {
    if state.auth.session_role(&headers).is_none() {
        return (StatusCode::UNAUTHORIZED, Json(json!({"error": "Sign in required."}))).into_response();
    }
    let root = q
        .workspace
        .as_deref()
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_dir())
        .unwrap_or_else(|| state.project_root.clone());
    let base = q
        .base
        .filter(|b| !b.is_empty() && !b.starts_with('-') && b.len() <= 128)
        .unwrap_or_else(|| state.integration_branch.clone());
    if !is_safe_git_dir(&root, &state.project_root) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Workspace path is outside permitted git checkouts."})),
        )
            .into_response();
    }
    let res = tokio::task::spawn_blocking(move || read_git_diff(&root, &base)).await;
    match res {
        Ok(Ok(val)) => (StatusCode::OK, Json(val)).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))).into_response(),
    }
}

fn is_safe_git_dir(candidate: &FsPath, project_root: &FsPath) -> bool {
    let Ok(cand) = candidate.canonicalize() else {
        return false;
    };
    let Ok(proj) = project_root.canonicalize() else {
        return false;
    };
    if cand == proj || cand.starts_with(&proj) {
        return true;
    }
    cand.join(".git").exists() && cand.to_str().is_some_and(|s| s.contains("BM-"))
}

fn read_git_diff(repo: &FsPath, base: &str) -> Result<Value, String> {
    let range = format!("{base}...HEAD");
    let diff_out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["diff", "--no-color", "--stat=120", &range])
        .output()
        .map_err(|e| format!("git diff --stat failed: {e}"))?;
    let patch_out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["diff", "--no-color", &range])
        .output()
        .map_err(|e| format!("git diff failed: {e}"))?;
    let branch_out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["branch", "--show-current"])
        .output()
        .ok();
    let head_out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok();

    let (stat, patch, source) = if patch_out.status.success() {
        (
            String::from_utf8_lossy(&diff_out.stdout).to_string(),
            String::from_utf8_lossy(&patch_out.stdout).to_string(),
            range,
        )
    } else {
        let wt_stat = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["diff", "--no-color", "--stat=120", "HEAD"])
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default();
        let wt_patch = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["diff", "--no-color", "HEAD"])
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default();
        (wt_stat, wt_patch, "HEAD (working tree)".into())
    };
    const MAX_PATCH: usize = 256 * 1024;
    let truncated = patch.len() > MAX_PATCH;
    let patch = if truncated { patch[..MAX_PATCH].to_string() } else { patch };
    Ok(json!({
        "repo": repo.display().to_string(),
        "source": source,
        "branch": branch_out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()),
        "head": head_out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()),
        "stat": stat,
        "diff": patch,
        "truncated": truncated,
    }))
}

#[derive(Deserialize)]
pub(super) struct PlayerQuery {
    at_ms: Option<u64>,
}

pub(super) async fn handle_recording_player(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((target, run)): Path<(String, u64)>,
    Query(q): Query<PlayerQuery>,
) -> Response {
    if state.auth.session_role(&headers) != Some(Role::Operator) {
        return (
            StatusCode::FORBIDDEN,
            "Full recording HTML player requires an operator session; viewers may use masked frame reconstruction.",
        )
            .into_response();
    }
    if target.is_empty() || !target.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) {
        return (StatusCode::BAD_REQUEST, "Invalid recording target identifier.").into_response();
    }
    let store = state.store_dir.clone();
    let at_ms = q.at_ms;
    let res = tokio::task::spawn_blocking(move || export_run_player(&store, &target, run, at_ms)).await;
    match res {
        Ok(Ok(html)) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            html,
        )
            .into_response(),
        Ok(Err(e)) => (StatusCode::NOT_FOUND, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[cfg(not(feature = "player"))]
fn export_run_player(_store: &FsPath, _target: &str, _run: u64, _at_ms: Option<u64>) -> Result<String, String> {
    Err("HTML player export is not enabled in this build (FEAT_PLAYER=0).".into())
}

#[cfg(feature = "player")]
fn export_run_player(store: &FsPath, target: &str, run: u64, at_ms: Option<u64>) -> Result<String, String> {
    if let Some(res) = super::cord_ws::try_export_cord_html(store, target, run) {
        return res;
    }
    let candidates = [
        store.join("runs").join(target).join(format!("run-{run}.th6")),
        store.join(format!("{target}.th6")),
        store.join("logs").join(format!("{target}.th6")),
    ];
    let Some(base) = candidates.into_iter().find(|p| p.exists()) else {
        return Err(format!("Recording not found for {target} run {run}."));
    };
    let mut closing = base.as_os_str().to_owned();
    closing.push(".closing");
    let closing = PathBuf::from(closing);
    let mut tail = base.as_os_str().to_owned();
    tail.push(".tail");
    let tail = PathBuf::from(tail);
    let file = std::fs::File::open(&base).map_err(|e| format!("Failed to open recording: {e}"))?;
    let closing_bytes = closing.exists().then(|| std::fs::read(&closing).ok()).flatten();
    let tail_bytes = tail.exists().then(|| std::fs::read(&tail).ok()).flatten();
    let mut rec = Recording::from_file(file, closing_bytes.as_deref(), tail_bytes.as_deref())
        .map_err(|e| format!("Failed to read recording: {e:?}"))?;
    let mut out = Vec::new();
    let title = format!("{target} · run {run}");
    let export = Export {
        title: &title,
        theme: &Theme::default(),
        range_ns: None,
        level: None,
        page: true,
        crt: false,
        cols: None,
        progress: None,
    };
    let opts = HtmlOptions {
        controls: HTML_CTRL_ALL | HTML_STREAM,
        ..Default::default()
    };
    rec.export_html_with_options(&export, &opts, &mut out)
        .map_err(|e| format!("Failed to export player HTML: {e:?}"))?;
    let mut html = String::from_utf8(out).map_err(|e| format!("Player HTML UTF-8 error: {e}"))?;
    if let Some(ms) = at_ms.filter(|&v| v > 0) {
        let seek_js = format!(
            "<script>window.addEventListener('DOMContentLoaded',()=>{{const s=document.querySelector('[data-scrub]');if(s){{s.value=String(Math.min(Number(s.max)||0,{ms}/1000));s.dispatchEvent(new Event('input',{{bubbles:true}}));}}}});</script>"
        );
        if let Some(pos) = html.rfind("</body>") {
            html.insert_str(pos, &seek_js);
        } else {
            html.push_str(&seek_js);
        }
    }
    Ok(html)
}
