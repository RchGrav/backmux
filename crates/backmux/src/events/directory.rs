//! File changes for application clients on Linux and macOS.
#[cfg(target_os = "linux")]
mod imp {
    use std::collections::{BTreeMap, BTreeSet};
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;

    pub struct DirWatcher {
        fd: i32,
        watches: BTreeMap<PathBuf, i32>,
    }

    impl DirWatcher {
        pub fn new() -> Self {
            let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
            Self {
                fd,
                watches: BTreeMap::new(),
            }
        }

        pub fn fd(&self) -> i32 {
            self.fd
        }

        pub fn sync_dirs(&mut self, wanted: &BTreeSet<PathBuf>) -> Vec<PathBuf> {
            self.register(wanted, libc::IN_CLOSE_WRITE)
        }

        pub fn sync_files(&mut self, _wanted: &[&std::path::Path]) {}

        // SQLite readers can open a writable descriptor. Closing that
        // descriptor must not wake another reader of the same database.
        pub(super) fn register(&mut self, wanted: &BTreeSet<PathBuf>, extra: u32) -> Vec<PathBuf> {
            if self.fd < 0 {
                return Vec::new();
            }
            let stale: Vec<PathBuf> = self
                .watches
                .keys()
                .filter(|p| !wanted.contains(*p))
                .cloned()
                .collect();
            for dir in stale {
                if let Some(wd) = self.watches.remove(&dir) {
                    unsafe {
                        let _ = libc::inotify_rm_watch(self.fd, wd);
                    }
                }
            }
            let mask = extra
                | libc::IN_MOVED_TO
                | libc::IN_MOVED_FROM
                | libc::IN_CREATE
                | libc::IN_DELETE
                | libc::IN_MODIFY
                | libc::IN_ATTRIB;
            let mut added = Vec::new();
            for dir in wanted {
                if self.watches.contains_key(dir) || !dir.is_dir() {
                    continue;
                }
                let Ok(cpath) = CString::new(dir.as_os_str().as_bytes()) else {
                    continue;
                };
                let wd = unsafe { libc::inotify_add_watch(self.fd, cpath.as_ptr(), mask) };
                if wd >= 0 {
                    self.watches.insert(dir.clone(), wd);
                    added.push(dir.clone());
                }
            }
            added
        }

        /// Watch individual files on macOS so in-place writes trigger kqueue
        /// (directory EVFILT_VNODE alone misses writes to existing child files).
        pub fn sync_files(&mut self, wanted: &[&std::path::Path]) {
            if self.kq < 0 {
                return;
            }
            let keep: BTreeSet<PathBuf> = wanted.iter().map(|p| p.to_path_buf()).collect();
            let stale: Vec<PathBuf> = self
                .files
                .keys()
                .filter(|p| !keep.contains(*p))
                .cloned()
                .collect();
            for p in stale {
                if let Some(vfd) = self.files.remove(&p) {
                    unsafe {
                        let _ = libc::close(vfd);
                    }
                }
            }
            for path in keep {
                let Ok(cpath) = CString::new(path.as_os_str().as_bytes()) else {
                    continue;
                };
                if let Some(&vfd) = self.files.get(&path) {
                    // Re-arm if the file was atomically replaced (different inode).
                    let mut st_path: libc::stat = unsafe { std::mem::zeroed() };
                    let mut st_fd: libc::stat = unsafe { std::mem::zeroed() };
                    let same = unsafe {
                        libc::stat(cpath.as_ptr(), &mut st_path) == 0
                            && libc::fstat(vfd, &mut st_fd) == 0
                            && st_path.st_dev == st_fd.st_dev
                            && st_path.st_ino == st_fd.st_ino
                    };
                    if same {
                        continue;
                    }
                    unsafe {
                        let _ = libc::close(vfd);
                    }
                    self.files.remove(&path);
                }
                let vfd = unsafe { libc::open(cpath.as_ptr(), O_EVTONLY | libc::O_CLOEXEC) };
                if vfd < 0 {
                    continue;
                }
                let kev = libc::kevent {
                    ident: vfd as usize,
                    filter: libc::EVFILT_VNODE,
                    flags: libc::EV_ADD | libc::EV_CLEAR,
                    fflags: libc::NOTE_WRITE
                        | libc::NOTE_EXTEND
                        | libc::NOTE_DELETE
                        | libc::NOTE_RENAME
                        | libc::NOTE_ATTRIB,
                    data: 0,
                    udata: std::ptr::null_mut(),
                };
                let zero = libc::timespec {
                    tv_sec: 0,
                    tv_nsec: 0,
                };
                if unsafe { libc::kevent(self.kq, &kev, 1, std::ptr::null_mut(), 0, &zero) } == 0 {
                    self.files.insert(path, vfd);
                } else {
                    unsafe {
                        let _ = libc::close(vfd);
                    }
                }
            }
        }

        pub fn drain(&mut self) -> bool {
            if self.fd < 0 {
                return false;
            }
            let mut fired = false;
            let mut buf = [0u8; 4096];
            loop {
                let n = unsafe { libc::read(self.fd, buf.as_mut_ptr().cast(), buf.len()) };
                if n > 0 {
                    fired = true;
                } else {
                    break;
                }
            }
            fired
        }
    }

    impl Default for DirWatcher {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Drop for DirWatcher {
        fn drop(&mut self) {
            if self.fd >= 0 {
                unsafe {
                    let _ = libc::close(self.fd);
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::collections::{BTreeMap, BTreeSet};
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;

    const O_EVTONLY: libc::c_int = 0x8000;

    pub struct DirWatcher {
        kq: i32,
        vnodes: BTreeMap<PathBuf, i32>,
        files: BTreeMap<PathBuf, i32>,
    }

    impl DirWatcher {
        pub fn new() -> Self {
            let kq = unsafe { libc::kqueue() };
            if kq >= 0 {
                unsafe {
                    let _ = libc::fcntl(kq, libc::F_SETFD, libc::FD_CLOEXEC);
                }
            }
            Self {
                kq,
                vnodes: BTreeMap::new(),
                files: BTreeMap::new(),
            }
        }

        pub fn fd(&self) -> i32 {
            self.kq
        }

        pub fn sync_dirs(&mut self, wanted: &BTreeSet<PathBuf>) -> Vec<PathBuf> {
            if self.kq < 0 {
                return Vec::new();
            }
            let stale: Vec<PathBuf> = self
                .vnodes
                .keys()
                .filter(|p| !wanted.contains(*p))
                .cloned()
                .collect();
            for dir in stale {
                if let Some(vfd) = self.vnodes.remove(&dir) {
                    unsafe {
                        let _ = libc::close(vfd);
                    }
                }
            }
            let mut added = Vec::new();
            for dir in wanted {
                if self.vnodes.contains_key(dir) || !dir.is_dir() {
                    continue;
                }
                let Ok(cpath) = CString::new(dir.as_os_str().as_bytes()) else {
                    continue;
                };
                let vfd = unsafe { libc::open(cpath.as_ptr(), O_EVTONLY | libc::O_CLOEXEC) };
                if vfd < 0 {
                    continue;
                }
                let kev = libc::kevent {
                    ident: vfd as usize,
                    filter: libc::EVFILT_VNODE,
                    flags: libc::EV_ADD | libc::EV_CLEAR,
                    fflags: libc::NOTE_WRITE
                        | libc::NOTE_EXTEND
                        | libc::NOTE_DELETE
                        | libc::NOTE_RENAME
                        | libc::NOTE_ATTRIB,
                    data: 0,
                    udata: std::ptr::null_mut(),
                };
                let zero = libc::timespec {
                    tv_sec: 0,
                    tv_nsec: 0,
                };
                let rc = unsafe { libc::kevent(self.kq, &kev, 1, std::ptr::null_mut(), 0, &zero) };
                if rc == 0 {
                    self.vnodes.insert(dir.clone(), vfd);
                    added.push(dir.clone());
                } else {
                    unsafe {
                        let _ = libc::close(vfd);
                    }
                }
            }
            added
        }

        /// Watch individual files on macOS so in-place writes trigger kqueue
        /// (directory EVFILT_VNODE alone misses writes to existing child files).
        pub fn sync_files(&mut self, wanted: &[&std::path::Path]) {
            if self.kq < 0 {
                return;
            }
            let keep: BTreeSet<PathBuf> = wanted.iter().map(|p| p.to_path_buf()).collect();
            let stale: Vec<PathBuf> = self
                .files
                .keys()
                .filter(|p| !keep.contains(*p))
                .cloned()
                .collect();
            for p in stale {
                if let Some(vfd) = self.files.remove(&p) {
                    unsafe {
                        let _ = libc::close(vfd);
                    }
                }
            }
            for path in keep {
                let Ok(cpath) = CString::new(path.as_os_str().as_bytes()) else {
                    continue;
                };
                if let Some(&vfd) = self.files.get(&path) {
                    // Re-arm if the file was atomically replaced (different inode).
                    let mut st_path: libc::stat = unsafe { std::mem::zeroed() };
                    let mut st_fd: libc::stat = unsafe { std::mem::zeroed() };
                    let same = unsafe {
                        libc::stat(cpath.as_ptr(), &mut st_path) == 0
                            && libc::fstat(vfd, &mut st_fd) == 0
                            && st_path.st_dev == st_fd.st_dev
                            && st_path.st_ino == st_fd.st_ino
                    };
                    if same {
                        continue;
                    }
                    unsafe {
                        let _ = libc::close(vfd);
                    }
                    self.files.remove(&path);
                }
                let vfd = unsafe { libc::open(cpath.as_ptr(), O_EVTONLY | libc::O_CLOEXEC) };
                if vfd < 0 {
                    continue;
                }
                let kev = libc::kevent {
                    ident: vfd as usize,
                    filter: libc::EVFILT_VNODE,
                    flags: libc::EV_ADD | libc::EV_CLEAR,
                    fflags: libc::NOTE_WRITE
                        | libc::NOTE_EXTEND
                        | libc::NOTE_DELETE
                        | libc::NOTE_RENAME
                        | libc::NOTE_ATTRIB,
                    data: 0,
                    udata: std::ptr::null_mut(),
                };
                let zero = libc::timespec {
                    tv_sec: 0,
                    tv_nsec: 0,
                };
                if unsafe { libc::kevent(self.kq, &kev, 1, std::ptr::null_mut(), 0, &zero) } == 0 {
                    self.files.insert(path, vfd);
                } else {
                    unsafe {
                        let _ = libc::close(vfd);
                    }
                }
            }
        }

        pub fn drain(&mut self) -> bool {
            if self.kq < 0 {
                return false;
            }
            let mut fired = false;
            let mut events: [libc::kevent; 16] = unsafe { std::mem::zeroed() };
            let zero = libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            loop {
                let n = unsafe {
                    libc::kevent(
                        self.kq,
                        std::ptr::null(),
                        0,
                        events.as_mut_ptr(),
                        events.len() as i32,
                        &zero,
                    )
                };
                if n > 0 {
                    fired = true;
                } else {
                    break;
                }
            }
            fired
        }
    }

    impl Default for DirWatcher {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Drop for DirWatcher {
        fn drop(&mut self) {
            for (_, vfd) in std::mem::take(&mut self.vnodes) {
                unsafe {
                    let _ = libc::close(vfd);
                }
            }
            for (_, vfd) in std::mem::take(&mut self.files) {
                unsafe {
                    let _ = libc::close(vfd);
                }
            }
            if self.kq >= 0 {
                unsafe {
                    let _ = libc::close(self.kq);
                }
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod imp {
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    pub struct DirWatcher;
    impl DirWatcher {
        pub fn new() -> Self {
            Self
        }
        pub fn fd(&self) -> i32 {
            -1
        }
        pub fn sync_dirs(&mut self, _: &BTreeSet<PathBuf>) -> Vec<PathBuf> {
            Vec::new()
        }
        pub fn sync_files(&mut self, _: &[&std::path::Path]) {}
        pub fn drain(&mut self) -> bool {
            false
        }
    }
}

pub use imp::DirWatcher;

impl DirWatcher {
    pub fn database(path: &std::path::Path) -> std::io::Result<Self> {
        Self::database_dirs(&[path])
    }

    pub fn database_dirs(paths: &[&std::path::Path]) -> std::io::Result<Self> {
        let mut watcher = Self::new();
        let dirs = paths.iter().map(|p| p.to_path_buf()).collect();
        #[cfg(target_os = "linux")]
        let added = watcher.register(&dirs, 0);
        #[cfg(not(target_os = "linux"))]
        let added = watcher.sync_dirs(&dirs);
        if added.len() != dirs.len() {
            return Err(std::io::Error::other(
                "Cannot watch the database directory.",
            ));
        }
        Ok(watcher)
    }
}
