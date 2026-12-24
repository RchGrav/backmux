//! FIDO2 / WebAuthn registration and assertion verification (`ES256` & `RS256`)
//! using minimal safe CBOR parsing and `ring::signature` (ASN.1 DER for `ES256`).
use super::auth_config::WebAuthnCred;
use super::spake2p::{hex, unhex};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rand::RngCore;
use ring::signature::{self, UnparsedPublicKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const CHALLENGE_TTL: Duration = Duration::from_secs(120);
const MAX_CHALLENGES: usize = 128;

pub struct WebAuthnChallenge {
    pub kind: &'static str, // "create" | "get"
    pub rp_id: String,
    pub label: String,
    pub expires_at: Instant,
}

#[derive(Default)]
pub struct WebAuthnHub {
    challenges: Mutex<HashMap<String, WebAuthnChallenge>>,
}

impl WebAuthnHub {
    pub fn issue(&self, kind: &'static str, rp_id: String, label: String) -> String {
        let mut bytes = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut bytes);
        let challenge = URL_SAFE_NO_PAD.encode(bytes);
        let mut map = self.challenges.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        map.retain(|_, v| v.expires_at > now);
        while map.len() >= MAX_CHALLENGES {
            if let Some(k) = map.keys().next().cloned() {
                map.remove(&k);
            } else {
                break;
            }
        }
        map.insert(
            challenge.clone(),
            WebAuthnChallenge {
                kind,
                rp_id,
                label,
                expires_at: now + CHALLENGE_TTL,
            },
        );
        challenge
    }

    pub fn take(&self, challenge: &str, expected_kind: &str) -> Result<WebAuthnChallenge, String> {
        let mut map = self.challenges.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        map.retain(|_, v| v.expires_at > now);
        let ch = map
            .remove(challenge)
            .ok_or_else(|| "Unknown or expired WebAuthn challenge.".to_string())?;
        if ch.kind != expected_kind {
            return Err("WebAuthn challenge kind mismatch.".into());
        }
        Ok(ch)
    }
}

/// Verify a `navigator.credentials.create()` response and return the stored credential.
pub fn verify_registration(
    hub: &WebAuthnHub,
    challenge_b64: &str,
    client_data_b64: &str,
    attestation_obj_b64: &str,
    label_override: Option<&str>,
) -> Result<WebAuthnCred, String> {
    let ch = hub.take(challenge_b64, "create")?;
    let client_data_raw = URL_SAFE_NO_PAD
        .decode(client_data_b64.trim())
        .map_err(|_| "Invalid clientDataJSON base64url.")?;
    verify_client_data(&client_data_raw, "webauthn.create", challenge_b64, &ch.rp_id)?;

    let att_raw = URL_SAFE_NO_PAD
        .decode(attestation_obj_b64.trim())
        .map_err(|_| "Invalid attestationObject base64url.")?;
    let att_val = decode_cbor(&att_raw)?;
    let auth_data = att_val
        .map_get_text("authData")
        .and_then(CborVal::as_bytes)
        .ok_or("attestationObject missing authData.")?;
    if auth_data.len() < 55 {
        return Err("Truncated authenticatorData.".into());
    }
    let expected_hash: [u8; 32] = Sha256::digest(ch.rp_id.as_bytes()).into();
    if auth_data[0..32] != expected_hash {
        return Err("WebAuthn rpIdHash mismatch.".into());
    }
    let flags = auth_data[32];
    if (flags & 0x01) == 0 {
        return Err("Authenticator user-present (UP) flag not set.".into());
    }
    if (flags & 0x40) == 0 {
        return Err("Attested credential data (AT) flag not set.".into());
    }
    let sign_count = u32::from_be_bytes(auth_data[33..37].try_into().unwrap());
    let cred_len = u16::from_be_bytes(auth_data[53..55].try_into().unwrap()) as usize;
    let cred_end = 55 + cred_len;
    if auth_data.len() <= cred_end {
        return Err("Truncated credentialId in authData.".into());
    }
    let cred_id = &auth_data[55..cred_end];
    let cose_val = decode_cbor(&auth_data[cred_end..])?;
    let (cose_alg, public_key_hex) = extract_cose_pubkey(&cose_val)?;
    let label = label_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&ch.label)
        .to_string();
    Ok(WebAuthnCred {
        id_b64url: URL_SAFE_NO_PAD.encode(cred_id),
        label,
        cose_alg,
        public_key_hex,
        sign_count,
        created_unix: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(),
    })
}

/// Verify a `navigator.credentials.get()` assertion and return `(cred_id, new_sign_count)`.
pub fn verify_assertion(
    hub: &WebAuthnHub,
    creds: &[WebAuthnCred],
    challenge_b64: &str,
    cred_id_b64: &str,
    client_data_b64: &str,
    auth_data_b64: &str,
    sig_b64: &str,
) -> Result<(String, u32), String> {
    let ch = hub.take(challenge_b64, "get")?;
    let cred = creds
        .iter()
        .find(|c| c.id_b64url == cred_id_b64.trim())
        .ok_or_else(|| "Unknown passkey credential.".to_string())?;
    let client_data_raw = URL_SAFE_NO_PAD
        .decode(client_data_b64.trim())
        .map_err(|_| "Invalid clientDataJSON base64url.")?;
    verify_client_data(&client_data_raw, "webauthn.get", challenge_b64, &ch.rp_id)?;

    let auth_data = URL_SAFE_NO_PAD
        .decode(auth_data_b64.trim())
        .map_err(|_| "Invalid authenticatorData base64url.")?;
    if auth_data.len() < 37 {
        return Err("Truncated authenticatorData.".into());
    }
    let expected_hash: [u8; 32] = Sha256::digest(ch.rp_id.as_bytes()).into();
    if auth_data[0..32] != expected_hash {
        return Err("WebAuthn rpIdHash mismatch.".into());
    }
    if (auth_data[32] & 0x01) == 0 {
        return Err("Authenticator user-present (UP) flag not set.".into());
    }
    let new_count = u32::from_be_bytes(auth_data[33..37].try_into().unwrap());
    if (cred.sign_count > 0 || new_count > 0) && new_count <= cred.sign_count {
        return Err("WebAuthn signCount rollback detected (possible cloned authenticator).".into());
    }
    let sig = URL_SAFE_NO_PAD
        .decode(sig_b64.trim())
        .map_err(|_| "Invalid signature base64url.")?;
    let mut signed = Vec::with_capacity(auth_data.len() + 32);
    signed.extend_from_slice(&auth_data);
    signed.extend_from_slice(&Sha256::digest(&client_data_raw));

    match cred.cose_alg {
        -7 => {
            let pk = unhex(&cred.public_key_hex).ok_or("Corrupt ES256 public key.")?;
            UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_ASN1, pk)
                .verify(&signed, &sig)
                .map_err(|_| "Passkey ES256 signature verification failed.".to_string())?;
        }
        -257 => {
            let pk_bytes = unhex(&cred.public_key_hex).ok_or("Corrupt RS256 public key.")?;
            let pk_doc: Value = serde_json::from_slice(&pk_bytes).map_err(|_| "Corrupt RS256 key JSON.")?;
            let n = URL_SAFE_NO_PAD.decode(pk_doc["n"].as_str().unwrap_or("")).map_err(|_| "Bad RSA n.")?;
            let e = URL_SAFE_NO_PAD.decode(pk_doc["e"].as_str().unwrap_or("")).map_err(|_| "Bad RSA e.")?;
            signature::RsaPublicKeyComponents { n: &n, e: &e }
                .verify(&signature::RSA_PKCS1_2048_8192_SHA256, &signed, &sig)
                .map_err(|_| "Passkey RS256 signature verification failed.".to_string())?;
        }
        other => return Err(format!("Unsupported COSE algorithm {other}.")),
    }
    Ok((cred.id_b64url.clone(), new_count))
}

fn verify_client_data(raw: &[u8], expected_type: &str, expected_challenge: &str, rp_id: &str) -> Result<(), String> {
    let doc: Value = serde_json::from_slice(raw).map_err(|_| "Malformed clientDataJSON.")?;
    if doc["type"].as_str() != Some(expected_type) {
        return Err("WebAuthn clientDataJSON type mismatch.".into());
    }
    if doc["challenge"].as_str() != Some(expected_challenge) {
        return Err("WebAuthn challenge mismatch.".into());
    }
    let origin = doc["origin"].as_str().ok_or("Missing origin in clientDataJSON.")?;
    let host = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))
        .map(|s| s.split('/').next().unwrap_or(s))
        .map(super::auth::extract_host_only)
        .unwrap_or("");
    if !host.eq_ignore_ascii_case(rp_id) && !host.ends_with(&format!(".{rp_id}")) {
        return Err("WebAuthn origin does not match relying party ID.".into());
    }
    Ok(())
}

fn extract_cose_pubkey(val: &CborVal) -> Result<(i32, String), String> {
    let kty = val.map_get_int(1).and_then(CborVal::as_int).ok_or("COSE key missing kty.")?;
    let alg = val.map_get_int(3).and_then(CborVal::as_int).ok_or("COSE key missing alg.")? as i32;
    match (kty, alg) {
        (2, -7) => {
            let x = val.map_get_int(-2).and_then(CborVal::as_bytes).ok_or("COSE EC2 missing x.")?;
            let y = val.map_get_int(-3).and_then(CborVal::as_bytes).ok_or("COSE EC2 missing y.")?;
            if x.len() != 32 || y.len() != 32 {
                return Err("Invalid EC2 P-256 coordinate length.".into());
            }
            let mut pk = Vec::with_capacity(65);
            pk.push(0x04);
            pk.extend_from_slice(x);
            pk.extend_from_slice(y);
            Ok((-7, hex(&pk)))
        }
        (3, -257) => {
            let n = val.map_get_int(-1).and_then(CborVal::as_bytes).ok_or("COSE RSA missing n.")?;
            let e = val.map_get_int(-2).and_then(CborVal::as_bytes).ok_or("COSE RSA missing e.")?;
            let encoded = json!({
                "n": URL_SAFE_NO_PAD.encode(n),
                "e": URL_SAFE_NO_PAD.encode(e),
            });
            Ok((-257, hex(encoded.to_string().as_bytes())))
        }
        _ => Err(format!("Unsupported COSE key (kty={kty}, alg={alg}).")),
    }
}

// --- Minimal bounded CBOR decoder (major types 0..5) ---
#[derive(Debug)]
enum CborVal {
    Int(i64),
    Bytes(Vec<u8>),
    Text(String),
    Array,
    Map(Vec<(CborVal, CborVal)>),
    Other,
}

impl CborVal {
    fn as_int(&self) -> Option<i64> { match self { Self::Int(v) => Some(*v), _ => None } }
    fn as_bytes(&self) -> Option<&[u8]> { match self { Self::Bytes(b) => Some(b), _ => None } }
    fn map_get_text(&self, key: &str) -> Option<&CborVal> {
        let Self::Map(pairs) = self else { return None };
        pairs.iter().find(|(k, _)| matches!(k, Self::Text(s) if s == key)).map(|(_, v)| v)
    }
    fn map_get_int(&self, key: i64) -> Option<&CborVal> {
        let Self::Map(pairs) = self else { return None };
        pairs.iter().find(|(k, _)| matches!(k, Self::Int(i) if *i == key)).map(|(_, v)| v)
    }
}

fn decode_cbor(data: &[u8]) -> Result<CborVal, String> {
    let mut pos = 0usize;
    read_cbor_item(data, &mut pos, 0)
}

fn read_cbor_arg(data: &[u8], pos: &mut usize, info: u8) -> Result<u64, String> {
    match info {
        0..=23 => Ok(info as u64),
        24 => { let v = *data.get(*pos).ok_or("CBOR EOF")?; *pos += 1; Ok(v as u64) }
        25 => {
            let s = data.get(*pos..*pos + 2).ok_or("CBOR EOF")?; *pos += 2;
            Ok(u16::from_be_bytes(s.try_into().unwrap()) as u64)
        }
        26 => {
            let s = data.get(*pos..*pos + 4).ok_or("CBOR EOF")?; *pos += 4;
            Ok(u32::from_be_bytes(s.try_into().unwrap()) as u64)
        }
        27 => {
            let s = data.get(*pos..*pos + 8).ok_or("CBOR EOF")?; *pos += 8;
            Ok(u64::from_be_bytes(s.try_into().unwrap()))
        }
        _ => Err("Unsupported CBOR length.".into()),
    }
}

fn read_cbor_item(data: &[u8], pos: &mut usize, depth: usize) -> Result<CborVal, String> {
    if depth > 16 {
        return Err("CBOR nesting limit exceeded.".into());
    }
    let head = *data.get(*pos).ok_or("CBOR EOF")?;
    *pos += 1;
    let major = head >> 5;
    let info = head & 0x1f;
    let arg = read_cbor_arg(data, pos, info)?;
    match major {
        0 => Ok(CborVal::Int(arg as i64)),
        1 => Ok(CborVal::Int(-1 - (arg as i64))),
        2 => {
            let len = arg as usize;
            let end = pos.checked_add(len).ok_or("CBOR overflow")?;
            let slice = data.get(*pos..end).ok_or("CBOR bytes EOF")?;
            *pos = end;
            Ok(CborVal::Bytes(slice.to_vec()))
        }
        3 => {
            let len = arg as usize;
            let end = pos.checked_add(len).ok_or("CBOR overflow")?;
            let slice = data.get(*pos..end).ok_or("CBOR text EOF")?;
            *pos = end;
            let s = std::str::from_utf8(slice).map_err(|_| "Invalid CBOR UTF-8")?.to_string();
            Ok(CborVal::Text(s))
        }
        4 => {
            let count = (arg as usize).min(256);
            for _ in 0..count {
                let _ = read_cbor_item(data, pos, depth + 1)?;
            }
            Ok(CborVal::Array)
        }
        5 => {
            let count = (arg as usize).min(256);
            let mut pairs = Vec::with_capacity(count);
            for _ in 0..count {
                let k = read_cbor_item(data, pos, depth + 1)?;
                let v = read_cbor_item(data, pos, depth + 1)?;
                pairs.push((k, v));
            }
            Ok(CborVal::Map(pairs))
        }
        _ => Ok(CborVal::Other),
    }
}
