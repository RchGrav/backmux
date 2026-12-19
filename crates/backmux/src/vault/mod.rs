//! Encrypted secrets vault (`BMV1` file format).
//!
//! File layout:
//! - Bytes 0..4:   magic and version (`BMV1`)
//! - Bytes 4..20:  16-byte random salt (chosen on vault creation)
//! - Bytes 20..44: 24-byte random nonce (fresh on every write)
//! - Bytes 44..:   XChaCha20-Poly1305 ciphertext + 16-byte authentication tag

pub mod crypto;
pub mod machine_id;
pub mod mask;
mod preview;
pub(crate) use preview::preview;

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
#[cfg(unix)]
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};

use rand::rngs::OsRng;
use rand::RngCore;
use zeroize::{Zeroize, Zeroizing};

use crate::vault::crypto::{LockedKey, NONCE_LEN, SALT_LEN, TAG_LEN};
use crate::vault::machine_id::AccountIdentity;
use crate::vault::mask::SecretMasker;

pub const MAGIC: &[u8; 4] = b"BMV1";
const MIN_VAULT_LEN: usize = MAGIC.len() + SALT_LEN + NONCE_LEN + TAG_LEN;

#[derive(Debug)]
pub enum VaultError {
    InvalidArg(String),
    Io(String),
    DecryptionFailed,
    Corrupt(String),
    MachineId(String),
    NotFound(String),
    Internal(String),
}

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VaultError::InvalidArg(msg) => write!(f, "invalid argument: {msg}"),
            VaultError::Io(msg) => write!(f, "vault I/O error: {msg}"),
            VaultError::DecryptionFailed => write!(
                f,
                "failed to decrypt vault: the vault may have been copied from another machine \
                 or the machine ID may have changed; set your secrets again"
            ),
            VaultError::Corrupt(msg) => write!(f, "corrupt vault file: {msg}"),
            VaultError::MachineId(msg) => write!(f, "{msg}"),
            VaultError::NotFound(name) if resembles_key(name) => write!(f, "secret not found"),
            VaultError::NotFound(name) => write!(f, "secret not found: {name}"),
            VaultError::Internal(msg) => write!(f, "internal vault error: {msg}"),
        }
    }
}

impl std::error::Error for VaultError {}

/// An opened secrets vault backed by a single encrypted file on disk.
pub struct Vault {
    path: PathBuf,
    machine_id: String,
    account: AccountIdentity,
    salt: [u8; SALT_LEN],
    key: LockedKey,
    secrets: BTreeMap<String, String>,
}

struct VaultLock {
    #[cfg(unix)]
    file: File,
}

impl VaultLock {
    fn acquire(vault_path: &Path) -> Result<Self, VaultError> {
        let parent = vault_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)
            .map_err(|e| VaultError::Io(format!("failed to create {}: {e}", parent.display())))?;
        let mut lock_os = vault_path.as_os_str().to_os_string();
        lock_os.push(".lock");
        let lock_path = PathBuf::from(lock_os);
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create(true);
        #[cfg(unix)]
        opts.mode(0o600);
        let file = opts
            .open(&lock_path)
            .map_err(|e| VaultError::Io(format!("failed to open {}: {e}", lock_path.display())))?;
        #[cfg(unix)]
        {
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
                return Err(VaultError::Io(format!(
                    "failed to lock {}: {}",
                    lock_path.display(),
                    io::Error::last_os_error()
                )));
            }
            Ok(Self { file })
        }
        #[cfg(not(unix))]
        {
            let _ = file;
            Ok(Self {})
        }
    }
}

#[cfg(unix)]
impl Drop for VaultLock {
    fn drop(&mut self) {
        unsafe {
            libc::flock(self.file.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

impl Vault {
    /// Opens an existing vault at `path`, or prepares a new empty vault if the
    /// file does not yet exist. Always validates machine ID and derives the
    /// vault key before returning.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, VaultError> {
        let path = path.as_ref().to_path_buf();
        let machine_id = machine_id::read_machine_id()?;
        let account = machine_id::current_account()?;
        let (salt, key, secrets) = read_vault_file(&path, &machine_id, &account)?;
        Ok(Self {
            path,
            machine_id,
            account,
            salt,
            key,
            secrets,
        })
    }

    fn reload_under_lock(&mut self) -> Result<(), VaultError> {
        let (salt, key, secrets) = read_vault_file(&self.path, &self.machine_id, &self.account)?;
        self.salt = salt;
        self.key = key;
        for value in self.secrets.values_mut() {
            value.zeroize();
        }
        self.secrets = secrets;
        Ok(())
    }

    /// Returns the value of the named secret, if present.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.secrets.get(name).map(String::as_str)
    }

    /// Inserts or updates a secret and atomically persists the vault file under
    /// an exclusive advisory lock, reloading from disk first to avoid lost writes.
    pub fn set(&mut self, name: &str, value: &str) -> Result<(), VaultError> {
        self.write_secret(name,value,None)
    }

    pub(crate) fn set_from_picker(&mut self,name:&str,value:&str,replace:bool)->Result<(),VaultError>{
        self.write_secret(name,value,Some(replace))
    }

    pub(crate) fn write_secret(&mut self, name: &str, value: &str, expected: Option<bool>) -> Result<(), VaultError> {
        validate_secret_name(name)?;
        let _lock = VaultLock::acquire(&self.path)?;
        self.reload_under_lock()?;
        if let Some(replace) = expected {
            if replace != self.secrets.contains_key(name) {
                let message = if replace {
                    "No such vault entry. Use backmux vault create to add it."
                } else {
                    "This vault entry already exists. Use backmux vault update to replace it."
                };
                return Err(VaultError::InvalidArg(message.into()));
            }
        }
        let prev = self.secrets.insert(name.to_string(), value.to_string());
        if let Err(err) = self.save() {
            let mut failed = match prev {
                Some(old) => self.secrets.insert(name.to_string(), old),
                None => self.secrets.remove(name),
            };
            if let Some(ref mut s) = failed {
                s.zeroize();
            }
            return Err(err);
        }
        if let Some(mut old) = prev {
            old.zeroize();
        }
        Ok(())
    }

    /// Deletes a secret and atomically persists the vault file under an
    /// exclusive advisory lock, reloading from disk first.
    pub fn remove(&mut self, name: &str) -> Result<(), VaultError> {
        let _lock = VaultLock::acquire(&self.path)?;
        self.reload_under_lock()?;
        let Some(mut removed) = self.secrets.remove(name) else {
            return Err(VaultError::NotFound(name.to_string()));
        };
        if let Err(err) = self.save() {
            self.secrets.insert(name.to_string(), removed);
            return Err(err);
        }
        removed.zeroize();
        Ok(())
    }

    /// Returns all secret names in sorted order.
    pub fn list(&self) -> Vec<&str> {
        self.secrets.keys().map(String::as_str).collect()
    }

    pub(crate) fn previews(&self) -> Vec<(String, String)> {
        self.secrets
            .iter()
            .filter(|(name, _)| !resembles_key(name))
            .map(|(name, value)| (name.clone(), preview(value).1))
            .collect()
    }

    /// Builds a `SecretMasker` covering all secrets currently in the vault.
    pub fn masker(&self) -> Result<SecretMasker, VaultError> {
        // Older clients accepted API keys as names. Neither the name nor its
        // value may appear in the replacement text.
        SecretMasker::from_pairs(self.secrets.iter().flat_map(|(name, value)| {
            let hidden = resembles_key(name);
            let label = if hidden { "hidden" } else { name.as_str() };
            std::iter::once((label, value.as_str())).chain(hidden.then_some((label, name.as_str())))
        }))
    }

    /// Atomically writes the encrypted vault file with mode `0600` via a
    /// temporary file in the same directory, `fsync`, and `rename`.
    fn save(&self) -> Result<(), VaultError> {
        let parent = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|e| {
            VaultError::Io(format!(
                "failed to create vault directory {}: {e}",
                parent.display()
            ))
        })?;

        let est_cap: usize = self
            .secrets
            .iter()
            .map(|(k, v)| k.len() + v.len() + 16)
            .sum::<usize>()
            + 32;
        let mut plaintext = Zeroizing::new(Vec::with_capacity(est_cap));
        serde_json::to_writer(&mut *plaintext, &self.secrets)
            .map_err(|e| VaultError::Internal(format!("failed to serialize vault: {e}")))?;
        let (nonce, ciphertext) = crypto::encrypt(&self.key, &self.salt, &plaintext)?;

        let tmp_path = temp_path_for(&self.path);
        let write_result = (|| -> io::Result<()> {
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            opts.mode(0o600);

            let mut file = opts.open(&tmp_path)?;
            file.write_all(MAGIC)?;
            file.write_all(&self.salt)?;
            file.write_all(&nonce)?;
            file.write_all(&ciphertext)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp_path, &self.path)?;
            if let Ok(dir) = File::open(parent) {
                let _ = dir.sync_all();
            }
            Ok(())
        })();

        if let Err(e) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(VaultError::Io(format!(
                "failed to write vault {}: {e}",
                self.path.display()
            )));
        }

        Ok(())
    }
}

impl Drop for Vault {
    fn drop(&mut self) {
        for value in self.secrets.values_mut() {
            value.zeroize();
        }
        self.secrets.clear();
    }
}

type VaultContents = ([u8; SALT_LEN], LockedKey, BTreeMap<String, String>);

fn read_vault_file(
    path: &Path,
    machine_id: &str,
    account: &AccountIdentity,
) -> Result<VaultContents, VaultError> {
    match fs::read(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let salt = crypto::random_salt();
            let key = LockedKey::derive(machine_id, account, &salt)?;
            Ok((salt, key, BTreeMap::new()))
        }
        Err(e) => Err(VaultError::Io(format!(
            "failed to read {}: {e}",
            path.display()
        ))),
        Ok(data) => {
            if data.len() < MIN_VAULT_LEN {
                return Err(VaultError::Corrupt(format!(
                    "file is too short ({} bytes, minimum {MIN_VAULT_LEN})",
                    data.len()
                )));
            }
            if &data[..4] != MAGIC {
                return Err(VaultError::Corrupt(
                    "unexpected magic bytes (expected BMV1)".to_string(),
                ));
            }
            let mut salt = [0u8; SALT_LEN];
            salt.copy_from_slice(&data[4..20]);
            let mut nonce = [0u8; NONCE_LEN];
            nonce.copy_from_slice(&data[20..44]);
            let ciphertext = &data[44..];
            let key = LockedKey::derive(machine_id, account, &salt)?;
            let plaintext = crypto::decrypt(&key, &salt, &nonce, ciphertext)?;
            let secrets: BTreeMap<String, String> = serde_json::from_slice(&plaintext)
                .map_err(|e| VaultError::Corrupt(format!("invalid vault payload: {e}")))?;
            Ok((salt, key, secrets))
        }
    }
}

fn resembles_key(name: &str) -> bool {
    name.starts_with("sk-or-v1-")
        || (name.len() >= 24
            && ["sk-", "VCE_", "VCE-", "vce_", "vce-"]
                .iter()
                .any(|prefix| name.starts_with(prefix)))
}

pub(crate) fn validate_secret_name(name: &str) -> Result<(), VaultError> {
    if resembles_key(name) {
        return Err(VaultError::InvalidArg(
            "the secret name looks like an API key. Revoke any key pasted on the command line.".into(),
        ));
    }
    if name.is_empty() {
        return Err(VaultError::InvalidArg(
            "secret name must not be empty".to_string(),
        ));
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
    {
        return Err(VaultError::InvalidArg(
            "secret name must match [A-Za-z0-9._:-]+".to_string(),
        ));
    }
    Ok(())
}

fn temp_path_for(target: &Path) -> PathBuf {
    let mut rand_bytes = [0u8; 8];
    OsRng.fill_bytes(&mut rand_bytes);
    let suffix = u64::from_le_bytes(rand_bytes);
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("vault");
    let tmp_name = format!(".{file_name}.tmp.{}.{suffix:016x}", std::process::id());
    match target.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    use crate::vault::machine_id::with_machine_id_override;

    fn temp_vault_path(label: &str) -> PathBuf {
        let mut r = [0u8; 8];
        OsRng.fill_bytes(&mut r);
        let dir = std::env::temp_dir().join(format!(
            "backmux-vault-test-{label}-{}-{:016x}",
            std::process::id(),
            u64::from_le_bytes(r)
        ));
        dir.join("vault.bmv1")
    }

    #[test]
    fn reject_provider_keys_as_names_and_hide_legacy_entries() {
        let dir = tempfile::tempdir().unwrap();
        let name = format!("sk-or-v1-{}", "0".repeat(64));
        with_machine_id_override("machine-label", || {
            let mut vault = Vault::open(dir.path().join("vault")).unwrap();
            for label in ["openrouter", "venice", "OPENROUTER_API_KEY", "sk-test"] {
                assert!(validate_secret_name(label).is_ok());
            }
            for invalid in [&*name, "VCE_0123456789abcdef0123456789"] {
                let error = vault.set(invalid, "").unwrap_err().to_string();
                assert!(!error.contains(invalid));
                assert!(vault.get(invalid).is_none());
                assert!(!vault.remove(invalid).unwrap_err().to_string().contains(invalid));
            }
            vault.secrets.insert(name.clone(), "legacy-value".into());
            vault.secrets.insert("openrouter".into(), "example-value".into());
            let previews = vault.previews();
            assert_eq!(previews.len(), 1);
            assert_eq!(previews[0].0, "openrouter");
            let masker = vault.masker().unwrap();
            assert_eq!(masker.mask_str(&name), "[secret:hidden]");
            assert_eq!(masker.mask_str("legacy-value"), "[secret:hidden]");
        });
    }

    #[test]
    fn vault_crud_format_permissions_and_fresh_nonce() {
        let path = temp_vault_path("crud");
        let dir = path.parent().unwrap().to_path_buf();

        with_machine_id_override("machine-alpha", || {
            let mut v = Vault::open(&path).unwrap();
            assert!(v.list().is_empty());
            assert_eq!(v.get("api-key"), None);

            v.set("api-key", "sk-secret-1").unwrap();
            v.set("db-pass", "hunter2").unwrap();
            assert_eq!(v.list(), vec!["api-key", "db-pass"]);
            assert_eq!(v.get("api-key"), Some("sk-secret-1"));

            let raw1 = fs::read(&path).unwrap();
            assert_eq!(&raw1[..4], b"BMV1");
            assert!(raw1.len() >= MIN_VAULT_LEN);
            let salt1 = raw1[4..20].to_vec();
            let nonce1 = raw1[20..44].to_vec();

            #[cfg(unix)]
            {
                let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600);
            }

            // Second write keeps the same salt and chooses a fresh nonce.
            v.set("api-key", "sk-secret-2").unwrap();
            let raw2 = fs::read(&path).unwrap();
            assert_eq!(&raw2[4..20], salt1.as_slice());
            assert_ne!(&raw2[20..44], nonce1.as_slice());

            // Reopen and verify persistence.
            let mut v2 = Vault::open(&path).unwrap();
            assert_eq!(v2.get("api-key"), Some("sk-secret-2"));
            assert_eq!(v2.get("db-pass"), Some("hunter2"));

            v2.remove("db-pass").unwrap();
            assert!(matches!(v2.remove("missing"), Err(VaultError::NotFound(_))));
            assert_eq!(v2.list(), vec!["api-key"]);
        });

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn wrong_machine_id_rejected_with_clear_error() {
        let path = temp_vault_path("wrong-id");
        let dir = path.parent().unwrap().to_path_buf();

        with_machine_id_override("machine-original", || {
            let mut v = Vault::open(&path).unwrap();
            v.set("token", "tok-12345").unwrap();
        });

        with_machine_id_override("machine-different", || {
            let err = match Vault::open(&path) {
                Ok(_) => panic!("expected decryption failure with different machine ID"),
                Err(e) => e,
            };
            assert!(matches!(err, VaultError::DecryptionFailed));
            let msg = err.to_string();
            assert!(msg.contains("machine ID"), "unexpected error: {msg}");
            assert!(msg.contains("set your secrets again"), "unexpected error: {msg}");
        });

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_header_is_rejected() {
        let path = temp_vault_path("corrupt");
        let dir = path.parent().unwrap().to_path_buf();
        fs::create_dir_all(&dir).unwrap();
        fs::write(&path, b"BAD!").unwrap();

        with_machine_id_override("machine-alpha", || {
            assert!(matches!(Vault::open(&path), Err(VaultError::Corrupt(_))));
        });

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_sets_preserve_all_secrets_and_reject_invalid_names() {
        let path = temp_vault_path("concurrent");
        let dir = path.parent().unwrap().to_path_buf();

        with_machine_id_override("machine-conc", || {
            let mut v = Vault::open(&path).unwrap();
            assert!(v.set("bad\"name", "v").is_err());
            assert!(v.set("bad\\name", "v").is_err());
            assert!(v.set("bad name", "v").is_err());
        });

        let handles: Vec<_> = (0..6)
            .map(|i| {
                let p = path.clone();
                std::thread::spawn(move || {
                    let mut tv = Vault::open(&p).unwrap();
                    tv.set(&format!("key-{i}"), &format!("val-{i}")).unwrap();
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }

        let final_v = Vault::open(&path).unwrap();
        assert_eq!(final_v.list().len(), 6);
        for i in 0..6 {
            assert_eq!(
                final_v.get(&format!("key-{i}")),
                Some(format!("val-{i}").as_str())
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
