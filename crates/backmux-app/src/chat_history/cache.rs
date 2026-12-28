//! Event-driven in-memory cache of Backmux process records for Chat.
//! Watches `record_dir`, `inbox`, and `links` via OS `DirWatcher` (Watch-Before-Check)
//! so sender lookups (`name -> id`), liveness checks, and picker lists run in O(1)
//! without per-message or 1 s periodic `backmux_for_each_record` scans.
use backmux::events::DirWatcher;
use libc::c_char;
use std::collections::{BTreeSet, HashMap};
use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
struct CachedRecord {
    id: CString,
    name: CString,
    agent: CString,
    live: bool,
}

pub struct BmChatCache {
    watcher: DirWatcher,
    watching: bool,
    dirty: bool,
    by_id: HashMap<String, CachedRecord>,
    name_to_id: HashMap<String, String>,
    staging_by_id: HashMap<String, CachedRecord>,
    staging_name_to_id: HashMap<String, String>,
}

impl BmChatCache {
    fn open(store_base: Option<&Path>, record_dir: Option<&Path>) -> Self {
        let mut watcher = DirWatcher::new();
        // Watch-Before-Check: arm OS directory watches BEFORE the first scan
        // so changes racing with the initial population are never missed.
        let mut wanted = BTreeSet::<PathBuf>::new();
        if let Some(dir) = record_dir {
            if dir.is_dir() {
                wanted.insert(dir.to_path_buf());
            }
        }
        if let Some(base) = store_base {
            for sub in ["inbox", "links"] {
                let path = base.join(sub);
                if path.is_dir() {
                    wanted.insert(path);
                }
            }
        }
        let watching =
            !wanted.is_empty() && !watcher.sync_dirs(&wanted).is_empty() && watcher.fd() >= 0;
        Self {
            watcher,
            watching,
            dirty: true,
            by_id: HashMap::new(),
            name_to_id: HashMap::new(),
            staging_by_id: HashMap::new(),
            staging_name_to_id: HashMap::new(),
        }
    }

    fn watch_fd(&self) -> i32 {
        if self.watching {
            self.watcher.fd()
        } else {
            -1
        }
    }

    fn on_watch_ready(&mut self) -> bool {
        if !self.watching {
            return false;
        }
        if self.watcher.drain() {
            self.dirty = true;
            return true;
        }
        false
    }

    fn begin_rebuild(&mut self) {
        self.staging_by_id.clear();
        self.staging_name_to_id.clear();
    }

    fn put(&mut self, id: &str, name: &str, agent: &str, live: bool) {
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
                live,
            },
        );
    }

    fn end_rebuild(&mut self) {
        std::mem::swap(&mut self.by_id, &mut self.staging_by_id);
        std::mem::swap(&mut self.name_to_id, &mut self.staging_name_to_id);
        self.staging_by_id.clear();
        self.staging_name_to_id.clear();
        self.dirty = false;
    }

    fn lookup_id(&self, name: &str) -> Option<&str> {
        self.name_to_id.get(name).map(String::as_str)
    }

    fn lookup_by_id(&self, id: &str) -> Option<&CachedRecord> {
        self.by_id.get(id)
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
    cache.as_ref().is_none_or(|c| c.dirty)
}

#[no_mangle]
pub unsafe extern "C" fn bm_chat_cache_mark_dirty(cache: *mut BmChatCache) {
    if let Some(c) = cache.as_mut() {
        c.dirty = true;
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
    live: bool,
) {
    let Some(c) = cache.as_mut() else { return };
    let Some(id) = cstr_to_str(id) else { return };
    let name = cstr_to_str(name).unwrap_or("");
    let agent = cstr_to_str(agent).unwrap_or("");
    c.put(id, name, agent, live);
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
    let Some(rec) = c.lookup_by_id(id) else { return false };
    if !live_out.is_null() {
        *live_out = rec.live;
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
        if rec.live && !rec.agent.as_bytes().is_empty() {
            cb(rec.id.as_ptr(), rec.name.as_ptr(), rec.agent.as_ptr(), ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn cache_o1_lookups_and_dir_watch_invalidation() {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "bm-chat-cache-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let rec_dir = root.join("records");
        let inbox_dir = root.join("inbox");
        let links_dir = root.join("links");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&rec_dir).unwrap();
        fs::create_dir_all(&inbox_dir).unwrap();
        fs::create_dir_all(&links_dir).unwrap();

        let mut cache = BmChatCache::open(Some(&root), Some(&rec_dir));
        assert!(cache.watch_fd() >= 0);
        assert!(cache.dirty);

        cache.begin_rebuild();
        cache.put("0123456789ab", "codex_one", "codex", true);
        cache.put("abcdef012345", "shell_two", "", true);
        cache.put("deadbeef0001", "ended_agent", "claude", false);
        cache.end_rebuild();
        assert!(!cache.dirty);

        // 100 lookups resolve in O(1) directly from memory with zero disk walks.
        for _ in 0..100 {
            assert_eq!(cache.lookup_id("codex_one"), Some("0123456789ab"));
            assert_eq!(cache.lookup_id("missing_peer"), None);
            let rec = cache.lookup_by_id("0123456789ab").unwrap();
            assert!(rec.live);
            assert_eq!(rec.agent.to_str().unwrap(), "codex");
            let dead = cache.lookup_by_id("deadbeef0001").unwrap();
            assert!(!dead.live);
        }

        // Mutating record_dir triggers the OS DirWatcher and marks cache dirty.
        fs::write(rec_dir.join("newrec.json"), b"{}").unwrap();
        let mut pfd = libc::pollfd {
            fd: cache.watch_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, 2000) };
        assert!(rc > 0, "expected DirWatcher event on record_dir write");
        assert!(cache.on_watch_ready());
        assert!(cache.dirty);

        let _ = fs::remove_dir_all(&root);
    }
}
