//! Split routes from `web/api.rs`: git diff and recording HTML player export.
use super::api::WebState;
use super::auth::Role;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path as FsPath, PathBuf};
use std::process::Command;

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
    let workspace = q.workspace.map(PathBuf::from);
    let project_root = state.project_root.clone();
    let store_dir = state.store_dir.clone();
    let store_scope = state.store_scope.clone();
    let base = q
        .base
        .filter(|b| !b.is_empty() && !b.starts_with('-') && b.len() <= 128)
        .unwrap_or_else(|| state.integration_branch.clone());
    let res = tokio::task::spawn_blocking(move || {
        let candidate = workspace
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| project_root.clone());
        let Some(safe_root) = resolve_safe_git_dir(&candidate, &project_root, &store_dir, &store_scope) else {
            return Err((
                StatusCode::FORBIDDEN,
                "Workspace path is outside permitted git checkouts.".to_owned(),
            ));
        };
        read_git_diff(&safe_root, &base).map_err(|e| (StatusCode::BAD_REQUEST, e))
    })
    .await;
    match res {
        Ok(Ok(val)) => (StatusCode::OK, Json(val)).into_response(),
        Ok(Err((code, e))) => (code, Json(json!({"error": e}))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))).into_response(),
    }
}

fn dir_identity(path: &FsPath) -> Option<String> {
    let m = path.symlink_metadata().ok()?;
    if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } {
        return None;
    }
    let created = m
        .created()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    Some(format!("{}:{}:{created}", m.dev(), m.ino()))
}

fn is_registered_project_workspace(cand: &FsPath, store_dir: &FsPath, store_scope: &str) -> bool {
    if store_scope.len() != 64 || !store_scope.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let tasks_dir = store_dir.join("tasks");
    for dir in cand.ancestors() {
        if !dir
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("BM-"))
        {
            continue;
        }
        let pointer = tasks_dir.join(format!(
            "workspace-{:x}",
            Sha256::digest(dir.as_os_str().as_encoded_bytes())
        ));
        let Ok(mut f) = File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&pointer)
        else {
            continue;
        };
        if !f.metadata().is_ok_and(|m| m.is_file() && m.len() <= 512) {
            continue;
        }
        let mut text = String::new();
        if f.read_to_string(&mut text).is_err() {
            continue;
        }
        let Some((scope, key)) = text.split_once('\n') else {
            continue;
        };
        if scope == store_scope && dir_identity(dir).as_deref() == Some(key) {
            return true;
        }
    }
    false
}

/// Resolve and authorize a git checkout path, returning the canonicalized
/// `PathBuf` so callers never re-resolve symlinks between check and `git -C`.
fn resolve_safe_git_dir(
    candidate: &FsPath,
    project_root: &FsPath,
    store_dir: &FsPath,
    store_scope: &str,
) -> Option<PathBuf> {
    let cand = candidate.canonicalize().ok()?;
    if !cand.is_dir() {
        return None;
    }
    let proj = project_root.canonicalize().ok()?;
    if cand == proj || cand.starts_with(&proj) {
        return Some(cand);
    }
    if is_registered_project_workspace(&cand, store_dir, store_scope) && cand.join(".git").exists() {
        return Some(cand);
    }
    None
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
        store.join(format!("{target}.pinot")),
        store.join("logs").join(format!("{target}.pinot")),
    ];
    let Some(base) = candidates.into_iter().find(|p| p.exists()) else {
        return Err(format!("Pinot recording not found for {target} run {run}."));
    };
    let (archive, _) = th::pinot::chunks::open(&base)
        .map_err(|e| format!("Failed to read recording: {e}"))?;
    let mut html = th::pinot::export::export_html(&archive, &format!("{target} · run {run}"))
        .map_err(|e| format!("Failed to export player HTML: {e:?}"))?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    #[test]
    fn resolve_safe_git_dir_blocks_bm_bypass_and_symlinks_and_allows_registered_workspaces() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("store");
        let project = dir.path().join("proj");
        let nested = project.join("sub");
        let outside_bm = dir.path().join("evil-BM-99");
        let reg_bm = dir.path().join("workspaces").join("BM-42");
        fs::create_dir_all(store.join("tasks")).unwrap();
        fs::create_dir_all(&nested).unwrap();
        fs::create_dir_all(outside_bm.join(".git")).unwrap();
        fs::create_dir_all(reg_bm.join(".git")).unwrap();
        let escape_link = project.join("escape");
        symlink(&outside_bm, &escape_link).unwrap();

        let scope = "a".repeat(64);
        let other_scope = "b".repeat(64);
        let canon_proj = project.canonicalize().unwrap();
        let canon_nested = nested.canonicalize().unwrap();
        let canon_reg = reg_bm.canonicalize().unwrap();

        // Project root and nested subpaths return canonicalized PathBuf.
        assert_eq!(resolve_safe_git_dir(&project, &project, &store, &scope), Some(canon_proj));
        assert_eq!(resolve_safe_git_dir(&nested, &project, &store, &scope), Some(canon_nested));
        // Symlink inside project pointing outside is rejected.
        assert_eq!(resolve_safe_git_dir(&escape_link, &project, &store, &scope), None);
        // Unregistered external "BM-*" git repo is rejected (no substring bypass).
        assert_eq!(resolve_safe_git_dir(&outside_bm, &project, &store, &scope), None);
        assert_eq!(resolve_safe_git_dir(&reg_bm, &project, &store, &scope), None);

        // Register BM-42 in private store/tasks/workspace-<sha256> for `scope`.
        let key = dir_identity(&canon_reg).unwrap();
        let ptr = store.join("tasks").join(format!(
            "workspace-{:x}",
            Sha256::digest(canon_reg.as_os_str().as_encoded_bytes())
        ));
        fs::write(&ptr, format!("{scope}\n{key}")).unwrap();

        // Matching project scope succeeds with canonical path; different project scope is rejected.
        assert_eq!(resolve_safe_git_dir(&reg_bm, &project, &store, &scope), Some(canon_reg));
        assert_eq!(resolve_safe_git_dir(&reg_bm, &project, &store, &other_scope), None);
    }
}
