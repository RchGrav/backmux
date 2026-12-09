//! Slice and streaming secret masker built on Aho-Corasick
//! (`MatchKind::LeftmostLongest`).
//!
//! Any occurrence of an active non-empty secret value is replaced with
//! `[secret:NAME]`.

use std::sync::Arc;

use aho_corasick::{AhoCorasick, MatchKind};
use serde_json::Value;
use zeroize::Zeroize;

use crate::vault::VaultError;

/// Immutable compiled masker that replaces active secret values with
/// `[secret:NAME]`.
pub struct SecretMasker {
    ac: Option<AhoCorasick>,
    replacements: Vec<Vec<u8>>,
    max_pattern_len: usize,
}

impl SecretMasker {
    /// Builds a masker from `(name, value)` pairs. Empty values are ignored.
    /// When duplicate values exist, the first pair in iteration order wins.
    pub fn from_pairs<'a, I>(pairs: I) -> Result<Self, VaultError>
    where
        I: IntoIterator<Item = (&'a str, &'a str)>,
    {
        let mut patterns: Vec<&[u8]> = Vec::new();
        let mut replacements: Vec<Vec<u8>> = Vec::new();
        let mut max_pattern_len: usize = 0;

        for (name, value) in pairs {
            if value.is_empty() {
                continue;
            }
            let bytes = value.as_bytes();
            if bytes.len() > max_pattern_len {
                max_pattern_len = bytes.len();
            }
            patterns.push(bytes);
            replacements.push(format!("[secret:{name}]").into_bytes());
        }

        if patterns.is_empty() {
            return Ok(Self {
                ac: None,
                replacements: Vec::new(),
                max_pattern_len: 0,
            });
        }

        let ac = AhoCorasick::builder()
            .match_kind(MatchKind::LeftmostLongest)
            .build(&patterns)
            .map_err(|e| VaultError::Internal(format!("failed to build secret masker: {e}")))?;

        Ok(Self {
            ac: Some(ac),
            replacements,
            max_pattern_len,
        })
    }

    /// Masks all occurrences of active secrets in `input`.
    pub fn mask_bytes(&self, input: &[u8]) -> Vec<u8> {
        let Some(ac) = &self.ac else {
            return input.to_vec();
        };
        if input.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(input.len());
        let mut cursor = 0;
        for mat in ac.find_iter(input) {
            out.extend_from_slice(&input[cursor..mat.start()]);
            out.extend_from_slice(&self.replacements[mat.pattern().as_usize()]);
            cursor = mat.end();
        }
        out.extend_from_slice(&input[cursor..]);
        out
    }

    /// Convenience wrapper for UTF-8 strings.
    pub fn mask_str(&self, input: &str) -> String {
        let masked = self.mask_bytes(input.as_bytes());
        // SAFETY/invariant: input is valid UTF-8, all patterns are valid UTF-8
        // (so match boundaries fall on UTF-8 char boundaries), and all
        // replacements are valid UTF-8.
        String::from_utf8(masked).unwrap_or_else(|e| {
            String::from_utf8_lossy(e.as_bytes()).into_owned()
        })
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
/// boundaries without leaking partial matches.
pub struct MaskStream {
    masker: Arc<SecretMasker>,
    pending: Vec<u8>,
}

impl MaskStream {
    pub fn new(masker: Arc<SecretMasker>) -> Self {
        Self {
            masker,
            pending: Vec::new(),
        }
    }

    /// Appends `chunk` and returns all bytes that are guaranteed not to be part
    /// of a secret spanning into a future chunk.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<u8> {
        let Some(ac) = &self.masker.ac else {
            return chunk.to_vec();
        };
        if chunk.is_empty() {
            return Vec::new();
        }

        self.pending.extend_from_slice(chunk);
        let max_len = self.masker.max_pattern_len;
        let safe_limit = self.pending.len().saturating_sub(max_len.saturating_sub(1));
        if safe_limit == 0 {
            return Vec::new();
        }

        let mut out = Vec::new();
        let mut cursor = 0;

        for mat in ac.find_iter(&self.pending) {
            // A match starting at or after `safe_limit` might be superseded by
            // a longer match once more bytes arrive.
            if mat.start() >= safe_limit {
                break;
            }
            // Because `mat.start() < safe_limit`, `mat.start() + max_len <= pending.len()`.
            // Therefore no longer secret starting at `mat.start()` can extend past `pending`.
            out.extend_from_slice(&self.pending[cursor..mat.start()]);
            out.extend_from_slice(&self.masker.replacements[mat.pattern().as_usize()]);
            cursor = mat.end();
        }

        if cursor < safe_limit {
            out.extend_from_slice(&self.pending[cursor..safe_limit]);
            cursor = safe_limit;
        }

        if cursor > 0 {
            self.pending.drain(..cursor);
        }

        out
    }

    fn zeroize_pending(&mut self) {
        let cap = self.pending.capacity();
        if cap > 0 {
            self.pending.resize(cap, 0);
            self.pending.zeroize();
            self.pending.clear();
        }
    }

    /// Flushes all remaining buffered bytes at end-of-stream.
    pub fn finish(&mut self) -> Vec<u8> {
        if self.pending.is_empty() {
            self.zeroize_pending();
            return Vec::new();
        }
        let out = self.masker.mask_bytes(&self.pending);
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
    fn masks_longest_leftmost_match() {
        let masker = SecretMasker::from_pairs([
            ("SHORT", "sk-123"),
            ("LONG", "sk-123456"),
            ("EMPTY", ""),
        ])
        .unwrap();

        assert_eq!(
            masker.mask_str("key=sk-123456 and sk-123!"),
            "key=[secret:LONG] and [secret:SHORT]!"
        );
    }

    #[test]
    fn empty_masker_passes_through() {
        let masker = SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>()).unwrap();
        assert_eq!(masker.mask_str("unchanged text"), "unchanged text");
    }

    #[test]
    fn streaming_matches_whole_buffer_for_every_split() {
        let masker = Arc::new(
            SecretMasker::from_pairs([
                ("SHORT", "abc"),
                ("LONG", "abcdef"),
                ("TOKEN", "tok_99999"),
            ])
            .unwrap(),
        );
        let input = b"start abc middle abcdef end tok_99999 tail abc";
        let expected = masker.mask_bytes(input);

        // Single-byte chunks
        let mut stream = MaskStream::new(Arc::clone(&masker));
        let mut actual = Vec::new();
        for byte in input.chunks(1) {
            actual.extend_from_slice(&stream.push(byte));
        }
        actual.extend_from_slice(&stream.finish());
        assert_eq!(actual, expected);

        // Every 2-way split point
        for split in 0..=input.len() {
            let mut s = MaskStream::new(Arc::clone(&masker));
            let mut out = s.push(&input[..split]);
            out.extend_from_slice(&s.push(&input[split..]));
            out.extend_from_slice(&s.finish());
            assert_eq!(out, expected, "mismatch at split {split}");
        }
    }
}
