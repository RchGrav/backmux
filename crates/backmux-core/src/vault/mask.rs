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
/// Minimum held partial-prefix length (in bytes) masked at stream end.
const MIN_PARTIAL_EOF_MASK_LEN: usize = 4;

/// Immutable compiled masker that replaces active secret values with
/// `[secret:NAME]`.
#[derive(Default)]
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

mod window;

impl SecretMasker {
    pub(crate) fn is_empty(&self) -> bool {
        self.ac.is_none()
    }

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
            return Ok(Self::default());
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

    /// Avoid copying owned text when the vault has no active patterns.
    pub(crate) fn mask_owned(&self, text:String)->String{
        if self.ac.is_none(){text}else{self.mask_str(&text)}
    }

    /// Convenience wrapper for UTF-8 strings.
    pub fn mask_str(&self, input: &str) -> String {
        let masked = self.mask_bytes(input.as_bytes());
        String::from_utf8(masked)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
    }

    /// Returns `(len, pattern_idx)` for the longest suffix of `tail` that is a
    /// proper prefix of any registered secret pattern, or `None`.
    fn longest_prefix_suffix_match(&self, tail: &[u8]) -> Option<(usize, usize)> {
        if tail.is_empty() || self.patterns.is_empty() {
            return None;
        }
        let max_check = tail.len().min(self.max_pattern_len.saturating_sub(1));
        for len in (1..=max_check).rev() {
            let suffix = &tail[tail.len() - len..];
            if let Some(pat) = self
                .patterns
                .iter()
                .position(|p| p.len() > len && p.starts_with(suffix))
            {
                return Some((len, pat));
            }
        }
        None
    }

    /// Returns the length of the longest suffix of `tail` that is a proper
    /// prefix of any registered secret pattern.
    fn longest_prefix_suffix(&self, tail: &[u8]) -> usize {
        self.longest_prefix_suffix_match(tail)
            .map_or(0, |(len, _)| len)
    }
}

/// Recursively masks all string keys and values inside a JSON value.
pub fn mask_json_value(val: &mut Value, masker: &SecretMasker) {
    if masker.ac.is_none() {
        return;
    }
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

    pub(crate) fn has_tail(&self) -> bool {
        !self.pending.is_empty()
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
    ///
    /// A held partial match of at least `MIN_PARTIAL_EOF_MASK_LEN` (4) bytes is
    /// replaced with `[secret:NAME]`; 1–3 trailing prefix bytes are emitted plain.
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
        if cursor < self.pending.len() {
            if let Some((plen, pat)) = self.masker.longest_prefix_suffix_match(&self.pending) {
                if plen >= MIN_PARTIAL_EOF_MASK_LEN {
                    let prefix_start = self.pending.len() - plen;
                    if prefix_start > cursor {
                        out.extend_from_slice(&self.pending[cursor..prefix_start]);
                    }
                    out.extend_from_slice(&self.masker.replacements[pat]);
                } else {
                    out.extend_from_slice(&self.pending[cursor..]);
                }
            } else {
                out.extend_from_slice(&self.pending[cursor..]);
            }
        }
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
#[path = "mask_tests.rs"]
mod tests;
