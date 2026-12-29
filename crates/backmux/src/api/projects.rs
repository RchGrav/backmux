//! Multi-project registry (`<store>/projects/index.json`), strict registered-root
//! validation, and typed `project.list` / `project.add` API handlers (#159).
use super::{native::Runner, Reply};
use crate::project::Project;
use crate::vault::mask::mask_json_value;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
#[cfg(not(feature = "ai"))]
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

/// One project registered in `<store>/projects/index.json` (or active in the session).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RegisteredProject {
    pub project_id: String,
    pub name: String,
    pub root: PathBuf,
    pub scope: String,
    pub integration_branch: String,
    pub ticket_count: i64,
    pub open_count: i64,
    pub active: bool,
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Expand a leading `~` or `~/` against the local user's home directory.
pub(crate) fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        if let Ok(home) = crate::util::sys::resolve_home_dir() {
            return home;
        }
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Ok(home) = crate::util::sys::resolve_home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(trimmed)
}

/// Compute a deterministic canonical `project_id` for a project root.
pub(crate) fn derive_project_id(project_root: &Path) -> String {
    #[cfg(feature = "ai")]
    {
        crate::api::tasks::issues::todo::auto_replicate::derive_project_id(project_root)
    }
    #[cfg(not(feature = "ai"))]
    {
        if let Ok(out) = Command::new("git")
            .args(["rev-list", "--max-parents=0", "HEAD"])
            .current_dir(project_root)
            .output()
        {
            if out.status.success() {
                if let Some(first) = String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .map(str::trim)
                    .find(|l| l.len() >= 12 && l.bytes().all(|b| b.is_ascii_hexdigit()))
                {
                    return format!("git:{}", first.to_ascii_lowercase());
                }
            }
        }
        if let Some(proj) = Project::resolve(project_root) {
            return format!("scope:{}", proj.scope);
        }
        format!("path:{}", project_root.display())
    }
}

fn read_raw_index(store_dir: &Path) -> BTreeMap<String, String> {
    if store_dir.as_os_str().is_empty() {
        return BTreeMap::new();
    }
    std::fs::read_to_string(store_dir.join("projects").join("index.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn write_raw_index(store_dir: &Path, map: &BTreeMap<String, String>) -> Result<(), String> {
    if store_dir.as_os_str().is_empty() {
        return Ok(());
    }
    let dir = store_dir.join("projects");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    let idx_path = dir.join("index.json");
    let tmp = dir.join(format!(".index.{}.{}.tmp", std::process::id(), now_ms()));
    let bytes = serde_json::to_vec_pretty(map).map_err(|e| e.to_string())?;
    let mut f = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&tmp)
        .map_err(|e| format!("Cannot write {}: {e}", tmp.display()))?;
    if let Err(e) = f.write_all(&bytes).and_then(|()| f.sync_all()) {
        drop(f);
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Cannot flush {}: {e}", tmp.display()));
    }
    drop(f);
    std::fs::rename(&tmp, &idx_path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("Cannot save {}: {e}", idx_path.display())
    })
}

/// Persist `(project_id, root)` in `<store>/projects/index.json` without overwriting
/// an unrelated existing local clone that happens to share the same initial git commit.
pub(crate) fn register_project_in_index(
    store_dir: &Path,
    proj: &Project,
) -> Result<String, String> {
    let primary_id = derive_project_id(&proj.root);
    if store_dir.as_os_str().is_empty() {
        return Ok(primary_id);
    }
    let mut map = read_raw_index(store_dir);
    let root_str = proj.root.to_string_lossy().into_owned();

    // Remove stale keys that already point to this exact checkout root (e.g. pre-commit scope key).
    let stale_keys: Vec<String> = map
        .iter()
        .filter(|(k, v)| *v == &root_str && *k != &primary_id)
        .map(|(k, _)| k.clone())
        .collect();
    let mut changed = !stale_keys.is_empty();
    for k in stale_keys {
        map.remove(&k);
    }

    let chosen_key = match map.get(&primary_id) {
        Some(existing) if existing == &root_str => primary_id,
        Some(existing) => {
            let other_valid = Path::new(existing)
                .canonicalize()
                .ok()
                .and_then(|p| Project::resolve(&p))
                .is_some_and(|other| other.scope != proj.scope);
            if other_valid {
                format!("scope:{}", proj.scope)
            } else {
                primary_id
            }
        }
        None => primary_id,
    };

    if map.get(&chosen_key) != Some(&root_str) {
        map.insert(chosen_key.clone(), root_str);
        changed = true;
    }
    if changed {
        write_raw_index(store_dir, &map)?;
    }
    Ok(chosen_key)
}

#[cfg(feature = "ai")]
fn read_ticket_counts(store_dir: &Path, scope: &str) -> (i64, i64) {
    use rusqlite::{Connection, OpenFlags};
    use std::os::unix::fs::MetadataExt;
    use std::time::Duration;

    if store_dir.as_os_str().is_empty() || scope.is_empty() {
        return (0, 0);
    }
    let dir = store_dir.join("tasks");
    let Ok(dir_meta) = std::fs::symlink_metadata(&dir) else {
        return (0, 0);
    };
    if !dir_meta.is_dir() || dir_meta.uid() != unsafe { libc::geteuid() } {
        return (0, 0);
    }
    let Ok(real_dir) = dir.canonicalize() else {
        return (0, 0);
    };
    let real_path = real_dir.join(format!("{scope}.sqlite"));
    if !std::fs::symlink_metadata(&real_path).is_ok_and(|m| m.is_file()) {
        return (0, 0);
    }
    let lock_path = real_path.with_extension("sqlite.lock");
    let _lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .mode(0o600)
        .open(&lock_path)
        .ok()
        .filter(|f| f.lock_shared().is_ok());
    let Ok(conn) = Connection::open_with_flags(
        &real_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    ) else {
        return (0, 0);
    };
    let _ = conn.busy_timeout(Duration::from_millis(150));
    conn.query_row(
        "SELECT COUNT(*),
                COALESCE(SUM(CASE WHEN lower(trim(state)) NOT IN
                    ('done','closed','duplicate','wont-fix','cancelled','canceled','rejected')
                THEN 1 ELSE 0 END), 0)
         FROM issues",
        [],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
    )
    .unwrap_or((0, 0))
}

#[cfg(not(feature = "ai"))]
fn read_ticket_counts(_store_dir: &Path, _scope: &str) -> (i64, i64) {
    (0, 0)
}

fn build_entry(
    store_dir: &Path,
    key_hint: Option<&str>,
    proj: &Project,
    active_scope: Option<&str>,
) -> RegisteredProject {
    let (ticket_count, open_count) = read_ticket_counts(store_dir, &proj.scope);
    let integration_branch = Project::integration_branch(&proj.root)
        .ok()
        .flatten()
        .unwrap_or_else(|| "dev".into());
    let project_id = key_hint
        .filter(|k| !k.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| derive_project_id(&proj.root));
    RegisteredProject {
        project_id,
        name: proj.display_name(),
        root: proj.root.clone(),
        scope: proj.scope.clone(),
        integration_branch,
        ticket_count,
        open_count,
        active: active_scope.is_some_and(|s| s == proj.scope),
    }
}

/// Deterministically list all projects registered in `<store>/projects/index.json`
/// (filtering to existing local directories) plus the caller's active `project_root`.
pub(crate) fn list_registered_projects(
    store_dir: &Path,
    active_cwd: Option<&Path>,
) -> Vec<RegisteredProject> {
    let active_proj = active_cwd.and_then(Project::resolve);
    if let Some(ap) = &active_proj {
        if !store_dir.as_os_str().is_empty() && store_dir.exists() {
            let _ = register_project_in_index(store_dir, ap);
        }
    }
    let active_scope = active_proj.as_ref().map(|p| p.scope.as_str());
    let map = read_raw_index(store_dir);

    let mut seen_scopes = HashSet::new();
    let mut entries = Vec::new();

    for (key, raw_root) in &map {
        let p = Path::new(raw_root);
        if !p.is_dir() {
            continue;
        }
        let Some(proj) = Project::resolve(p) else {
            continue;
        };
        if seen_scopes.insert(proj.scope.clone()) {
            entries.push(build_entry(store_dir, Some(key), &proj, active_scope));
        }
    }

    if let Some(ap) = &active_proj {
        if seen_scopes.insert(ap.scope.clone()) {
            entries.push(build_entry(store_dir, None, ap, active_scope));
        }
    }

    // Sort active first or alphabetically by case-insensitive name then root for deterministic UI order.
    entries.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.root.cmp(&b.root))
    });
    entries
}

/// Validate `raw_path` is an existing directory, register it in `<store>/projects/index.json`,
/// ensure its Todo SQLite journal opens cleanly, and return the `RegisteredProject`.
pub(crate) fn add_registered_project(
    store_dir: &Path,
    raw_path: &str,
    active_cwd: Option<&Path>,
) -> Result<RegisteredProject, Reply> {
    let action = "project.add";
    let trimmed = raw_path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(Reply::fail(
            "invalid_operand",
            "Provide an existing project directory path.",
            action,
        ));
    }
    let expanded = expand_tilde(trimmed);
    let canon = expanded.canonicalize().map_err(|_| {
        Reply::fail(
            "not_found",
            &format!("Project directory '{}' does not exist.", trimmed),
            action,
        )
    })?;
    if !canon.is_dir() {
        return Err(Reply::fail(
            "invalid_project",
            &format!("'{}' is not a directory.", canon.display()),
            action,
        ));
    }
    let proj = Project::resolve(&canon).ok_or_else(|| {
        Reply::fail(
            "invalid_project",
            "Cannot resolve project directory.",
            action,
        )
    })?;
    let key = register_project_in_index(store_dir, &proj)
        .map_err(|e| Reply::fail("io_error", &e, action))?;
    #[cfg(feature = "ai")]
    if !store_dir.as_os_str().is_empty() {
        crate::api::tasks::issues::todo::ensure_project_journal(store_dir, &proj)?;
    }
    let active_scope = active_cwd.and_then(Project::resolve).map(|p| p.scope);
    Ok(build_entry(
        store_dir,
        Some(&key),
        &proj,
        active_scope.as_deref(),
    ))
}

/// Strictly resolve `selector` against ONLY already-registered projects in
/// `<store>/projects/index.json` plus `default_root`. Never allows arbitrary
/// filesystem traversal to unregistered directories.
pub(crate) fn resolve_registered_project_strict(
    store_dir: &Path,
    default_root: Option<&Path>,
    selector: &str,
) -> Result<RegisteredProject, String> {
    let sel = selector.trim();
    if sel.is_empty() || sel.contains('\0') {
        return Err("Provide a non-empty registered project identifier.".into());
    }
    let pool = list_registered_projects(store_dir, default_root);
    if let Some(hit) = pool
        .iter()
        .find(|p| p.project_id == sel || p.scope == sel)
    {
        return Ok(hit.clone());
    }
    // Check canonical root match ONLY against roots already present in `pool`.
    let candidate_path = expand_tilde(sel);
    if let Ok(canon) = candidate_path.canonicalize() {
        if let Some(hit) = pool.iter().find(|p| p.root == canon) {
            return Ok(hit.clone());
        }
    }
    // Exact-case unique name match, then case-insensitive unique name match.
    let exact_name: Vec<&RegisteredProject> = pool.iter().filter(|p| p.name == sel).collect();
    if exact_name.len() == 1 {
        return Ok(exact_name[0].clone());
    }
    if exact_name.len() > 1 {
        return Err(format!(
            "Project name '{sel}' matches multiple registered projects; use its project_id or path."
        ));
    }
    let ci_name: Vec<&RegisteredProject> = pool
        .iter()
        .filter(|p| p.name.eq_ignore_ascii_case(sel))
        .collect();
    if ci_name.len() == 1 {
        return Ok(ci_name[0].clone());
    }
    if ci_name.len() > 1 {
        return Err(format!(
            "Project name '{sel}' matches multiple registered projects; use its project_id or path."
        ));
    }
    Err(format!(
        "Project '{sel}' is not registered. Register it first via project.add or 'backmux todo projects add <dir>'."
    ))
}

/// Resolve a CLI `--project <dir|name>` / `-C <dir|name>` selector for a local user:
/// existing directory paths are canonicalized, resolved, and auto-registered in `index.json`;
/// non-path selectors are matched against `<store>/projects/index.json`.
pub(crate) fn resolve_cli_project(
    store_dir: &Path,
    default_cwd: Option<&Path>,
    selector: &str,
) -> Result<PathBuf, String> {
    let sel = selector.trim();
    if sel.is_empty() || sel.contains('\0') {
        return Err("Provide a project directory or registered project name.".into());
    }
    let expanded = expand_tilde(sel);
    if let Ok(canon) = expanded.canonicalize() {
        if !canon.is_dir() {
            return Err(format!("'{}' is not a directory.", canon.display()));
        }
        let proj = Project::resolve(&canon)
            .ok_or_else(|| format!("Cannot resolve project at '{}'.", canon.display()))?;
        if !store_dir.as_os_str().is_empty() {
            let _ = register_project_in_index(store_dir, &proj);
        }
        return Ok(proj.root);
    }
    resolve_registered_project_strict(store_dir, default_cwd, sel).map(|p| p.root)
}

impl Runner<'_> {
    pub(super) fn projects(&self, name: &str, x: &Value) -> Result<Reply, Reply> {
        let active_cwd = self
            .config
            .caller
            .cwd
            .clone()
            .or_else(|| std::env::current_dir().ok());
        let mut data = match name {
            "project.list" => {
                let list = list_registered_projects(&self.config.store_dir, active_cwd.as_deref());
                let active_id = list
                    .iter()
                    .find(|p| p.active)
                    .map(|p| p.project_id.clone());
                json!({
                    "projects": list,
                    "active_project_id": active_id,
                })
            }
            "project.add" => {
                if !(self.config.caller.operator || self.config.caller.local_account) {
                    return Err(Reply::fail(
                        "forbidden",
                        "Registering a project requires operator or local account access.",
                        name,
                    ));
                }
                let raw = x["path"].as_str().ok_or_else(|| {
                    Reply::fail("invalid_operand", "Provide a project path.", name)
                })?;
                let entry = add_registered_project(
                    &self.config.store_dir,
                    raw,
                    active_cwd.as_deref(),
                )?;
                json!({ "project": entry })
            }
            _ => return Err(Reply::fail("unknown_method", "Unknown project operation.", name)),
        };
        if let Some(masker) = self.masker {
            mask_json_value(&mut data, masker);
        }
        Ok(Reply::ok(data))
    }
}

#[cfg(all(test, feature = "ai"))]
mod tests {
    use super::*;
    use crate::api::{self, CallerScope};
    use std::fs;
    use std::os::unix::fs::DirBuilderExt;

    fn open_host(store: &Path, cwd: &Path, operator: bool) -> api::Host {
        api::Host::open(api::Config {
            session_id: "proj-test".into(),
            store_dir: store.to_path_buf(),
            control: true,
            caller: CallerScope {
                operator,
                local_account: operator,
                cwd: Some(cwd.to_path_buf()),
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap()
    }

    /// Project A vs Project B ticket isolation, registration, and strict path checks.
    #[test]
    fn project_add_list_and_strict_ticket_isolation() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("store");
        let proj_a = dir.path().join("alpha");
        let proj_b = dir.path().join("beta");
        let unreg = dir.path().join("unregistered");
        fs::DirBuilder::new().recursive(true).mode(0o700).create(store.join("tasks")).unwrap();
        for p in [&proj_a, &proj_b, &unreg] {
            fs::create_dir_all(p.join(".git")).unwrap();
        }
        let mut host_a = open_host(&store, &proj_a, true);
        let bad = host_a.call("project.add", json!({ "path": dir.path().join("missing").to_string_lossy() }), None).unwrap();
        assert_eq!(bad.body["status"], "error");

        let mut viewer = open_host(&store, &proj_a, false);
        let denied = viewer.call("project.add", json!({ "path": proj_b.to_string_lossy() }), None).unwrap();
        assert_eq!(denied.body["error"]["code"], "forbidden");

        let added_b = host_a.call("project.add", json!({ "path": proj_b.to_string_lossy() }), None).unwrap();
        assert_eq!(added_b.body["status"], "ok", "{}", added_b.body);
        assert_eq!(host_a.call("todo.create", json!({ "title": "Alpha only ticket" }), None).unwrap().body["status"], "ok");

        let mut host_b = open_host(&store, &proj_b, true);
        assert_eq!(host_b.call("todo.list", json!({ "state": "all" }), None).unwrap().body["data"]["issues"].as_array().unwrap().len(), 0);
        assert_eq!(host_b.call("todo.create", json!({ "title": "Beta ticket 1" }), None).unwrap().body["status"], "ok");
        assert_eq!(host_b.call("todo.create", json!({ "title": "Beta ticket 2" }), None).unwrap().body["status"], "ok");

        let ls_a = host_a.call("todo.list", json!({ "state": "all" }), None).unwrap();
        let issues_a = ls_a.body["data"]["issues"].as_array().unwrap();
        assert_eq!(issues_a.len(), 1);
        assert_eq!(issues_a[0]["title"], "Alpha only ticket");

        let listed = host_a.call("project.list", json!({}), None).unwrap();
        let rows = listed.body["data"]["projects"].as_array().unwrap();
        assert_eq!(rows.len(), 2, "{rows:?}");
        let row_a = rows.iter().find(|r| r["name"] == "alpha").unwrap();
        let row_b = rows.iter().find(|r| r["name"] == "beta").unwrap();
        assert_eq!((row_a["ticket_count"].as_i64(), row_a["open_count"].as_i64(), row_a["active"].as_bool()), (Some(1), Some(1), Some(true)));
        assert_eq!((row_b["ticket_count"].as_i64(), row_b["open_count"].as_i64(), row_b["active"].as_bool()), (Some(2), Some(2), Some(false)));

        assert!(resolve_registered_project_strict(&store, Some(&proj_a), "beta").is_ok());
        assert!(resolve_registered_project_strict(&store, Some(&proj_a), &unreg.to_string_lossy()).is_err());
        assert!(resolve_registered_project_strict(&store, Some(&proj_a), &format!("{}/../unregistered", proj_a.display())).is_err());
    }
}
