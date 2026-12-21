//! Changes inbox model: FNV-1a Dice 0.45 similarity filter and external editor
//! command resolution. Legacy ACP `.acp` event-log scanning was removed in BM-61.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use crate::agent_registry::find_on_path;
use crate::diff::FileDiff;
use crate::settings::{setting_in, settings_path};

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
    #[allow(dead_code)]
    pub stamp: u64,
}

pub(super) fn scan_store_changes(
    store: &Path,
    cache: &mut HashMap<String, LogCacheEntry>,
    watch_dirs: &mut BTreeSet<PathBuf>,
) -> Vec<AgentChanges> {
    watch_dirs.insert(store.to_path_buf());
    cache.clear();
    Vec::new()
}

pub(super) fn similar_profile(text: &str) -> Vec<u64> {
    let mut bigrams = Vec::new();
    let bytes = text.as_bytes();
    if bytes.len() < 2 {
        return bigrams;
    }
    for w in bytes.windows(2) {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in w {
            h ^= u64::from(b.to_ascii_lowercase());
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        bigrams.push(h);
    }
    bigrams.sort_unstable();
    bigrams.dedup();
    bigrams
}

pub(super) fn is_similar_excluded(excluded: &[Vec<u64>], text: &str) -> bool {
    if excluded.is_empty() {
        return false;
    }
    let cand = similar_profile(text);
    if cand.is_empty() {
        return false;
    }
    excluded.iter().any(|ex| {
        if ex.is_empty() {
            return false;
        }
        let (mut i, mut j, mut common) = (0usize, 0usize, 0usize);
        while i < ex.len() && j < cand.len() {
            match ex[i].cmp(&cand[j]) {
                std::cmp::Ordering::Less => i += 1,
                std::cmp::Ordering::Greater => j += 1,
                std::cmp::Ordering::Equal => {
                    common += 1;
                    i += 1;
                    j += 1;
                }
            }
        }
        (2 * common) as f64 / (ex.len() + cand.len()) as f64 >= 0.45
    })
}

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
        assert!(is_similar_excluded(&ex, "WARN connection retry attempt=2 host=db.internal"));
        assert!(!is_similar_excluded(&ex, "fn apply_migration_schema(pool: &PgPool) -> Result<()>"));
    }

    #[test]
    fn editor_resolution_prefers_saved_config_setting_and_adds_line_arg() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = settings_path(tmp.path());
        fs::create_dir_all(cfg.parent().unwrap()).unwrap();
        fs::write(&cfg, "editor nvim -u NONE\n").unwrap();
        let argv = resolve_editor_command(Some(tmp.path()), 42, Path::new("/work/src/main.rs")).unwrap();
        assert_eq!(argv, ["nvim", "-u", "NONE", "+42", "/work/src/main.rs"]);
    }
}
