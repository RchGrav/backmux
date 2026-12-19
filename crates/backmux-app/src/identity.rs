//! Adapter between the console's process snapshots and the ACP registry.
use backmux::acp::{
    harnesses::{compact_harness_label, harness_label},
    identity::{program_name, AgentMatcher},
    registry,
};
use libc::{c_char, c_int};
use std::{
    cell::RefCell,
    ffi::{CStr, OsStr},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
};

// A single chat refresh visits the process tree repeatedly. Keep a parsed index
// until a caller observes a different config or registry file.
#[derive(PartialEq)]
struct FileStamp {
    path: PathBuf,
    revision: Option<(u64, u64, i64, i64, u64)>,
}

fn stamp(path: PathBuf) -> FileStamp {
    let revision = path
        .metadata()
        .ok()
        .filter(|m| m.is_file())
        .map(|m| (m.dev(), m.ino(), m.mtime(), m.mtime_nsec(), m.len()));
    FileStamp { path, revision }
}

struct Snapshot {
    cache: FileStamp,
    local: Option<FileStamp>,
    extra: String,
    matcher: AgentMatcher,
}

thread_local! {
    static SNAPSHOT: RefCell<Option<Snapshot>> = const { RefCell::new(None) };
}

fn write_name(name: &str, out: *mut c_char, n: usize) -> bool {
    if !out.is_null() && n > 0 {
        let len = name.floor_char_boundary(n - 1);
        unsafe {
            std::ptr::copy_nonoverlapping(name.as_ptr(), out.cast(), len);
            *out.add(len) = 0;
        }
    }
    true
}

/// # Safety
/// Borrow the NUL-terminated ID for this call. The caller provides a distinct,
/// writable output buffer of `n` bytes and retains ownership of both buffers.
#[no_mangle]
pub unsafe extern "C" fn bm_agent_display_name(
    id: *const c_char,
    mode: c_int,
    out: *mut c_char,
    n: usize,
) {
    let id = CStr::from_ptr(id).to_str().unwrap_or("");
    let label = if mode == 0 { harness_label(id) } else { compact_harness_label(id) };
    match (mode, label) {
        (_, "ACP") => write_name("Agent", out, n),
        (1, s) if !s.is_empty() => write_name(&format!("Agent via {s}"), out, n),
        (_, s) => write_name(s, out, n),
    };
}

/// # Safety
/// All input strings must be NUL terminated. The caller owns the argument array
/// for this call and provides an optional writable buffer of `n` bytes.
#[no_mangle]
pub unsafe extern "C" fn bm_agent_match(
    home: *const c_char,
    extra: *const c_char,
    argv: *const *const c_char,
    argc: c_int,
    mode: c_int,
    out: *mut c_char,
    n: usize,
) -> bool {
    if argv.is_null() || argc <= 0 || extra.is_null() {
        return false;
    }
    let args = std::slice::from_raw_parts(argv, argc as usize);
    let mut words = Vec::with_capacity(args.len());
    for &p in args {
        if p.is_null() {
            return false;
        }
        words.push(CStr::from_ptr(p).to_str().unwrap_or(""));
    }
    if mode == 2 {
        return program_name(&words)
            .is_some_and(|word| word.len() < n && write_name(&word, out, n));
    }

    let extra = CStr::from_ptr(extra).to_str().unwrap_or("");
    let home = if home.is_null() {
        Path::new("")
    } else {
        Path::new(OsStr::from_bytes(CStr::from_ptr(home).to_bytes()))
    };
    let cache = stamp(registry::cache_path(home));
    let local = std::env::var_os(registry::ENV_REGISTRY_FILE)
        .filter(|s| !s.is_empty())
        .map(|s| stamp(s.into()));
    SNAPSHOT.with_borrow_mut(|slot| {
        if !slot
            .as_ref()
            .is_some_and(|s| s.cache == cache && s.local == local && s.extra == extra)
        {
            let path = local
                .as_ref()
                .filter(|f| f.revision.is_some())
                .map(|f| f.path.as_path());
            let registry = registry::load_registry_cached_only_with(home, path);
            *slot = Some(Snapshot {
                cache,
                local,
                extra: extra.to_string(),
                matcher: AgentMatcher::new(&registry, extra),
            });
        }
        slot.as_ref()
            .and_then(|s| s.matcher.label(&words, mode == 0))
            .is_some_and(|name| write_name(name, out, n))
    })
}
