//! End-to-end verification & throughput check for the Wave 2 Blood hot paths:
//! 1. `blood/vault`: linear-`Secret` `BMV1` crypto + streaming Aho-Corasick `MaskStream`
//!    splitting secrets across arbitrary chunk boundaries
//! 2. `blood/vt` + `blood/pinot` v8: 6-hook PTY feed -> 16 Hz `record_beat` ->
//!    `0 B` silence beat -> `PNCH008` + `PNBM` chunk sealing -> `1-bit/row/beat`
//!    center-out search (`BrokerTap::blood_search_center_out`) confirming hits on
//!    unmasked text and `0` hits on masked secret plaintext.

use std::sync::Arc;
use std::time::Instant;

use backmux::holder::broker_tap::BrokerTap;
use backmux::pinot_blood::{search_pnch008_center_out, strip_ansi, BloodPinotSession};
use backmux::vault::crypto::{decrypt, encrypt, random_salt, LockedKey};
use backmux::vault::machine_id::AccountIdentity;
use backmux::vault::mask::{MaskStream, SecretMasker};

#[test]
fn blood_hotpath_e2e_vault_mask_vt_pinot_center_out() {
    // 1. Vault key derivation & AEAD roundtrip through Blood linear Secret<[u8; 32]>
    let acct = AccountIdentity {
        uid: 501,
        username: "rich".into(),
    };
    let salt = random_salt();
    let key = LockedKey::derive("blood-e2e-host", &acct, &salt).expect("derive");
    let secret_val = "sk-blood-secret-99887766";
    let (nonce, ct) = encrypt(&key, &salt, secret_val.as_bytes()).expect("encrypt");
    let pt = decrypt(&key, &salt, &nonce, &ct).expect("decrypt");
    assert_eq!(pt.as_slice(), secret_val.as_bytes());

    // 2. Cross-chunk streaming Aho-Corasick masking in Blood
    let masker = Arc::new(
        SecretMasker::from_pairs([("API_TOKEN", secret_val)]).expect("masker"),
    );
    let mut stream = MaskStream::new(Arc::clone(&masker));
    let mut masked_pty = Vec::new();
    let chunks: &[&[u8]] = &[
        b"\x1b[32mbooting agent\x1b[0m\r\n",
        b"auth header: sk-blood-",
        b"secret-99887766 accepted\r\n",
        b"NEEDLE_CENTER_HIT row-ok\r\n",
    ];
    for ch in chunks {
        masked_pty.extend_from_slice(&stream.push(ch));
    }
    masked_pty.extend_from_slice(&stream.finish());
    let masked_str = String::from_utf8_lossy(&masked_pty);
    assert!(
        masked_str.contains("[secret:API_TOKEN]"),
        "expected masked placeholder, got: {masked_str:?}"
    );
    assert!(
        !masked_str.contains(secret_val),
        "secret plaintext leaked: {masked_str:?}"
    );

    // 3. Feed masked PTY output through BrokerTap -> BloodPinotSession (blood/vt 6 hooks -> PNCH008+PNBM)
    let dir = tempfile::tempdir().expect("tempdir");
    let sock = dir.path().join("e2e.pinot.sock");
    let tap = BrokerTap::open(&sock, 12, 80, true).expect("open tap");
    tap.push_output(&masked_pty);
    assert!(tap.push_exit(0));

    let sealed = tap.blood_sealed_chunks();
    assert!(!sealed.is_empty(), "expected at least one PNCH008 chunk");
    assert_eq!(&sealed[0][..7], b"PNCH008");
    assert_eq!(&sealed[0][sealed[0].len() - 4..], b"PNBM");

    // 4. 1-bit/row/beat center-out search finds unmasked needle & placeholder, 0 hits for raw secret
    let hits = tap.blood_search_center_out(0, "needle_center_hit", 16);
    assert!(!hits.is_empty(), "expected center-out search hit");
    let placeholder_hits = tap.blood_search_center_out(0, "[secret:api_token]", 16);
    assert!(!placeholder_hits.is_empty(), "expected masked placeholder hit");
    let leak_hits = tap.blood_search_center_out(0, secret_val, 16);
    assert!(leak_hits.is_empty(), "raw secret must never appear in Pinot search");

    // 5. Verify 0 B silence invariant & multi-chunk center-out ordering directly
    let mut sess = BloodPinotSession::new(10, 60, true);
    sess.feed(b"chunk0 alpha\r\n");
    assert!(sess.record_beat(1) > 0);
    assert_eq!(sess.record_beat(2), 0, "silent beat must emit 0 B");
    let c0 = sess.seal_chunk(1, 100, 0, 0, 0, true).expect("c0");

    sess.feed(b"\x1b[2J\x1b[1;1Hchunk1 target_word\r\n");
    assert!(sess.record_beat(3) > 0);
    let c1 = sess.seal_chunk(1, 200, 0, 1, 0, true).expect("c1");

    sess.feed(b"\x1b[2J\x1b[1;1Hchunk2 target_word\r\n");
    assert!(sess.record_beat(4) > 0);
    let c2 = sess.seal_chunk(1, 300, 0, 2, 0, true).expect("c2");

    let ordered = search_pnch008_center_out(&[c0, c1, c2], 1, "target_word", 16);
    assert!(ordered.len() >= 2);
    assert_eq!(ordered[0].chunk_idx, 1, "center chunk must be searched first");
    assert_eq!(ordered[1].chunk_idx, 2);

    // 6. Clean ANSI + CR spinner strip & PNCH008 file extraction via Blood
    assert_eq!(strip_ansi("\x1b[36mspin\r\x1b[32mREADY\x1b[0m"), "READY");
    let pnch_path = dir.path().join("chunk0.pinot");
    std::fs::write(&pnch_path, &sealed[0]).expect("write pnch008");
    let extracted =
        backmux::console_search::extract::extract_pinot_file(&pnch_path, &masker).expect("extract");
    assert!(extracted.iter().any(|l| l.text.contains("NEEDLE_CENTER_HIT")));
    assert!(!extracted.iter().any(|l| l.text.contains(secret_val)));

    // 7. Quick throughput measurement across all 3 Blood hot paths (printed with --nocapture)
    let payload = b"line of normal terminal output with no secret sk-almost-but-not 0123456789\r\n"
        .repeat(4096);
    let t0 = Instant::now();
    let mut bench_stream = MaskStream::new(Arc::clone(&masker));
    for chunk in payload.chunks(4096) {
        let _ = bench_stream.push(chunk);
    }
    let _ = bench_stream.finish();
    let dt_mask = t0.elapsed().as_secs_f64().max(1e-6);

    let mut vt_sess = BloodPinotSession::new(24, 80, true);
    let t1 = Instant::now();
    for (idx, chunk) in payload.chunks(4096).enumerate() {
        vt_sess.feed(chunk);
        let _ = vt_sess.record_beat((idx + 1) as u64);
    }
    let bench_chunk = vt_sess.seal_chunk(9, 1000, 0, 0, 0, true).expect("bench chunk");
    let dt_vt_pinot = t1.elapsed().as_secs_f64().max(1e-6);

    let t2 = Instant::now();
    let search_hits = search_pnch008_center_out(&[bench_chunk], 0, "0123456789", 64);
    let dt_search = t2.elapsed().as_secs_f64().max(1e-6);
    assert!(!search_hits.is_empty());

    eprintln!(
        "[blood-hotpath] MaskStream: {:.1} MiB/s | blood/vt+pinot 16Hz: {:.1} MiB/s | 1-bit center-out search: {:.2} ms ({} hits)",
        (payload.len() as f64 / (1024.0 * 1024.0)) / dt_mask,
        (payload.len() as f64 / (1024.0 * 1024.0)) / dt_vt_pinot,
        dt_search * 1000.0,
        search_hits.len(),
    );
}
