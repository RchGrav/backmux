//! Filesystem storage for named permission and sandbox policies
//! (`~/.config/backmux/policies/<name>.txt`), enforcing `0700` dir, `0600`
//! files, `O_NOFOLLOW` symlink rejection, and `create_new(true)` for first-run
//! default creation.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use super::policy::{
    parse_policy_text, validate_policy_name, PolicySpec, DEFAULT_POLICY_TEXT,
};

/// Maximum policy file size accepted when loading from disk.
const MAX_POLICY_BYTES: u64 = 256 * 1024;

/// Returns `<home>/.config/backmux/policies`.
pub fn policies_dir(home: &Path) -> PathBuf {
    home.join(".config").join("backmux").join("policies")
}

/// Returns `<home>/.config/backmux/policies/<name>.txt` after validating `name`.
pub fn policy_file_path(home: &Path, name: &str) -> Result<PathBuf, String> {
    if !validate_policy_name(name) {
        return Err(format!(
            "invalid policy name '{name}' (use lowercase letters, digits, '_' or '-', 1-64 chars)"
        ));
    }
    Ok(policies_dir(home).join(format!("{name}.txt")))
}

fn open_nofollow_regular(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "policy path is not a regular file",
        ));
    }
    if meta.permissions().mode() & 0o022 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "policy file must not be group- or world-writable (use chmod 0600)",
        ));
    }
    Ok(file)
}

/// Loads policy `name` from `<home>/.config/backmux/policies/<name>.txt`.
/// Missing `default` returns the compiled-in default policy; any other missing
/// policy returns an error. Rejects symlinks (`O_NOFOLLOW`) and group- or
/// world-writable policy directories or files.
pub fn load_policy(home: &Path, name: &str) -> Result<PolicySpec, String> {
    let path = policy_file_path(home, name)?;
    let dir = policies_dir(home);
    if let Ok(meta) = fs::symlink_metadata(&dir) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "policies directory '{}' cannot be a symlink",
                dir.display()
            ));
        }
        if meta.permissions().mode() & 0o022 != 0 {
            return Err(format!(
                "policies directory '{}' must not be group- or world-writable (use chmod 0700)",
                dir.display()
            ));
        }
    }
    let file = match open_nofollow_regular(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if let Some(spec) = super::policy_builtin::builtin_policy(name) {
                return Ok(spec);
            }
            return Err(format!("policy '{name}' not found ({})", path.display()));
        }
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
            return Err(format!("policy '{}' cannot be a symlink", path.display()));
        }
        Err(e) => {
            return Err(format!("cannot read policy '{}': {e}", path.display()));
        }
    };
    let mut text = String::new();
    let n = file
        .take(MAX_POLICY_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|e| format!("cannot read policy '{}': {e}", path.display()))?;
    if n as u64 > MAX_POLICY_BYTES {
        return Err(format!(
            "policy '{name}' exceeds maximum size of {MAX_POLICY_BYTES} bytes"
        ));
    }
    parse_policy_text(name, &text).map_err(|e| format!("policy '{name}': {e}"))
}

fn ensure_dir_0700(dir: &Path) -> Result<(), String> {
    if let Ok(meta) = fs::symlink_metadata(dir) {
        if meta.file_type().is_symlink() {
            return Err(format!("directory '{}' cannot be a symlink", dir.display()));
        }
    } else {
        let mut b = fs::DirBuilder::new();
        b.mode(0o700);
        b.create(dir)
            .or_else(|e| {
                if e.kind() == io::ErrorKind::AlreadyExists {
                    Ok(())
                } else {
                    Err(e)
                }
            })
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    Ok(())
}

/// Creates `<home>/.config/backmux/policies/` (`0700`) and writes `default.txt`
/// (`0600`) with `create_new(true)`. Never overwrites an existing file.
/// Returns `Ok(true)` if created, `Ok(false)` if it already existed.
pub fn ensure_default_policy(home: &Path) -> Result<bool, String> {
    let config_dir = home.join(".config").join("backmux");
    if let Some(parent) = config_dir.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    ensure_dir_0700(&config_dir)?;
    let dir = policies_dir(home);
    ensure_dir_0700(&dir)?;
    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));

    let path = dir.join("default.txt");
    let mut file = match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
        Err(e) => return Err(format!("cannot create {}: {e}", path.display())),
    };
    file.write_all(DEFAULT_POLICY_TEXT.as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(true)
}

/// Lists valid policy names in `<home>/.config/backmux/policies/*.txt`, sorted,
/// always including `"default"`.
pub fn list_policy_names(home: &Path) -> Vec<String> {
    let mut names = BTreeSet::new();
    names.extend(super::policy_builtin::BUILTIN_POLICY_NAMES.iter().map(|n| n.to_string()));
    let dir = policies_dir(home);
    if let Ok(meta) = fs::symlink_metadata(&dir) {
        if meta.file_type().is_symlink() {
            return names.into_iter().collect();
        }
    }
    if let Ok(rd) = fs::read_dir(&dir) {
        for entry in rd.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() || !ft.is_file() {
                continue;
            }
            let fname = entry.file_name();
            let Some(s) = fname.to_str() else { continue };
            if let Some(stem) = s.strip_suffix(".txt") {
                if validate_policy_name(stem) {
                    names.insert(stem.to_string());
                }
            }
        }
    }
    names.into_iter().collect()
}
