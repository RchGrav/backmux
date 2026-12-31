//! Key derivation (HKDF-SHA256), locked key storage (`mlock`), and
//! XChaCha20-Poly1305 authenticated encryption for the secrets vault,
//! executed inside pure-Blood `backmux.vault` (`Secret<[u8; 32]>`).

use rand::rngs::OsRng;
use rand::RngCore;
use zeroize::{Zeroize, Zeroizing};

use crate::blood_ffi;
use crate::vault::machine_id::AccountIdentity;
use crate::vault::VaultError;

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
    /// Derives a vault key with Blood's linear-`Secret` HKDF-SHA256 from
    /// machine ID, numeric UID, username, domain separator `"backmux-vault-v1"`,
    /// and the 16-byte salt.
    pub fn derive(
        machine_id: &str,
        account: &AccountIdentity,
        salt: &[u8; SALT_LEN],
    ) -> Result<Self, VaultError> {
        let mut okm = Zeroizing::new([0u8; KEY_LEN]);
        let rc = unsafe {
            blood_ffi::bm_blood_vault_derive_key(
                machine_id.as_ptr(),
                machine_id.len(),
                account.uid,
                account.username.as_ptr(),
                account.username.len(),
                salt.as_ptr(),
                salt.len(),
                okm.as_mut_ptr(),
                okm.len(),
            )
        };
        if rc != 0 {
            return Err(VaultError::Internal("Blood HKDF-SHA256 key derivation failed".to_string()));
        }

        #[cfg(unix)]
        {
            let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
            let page_len = if page_size > 0 { page_size as usize } else { 4096 };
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
            let key = Self { ptr, page_len, locked };
            unsafe {
                (*key.ptr).copy_from_slice(&*okm);
            }
            Ok(key)
        }

        #[cfg(not(unix))]
        {
            Ok(Self { bytes: Box::new(*okm) })
        }
    }

    pub fn as_bytes(&self) -> &[u8; KEY_LEN] {
        #[cfg(unix)]
        {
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

/// Encrypts `plaintext` with Blood's linear-`Secret` XChaCha20-Poly1305 using a
/// fresh random 24-byte nonce and the vault header (`BMV1 || salt`) as AAD.
pub fn encrypt(
    key: &LockedKey,
    salt: &[u8; SALT_LEN],
    plaintext: &[u8],
) -> Result<([u8; NONCE_LEN], Vec<u8>), VaultError> {
    let nonce_bytes = random_nonce();
    let mut ciphertext = vec![0u8; plaintext.len() + TAG_LEN];
    let mut out_len = 0u64;
    let rc = unsafe {
        blood_ffi::bm_blood_vault_aead_encrypt(
            key.as_bytes().as_ptr(),
            KEY_LEN,
            salt.as_ptr(),
            SALT_LEN,
            nonce_bytes.as_ptr(),
            NONCE_LEN,
            plaintext.as_ptr(),
            plaintext.len(),
            ciphertext.as_mut_ptr(),
            ciphertext.len(),
            &mut out_len,
        )
    };
    if rc != 0 {
        return Err(VaultError::Internal("vault encryption failed".to_string()));
    }
    ciphertext.truncate(out_len as usize);
    Ok((nonce_bytes, ciphertext))
}

/// Decrypts `ciphertext` with Blood's linear-`Secret` XChaCha20-Poly1305,
/// returning a zeroizing buffer.
pub fn decrypt(
    key: &LockedKey,
    salt: &[u8; SALT_LEN],
    nonce_bytes: &[u8; NONCE_LEN],
    ciphertext: &[u8],
) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    if ciphertext.len() < TAG_LEN {
        return Err(VaultError::DecryptionFailed);
    }
    let mut plaintext = vec![0u8; ciphertext.len() - TAG_LEN];
    let mut out_len = 0u64;
    let rc = unsafe {
        blood_ffi::bm_blood_vault_aead_decrypt(
            key.as_bytes().as_ptr(),
            KEY_LEN,
            salt.as_ptr(),
            SALT_LEN,
            nonce_bytes.as_ptr(),
            NONCE_LEN,
            ciphertext.as_ptr(),
            ciphertext.len(),
            plaintext.as_mut_ptr(),
            plaintext.len(),
            &mut out_len,
        )
    };
    if rc != 0 {
        return Err(VaultError::DecryptionFailed);
    }
    plaintext.truncate(out_len as usize);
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
