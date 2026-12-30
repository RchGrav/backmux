//! Rust and embedded JavaScript interoperability checks.
use super::*;

fn client_roundtrip(
    password: &str,
    salt_hex: &str,
    iters: u32,
) -> ([u64; 4], [u64; 4], [u64; 4], String) {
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
    if is_zero(&w0) {
        w0 = ONE;
    }
    if is_zero(&w1) {
        w1 = ONE;
    }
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
    hmac::verify(
        &hmac::Key::new(hmac::HMAC_SHA256, &dk.k_c_b),
        &encode_uncompressed(&p_a).unwrap(),
        &srv_mac,
    )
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
    let (w0, w1, x, share_p) =
        client_roundtrip("correct-horse-battery", &v.salt_hex, v.pbkdf2_iters);
    let ch = server_start(&v, &share_p).unwrap();
    let (c_a, nonce, ct) = client_finish(
        w0,
        w1,
        x,
        &share_p,
        &hex(&ch.share_v),
        &hex(&ch.server_mac),
        "chal-1",
    )
    .unwrap();
    assert!(server_finish(&ch, "chal-1", &c_a, &nonce, &ct).is_ok());
    assert!(server_finish(&ch, "chal-2", &c_a, &nonce, &ct).is_err());

    // Wrong password must fail both server MAC and server_finish.
    let (bw0, bw1, bx, bshare) =
        client_roundtrip("wrong-password-1234", &v.salt_hex, v.pbkdf2_iters);
    let bch = server_start(&v, &bshare).unwrap();
    assert!(client_finish(
        bw0,
        bw1,
        bx,
        &bshare,
        &hex(&bch.share_v),
        &hex(&bch.server_mac),
        "chal-1"
    )
    .is_err());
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
    assert!(
        out.status.success(),
        "node start failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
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
    assert!(
        fout.status.success(),
        "node finish failed: {}",
        String::from_utf8_lossy(&fout.stderr)
    );
    let fin_val: serde_json::Value = serde_json::from_slice(&fout.stdout).unwrap();
    server_finish(
        &ch,
        "cid-node-1",
        fin_val["client_mac"].as_str().unwrap(),
        fin_val["aead_nonce"].as_str().unwrap(),
        fin_val["aead_ct"].as_str().unwrap(),
    )
    .unwrap();
}

#[test]
fn native_client_confirms_pairing_result_and_binding() {
    let phrase = "acorn agate alder amber anchor anvil apple";
    let verifier = derive_verifier(phrase, &[7; 16], 1000).unwrap();
    let client = super::client_start(phrase, &verifier.salt_hex, 1000).unwrap();
    let server = server_start(&verifier, &client.share_p_hex).unwrap();
    let binding = "pair:challenge:tls-identity:desktop-helper-loopback:Desktop";
    let proof = super::client_finish(
        &client,
        &hex(&server.share_v),
        &hex(&server.server_mac),
        binding,
    )
    .unwrap();
    server_finish(
        &server,
        binding,
        &proof.client_mac,
        &proof.aead_nonce,
        &proof.aead_ct,
    )
    .unwrap();
    let result = "confirmed trust metadata";
    let confirmation = confirm_pairing_result(&server, result);
    proof.verify_result(result, &confirmation).unwrap();
    assert!(proof
        .verify_result("different metadata", &confirmation)
        .is_err());
}
