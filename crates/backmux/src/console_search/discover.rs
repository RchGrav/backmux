//! Source discovery for `.backmux/` FTS5 console search.

use super::extract::{read_regular_bounded, SourceFormat};
use crate::agent_registry::AgentMatcher;
use crate::project::Project;
use crate::util::sys::resolve_home_dir;
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const MAX_META_BYTES: u64 = 256 * 1024;

#[derive(Clone, Debug)]
pub struct DiscoveredSource {
    pub session_id: String,
    pub path: PathBuf,
    pub format: SourceFormat,
    pub record_id: Option<String>,
    pub handle: Option<String>,
    pub harness: Option<String>,
    pub command: Option<String>,
    pub cwd: Option<String>,
    pub peer_target: Option<String>,
    pub file_size: i64,
    pub mtime_ms: i64,
}

pub(crate) fn file_stats(path: &Path) -> Option<(i64, i64)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.is_file() {
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as i64);
        return Some((meta.len() as i64, mtime));
    }
    if meta.is_dir() {
        let mut total = 0i64;
        let mut latest = 0i64;
        for entry in fs::read_dir(path).ok()?.flatten() {
            if let Ok(m) = entry.metadata() {
                if m.is_file() {
                    total = total.saturating_add(m.len() as i64);
                    let mt = m
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map_or(0, |d| d.as_millis() as i64);
                    if mt > latest {
                        latest = mt;
                    }
                }
            }
        }
        return Some((total, latest));
    }
    None
}

fn read_json_opt(path: &Path) -> Option<Value> {
    let bytes = read_regular_bounded(path, MAX_META_BYTES).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn json_str<'a>(val: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| val.get(*k).and_then(Value::as_str).filter(|s| !s.is_empty()))
}

fn format_argv(val: &Value) -> Option<String> {
    for ptr in [
        "/command",
        "/terminal/workload/argv",
        "/terminal/argv",
        "/argv",
        "/initial_launch/argv",
    ] {
        match val.pointer(ptr) {
            Some(Value::String(s)) if !s.is_empty() => return Some(s.clone()),
            Some(Value::Array(arr)) if !arr.is_empty() => {
                let parts: Vec<&str> = arr.iter().filter_map(Value::as_str).collect();
                if !parts.is_empty() {
                    return Some(parts.join(" "));
                }
            }
            _ => {}
        }
    }
    None
}

fn record_cwd(rec: &Value) -> Option<&str> {
    [
        rec["working"].as_str(),
        rec.pointer("/initial_launch/cwd").and_then(Value::as_str),
        rec.pointer("/observed/cwd").and_then(Value::as_str),
        rec.pointer("/terminal/workload/cwd").and_then(Value::as_str),
        rec.pointer("/terminal/cwd").and_then(Value::as_str),
    ]
    .into_iter()
    .flatten()
    .find(|s| !s.is_empty())
}

fn infer_harness(rec: &Value, matcher: &AgentMatcher) -> Option<String> {
    if let Some(h) = json_str(rec, &["harness"]) {
        return Some(h.to_owned());
    }
    for ptr in [
        "/terminal/workload/argv",
        "/terminal/argv",
        "/argv",
        "/initial_launch/argv",
    ] {
        if let Some(arr) = rec.pointer(ptr).and_then(Value::as_array) {
            let argv: Vec<&str> = arr.iter().filter_map(Value::as_str).collect();
            if let Some(name) = matcher.identify(&argv) {
                return Some(name.to_owned());
            }
        }
    }
    None
}

fn matches_project(project: &Project, cwd: Option<&str>, rec: &Value) -> bool {
    if let Some(scope) = rec["project_scope"].as_str().filter(|s| !s.is_empty()) {
        return scope == project.scope;
    }
    let Some(dir) = cwd else {
        return false;
    };
    Project::resolve(Path::new(dir)).is_some_and(|p| p.scope == project.scope)
}

fn find_store_media(store_dir: &Path, id: &str) -> Option<(PathBuf, SourceFormat)> {
    let dirs = [
        store_dir.to_path_buf(),
        store_dir.join("logs"),
        store_dir.join("recordings"),
    ];
    for dir in &dirs {
        let p = dir.join(format!("{id}.pinot"));
        if fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir() || (m.is_file() && m.len() > 0)) {
            return Some((p, SourceFormat::Pinot));
        }
    }
    for dir in &dirs {
        let p = dir.join(format!("{id}.spool"));
        if fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir()) && p.join("meta.bin").is_file() {
            return Some((p, SourceFormat::Spool));
        }
    }
    for dir in &dirs {
        let p = dir.join(format!("{id}.log"));
        if fs::symlink_metadata(&p).is_ok_and(|m| m.is_file() && m.len() > 0) {
            return Some((p, SourceFormat::Log));
        }
    }
    None
}

/// Discover project `.pinot` archives, spool directories, and Backmux process logs.
pub(crate) fn discover_sources(project: &Project, store_dir: &Path) -> Vec<DiscoveredSource> {
    let home = resolve_home_dir().unwrap_or_else(|_| PathBuf::from("."));
    let matcher = AgentMatcher::cached(&home);
    let mut out = Vec::new();
    let mut seen_paths: HashSet<PathBuf> = HashSet::new();
    let mut seen_ids: HashSet<String> = HashSet::new();

    // 1. Project-local `.backmux/recordings/*.pinot` and `.backmux/*.pinot`.
    for dir in [
        project.root.join(".backmux").join("recordings"),
        project.root.join(".backmux"),
    ] {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("pinot") {
                continue;
            }
            let Some((file_size, mtime_ms)) = file_stats(&path) else {
                continue;
            };
            let canon = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if !seen_paths.insert(canon) {
                continue;
            }
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("recording");
            let meta_path = dir.join(format!("{stem}.meta.json"));
            let meta = read_json_opt(&meta_path);
            let session_id = meta
                .as_ref()
                .and_then(|m| json_str(m, &["session_id"]))
                .unwrap_or(stem)
                .to_owned();
            if !seen_ids.insert(session_id.clone()) {
                continue;
            }
            let record_id = meta
                .as_ref()
                .and_then(|m| json_str(m, &["record_id"]))
                .map(str::to_owned);
            let handle = meta
                .as_ref()
                .and_then(|m| json_str(m, &["handle", "name"]))
                .map(str::to_owned);
            let harness = meta.as_ref().and_then(|m| infer_harness(m, &matcher));
            let command = meta.as_ref().and_then(format_argv);
            let cwd = meta
                .as_ref()
                .and_then(record_cwd)
                .map(str::to_owned)
                .or_else(|| Some(project.root.display().to_string()));
            let peer_target = meta
                .as_ref()
                .and_then(|m| json_str(m, &["peer_target"]))
                .map(str::to_owned)
                .or_else(|| handle.clone())
                .or_else(|| record_id.clone());
            out.push(DiscoveredSource {
                session_id,
                path,
                format: SourceFormat::Pinot,
                record_id,
                handle,
                harness,
                command,
                cwd,
                peer_target,
                file_size,
                mtime_ms,
            });
        }
    }

    // 2. Store-managed process records matching this project.
    for dir in [store_dir.join("runs"), store_dir.to_path_buf()] {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Some(rec) = read_json_opt(&path) else {
                continue;
            };
            let Some(id) = rec["id"].as_str() else {
                continue;
            };
            if path.file_stem().and_then(|s| s.to_str()) != Some(id)
                || !(12..=32).contains(&id.len())
                || !id.bytes().all(|b| b.is_ascii_hexdigit())
            {
                continue;
            }
            let cwd = record_cwd(&rec);
            if !matches_project(project, cwd, &rec) {
                continue;
            }
            let Some((media_path, format)) = find_store_media(store_dir, id) else {
                continue;
            };
            let Some((file_size, mtime_ms)) = file_stats(&media_path) else {
                continue;
            };
            let canon = fs::canonicalize(&media_path).unwrap_or_else(|_| media_path.clone());
            if !seen_paths.insert(canon) || !seen_ids.insert(id.to_owned()) {
                continue;
            }
            let handle = json_str(&rec, &["name"]).map(str::to_owned);
            let peer_target = handle.clone().or_else(|| Some(id.to_owned()));
            out.push(DiscoveredSource {
                session_id: id.to_owned(),
                path: media_path,
                format,
                record_id: Some(id.to_owned()),
                handle,
                harness: infer_harness(&rec, &matcher),
                command: format_argv(&rec),
                cwd: cwd.map(str::to_owned),
                peer_target,
                file_size,
                mtime_ms,
            });
        }
    }
    out
}
