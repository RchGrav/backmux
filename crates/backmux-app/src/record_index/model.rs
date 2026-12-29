//! Pure-core data model, incremental directory diffing, sorting, and counter
//! aggregation for `RecordIndexActor` (zero OS I/O).
use std::collections::BTreeMap;

pub(crate) const PK_TTY: i32 = 0;
pub(crate) const PK_SCROLL: i32 = 1;
pub(crate) const PK_ENDED: i32 = 2;
pub(crate) const REMOTE_MAX: usize = 16;
pub(crate) const REMOTE_COLORS: i32 = 8;
pub(crate) const LAYOUT_MAX: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct FileStamp {
    pub mtime_sec: i64,
    pub mtime_nsec: i64,
    pub size: u64,
    pub blocks: u64,
    pub ino: u64,
    pub dev: u64,
    pub nlink: u64,
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct DirDiff {
    pub added: Vec<String>,
    pub modified: Vec<String>,
    pub removed: Vec<String>,
}

/// Computes exact added/modified/removed keys between two directory snapshots.
pub(crate) fn diff_stamps(
    prev: &BTreeMap<String, FileStamp>,
    next: &BTreeMap<String, FileStamp>,
) -> DirDiff {
    let mut diff = DirDiff::default();
    for (k, v) in next {
        match prev.get(k) {
            None => diff.added.push(k.clone()),
            Some(old) if old != v => diff.modified.push(k.clone()),
            Some(_) => {}
        }
    }
    for k in prev.keys() {
        if !next.contains_key(k) {
            diff.removed.push(k.clone());
        }
    }
    diff
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Coverage {
    pub log_gap: bool,
    pub run_gap: bool,
    pub screen_gap: bool,
    pub log_end: u64,
    pub run_ns: u64,
    pub screen_ns: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PickDetail {
    pub id: String,
    pub name: String,
    pub sock: String,
    pub program: String,
    pub args: String,
    pub working: String,
    pub started: String,
    pub agent: String,
    pub tty: bool,
    pub pipe: bool,
    pub shell: bool,
    pub acp: bool,
    pub exit_code: i32,
    pub lost: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct HeldInfo {
    pub machine: String,
    pub addr: String,
    pub pid: i32,
    pub waiting: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ParsedRecord {
    pub id: String,
    pub name: String,
    pub saved: bool,
    pub keep_running: bool,
    pub lost: bool,
    pub created_ns: i64,
    pub pid: i32,
    pub broker_pid: i32,
    pub pid_ns: u64,
    pub has_console: bool,
    pub console_sock: String,
    pub state: String,
    pub boot_id: String,
    pub has_exit_code: bool,
    pub has_ended_at: bool,
    pub has_term_signal: bool,
    pub has_launch_error: bool,
    pub has_host: bool,
    pub mode_tty: bool,
    pub command: String,
    pub detail: PickDetail,
    pub needs_prior_boot_reconcile: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct HistoryMeta {
    pub name: String,
    pub created_ns: i64,
    pub log_protected: bool,
    pub recording_protected: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RecordEntry {
    pub id: String,
    pub name: String,
    pub command: String,
    pub created_ns: i64,
    pub log_bytes: u64,
    pub recording_bytes: u64,
    pub has_record: bool,
    pub saved: bool,
    pub keep_running: bool,
    pub lost: bool,
    pub log: bool,
    pub recording: bool,
    pub log_protected: bool,
    pub recording_protected: bool,
    pub coverage: Coverage,
    pub kind: i32,
    pub pid: i32,
    pub detail: PickDetail,
    pub runs_known: bool,
    pub run_count: u64,
    pub held: Option<HeldInfo>,
    pub needs_prior_boot_reconcile: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LayoutEntry {
    pub name: String,
    pub came_from: String,
    pub autoload_zone: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RemoteConfigEntry {
    pub name: String,
    pub command: String,
    pub color: i32,
    pub linked: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ConfigMeta {
    pub remotes: Vec<RemoteConfigEntry>,
    pub colors: BTreeMap<String, i32>,
    pub autoload: [String; 9],
    pub agents_extra: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RemoteEntry {
    pub name: String,
    pub command: String,
    pub state: String,
    pub said: String,
    pub color: i32,
    pub linked: bool,
    pub has_entry: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct IndexSnapshot {
    pub generation: u64,
    pub records_digest: u64,
    pub recording_bytes: u64,
    pub n_tty: i32,
    pub n_scroll: i32,
    pub n_ended: i32,
    pub need_reconcile: bool,
    pub has_links: bool,
    pub records: Vec<RecordEntry>,
    pub layouts: Vec<LayoutEntry>,
    pub autoload: [String; 9],
    pub remotes: Vec<RemoteEntry>,
}

pub(crate) fn valid_id(s: &str) -> bool {
    s.len() == 12 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub(crate) fn valid_alias(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub(crate) fn sort_records(records: &mut [RecordEntry]) {
    records.sort_by(|a, b| b.created_ns.cmp(&a.created_ns).then_with(|| a.id.cmp(&b.id)));
}

pub(crate) fn compute_counts(
    records: &[RecordEntry],
    self_id: Option<&str>,
) -> (i32, i32, i32, u64, bool) {
    let (mut n_tty, mut n_scroll, mut n_ended) = (0i32, 0i32, 0i32);
    let mut recording_bytes = 0u64;
    let mut need_reconcile = false;
    for r in records {
        if r.recording && r.recording_bytes != u64::MAX {
            recording_bytes = recording_bytes.saturating_add(r.recording_bytes);
        }
        if !r.has_record {
            continue;
        }
        if r.needs_prior_boot_reconcile {
            need_reconcile = true;
        }
        if self_id.is_some_and(|s| !s.is_empty() && s == r.id) {
            continue;
        }
        match r.kind {
            PK_TTY => n_tty += 1,
            PK_SCROLL => n_scroll += 1,
            _ => n_ended += 1,
        }
    }
    (n_tty, n_scroll, n_ended, recording_bytes, need_reconcile)
}
