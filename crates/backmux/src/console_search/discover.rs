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

fn saturating_len_i64(len: u64) -> i64 {
    i64::try_from(len).unwrap_or(i64::MAX)
}

fn mtime_ms(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as i64)
}

fn is_launch_subdir_name(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .is_some_and(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn accumulate_dir_files(dir: &Path, total: &mut i64, latest: &mut i64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|ft| ft.is_file()) {
            continue;
        }
        if let Ok(m) = entry.metadata() {
            *total = total.saturating_add(saturating_len_i64(m.len()));
            *latest = (*latest).max(mtime_ms(&m));
        }
    }
}

/// Measure only the single latest launch subdir (or flat `.pinot` dir) that
/// `th::pinot::chunks::read_chunks` reads, so historical runs never cause
/// false `MAX_PINOT_BYTES` rejections.
pub(crate) fn latest_pinot_session_bytes(path: &Path) -> Option<u64> {
    let session_dir = th::pinot::chunks::session(path, None).ok()?;
    let meta = fs::symlink_metadata(&session_dir).ok()?;
    if !meta.is_dir() {
        return None;
    }
    let mut total = 0u64;
    for entry in fs::read_dir(&session_dir).ok()?.flatten() {
        if !entry.file_type().is_ok_and(|ft| ft.is_file()) {
            continue;
        }
        if let Ok(m) = entry.metadata() {
            total = total.saturating_add(m.len());
        }
    }
    Some(total)
}

pub(crate) fn file_stats(path: &Path) -> Option<(i64, i64)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.is_file() {
        return Some((saturating_len_i64(meta.len()), mtime_ms(&meta)));
    }
    if meta.is_dir() {
        let mut total = 0i64;
        let mut latest = 0i64;
        for entry in fs::read_dir(path).ok()?.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_file() {
                if let Ok(m) = entry.metadata() {
                    total = total.saturating_add(saturating_len_i64(m.len()));
                    latest = latest.max(mtime_ms(&m));
                }
            } else if ft.is_dir() && is_launch_subdir_name(&entry.file_name()) {
                accumulate_dir_files(&entry.path(), &mut total, &mut latest);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console_search::{ConsoleSearchStore, SearchQuery};
    use crate::vault::mask::SecretMasker;
    use th::pinot::{chunks::ChunkWriter, recorder::PinotRecorder, vt::PinotVt, Codec};

    #[test]
    fn file_stats_detects_nested_pinot_launch_subdir_chunk_growth() {
        let dir = tempfile::tempdir().unwrap();
        let pinot_dir = dir.path().join("0123456789ab.pinot");
        let launch_dir = pinot_dir.join(format!("{:016x}", 0x0000_0000_0001_0000u64));
        fs::create_dir_all(&launch_dir).unwrap();

        let (sz0, mt0) = file_stats(&pinot_dir).unwrap();
        assert_eq!((sz0, mt0), (0, 0));

        let chunk0 = launch_dir.join("0_10000");
        fs::write(&chunk0, b"initial chunk bytes").unwrap();
        let (sz1, mt1) = file_stats(&pinot_dir).unwrap();
        assert_eq!(sz1, 19);
        assert!(mt1 > 0);

        // Appending/adding a second chunk in the same or newer launch subdir increases total size.
        let chunk1 = launch_dir.join("1_20000");
        fs::write(&chunk1, b"additional chunk payload bytes").unwrap();
        let (sz2, mt2) = file_stats(&pinot_dir).unwrap();
        assert_eq!(sz2, 19 + 30);
        assert!(mt2 >= mt1);

        // Non-16-hex subdirectories are ignored.
        let ignored = pinot_dir.join("not-a-launch");
        fs::create_dir_all(&ignored).unwrap();
        fs::write(ignored.join("extra"), b"ignored payload").unwrap();
        let (sz3, _) = file_stats(&pinot_dir).unwrap();
        assert_eq!(sz3, sz2);
    }

    #[test]
    fn incremental_sync_reindexes_when_nested_pinot_launch_chunk_grows() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let store = dir.path().join("store");
        fs::create_dir_all(repo.join(".backmux")).unwrap();
        fs::create_dir_all(&store).unwrap();
        fs::write(repo.join(".backmux/project.toml"), "id = \"proj-nested\"\n").unwrap();

        let id = "aabbccddeeff";
        fs::write(
            store.join(format!("{id}.json")),
            serde_json::json!({ "id": id, "name": "nested", "working": repo }).to_string(),
        )
        .unwrap();

        let pinot_dir = store.join(format!("{id}.pinot"));
        let launch1 = pinot_dir.join(format!("{:016x}", 1_000u64));
        fs::create_dir_all(&launch1).unwrap();
        let mut cw = ChunkWriter::new(&launch1, 1_000).unwrap();
        let mut rec = PinotRecorder::new(6, 60, Codec::Stored);
        let mut vt = PinotVt::new(6, 60);
        vt.feed(&mut rec, b"FIRST_NESTED_TOKEN\r\n");
        let f0 = rec.commit_beat(0).unwrap();
        cw.append(&rec, &f0).unwrap();
        cw.seal().unwrap();

        let project = Project::resolve(&repo).unwrap();
        let mut idx = ConsoleSearchStore::open_for_project(&project).unwrap();
        let masker = SecretMasker::default();

        let s1 = discover_sources(&project, &store);
        assert_eq!(s1.len(), 1);
        assert!(s1[0].file_size > 0);
        let sum1 = idx.sync(&s1, &masker, false).unwrap();
        assert_eq!(sum1.files_updated, 1);

        // Unchanged nested chunks are skipped.
        let sum2 = idx.sync(&discover_sources(&project, &store), &masker, false).unwrap();
        assert_eq!(sum2.files_skipped, 1);

        // A newer launch subdir with new output changes file_stats and triggers incremental reindex.
        let launch2 = pinot_dir.join(format!("{:016x}", 5_000_000_000u64));
        fs::create_dir_all(&launch2).unwrap();
        let mut cw2 = ChunkWriter::new(&launch2, 5_000_000_000).unwrap();
        let mut rec2 = PinotRecorder::new(6, 60, Codec::Stored);
        let mut vt2 = PinotVt::new(6, 60);
        vt2.feed(&mut rec2, b"SECOND_NESTED_GROWTH_TOKEN\r\n");
        let f1 = rec2.commit_beat(0).unwrap();
        cw2.append(&rec2, &f1).unwrap();
        cw2.seal().unwrap();

        let s3 = discover_sources(&project, &store);
        assert!(s3[0].file_size > s1[0].file_size);
        let sum3 = idx.sync(&s3, &masker, false).unwrap();
        assert_eq!(sum3.files_updated, 1);
        let hits = idx
            .search(&SearchQuery { query: "SECOND_NESTED_GROWTH_TOKEN".into(), limit: 5, ..Default::default() })
            .unwrap();
        assert_eq!(hits.total_hits, 1);
    }

    #[test]
    fn extract_pinot_size_limit_measures_only_latest_launch_subdir() {
        let dir = tempfile::tempdir().unwrap();
        let pinot_dir = dir.path().join("multi.pinot");
        let old_launch = pinot_dir.join(format!("{:016x}", 1_000u64));
        let new_launch = pinot_dir.join(format!("{:016x}", 5_000_000_000u64));
        fs::create_dir_all(&old_launch).unwrap();
        fs::create_dir_all(&new_launch).unwrap();
        fs::write(old_launch.join("0_3e8"), vec![0u8; 8192]).unwrap();

        let mut cw = ChunkWriter::new(&new_launch, 5_000_000_000).unwrap();
        let mut rec = PinotRecorder::new(6, 60, Codec::Stored);
        let mut vt = PinotVt::new(6, 60);
        vt.feed(&mut rec, b"LATEST_LAUNCH_OK\r\n");
        let f = rec.commit_beat(0).unwrap();
        cw.append(&rec, &f).unwrap();
        cw.seal().unwrap();

        let (all_bytes, _) = file_stats(&pinot_dir).unwrap();
        let latest_bytes = latest_pinot_session_bytes(&pinot_dir).unwrap();
        assert!(all_bytes > 4096);
        assert!(latest_bytes < 4096);
        let got = super::super::extract::extract_pinot_file_with_limit(
            &pinot_dir,
            &SecretMasker::default(),
            4096,
        )
        .unwrap();
        assert!(got.iter().any(|l| l.text.contains("LATEST_LAUNCH_OK")));
        assert!(super::super::extract::extract_pinot_file_with_limit(
            &pinot_dir,
            &SecretMasker::default(),
            16,
        )
        .is_err());
    }
}
