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
use crate::acp::changes::{ChangedFile, SessionDiffs, Source};
use crate::acp::records::{list_project_sessions, FolderSession};

const MAX_LIVE_FILE_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone)]
pub struct TrackedFile {
    pub display_path: String,
    pub abs_path: PathBuf,
    pub(super) previous_path: Option<PathBuf>,
    pub old: Option<String>,
    pub updated: bool,
    pub excerpt: bool,
    pub live_after: String,
    pub on_disk: bool,
    pub report: Option<String>,
    pub operation: &'static str,
    pub diff: FileDiff,
}

impl TrackedFile {
    pub(super) fn review_path(&self) -> std::borrow::Cow<'_, str> {
        match &self.previous_path {
            Some(from) => format!("{} → {}", from.display(), self.abs_path.display()).into(),
            None => self.abs_path.to_string_lossy(),
        }
    }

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
            if let Some(parent) = abs.parent().filter(|dir| dir.is_dir()) {
                watch_dirs.insert(parent.to_path_buf());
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
        let disk = rec.has_text().then(|| read_live_utf8(&abs)).flatten();
        let on_disk = disk.is_some() || (rec.has_text() && abs.exists());
        let mut excerpt = false;
        let mut updated = false;
        let (effective_old, live_after, diff) = if rec.source == Source::ToolInput && rec.old.is_some() {
            // The reported text may be a replacement inside a much larger file.
            if let Some((before, after)) = disk.and_then(|text| reconstruct(rec, text)) {
                let diff = diff_text(before.as_deref(), &after);
                (before, after, diff)
            } else {
                excerpt = true;
                (rec.old.clone(), rec.new.clone(), rec.diff.clone())
            }
        } else if let Some(after) = disk.filter(|text| text != &rec.new) {
            updated = true;
            let diff = diff_text(rec.old.as_deref(), &after);
            (rec.old.clone(), after, diff)
        } else {
            (rec.old.clone(), rec.new.clone(), rec.diff.clone())
        };
        let previous = rec.old_path.as_deref().filter(|p| !p.is_empty());
        rev_hash = fnv64(rev_hash, rec.operation.as_bytes());
        rev_hash = fnv64(rev_hash, previous.unwrap_or_default().as_bytes());
        rev_hash = fnv64(rev_hash, display.as_bytes());
        rev_hash = fnv64(rev_hash, live_after.as_bytes());
        total_added += diff.added;
        total_removed += diff.removed;
        files.push(TrackedFile {
            display_path: display,
            abs_path: abs,
            previous_path: previous.map(|p| cwd.join(p)),
            old: effective_old,
            updated,
            excerpt,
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

// Undo the reported replacements in memory. If the replacement is missing or
// ambiguous, show the actual tool input instead of guessing which line changed.
fn reconstruct(rec: &ChangedFile, after: String) -> Option<(Option<String>, String)> {
    let mut before = after.clone();
    let latest = (rec.old.as_deref(), rec.new.as_str());
    let earlier = rec.earlier_inputs.iter().map(|(a, b)| (a.as_deref(), b.as_str()));
    for (old, new) in std::iter::once(latest).chain(earlier) {
        let Some(old) = old else {
            return (before == new).then_some((None, after));
        };
        let at = before.find(new)?;
        if new.is_empty() || at != before.rfind(new)? {
            return None;
        }
        if before.len() - new.len() + old.len() > MAX_LIVE_FILE_BYTES as usize {
            return None;
        }
        before.replace_range(at..at + new.len(), old);
    }
    Some((Some(before), after))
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

#[cfg(test)]
mod review_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn review_preserves_both_paths_without_inventing_line_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let info = FolderSession {
            broker_id: "0123456789ab".into(),
            record_name: None,
            explicit_name: None,
            harness: "demo".into(),
            host: None,
            cwd: tmp.path().to_string_lossy().into_owned(),
            running: true,
            first_prompt: None,
            last_ts_ms: 1,
        };
        let mut edits = SessionDiffs::default();
        edits.note(&json!({"toolCallId":"a", "content":[{"type":"diff","changes":[
            {"operation":"move","path":"renamed","oldPath":"original"}
        ]}]}));
        edits.note(&json!({"toolCallId":"b","kind":"execute","status":"completed",
            "rawInput":{"cmd":"git mv src dst && test -f dst"},"rawOutput":{"exit_code":0}
        }));
        let mut dirs = BTreeSet::new();
        let agent = build_agent_changes(&info, edits.files(), 0, 10, &mut dirs);
        assert_eq!(agent.files.len(), 2);
        for (file, from, to) in [
            (&agent.files[0], "original", "renamed"),
            (&agent.files[1], "src", "dst"),
        ] {
            let old = tmp.path().join(from);
            let new = tmp.path().join(to);
            assert_eq!(file.review_path(), format!("{} → {}", old.display(), new.display()));
            assert_eq!(file.abs_path, new);
            assert!(!file.has_counts());
            assert!(file.live_after.is_empty());
        }
        assert!(dirs.is_empty());
    }

    #[test]
    fn review_replays_related_edits_and_keeps_ambiguous_text_as_an_excerpt() {
        let tmp = tempfile::tempdir().unwrap();
        let mut edits = SessionDiffs::default();
        let mut record = |id: &str, raw: serde_json::Value| {
            edits.note(&json!({"toolCallId":id,"kind":"edit","status":"completed","rawInput":raw}));
        };
        record("a", json!({"path":"edit","old_text":"first","new_text":"middle"}));
        record("b", json!({"path":"edit","old_string":"middle","new_string":"last"}));
        record("c", json!({"path":"edit","old_str":"two","new_str":"three"}));
        record("d", json!({"path":"create","new_text":"start\n"}));
        record("e", json!({"path":"create","old_text":"start","new_text":"end"}));
        record("f", json!({"path":"ambiguous","oldText":"ab","newText":"aa"}));
        record("g", json!({"path":"delete","old_text":"removed","new_text":""}));
        edits.note(&json!({"content":[{"type":"diff","path":"full","oldText":"old","newText":"new"}]}));
        for (name, text) in [("edit","first line\nlast\nthree\n"), ("create","end\n"),
            ("ambiguous","aaa"), ("delete","kept\n"), ("full","new\nextra")] {
            fs::write(tmp.path().join(name), text).unwrap();
        }
        let info = FolderSession {
            broker_id: "0123456789ab".into(),
            record_name: None,
            explicit_name: None,
            harness: "demo".into(),
            host: None,
            cwd: tmp.path().to_string_lossy().into_owned(),
            running: true,
            first_prompt: None,
            last_ts_ms: 1,
        };
        let agent = build_agent_changes(&info, edits.files(), 0, 10, &mut BTreeSet::new());
        let files = &agent.files;
        assert_eq!(files[0].old.as_deref(), Some("first line\nfirst\ntwo\n"));
        assert_eq!((files[0].diff.added, files[0].diff.removed), (2, 2));
        assert!(!files[0].updated);
        assert_eq!(files[1].old, None);
        assert_eq!(files[1].live_after, "end\n");
        assert!(files[2].excerpt && files[3].excerpt);
        assert_eq!(files[2].live_after, "aa");
        assert_eq!((files[3].diff.added, files[3].diff.removed), (0, 1));
        assert_eq!(files[4].old.as_deref(), Some("old"));
        assert!(files[4].updated);
    }
}
