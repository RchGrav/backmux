//! Slice and streaming secret masker built on Aho-Corasick.
//!
//! Any occurrence of an active secret value of at least `MIN_SECRET_LEN` (8)
//! bytes is replaced with `[secret:NAME]`. Overlapping matches are merged so
//! adjacent or overlapping secrets never leak a tail.

use std::sync::Arc;

use aho_corasick::{AhoCorasick, MatchKind};
use serde_json::Value;
use zeroize::Zeroize;

use crate::vault::VaultError;

/// Minimum secret length (in bytes) eligible for output masking.
pub const MIN_SECRET_LEN: usize = 8;

/// Immutable compiled masker that replaces active secret values with
/// `[secret:NAME]`.
pub struct SecretMasker {
    ac: Option<AhoCorasick>,
    patterns: Vec<Vec<u8>>,
    replacements: Vec<Vec<u8>>,
    max_pattern_len: usize,
}

impl Drop for SecretMasker {
    fn drop(&mut self) {
        self.ac = None;
        for pat in &mut self.patterns {
            let cap = pat.capacity();
            if cap > 0 {
                pat.resize(cap, 0);
                pat.zeroize();
            }
        }
        for rep in &mut self.replacements {
            let cap = rep.capacity();
            if cap > 0 {
                rep.resize(cap, 0);
                rep.zeroize();
            }
        }
    }
}

impl SecretMasker {
    /// Builds a masker from `(name, value)` pairs. Values shorter than
    /// `MIN_SECRET_LEN` (8 bytes) are ignored to avoid garbling normal output.
    pub fn from_pairs<'a, I>(pairs: I) -> Result<Self, VaultError>
    where
        I: IntoIterator<Item = (&'a str, &'a str)>,
    {
        let mut patterns: Vec<Vec<u8>> = Vec::new();
        let mut replacements: Vec<Vec<u8>> = Vec::new();
        let mut max_pattern_len: usize = 0;

        for (name, value) in pairs {
            let bytes = value.as_bytes();
            if bytes.len() < MIN_SECRET_LEN {
                continue;
            }
            let replacement = format!("[secret:{name}]").into_bytes();
            if bytes.len() > max_pattern_len {
                max_pattern_len = bytes.len();
            }
            patterns.push(bytes.to_vec());
            replacements.push(replacement.clone());

            // PTY line discipline (onlcr) translates '\n' to "\r\n", so register
            // the CRLF form of multi-line secrets (e.g. PEM keys, pretty JSON).
            if bytes.contains(&b'\n') {
                let mut crlf = Vec::with_capacity(bytes.len() + 8);
                for &b in bytes {
                    if b == b'\n' && crlf.last() != Some(&b'\r') {
                        crlf.push(b'\r');
                    }
                    crlf.push(b);
                }
                if crlf != bytes {
                    if crlf.len() > max_pattern_len {
                        max_pattern_len = crlf.len();
                    }
                    patterns.push(crlf);
                    replacements.push(replacement);
                }
            }
        }

        if patterns.is_empty() {
            return Ok(Self {
                ac: None,
                patterns: Vec::new(),
                replacements: Vec::new(),
                max_pattern_len: 0,
            });
        }

        // Standard semantics is required for `find_overlapping_iter`.
        let ac = AhoCorasick::builder()
            .match_kind(MatchKind::Standard)
            .build(&patterns)
            .map_err(|e| VaultError::Internal(format!("failed to build secret masker: {e}")))?;

        Ok(Self {
            ac: Some(ac),
            patterns,
            replacements,
            max_pattern_len,
        })
    }

    /// Finds all overlapping matches in `input`, merges overlapping intervals
    /// `[start, end)` (preferring the longest match starting at the interval's
    /// start), and returns sorted disjoint `(start, end, pattern_idx)` spans.
    fn merged_matches(&self, input: &[u8]) -> Vec<(usize, usize, usize)> {
        let Some(ac) = &self.ac else {
            return Vec::new();
        };
        let mut raw: Vec<(usize, usize, usize)> = ac
            .find_overlapping_iter(input)
            .map(|m| (m.start(), m.end(), m.pattern().as_usize()))
            .collect();
        if raw.is_empty() {
            return raw;
        }
        // Sort by start ascending, then length descending so leftmost-longest wins.
        raw.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)).then_with(|| a.2.cmp(&b.2)));
        let mut merged: Vec<(usize, usize, usize)> = Vec::with_capacity(raw.len());
        for (start, end, pat) in raw {
            if let Some(last) = merged.last_mut() {
                if start < last.1 {
                    if end > last.1 {
                        last.1 = end;
                    }
                    continue;
                }
            }
            merged.push((start, end, pat));
        }
        merged
    }

    /// Returns sorted disjoint `(start, end)` byte ranges of all matched
    /// secrets in `input` (overlapping matches merged).
    pub fn match_ranges(&self, input: &[u8]) -> Vec<(usize, usize)> {
        if self.ac.is_none() || input.is_empty() {
            return Vec::new();
        }
        self.merged_matches(input)
            .into_iter()
            .map(|(start, end, _)| (start, end))
            .collect()
    }

    /// Masks all occurrences of active secrets in `input`.
    pub fn mask_bytes(&self, input: &[u8]) -> Vec<u8> {
        if self.ac.is_none() || input.is_empty() {
            return input.to_vec();
        }
        let spans = self.merged_matches(input);
        if spans.is_empty() {
            return input.to_vec();
        }
        let mut out = Vec::with_capacity(input.len());
        let mut cursor = 0;
        for (start, end, pat) in spans {
            out.extend_from_slice(&input[cursor..start]);
            out.extend_from_slice(&self.replacements[pat]);
            cursor = end;
        }
        out.extend_from_slice(&input[cursor..]);
        out
    }

    /// Convenience wrapper for UTF-8 strings.
    pub fn mask_str(&self, input: &str) -> String {
        let masked = self.mask_bytes(input.as_bytes());
        String::from_utf8(masked)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
    }

    /// Returns the length of the longest suffix of `tail` that is a proper
    /// prefix of any registered secret pattern.
    fn longest_prefix_suffix(&self, tail: &[u8]) -> usize {
        if tail.is_empty() || self.patterns.is_empty() {
            return 0;
        }
        let max_check = tail.len().min(self.max_pattern_len.saturating_sub(1));
        for len in (1..=max_check).rev() {
            let suffix = &tail[tail.len() - len..];
            if self
                .patterns
                .iter()
                .any(|p| p.len() > len && p.starts_with(suffix))
            {
                return len;
            }
        }
        0
    }
}

/// Recursively masks all string keys and values inside a JSON value.
pub fn mask_json_value(val: &mut Value, masker: &SecretMasker) {
    match val {
        Value::String(s) => {
            *s = masker.mask_str(s);
        }
        Value::Array(arr) => {
            for item in arr {
                mask_json_value(item, masker);
            }
        }
        Value::Object(map) => {
            let old = std::mem::take(map);
            for (k, mut v) in old {
                mask_json_value(&mut v, masker);
                map.insert(masker.mask_str(&k), v);
            }
        }
        _ => {}
    }
}

/// Stateful streaming masker that handles secrets split across arbitrary chunk
/// boundaries while holding back only bytes that actually match a secret prefix.
pub struct MaskStream {
    masker: Arc<SecretMasker>,
    pending: Vec<u8>,
    /// Number of bytes at the front of `pending` already covered by an emitted
    /// `[secret:NAME]` replacement, retained only so an overlapping match
    /// starting inside them merges into that replacement.
    masked_prefix: usize,
}

impl MaskStream {
    pub fn new(masker: Arc<SecretMasker>) -> Self {
        Self {
            masker,
            pending: Vec::new(),
            masked_prefix: 0,
        }
    }

    /// Returns the un-emitted bytes currently held back because they match a
    /// proper prefix of a registered secret.
    pub fn pending(&self) -> &[u8] {
        &self.pending[self.masked_prefix..]
    }

    /// Appends `chunk` and returns all bytes guaranteed not to be part of a
    /// secret spanning into a future chunk. Pending bytes never exceed
    /// `max_pattern_len - 1`, so each push scans only the bounded tail plus
    /// `chunk`.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<u8> {
        if self.masker.ac.is_none() {
            return chunk.to_vec();
        }
        if chunk.is_empty() {
            return Vec::new();
        }

        self.pending.extend_from_slice(chunk);
        let spans = self.masker.merged_matches(&self.pending);
        let tail_prefix_len = self.masker.longest_prefix_suffix(&self.pending);
        let tps = self.pending.len() - tail_prefix_len;

        let mut out = Vec::new();
        let mut cursor = self.masked_prefix;

        for (start, end, pat) in spans {
            // Only finalize spans that start strictly before `tps`; any span
            // starting at or after `tps` might be overtaken by a longer secret
            // starting at `tps` once more bytes arrive.
            if start >= tps {
                break;
            }
            if start < cursor {
                cursor = cursor.max(end);
                continue;
            }
            out.extend_from_slice(&self.pending[cursor..start]);
            out.extend_from_slice(&self.masker.replacements[pat]);
            cursor = end;
        }

        if tps > cursor {
            out.extend_from_slice(&self.pending[cursor..tps]);
            cursor = tps;
        }

        if tps > 0 {
            self.pending.drain(..tps);
        }
        self.masked_prefix = cursor - tps;
        out
    }

    fn zeroize_pending(&mut self) {
        let cap = self.pending.capacity();
        if cap > 0 {
            self.pending.resize(cap, 0);
            self.pending.zeroize();
            self.pending.clear();
        }
        self.masked_prefix = 0;
    }

    /// Flushes all remaining buffered bytes at end-of-stream.
    pub fn finish(&mut self) -> Vec<u8> {
        if self.pending.is_empty() {
            self.zeroize_pending();
            return Vec::new();
        }
        let spans = self.masker.merged_matches(&self.pending);
        let mut out = Vec::with_capacity(self.pending.len());
        let mut cursor = self.masked_prefix;
        for (start, end, pat) in spans {
            if start < cursor {
                cursor = cursor.max(end);
                continue;
            }
            out.extend_from_slice(&self.pending[cursor..start]);
            out.extend_from_slice(&self.masker.replacements[pat]);
            cursor = end;
        }
        out.extend_from_slice(&self.pending[cursor..]);
        self.zeroize_pending();
        out
    }
}

impl Drop for MaskStream {
    fn drop(&mut self) {
        self.zeroize_pending();
    }
}

#[cfg(test)]
mod tests {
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
}
