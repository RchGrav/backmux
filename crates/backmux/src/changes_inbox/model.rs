//! Live-disk ACP file changes model, FNV-1a Dice 0.45 similarity filter, and
//! external editor command resolution.

use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::acp::event_log::{segments, segment_path};
use crate::acp::registry::find_on_path;
use crate::settings::{setting_in, settings_path};
use crate::diff::{diff_text, FileDiff};
use crate::acp::changes::{ChangedFile, SessionDiffs};
use crate::acp::records::{list_project_sessions, FolderSession};

const MAX_LIVE_FILE_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone)]
pub struct TrackedFile {
    pub display_path: String,
    pub abs_path: PathBuf,
    pub old: Option<String>,
    pub recorded_new: String,
    pub live_after: String,
    pub on_disk: bool,
    pub report: Option<String>,
    pub operation: &'static str,
    pub diff: FileDiff,
}

impl TrackedFile {
    pub fn has_counts(&self) -> bool {
        self.report.is_none() || !self.diff.hunks.is_empty()
    }

    pub fn first_changed_line(&self) -> usize {
        self.diff
            .hunks
            .first()
            .map_or(1, |h| h.new_start.max(1))
    }
}

#[derive(Debug, Clone)]
pub struct AgentChanges {
    pub broker_id: String,
    pub title: String,
    pub harness: String,
    pub cwd: PathBuf,
    pub running: bool,
    pub last_ts_ms: u64,
    pub revision: u64,
    pub added: usize,
    pub removed: usize,
    pub files: Vec<TrackedFile>,
}

pub(super) struct LogCacheEntry {
    pub stamp: u64,
    pub files: Vec<ChangedFile>,
}

pub(super) fn scan_store_changes(
    store: &Path,
    cache: &mut HashMap<String, LogCacheEntry>,
    watch_dirs: &mut BTreeSet<PathBuf>,
) -> Vec<AgentChanges> {
    watch_dirs.insert(store.to_path_buf());
    let runs_dir = store.join("runs");
    if runs_dir.is_dir() {
        watch_dirs.insert(runs_dir);
    }
    let logs_dir = store.join("logs");
    if logs_dir.is_dir() {
        watch_dirs.insert(logs_dir.clone());
    }

    let sessions = list_project_sessions(store, |_| true);
    let mut active_ids = BTreeSet::new();
    let mut out = Vec::new();

    for info in sessions {
        if info.host.is_some() {
            continue;
        }
        active_ids.insert(info.broker_id.clone());
        let base = logs_dir.join(format!("{}.acp", info.broker_id));
        let Ok(ids) = segments(&base) else { continue; };
        let Some(&last_seg) = ids.first() else { continue; };
        // Removing an older segment can change the first reported file text.
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        use std::hash::{Hash, Hasher};
        for &seg in &ids {
            seg.hash(&mut hash);
            if let Ok(m) = fs::symlink_metadata(segment_path(&base, seg)) {
                m.len().hash(&mut hash);
                m.modified().ok().hash(&mut hash);
            }
        }
        let stamp = hash.finish();
        if cache.get(&info.broker_id).is_none_or(|c| c.stamp != stamp) {
            let mut diffs = SessionDiffs::default();
            for seg in ids.into_iter().rev() {
                let _ = diffs.read_segment(&segment_path(&base, seg));
            }
            cache.insert(info.broker_id.clone(), LogCacheEntry { stamp, files: diffs.files().to_vec() });
        }

        let Some(entry) = cache.get(&info.broker_id) else {
            continue;
        };
        if entry.files.is_empty() {
            continue;
        }
        out.push(build_agent_changes(&info, &entry.files, last_seg, stamp, watch_dirs));
    }

    cache.retain(|id, _| active_ids.contains(id));
    out.sort_by(|a, b| {
        b.running
            .cmp(&a.running)
            .then(b.last_ts_ms.cmp(&a.last_ts_ms))
            .then(a.broker_id.cmp(&b.broker_id))
    });
    out
}

fn build_agent_changes(
    info: &FolderSession,
    recorded: &[ChangedFile],
    last_seg: u32,
    stamp: u64,
    watch_dirs: &mut BTreeSet<PathBuf>,
) -> AgentChanges {
    let cwd = PathBuf::from(&info.cwd);
    let mut rev_hash: u64 = ((last_seg as u64) << 32) ^ stamp;
    let mut total_added = 0usize;
    let mut total_removed = 0usize;
    let mut files = Vec::with_capacity(recorded.len());

    for rec in recorded {
        let raw = Path::new(&rec.path);
        let abs = if raw.is_absolute() {
            raw.to_path_buf()
        } else {
            cwd.join(raw)
        };
        if rec.has_text() {
            if let Some(parent) = abs.parent() {
            if parent.is_dir() {
                watch_dirs.insert(parent.to_path_buf());
            }
        }
        }
        let display = abs
            .strip_prefix(&cwd)
            .ok()
            .and_then(|p| p.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&rec.path)
            .to_string();

        // A structured change is not an empty before/after pair. Comparing
        // it to a local file would count every line as a new addition.
        let (live_after, on_disk) = if rec.has_text() {
            match read_live_utf8(&abs) {
                Some(disk_text) => (disk_text, true),
                None => (rec.new.clone(), abs.exists()),
            }
        } else {
            (String::new(), false)
        };
        rev_hash = fnv64(rev_hash, display.as_bytes());
        rev_hash = fnv64(rev_hash, live_after.as_bytes());

        let effective_old = match rec.old.as_deref() {
            Some(old_snip)
                if !rec.new.is_empty()
                    && live_after != rec.new
                    && live_after.len() > rec.new.len()
                    && live_after.contains(&rec.new) =>
            {
                Some(live_after.replacen(&rec.new, old_snip, 1))
            }
            other => other.map(str::to_string),
        };

        let diff = if live_after == rec.new && effective_old.as_deref() == rec.old.as_deref() {
            rec.diff.clone()
        } else {
            diff_text(effective_old.as_deref(), &live_after)
        };
        total_added += diff.added;
        total_removed += diff.removed;
        files.push(TrackedFile {
            display_path: display,
            abs_path: abs,
            old: effective_old,
            recorded_new: rec.new.clone(),
            live_after,
            on_disk,
            report: (!rec.has_text()).then(||rec.description()),
            operation: rec.operation_label(),
            diff,
        });
    }

    let title = if let Some(name) = info.explicit_name.as_deref().filter(|s| !s.is_empty()) {
        name.to_string()
    } else if let Some(name) = info.record_name.as_deref().filter(|s| !s.is_empty()) {
        name.to_string()
    } else {
        info.display_title()
    };

    AgentChanges {
        broker_id: info.broker_id.clone(),
        title,
        harness: info.harness.clone(),
        cwd,
        running: info.running,
        last_ts_ms: info.last_ts_ms,
        revision: rev_hash,
        added: total_added,
        removed: total_removed,
        files,
    }
}

fn read_live_utf8(path: &Path) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_LIVE_FILE_BYTES {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let mut buf = Vec::with_capacity(meta.len() as usize);
    (&mut file)
        .take(MAX_LIVE_FILE_BYTES + 1)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() as u64 > MAX_LIVE_FILE_BYTES {
        return None;
    }
    String::from_utf8(buf).ok()
}

fn fnv64(mut h: u64, bytes: &[u8]) -> u64 {
    if h == 0 {
        h = 0xcbf29ce484222325;
    }
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub use th::search::{excluded as is_similar_excluded, profile as similar_profile};

/// Resolves the user's preferred terminal editor and builds the launch argv
/// targeting `line` (1-based) in `abs_path`.
pub fn resolve_editor_command(
    home: Option<&Path>,
    line: usize,
    abs_path: &Path,
) -> Result<Vec<String>, String> {
    let configured = home
        .and_then(|h| fs::read_to_string(settings_path(h)).ok())
        .and_then(|txt| setting_in(&txt, "editor"))
        .filter(|s| !s.trim().is_empty());

    let raw = configured
        .or_else(|| std::env::var("VISUAL").ok().filter(|s| !s.trim().is_empty()))
        .or_else(|| std::env::var("EDITOR").ok().filter(|s| !s.trim().is_empty()))
        .or_else(|| {
            let path_env = std::env::var("PATH").unwrap_or_default();
            ["nvim", "vim", "vi", "nano", "emacs", "termide"]
                .into_iter()
                .find(|bin| find_on_path(&path_env, bin).is_some())
                .map(str::to_string)
        })
        .ok_or_else(|| {
            "No terminal editor found. Run backmux config set editor <program>.".to_string()
        })?;

    let mut argv = shlex::split(&raw)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "Invalid editor command in settings.".to_string())?;
    let base = argv[0].rsplit('/').next().unwrap_or(&argv[0]).to_ascii_lowercase();
    let target = abs_path.to_string_lossy().into_owned();
    let line = line.max(1);

    if matches!(
        base.as_str(),
        "nvim" | "vim" | "vi" | "nano" | "emacs" | "emacsclient" | "kak" | "less"
    ) {
        argv.push(format!("+{line}"));
        argv.push(target);
    } else if matches!(base.as_str(), "hx" | "helix") {
        argv.push(format!("{target}:{line}"));
    } else {
        argv.push(target);
    }
    Ok(argv)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn similarity_filter_matches_viewer_dice_threshold() {
        let ex = vec![similar_profile("WARN connection retry attempt=1 host=db.internal")];
        assert!(is_similar_excluded(
            &ex,
            "WARN connection retry attempt=2 host=db.internal"
        ));
        assert!(!is_similar_excluded(
            &ex,
            "fn apply_migration_schema(pool: &PgPool) -> Result<()>"
        ));
    }

    #[test]
    fn editor_resolution_prefers_saved_config_setting_and_adds_line_arg() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = settings_path(tmp.path());
        fs::create_dir_all(cfg.parent().unwrap()).unwrap();
        fs::write(&cfg, "editor nvim -u NONE\n").unwrap();
        let argv =
            resolve_editor_command(Some(tmp.path()), 42, Path::new("/work/src/main.rs")).unwrap();
        assert_eq!(argv, ["nvim", "-u", "NONE", "+42", "/work/src/main.rs"]);
    }

    #[test]
    fn snippet_only_edit_reconstructs_full_file_before_baseline_from_live_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let file_path = tmp.path().join("lib.py");
        fs::write(&file_path, "def header():\n    pass\n\ndef calc():\n    return 42\n").unwrap();
        let mut diffs = SessionDiffs::default();
        diffs.note(&serde_json::json!({
            "toolCallId": "snip1",
            "kind": "edit",
            "status": "completed",
            "rawInput": {
                "filePath": "lib.py",
                "oldString": "def calc():\n    return 1\n",
                "newString": "def calc():\n    return 42\n"
            }
        }));
        let info = FolderSession {
            broker_id: "0123456789ab".to_string(),
            record_name: None,
            explicit_name: Some("agent".to_string()),
            harness: "opencode".to_string(),
            host: None,
            cwd: tmp.path().to_string_lossy().into_owned(),
            running: true,
            first_prompt: None,
            last_ts_ms: 1,
        };
        let mut dirs = BTreeSet::new();
        let agent = build_agent_changes(&info, diffs.files(), 0, 10, &mut dirs);
        assert_eq!(agent.files.len(), 1);
        assert_eq!((agent.added, agent.removed), (1, 1));
        assert_eq!(
            agent.files[0].old.as_deref(),
            Some("def header():\n    pass\n\ndef calc():\n    return 1\n")
        );
    }
}
