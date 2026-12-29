//! Immutable snapshot assembly from `IncrementalIndex`'s cached state.
use super::fs_io::{pid_alive, record_kind};
use super::model::{
    compute_counts, sort_records, valid_alias, valid_id, IndexSnapshot, LayoutEntry, RecordEntry,
    RemoteEntry, LAYOUT_MAX, REMOTE_MAX,
};
use super::parse::format_remote_state;
use super::scan::IncrementalIndex;
use std::collections::BTreeSet;

pub(crate) fn build_snapshot(idx: &IncrementalIndex) -> IndexSnapshot {
    let mut all_ids: BTreeSet<&str> = BTreeSet::new();
    for id in idx.parsed_records.keys() {
        all_ids.insert(id.as_str());
    }
    for name in idx.log_stamps.keys() {
        if name.len() > 12 {
            let id = &name[..12];
            let suffix = &name[12..];
            if valid_id(id)
                && matches!(
                    suffix,
                    ".log"
                        | ".output"
                        | ".runs"
                        | ".pinot"
                        | ".log.gap"
                        | ".runs.gap"
                        | ".pinot.gap"
                )
            {
                all_ids.insert(id);
            }
        }
    }

    let mut records = Vec::with_capacity(all_ids.len());
    for id in all_ids {
        let mut entry = RecordEntry {
            id: id.to_string(),
            kind: -1,
            ..RecordEntry::default()
        };

        if let Some(rec) = idx.parsed_records.get(id) {
            entry.has_record = true;
            entry.name = rec.name.clone();
            entry.saved = rec.saved;
            entry.keep_running = rec.keep_running;
            entry.lost = rec.lost;
            entry.created_ns = rec.created_ns;
            entry.command = rec.command.clone();
            entry.detail = rec.detail.clone();
            entry.pid = rec.pid;
            entry.kind = record_kind(rec, idx.paths.boot_id.as_deref(), idx.paths.pid_ns);
            entry.needs_prior_boot_reconcile = rec.needs_prior_boot_reconcile;
        }

        let mut media_earliest_ns: Option<i64> = None;
        for suffix in [".log", ".output"] {
            let key = format!("{id}{suffix}");
            if let Some(st) = idx.log_stamps.get(&key) {
                if !st.is_dir {
                    entry.log = true;
                    entry.log_bytes = entry
                        .log_bytes
                        .saturating_add(st.blocks.saturating_mul(512));
                    let ns = st.mtime_sec.saturating_mul(1_000_000_000);
                    media_earliest_ns = Some(media_earliest_ns.map_or(ns, |e| e.min(ns)));
                }
            }
        }

        let runs_key = format!("{id}.runs");
        let runs_stamp = idx.log_stamps.get(&runs_key).filter(|st| !st.is_dir);
        if let Some(st) = runs_stamp {
            entry.recording = true;
            entry.recording_bytes = entry
                .recording_bytes
                .saturating_add(st.blocks.saturating_mul(512));
            let ns = st.mtime_sec.saturating_mul(1_000_000_000);
            media_earliest_ns = Some(media_earliest_ns.map_or(ns, |e| e.min(ns)));
            if let Some(rc) = idx.runs_cache.get(id) {
                entry.runs_known = rc.runs_known;
                entry.run_count = rc.run_count;
            }
        }

        let pinot_key = format!("{id}.pinot");
        if let Some(st) = idx.log_stamps.get(&pinot_key) {
            let dup = !st.is_dir
                && st.nlink >= 2
                && runs_stamp.is_some_and(|rs| rs.dev == st.dev && rs.ino == st.ino);
            if !dup {
                entry.recording = true;
                let ns = st.mtime_sec.saturating_mul(1_000_000_000);
                media_earliest_ns = Some(media_earliest_ns.map_or(ns, |e| e.min(ns)));
                if st.is_dir {
                    let b = idx.pinot_cache.get(id).map_or(0, |p| p.bytes);
                    entry.recording_bytes = if b == u64::MAX {
                        u64::MAX
                    } else {
                        entry.recording_bytes.saturating_add(b)
                    };
                } else {
                    entry.recording_bytes = entry
                        .recording_bytes
                        .saturating_add(st.blocks.saturating_mul(512));
                }
            }
        }

        if !entry.recording {
            entry.runs_known = true;
            entry.run_count = 0;
        }
        if !entry.has_record {
            if let Some(ns) = media_earliest_ns {
                entry.created_ns = ns;
            }
        }
        if let Some(cov) = idx.gap_cache.get(id) {
            entry.coverage = cov.clone();
        }
        if !entry.has_record && !entry.log && !entry.recording {
            continue;
        }

        match idx.history_cache.get(id) {
            None => {
                entry.log_protected = false;
                entry.recording_protected = false;
            }
            Some(h) if !h.usable => {
                entry.log_protected = true;
                entry.recording_protected = true;
            }
            Some(h) => {
                entry.log_protected = h.meta.log_protected;
                entry.recording_protected = h.meta.recording_protected;
                if !entry.has_record {
                    if !h.meta.name.is_empty() {
                        entry.name = h.meta.name.clone();
                    }
                    if h.meta.created_ns > 0 {
                        entry.created_ns = h.meta.created_ns;
                    }
                }
            }
        }

        if let Some(Some(h)) = idx.held_cache.get(id) {
            if pid_alive(h.pid) {
                entry.held = Some(h.clone());
            }
        }
        records.push(entry);
    }

    sort_records(&mut records);
    let (n_tty, n_scroll, n_ended, recording_bytes, need_reconcile) =
        compute_counts(&records, idx.paths.self_id.as_deref());

    let mut layout_names: Vec<String> = idx
        .layout_stamps
        .keys()
        .filter(|n| valid_alias(n))
        .cloned()
        .collect();
    layout_names.sort();
    layout_names.truncate(LAYOUT_MAX);
    let layouts: Vec<LayoutEntry> = layout_names
        .into_iter()
        .map(|name| {
            let autoload_zone = idx
                .config_meta
                .autoload
                .iter()
                .position(|a| a == &name)
                .map_or(0, |z| (z + 1) as i32);
            let came_from = idx
                .layout_from_cache
                .get(&name)
                .cloned()
                .unwrap_or_default();
            LayoutEntry {
                name,
                came_from,
                autoload_zone,
            }
        })
        .collect();

    let mut remotes: Vec<RemoteEntry> = Vec::new();
    for rc in &idx.config_meta.remotes {
        let status = idx
            .link_status_cache
            .get(&rc.name)
            .map(String::as_str)
            .unwrap_or("");
        let said = idx
            .link_said_cache
            .get(&rc.name)
            .cloned()
            .unwrap_or_default();
        remotes.push(RemoteEntry {
            name: rc.name.clone(),
            command: rc.command.clone(),
            state: format_remote_state(true, rc.linked, status).to_string(),
            said,
            color: rc.color,
            linked: rc.linked,
            has_entry: true,
        });
    }
    let mut from_names: Vec<String> = idx
        .link_stamps
        .keys()
        .filter_map(|k| k.strip_suffix(".from"))
        .filter(|n| valid_alias(n) && !remotes.iter().any(|r| r.name == *n))
        .map(ToOwned::to_owned)
        .collect();
    from_names.sort();
    from_names.truncate(REMOTE_MAX);
    for name in from_names {
        let status = idx
            .link_status_cache
            .get(&name)
            .map(String::as_str)
            .unwrap_or("");
        let said = idx.link_said_cache.get(&name).cloned().unwrap_or_default();
        let color = idx.config_meta.colors.get(&name).copied().unwrap_or(0);
        remotes.push(RemoteEntry {
            name,
            command: String::new(),
            state: format_remote_state(false, false, status).to_string(),
            said,
            color,
            linked: false,
            has_entry: false,
        });
    }

    let has_links = idx.paths.links_dir.is_dir() && !idx.link_stamps.is_empty();

    IndexSnapshot {
        generation: idx.generation,
        records_digest: idx.records_digest,
        recording_bytes,
        n_tty,
        n_scroll,
        n_ended,
        need_reconcile,
        has_links,
        records,
        layouts,
        autoload: idx.config_meta.autoload.clone(),
        remotes,
    }
}
