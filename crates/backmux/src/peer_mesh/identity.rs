//! Persistent per-node Ed25519 M2M identity and dual-signed key rotation.
//!
//! Stored at `<store_dir>/peers/identity.json` (`0700` dir, `0600` atomic
//! temp+fsync+rename write, refusing symlinks). Domain-separated signature
//! helpers are reused by Phase 3 (`BM-51`) transfer/vote/quorum certificates.
use super::{b64_decode_32, b64_decode_64, b64_encode, hex_encode, now_ms};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

pub const PEERS_SUBDIR: &str = "peers";
pub const IDENTITY_FILE: &str = "identity.json";
pub const ROTATE_DOMAIN: &str = "BMPEER01-ROTATE";
const SIG_PREFIX: &[u8] = b"BMPEER-SIG-V1\0";

/// Dual-signed proof chaining an old Ed25519 node identity to a rotated key.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct RotationProof {
    pub old_node_id: String,
    pub old_public_key_b64: String,
    pub new_node_id: String,
    pub new_public_key_b64: String,
    pub key_epoch: u64,
    pub rotated_ms: i64,
    pub old_sig_b64: String,
    pub new_sig_b64: String,
}

#[derive(Serialize, Deserialize)]
struct IdentityDisk {
    node_id: String,
    alias: String,
    public_key_b64: String,
    pkcs8_b64: String,
    key_epoch: u64,
    created_ms: i64,
    #[serde(default)]
    rotation_chain: Vec<RotationProof>,
}

/// Persistent Ed25519 node identity loaded from `<store_dir>/peers/identity.json`.
pub struct NodeIdentity {
    pub node_id: String,
    pub alias: String,
    pub public_key_b64: String,
    pkcs8_b64: Zeroizing<String>,
    pub key_epoch: u64,
    pub created_ms: i64,
    pub rotation_chain: Vec<RotationProof>,
}

impl std::fmt::Debug for NodeIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeIdentity")
            .field("node_id", &self.node_id)
            .field("alias", &self.alias)
            .field("key_epoch", &self.key_epoch)
            .field("created_ms", &self.created_ms)
            .field("rotation_chain_len", &self.rotation_chain.len())
            .finish()
    }
}

/// Compute the canonical 64-char lowercase hex SHA-256 node ID for a 32-byte Ed25519 pubkey.
pub fn node_id_from_pubkey(pubkey: &[u8; 32]) -> String {
    let mut h = Sha256::new();
    h.update(pubkey);
    hex_encode(&h.finalize())
}

fn domain_message(domain: &str, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(SIG_PREFIX.len() + 4 + domain.len() + payload.len());
    out.extend_from_slice(SIG_PREFIX);
    out.extend_from_slice(&(domain.len() as u32).to_be_bytes());
    out.extend_from_slice(domain.as_bytes());
    out.extend_from_slice(payload);
    out
}

/// Verify a domain-separated Ed25519 signature.
pub fn verify_domain(
    pubkey: &[u8; 32],
    domain: &str,
    payload: &[u8],
    sig: &[u8],
) -> Result<(), String> {
    if sig.len() != 64 {
        return Err("invalid Ed25519 signature length".into());
    }
    let msg = domain_message(domain, payload);
    UnparsedPublicKey::new(&ED25519, pubkey)
        .verify(&msg, sig)
        .map_err(|_| format!("Ed25519 signature verification failed for domain {domain}"))
}

fn rotation_payload(
    old_node_id: &str,
    old_pub_b64: &str,
    new_node_id: &str,
    new_pub_b64: &str,
    key_epoch: u64,
    rotated_ms: i64,
) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "old_node_id": old_node_id,
        "old_public_key_b64": old_pub_b64,
        "new_node_id": new_node_id,
        "new_public_key_b64": new_pub_b64,
        "key_epoch": key_epoch,
        "rotated_ms": rotated_ms,
    }))
    .expect("rotation payload serialization")
}

/// Verify both the old-key and new-key signatures on a `RotationProof`.
pub fn verify_rotation_proof(proof: &RotationProof) -> Result<(), String> {
    let old_pub = b64_decode_32(&proof.old_public_key_b64)?;
    let new_pub = b64_decode_32(&proof.new_public_key_b64)?;
    if node_id_from_pubkey(&old_pub) != proof.old_node_id {
        return Err("rotation old_node_id does not match old public key".into());
    }
    if node_id_from_pubkey(&new_pub) != proof.new_node_id {
        return Err("rotation new_node_id does not match new public key".into());
    }
    if proof.old_node_id == proof.new_node_id {
        return Err("rotation must change the node key".into());
    }
    if proof.key_epoch < 2 {
        return Err("rotation key_epoch must be >= 2".into());
    }
    let old_sig = b64_decode_64(&proof.old_sig_b64)?;
    let new_sig = b64_decode_64(&proof.new_sig_b64)?;
    let payload = rotation_payload(
        &proof.old_node_id,
        &proof.old_public_key_b64,
        &proof.new_node_id,
        &proof.new_public_key_b64,
        proof.key_epoch,
        proof.rotated_ms,
    );
    verify_domain(&old_pub, ROTATE_DOMAIN, &payload, &old_sig)?;
    verify_domain(&new_pub, ROTATE_DOMAIN, &payload, &new_sig)?;
    Ok(())
}

pub fn peers_dir(store_dir: &Path) -> PathBuf {
    store_dir.join(PEERS_SUBDIR)
}

pub fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let meta = std::fs::symlink_metadata(dir)
        .map_err(|e| format!("cannot stat {}: {e}", dir.display()))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(format!("refusing non-directory/symlink {}", dir.display()));
    }
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| format!("cannot chmod 0700 {}: {e}", dir.display()))?;
    Ok(())
}

/// Write bytes atomically with mode `0600`, `O_NOFOLLOW`, `sync_all`, and rename.
pub fn write_atomic_0600(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or("path has no parent directory")?;
    ensure_private_dir(parent)?;
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(format!("refusing to overwrite symlink {}", path.display()));
        }
    }
    let tmp = parent.join(format!(
        ".{}.tmp.{}.{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("peer"),
        std::process::id(),
        now_ms()
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&tmp)
        .map_err(|e| format!("cannot create temp {}: {e}", tmp.display()))?;
    if let Err(e) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("cannot write {}: {e}", tmp.display()));
    }
    drop(file);
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("cannot rename {} -> {}: {e}", tmp.display(), path.display())
    })?;
    if let Ok(dir) = std::fs::File::open(parent) {
        let _ = dir.sync_all();
    }
    Ok(())
}

pub fn read_regular_file(path: &Path, max_bytes: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("refusing non-regular file {}", path.display()));
    }
    let mut out = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if out.len() as u64 > max_bytes {
        return Err(format!("file {} exceeds max size {max_bytes}", path.display()));
    }
    Ok(out)
}

pub fn default_alias() -> String {
    let mut buf = [0u8; 256];
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
    if rc == 0 {
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        if let Ok(s) = std::str::from_utf8(&buf[..end]) {
            let short = s.split('.').next().unwrap_or(s);
            let clean = sanitize_alias(short);
            if !clean.is_empty() {
                return clean;
            }
        }
    }
    "node".to_string()
}

pub fn sanitize_alias(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dot = false;
    for c in raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        if out.is_empty() && matches!(c, '-' | '.') {
            continue;
        }
        if c == '.' {
            if prev_dot {
                continue;
            }
            prev_dot = true;
        } else {
            prev_dot = false;
        }
        if out.len() >= 64 {
            break;
        }
        out.push(c.to_ascii_lowercase());
    }
    while out.ends_with('.') {
        out.pop();
    }
    out
}

impl NodeIdentity {
    pub fn identity_path(store_dir: &Path) -> PathBuf {
        peers_dir(store_dir).join(IDENTITY_FILE)
    }

    pub fn generate(alias: &str, now_ms: i64) -> Result<Self, String> {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng)
            .map_err(|_| "Ed25519 key generation failed".to_string())?;
        let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
            .map_err(|_| "Ed25519 PKCS#8 parse failed".to_string())?;
        let pub_bytes: [u8; 32] = kp
            .public_key()
            .as_ref()
            .try_into()
            .map_err(|_| "unexpected Ed25519 pubkey size")?;
        let clean_alias = {
            let s = sanitize_alias(alias);
            if s.is_empty() { default_alias() } else { s }
        };
        Ok(Self {
            node_id: node_id_from_pubkey(&pub_bytes),
            alias: clean_alias,
            public_key_b64: b64_encode(&pub_bytes),
            pkcs8_b64: Zeroizing::new(b64_encode(pkcs8.as_ref())),
            key_epoch: 1,
            created_ms: now_ms,
            rotation_chain: Vec::new(),
        })
    }

    /// Load `<store_dir>/peers/identity.json`, generating and saving one if absent.
    pub fn load_or_create(store_dir: &Path) -> Result<Self, String> {
        let path = Self::identity_path(store_dir);
        if path.exists() {
            return Self::load(store_dir);
        }
        let id = Self::generate(&default_alias(), now_ms())?;
        id.save(store_dir)?;
        Ok(id)
    }

    pub fn load(store_dir: &Path) -> Result<Self, String> {
        let path = Self::identity_path(store_dir);
        let raw = read_regular_file(&path, 256 * 1024)?;
        let disk: IdentityDisk = serde_json::from_slice(&raw)
            .map_err(|e| format!("corrupt peer identity {}: {e}", path.display()))?;
        let pub_bytes = b64_decode_32(&disk.public_key_b64)?;
        if node_id_from_pubkey(&pub_bytes) != disk.node_id {
            return Err("peer identity node_id mismatch".into());
        }
        Ok(Self {
            node_id: disk.node_id,
            alias: disk.alias,
            public_key_b64: disk.public_key_b64,
            pkcs8_b64: Zeroizing::new(disk.pkcs8_b64),
            key_epoch: disk.key_epoch,
            created_ms: disk.created_ms,
            rotation_chain: disk.rotation_chain,
        })
    }

    pub fn save(&self, store_dir: &Path) -> Result<(), String> {
        let disk = IdentityDisk {
            node_id: self.node_id.clone(),
            alias: self.alias.clone(),
            public_key_b64: self.public_key_b64.clone(),
            pkcs8_b64: self.pkcs8_b64.to_string(),
            key_epoch: self.key_epoch,
            created_ms: self.created_ms,
            rotation_chain: self.rotation_chain.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&disk)
            .map_err(|e| format!("cannot encode peer identity: {e}"))?;
        write_atomic_0600(&Self::identity_path(store_dir), &bytes)
    }

    fn keypair(&self) -> Result<Ed25519KeyPair, String> {
        use base64::Engine;
        let pkcs8 = Zeroizing::new(
            base64::engine::general_purpose::STANDARD
                .decode(self.pkcs8_b64.trim())
                .map_err(|_| "corrupt PKCS#8 base64 in peer identity".to_string())?,
        );
        Ed25519KeyPair::from_pkcs8(&pkcs8)
            .map_err(|_| "corrupt Ed25519 key in peer identity".to_string())
    }

    pub fn public_key_bytes(&self) -> Result<[u8; 32], String> {
        b64_decode_32(&self.public_key_b64)
    }

    pub fn sign_domain(&self, domain: &str, payload: &[u8]) -> Result<[u8; 64], String> {
        let kp = self.keypair()?;
        let msg = domain_message(domain, payload);
        let sig = kp.sign(&msg);
        sig.as_ref()
            .try_into()
            .map_err(|_| "unexpected Ed25519 signature size".to_string())
    }

    pub fn set_alias(&mut self, alias: &str) -> Result<(), String> {
        let clean = sanitize_alias(alias);
        if clean.is_empty() {
            return Err("peer alias must contain alphanumeric characters".into());
        }
        self.alias = clean;
        Ok(())
    }

    /// Generate a new Ed25519 keypair, produce a dual-signed `RotationProof`, and update `self`.
    pub fn rotate(&mut self, rotated_ms: i64) -> Result<RotationProof, String> {
        let next = Self::generate(&self.alias, rotated_ms)?;
        let next_epoch = self.key_epoch.saturating_add(1).max(2);
        let payload = rotation_payload(
            &self.node_id,
            &self.public_key_b64,
            &next.node_id,
            &next.public_key_b64,
            next_epoch,
            rotated_ms,
        );
        let old_sig = self.sign_domain(ROTATE_DOMAIN, &payload)?;
        let new_sig = next.sign_domain(ROTATE_DOMAIN, &payload)?;
        let proof = RotationProof {
            old_node_id: self.node_id.clone(),
            old_public_key_b64: self.public_key_b64.clone(),
            new_node_id: next.node_id.clone(),
            new_public_key_b64: next.public_key_b64.clone(),
            key_epoch: next_epoch,
            rotated_ms,
            old_sig_b64: b64_encode(&old_sig),
            new_sig_b64: b64_encode(&new_sig),
        };
        verify_rotation_proof(&proof)?;
        self.node_id = next.node_id;
        self.public_key_b64 = next.public_key_b64;
        self.pkcs8_b64 = next.pkcs8_b64;
        self.key_epoch = next_epoch;
        self.rotation_chain.push(proof.clone());
        Ok(proof)
    }

    pub fn latest_rotation(&self) -> Option<&RotationProof> {
        self.rotation_chain.last()
    }
}
