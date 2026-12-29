//! The manifest identifies the portable project. History membership depends
//! on the local checkout so copying a manifest cannot import private history.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const MANIFEST: &str = ".backmux/project.toml";

#[derive(Debug)]
pub(crate) struct Project {
    pub root: PathBuf,
    pub scope: String,
    kind: &'static str,
    common: Option<PathBuf>,
}

#[derive(Serialize)]
pub(crate) struct Description {
    pub(crate) id: String,
    pub(crate) name: Option<String>,
    pub(crate) root: PathBuf,
    pub(crate) scope: String,
    pub(crate) kind: &'static str,
    pub(crate) manifest: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Manifest {
    id: String,
    name: Option<String>,
}

fn read(path: &Path) -> Option<String> {
    let f = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    if !f.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    f.take(65537).read_to_string(&mut text).ok()?;
    (text.len() <= 65536).then_some(text)
}

fn directory(p: &Path) -> bool {
    p.symlink_metadata().is_ok_and(|m| m.is_dir())
}

fn git_common(root: &Path) -> Option<PathBuf> {
    let dot = root.join(".git");
    if directory(&dot) {
        return Some(dot);
    }
    // Accept a linked checkout only if the common directory also points
    // back to this exact worktree. A .git file alone is easy to copy.
    let pointer = read(&dot)?;
    let admin = root
        .join(pointer.trim_end().strip_prefix("gitdir: ")?)
        .canonicalize()
        .ok()?;
    let common = admin
        .join(read(&admin.join("commondir"))?.trim_end())
        .canonicalize()
        .ok()?;
    if admin.parent()? != common.join("worktrees") || !directory(&common) {
        return None;
    }
    let backlink = admin
        .join(read(&admin.join("gitdir"))?.trim_end())
        .canonicalize()
        .ok()?;
    (backlink == dot).then_some(common)
}

fn manifest(root: &Path) -> Option<PathBuf> {
    let file = root.join(MANIFEST);
    (directory(&root.join(".backmux")) && file.symlink_metadata().is_ok()).then_some(file)
}

impl Project {
    // Branch names appear in both shell examples and the checkout hook.
    // Accept simple branch paths only and never interpret them as shell input.
    pub(crate) fn integration_branch(root: &Path) -> Result<Option<String>, &'static str> {
        let Some(path) = manifest(root) else {
            return Ok(None);
        };
        #[derive(Deserialize)]
        struct Settings {
            integration_branch: Option<String>,
        }
        let invalid = "Check integration_branch in .backmux/project.toml.";
        let text = read(&path).ok_or(invalid)?;
        let cfg: Settings = toml::from_str(&text).map_err(|_| invalid)?;
        if let Some(name) = &cfg.integration_branch {
            if name.starts_with('-') || name.ends_with('.') || name.contains("..")
                || name.split('/').any(|s| s.is_empty() || s.starts_with('.') || s.ends_with(".lock"))
                || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
            {
                return Err(invalid);
            }
        }
        Ok(cfg.integration_branch)
    }

    pub fn resolve(cwd: &Path) -> Option<Self> {
        let cwd = cwd.canonicalize().ok()?;
        if !cwd.is_dir() {
            return None;
        }
        for dir in cwd.ancestors() {
            if dir.join(".git").symlink_metadata().is_ok() {
                return Self::new(dir, "git", git_common(dir));
            }
            if manifest(dir).is_some() {
                return Self::new(dir, "directory", None);
            }
        }
        Self::new(&cwd, "directory", None)
    }

    fn new(root: &Path, kind: &'static str, common: Option<PathBuf>) -> Option<Self> {
        let anchor = common.as_deref().unwrap_or(root);
        let metadata = anchor.metadata().ok()?;
        let mut digest = Sha256::new();
        digest.update(kind);
        digest.update(metadata.ino().to_le_bytes());
        // A deleted directory can be recreated with the same path and inode.
        if let Some(created) = metadata
            .created()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        {
            digest.update(created.as_nanos().to_le_bytes());
        }
        digest.update(anchor.as_os_str().as_encoded_bytes());
        Some(Self {
            root: root.to_owned(),
            scope: format!("{:x}", digest.finalize()),
            kind,
            common,
        })
    }

    /// Return the portable project ID from `.backmux/project.toml`, falling back to local scope.
    #[cfg(feature = "ai")]
    pub fn portable_id(&self) -> String {
        self.describe()
            .map(|d| d.id)
            .unwrap_or_else(|_| self.scope.clone())
    }

    /// Return a human-friendly project label from `.backmux/project.toml` or folder basename.
    pub(crate) fn display_name(&self) -> String {
        if let Ok(desc) = self.describe() {
            if let Some(name) = desc.name.filter(|s| !s.trim().is_empty()) {
                return name;
            }
        }
        self.root
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("project")
            .to_string()
    }

    pub fn describe(&self) -> Result<Description, &'static str> {
        // A linked branch can predate the committed definition. Keep the
        // primary checkout's ID available until that branch incorporates it.
        let file = manifest(&self.root).or_else(|| {
            let common = self.common.as_ref()?;
            if !common.ends_with(".git") {
                return None;
            }
            manifest(common.parent()?)
        });
        let (id, name) = if let Some(path) = &file {
            let invalid = "Expected a project id and optional name in .backmux/project.toml.";
            let text = read(path)
                .ok_or("Cannot read .backmux/project.toml as a regular file of at most 64 KiB.")?;
            let value: Manifest = toml::from_str(&text).map_err(|_| invalid)?;
            if value.id.is_empty()
                || value.id.len() > 128
                || !value
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                || value.name.as_ref().is_some_and(|s| {
                    s.trim().is_empty() || s.len() > 160 || s.chars().any(char::is_control)
                })
            {
                return Err(invalid);
            }
            (value.id, value.name)
        } else {
            (self.scope.clone(), None)
        };
        Ok(Description {
            id,
            name,
            root: self.root.clone(),
            scope: self.scope.clone(),
            kind: self.kind,
            manifest: file,
        })
    }

    // Gemini stores hashes of working directories. Only consider candidate
    // roots after checking the same membership rule used for explicit paths.
    pub fn roots(&self) -> Vec<PathBuf> {
        let mut roots = vec![self.root.clone()];
        let Some(common) = &self.common else {
            return roots;
        };
        let mut add = |root: &Path| {
            if !roots.iter().any(|p| p == root)
                && Self::resolve(root).is_some_and(|p| p.scope == self.scope)
            {
                roots.push(root.to_owned());
            }
        };
        if common.ends_with(".git") {
            if let Some(root) = common.parent() {
                add(root);
            }
        }
        if let Ok(entries) = common.join("worktrees").read_dir() {
            for entry in entries.flatten() {
                if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                    continue;
                }
                let Some(path) = read(&entry.path().join("gitdir")) else {
                    continue;
                };
                if let Ok(dot) = entry.path().join(path.trim_end()).canonicalize() {
                    if let Some(root) = dot.parent() {
                        add(root);
                    }
                }
            }
        }
        roots
    }
}

/// Return the local history scope for the process record at launch.
pub fn scope(cwd: &Path) -> Option<String> {
    if !cwd.is_absolute() {
        return None;
    }
    Project::resolve(cwd).map(|p| p.scope)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    #[test]
    fn shared_definition_does_not_authorize_history() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        for path in [&a, &b] {
            fs::create_dir_all(path.join(".backmux")).unwrap();
            fs::create_dir(path.join("src")).unwrap();
            fs::write(path.join(MANIFEST), r#"id = "project_one""#).unwrap();
        }
        let p = Project::resolve(&a.join("src")).unwrap();
        let other = Project::resolve(&b).unwrap();
        assert_eq!(p.describe().unwrap().id, other.describe().unwrap().id);
        assert_ne!(p.scope, other.scope);
        assert_eq!(scope(&a).unwrap(), p.scope);
        fs::create_dir(a.join("src/.git")).unwrap();
        assert_ne!(scope(&a.join("src")).unwrap(), p.scope);
        fs::write(a.join(MANIFEST), "id = '../other'").unwrap();
        assert!(p.describe().is_err());
        fs::remove_file(a.join(MANIFEST)).unwrap();
        symlink(b.join(MANIFEST), a.join(MANIFEST)).unwrap();
        assert!(p.describe().is_err());
    }

    #[test]
    fn linked_checkout_requires_a_backlink() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().canonicalize().unwrap();
        let admin = main.join(".git/worktrees/one");
        let linked = main.join("one");
        fs::create_dir_all(&admin).unwrap();
        fs::create_dir(&linked).unwrap();
        fs::write(linked.join(".git"), "gitdir: ../.git/worktrees/one\n").unwrap();
        fs::write(admin.join("commondir"), "../..\n").unwrap();
        assert_ne!(scope(&main), scope(&linked));
        fs::write(admin.join("gitdir"), "../../../one/.git\n").unwrap();
        assert_eq!(scope(&main), scope(&linked));
        assert_eq!(Project::resolve(&main).unwrap().roots(), [main, linked]);
    }
}
