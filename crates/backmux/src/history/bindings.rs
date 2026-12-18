//! A harness can outlive its working directory. Remember the first observed
//! association without copying messages or trusting a later use of that path.
use super::Catalog;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

fn load(path: &Path) -> io::Result<String> {
    let mut value = String::new();
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    file.take(8192).read_to_string(&mut value)?;
    Ok(value)
}

// Publish only complete bindings. Concurrent callers must agree with the
// first writer, including when the directory has since changed projects.
fn bind(path: &Path, value: &str) -> io::Result<bool> {
    let dir = path.parent().unwrap();
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(value.as_bytes())?;
    match file.persist_noclobber(path) {
        Ok(_) => Ok(true),
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => Ok(load(path)? == value),
        Err(e) => Err(e.error),
    }
}

pub(super) fn digest(path: &Path) -> String {
    format!("{:x}", Sha256::digest(path.as_os_str().as_encoded_bytes()))
}

impl Catalog<'_> {
    pub(super) fn matches(&self, dir: &Path) -> bool {
        dir == self.cwd || crate::project::scope(dir).as_deref() == Some(&self.project.scope)
    }

    pub(super) fn matches_record(&self, dir: &Path, rec: &serde_json::Value) -> bool {
        match rec["project_scope"].as_str() {
            Some(s) if !s.is_empty() => s == self.project.scope,
            _ => self.matches(dir),
        }
    }

    fn binding(&self, kind: &str, key: &str, dir: &Path) -> PathBuf {
        let mut hash = Sha256::new();
        hash.update(kind);
        hash.update([0]);
        hash.update(key);
        hash.update([0]);
        hash.update(dir.as_os_str().as_encoded_bytes());
        self.bindings
            .join("sources")
            .join(format!("{:x}", hash.finalize()))
    }

    pub(super) fn candidate(&self, kind: &str, key: &str, dir: &Path) -> bool {
        self.matches(dir)
            || (self.bindings.is_absolute()
                && load(&self.binding(kind, key, dir)).is_ok_and(|s| s == self.project.scope))
    }

    pub(super) fn belongs(&mut self, kind: &str, key: &str, dir: &Path) -> bool {
        if !dir.is_absolute() {
            return false;
        }
        if !self.bindings.is_absolute() {
            return self.matches(dir);
        }
        let path = self.binding(kind, key, dir);
        let scope = &self.project.scope;
        match load(&path) {
            Ok(value) => return value == *scope,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(_) => {
                self.binding_warning();
                return false;
            }
        }
        if !self.matches(dir) {
            return false;
        }
        match bind(&path, scope) {
            Ok(result) => result,
            Err(_) => {
                self.binding_warning();
                false
            }
        }
    }

    fn binding_warning(&mut self) {
        const MSG: &str =
            "Cannot verify a local conversation's project. Some history may be missing.";
        if !self.warnings.iter().any(|m| m == MSG) {
            self.warnings.push(MSG.into());
        }
    }

    // Gemini exposes a directory hash instead of the original path. Only
    // save verified directories with a matching session, inside this scope.
    pub(super) fn remember_gemini(&mut self, dir: &Path) {
        let Some(value) = dir.to_str() else { return };
        if !self.bindings.is_absolute() {
            return;
        }
        let path = self.bindings.join(&self.project.scope).join(digest(dir));
        if !path.exists() && !matches!(bind(&path, value), Ok(true)) {
            self.binding_warning();
        }
    }

    pub(super) fn gemini_dir(&self, hash: &str) -> Option<PathBuf> {
        if hash.len() != 64 || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        if let Some(dir) = self.gemini_roots.get(hash) {
            return Some(dir.clone());
        }
        if !self.bindings.is_absolute() {
            return None;
        }
        let dir = PathBuf::from(load(&self.bindings.join(&self.project.scope).join(hash)).ok()?);
        (dir.is_absolute() && digest(&dir) == hash).then_some(dir)
    }
}
