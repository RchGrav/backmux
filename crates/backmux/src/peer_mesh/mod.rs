//! Phase 2 authenticated peer mesh (`BM-50`).
//!
//! Provides per-node Ed25519 identity (`<store>/peers/identity.json`),
//! rotation proofs, TOFU / LAN-CA / pinned-SPKI trust & revocation roster
//! (`<store>/peers/roster.json`), the pure-core `BMPEER01` mutual handshake
//! (Ed25519 + ephemeral X25519 + HKDF-SHA256 + ChaCha20-Poly1305 with optional
//! TLS leaf SPKI channel binding), bounded async multiplexing across `Rpc`,
//! `Msg`, `Shell`, and `Tunnel` channels, and seamless `WSS <-> SSH` transports.
pub mod aliases;
pub mod cli;
pub mod handshake;
pub mod identity;
pub mod mux;
mod mux_proto;
pub mod relay;
pub mod roster;
pub mod session_pool;
pub mod tls;
pub mod transport_ssh;
pub mod transport_wss;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_hardening;
#[cfg(test)]
mod tests_lan_sync;

pub use identity::{node_id_from_pubkey, verify_domain, NodeIdentity, RotationProof};
pub use mux::{MuxChannel, MuxFrame, MuxHandle, ShellOutput};
pub use relay::{serve_incoming_mux, PortRelayHandle};
pub use roster::{
    ApprovedJoinCard, InviteBundle, JoinInviteRecord, PeerCapabilities, PeerRoster, PendingJoin,
    RevokedPeer, TlsTrustPolicy, TrustedPeer,
};
pub use transport_wss::{connect_peer, PeerDialMode};

/// Canonical current wall-clock timestamp in Unix milliseconds.
pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Encode bytes as lowercase hexadecimal.
pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Decode exact lowercase/uppercase hex string into a fixed 32-byte array.
pub(crate) fn hex_decode_32(s: &str) -> Result<[u8; 32], String> {
    let clean = s.trim().replace(':', "");
    if clean.len() != 64 || !clean.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("expected 64 hexadecimal characters (SHA-256 digest)".into());
    }
    let mut out = [0u8; 32];
    let bytes = clean.as_bytes();
    for i in 0..32 {
        let hi = hex_nibble(bytes[i * 2]).ok_or("invalid hex")?;
        let lo = hex_nibble(bytes[i * 2 + 1]).ok_or("invalid hex")?;
        out[i] = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Decode a standard base64 string into an exact 32-byte array.
pub(crate) fn b64_decode_32(s: &str) -> Result<[u8; 32], String> {
    use base64::Engine;
    let raw = base64::engine::general_purpose::STANDARD
        .decode(s.trim())
        .map_err(|e| format!("invalid base64: {e}"))?;
    raw.try_into()
        .map_err(|_| "expected exactly 32 decoded bytes".to_string())
}

/// Decode a standard base64 string into an exact 64-byte array.
pub(crate) fn b64_decode_64(s: &str) -> Result<[u8; 64], String> {
    use base64::Engine;
    let raw = base64::engine::general_purpose::STANDARD
        .decode(s.trim())
        .map_err(|e| format!("invalid base64: {e}"))?;
    raw.try_into()
        .map_err(|_| "expected exactly 64 decoded bytes".to_string())
}

/// Encode bytes using standard base64.
pub(crate) fn b64_encode(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Constant-time byte-slice equality comparison.
pub(crate) fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    std::hint::black_box(diff) == 0
}
