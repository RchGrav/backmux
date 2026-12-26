//! Unified resolver, snapshot loader, capability predicate, and exporter for
//! CLI (`backmux export`), in-pane shell (`$BACKMUX_ID`), TUI, and Web UI.
//!
//! Store layout matches `src/store/layout.c`:
//! - User store: `<base>/<id>.{json,log,runs,pinot}` and `<base>/console/<id>.pinot.sock`
//! - System store: `<base>/runs/<id>.json`, `<base>/logs/<id>.{log,runs,pinot}`,
//!   and `<base>/console/<id>.pinot.sock`
//! - Cord spools: `<base>/cords/<id>/` (with `meta.bin`)

use serde_json::{json, Value};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "export_clean.rs"]
pub mod clean;
#[path = "export_cli.rs"]
mod cli;
#[path = "export_remote.rs"]
pub mod remote;
#[path = "export_log.rs"]
mod log_export;
pub use clean::{clean_and_mask_vt_bytes, mask_transcript, record_term_meta};
pub use cli::run_cli;
pub use remote::{export_remote_capabilities, run_remote_manager_recording, split_remote_target};
use th::pinot::archive::PinotArchive;
use th::pinot::search_pinot::cat_archive;
use th::pinot::spool::SpoolDir;
use th::pinot::Codec;

/// Canonical export formats understood by CLI, API, and Web UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportKind {
    Pinot,
    Archive,
    Log,
    Raw,
    Text,
    Html,
    Video,
}

impl ExportKind {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pinot" => Some(Self::Pinot),
            "archive" | "runs" => Some(Self::Archive),
            "log" => Some(Self::Log),
            "raw" | "raw-log" | "rawlog" => Some(Self::Raw),
            "text" | "txt" => Some(Self::Text),
            "html" => Some(Self::Html),
            "video" | "mp4" => Some(Self::Video),
            _ => None,
        }
    }

    pub fn infer_from_path(path: &str) -> Option<Self> {
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".pinot") {
            Some(Self::Pinot)
        } else if lower.ends_with(".runs") {
            Some(Self::Archive)
        } else if lower.ends_with(".html") || lower.ends_with(".htm") {
            Some(Self::Html)
        } else if lower.ends_with(".mp4") {
            Some(Self::Video)
        } else if lower.ends_with(".log") {
            Some(Self::Log)
        } else if lower.ends_with(".raw") {
            Some(Self::Raw)
        } else if lower.ends_with(".txt") {
            Some(Self::Text)
        } else {
            None
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pinot => "pinot",
            Self::Archive => "archive",
            Self::Log => "log",
            Self::Raw => "raw",
            Self::Text => "text",
            Self::Html => "html",
            Self::Video => "video",
        }
    }

    pub fn content_type(self) -> &'static str {
        match self {
            Self::Pinot | Self::Archive | Self::Raw => "application/octet-stream",
            Self::Log | Self::Text => "text/plain; charset=utf-8",
            Self::Html => "text/html; charset=utf-8",
            Self::Video => "video/mp4",
        }
    }
}

pub enum ResolvedTarget {
    PinotSpool {
        id: String,
        dir: PathBuf,
        log_path: Option<PathBuf>,
    },
    PinotFile {
        id: String,
        path: PathBuf,
        log_path: Option<PathBuf>,
    },
    Process {
        id: String,
        name: String,
        record_dir: PathBuf,
        data_dir: PathBuf,
        log_path: PathBuf,
        runs_path: PathBuf,
        pinot_sock: PathBuf,
    },
}

impl ResolvedTarget {
    pub fn id(&self) -> &str {
        match self {
            Self::PinotSpool { id, .. } | Self::PinotFile { id, .. } | Self::Process { id, .. } => id,
        }
    }

    pub fn has_recording(&self) -> bool {
        match self {
            Self::PinotSpool { dir, .. } => dir.join("meta.bin").is_file(),
            Self::PinotFile { path, .. } => path.is_file() || path.is_dir(),
            Self::Process { runs_path, .. } => runs_path.is_file(),
        }
    }

    pub fn has_pinot(&self) -> bool {
        matches!(self, Self::PinotSpool { .. } | Self::PinotFile { .. })
    }

    pub fn has_log(&self) -> bool {
        match self {
            Self::PinotSpool { log_path, .. } | Self::PinotFile { log_path, .. } => {
                log_path.as_ref().is_some_and(|p| p.is_file())
            }
            Self::Process { log_path, .. } => log_path.is_file(),
        }
    }

    pub fn archive_ext(&self) -> &'static str {
        match self {
            Self::PinotSpool { .. } | Self::PinotFile { .. } => "pinot",
            Self::Process { .. } => "runs",
        }
    }
}

/// Shared capability predicate for GUI, API, TUI, and CLI.
pub fn ffmpeg_available() -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|d| d.join("ffmpeg").is_file()))
        .unwrap_or(false)
}

pub fn export_capabilities(target: &ResolvedTarget, is_operator: bool) -> Value {
    let has_player = cfg!(feature = "player");
    let has_rec = target.has_recording();
    let has_pinot = target.has_pinot();
    let has_log = target.has_log();
    let can_mp4 = has_player && is_operator && has_rec && ffmpeg_available();
    json!({
        "pinot": is_operator && has_pinot,
        "archive": is_operator && has_rec,
        "archive_ext": target.archive_ext(),
        "log": has_log || has_pinot,
        "raw": is_operator && has_log,
        "text": has_log || has_pinot,
        "html": has_player && is_operator && has_rec,
        "video": can_mp4,
    })
}

pub fn default_store_dir() -> Result<PathBuf, String> {
    if let Some(s) = std::env::var_os("BACKMUX_STORE").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(s));
    }
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| crate::util::sys::resolve_home_dir().ok().map(|h| h.join(".local/state")))
        .ok_or_else(|| "Cannot determine XDG_STATE_HOME.".to_string())?;
    Ok(base.join("backmux"))
}

/// Match `src/store/layout.c`: only system-managed stores keep records in `runs/` and logs in `logs/`.
/// User stores keep records/logs/recordings directly in `store`, even after `backmux web` creates `runs/` and `logs/` for Todo.
pub fn is_system_store(store: &Path) -> bool {
    if store == Path::new("/var/lib/backmux") {
        return true;
    }
    if std::env::var_os("BACKMUX_TEST_SYSTEM_STATE_DIR")
        .filter(|v| !v.is_empty())
        .is_some_and(|v| store == Path::new(&v))
    {
        return true;
    }
    store.join("public").is_dir() && store.join("runs").is_dir() && store.join("logs").is_dir()
}

/// Return `(record_dir, data_dir)` matching `src/store/layout.c` without creating directories.
pub fn store_dirs(store: &Path) -> (PathBuf, PathBuf) {
    if is_system_store(store) {
        (store.join("runs"), store.join("logs"))
    } else {
        (store.to_path_buf(), store.to_path_buf())
    }
}

fn valid_token(raw: &str) -> bool {
    !raw.is_empty() && !raw.contains('/') && !raw.contains("..") && !raw.contains('\0')
}

fn find_sidecar_log(store: &Path, id: &str) -> Option<PathBuf> {
    let (_, data_dir) = store_dirs(store);
    let p = data_dir.join(format!("{id}.log"));
    if p.is_file() {
        return Some(p);
    }
    let alt = store.join("logs").join(format!("{id}.log"));
    alt.is_file().then_some(alt)
}

fn process_target(store: &Path, id: String, name: String) -> ResolvedTarget {
    let (record_dir, data_dir) = store_dirs(store);
    let log_path = data_dir.join(format!("{id}.log"));
    let runs_path = data_dir.join(format!("{id}.runs"));
    let pinot_sock = store.join("console").join(format!("{id}.pinot.sock"));
    ResolvedTarget::Process {
        id,
        name,
        record_dir,
        data_dir,
        log_path,
        runs_path,
        pinot_sock,
    }
}

/// Resolve a session ID, unique name, or >=4-char ID prefix without creating any files.
pub fn resolve_target(store: &Path, token: &str) -> Result<ResolvedTarget, String> {
    if !valid_token(token) {
        return Err(format!("Invalid target identifier '{token}'."));
    }
    let (record_dir, data_dir) = store_dirs(store);
    // 1. Exact Pinot cord spool (<store>/cords/<id>/meta.bin)
    let cord_dir = store.join("cords").join(token);
    if cord_dir.is_dir() && cord_dir.join("meta.bin").is_file() {
        return Ok(ResolvedTarget::PinotSpool {
            id: token.to_owned(),
            dir: cord_dir,
            log_path: find_sidecar_log(store, token),
        });
    }
    // 2. Exact .pinot file beside record or legacy logs/
    for dir in [&data_dir, &store.join("logs")] {
        let p = dir.join(format!("{token}.pinot"));
        if p.is_file() || p.is_dir() {
            return Ok(ResolvedTarget::PinotFile {
                id: token.to_owned(),
                path: p,
                log_path: find_sidecar_log(store, token),
            });
        }
    }
    // 3. Exact process record (<record_dir>/<id>.json)
    let exact_rec = record_dir.join(format!("{token}.json"));
    if exact_rec.is_file() {
        let name = fs::read_to_string(&exact_rec)
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|v| v.get("name").and_then(Value::as_str).map(str::to_owned))
            .unwrap_or_default();
        return Ok(process_target(store, token.to_owned(), name));
    }
    // 4. Unique name or >=4-char ID prefix match across records (and history-only recordings like compositor_<pid>)
    let mut matches: Vec<(String, String)> = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();
    if let Ok(rd) = fs::read_dir(&record_dir) {
        for ent in rd.flatten() {
            let p = ent.path();
            if p.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&p) else { continue };
            let Ok(v) = serde_json::from_str::<Value>(&raw) else { continue };
            let id = v.get("id").and_then(Value::as_str).unwrap_or("").to_owned();
            let name = v.get("name").and_then(Value::as_str).unwrap_or("").to_owned();
            if id.is_empty() {
                continue;
            }
            seen_ids.insert(id.clone());
            if name == token || (token.len() >= 4 && id.starts_with(token)) {
                matches.push((id, name));
            }
        }
    }
    if matches.is_empty() {
        if let Ok(rd) = fs::read_dir(&data_dir) {
            for ent in rd.flatten() {
                let p = ent.path();
                if p.extension().and_then(|e| e.to_str()) != Some("history") {
                    continue;
                }
                let Some(id) = p.file_stem().and_then(|s| s.to_str()).map(str::to_owned) else {
                    continue;
                };
                if seen_ids.contains(&id) {
                    continue;
                }
                let Ok(raw) = fs::read_to_string(&p) else { continue };
                let Ok(v) = serde_json::from_str::<Value>(&raw) else { continue };
                let name = v.get("name").and_then(Value::as_str).unwrap_or("").to_owned();
                if name == token || (token.len() >= 4 && id.starts_with(token)) {
                    matches.push((id, name));
                }
            }
        }
    }
    if matches.len() == 1 {
        let (id, name) = matches.remove(0);
        let pinot_file = data_dir.join(format!("{id}.pinot"));
        if pinot_file.is_file() || pinot_file.is_dir() {
            return Ok(ResolvedTarget::PinotFile {
                id: id.clone(),
                path: pinot_file,
                log_path: find_sidecar_log(store, &id),
            });
        }
        return Ok(process_target(store, id, name));
    }
    if matches.len() > 1 {
        return Err(format!("Multiple processes match '{token}'. Use a full ID."));
    }
    // 5. Orphaned recording/log sidecars without JSON record
    let candidate = process_target(store, token.to_owned(), token.to_owned());
    if candidate.has_log() || candidate.has_recording() {
        return Ok(candidate);
    }
    Err(format!("Target '{token}' not found in {}.", store.display()))
}

/// Load a real Pinot archive without ever fabricating one from a raw `.log`.
pub fn load_pinot_archive(target: &ResolvedTarget) -> Result<PinotArchive, String> {
    match target {
        ResolvedTarget::PinotSpool { dir, .. } => {
            if !dir.is_dir() || !dir.join("meta.bin").is_file() {
                return Err(format!("Pinot spool not found: {}", dir.display()));
            }
            let sp = SpoolDir::open_or_create(dir, 24, 80, Codec::Zstd).map_err(|e| e.to_string())?;
            sp.assemble_archive().map_err(|e| format!("Failed to assemble Pinot spool: {e:?}"))
        }
        ResolvedTarget::PinotFile { path, .. } => {
            th::pinot::chunks::open(path).map(|(a,_)|a).map_err(|e| format!("Failed to read recording {e}"))
        }
        ResolvedTarget::Process { .. } => {
            Err("Target has no Pinot (.pinot) recording; use --format log, text, or raw.".into())
        }
    }
}

pub fn strip_ansi_text(raw: &[u8]) -> String {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0usize;
    while i < raw.len() {
        if raw[i] == 0x1b && i + 1 < raw.len() {
            match raw[i + 1] {
                b'[' => {
                    i += 2;
                    while i < raw.len() && !(0x40..=0x7e).contains(&raw[i]) { i += 1; }
                    if i < raw.len() { i += 1; }
                    continue;
                }
                b']' => {
                    i += 2;
                    while i < raw.len() {
                        if raw[i] == 0x07 { i += 1; break; }
                        if raw[i] == 0x1b && i + 1 < raw.len() && raw[i + 1] == b'\\' { i += 2; break; }
                        i += 1;
                    }
                    continue;
                }
                _ => { i += 2; continue; }
            }
        }
        if raw[i] == b'\r' { i += 1; continue; }
        out.push(raw[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Produce export bytes + canonical extension for web/stdout downloads.
pub fn export_bytes(
    store: &Path,
    target_token: &str,
    kind: ExportKind,
) -> Result<(String, &'static str, Vec<u8>), String> {
    if remote::split_remote_target(target_token).is_some() {
        return remote::export_remote_bytes(store, target_token, kind);
    }
    let target = resolve_target(store, target_token)?;
    let id = target.id().to_owned();
    match kind {
        ExportKind::Pinot => {
            let mut arch = load_pinot_archive(&target)?;
            arch.codec = th::pinot::Codec::Zstd;
            let bytes = arch.encode().map_err(|e| format!("Encode failed: {e:?}"))?;
            Ok((id, "pinot", bytes))
        }
        ExportKind::Archive => match &target {
            ResolvedTarget::PinotSpool { .. } | ResolvedTarget::PinotFile { .. } => {
                let mut arch = load_pinot_archive(&target)?;
                arch.codec = th::pinot::Codec::Zstd;
                let bytes = arch.encode().map_err(|e| format!("Encode failed: {e:?}"))?;
                Ok((id, "pinot", bytes))
            }
            ResolvedTarget::Process { runs_path, .. } => {
                if runs_path.is_file() {
                    let bytes = fs::read(runs_path).map_err(|e| format!("Failed to read .runs: {e}"))?;
                    Ok((id, "runs", bytes))
                } else {
                    Err("Target has no Pinot recording archive; use --format log or --format text.".into())
                }
            }
        },
        ExportKind::Raw => {
            let (record_dir, lp) = match &target {
                ResolvedTarget::Process { record_dir, log_path, .. } => (record_dir.clone(), Some(log_path.clone())),
                ResolvedTarget::PinotSpool { log_path, .. } | ResolvedTarget::PinotFile { log_path, .. } => {
                    (store_dirs(store).0, log_path.clone())
                }
            };
            let lp = lp.filter(|p| p.is_file()).ok_or("Target has no raw VT output log.")?;
            let bytes = log_export::export_process_log_kind(
                &id, &record_dir, &lp, "raw",
                |tid, fmt, out| run_manager_export(store, tid, fmt, out, &[]),
            )?;
            Ok((id, "raw", bytes))
        }
        ExportKind::Log | ExportKind::Text => {
            let ext = if kind == ExportKind::Log { "log" } else { "txt" };
            export_readable_text(store, &target, &id, ext)
        }
        ExportKind::Html => {
            if !cfg!(feature = "player") {
                return Err("HTML player export is not enabled in this build (FEAT_PLAYER=0).".into());
            }
            match &target {
                ResolvedTarget::PinotSpool { .. } | ResolvedTarget::PinotFile { .. } => {
                    let arch = load_pinot_archive(&target)?;
                    let html = th::pinot::export::export_html(&arch, &id)
                        .map_err(|e| format!("HTML export failed: {e:?}"))?;
                    Ok((id, "html", html.into_bytes()))
                }
                ResolvedTarget::Process { .. } => {
                    let dir = tempfile::Builder::new().prefix("bm-exp-").tempdir()
                        .map_err(|e| e.to_string())?;
                    let path = dir.path().join("out.html");
                    let path_s = path.to_str().ok_or("Invalid temp path.")?.to_owned();
                    let rc = run_manager_export(store, &id, "html", &path_s, &[])?;
                    if rc != 0 {
                        return Err(format!("HTML export failed (exit {rc})."));
                    }
                    let bytes = fs::read(&path).map_err(|e| e.to_string())?;
                    Ok((id, "html", bytes))
                }
            }
        }
        ExportKind::Video => {
            if !cfg!(feature = "player") {
                return Err("Video export is not enabled in this build (FEAT_PLAYER=0).".into());
            }
            let dir = tempfile::Builder::new().prefix("bm-exp-").tempdir()
                .map_err(|e| e.to_string())?;
            let path = dir.path().join("out.mp4");
            export_video_to_path(store, &target, &path)?;
            let bytes = fs::read(&path).map_err(|e| e.to_string())?;
            Ok((id, "mp4", bytes))
        }
    }
}

fn export_readable_text(
    store: &Path,
    target: &ResolvedTarget,
    id: &str,
    ext: &'static str,
) -> Result<(String, &'static str, Vec<u8>), String> {
    let clean_file = |record_dir: &Path, log_path: &Path| -> Result<Vec<u8>, String> {
        let rec_path = record_dir.join(format!("{id}.json"));
        let idx_path = log_path.with_extension("log.idx");
        if rec_path.is_file() || idx_path.is_file() {
            return log_export::export_process_log_kind(
                id, record_dir, log_path, "log",
                |tid, fmt, out| run_manager_export(store, tid, fmt, out, &[]),
            );
        }
        let raw = log_export::read_plain_log_or_reject_zstd(log_path)?;
        let (rows, cols, is_pty) = clean::record_term_meta(record_dir, id);
        Ok(clean::clean_and_mask_vt_bytes(Some(store), &raw, rows, cols, is_pty).into_bytes())
    };
    match target {
        ResolvedTarget::PinotSpool { log_path, .. } | ResolvedTarget::PinotFile { log_path, .. } => {
            if ext == "log" {
                if let Some(lp) = log_path.as_ref().filter(|p| p.is_file()) {
                    return Ok((id.to_owned(), ext, clean_file(&store_dirs(store).0, lp)?));
                }
            }
            let arch = load_pinot_archive(target)?;
            let text = cat_archive(&arch).map_err(|e| format!("{e:?}"))?;
            if text.trim().is_empty() {
                if let Some(lp) = log_path.as_ref().filter(|p| p.is_file()) {
                    return Ok((id.to_owned(), ext, clean_file(&store_dirs(store).0, lp)?));
                }
            }
            Ok((id.to_owned(), ext, clean::mask_transcript(Some(store), &text).into_bytes()))
        }
        ResolvedTarget::Process { record_dir, log_path, .. } => {
            Ok((id.to_owned(), ext, clean_file(record_dir, log_path)?))
        }
    }
}

fn export_video_to_path(store: &Path, target: &ResolvedTarget, out_path: &Path) -> Result<(), String> {
    if !cfg!(feature = "player") {
        return Err("Video export is not enabled in this build (FEAT_PLAYER=0).".into());
    }
    match target {
        ResolvedTarget::PinotSpool { .. } | ResolvedTarget::PinotFile { .. } => {
            let arch = load_pinot_archive(target)?;
            th::pinot::export::export_mp4(&arch, out_path)
        }
        ResolvedTarget::Process { id, .. } => {
            let path_s = out_path.to_str().ok_or("Invalid output path.")?;
            let rc = run_manager_export(store, id, "video", path_s, &[])?;
            if rc != 0 {
                return Err(format!("Video export failed (exit {rc})."));
            }
            Ok(())
        }
    }
}

fn write_output_atomic(path: &Path, bytes: &[u8], overwrite: bool) -> Result<(), String> {
    if path.exists() && !overwrite {
        return Err(format!("Refusing to overwrite {} (pass --overwrite).", path.display()));
    }
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut tmp = tempfile::Builder::new().prefix(".bm-export-").tempfile_in(parent)
        .map_err(|e| e.to_string())?;
    tmp.write_all(bytes).map_err(|e| e.to_string())?;
    tmp.flush().map_err(|e| e.to_string())?;
    let _ = File::sync_all(tmp.as_file());
    tmp.persist(path).map_err(|e| e.error.to_string())?;
    Ok(())
}

pub(crate) fn apply_store_env(cmd: &mut Command, store: &Path) {
    cmd.env("BACKMUX_STORE", store);
    let default_store = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|h| std::path::PathBuf::from(h).join(".local/state/backmux"));
    if default_store.as_deref() == Some(store) {
        return;
    }
    if store.file_name().and_then(|n| n.to_str()) == Some("backmux") {
        if let Some(parent) = store.parent() {
            cmd.env("XDG_STATE_HOME", parent);
        }
    }
}

fn run_manager_export(store: &Path, target: &str, kind: &str, out: &str, extra: &[String]) -> Result<i32, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(exe);
    apply_store_env(&mut cmd, store);
    let status = cmd
        .args(["manager", "export", target, kind, out])
        .args(extra)
        .status()
        .map_err(|e| format!("manager export failed: {e}"))?;
    Ok(status.code().unwrap_or(1))
}
