//! Low-level non-symlink file/dir readers, `.runs` count reader, `.pinot`
//! allocation walker, and OS liveness checks for `IncrementalIndex`.
use super::model::{FileStamp, ParsedRecord, PK_ENDED, PK_SCROLL, PK_TTY};
use backmux::th::{io::FileStorage, reader::Reader};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

pub(crate) fn resolve_settings_path(home: &Path) -> PathBuf {
    let tails = [".config/backmux/config", ".config/backmux", ".config", ""];
    for tail in tails {
        let candidate = if tail.is_empty() {
            home.to_path_buf()
        } else {
            home.join(tail)
        };
        if let Ok(real) = fs::canonicalize(&candidate) {
            let rest = ".config/backmux/config"
                .strip_prefix(tail)
                .unwrap_or("")
                .trim_start_matches('/');
            return if rest.is_empty() {
                real
            } else {
                real.join(rest)
            };
        }
    }
    home.join(".config/backmux/config")
}

pub(crate) fn stamp_of(meta: &fs::Metadata) -> FileStamp {
    FileStamp {
        mtime_sec: meta.mtime(),
        mtime_nsec: meta.mtime_nsec(),
        size: meta.size(),
        blocks: meta.blocks(),
        ino: meta.ino(),
        dev: meta.dev(),
        nlink: meta.nlink(),
        is_dir: meta.is_dir(),
    }
}

pub(crate) fn read_capped_no_symlink(path: &Path, cap: u64) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > cap {
        return None;
    }
    let f = File::open(path).ok()?;
    let mut buf = String::new();
    f.take(cap).read_to_string(&mut buf).ok()?;
    Some(buf)
}

pub(crate) fn read_runs_count(path: &Path) -> Option<u64> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let file = File::open(path).ok()?;
    let reader = Reader::open(FileStorage::new(file)).ok()?;
    reader.committed_run_count().ok()
}

pub(crate) fn pid_alive(pid: i32) -> bool {
    if pid <= 1 {
        return false;
    }
    let rc = unsafe { libc::kill(pid, 0) };
    if rc == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

pub(crate) fn record_kind(r: &ParsedRecord, current_boot: Option<&str>, pid_ns: u64) -> i32 {
    if r.has_exit_code || r.has_ended_at || (!r.state.is_empty() && r.state != "running") {
        return PK_ENDED;
    }
    if !r.boot_id.is_empty() && current_boot.is_some_and(|b| !b.is_empty() && b != r.boot_id) {
        return PK_ENDED;
    }
    let alive = if r.has_console {
        Path::new(&r.console_sock).exists()
            && ((r.pid_ns != 0 && pid_ns != 0 && r.pid_ns != pid_ns)
                || (pid_alive(r.pid) && (r.broker_pid <= 1 || pid_alive(r.broker_pid))))
    } else {
        pid_alive(r.pid)
    };
    if !alive {
        return PK_ENDED;
    }
    if r.has_console && r.mode_tty {
        PK_TTY
    } else {
        PK_SCROLL
    }
}

pub(crate) struct PinotScan {
    pub bytes: u64,
    pub active_launch_dirs: Vec<PathBuf>,
    pub latest_chunk: Option<PathBuf>,
}

/// Computes allocated bytes for `<id>.pinot` matching `src/store/artifacts.c:pinot_tree`,
/// collecting active launch subdirs and the newest chunk file in a single pass.
pub(crate) fn scan_pinot_dir(dir: &Path) -> PinotScan {
    fn walk(
        path: &Path,
        launch: bool,
        total: &mut u64,
        launches: &mut Vec<PathBuf>,
        latest: &mut Option<(i64, i64, PathBuf)>,
    ) -> bool {
        let Ok(rd) = fs::read_dir(path) else {
            return false;
        };
        for ent in rd.flatten() {
            let name = ent.file_name();
            let Some(n) = name.to_str() else { continue };
            let child = ent.path();
            let Ok(meta) = fs::symlink_metadata(&child) else {
                continue;
            };
            if !launch
                && meta.is_dir()
                && n.len() == 16
                && n.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            {
                launches.push(child.clone());
                if !walk(&child, true, total, launches, latest) {
                    return false;
                }
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            if let Some((a, b)) = n.split_once('_') {
                if !a.is_empty()
                    && !b.is_empty()
                    && a.bytes().all(|c| c.is_ascii_digit())
                    && b.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
                {
                    *total = total.saturating_add(meta.blocks().saturating_mul(512));
                    let key = (meta.mtime(), meta.mtime_nsec());
                    if latest.as_ref().is_none_or(|(s, ns, _)| key > (*s, *ns)) {
                        *latest = Some((key.0, key.1, child));
                    }
                }
            }
        }
        true
    }
    let mut total = 0u64;
    let mut launches = Vec::new();
    let mut latest = None;
    let ok = walk(dir, false, &mut total, &mut launches, &mut latest);
    launches.sort();
    if launches.len() > 2 {
        launches = launches.split_off(launches.len() - 2);
    }
    PinotScan {
        bytes: if ok { total } else { u64::MAX },
        active_launch_dirs: launches,
        latest_chunk: latest.map(|(_, _, p)| p),
    }
}

/// Fast metadata check on active launch subdirs & latest chunk file (zero `read_dir`)
/// to detect whether a running `.pinot` tree grew since the last scan.
pub(crate) fn pinot_running_changed(
    launches: &[PathBuf],
    latest_chunk: Option<&Path>,
    prev_size: Option<(u64, i64, i64)>,
    prev_launch_stamps: &[(i64, i64)],
) -> bool {
    if launches.len() != prev_launch_stamps.len() {
        return true;
    }
    for (p, &(sec, nsec)) in launches.iter().zip(prev_launch_stamps.iter()) {
        let Ok(m) = fs::symlink_metadata(p) else {
            return true;
        };
        if m.mtime() != sec || m.mtime_nsec() != nsec {
            return true;
        }
    }
    if let Some(chunk) = latest_chunk {
        let Ok(m) = fs::symlink_metadata(chunk) else {
            return true;
        };
        let cur = (m.blocks(), m.mtime(), m.mtime_nsec());
        if prev_size != Some(cur) {
            return true;
        }
    }
    false
}

pub(crate) fn read_gap_value(path: &Path) -> u64 {
    read_capped_no_symlink(path, 32)
        .and_then(|s| s.trim_end_matches('\n').parse::<u64>().ok())
        .unwrap_or(0)
}

pub(crate) fn stat_dir(dir: &Path) -> BTreeMap<String, FileStamp> {
    let mut map = BTreeMap::new();
    let Ok(rd) = fs::read_dir(dir) else {
        return map;
    };
    for ent in rd.flatten() {
        let name = ent.file_name();
        let Some(s) = name.to_str() else { continue };
        if let Ok(meta) = fs::symlink_metadata(ent.path()) {
            map.insert(s.to_string(), stamp_of(&meta));
        }
    }
    map
}
