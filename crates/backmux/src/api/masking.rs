//! A connection can outlive the credentials active at launch. Output already
//! rendered as pixels or split across events cannot be masked again safely.
use super::{Config, Error, Host, Reply, SecretMasker, Vault};
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub(super) struct VaultRevision(Option<(u64, u64, i64, i64)>);

fn unavailable() -> Reply {
    Reply::fail(
        "mask_unavailable",
        "Cannot read the credential vault. Check the vault before requesting output.",
        "mask",
    )
}

impl Config {
    fn mask_path(&self) -> Option<PathBuf> {
        self.vault_path.clone().or_else(|| {
            (!self.store_dir.as_os_str().is_empty()).then(|| self.store_dir.join("vault"))
        })
    }

    // Vault writes replace the file by rename. Check the identity at a
    // read boundary, including when the first vault appears after launch.
    pub(super) fn vault_revision(&self) -> Result<VaultRevision, Reply> {
        VaultRevision::read(self.mask_path().as_deref())
    }
}

impl VaultRevision {
    fn read(path: Option<&Path>) -> Result<Self, Reply> {
        let Some(path) = path else {
            return Ok(VaultRevision::default());
        };
        match fs::metadata(path) {
            Ok(m) if m.is_file() => Ok(VaultRevision(Some((
                m.dev(),
                m.ino(),
                m.ctime(),
                m.ctime_nsec(),
            )))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(VaultRevision::default()),
            _ => Err(unavailable()),
        }
    }

    pub(super) fn check(self, config: &Config) -> Result<(), Reply> {
        if self == config.vault_revision()? {
            return Ok(());
        }
        Err(Reply::fail(
            "vault_changed",
            "The vault changed. Reopen the recording to apply the current credential mask.",
            "mask",
        ))
    }
}

#[derive(Default)]
pub(super) struct OutputGuard {
    path: Option<PathBuf>,
    revision: VaultRevision,
}

impl OutputGuard {
    pub(super) fn check(&self) -> Result<(), Reply> {
        if VaultRevision::read(self.path.as_deref())? == self.revision {
            return Ok(());
        }
        Err(Reply::fail(
            "vault_changed",
            "The credential vault changed. Output was withheld. Check the operation state before repeating an action.",
            "mask",
        ))
    }
}

impl Host {
    pub(super) fn output_guard(&self) -> OutputGuard {
        OutputGuard {
            path: self.config.mask_path(),
            revision: self.vault_revision,
        }
    }

    pub(crate) fn refresh_output(&mut self) -> Result<(), Error> {
        self.refresh_mask().map_err(output_error)
    }

    pub(crate) fn check_output(&self) -> Result<(), Error> {
        self.output_guard().check().map_err(output_error)
    }

    pub(super) fn refresh_mask(&mut self) -> Result<(), Reply> {
        let revision = self.config.vault_revision()?;
        if revision == self.vault_revision {
            return Ok(());
        }
        let vault = if revision.0.is_some() {
            Some(
                Vault::open(self.config.mask_path().ok_or_else(unavailable)?)
                    .map_err(|_| unavailable())?,
            )
        } else {
            None
        };
        let masker = match &vault {
            Some(v) => v.masker().map_err(|_| unavailable())?,
            None => SecretMasker::default(),
        };
        revision.check(&self.config)?;
        // A caller without vault access can still receive masked frames.
        // Never grant access to credentials by discovering a mask source.
        if self.config.vault_path.is_some() {
            self.vault = vault;
        }
        self.masker = Arc::new(masker);
        for session in self.agents.values() {
            session.set_masker(self.masker.clone());
        }
        self.vault_revision = revision;
        Ok(())
    }
}

fn output_error(r: Reply) -> Error {
    Error::Io(
        r.body["error"]["message"]
            .as_str()
            .unwrap_or("Output unavailable.")
            .into(),
    )
}
