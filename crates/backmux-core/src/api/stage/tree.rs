use super::*;
use std::os::unix::ffi::OsStrExt;

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct Entry {
    pub kind: String,
    pub mode: u32,
    pub sha256: Option<String>,
}

pub(super) fn fingerprint(path: &Path) -> io::Result<Entry> {
    let m = path.symlink_metadata()?;
    let (kind, sha256) = if m.is_dir() {
        ("directory", None)
    } else if m.is_symlink() {
        (
            "link",
            Some(format!(
                "{:x}",
                Sha256::digest(fs::read_link(path)?.as_os_str().as_bytes())
            )),
        )
    } else if m.is_file() {
        let mut digest = Sha256::new();
        let mut f = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        io::copy(&mut f, &mut digest)?;
        ("file", Some(format!("{:x}", digest.finalize())))
    } else {
        return Err(Error::other(format!(
            "Unsupported file type at {}",
            path.display()
        )));
    };
    Ok(Entry {
        kind: kind.into(),
        mode: m.mode() & 0o7777,
        sha256,
    })
}

pub(super) fn scan(root: &Path) -> io::Result<BTreeMap<PathBuf, Entry>> {
    let mut result = BTreeMap::new();
    let mut pending = vec![PathBuf::new()];
    while let Some(dir) = pending.pop() {
        for child in fs::read_dir(root.join(&dir))? {
            let child = child?;
            let rel = dir.join(child.file_name());
            if child.file_name() == ".git" {
                continue;
            }
            if rel.to_str().is_none() {
                return Err(Error::other("Staging requires UTF-8 file names."));
            }
            let entry = fingerprint(&child.path())?;
            if entry.kind == "directory" {
                pending.push(rel.clone());
            }
            result.insert(rel, entry);
        }
    }
    Ok(result)
}

#[cfg(target_os = "macos")]
pub(super) fn clone_tree(source: &Path, dest: &Path) -> io::Result<()> {
    use std::ffi::CString;
    const CLONE_NOFOLLOW: u32 = 1;
    fs::create_dir(dest)?;
    for item in fs::read_dir(source)? {
        let item = item?;
        let target = dest.join(item.file_name());
        let kind = item.file_type()?;
        if kind.is_dir() {
            clone_tree(&item.path(), &target)?;
            fs::set_permissions(target, item.metadata()?.permissions())?;
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(item.path())?, target)?;
        } else if kind.is_file() {
            let from = CString::new(item.path().as_os_str().as_bytes())?;
            let to = CString::new(target.as_os_str().as_bytes())?;
            if unsafe { libc::clonefile(from.as_ptr(), to.as_ptr(), CLONE_NOFOLLOW) } != 0 {
                return Err(Error::other(format!(
                    "Cannot clone {}. Use a clone-capable volume shared with the store. {}",
                    item.path().display(),
                    Error::last_os_error()
                )));
            }
        } else {
            return Err(Error::other("Cannot clone a special file."));
        }
    }
    Ok(())
}
