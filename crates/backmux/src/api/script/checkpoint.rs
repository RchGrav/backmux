//! Keep interpreter snapshots in the private application store. The script
//! and the client only receive an ID. Authenticate the snapshot and its
//! original access scope before passing any bytes to Monty.
use super::{
    super::{Config, Reply},
    Snapshot, MAX_FRAME,
};
use chacha20poly1305::{
    aead::{Aead, Payload},
    KeyInit, XChaCha20Poly1305, XNonce,
};
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

#[derive(Serialize, Deserialize)]
pub(super) struct Saved {
    pub methods: Vec<String>,
    pub calls: Vec<String>,
    pub snapshot: Snapshot,
    pub method: String,
    pub call_id: u32,
    pub stdout: String,
}

pub(super) struct Store {
    root: PathBuf,
    scope: Vec<u8>,
}

fn unavailable(_: impl std::fmt::Debug) -> Reply {
    Reply::fail(
        "checkpoint_unavailable",
        "Cannot read or write the private script store.",
        "script",
    )
}

fn denied() -> Reply {
    Reply::fail(
        "checkpoint_denied",
        "The checkpoint is missing, damaged or unavailable in this project and caller scope.",
        "script",
    )
}

fn file(path: &Path) -> io::Result<File> {
    let f = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let m = f.metadata()?;
    if !m.is_file() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(f)
}

fn persist(root: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(root)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(root.join(name))
        .map_err(|e| e.error)?;
    File::open(root)?.sync_all()
}

impl Store {
    pub fn open(config: &Config) -> Result<Self, Reply> {
        if !config.store_dir.is_absolute() {
            return Err(denied());
        }
        let root = config.store_dir.join("script-checkpoints");
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&root)
            .map_err(unavailable)?;
        let meta = root.symlink_metadata().map_err(unavailable)?;
        if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
            return Err(denied());
        }
        let cwd = config
            .caller
            .cwd
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .ok_or_else(denied)?;
        let project = crate::project::Project::resolve(&cwd).ok_or_else(denied)?;
        let identity = json!(project.describe().map_err(|_| denied())?);
        let mut scope = serde_json::to_vec(&json!([
            "backmux-script-v1-monty-1.7.0",
            identity["scope"],
            identity["id"],
            config.session_id,
            config.control,
            config.caller.operator,
            config.system_processes,
            config.verbs,
            config.vault_revision()?
        ]))
        .map_err(unavailable)?;
        // A session label can be inherited by another execution. Bind
        // managed callers to the observed launch, even across reconnects.
        let participant = super::Runner::new(config, None).participant()?;
        if participant["kind"] == "process" {
            scope.extend_from_slice(participant["id"].as_str().unwrap().as_bytes());
        }
        Ok(Self { root, scope })
    }

    fn cipher(&self, create: bool) -> Result<XChaCha20Poly1305, Reply> {
        let path = self.root.join("key");
        let mut key = Zeroizing::new([0u8; 32]);
        if create && !path.try_exists().map_err(unavailable)? {
            OsRng.try_fill_bytes(key.as_mut()).map_err(unavailable)?;
            match persist(&self.root, "key", key.as_ref()) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(unavailable(e)),
            }
        }
        file(&path)
            .and_then(|mut f| f.read_exact(key.as_mut()))
            .map_err(unavailable)?;
        Ok(XChaCha20Poly1305::new((&*key).into()))
    }

    pub fn save(&self, data: &Saved) -> Result<String, Reply> {
        let mut nonce = [0u8; 24];
        OsRng.try_fill_bytes(&mut nonce).map_err(unavailable)?;
        let id = nonce.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let bytes = serde_json::to_vec(data).map_err(unavailable)?;
        let encrypted = self
            .cipher(true)?
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &bytes,
                    aad: &self.scope,
                },
            )
            .map_err(unavailable)?;
        persist(&self.root, &id, &encrypted).map_err(unavailable)?;
        Ok(id)
    }

    pub fn load(&self, id: &str) -> Result<Saved, Reply> {
        if id.len() != 48 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(denied());
        }
        let mut nonce = [0u8; 24];
        for (i, b) in nonce.iter_mut().enumerate() {
            *b = u8::from_str_radix(&id[i * 2..i * 2 + 2], 16).map_err(|_| denied())?;
        }
        let mut bytes = Vec::new();
        file(&self.root.join(id))
            .and_then(|f| f.take((MAX_FRAME + 65536) as u64).read_to_end(&mut bytes))
            .map_err(|_| denied())?;
        let plain = self
            .cipher(false)?
            .decrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &bytes,
                    aad: &self.scope,
                },
            )
            .map_err(|_| denied())?;
        serde_json::from_slice(&plain).map_err(|_| denied())
    }

    pub fn discard(&self, id: &str) -> Result<(), Reply> {
        self.load(id)?;
        fs::remove_file(self.root.join(id)).map_err(unavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_caller_access_vault_and_snapshot_before_restore() {
        let root = tempfile::tempdir().unwrap();
        let mut config = Config {
            store_dir: root.path().into(),
            ..Default::default()
        };
        config.caller.cwd = Some(root.path().into());
        let store = Store::open(&config).unwrap();
        let saved = Saved {
            methods: vec!["wait".into()],
            calls: vec![],
            snapshot: Snapshot::encode(b"test"),
            method: "wait".into(),
            call_id: 1,
            stdout: "sensitive output".into(),
        };
        let id = store.save(&saved).unwrap();
        assert_eq!(store.load(&id).unwrap().stdout, saved.stdout);
        config.control = false;
        assert!(Store::open(&config).unwrap().load(&id).is_err());
        config.control = true;
        config.caller.operator = true;
        assert!(Store::open(&config).unwrap().load(&id).is_err());
        config.caller.operator = false;
        fs::write(root.path().join("vault"), b"new").unwrap();
        assert!(Store::open(&config).unwrap().load(&id).is_err());
        let path = store.root.join(&id);
        let mut bytes = fs::read(&path).unwrap();
        assert!(!bytes
            .windows(saved.stdout.len())
            .any(|window| window == saved.stdout.as_bytes()));
        bytes[0] ^= 1;
        fs::write(&path, bytes).unwrap();
        assert!(store.load(&id).is_err());
    }
}
