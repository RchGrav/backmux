//! Persistent peer trust, capability scopes, invite tokens, pending joins, and CRL.
//!
//! Stored at `<store_dir>/peers/roster.json` (`0600` atomic write) and guarded
//! across concurrent processes by `libc::flock(LOCK_EX)` on `roster.lock`.
use super::identity::{
    ensure_private_dir, node_id_from_pubkey, peers_dir, read_regular_file, sanitize_alias,
    verify_rotation_proof, write_atomic_0600, RotationProof,
};
use super::{b64_decode_32, ct_eq, hex_decode_32, hex_encode, now_ms};
use base64::Engine;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub const ROSTER_FILE: &str = "roster.json";
pub const ROSTER_LOCK: &str = "roster.lock";
pub const INVITE_PREFIX: &str = "bmjoin1:";
pub const MAX_PENDING_JOINS: usize = 64;
pub const MAX_INVITES: usize = 64;

/// Fine-grained authorization scopes granted to a trusted peer.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PeerCapabilities {
    #[serde(default)]
    pub todo_sync: bool,
    #[serde(default)]
    pub messaging: bool,
    #[serde(default)]
    pub shell_control: bool,
}

impl PeerCapabilities {
    pub fn default_member() -> Self {
        Self {
            todo_sync: true,
            messaging: true,
            shell_control: false,
        }
    }

    pub fn full_operator() -> Self {
        Self {
            todo_sync: true,
            messaging: true,
            shell_control: true,
        }
    }

    pub fn parse_csv(csv: &str) -> Result<Self, String> {
        let mut caps = Self::default();
        let mut any = false;
        for raw in csv.split(',') {
            let item = raw.trim().to_ascii_lowercase();
            if item.is_empty() {
                continue;
            }
            any = true;
            match item.as_str() {
                "todo_sync" | "todo" => caps.todo_sync = true,
                "messaging" | "msg" => caps.messaging = true,
                "shell_control" | "shell" => caps.shell_control = true,
                "all" => return Ok(Self::full_operator()),
                other => return Err(format!("unknown capability '{other}'")),
            }
        }
        if !any {
            return Ok(Self::default_member());
        }
        Ok(caps)
    }

    pub fn intersect(self, other: Self) -> Self {
        Self {
            todo_sync: self.todo_sync && other.todo_sync,
            messaging: self.messaging && other.messaging,
            shell_control: self.shell_control && other.shell_control,
        }
    }

    pub fn as_list(self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.todo_sync {
            out.push("todo_sync");
        }
        if self.messaging {
            out.push("messaging");
        }
        if self.shell_control {
            out.push("shell_control");
        }
        out
    }
}

/// TLS verification policy for outbound HTTPS/WSS connections to a peer.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum TlsTrustPolicy {
    SystemOrLanCa {
        #[serde(default)]
        ca_pem: Option<String>,
    },
    PinnedSpki {
        spki_sha256: String,
    },
}

impl Default for TlsTrustPolicy {
    fn default() -> Self {
        Self::SystemOrLanCa { ca_pem: None }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TrustedPeer {
    pub alias: String,
    pub node_id: String,
    pub public_key_b64: String,
    #[serde(default = "default_epoch")]
    pub key_epoch: u64,
    pub capabilities: PeerCapabilities,
    #[serde(default)]
    pub ssh_target: Option<String>,
    #[serde(default)]
    pub remote_cwd: Option<String>,
    #[serde(default)]
    pub wss_url: Option<String>,
    #[serde(default)]
    pub tls_trust: TlsTrustPolicy,
    pub added_ms: i64,
    #[serde(default)]
    pub last_seen_ms: i64,
}

fn default_epoch() -> u64 {
    1
}

/// Signed peer identity card returned on approved HTTPS/SSH enrollment.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApprovedJoinCard {
    pub node_id: String,
    pub alias: String,
    pub public_key_b64: String,
    pub key_epoch: u64,
    pub capabilities: PeerCapabilities,
    #[serde(default)]
    pub wss_url: Option<String>,
    #[serde(default)]
    pub lan_ca_pem: Option<String>,
    #[serde(default)]
    pub tls_spki_sha256: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingJoin {
    pub request_id: String,
    pub node_id: String,
    pub alias: String,
    pub public_key_b64: String,
    #[serde(default = "default_epoch")]
    pub key_epoch: u64,
    pub requested_capabilities: PeerCapabilities,
    #[serde(default)]
    pub wss_url: Option<String>,
    pub requested_ms: i64,
    pub sig_b64: String,
    #[serde(default)]
    pub approved_peer_card: Option<ApprovedJoinCard>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct RevokedPeer {
    pub node_id: String,
    pub public_key_b64: String,
    pub alias: String,
    pub revoked_ms: i64,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct JoinInviteRecord {
    pub invite_id: String,
    pub token_sha256: String,
    pub capabilities: PeerCapabilities,
    pub expires_ms: i64,
    #[serde(default)]
    pub alias_hint: Option<String>,
}

/// Self-contained URL-safe invite token (`bmjoin1:<base64url-json>`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct InviteBundle {
    pub url: String,
    pub server_node_id: String,
    pub server_alias: String,
    pub server_public_key_b64: String,
    pub token: String,
    #[serde(default)]
    pub tls_spki_sha256: Option<String>,
    #[serde(default)]
    pub lan_ca_pem: Option<String>,
    pub expires_ms: i64,
}

impl InviteBundle {
    pub fn encode(&self) -> Result<String, String> {
        let json = serde_json::to_vec(self).map_err(|e| format!("invite encode failed: {e}"))?;
        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json);
        Ok(format!("{INVITE_PREFIX}{b64}"))
    }

    pub fn decode(raw: &str) -> Result<Self, String> {
        let body = raw
            .trim()
            .strip_prefix(INVITE_PREFIX)
            .ok_or("invite bundle must start with 'bmjoin1:'")?;
        let json = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(body)
            .map_err(|e| format!("invalid invite bundle base64: {e}"))?;
        serde_json::from_slice(&json).map_err(|e| format!("invalid invite bundle JSON: {e}"))
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PeerRoster {
    #[serde(default)]
    pub trusted_peers: Vec<TrustedPeer>,
    #[serde(default)]
    pub pending_joins: Vec<PendingJoin>,
    #[serde(default)]
    pub revoked_peers: Vec<RevokedPeer>,
    #[serde(default)]
    pub invites: Vec<JoinInviteRecord>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    hex_encode(&h.finalize())
}

fn random_hex_16() -> Result<String, String> {
    let mut buf = [0u8; 16];
    SystemRandom::new()
        .fill(&mut buf)
        .map_err(|_| "CSPRNG failed".to_string())?;
    Ok(hex_encode(&buf))
}

fn random_token_b64() -> Result<String, String> {
    let mut buf = [0u8; 32];
    SystemRandom::new()
        .fill(&mut buf)
        .map_err(|_| "CSPRNG failed".to_string())?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf))
}

pub fn is_loopback_ws_url(url: &str) -> bool {
    let rest = url
        .trim()
        .strip_prefix("wss://")
        .or_else(|| url.trim().strip_prefix("ws://"))
        .or_else(|| url.trim().strip_prefix("https://"))
        .or_else(|| url.trim().strip_prefix("http://"))
        .unwrap_or(url.trim());
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = if let Some(after) = authority.strip_prefix('[') {
        after.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    matches!(
        host.to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "::1" | "0.0.0.0" | "::"
    )
}

impl PeerRoster {
    pub fn roster_path(store_dir: &Path) -> PathBuf {
        peers_dir(store_dir).join(ROSTER_FILE)
    }

    fn lock_path(store_dir: &Path) -> PathBuf {
        peers_dir(store_dir).join(ROSTER_LOCK)
    }

    pub fn load(store_dir: &Path) -> Result<Self, String> {
        let path = Self::roster_path(store_dir);
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = read_regular_file(&path, 4 * 1024 * 1024)?;
        serde_json::from_slice(&raw)
            .map_err(|e| format!("corrupt peer roster {}: {e}", path.display()))
    }

    pub fn save(&self, store_dir: &Path) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|e| format!("cannot encode peer roster: {e}"))?;
        write_atomic_0600(&Self::roster_path(store_dir), &bytes)
    }

    /// Execute `f` with an exclusive advisory file lock over `roster.json`.
    pub fn with_lock<T>(
        store_dir: &Path,
        f: impl FnOnce(&mut PeerRoster) -> Result<(T, bool), String>,
    ) -> Result<T, String> {
        ensure_private_dir(&peers_dir(store_dir))?;
        let lock_file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(Self::lock_path(store_dir))
            .map_err(|e| format!("cannot open roster lock: {e}"))?;
        let rc = unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX) };
        if rc != 0 {
            return Err("cannot acquire peer roster lock".into());
        }
        let mut roster = Self::load(store_dir)?;
        let res = f(&mut roster);
        let out = match res {
            Ok((val, dirty)) => {
                if dirty {
                    roster.save(store_dir)?;
                }
                Ok(val)
            }
            Err(e) => Err(e),
        };
        unsafe {
            let _ = libc::flock(lock_file.as_raw_fd(), libc::LOCK_UN);
        }
        out
    }

    pub fn is_revoked(&self, id_or_pubkey: &str) -> bool {
        let needle = id_or_pubkey.trim();
        self.revoked_peers
            .iter()
            .any(|r| r.node_id == needle || r.public_key_b64 == needle)
    }

    pub fn resolve_trusted(&self, id_or_alias: &str) -> Option<&TrustedPeer> {
        let needle = id_or_alias.trim();
        self.trusted_peers
            .iter()
            .find(|p| p.node_id == needle || p.alias.eq_ignore_ascii_case(needle))
    }

    pub fn resolve_trusted_mut(&mut self, id_or_alias: &str) -> Option<&mut TrustedPeer> {
        let needle = id_or_alias.trim();
        self.trusted_peers
            .iter_mut()
            .find(|p| p.node_id == needle || p.alias.eq_ignore_ascii_case(needle))
    }

    pub fn upsert_trusted(&mut self, mut peer: TrustedPeer) -> Result<(), String> {
        let pub_bytes = b64_decode_32(&peer.public_key_b64)?;
        if node_id_from_pubkey(&pub_bytes) != peer.node_id {
            return Err("trusted peer node_id does not match public key".into());
        }
        if self.is_revoked(&peer.node_id) || self.is_revoked(&peer.public_key_b64) {
            return Err(format!("peer {} is revoked", peer.node_id));
        }
        peer.alias = {
            let s = sanitize_alias(&peer.alias);
            if s.is_empty() { peer.node_id[..12].to_string() } else { s }
        };
        if let Some(existing) = self.trusted_peers.iter_mut().find(|p| p.node_id == peer.node_id) {
            existing.alias = peer.alias;
            existing.public_key_b64 = peer.public_key_b64;
            existing.key_epoch = existing.key_epoch.max(peer.key_epoch);
            existing.capabilities = peer.capabilities;
            if peer.ssh_target.is_some() {
                existing.ssh_target = peer.ssh_target;
            }
            if peer.remote_cwd.is_some() {
                existing.remote_cwd = peer.remote_cwd;
            }
            if let Some(new_u) = peer.wss_url {
                let keep_existing = existing
                    .wss_url
                    .as_deref()
                    .is_some_and(|old| !is_loopback_ws_url(old) && is_loopback_ws_url(&new_u));
                if !keep_existing {
                    existing.wss_url = Some(new_u);
                }
            }
            if !matches!(peer.tls_trust, TlsTrustPolicy::SystemOrLanCa { ca_pem: None }) {
                existing.tls_trust = peer.tls_trust;
            }
            existing.last_seen_ms = existing.last_seen_ms.max(peer.last_seen_ms);
            return Ok(());
        }
        self.trusted_peers.push(peer);
        Ok(())
    }

    /// Verify a dual-signed `RotationProof` and atomically advance a trusted peer entry.
    pub fn apply_verified_rotation(&mut self, proof: &RotationProof) -> Result<(), String> {
        verify_rotation_proof(proof)?;
        if self.is_revoked(&proof.old_node_id) || self.is_revoked(&proof.new_node_id) {
            return Err("cannot rotate a revoked peer identity".into());
        }
        let Some(peer) = self
            .trusted_peers
            .iter_mut()
            .find(|p| p.node_id == proof.old_node_id)
        else {
            return Err("rotation old_node_id is not trusted".into());
        };
        if peer.public_key_b64 != proof.old_public_key_b64 {
            return Err("rotation old public key mismatch".into());
        }
        if proof.key_epoch <= peer.key_epoch {
            return Err("rotation key_epoch must advance".into());
        }
        peer.node_id = proof.new_node_id.clone();
        peer.public_key_b64 = proof.new_public_key_b64.clone();
        peer.key_epoch = proof.key_epoch;
        peer.last_seen_ms = now_ms();
        Ok(())
    }

    pub fn mint_invite(
        &mut self,
        caps: PeerCapabilities,
        ttl_secs: u64,
        alias_hint: Option<String>,
        now_ms: i64,
    ) -> Result<(JoinInviteRecord, String), String> {
        self.invites.retain(|i| i.expires_ms > now_ms);
        if self.invites.len() >= MAX_INVITES {
            self.invites.remove(0);
        }
        let token = random_token_b64()?;
        let rec = JoinInviteRecord {
            invite_id: random_hex_16()?,
            token_sha256: sha256_hex(token.as_bytes()),
            capabilities: caps,
            expires_ms: now_ms.saturating_add((ttl_secs.clamp(30, 86_400) as i64) * 1000),
            alias_hint: alias_hint.map(|s| sanitize_alias(&s)).filter(|s| !s.is_empty()),
        };
        self.invites.push(rec.clone());
        Ok((rec, token))
    }

    /// Consume a matching non-expired single-use invite token (constant-time digest compare).
    pub fn consume_invite(&mut self, token: &str, now_ms: i64) -> Option<JoinInviteRecord> {
        self.invites.retain(|i| i.expires_ms > now_ms);
        let got_digest = Sha256::digest(token.trim().as_bytes());
        let idx = self.invites.iter().position(|inv| {
            hex_decode_32(&inv.token_sha256)
                .is_ok_and(|want| ct_eq(&want, &got_digest))
        })?;
        Some(self.invites.remove(idx))
    }

    pub fn enqueue_pending_join(&mut self, mut req: PendingJoin) -> Result<PendingJoin, String> {
        if self.is_revoked(&req.node_id) || self.is_revoked(&req.public_key_b64) {
            return Err("peer is revoked".into());
        }
        if self.pending_joins.len() >= MAX_PENDING_JOINS {
            return Err("pending join queue is full (max 64)".into());
        }
        if let Some(existing) = self
            .pending_joins
            .iter()
            .find(|p| p.node_id == req.node_id && p.approved_peer_card.is_none())
        {
            return Ok(existing.clone());
        }
        req.request_id = random_hex_16()?;
        req.alias = sanitize_alias(&req.alias);
        if req.alias.is_empty() {
            req.alias = req.node_id[..12].to_string();
        }
        req.approved_peer_card = None;
        self.pending_joins.push(req.clone());
        Ok(req)
    }

    pub fn approve_pending(
        &mut self,
        request_id_or_node: &str,
        grant_caps: Option<PeerCapabilities>,
        local_card: ApprovedJoinCard,
        now_ms: i64,
    ) -> Result<TrustedPeer, String> {
        let needle = request_id_or_node.trim();
        let idx = self
            .pending_joins
            .iter()
            .position(|p| p.request_id == needle || p.node_id == needle || p.alias == needle)
            .ok_or_else(|| format!("no pending join matching '{needle}'"))?;
        let req = &mut self.pending_joins[idx];
        let caps = grant_caps.unwrap_or(req.requested_capabilities);
        let trusted = TrustedPeer {
            alias: req.alias.clone(),
            node_id: req.node_id.clone(),
            public_key_b64: req.public_key_b64.clone(),
            key_epoch: req.key_epoch,
            capabilities: caps,
            ssh_target: None,
            remote_cwd: None,
            wss_url: req.wss_url.clone(),
            tls_trust: TlsTrustPolicy::default(),
            added_ms: now_ms,
            last_seen_ms: now_ms,
        };
        let mut card = local_card;
        card.capabilities = caps;
        req.approved_peer_card = Some(card);
        self.upsert_trusted(trusted.clone())?;
        Ok(trusted)
    }

    pub fn revoke_peer(
        &mut self,
        id_or_alias: &str,
        reason: &str,
        now_ms: i64,
    ) -> Result<RevokedPeer, String> {
        let needle = id_or_alias.trim();
        let idx = self
            .trusted_peers
            .iter()
            .position(|p| p.node_id == needle || p.alias.eq_ignore_ascii_case(needle))
            .ok_or_else(|| format!("no trusted peer matching '{needle}'"))?;
        let removed = self.trusted_peers.remove(idx);
        let rev = RevokedPeer {
            node_id: removed.node_id,
            public_key_b64: removed.public_key_b64,
            alias: removed.alias,
            revoked_ms: now_ms,
            reason: reason.trim().to_string(),
        };
        if !self.revoked_peers.iter().any(|r| r.node_id == rev.node_id) {
            self.revoked_peers.push(rev.clone());
        }
        Ok(rev)
    }
}
