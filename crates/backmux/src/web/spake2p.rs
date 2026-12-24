//! RFC 9383 `SPAKE2+-P256-SHA256-HKDF-SHA256-HMAC-SHA256` with `ChaCha20-Poly1305`
//! session proof for zero-plaintext-over-the-wire web & LAN authentication.
use super::auth_config::{Spake2Verifier, DEFAULT_PBKDF2_ITERS};
use super::spake2p_field::{
    decode_sec1, encode_compressed, encode_uncompressed, from_be_32, g_point, is_zero, point_add,
    point_mul, point_neg, reduce_bytes_mod, to_be_32, Point, N, ONE,
};
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use hkdf::Hkdf;
use rand::RngCore;
use ring::{hmac, pbkdf2};
use sha2::{Digest, Sha256};
use std::num::NonZeroU32;
use std::time::{SystemTime, UNIX_EPOCH};

pub const CONTEXT: &[u8] = b"backmux-web-spake2p-v1";
pub const ID_PROVER: &[u8] = b"backmux-web-client";
pub const ID_VERIFIER: &[u8] = b"backmux-web-server";
pub const AEAD_INFO: &[u8] = b"backmux-spake2p-chacha20";
pub const CONFIRM_INFO: &[u8] = b"ConfirmationKeys";

/// RFC 9383 Section 4 standard P-256 compressed points `M` and `N`.
const M_HEX: &str = "02886e2f97ace46e55ba9dd7242579f2993b64e16ef3dcab95afd497333d8fa12f";
const N_HEX: &str = "03d8bbd6c639c62937b04d997f38c3770719c629d7014d49a24b4f98baa1292b49";

fn point_m() -> Point {
    decode_sec1(&unhex(M_HEX).expect("valid M hex")).expect("valid M point")
}

fn point_n() -> Point {
    decode_sec1(&unhex(N_HEX).expect("valid N hex")).expect("valid N point")
}

/// Derive salted PBKDF2-HMAC-SHA256 `SPAKE2+` verifier `(w0, L = w1*G)`.
pub fn derive_verifier(password: &str, salt: &[u8], iters: u32) -> Result<Spake2Verifier, String> {
    let nz = NonZeroU32::new(iters.max(1)).ok_or("PBKDF2 iterations must be > 0")?;
    let mut out = [0u8; 80];
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, nz, salt, password.as_bytes(), &mut out);
    let mut w0 = reduce_bytes_mod(&out[0..40], &N);
    let mut w1 = reduce_bytes_mod(&out[40..80], &N);
    if is_zero(&w0) {
        w0 = ONE;
    }
    if is_zero(&w1) {
        w1 = ONE;
    }
    let l = point_mul(&w1, &g_point());
    let l_comp = encode_compressed(&l).ok_or("Failed to encode verifier point L")?;
    let updated_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    Ok(Spake2Verifier {
        salt_hex: hex(salt),
        pbkdf2_iters: iters.max(1),
        w0_hex: hex(&to_be_32(&w0)),
        l_point_hex: hex(&l_comp),
        updated_unix,
    })
}

pub fn create_verifier(password: &str) -> Result<Spake2Verifier, String> {
    if password.len() < 8 {
        return Err("Password must be at least 8 characters.".into());
    }
    let mut salt = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt);
    derive_verifier(password, &salt, DEFAULT_PBKDF2_ITERS)
}

/// Server-side in-flight `SPAKE2+` challenge state.
pub struct ServerChallenge {
    pub share_p: [u8; 65],
    pub share_v: [u8; 65],
    pub k_c_a: [u8; 32],
    pub k_c_b: [u8; 32],
    pub aead_key: [u8; 32],
    pub server_mac: [u8; 32],
}

fn push_len_prefixed(buf: &mut Vec<u8>, bytes: &[u8]) {
    buf.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    buf.extend_from_slice(bytes);
}

struct DerivedKeys {
    k_c_a: [u8; 32],
    k_c_b: [u8; 32],
    aead_key: [u8; 32],
    #[cfg_attr(not(test), allow(dead_code))]
    c_a: [u8; 32],
    c_b: [u8; 32],
}

fn derive_keys(
    m_bytes: &[u8; 65],
    n_bytes: &[u8; 65],
    x_bytes: &[u8; 65],
    y_bytes: &[u8; 65],
    z_bytes: &[u8; 65],
    v_bytes: &[u8; 65],
    w0_bytes: &[u8; 32],
) -> DerivedKeys {
    let mut tt = Vec::with_capacity(600);
    push_len_prefixed(&mut tt, CONTEXT);
    push_len_prefixed(&mut tt, ID_PROVER);
    push_len_prefixed(&mut tt, ID_VERIFIER);
    push_len_prefixed(&mut tt, m_bytes);
    push_len_prefixed(&mut tt, n_bytes);
    push_len_prefixed(&mut tt, x_bytes);
    push_len_prefixed(&mut tt, y_bytes);
    push_len_prefixed(&mut tt, z_bytes);
    push_len_prefixed(&mut tt, v_bytes);
    push_len_prefixed(&mut tt, w0_bytes);

    let k_main: [u8; 32] = Sha256::digest(&tt).into();
    let k_e = &k_main[0..16];
    let k_a = &k_main[16..32];

    let hk_conf = Hkdf::<Sha256>::new(Some(&[]), k_a);
    let mut kc = [0u8; 64];
    hk_conf.expand(CONFIRM_INFO, &mut kc).expect("64 bytes valid");
    let k_c_a: [u8; 32] = kc[0..32].try_into().unwrap();
    let k_c_b: [u8; 32] = kc[32..64].try_into().unwrap();

    let hk_aead = Hkdf::<Sha256>::new(Some(&[]), k_e);
    let mut aead_key = [0u8; 32];
    hk_aead.expand(AEAD_INFO, &mut aead_key).expect("32 bytes valid");

    let c_a: [u8; 32] = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &k_c_a), y_bytes)
        .as_ref()
        .try_into()
        .unwrap();
    let c_b: [u8; 32] = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &k_c_b), x_bytes)
        .as_ref()
        .try_into()
        .unwrap();
    DerivedKeys { k_c_a, k_c_b, aead_key, c_a, c_b }
}

fn random_scalar() -> [u64; 4] {
    let mut bytes = [0u8; 40];
    loop {
        rand::thread_rng().fill_bytes(&mut bytes);
        let s = reduce_bytes_mod(&bytes, &N);
        if !is_zero(&s) {
            return s;
        }
    }
}

/// Process prover share `pA` (`X`) and return the server challenge state.
pub fn server_start(verifier: &Spake2Verifier, share_p_hex: &str) -> Result<ServerChallenge, String> {
    let share_p_raw = unhex(share_p_hex).ok_or("Invalid share_p hex.")?;
    let p_a = decode_sec1(&share_p_raw).ok_or("Invalid P-256 share_p point.")?;
    let w0_raw: [u8; 32] = unhex(&verifier.w0_hex)
        .and_then(|v| v.try_into().ok())
        .ok_or("Corrupt verifier w0.")?;
    let l_raw = unhex(&verifier.l_point_hex).ok_or("Corrupt verifier L.")?;
    let l_pt = decode_sec1(&l_raw).ok_or("Corrupt verifier L point.")?;
    let w0 = from_be_32(&w0_raw);

    let y = random_scalar();
    let m_pt = point_m();
    let n_pt = point_n();
    let p_b = point_add(&point_mul(&y, &g_point()), &point_mul(&w0, &n_pt));
    let w0_m = point_mul(&w0, &m_pt);
    let z_pt = point_mul(&y, &point_add(&p_a, &point_neg(&w0_m)));
    let v_pt = point_mul(&y, &l_pt);

    let m_bytes = encode_uncompressed(&m_pt).ok_or("encode M")?;
    let n_bytes = encode_uncompressed(&n_pt).ok_or("encode N")?;
    let x_bytes = encode_uncompressed(&p_a).ok_or("encode X")?;
    let y_bytes = encode_uncompressed(&p_b).ok_or("encode Y")?;
    let z_bytes = encode_uncompressed(&z_pt).ok_or("encode Z")?;
    let v_bytes = encode_uncompressed(&v_pt).ok_or("encode V")?;

    let dk = derive_keys(&m_bytes, &n_bytes, &x_bytes, &y_bytes, &z_bytes, &v_bytes, &w0_raw);
    Ok(ServerChallenge {
        share_p: x_bytes,
        share_v: y_bytes,
        k_c_a: dk.k_c_a,
        k_c_b: dk.k_c_b,
        aead_key: dk.aead_key,
        server_mac: dk.c_b,
    })
}

/// Verify client confirmation MAC `cA` and `ChaCha20-Poly1305` sealed `challenge_id`.
pub fn server_finish(
    ch: &ServerChallenge,
    challenge_id: &str,
    client_mac_hex: &str,
    aead_nonce_hex: &str,
    aead_ct_hex: &str,
) -> Result<(), String> {
    let client_mac = unhex(client_mac_hex).ok_or("Invalid client_mac hex.")?;
    let key = hmac::Key::new(hmac::HMAC_SHA256, &ch.k_c_a);
    hmac::verify(&key, &ch.share_v, &client_mac)
        .map_err(|_| "Invalid password or confirmation MAC.".to_string())?;

    let nonce_raw: [u8; 12] = unhex(aead_nonce_hex)
        .and_then(|v| v.try_into().ok())
        .ok_or("Invalid ChaCha20-Poly1305 nonce.")?;
    let ct = unhex(aead_ct_hex).ok_or("Invalid ChaCha20-Poly1305 ciphertext.")?;
    let cipher = ChaCha20Poly1305::new((&ch.aead_key).into());
    let pt = cipher
        .decrypt(Nonce::from_slice(&nonce_raw), ct.as_ref())
        .map_err(|_| "AEAD session proof verification failed.".to_string())?;
    if pt != challenge_id.as_bytes() {
        return Err("AEAD challenge binding mismatch.".into());
    }
    Ok(())
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    for i in (0..s.len()).step_by(2) {
        out.push(u8::from_str_radix(&s[i..i + 2], 16).ok()?);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client_roundtrip(password: &str, salt_hex: &str, iters: u32) -> ([u64; 4], [u64; 4], [u64; 4], String) {
        let salt = unhex(salt_hex).unwrap();
        let mut out = [0u8; 80];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            NonZeroU32::new(iters).unwrap(),
            &salt,
            password.as_bytes(),
            &mut out,
        );
        let mut w0 = reduce_bytes_mod(&out[0..40], &N);
        let mut w1 = reduce_bytes_mod(&out[40..80], &N);
        if is_zero(&w0) { w0 = ONE; }
        if is_zero(&w1) { w1 = ONE; }
        let x = random_scalar();
        let p_a = point_add(&point_mul(&x, &g_point()), &point_mul(&w0, &point_m()));
        (w0, w1, x, hex(&encode_uncompressed(&p_a).unwrap()))
    }

    fn client_finish(
        w0: [u64; 4],
        w1: [u64; 4],
        x: [u64; 4],
        share_p_hex: &str,
        share_v_hex: &str,
        server_mac_hex: &str,
        challenge_id: &str,
    ) -> Result<(String, String, String), String> {
        let p_a = decode_sec1(&unhex(share_p_hex).unwrap()).unwrap();
        let p_b = decode_sec1(&unhex(share_v_hex).unwrap()).unwrap();
        let m_pt = point_m();
        let n_pt = point_n();
        let w0_n = point_mul(&w0, &n_pt);
        let diff = point_add(&p_b, &point_neg(&w0_n));
        let z_pt = point_mul(&x, &diff);
        let v_pt = point_mul(&w1, &diff);
        let dk = derive_keys(
            &encode_uncompressed(&m_pt).unwrap(),
            &encode_uncompressed(&n_pt).unwrap(),
            &encode_uncompressed(&p_a).unwrap(),
            &encode_uncompressed(&p_b).unwrap(),
            &encode_uncompressed(&z_pt).unwrap(),
            &encode_uncompressed(&v_pt).unwrap(),
            &to_be_32(&w0),
        );
        let srv_mac = unhex(server_mac_hex).unwrap();
        hmac::verify(&hmac::Key::new(hmac::HMAC_SHA256, &dk.k_c_b), &encode_uncompressed(&p_a).unwrap(), &srv_mac)
            .map_err(|_| "server mac mismatch".to_string())?;
        let mut nonce = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut nonce);
        let ct = ChaCha20Poly1305::new((&dk.aead_key).into())
            .encrypt(Nonce::from_slice(&nonce), challenge_id.as_bytes())
            .unwrap();
        let _ = dk.k_c_a;
        Ok((hex(&dk.c_a), hex(&nonce), hex(&ct)))
    }

    #[test]
    fn spake2p_p256_roundtrip_wrong_password_and_tamper_checks() {
        let v = derive_verifier("correct-horse-battery", &[7u8; 16], 1_000).unwrap();
        let (w0, w1, x, share_p) = client_roundtrip("correct-horse-battery", &v.salt_hex, v.pbkdf2_iters);
        let ch = server_start(&v, &share_p).unwrap();
        let (c_a, nonce, ct) = client_finish(
            w0, w1, x, &share_p, &hex(&ch.share_v), &hex(&ch.server_mac), "chal-1",
        ).unwrap();
        assert!(server_finish(&ch, "chal-1", &c_a, &nonce, &ct).is_ok());
        assert!(server_finish(&ch, "chal-2", &c_a, &nonce, &ct).is_err());

        // Wrong password must fail both server MAC and server_finish.
        let (bw0, bw1, bx, bshare) = client_roundtrip("wrong-password-1234", &v.salt_hex, v.pbkdf2_iters);
        let bch = server_start(&v, &bshare).unwrap();
        assert!(client_finish(bw0, bw1, bx, &bshare, &hex(&bch.share_v), &hex(&bch.server_mac), "chal-1").is_err());
    }

    #[test]
    fn spake2p_cross_checks_with_embedded_node_js_client() {
        use std::process::Command;
        let dir = tempfile::tempdir().unwrap();
        let js_path = dir.path().join("spake2.js");
        std::fs::write(&js_path, super::super::spake2p_js::SPAKE2P_JS).unwrap();
        let v = derive_verifier("node-interop-pass!", &[9u8; 16], 1_000).unwrap();
        let script = format!(
            "const js = {}; const c = js.start('node-interop-pass!', {}, {}); console.log(JSON.stringify(c));",
            super::super::spake2p_js::NODE_LOAD_EXPR,
            serde_json::to_string(&v.salt_hex).unwrap(),
            v.pbkdf2_iters,
        );
        let out = Command::new("node")
            .env("SPAKE2_JS_PATH", &js_path)
            .arg("-e")
            .arg(&script)
            .output();
        let Ok(out) = out else {
            return; // node not installed in environment
        };
        assert!(out.status.success(), "node start failed: {}", String::from_utf8_lossy(&out.stderr));
        let start_val: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let share_p = start_val["share_p"].as_str().unwrap();
        let ch = server_start(&v, share_p).unwrap();

        let fin_script = format!(
            "const js = {}; const res = js.finish({}, {}, {}, {}, {}, {}, {}); console.log(JSON.stringify(res));",
            super::super::spake2p_js::NODE_LOAD_EXPR,
            serde_json::to_string(start_val["w0"].as_str().unwrap()).unwrap(),
            serde_json::to_string(start_val["w1"].as_str().unwrap()).unwrap(),
            serde_json::to_string(start_val["x"].as_str().unwrap()).unwrap(),
            serde_json::to_string(share_p).unwrap(),
            serde_json::to_string(&hex(&ch.share_v)).unwrap(),
            serde_json::to_string(&hex(&ch.server_mac)).unwrap(),
            serde_json::to_string("cid-node-1").unwrap(),
        );
        let fout = Command::new("node")
            .env("SPAKE2_JS_PATH", &js_path)
            .arg("-e")
            .arg(&fin_script)
            .output()
            .unwrap();
        assert!(fout.status.success(), "node finish failed: {}", String::from_utf8_lossy(&fout.stderr));
        let fin_val: serde_json::Value = serde_json::from_slice(&fout.stdout).unwrap();
        server_finish(
            &ch,
            "cid-node-1",
            fin_val["client_mac"].as_str().unwrap(),
            fin_val["aead_nonce"].as_str().unwrap(),
            fin_val["aead_ct"].as_str().unwrap(),
        ).unwrap();
    }
}
