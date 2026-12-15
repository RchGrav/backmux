//! A broker owns one private project view until the user applies or discards it.
//! The Linux mount belongs to the sandbox or an isolated review process.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Error, ErrorKind};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};

mod tree;
use tree::{scan, Entry};

#[derive(Serialize, Deserialize)]
struct Baseline {
    source: PathBuf,
    device: u64,
    inode: u64,
    entries: BTreeMap<PathBuf, Entry>,
}

pub struct Stage {
    _lock: StageLock,
    dir: PathBuf,
    base: Baseline,
}

fn private(dir: &Path) -> io::Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            let m = dir.symlink_metadata()?;
            if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 {
                return Err(Error::other(format!(
                    "Expected a private directory at {}",
                    dir.display()
                )));
            }
            Ok(())
        }
        result => result,
    }
}

/// Release the lease even if an unrelated child inherited the descriptor
/// between fork and exec. The acquiring process owns the lock.
pub struct StageLock(File, libc::pid_t);

impl Drop for StageLock {
    fn drop(&mut self) {
        unsafe {
            if self.1 == libc::getpid() {
                libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
            }
        }
    }
}

fn lock(store: &Path, id: &str, create: bool) -> io::Result<(PathBuf, StageLock)> {
    if id.len() != 12 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::other("Use the 12-digit broker process ID."));
    }
    let history = store.canonicalize()?.join("history");
    let folder = history.join(id);
    for path in [&history, &folder] {
        if !create && !path.try_exists()? {
            return Err(Error::other("No staged project for this broker."));
        }
        private(path)?;
    }
    let file = File::open(&folder)?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(Error::other("Stop the broker before reviewing its stage."));
    }
    Ok((folder, StageLock(file, unsafe { libc::getpid() })))
}

pub struct StageLease {
    _broker: StageLock,
    _project: StageLock,
}

fn project_lock(path: &Path, mode: i32) -> io::Result<StageLock> {
    let file = File::open(path)?;
    if unsafe { libc::flock(file.as_raw_fd(), mode | libc::LOCK_NB) } != 0 {
        return Err(Error::other("Another stage is using this project."));
    }
    Ok(StageLock(file, unsafe { libc::getpid() }))
}

fn key(source: &Path) -> String {
    format!(
        "{:x}",
        Sha256::digest(source.as_os_str().as_encoded_bytes())
    )
}

impl Stage {
    pub fn validate_source(store: &Path, source: &Path) -> io::Result<PathBuf> {
        let source = source.canonicalize()?;
        let store = store.canonicalize()?;
        if source.starts_with(&store) || store.starts_with(&source) || !source.is_dir() {
            return Err(Error::other(
                "Choose a project directory separate from the Backmux store.",
            ));
        }
        let root = source.ancestors().find(|p| p.join(".git").exists());
        if root.is_some_and(|p| p != source)
            || source
                .join(".git")
                .symlink_metadata()
                .is_ok_and(|m| !m.is_dir())
        {
            return Err(Error::other(
                "Stage a project root. Linked worktrees require a shared launch.",
            ));
        }
        #[cfg(target_os = "macos")]
        if store.metadata()?.dev() != source.metadata()?.dev() {
            return Err(Error::other(
                "The project and store must share a clone-capable volume.",
            ));
        }
        Ok(source)
    }

    pub fn prepare(store: &Path, id: &str, source: &Path) -> io::Result<(PathBuf, StageLease)> {
        let source = Self::validate_source(store, source)?;
        let project = project_lock(&source, libc::LOCK_SH)?;
        let (folder, lock) = lock(store, id, true)?;
        if fs::read_dir(&folder)?.next().is_some() {
            let existing = Self::load(folder, lock)?;
            if source != existing.base.source {
                return Err(Error::other(
                    "This broker already has a different staged project.",
                ));
            }
            existing.check_source()?;
            return Ok((
                existing.dir,
                StageLease {
                    _broker: existing._lock,
                    _project: project,
                },
            ));
        }
        let dir = folder.join(key(&source));
        let tmp = tempfile::Builder::new()
            .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .tempdir_in(&folder)?;
        let meta = source.metadata()?;
        let base = Baseline {
            device: meta.dev(),
            inode: meta.ino(),
            entries: scan(&source)?,
            source,
        };
        use std::io::Write;
        let mut manifest = io::BufWriter::new(File::create(tmp.path().join("base.json"))?);
        serde_json::to_writer(&mut manifest, &base)?;
        manifest.flush()?;
        manifest.get_ref().sync_all()?;
        #[cfg(target_os = "linux")]
        for name in ["upper", "work", "view"] {
            private(&tmp.path().join(name))?;
        }
        #[cfg(target_os = "macos")]
        tree::clone_tree(&base.source, &tmp.path().join("view"))?;
        fs::rename(tmp.path(), &dir)?;
        Ok((
            dir,
            StageLease {
                _broker: lock,
                _project: project,
            },
        ))
    }

    pub fn open(store: &Path, id: &str) -> io::Result<Self> {
        let (folder, file) = lock(store, id, false)?;
        Self::load(folder, file)
    }

    fn load(folder: PathBuf, lock: StageLock) -> io::Result<Self> {
        let mut dirs = fs::read_dir(folder)?;
        let dir = dirs
            .next()
            .transpose()?
            .ok_or_else(|| Error::other("No staged project for this broker."))?;
        if !dir.file_type()?.is_dir() || dirs.next().is_some() {
            return Err(Error::other("Incomplete stage directory."));
        }
        let dir = dir.path();
        let base: Baseline =
            serde_json::from_reader(io::BufReader::new(File::open(dir.join("base.json"))?))?;
        if !base.source.is_absolute() || dir.file_name() != Some(key(&base.source).as_ref()) {
            return Err(Error::other("Stage identity mismatch."));
        }
        Ok(Self {
            _lock: lock,
            dir,
            base,
        })
    }

    pub fn directory(&self) -> &Path {
        &self.dir
    }
    pub fn source(&self) -> &Path {
        &self.base.source
    }
    pub fn lock_source(&self, apply: bool) -> io::Result<StageLock> {
        let project = project_lock(
            self.source(),
            if apply { libc::LOCK_EX } else { libc::LOCK_SH },
        )?;
        self.check_source()?;
        Ok(project)
    }

    pub fn check_source(&self) -> io::Result<()> {
        let path = self.source();
        let m = path.symlink_metadata()?;
        if !m.is_dir()
            || m.dev() != self.base.device
            || m.ino() != self.base.inode
            || path.canonicalize()? != path
            || scan(path)? != self.base.entries
        {
            return Err(Error::other(
                "The project changed. Restore it before review.",
            ));
        }
        Ok(())
    }

    pub fn discard(self) -> io::Result<()> {
        // OverlayFS leaves work/work at mode 000. Private directories can
        // also be read-only after a build. Never chmod links or regular files.
        let mut pending = vec![self.dir.clone()];
        while let Some(path) = pending.pop() {
            let m = path.symlink_metadata()?;
            if !m.is_dir() {
                return Err(Error::other("Invalid stage directory."));
            }
            if m.mode() & 0o700 != 0o700 {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
            }
            for child in fs::read_dir(path)? {
                let child = child?;
                if child.file_type()?.is_dir() {
                    pending.push(child.path());
                }
            }
        }
        fs::remove_dir_all(&self.dir)
    }
}

mod review;
pub use review::{Change, Inspection, Prepared, Review};

#[cfg(test)]
mod tests;
