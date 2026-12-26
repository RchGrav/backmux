//! Pure-core `BMPEER01` mutual authentication & ChaCha20-Poly1305 session cipher.
//!
//! Zero async or network I/O lives in this module so unit tests exercise every
//! valid, rotated, revoked, unknown, channel-binding-mismatch, replayed, and
//! tampered path deterministically.
use super::identity::{node_id_from_pubkey, verify_domain, NodeIdentity, RotationProof};
use super::roster::{PeerCapabilities, PeerRoster};
use super::{b64_decode_32, b64_decode_64, b64_encode, ct_eq, hex_decode_32, hex_encode, now_ms};
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce};
use hkdf::Hkdf;
use ring::agreement::{agree_ephemeral, EphemeralPrivateKey, UnparsedPublicKey, X25519};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub const PROTO_ID: &str = "BMPEER01";
pub const CLIENT_HELLO_DOMAIN: &str = "BMPEER01-CLIENT-HELLO";
pub const SERVER_HELLO_DOMAIN: &str = "BMPEER01-SERVER-HELLO";
pub const MAX_MUX_PAYLOAD: usize = 4 * 1024 * 1024;
pub const FRAME_HEADER_LEN: usize = 14; // seq(8) + channel(1) + flags(1) + stream_id(4)
const POLY1305_TAG_LEN: usize = 16;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ClientHello {
    pub proto: String,
    pub node_id: String,
    pub alias: String,
    pub public_key_b64: String,
    pub key_epoch: u64,
    pub x25519_pub_b64: String,
    pub nonce_b64: String,
    pub timestamp_ms: i64,
    #[serde(default)]
    pub tls_spki_sha256: Option<String>,
    #[serde(default)]
    pub rotation: Option<RotationProof>,
    pub sig_b64: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ServerHello {
    pub proto: String,
    pub node_id: String,
    pub alias: String,
    pub public_key_b64: String,
    pub key_epoch: u64,
    pub x25519_pub_b64: String,
    pub nonce_b64: String,
    pub granted_capabilities: PeerCapabilities,
    #[serde(default)]
    pub rotation: Option<RotationProof>,
    pub sig_b64: String,
}

/// Completed authenticated session metadata returned by the handshake.
#[derive(Clone, Debug)]
pub struct SessionInfo {
    pub peer_node_id: String,
    pub peer_alias: String,
    pub granted_capabilities: PeerCapabilities,
    pub rotation_applied: bool,
}

/// Stateful directional ChaCha20-Poly1305 cipher with strict monotonic sequence numbers.
pub struct SessionCipher {
    tx_cipher: ChaCha20Poly1305,
    rx_cipher: ChaCha20Poly1305,
    tx_seq: u64,
    rx_seq: u64,
}

impl SessionCipher {
    fn from_keys(tx_key: [u8; 32], rx_key: [u8; 32]) -> Self {
        Self {
            tx_cipher: ChaCha20Poly1305::new((&tx_key).into()),
            rx_cipher: ChaCha20Poly1305::new((&rx_key).into()),
            tx_seq: 0,
            rx_seq: 0,
        }
    }

    fn nonce_from_seq(seq: u64) -> [u8; 12] {
        let mut n = [0u8; 12];
        n[4..12].copy_from_slice(&seq.to_be_bytes());
        n
    }

    /// Seal one frame into `[seq:8][channel:1][flags:1][stream_id:4][ct+tag]`.
    pub fn seal(
        &mut self,
        channel: u8,
        flags: u8,
        stream_id: u32,
        plaintext: &[u8],
    ) -> Result<Vec<u8>, String> {
        if plaintext.len() > MAX_MUX_PAYLOAD {
            return Err("mux payload exceeds 4 MiB limit".into());
        }
        let seq = self.tx_seq;
        self.tx_seq = self
            .tx_seq
            .checked_add(1)
            .ok_or("session tx sequence exhausted")?;
        let mut hdr = [0u8; FRAME_HEADER_LEN];
        hdr[0..8].copy_from_slice(&seq.to_be_bytes());
        hdr[8] = channel;
        hdr[9] = flags;
        hdr[10..14].copy_from_slice(&stream_id.to_be_bytes());
        let nonce_bytes = Self::nonce_from_seq(seq);
        let ct = self
            .tx_cipher
            .encrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: plaintext,
                    aad: &hdr,
                },
            )
            .map_err(|_| "AEAD encrypt failed".to_string())?;
        let mut out = Vec::with_capacity(FRAME_HEADER_LEN + ct.len());
        out.extend_from_slice(&hdr);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    /// Decrypt and validate one encrypted packet, rejecting replay/reorder/tampering.
    pub fn open(&mut self, packet: &[u8]) -> Result<(u8, u8, u32, Vec<u8>), String> {
        if packet.len() < FRAME_HEADER_LEN + POLY1305_TAG_LEN {
            return Err("mux packet too short".into());
        }
        if packet.len() > FRAME_HEADER_LEN + MAX_MUX_PAYLOAD + POLY1305_TAG_LEN {
            return Err("mux packet exceeds maximum size".into());
        }
        let hdr = &packet[..FRAME_HEADER_LEN];
        let seq = u64::from_be_bytes(hdr[0..8].try_into().unwrap());
        if seq != self.rx_seq {
            return Err(format!(
                "mux replay/reorder detected: got seq {seq}, expected {}",
                self.rx_seq
            ));
        }
        let nonce_bytes = Self::nonce_from_seq(seq);
        let pt = self
            .rx_cipher
            .decrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: &packet[FRAME_HEADER_LEN..],
                    aad: hdr,
                },
            )
            .map_err(|_| "AEAD decrypt/auth failed".to_string())?;
        self.rx_seq = self
            .rx_seq
            .checked_add(1)
            .ok_or("session rx sequence exhausted")?;
        Ok((hdr[8], hdr[9], u32::from_be_bytes(hdr[10..14].try_into().unwrap()), pt))
    }
}

fn client_hello_payload(h: &ClientHello) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "proto": h.proto,
        "node_id": h.node_id,
        "alias": h.alias,
        "public_key_b64": h.public_key_b64,
        "key_epoch": h.key_epoch,
        "x25519_pub_b64": h.x25519_pub_b64,
        "nonce_b64": h.nonce_b64,
        "timestamp_ms": h.timestamp_ms,
        "tls_spki_sha256": h.tls_spki_sha256,
        "rotation": h.rotation,
    }))
    .expect("client hello serialization")
}

fn server_hello_payload(client_hello_hash: &[u8; 32], h: &ServerHello) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "client_hello_sha256": hex_encode(client_hello_hash),
        "proto": h.proto,
        "node_id": h.node_id,
        "alias": h.alias,
        "public_key_b64": h.public_key_b64,
        "key_epoch": h.key_epoch,
        "x25519_pub_b64": h.x25519_pub_b64,
        "nonce_b64": h.nonce_b64,
        "granted_capabilities": h.granted_capabilities,
        "rotation": h.rotation,
    }))
    .expect("server hello serialization")
}

type SessionKeyPair = (Zeroizing<[u8; 32]>, Zeroizing<[u8; 32]>);

fn derive_session_keys(
    shared_secret: &[u8],
    client_hello_bytes: &[u8],
    server_hello_bytes: &[u8],
) -> Result<SessionKeyPair, String> {
    let mut h = Sha256::new();
    h.update(b"BMPEER01-TRANSCRIPT\0");
    h.update(client_hello_bytes);
    h.update(server_hello_bytes);
    let transcript = h.finalize();
    let hk = Hkdf::<Sha256>::new(Some(&transcript), shared_secret);
    let mut c2s = Zeroizing::new([0u8; 32]);
    let mut s2c = Zeroizing::new([0u8; 32]);
    hk.expand(b"BMPEER01-C2S-KEY", &mut *c2s)
        .map_err(|_| "HKDF C2S expand failed")?;
    hk.expand(b"BMPEER01-S2C-KEY", &mut *s2c)
        .map_err(|_| "HKDF S2C expand failed")?;
    Ok((c2s, s2c))
}

fn gen_x25519_and_nonce() -> Result<(EphemeralPrivateKey, [u8; 32], [u8; 32]), String> {
    let rng = SystemRandom::new();
    let priv_key = EphemeralPrivateKey::generate(&X25519, &rng)
        .map_err(|_| "X25519 keygen failed".to_string())?;
    let pub_key = priv_key
        .compute_public_key()
        .map_err(|_| "X25519 pubkey failed".to_string())?;
    let pub_bytes: [u8; 32] = pub_key
        .as_ref()
        .try_into()
        .map_err(|_| "X25519 pubkey size mismatch")?;
    let mut nonce = [0u8; 32];
    rng.fill(&mut nonce).map_err(|_| "CSPRNG failed".to_string())?;
    Ok((priv_key, pub_bytes, nonce))
}

/// Client-side `BMPEER01` handshake state waiting for `ServerHello`.
pub struct InitiatorState {
    x25519_priv: EphemeralPrivateKey,
    client_hello_bytes: Vec<u8>,
    expected_peer_node_id: String,
}

impl InitiatorState {
    pub fn start(
        identity: &NodeIdentity,
        expected_peer_node_id: &str,
        tls_spki_sha256: Option<[u8; 32]>,
    ) -> Result<(Self, Vec<u8>), String> {
        let (x25519_priv, x25519_pub, nonce) = gen_x25519_and_nonce()?;
        let mut hello = ClientHello {
            proto: PROTO_ID.to_string(),
            node_id: identity.node_id.clone(),
            alias: identity.alias.clone(),
            public_key_b64: identity.public_key_b64.clone(),
            key_epoch: identity.key_epoch,
            x25519_pub_b64: b64_encode(&x25519_pub),
            nonce_b64: b64_encode(&nonce),
            timestamp_ms: now_ms(),
            tls_spki_sha256: tls_spki_sha256.map(|d| hex_encode(&d)),
            rotation: identity.latest_rotation().cloned(),
            sig_b64: String::new(),
        };
        let sig = identity.sign_domain(CLIENT_HELLO_DOMAIN, &client_hello_payload(&hello))?;
        hello.sig_b64 = b64_encode(&sig);
        let bytes = serde_json::to_vec(&hello).map_err(|e| format!("encode ClientHello: {e}"))?;
        Ok((
            Self {
                x25519_priv,
                client_hello_bytes: bytes.clone(),
                expected_peer_node_id: expected_peer_node_id.to_string(),
            },
            bytes,
        ))
    }

    pub fn finish(
        self,
        roster: &mut PeerRoster,
        server_hello_bytes: &[u8],
    ) -> Result<(SessionCipher, SessionInfo), String> {
        let server: ServerHello = serde_json::from_slice(server_hello_bytes)
            .map_err(|e| format!("invalid ServerHello: {e}"))?;
        if server.proto != PROTO_ID {
            return Err("unexpected peer protocol version".into());
        }
        let server_pub = b64_decode_32(&server.public_key_b64)?;
        if node_id_from_pubkey(&server_pub) != server.node_id {
            return Err("ServerHello node_id does not match public key".into());
        }
        if roster.is_revoked(&server.node_id) || roster.is_revoked(&server.public_key_b64) {
            return Err("server peer identity is revoked".into());
        }
        let mut rotation_applied = false;
        if server.node_id != self.expected_peer_node_id {
            let Some(rot) = server.rotation.as_ref() else {
                return Err("ServerHello node_id mismatch (unexpected peer)".into());
            };
            if rot.old_node_id != self.expected_peer_node_id || rot.new_node_id != server.node_id {
                return Err("ServerHello rotation does not match expected peer".into());
            }
            roster.apply_verified_rotation(rot)?;
            rotation_applied = true;
        } else if !roster.trusted_peers.iter().any(|p| p.node_id == server.node_id) {
            return Err("server peer is not in trusted roster".into());
        }
        let ch_hash: [u8; 32] = Sha256::digest(&self.client_hello_bytes).into();
        let sig = b64_decode_64(&server.sig_b64)?;
        verify_domain(
            &server_pub,
            SERVER_HELLO_DOMAIN,
            &server_hello_payload(&ch_hash, &server),
            &sig,
        )?;
        let peer_x = b64_decode_32(&server.x25519_pub_b64)?;
        let shared = agree_ephemeral(
            self.x25519_priv,
            &UnparsedPublicKey::new(&X25519, &peer_x),
            |ss| Zeroizing::new(ss.to_vec()),
        )
        .map_err(|_| "X25519 key agreement failed".to_string())?;
        let (c2s, s2c) = derive_session_keys(&shared, &self.client_hello_bytes, server_hello_bytes)?;
        let cipher = SessionCipher::from_keys(*c2s, *s2c);
        Ok((
            cipher,
            SessionInfo {
                peer_node_id: server.node_id,
                peer_alias: server.alias,
                granted_capabilities: server.granted_capabilities,
                rotation_applied,
            },
        ))
    }
}

/// Server-side `BMPEER01` handshake responder.
pub fn respond_handshake(
    identity: &NodeIdentity,
    roster: &mut PeerRoster,
    client_hello_bytes: &[u8],
    expected_server_tls_spki_sha256: Option<[u8; 32]>,
) -> Result<(Vec<u8>, SessionCipher, SessionInfo), String> {
    let client: ClientHello = serde_json::from_slice(client_hello_bytes)
        .map_err(|e| format!("invalid ClientHello: {e}"))?;
    if client.proto != PROTO_ID {
        return Err("unexpected peer protocol version".into());
    }
    let client_pub = b64_decode_32(&client.public_key_b64)?;
    if node_id_from_pubkey(&client_pub) != client.node_id {
        return Err("ClientHello node_id does not match public key".into());
    }
    let sig = b64_decode_64(&client.sig_b64)?;
    verify_domain(
        &client_pub,
        CLIENT_HELLO_DOMAIN,
        &client_hello_payload(&client),
        &sig,
    )?;
    if roster.is_revoked(&client.node_id) || roster.is_revoked(&client.public_key_b64) {
        return Err("client peer identity is revoked".into());
    }
    let mut rotation_applied = false;
    if let Some(rot) = client.rotation.as_ref() {
        if roster.is_revoked(&rot.old_node_id) || roster.is_revoked(&rot.old_public_key_b64) {
            return Err("client previous identity is revoked".into());
        }
        if rot.new_node_id == client.node_id
            && roster.trusted_peers.iter().any(|p| p.node_id == rot.old_node_id)
        {
            roster.apply_verified_rotation(rot)?;
            rotation_applied = true;
        }
    }
    let Some(peer) = roster.trusted_peers.iter().find(|p| p.node_id == client.node_id) else {
        return Err("client peer is not trusted".into());
    };
    let granted = peer.capabilities;
    let peer_alias = peer.alias.clone();
    if let Some(expected_spki) = expected_server_tls_spki_sha256 {
        let Some(claimed_hex) = client.tls_spki_sha256.as_deref() else {
            return Err("missing TLS SPKI channel binding in ClientHello".into());
        };
        let claimed = hex_decode_32(claimed_hex)?;
        if !ct_eq(&expected_spki, &claimed) {
            return Err("TLS SPKI channel binding mismatch".into());
        }
    }
    let (x25519_priv, x25519_pub, nonce) = gen_x25519_and_nonce()?;
    let mut server = ServerHello {
        proto: PROTO_ID.to_string(),
        node_id: identity.node_id.clone(),
        alias: identity.alias.clone(),
        public_key_b64: identity.public_key_b64.clone(),
        key_epoch: identity.key_epoch,
        x25519_pub_b64: b64_encode(&x25519_pub),
        nonce_b64: b64_encode(&nonce),
        granted_capabilities: granted,
        rotation: identity.latest_rotation().cloned(),
        sig_b64: String::new(),
    };
    let ch_hash: [u8; 32] = Sha256::digest(client_hello_bytes).into();
    let ssig = identity.sign_domain(
        SERVER_HELLO_DOMAIN,
        &server_hello_payload(&ch_hash, &server),
    )?;
    server.sig_b64 = b64_encode(&ssig);
    let server_bytes = serde_json::to_vec(&server).map_err(|e| format!("encode ServerHello: {e}"))?;
    let peer_x = b64_decode_32(&client.x25519_pub_b64)?;
    let shared = agree_ephemeral(
        x25519_priv,
        &UnparsedPublicKey::new(&X25519, &peer_x),
        |ss| Zeroizing::new(ss.to_vec()),
    )
    .map_err(|_| "X25519 key agreement failed".to_string())?;
    let (c2s, s2c) = derive_session_keys(&shared, client_hello_bytes, &server_bytes)?;
    // Server transmits with s2c and receives with c2s.
    let cipher = SessionCipher::from_keys(*s2c, *c2s);
    Ok((
        server_bytes,
        cipher,
        SessionInfo {
            peer_node_id: client.node_id,
            peer_alias,
            granted_capabilities: granted,
            rotation_applied,
        },
    ))
}
