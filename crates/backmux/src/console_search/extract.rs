//! Source discovery and redacted text extraction for `.backmux/` FTS5 console search.

use crate::agent_registry::AgentMatcher;
use crate::project::Project;
use crate::util::sys::resolve_home_dir;
use crate::vault::mask::SecretMasker;
use serde_json::Value;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use th::pinot::archive::PinotArchive;
use th::pinot::player::PinotPlayer;
use th::pinot::search_pinot::dump_screen_text;
use th::pinot::spool::SpoolDir;
use th::pinot::{Codec, BLOCK_BEATS};

const MAX_PINOT_BYTES: u64 = 128 * 1024 * 1024;
const MAX_LOG_BYTES: u64 = 32 * 1024 * 1024;
const MAX_META_BYTES: u64 = 256 * 1024;
const MAX_LINE_BYTES: usize = 4096;
const MAX_SPATIAL_LINES: usize = 50_000;

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    Logical = 0,
    Spatial = 1,
    Log = 2,
}

impl SourceKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Logical => "logical",
            Self::Spatial => "spatial",
            Self::Log => "log",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "logical" => Some(Self::Logical),
            "spatial" => Some(Self::Spatial),
            "log" => Some(Self::Log),
            _ => None,
        }
    }
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceFormat {
    Pinot = 0,
    Spool = 1,
    Log = 2,
}

impl SourceFormat {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pinot => "pinot",
            Self::Spool => "spool",
            Self::Log => "log",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractedLine {
    pub kind: SourceKind,
    pub line_no: u64,
    pub text: String,
}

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

fn clamp_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn sanitize_and_mask(raw: &str, masker: &SecretMasker) -> String {
    let masked = masker.mask_str(raw);
    let trimmed = masked.trim_end_matches(&['\r', '\n'][..]);
    clamp_utf8(trimmed, MAX_LINE_BYTES).to_owned()
}

fn read_regular_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("not a regular file: {}", path.display()));
    }
    if meta.len() > limit {
        return Err(format!("file exceeds {limit} bytes: {}", path.display()));
    }
    let mut buf = Vec::with_capacity(meta.len().min(65_536) as usize);
    file.take(limit)
        .read_to_end(&mut buf)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Ok(buf)
}

fn file_stats(path: &Path) -> Option<(i64, i64)> {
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

/// Extract redacted `LOGICAL_ARENA` lines and unique `SPATIAL_ARENA` lines from a `PinotArchive`.
pub fn extract_pinot_archive(
    archive: &PinotArchive,
    masker: &SecretMasker,
) -> Result<Vec<ExtractedLine>, String> {
    let mut out = Vec::new();
    let mut spatial_out = Vec::new();
    let mut player = PinotPlayer::from_archive(archive.clone());
    let mut seen_spatial: HashSet<String> = HashSet::new();
    for blk in &archive.blocks {
        let base = u64::from(blk.block_index) * u64::from(BLOCK_BEATS);
        for rec in &blk.records {
            if seen_spatial.len() >= MAX_SPATIAL_LINES {
                break;
            }
            if player.apply_forward(rec).is_err() {
                continue;
            }
            if player.spatial.h_spatial == 0 {
                continue;
            }
            let abs_beat = base + u64::from(rec.beat_in_block);
            let frame = dump_screen_text(&player.spatial.grid, &player.glyphs);
            for raw in frame.lines() {
                let trimmed = raw.trim_end();
                if trimmed.is_empty() {
                    continue;
                }
                let text = sanitize_and_mask(trimmed, masker);
                if !text.is_empty()
                    && seen_spatial.len() < MAX_SPATIAL_LINES
                    && seen_spatial.insert(text.clone())
                {
                    spatial_out.push(ExtractedLine {
                        kind: SourceKind::Spatial,
                        line_no: abs_beat,
                        text,
                    });
                }
            }
        }
    }
    let total = (player.logical_head as usize).max(archive.logical.lines.len());
    let skip = usize::from(archive.logical.inherited_rows).min(total);
    for id in skip..total {
        let Some(line) = player.get_line(id) else { continue };
        if line.truncated || line.text.is_empty() {
            continue;
        }
        let text = sanitize_and_mask(&line.text, masker);
        if !text.is_empty() {
            out.push(ExtractedLine {
                kind: SourceKind::Logical,
                line_no: id as u64,
                text,
            });
        }
    }
    out.extend(spatial_out);
    Ok(out)
}

pub fn extract_pinot_file(path: &Path, masker: &SecretMasker) -> Result<Vec<ExtractedLine>, String> {
    if fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        let (size,_) = file_stats(path).ok_or_else(|| "Cannot measure the recording.".to_string())?;
        if size as u64 > MAX_PINOT_BYTES { return Err("Recording exceeds the search size limit.".into()); }
        let archive = th::pinot::chunks::read_chunks(path)
            .map_err(|e| format!("Cannot read recording {} ({e})", path.display()))?;
        return extract_pinot_archive(&archive, masker);
    }
    let bytes = read_regular_bounded(path, MAX_PINOT_BYTES)?;
    let archive = PinotArchive::decode(&bytes)
        .map_err(|e| format!("cannot decode pinot archive {}: {e:?}", path.display()))?;
    extract_pinot_archive(&archive, masker)
}

pub fn extract_spool_dir(dir: &Path, masker: &SecretMasker) -> Result<Vec<ExtractedLine>, String> {
    if !dir.join("meta.bin").is_file() {
        return Err(format!("not a pinot spool directory: {}", dir.display()));
    }
    let sp = SpoolDir::open_or_create(dir, 24, 80, Codec::Zstd)
        .map_err(|e| format!("cannot open spool {}: {e}", dir.display()))?;
    let archive = sp
        .assemble_archive()
        .map_err(|e| format!("cannot assemble spool {}: {e:?}", dir.display()))?;
    extract_pinot_archive(&archive, masker)
}

/// Strip ANSI CSI/OSC/ESC control sequences while preserving UTF-8 text.
pub fn strip_ansi(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == 0x1b {
            i += 1;
            if i >= bytes.len() {
                break;
            }
            match bytes[i] {
                b'[' => {
                    i += 1;
                    while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                        i += 1;
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                }
                b']' | b'P' | b'^' | b'_' => {
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                }
                _ => {
                    i += 1;
                }
            }
            continue;
        }
        if bytes[i] == b'\r' {
            i += 1;
            continue;
        }
        if bytes[i] >= 0x20 || bytes[i] == b'\n' || bytes[i] == b'\t' {
            out.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn extract_log_file(path: &Path, masker: &SecretMasker) -> Result<Vec<ExtractedLine>, String> {
    let bytes = read_regular_bounded(path, MAX_LOG_BYTES)?;
    let raw = String::from_utf8_lossy(&bytes);
    let clean = strip_ansi(&raw);
    let mut out = Vec::new();
    for (idx, line) in clean.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let text = sanitize_and_mask(line, masker);
        if !text.is_empty() {
            out.push(ExtractedLine {
                kind: SourceKind::Log,
                line_no: (idx + 1) as u64,
                text,
            });
        }
    }
    Ok(out)
}

pub fn extract_source(src: &DiscoveredSource, masker: &SecretMasker) -> Result<Vec<ExtractedLine>, String> {
    match src.format {
        SourceFormat::Pinot => extract_pinot_file(&src.path, masker),
        SourceFormat::Spool => extract_spool_dir(&src.path, masker),
        SourceFormat::Log => extract_log_file(&src.path, masker),
    }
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
