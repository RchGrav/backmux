//! Event-driven in-memory cache of Backmux process records for Chat.
//! Watches `store_base` (for lazy `console`/`inbox`/`links` creation), `record_dir`,
//! `console_dir`, `inbox`, and `links` via OS `DirWatcher`, PLUS live agent process
//! exit events (`EVFILT_PROC` on macOS, `pidfd` + `epoll` on Linux) multiplexed into
//! a single pollable fd so crashed/`SIGKILL`'d agents are pruned immediately with
//! zero 1 s polling and zero `links/` noise triggering full record scans.
use super::proc_mux::ProcMux;
use backmux::events::DirWatcher;
use libc::c_char;
use std::collections::{BTreeSet, HashMap};
use std::ffi::{CStr, CString};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DirStamp {
    dev: u64,
    ino: u64,
    mtime_sec: i64,
    mtime_nsec: i64,
    ctime_sec: i64,
    ctime_nsec: i64,
    nlink: u64,
}

fn dir_stamp(path: &Path) -> Option<DirStamp> {
    let m = std::fs::metadata(path).ok()?;
    Some(DirStamp {
        dev: m.dev(),
        ino: m.ino(),
        mtime_sec: m.mtime(),
        mtime_nsec: m.mtime_nsec(),
        ctime_sec: m.ctime(),
        ctime_nsec: m.ctime_nsec(),
        nlink: m.nlink(),
    })
}

fn pid_alive(pid: i32) -> bool {
    if pid <= 0 {
        return true;
    }
    let rc = unsafe { libc::kill(pid, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[derive(Clone, Debug)]
struct CachedRecord {
    id: CString,
    name: CString,
    agent: CString,
    pid: i32,
    live: bool,
}

pub struct BmChatCache {
    store_base: Option<PathBuf>,
    record_dir: Option<PathBuf>,
    console_dir: Option<PathBuf>,
    watcher: DirWatcher,
    mux: ProcMux,
    watching: bool,
    records_dirty: bool,
    rec_stamp: Option<DirStamp>,
    console_stamp: Option<DirStamp>,
    by_id: HashMap<String, CachedRecord>,
    name_to_id: HashMap<String, String>,
    staging_by_id: HashMap<String, CachedRecord>,
    staging_name_to_id: HashMap<String, String>,
}

impl BmChatCache {
    fn open(store_base: Option<&Path>, record_dir: Option<&Path>) -> Self {
        let store_base = store_base.map(Path::to_path_buf);
        let record_dir = record_dir.map(Path::to_path_buf);
        let console_dir = store_base.as_ref().map(|b| b.join("console"));
        let mut watcher = DirWatcher::new();
        let watching = Self::arm_dirs(&mut watcher, store_base.as_deref(), record_dir.as_deref());
        let mux = ProcMux::new(if watching { watcher.fd() } else { -1 });
        Self {
            rec_stamp: record_dir.as_deref().and_then(dir_stamp),
            console_stamp: console_dir.as_deref().and_then(dir_stamp),
            store_base,
            record_dir,
            console_dir,
            watcher,
            mux,
            watching,
            records_dirty: true,
            by_id: HashMap::new(),
            name_to_id: HashMap::new(),
            staging_by_id: HashMap::new(),
            staging_name_to_id: HashMap::new(),
        }
    }

    /// Watch-Before-Check: arm `store_base` (so lazily-created `console/`,
    /// `inbox/`, `links/` are discovered dynamically), plus existing subdirs.
    fn arm_dirs(
        watcher: &mut DirWatcher,
        store_base: Option<&Path>,
        record_dir: Option<&Path>,
    ) -> bool {
        let mut wanted = BTreeSet::<PathBuf>::new();
        if let Some(dir) = record_dir {
            if dir.is_dir() {
                wanted.insert(dir.to_path_buf());
            }
        }
        if let Some(base) = store_base {
            if base.is_dir() {
                wanted.insert(base.to_path_buf());
            }
            for sub in ["console", "inbox", "links"] {
                let path = base.join(sub);
                if path.is_dir() {
                    wanted.insert(path);
                }
            }
        }
        if wanted.is_empty() || watcher.fd() < 0 {
            return false;
        }
        let _ = watcher.sync_dirs(&wanted);
        true
    }

    fn watch_fd(&self) -> i32 {
        if self.watching {
            self.mux.fd(self.watcher.fd())
        } else {
            -1
        }
    }

    fn on_watch_ready(&mut self) -> bool {
        if !self.watching {
            return false;
        }
        let (mux_dir, proc_fired) = self.mux.drain();
        let dir_fired = self.watcher.drain() || mux_dir;
        if !dir_fired && !proc_fired {
            return false;
        }
        if dir_fired {
            // Re-arm so freshly created console/inbox/links dirs are watched.
            let _ = Self::arm_dirs(
                &mut self.watcher,
                self.store_base.as_deref(),
                self.record_dir.as_deref(),
            );
            // Only mark records_dirty if record_dir or console_dir actually changed;
            // links/ heartbeats or inbox writes never trigger full record JSON walks.
            let next_rec = self.record_dir.as_deref().and_then(dir_stamp);
            let next_con = self.console_dir.as_deref().and_then(dir_stamp);
            if next_rec != self.rec_stamp || next_con != self.console_stamp {
                self.rec_stamp = next_rec;
                self.console_stamp = next_con;
                self.records_dirty = true;
            }
        }
        if proc_fired {
            for rec in self.by_id.values_mut() {
                if rec.live && rec.pid > 0 && !pid_alive(rec.pid) {
                    rec.live = false;
                }
            }
        }
        true
    }

    fn begin_rebuild(&mut self) {
        self.rec_stamp = self.record_dir.as_deref().and_then(dir_stamp);
        self.console_stamp = self.console_dir.as_deref().and_then(dir_stamp);
        self.staging_by_id.clear();
        self.staging_name_to_id.clear();
    }

    fn put(&mut self, id: &str, name: &str, agent: &str, pid: i32, live: bool) {
        if id.is_empty() {
            return;
        }
        let Ok(cid) = CString::new(id) else { return };
        let Ok(cname) = CString::new(name) else { return };
        let Ok(cagent) = CString::new(agent) else { return };
        if !name.is_empty() {
            self.staging_name_to_id
                .entry(name.to_owned())
                .or_insert_with(|| id.to_owned());
        }
        self.staging_by_id.insert(
            id.to_owned(),
            CachedRecord {
                id: cid,
                name: cname,
                agent: cagent,
                pid,
                live,
            },
        );
    }

    fn end_rebuild(&mut self) {
        std::mem::swap(&mut self.by_id, &mut self.staging_by_id);
        std::mem::swap(&mut self.name_to_id, &mut self.staging_name_to_id);
        self.staging_by_id.clear();
        self.staging_name_to_id.clear();
        self.records_dirty = false;
        let live_pids: BTreeSet<i32> = self
            .by_id
            .values()
            .filter(|r| r.live && r.pid > 0)
            .map(|r| r.pid)
            .collect();
        self.mux.sync_pids(&live_pids);
    }

    fn lookup_id(&self, name: &str) -> Option<&str> {
        self.name_to_id.get(name).map(String::as_str)
    }

    fn lookup_by_id(&self, id: &str) -> Option<(&CachedRecord, bool)> {
        let rec = self.by_id.get(id)?;
        let alive = rec.live && (rec.pid <= 0 || pid_alive(rec.pid));
        Some((rec, alive))
    }
}

unsafe fn cstr_to_str<'a>(ptr: *const c_char) -> Option<&'a str> {
    if ptr.is_null() {
        return None;
    }
    CStr::from_ptr(ptr).to_str().ok()
}

unsafe fn copy_cstr(dst: *mut c_char, cap: usize, value: &str) -> bool {
    if dst.is_null() || cap == 0 {
        return false;
    }
    let bytes = value.as_bytes();
    let n = bytes.len().min(cap - 1);
    std::ptr::copy_nonoverlapping(bytes.as_ptr().cast::<c_char>(), dst, n);
    *dst.add(n) = 0;
    true
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_cache_open(
    store_base: *const c_char,
    record_dir: *const c_char,
) -> *mut BmChatCache {
    let base = cstr_to_str(store_base).filter(|s| !s.is_empty()).map(Path::new);
    let rec = cstr_to_str(record_dir).filter(|s| !s.is_empty()).map(Path::new);
    Box::into_raw(Box::new(BmChatCache::open(base, rec)))
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_cache_close(cache: *mut BmChatCache) {
    if !cache.is_null() {
        drop(Box::from_raw(cache));
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_cache_watch_fd(cache: *const BmChatCache) -> i32 {
    cache.as_ref().map_or(-1, BmChatCache::watch_fd)
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_cache_on_watch_ready(cache: *mut BmChatCache) -> bool {
    cache.as_mut().is_some_and(BmChatCache::on_watch_ready)
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_cache_is_dirty(cache: *const BmChatCache) -> bool {
    cache.as_ref().is_none_or(|c| c.records_dirty)
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_cache_mark_dirty(cache: *mut BmChatCache) {
    if let Some(c) = cache.as_mut() {
        c.records_dirty = true;
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_cache_begin_rebuild(cache: *mut BmChatCache) {
    if let Some(c) = cache.as_mut() {
        c.begin_rebuild();
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_cache_put(
    cache: *mut BmChatCache,
    id: *const c_char,
    name: *const c_char,
    agent: *const c_char,
    pid: i32,
    live: bool,
) {
    let Some(c) = cache.as_mut() else { return };
    let Some(id) = cstr_to_str(id) else { return };
    let name = cstr_to_str(name).unwrap_or("");
    let agent = cstr_to_str(agent).unwrap_or("");
    c.put(id, name, agent, pid, live);
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_cache_end_rebuild(cache: *mut BmChatCache) {
    if let Some(c) = cache.as_mut() {
        c.end_rebuild();
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_cache_lookup_id(
    cache: *const BmChatCache,
    name: *const c_char,
    id_out: *mut c_char,
    id_cap: usize,
) -> bool {
    let Some(c) = cache.as_ref() else { return false };
    let Some(name) = cstr_to_str(name) else { return false };
    let Some(id) = c.lookup_id(name) else { return false };
    copy_cstr(id_out, id_cap, id)
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_cache_lookup_by_id(
    cache: *const BmChatCache,
    id: *const c_char,
    live_out: *mut bool,
    agent_out: *mut c_char,
    agent_cap: usize,
) -> bool {
    let Some(c) = cache.as_ref() else { return false };
    let Some(id) = cstr_to_str(id) else { return false };
    let Some((rec, alive)) = c.lookup_by_id(id) else { return false };
    if !live_out.is_null() {
        *live_out = alive;
    }
    if !agent_out.is_null() && agent_cap > 0 {
        copy_cstr(agent_out, agent_cap, rec.agent.to_str().unwrap_or(""));
    }
    true
}

pub type BmChatCacheVisitFn = unsafe extern "C" fn(
    id: *const c_char,
    name: *const c_char,
    agent: *const c_char,
    ctx: *mut libc::c_void,
);

#[no_mangle]
pub unsafe extern "C" fn bm_chat_cache_visit_live_agents(
    cache: *const BmChatCache,
    cb: Option<BmChatCacheVisitFn>,
    ctx: *mut libc::c_void,
) {
    let (Some(c), Some(cb)) = (cache.as_ref(), cb) else {
        return;
    };
    for rec in c.by_id.values() {
        if rec.live && !rec.agent.as_bytes().is_empty() && (rec.pid <= 0 || pid_alive(rec.pid)) {
            cb(rec.id.as_ptr(), rec.name.as_ptr(), rec.agent.as_ptr(), ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn cache_o1_lookups_links_isolation_lazy_subdirs_and_sigkill_exit() {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "bm-chat-cache-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let rec_dir = root.join("records");
        let _ = fs::remove_dir_all(&root);
        // Fresh store: neither console/, inbox/, nor links/ exists yet!
        fs::create_dir_all(&rec_dir).unwrap();

        let mut cache = BmChatCache::open(Some(&root), Some(&rec_dir));
        assert!(cache.watch_fd() >= 0);
        assert!(cache.records_dirty);

        // Spawn a real dummy process so we can verify OS EVFILT_PROC/pidfd exit detection.
        let mut child = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let child_pid = child.id() as i32;

        cache.begin_rebuild();
        cache.put("0123456789ab", "codex_one", "codex", child_pid, true);
        cache.put("deadbeef0001", "ended_agent", "claude", 0, false);
        cache.end_rebuild();
        assert!(!cache.records_dirty);

        // 100 O(1) lookups directly from memory.
        for _ in 0..100 {
            assert_eq!(cache.lookup_id("codex_one"), Some("0123456789ab"));
            let (rec, alive) = cache.lookup_by_id("0123456789ab").unwrap();
            assert!(alive);
            assert_eq!(rec.agent.to_str().unwrap(), "codex");
            assert!(!cache.lookup_by_id("deadbeef0001").unwrap().1);
        }

        // Lazy creation of links/ wakes parent store_base watch and arms links/
        // WITHOUT marking records_dirty!
        let links_dir = root.join("links");
        fs::create_dir(&links_dir).unwrap();
        let mut pfd = libc::pollfd {
            fd: cache.watch_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        assert!(unsafe { libc::poll(&mut pfd, 1, 2000) } > 0);
        assert!(cache.on_watch_ready());
        assert!(!cache.records_dirty, "links dir creation must not trigger record scan");

        // Writing inside newly armed links/ wakes watch_fd without dirtying records.
        fs::write(links_dir.join("heartbeat"), b"ok").unwrap();
        assert!(unsafe { libc::poll(&mut pfd, 1, 2000) } > 0);
        assert!(cache.on_watch_ready());
        assert!(!cache.records_dirty, "links noise must not dirty record cache");

        // SIGKILL child process: OS process-exit watch wakes poll() immediately with
        // ZERO 1 s polling and ZERO record_dir scans, flipping live -> false.
        let _ = child.kill();
        let _ = child.wait();
        assert!(unsafe { libc::poll(&mut pfd, 1, 2000) } > 0);
        assert!(cache.on_watch_ready());
        assert!(!cache.lookup_by_id("0123456789ab").unwrap().1);

        // Mutating record_dir DOES mark records_dirty.
        fs::write(rec_dir.join("newrec.json"), b"{}").unwrap();
        assert!(unsafe { libc::poll(&mut pfd, 1, 2000) } > 0);
        assert!(cache.on_watch_ready());
        assert!(cache.records_dirty);

        let _ = fs::remove_dir_all(&root);
    }
}
