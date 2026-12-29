//! Incremental filesystem scanner owned exclusively by `RecordIndexActor`.
//! Runs ONLY on the background actor thread — never on the compositor thread.
//! Caches per-file `FileStamp`s so unchanged records, `.runs`, `.pinot` chunk
//! trees, layouts, and remote metadata are never re-opened or re-parsed.
use super::fs_io::{
    pinot_running_changed, read_capped_no_symlink, read_gap_value, read_runs_count, record_kind,
    resolve_settings_path, scan_pinot_dir, stamp_of, stat_dir,
};
use super::model::{
    diff_stamps, valid_alias, valid_id, ConfigMeta, Coverage, FileStamp, HeldInfo, HistoryMeta,
    IndexSnapshot, ParsedRecord, PK_ENDED,
};
use super::parse::{
    parse_config_settings, parse_held_text, parse_history_json, parse_layout_came_from,
    parse_record_json, parse_said_line,
};
use super::snapshot::build_snapshot;
use backmux::agent_registry::{self, AgentMatcher};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const MAX_SMALL_FILE: u64 = 256 * 1024;
const MAX_LAYOUT_BYTES: u64 = 256 * 1024;

#[derive(Clone, Debug)]
pub(crate) struct StorePaths {
    pub store_base: PathBuf,
    pub record_dir: PathBuf,
    pub log_dir: PathBuf,
    pub console_dir: PathBuf,
    pub links_dir: PathBuf,
    pub home_dir: Option<PathBuf>,
    pub boot_id: Option<String>,
    pub self_id: Option<String>,
    pub pid_ns: u64,
}

impl StorePaths {
    pub fn config_path(&self) -> Option<PathBuf> {
        let home = self.home_dir.as_ref()?;
        Some(resolve_settings_path(home))
    }

    pub fn layouts_dir(&self) -> Option<PathBuf> {
        let cfg = self.config_path()?;
        Some(cfg.parent()?.join("layouts"))
    }
}

#[derive(Default)]
pub(crate) struct CachedPinot {
    pub bytes: u64,
    pub active_launch_dirs: Vec<PathBuf>,
    pub latest_chunk: Option<PathBuf>,
    pub latest_chunk_stamp: Option<(u64, i64, i64)>,
    pub launch_stamps: Vec<(i64, i64)>,
}

#[derive(Default)]
pub(crate) struct CachedRuns {
    pub runs_known: bool,
    pub run_count: u64,
}

#[derive(Default)]
pub(crate) struct CachedHistory {
    pub usable: bool,
    pub meta: HistoryMeta,
}

/// Mutable incremental cache owned solely by the `RecordIndexActor` thread.
pub(crate) struct IncrementalIndex {
    pub(crate) paths: StorePaths,
    pub(crate) generation: u64,
    pub(crate) records_digest: u64,
    record_stamps: BTreeMap<String, FileStamp>,
    pub(crate) log_stamps: BTreeMap<String, FileStamp>,
    pub(crate) link_stamps: BTreeMap<String, FileStamp>,
    pub(crate) layout_stamps: BTreeMap<String, FileStamp>,
    config_stamp: Option<FileStamp>,
    pub(crate) parsed_records: BTreeMap<String, ParsedRecord>,
    pub(crate) runs_cache: BTreeMap<String, CachedRuns>,
    pub(crate) pinot_cache: BTreeMap<String, CachedPinot>,
    pub(crate) history_cache: BTreeMap<String, CachedHistory>,
    pub(crate) gap_cache: BTreeMap<String, Coverage>,
    pub(crate) layout_from_cache: BTreeMap<String, String>,
    pub(crate) link_status_cache: BTreeMap<String, String>,
    pub(crate) link_said_cache: BTreeMap<String, String>,
    pub(crate) held_cache: BTreeMap<String, Option<HeldInfo>>,
    pub(crate) config_meta: ConfigMeta,
    agent_matcher: AgentMatcher,
    matcher_extra: String,
}

impl IncrementalIndex {
    pub fn new(paths: StorePaths) -> Self {
        let home = paths.home_dir.as_deref().unwrap_or_else(|| Path::new(""));
        let registry = agent_registry::load_manifest_cached_only_with(home, None);
        let agent_matcher = AgentMatcher::new(&registry, "");
        Self {
            paths,
            generation: 0,
            records_digest: 0,
            record_stamps: BTreeMap::new(),
            log_stamps: BTreeMap::new(),
            link_stamps: BTreeMap::new(),
            layout_stamps: BTreeMap::new(),
            config_stamp: None,
            parsed_records: BTreeMap::new(),
            runs_cache: BTreeMap::new(),
            pinot_cache: BTreeMap::new(),
            history_cache: BTreeMap::new(),
            gap_cache: BTreeMap::new(),
            layout_from_cache: BTreeMap::new(),
            link_status_cache: BTreeMap::new(),
            link_said_cache: BTreeMap::new(),
            held_cache: BTreeMap::new(),
            config_meta: ConfigMeta::default(),
            agent_matcher,
            matcher_extra: String::new(),
        }
    }

    /// Directories to arm with `DirWatcher` (including parents of optional subdirs).
    pub fn watch_dirs(&self) -> BTreeSet<PathBuf> {
        let mut dirs = BTreeSet::new();
        for p in [
            &self.paths.store_base,
            &self.paths.record_dir,
            &self.paths.log_dir,
            &self.paths.console_dir,
            &self.paths.links_dir,
        ] {
            if p.is_dir() {
                dirs.insert(p.clone());
            }
        }
        if let Some(cfg) = self.paths.config_path() {
            if let Some(parent) = cfg.parent() {
                if parent.is_dir() {
                    dirs.insert(parent.to_path_buf());
                }
                if let Some(gp) = parent.parent() {
                    if gp.is_dir() {
                        dirs.insert(gp.to_path_buf());
                    } else if let Some(home) = &self.paths.home_dir {
                        if home.is_dir() {
                            dirs.insert(home.clone());
                        }
                    }
                }
            }
        }
        if let Some(ldir) = self.paths.layouts_dir() {
            if ldir.is_dir() {
                dirs.insert(ldir);
            }
        }
        let mut extra = 0usize;
        for (id, rec) in &self.parsed_records {
            if extra >= 8 {
                break;
            }
            if record_kind(rec, self.paths.boot_id.as_deref(), self.paths.pid_ns) == PK_ENDED {
                continue;
            }
            if let Some(pc) = self.pinot_cache.get(id) {
                for ldir in &pc.active_launch_dirs {
                    if extra >= 8 {
                        break;
                    }
                    if ldir.is_dir() {
                        dirs.insert(ldir.clone());
                        extra += 1;
                    }
                }
            }
        }
        dirs
    }

    /// Individual files to watch on macOS for in-place writes. Each category
    /// has a dedicated slot cap so links files cannot crowd out active recordings.
    pub fn watch_files(&self) -> Vec<PathBuf> {
        let mut files = Vec::new();
        if let Some(cfg) = self.paths.config_path() {
            if cfg.is_file() {
                files.push(cfg);
            }
        }
        let mut runs_added = 0usize;
        let mut chunks_added = 0usize;
        for (id, rec) in &self.parsed_records {
            if runs_added >= 8 && chunks_added >= 8 {
                break;
            }
            if record_kind(rec, self.paths.boot_id.as_deref(), self.paths.pid_ns) == PK_ENDED {
                continue;
            }
            if runs_added < 8 {
                let runs = self.paths.log_dir.join(format!("{id}.runs"));
                if runs.is_file() {
                    files.push(runs);
                    runs_added += 1;
                }
            }
            if chunks_added < 8 {
                if let Some(chunk) = self
                    .pinot_cache
                    .get(id)
                    .and_then(|pc| pc.latest_chunk.as_ref())
                {
                    if chunk.is_file() {
                        files.push(chunk.clone());
                        chunks_added += 1;
                    }
                }
            }
        }
        let mut links_added = 0usize;
        for name in self.link_stamps.keys() {
            if links_added >= 16 {
                break;
            }
            if name.ends_with(".status") || name.ends_with(".said") || name.ends_with(".held") {
                files.push(self.paths.links_dir.join(name));
                links_added += 1;
            }
        }
        files
    }

    /// Running process and broker PIDs to monitor via `EVFILT_PROC` / `pidfd`.
    pub fn running_pids(&self) -> BTreeSet<i32> {
        let mut pids = BTreeSet::new();
        for rec in self.parsed_records.values() {
            if record_kind(rec, self.paths.boot_id.as_deref(), self.paths.pid_ns) == PK_ENDED {
                continue;
            }
            if rec.pid > 1 {
                pids.insert(rec.pid);
            }
            if rec.broker_pid > 1 {
                pids.insert(rec.broker_pid);
            }
        }
        pids
    }

    /// Performs an incremental refresh, only re-opening files whose `FileStamp` changed.
    pub fn scan(&mut self, force_running_pinot: bool) -> IndexSnapshot {
        self.scan_config();
        self.scan_records();
        self.scan_logs(force_running_pinot);
        self.scan_layouts();
        self.scan_links();
        self.generation += 1;
        build_snapshot(self)
    }

    fn scan_records(&mut self) {
        let next = stat_dir(&self.paths.record_dir);
        let diff = diff_stamps(&self.record_stamps, &next);
        for name in &diff.removed {
            if let Some(id) = name.strip_suffix(".json") {
                self.parsed_records.remove(id);
            }
        }
        for name in diff.added.iter().chain(diff.modified.iter()) {
            let Some(id) = name.strip_suffix(".json") else {
                continue;
            };
            if !valid_id(id) {
                continue;
            }
            let path = self.paths.record_dir.join(name);
            match read_capped_no_symlink(&path, MAX_SMALL_FILE).and_then(|s| {
                parse_record_json(
                    id,
                    &s,
                    self.paths.boot_id.as_deref(),
                    Some(&self.agent_matcher),
                )
            }) {
                Some(rec) => {
                    self.parsed_records.insert(id.to_string(), rec);
                }
                None => {
                    self.parsed_records.remove(id);
                }
            }
        }
        self.record_stamps = next;
        let mut digest = 1469598103934665603u64;
        for (k, st) in &self.record_stamps {
            for b in k.as_bytes() {
                digest = (digest ^ u64::from(*b)).wrapping_mul(1099511628211);
            }
            for v in [
                st.mtime_sec as u64,
                st.mtime_nsec as u64,
                st.size,
                st.ino,
            ] {
                digest = (digest ^ v).wrapping_mul(1099511628211);
            }
        }
        self.records_digest = digest;
    }

    fn scan_logs(&mut self, force_running_pinot: bool) {
        let next = stat_dir(&self.paths.log_dir);
        let diff = diff_stamps(&self.log_stamps, &next);
        let mut dirty_gaps: BTreeSet<String> = BTreeSet::new();

        for name in &diff.removed {
            if let Some(id) = name.strip_suffix(".runs") {
                self.runs_cache.remove(id);
            } else if let Some(id) = name.strip_suffix(".pinot") {
                self.pinot_cache.remove(id);
            } else if let Some(id) = name.strip_suffix(".history") {
                self.history_cache.remove(id);
            } else if let Some(id) = gap_id_of(name) {
                dirty_gaps.insert(id.to_string());
            }
        }

        let mut refreshed_pinot: BTreeSet<String> = BTreeSet::new();
        for name in diff.added.iter().chain(diff.modified.iter()) {
            let Some(&stamp) = next.get(name) else {
                continue;
            };
            if let Some(id) = name.strip_suffix(".runs") {
                if valid_id(id) && !stamp.is_dir {
                    let rc = read_runs_count(&self.paths.log_dir.join(name));
                    self.runs_cache.insert(
                        id.to_string(),
                        CachedRuns {
                            runs_known: rc.is_some(),
                            run_count: rc.unwrap_or(0),
                        },
                    );
                }
            } else if let Some(id) = name.strip_suffix(".pinot") {
                if valid_id(id) && stamp.is_dir {
                    self.refresh_pinot_entry(id);
                    refreshed_pinot.insert(id.to_string());
                }
            } else if let Some(id) = name.strip_suffix(".history") {
                if valid_id(id) && !stamp.is_dir {
                    let parsed = read_capped_no_symlink(&self.paths.log_dir.join(name), 4096)
                        .and_then(|s| parse_history_json(&s));
                    self.history_cache.insert(
                        id.to_string(),
                        CachedHistory {
                            usable: parsed.is_some(),
                            meta: parsed.unwrap_or_default(),
                        },
                    );
                }
            } else if let Some(id) = gap_id_of(name) {
                if valid_id(id) {
                    dirty_gaps.insert(id.to_string());
                }
            }
        }

        let running_ids: Vec<String> = self
            .parsed_records
            .iter()
            .filter(|(id, rec)| {
                !refreshed_pinot.contains(id.as_str())
                    && record_kind(rec, self.paths.boot_id.as_deref(), self.paths.pid_ns)
                        != PK_ENDED
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in running_ids {
            let pname = format!("{id}.pinot");
            if !next.get(&pname).is_some_and(|st| st.is_dir) {
                continue;
            }
            let changed = force_running_pinot
                || self.pinot_cache.get(&id).is_none_or(|pc| {
                    pinot_running_changed(
                        &pc.active_launch_dirs,
                        pc.latest_chunk.as_deref(),
                        pc.latest_chunk_stamp,
                        &pc.launch_stamps,
                    )
                });
            if changed {
                self.refresh_pinot_entry(&id);
            }
        }

        for id in dirty_gaps {
            let mut cov = Coverage::default();
            for (suffix, flag, val) in [
                (".log.gap", &mut cov.log_gap, &mut cov.log_end),
                (".runs.gap", &mut cov.run_gap, &mut cov.run_ns),
                (".pinot.gap", &mut cov.screen_gap, &mut cov.screen_ns),
            ] {
                let key = format!("{id}{suffix}");
                if next.get(&key).is_some_and(|st| !st.is_dir) {
                    *flag = true;
                    *val = read_gap_value(&self.paths.log_dir.join(&key));
                }
            }
            if cov.log_gap || cov.run_gap || cov.screen_gap {
                self.gap_cache.insert(id, cov);
            } else {
                self.gap_cache.remove(&id);
            }
        }
        self.log_stamps = next;
    }

    fn refresh_pinot_entry(&mut self, id: &str) {
        let dir = self.paths.log_dir.join(format!("{id}.pinot"));
        let scanned = scan_pinot_dir(&dir);
        let launch_stamps = scanned
            .active_launch_dirs
            .iter()
            .map(|p| {
                fs::symlink_metadata(p)
                    .map(|m| (m.mtime(), m.mtime_nsec()))
                    .unwrap_or((0, 0))
            })
            .collect();
        let latest_chunk_stamp = scanned.latest_chunk.as_ref().and_then(|p| {
            fs::symlink_metadata(p)
                .ok()
                .map(|m| (m.blocks(), m.mtime(), m.mtime_nsec()))
        });
        self.pinot_cache.insert(
            id.to_string(),
            CachedPinot {
                bytes: scanned.bytes,
                active_launch_dirs: scanned.active_launch_dirs,
                latest_chunk: scanned.latest_chunk,
                latest_chunk_stamp,
                launch_stamps,
            },
        );
    }

    fn scan_config(&mut self) {
        let Some(cfg) = self.paths.config_path() else {
            self.config_stamp = None;
            self.config_meta = ConfigMeta::default();
            return;
        };
        let stamp = fs::symlink_metadata(&cfg)
            .ok()
            .filter(|m| m.is_file())
            .map(|m| stamp_of(&m));
        if stamp == self.config_stamp {
            return;
        }
        self.config_stamp = stamp;
        self.config_meta = stamp
            .and_then(|_| read_capped_no_symlink(&cfg, MAX_SMALL_FILE))
            .map(|text| parse_config_settings(&text))
            .unwrap_or_default();
        if self.config_meta.agents_extra != self.matcher_extra {
            self.matcher_extra = self.config_meta.agents_extra.clone();
            let home = self.paths.home_dir.as_deref().unwrap_or_else(|| Path::new(""));
            let registry = agent_registry::load_manifest_cached_only_with(home, None);
            self.agent_matcher = AgentMatcher::new(&registry, &self.matcher_extra);
            self.record_stamps.clear();
        }
    }

    fn scan_layouts(&mut self) {
        let Some(dir) = self.paths.layouts_dir() else {
            self.layout_stamps.clear();
            self.layout_from_cache.clear();
            return;
        };
        let next = stat_dir(&dir);
        let diff = diff_stamps(&self.layout_stamps, &next);
        for name in &diff.removed {
            self.layout_from_cache.remove(name);
        }
        for name in diff.added.iter().chain(diff.modified.iter()) {
            if !valid_alias(name) {
                continue;
            }
            let from = read_capped_no_symlink(&dir.join(name), MAX_LAYOUT_BYTES)
                .map(|text| parse_layout_came_from(&text))
                .unwrap_or_default();
            self.layout_from_cache.insert(name.clone(), from);
        }
        self.layout_stamps = next;
    }

    fn scan_links(&mut self) {
        let next = stat_dir(&self.paths.links_dir);
        let diff = diff_stamps(&self.link_stamps, &next);
        for name in &diff.removed {
            if let Some(m) = name.strip_suffix(".status") {
                self.link_status_cache.remove(m);
            } else if let Some(m) = name.strip_suffix(".said") {
                self.link_said_cache.remove(m);
            } else if let Some(id) = name.strip_suffix(".held") {
                self.held_cache.remove(id);
            }
        }
        for name in diff.added.iter().chain(diff.modified.iter()) {
            let path = self.paths.links_dir.join(name);
            if let Some(m) = name.strip_suffix(".status") {
                if valid_alias(m) {
                    let s = read_capped_no_symlink(&path, 4096)
                        .map(|t| t.lines().next().unwrap_or("").to_string())
                        .unwrap_or_default();
                    self.link_status_cache.insert(m.to_string(), s);
                }
            } else if let Some(m) = name.strip_suffix(".said") {
                if valid_alias(m) {
                    let s = read_capped_no_symlink(&path, 16384)
                        .map(|t| parse_said_line(&t))
                        .unwrap_or_default();
                    self.link_said_cache.insert(m.to_string(), s);
                }
            } else if let Some(id) = name.strip_suffix(".held") {
                if valid_id(id) {
                    let h = read_capped_no_symlink(&path, 4096).and_then(|t| parse_held_text(&t));
                    self.held_cache.insert(id.to_string(), h);
                }
            }
        }
        self.link_stamps = next;
    }
}

fn gap_id_of(name: &str) -> Option<&str> {
    name.strip_suffix(".log.gap")
        .or_else(|| name.strip_suffix(".runs.gap"))
        .or_else(|| name.strip_suffix(".pinot.gap"))
}
