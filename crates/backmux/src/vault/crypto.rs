//! Key derivation (HKDF-SHA256), locked key storage (`mlock`), and
//! XChaCha20-Poly1305 authenticated encryption for the secrets vault.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use rand::rngs::OsRng;
use rand::RngCore;
use sha2::Sha256;
use zeroize::{Zeroize, Zeroizing};

use crate::vault::machine_id::AccountIdentity;
use crate::vault::{VaultError, MAGIC};

pub const SALT_LEN: usize = 16;
pub const NONCE_LEN: usize = 24;
pub const KEY_LEN: usize = 32;
pub const TAG_LEN: usize = 16;
pub const DOMAIN_SEPARATOR: &[u8] = b"backmux-vault-v1";

/// 32-byte vault key kept on a dedicated anonymous `mmap` page (on Unix) so
/// `mlock`/`munlock` never affects sibling keys or heap objects on the same
/// page. Zeroized and unmapped on drop.
pub struct LockedKey {
    #[cfg(unix)]
    ptr: *mut [u8; KEY_LEN],
    #[cfg(unix)]
    page_len: usize,
    #[cfg(unix)]
    locked: bool,
    #[cfg(not(unix))]
    bytes: Box<[u8; KEY_LEN]>,
}

#[cfg(unix)]
unsafe impl Send for LockedKey {}
#[cfg(unix)]
unsafe impl Sync for LockedKey {}

impl LockedKey {
    /// Derives a vault key with HKDF-SHA256 from machine ID, numeric UID,
    /// username, domain separator `"backmux-vault-v1"`, and the 16-byte salt.
    pub fn derive(
        machine_id: &str,
        account: &AccountIdentity,
        salt: &[u8; SALT_LEN],
    ) -> Result<Self, VaultError> {
        let mut ikm = Zeroizing::new(Vec::with_capacity(
            4 + machine_id.len() + 4 + 4 + account.username.len(),
        ));
        ikm.extend_from_slice(&(machine_id.len() as u32).to_le_bytes());
        ikm.extend_from_slice(machine_id.as_bytes());
        ikm.extend_from_slice(&account.uid.to_le_bytes());
        ikm.extend_from_slice(&(account.username.len() as u32).to_le_bytes());
        ikm.extend_from_slice(account.username.as_bytes());

        let hk = Hkdf::<Sha256>::new(Some(salt), &ikm);

        #[cfg(unix)]
        {
            let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
            let page_len = if page_size > 0 {
                page_size as usize
            } else {
                4096
            };
            let raw = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    page_len,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                    -1,
                    0,
                )
            };
            if raw == libc::MAP_FAILED {
                return Err(VaultError::Internal("mmap for vault key failed".to_string()));
            }
            let locked = unsafe { libc::mlock(raw, page_len) == 0 };
            let ptr = raw.cast::<[u8; KEY_LEN]>();
            let key = Self {
                ptr,
                page_len,
                locked,
            };
            let mut okm = Zeroizing::new([0u8; KEY_LEN]);
            hk.expand(DOMAIN_SEPARATOR, &mut *okm)
                .map_err(|_| VaultError::Internal("HKDF-SHA256 expansion failed".to_string()))?;
            // SAFETY: `ptr` points to a fresh writable page of at least `KEY_LEN` bytes.
            unsafe {
                (*key.ptr).copy_from_slice(&*okm);
            }
            Ok(key)
        }

        #[cfg(not(unix))]
        {
            let mut okm = Zeroizing::new([0u8; KEY_LEN]);
            hk.expand(DOMAIN_SEPARATOR, &mut *okm)
                .map_err(|_| VaultError::Internal("HKDF-SHA256 expansion failed".to_string()))?;
            Ok(Self { bytes: Box::new(*okm) })
        }
    }

    pub fn as_bytes(&self) -> &[u8; KEY_LEN] {
        #[cfg(unix)]
        {
            // SAFETY: `ptr` is valid for the lifetime of `LockedKey`.
            unsafe { &*self.ptr }
        }
        #[cfg(not(unix))]
        {
            &self.bytes
        }
    }
}

impl Drop for LockedKey {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            // SAFETY: `ptr` points to our dedicated `mmap` page of `page_len` bytes.
            unsafe {
                (*self.ptr).zeroize();
                if self.locked {
                    libc::munlock(self.ptr.cast(), self.page_len);
                }
                libc::munmap(self.ptr.cast(), self.page_len);
            }
        }
        #[cfg(not(unix))]
        {
            self.bytes.zeroize();
        }
    }
}

pub fn random_salt() -> [u8; SALT_LEN] {
    let mut salt = [0u8; SALT_LEN];
    OsRng.fill_bytes(&mut salt);
    salt
}

pub fn random_nonce() -> [u8; NONCE_LEN] {
    let mut nonce = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut nonce);
    nonce
}

fn header_aad(salt: &[u8; SALT_LEN]) -> [u8; 4 + SALT_LEN] {
    let mut aad = [0u8; 4 + SALT_LEN];
    aad[..4].copy_from_slice(MAGIC);
    aad[4..].copy_from_slice(salt);
    aad
}

/// Encrypts `plaintext` with XChaCha20-Poly1305 using a fresh random 24-byte
/// nonce and the vault header (`BMV1 || salt`) as associated data.
pub fn encrypt(
    key: &LockedKey,
    salt: &[u8; SALT_LEN],
    plaintext: &[u8],
) -> Result<([u8; NONCE_LEN], Vec<u8>), VaultError> {
    let cipher = XChaCha20Poly1305::new(Key::from_slice(key.as_bytes()));
    let nonce_bytes = random_nonce();
    let nonce = XNonce::from_slice(&nonce_bytes);
    let aad = header_aad(salt);
    let ciphertext = cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext,
                aad: &aad,
            },
        )
        .map_err(|_| VaultError::Internal("vault encryption failed".to_string()))?;
    Ok((nonce_bytes, ciphertext))
}

/// Decrypts `ciphertext` with XChaCha20-Poly1305, returning a zeroizing buffer.
pub fn decrypt(
    key: &LockedKey,
    salt: &[u8; SALT_LEN],
    nonce_bytes: &[u8; NONCE_LEN],
    ciphertext: &[u8],
) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    let cipher = XChaCha20Poly1305::new(Key::from_slice(key.as_bytes()));
    let nonce = XNonce::from_slice(nonce_bytes);
    let aad = header_aad(salt);
    let plaintext = cipher
        .decrypt(
            nonce,
            Payload {
                msg: ciphertext,
                aad: &aad,
            },
        )
        .map_err(|_| VaultError::DecryptionFailed)?;
    Ok(Zeroizing::new(plaintext))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_account() -> AccountIdentity {
        AccountIdentity {
            uid: 1000,
            username: "alice".to_string(),
        }
    }

    #[test]
    fn key_derivation_changes_with_every_input() {
        let salt_a = [1u8; SALT_LEN];
        let salt_b = [2u8; SALT_LEN];
        let acct_a = sample_account();
        let acct_uid = AccountIdentity {
            uid: 1001,
            username: "alice".to_string(),
        };
        let acct_user = AccountIdentity {
            uid: 1000,
            username: "bob".to_string(),
        };

        let k1 = LockedKey::derive("machine-1", &acct_a, &salt_a).unwrap();
        let k1_again = LockedKey::derive("machine-1", &acct_a, &salt_a).unwrap();
        assert_eq!(k1.as_bytes(), k1_again.as_bytes());

        let k_machine = LockedKey::derive("machine-2", &acct_a, &salt_a).unwrap();
        let k_uid = LockedKey::derive("machine-1", &acct_uid, &salt_a).unwrap();
        let k_user = LockedKey::derive("machine-1", &acct_user, &salt_a).unwrap();
        let k_salt = LockedKey::derive("machine-1", &acct_a, &salt_b).unwrap();

        assert_ne!(k1.as_bytes(), k_machine.as_bytes());
        assert_ne!(k1.as_bytes(), k_uid.as_bytes());
        assert_ne!(k1.as_bytes(), k_user.as_bytes());
        assert_ne!(k1.as_bytes(), k_salt.as_bytes());
    }

    #[test]
    fn encrypt_decrypt_round_trip_and_aad_check() {
        let salt = random_salt();
        let key = LockedKey::derive("machine-1", &sample_account(), &salt).unwrap();
        let (nonce, ct) = encrypt(&key, &salt, b"secret payload").unwrap();
        let pt = decrypt(&key, &salt, &nonce, &ct).unwrap();
        assert_eq!(pt.as_slice(), b"secret payload");

        let mut bad_salt = salt;
        bad_salt[0] ^= 0xff;
        assert!(matches!(
            decrypt(&key, &bad_salt, &nonce, &ct),
            Err(VaultError::DecryptionFailed)
        ));
    }
}
