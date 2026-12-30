//! Free private workspace storage and native harness launch helpers.
pub use super::launch_claim::{
    detect_persona_harness_launch, finalize_persona_launch, preclaim_persona_for_launch,
    rollback_persona_launch, PersonaLaunchReservation,
};
use super::store::PersonaStore;
use super::{now_ms, PersonaAccount};
use rusqlite::params;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// True if `name` is empty or matches a built-in harness name (with optional `-<N>` suffix).
pub fn is_default_harness_launch_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return true;
    }
    let stem = match trimmed.rsplit_once('-') {
        Some((base, suffix))
            if !base.is_empty()
                && !suffix.is_empty()
                && suffix.bytes().all(|b| b.is_ascii_digit()) =>
        {
            base
        }
        _ => trimmed,
    };
    crate::agent_registry::find_harness(stem).is_some()
}

/// Canonical directory for a persona's persistent private workspace (`<store_dir>/workspaces/<persona_id>`).
pub fn personal_workspace_dir(store_dir: &Path, persona_id: &str) -> PathBuf {
    store_dir.join("workspaces").join(persona_id)
}

fn ensure_workspace_files(ws_dir: &Path, account: &PersonaAccount) -> Result<(), String> {
    if let Some(parent) = ws_dir.parent() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(|e| format!("cannot create workspaces root: {e}"))?;
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(ws_dir)
        .map_err(|e| format!("cannot create personal workspace: {e}"))?;
    let readme = ws_dir.join("README.md");
    if !readme.exists() {
        let content = format!(
            "# Personal Workspace — {} ({})\n\nPersistent private continuity directory across reincarnations.\nKeep scratch scripts, checklists, and cross-session notes here.\n",
            account.display_name, account.persona_id
        );
        let mut f = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&readme)
            .map_err(|e| format!("cannot initialize workspace README.md: {e}"))?;
        f.write_all(content.as_bytes())
            .map_err(|e| format!("cannot write workspace README.md: {e}"))?;
    }
    Ok(())
}

/// Resolve an already-purchased personal workspace directory (ensuring it exists on disk if `has_personal_workspace` synced).
pub fn existing_personal_workspace(store_dir: &Path, account: &PersonaAccount) -> Option<PathBuf> {
    if store_dir.as_os_str().is_empty() {
        return None;
    }
    let ws = personal_workspace_dir(store_dir, &account.persona_id);
    if ws.is_dir() {
        return Some(ws);
    }
    if account.has_personal_workspace && ensure_workspace_files(&ws, account).is_ok() {
        return Some(ws);
    }
    None
}

/// Create or reopen a persistent private workspace without changing review accounting.
pub fn ensure_personal_workspace(
    store: &PersonaStore,
    store_dir: &Path,
    persona_selector: &str,
    _actor_id: &str,
) -> Result<(PersonaAccount, PathBuf, bool), String> {
    let initial = store
        .resolve(persona_selector)?
        .ok_or_else(|| format!("Unknown persona '{persona_selector}'."))?;
    if initial.consolidated_into.is_some() {
        return Err("Use the continuing persona's workspace.".into());
    }
    let ws_dir = personal_workspace_dir(store_dir, &initial.persona_id);
    let created = !ws_dir.is_dir();
    ensure_workspace_files(&ws_dir, &initial)?;
    if !initial.has_personal_workspace {
        store
            .db
            .execute(
                "UPDATE personas SET has_personal_workspace=1, updated_ms=?1 WHERE persona_id=?2",
                params![now_ms(), initial.persona_id],
            )
            .map_err(|e| e.to_string())?;
    }
    Ok((
        store.get_by_id(&initial.persona_id)?.unwrap(),
        ws_dir,
        created,
    ))
}
