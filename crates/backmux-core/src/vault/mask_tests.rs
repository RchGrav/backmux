use super::*;

#[test]
fn masks_longest_leftmost_match_and_ignores_short_secrets() {
    let masker = SecretMasker::from_pairs([
        ("SHORT", "sk-12345"),
        ("LONG", "sk-123456789"),
        ("TINY", "abcd"),
        ("EMPTY", ""),
    ])
    .unwrap();

    assert_eq!(
        masker.mask_str("key=sk-123456789 and sk-12345 and abcd!"),
        "key=[secret:LONG] and [secret:SHORT] and abcd!"
    );
}

#[test]
fn merges_overlapping_non_prefix_secrets() {
    let masker = SecretMasker::from_pairs([("A", "abcd1234"), ("B", "1234efgh")]).unwrap();
    let out = masker.mask_str("prefix abcd1234efgh suffix");
    assert_eq!(out, "prefix [secret:A] suffix");
    assert!(!out.contains("efgh"));
}

#[test]
fn empty_masker_passes_through() {
    let masker = SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>()).unwrap();
    assert_eq!(masker.mask_str("unchanged text"), "unchanged text");
}

#[test]
fn streaming_flushes_immediately_with_large_secret_in_vault() {
    let big = "S".repeat(3072);
    let masker = Arc::new(SecretMasker::from_pairs([("BIG", big.as_str())]).unwrap());
    let mut stream = MaskStream::new(masker);
    let out = stream.push(b"normal stderr line\n");
    assert_eq!(out, b"normal stderr line\n");
    assert!(stream.finish().is_empty());
}

#[test]
fn streaming_matches_whole_buffer_for_every_split() {
    let masker = Arc::new(
        SecretMasker::from_pairs([
            ("SHORT", "abcdefgh"),
            ("LONG", "abcdefghijkl"),
            ("OVER", "efgh1234"),
            ("TOKEN", "tok_99999999"),
        ])
        .unwrap(),
    );
    let input = b"start abcdefgh mid abcdefghijkl over abcdefgh1234 end tok_99999999 tail";
    let expected = masker.mask_bytes(input);

    let mut stream = MaskStream::new(Arc::clone(&masker));
    let mut actual = Vec::new();
    for byte in input.chunks(1) {
        actual.extend_from_slice(&stream.push(byte));
    }
    actual.extend_from_slice(&stream.finish());
    assert_eq!(actual, expected);

    for split in 0..=input.len() {
        let mut s = MaskStream::new(Arc::clone(&masker));
        let mut out = s.push(&input[..split]);
        out.extend_from_slice(&s.push(&input[split..]));
        out.extend_from_slice(&s.finish());
        assert_eq!(out, expected, "mismatch at split {split}");
    }
}

#[test]
fn pending_exposes_held_prefix_and_match_ranges_finds_spans() {
    let masker = Arc::new(SecretMasker::from_pairs([("TOK", "Zq7-pAFTER")]).unwrap());
    let mut stream = MaskStream::new(Arc::clone(&masker));
    let out1 = stream.push(b"before Zq7-p");
    assert_eq!(out1, b"before ");
    assert_eq!(stream.pending(), b"Zq7-p");
    let out2 = stream.push(b"AFTER(hello)");
    assert_eq!(out2, b"[secret:TOK](hello)");
    assert!(stream.pending().is_empty());

    let ranges = masker.match_ranges(b"x Zq7-pAFTER y Zq7-pAFTER z");
    assert_eq!(ranges, vec![(2, 12), (15, 25)]);
}

#[test]
fn masks_multiline_secret_in_lf_and_crlf_forms() {
    let pem = "-----BEGIN KEY-----\nSECRET-LINE-1\n-----END KEY-----";
    let masker = Arc::new(SecretMasker::from_pairs([("PEM", pem)]).unwrap());
    assert_eq!(masker.mask_str(pem), "[secret:PEM]");
    let crlf = "before -----BEGIN KEY-----\r\nSECRET-LINE-1\r\n-----END KEY----- after";
    assert_eq!(masker.mask_str(crlf), "before [secret:PEM] after");

    let mut stream = MaskStream::new(Arc::clone(&masker));
    let mut actual = Vec::new();
    for b in crlf.as_bytes().chunks(1) {
        actual.extend_from_slice(&stream.push(b));
    }
    actual.extend_from_slice(&stream.finish());
    assert_eq!(actual, b"before [secret:PEM] after");
}

#[test]
fn streaming_nested_secrets_leftmost_longest() {
    let masker = Arc::new(
        SecretMasker::from_pairs([
            ("PW", "hunter22hunter"),
            ("URL", "postgres://u:hunter22hunter@db/x"),
        ])
        .unwrap(),
    );
    // Completing the outer URL secret across a chunk boundary masks the whole URL.
    let mut s = MaskStream::new(Arc::clone(&masker));
    let out1 = s.push(b"dsn=postgres://u:hunter22hunter@d");
    assert_eq!(out1, b"dsn=");
    let out2 = s.push(b"b/x ok");
    assert_eq!(out2, b"[secret:URL] ok");
    assert!(s.finish().is_empty());

    // If the outer URL does not complete, the inner PW is still masked.
    let mut s2 = MaskStream::new(Arc::clone(&masker));
    let mut got = s2.push(b"dsn=postgres://u:hunter22hunter@d");
    got.extend_from_slice(&s2.push(b"_other"));
    got.extend_from_slice(&s2.finish());
    assert_eq!(got, b"dsn=postgres://u:[secret:PW]@d_other");
}

#[test]
fn streaming_repeating_secret_bounds_pending_and_masks_exact() {
    let secret = "abababab";
    let masker = Arc::new(SecretMasker::from_pairs([("REP", secret)]).unwrap());
    let mut input = Vec::from(&b"pre "[..]);
    for _ in 0..500 {
        input.extend_from_slice(b"ab");
    }
    input.extend_from_slice(b" post");
    let expected = masker.mask_bytes(&input);

    let mut stream = MaskStream::new(Arc::clone(&masker));
    let mut actual = Vec::new();
    for chunk in input.chunks(2) {
        actual.extend_from_slice(&stream.push(chunk));
        assert!(
            stream.pending.len() <= masker.max_pattern_len,
            "unbounded pending buffer: {}",
            stream.pending.len()
        );
    }
    actual.extend_from_slice(&stream.finish());
    assert_eq!(actual, expected);
    assert_eq!(actual, b"pre [secret:REP] post");
}

#[test]
fn finish_emits_short_partial_prefix_plain_and_masks_four_or_more_bytes() {
    let masker = Arc::new(SecretMasker::from_pairs([("TOK", "Zq7-pAFTER")]).unwrap());

    // 1..=3 trailing prefix bytes are emitted plain at stream end.
    for short in [&b"Z"[..], &b"Zq"[..], &b"Zq7"[..]] {
        let mut s = MaskStream::new(Arc::clone(&masker));
        let mut out = s.push(b"hi=");
        out.extend_from_slice(&s.push(short));
        out.extend_from_slice(&s.finish());
        let mut expected = b"hi=".to_vec();
        expected.extend_from_slice(short);
        assert_eq!(out, expected, "short prefix {short:?} should stay plain");
    }

    // 4+ trailing prefix bytes are replaced with [secret:TOK] at stream end.
    for long_partial in [&b"Zq7-"[..], &b"Zq7-p"[..], &b"Zq7-pAFTE"[..]] {
        let mut s = MaskStream::new(Arc::clone(&masker));
        let mut out = s.push(b"hi=");
        out.extend_from_slice(&s.push(long_partial));
        out.extend_from_slice(&s.finish());
        assert_eq!(
            out, b"hi=[secret:TOK]",
            "partial prefix {long_partial:?} should be masked at EOF"
        );
    }
}

#[test]
fn finish_masks_overlapping_partial_prefix_starting_before_cursor() {
    let masker = Arc::new(
        SecretMasker::from_pairs([("A", "abcd1234"), ("B", "1234efghijkl")]).unwrap(),
    );
    let mut s = MaskStream::new(Arc::clone(&masker));
    let mut out = s.push(b"abcd1234efgh");
    out.extend_from_slice(&s.finish());
    assert_eq!(out, b"[secret:A][secret:B]");
}
