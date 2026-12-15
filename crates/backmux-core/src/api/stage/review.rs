use super::*;
use std::os::unix::fs::PermissionsExt;

#[derive(Serialize, Debug)]
pub struct Change {
    pub path: PathBuf,
    pub action: &'static str,
    pub before: Option<Entry>,
    pub after: Option<Entry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<Preview>,
}

#[derive(Serialize, Debug)]
pub struct Preview {
    before: Option<String>,
    after: Option<String>,
}

fn text(path: &Path, entry: &Option<Entry>) -> io::Result<Option<String>> {
    if !entry.as_ref().is_some_and(|e| e.kind == "file") {
        return Ok(None);
    }
    use std::io::Read;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let mut bytes = Vec::new();
    file.take(65537).read_to_end(&mut bytes)?;
    if bytes.len() > 65536 || bytes.contains(&0) {
        return Err(Error::other("Preview requires UTF-8 text up to 64 KiB."));
    }
    Ok(Some(String::from_utf8(bytes).map_err(Error::other)?))
}

#[derive(Serialize, Debug)]
pub struct Review {
    pub source: PathBuf,
    pub revision: String,
    pub changes: Vec<Change>,
}

pub struct Prepared<'a> {
    stage: &'a Stage,
    review: Review,
    files: tempfile::TempDir,
}

pub enum Inspection<'a> {
    Review(Review),
    Apply(Prepared<'a>),
}

impl Stage {
    /// The platform adapter mounts the merged project for the duration of this call.
    pub fn review(&self) -> io::Result<Review> {
        let view = self.dir.join("view");
        #[cfg(target_os = "linux")]
        if view.metadata()?.dev() == self.dir.metadata()?.dev() {
            return Err(Error::other("Mount the project before review."));
        }
        let mut entries = scan(&view)?;
        let mut changes = vec![];
        for (path, old) in &self.base.entries {
            let new = entries.remove(path);
            if new.as_ref() != Some(old) {
                changes.push(Change {
                    path: path.clone(),
                    action: if new.is_some() { "modify" } else { "delete" },
                    before: Some(old.clone()),
                    after: new,
                    preview: None,
                });
            }
        }
        for (path, entry) in entries {
            changes.push(Change {
                path,
                action: "create",
                before: None,
                after: Some(entry),
                preview: None,
            });
        }
        let revision = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(&self.dir, &self.base, &changes))?)
        );
        Ok(Review {
            source: self.source().into(),
            revision,
            changes,
        })
    }

    pub fn preview(&self, path: &Path) -> io::Result<Review> {
        let mut review = self.review()?;
        let change = review
            .changes
            .iter_mut()
            .find(|c| c.path == path)
            .ok_or_else(|| Error::other("Choose a changed project path."))?;
        change.preview = Some(Preview {
            before: text(&self.source().join(&change.path), &change.before)?,
            after: text(&self.dir.join("view").join(&change.path), &change.after)?,
        });
        Ok(review)
    }

    /// Save only changed bytes. The caller must release the overlay before publishing.
    pub fn prepare_apply(&self, revision: &str) -> io::Result<Prepared<'_>> {
        let review = self.review()?;
        if review.revision != revision {
            return Err(Error::other("Review the current revision first."));
        }
        let files = tempfile::tempdir_in(&self.dir)?;
        for (index, c) in review.changes.iter().enumerate() {
            let old = c.before.as_ref();
            let new = c.after.as_ref();
            if old
                .into_iter()
                .chain(new)
                .any(|e| e.kind == "link" || e.mode & 0o7000 != 0)
                || old
                    .zip(new)
                    .is_some_and(|(a, b)| a.kind != b.kind || a.kind == "directory")
                || old.is_some_and(|e| e.kind == "file")
                    && self.source().join(&c.path).symlink_metadata()?.nlink() != 1
            {
                return Err(Error::other(format!(
                    "Review {} manually. Applying this change is unsupported.",
                    c.path.display()
                )));
            }
            if let Some(entry) = new.filter(|e| e.kind == "file") {
                let dest = files.path().join(index.to_string());
                fs::copy(self.dir.join("view").join(&c.path), &dest)?;
                if tree::fingerprint(&dest)? != *entry {
                    return Err(Error::other("The staged file changed."));
                }
            }
        }
        Ok(Prepared {
            stage: self,
            review,
            files,
        })
    }
}

impl Prepared<'_> {
    /// Each file is published separately. A failure leaves the stage for recovery.
    pub fn apply(self) -> io::Result<Review> {
        #[cfg(target_os = "linux")]
        if self.stage.dir.join("view").metadata()?.dev() != self.stage.dir.metadata()?.dev() {
            return Err(Error::other(
                "Unmount the project view before applying changes.",
            ));
        }
        let root = self.stage.source();
        self.stage.check_source()?;
        let changes = &self.review.changes;
        for (i, c) in changes.iter().enumerate() {
            let Some(entry) = &c.after else { continue };
            let path = root.join(&c.path);
            let parent = path
                .parent()
                .ok_or_else(|| Error::other("Missing project directory."))?;
            if parent.canonicalize()? != parent {
                return Err(Error::other("A project directory changed."));
            }
            if entry.kind == "directory" {
                fs::DirBuilder::new().mode(0o700).create(path)?;
                continue;
            }
            let mut dest = tempfile::NamedTempFile::new_in(parent)?;
            io::copy(
                &mut File::open(self.files.path().join(i.to_string()))?,
                dest.as_file_mut(),
            )?;
            dest.as_file()
                .set_permissions(fs::Permissions::from_mode(entry.mode))?;
            dest.as_file().sync_all()?;
            if let Some(old) = &c.before {
                if tree::fingerprint(&path)? != *old {
                    return Err(Error::other("A project file changed."));
                }
                dest.persist(path)?;
            } else {
                dest.persist_noclobber(path)?;
            }
        }
        for c in changes.iter().rev().filter(|c| c.after.is_none()) {
            let path = root.join(&c.path);
            let parent = path
                .parent()
                .ok_or_else(|| Error::other("Missing project directory."))?;
            if parent.canonicalize()? != parent
                || Some(&tree::fingerprint(&path)?) != c.before.as_ref()
            {
                return Err(Error::other("A project file changed."));
            }
            if path.is_dir() {
                fs::remove_dir(path)?
            } else {
                fs::remove_file(path)?
            }
        }
        for change in changes.iter().rev() {
            if let Some(entry) = change.after.as_ref().filter(|e| e.kind == "directory") {
                let path = root.join(&change.path);
                if path.canonicalize()? != path {
                    return Err(Error::other("A project directory changed."));
                }
                fs::set_permissions(path, fs::Permissions::from_mode(entry.mode))?;
            }
        }
        Ok(self.review)
    }
}
