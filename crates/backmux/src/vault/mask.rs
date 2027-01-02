//! Slice and streaming secret masker backed by pure-Blood Aho-Corasick
//! (`backmux.vault.SecretMasker` & `MaskStreamState` via `blood/cabi`).
//!
//! Any occurrence of an active secret value of at least `MIN_SECRET_LEN` (8)
//! bytes is replaced with `[secret:NAME]`. Overlapping matches are merged so
//! adjacent or overlapping secrets never leak a tail.

use std::sync::Arc;

use serde_json::Value;
use zeroize::Zeroize;

use crate::blood_ffi;
use crate::vault::VaultError;

/// Minimum secret length (in bytes) eligible for output masking.
pub const MIN_SECRET_LEN: usize = 8;

/// Immutable compiled masker that replaces active secret values with
/// `[secret:NAME]`.
#[derive(Default)]
pub struct SecretMasker {
    handle: u64,
    max_pattern_len: usize,
}

unsafe impl Send for SecretMasker {}
unsafe impl Sync for SecretMasker {}

impl Drop for SecretMasker {
    fn drop(&mut self) {
        if self.handle != 0 {
            unsafe { blood_ffi::bm_blood_masker_free(self.handle) };
            self.handle = 0;
        }
    }
}

impl SecretMasker {
    pub(crate) fn is_empty(&self) -> bool {
        self.handle == 0 || unsafe { blood_ffi::bm_blood_masker_is_empty(self.handle) }
    }

    /// Builds a masker from `(name, value)` pairs. Values shorter than
    /// `MIN_SECRET_LEN` (8 bytes) are ignored to avoid garbling normal output.
    pub fn from_pairs<'a, I>(pairs: I) -> Result<Self, VaultError>
    where
        I: IntoIterator<Item = (&'a str, &'a str)>,
    {
        let mut packed: Vec<u8> = Vec::new();
        let mut any = false;
        for (name, value) in pairs {
            if value.len() < MIN_SECRET_LEN {
                continue;
            }
            any = true;
            packed.extend_from_slice(&(name.len() as u32).to_le_bytes());
            packed.extend_from_slice(name.as_bytes());
            packed.extend_from_slice(&(value.len() as u32).to_le_bytes());
            packed.extend_from_slice(value.as_bytes());
        }
        if !any {
            return Ok(Self::default());
        }
        let handle = unsafe { blood_ffi::bm_blood_masker_new(packed.as_ptr(), packed.len()) };
        packed.zeroize();
        if handle == 0 {
            return Err(VaultError::Internal("failed to build Blood secret masker".to_string()));
        }
        let max_pattern_len = unsafe { blood_ffi::bm_blood_masker_max_pattern_len(handle) } as usize;
        Ok(Self {
            handle,
            max_pattern_len,
        })
    }

    /// Returns sorted disjoint `(start, end)` byte ranges of all matched
    /// secrets in `input` (overlapping matches merged).
    pub fn match_ranges(&self, input: &[u8]) -> Vec<(usize, usize)> {
        if self.handle == 0 || input.is_empty() {
            return Vec::new();
        }
        let mut pairs = vec![0u64; 32];
        let mut needed = 0u64;
        let rc = unsafe {
            blood_ffi::bm_blood_masker_match_ranges(
                self.handle,
                input.as_ptr(),
                input.len(),
                pairs.as_mut_ptr(),
                pairs.len(),
                &mut needed,
            )
        };
        if rc != 0 && needed > 0 {
            pairs.resize(needed as usize, 0);
            let rc2 = unsafe {
                blood_ffi::bm_blood_masker_match_ranges(
                    self.handle,
                    input.as_ptr(),
                    input.len(),
                    pairs.as_mut_ptr(),
                    pairs.len(),
                    &mut needed,
                )
            };
            if rc2 != 0 {
                return Vec::new();
            }
        }
        pairs.truncate(needed as usize);
        pairs
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| (c[0] as usize, c[1] as usize))
            .collect()
    }

    /// Masks all occurrences of active secrets in `input`.
    pub fn mask_bytes(&self, input: &[u8]) -> Vec<u8> {
        if self.handle == 0 || input.is_empty() {
            return input.to_vec();
        }
        let mut out = vec![0u8; input.len().saturating_add(64)];
        let mut out_len = 0u64;
        let rc = unsafe {
            blood_ffi::bm_blood_masker_apply(
                self.handle,
                input.as_ptr(),
                input.len(),
                out.as_mut_ptr(),
                out.len(),
                &mut out_len,
            )
        };
        if rc != 0 && out_len > 0 {
            out.resize(out_len as usize, 0);
            let _ = unsafe {
                blood_ffi::bm_blood_masker_apply(
                    self.handle,
                    input.as_ptr(),
                    input.len(),
                    out.as_mut_ptr(),
                    out.len(),
                    &mut out_len,
                )
            };
        }
        out.truncate(out_len as usize);
        out
    }

    /// Avoid copying owned text when the vault has no active patterns.
    pub(crate) fn mask_owned(&self, text: String) -> String {
        if self.handle == 0 {
            text
        } else {
            self.mask_str(&text)
        }
    }

    /// Convenience wrapper for UTF-8 strings.
    pub fn mask_str(&self, input: &str) -> String {
        let masked = self.mask_bytes(input.as_bytes());
        String::from_utf8(masked)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
    }
}

/// Recursively masks all string keys and values inside a JSON value.
pub fn mask_json_value(val: &mut Value, masker: &SecretMasker) {
    if masker.handle == 0 {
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
    /// secret spanning into a future chunk.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<u8> {
        if self.masker.handle == 0 {
            return chunk.to_vec();
        }
        if chunk.is_empty() {
            return Vec::new();
        }
        let mut out = vec![0u8; self.pending.len().saturating_add(chunk.len()).saturating_add(64)];
        let mut new_pending = vec![0u8; self.masker.max_pattern_len.saturating_add(64)];
        let mut out_len = 0u64;
        let mut new_pending_len = 0u64;
        let mut new_mp = 0u64;
        let rc = unsafe {
            blood_ffi::bm_blood_mask_stream_push(
                self.masker.handle,
                self.pending.as_ptr(),
                self.pending.len(),
                self.masked_prefix as u64,
                chunk.as_ptr(),
                chunk.len(),
                out.as_mut_ptr(),
                out.len(),
                &mut out_len,
                new_pending.as_mut_ptr(),
                new_pending.len(),
                &mut new_pending_len,
                &mut new_mp,
            )
        };
        if rc != 0 {
            out.resize(out_len as usize, 0);
            new_pending.resize(new_pending_len as usize, 0);
            let _ = unsafe {
                blood_ffi::bm_blood_mask_stream_push(
                    self.masker.handle,
                    self.pending.as_ptr(),
                    self.pending.len(),
                    self.masked_prefix as u64,
                    chunk.as_ptr(),
                    chunk.len(),
                    out.as_mut_ptr(),
                    out.len(),
                    &mut out_len,
                    new_pending.as_mut_ptr(),
                    new_pending.len(),
                    &mut new_pending_len,
                    &mut new_mp,
                )
            };
        }
        self.zeroize_pending();
        new_pending.truncate(new_pending_len as usize);
        self.pending = new_pending;
        self.masked_prefix = new_mp as usize;
        out.truncate(out_len as usize);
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
        let mut out = vec![0u8; self.pending.len().saturating_add(64)];
        let mut out_len = 0u64;
        let rc = unsafe {
            blood_ffi::bm_blood_mask_stream_finish(
                self.masker.handle,
                self.pending.as_ptr(),
                self.pending.len(),
                self.masked_prefix as u64,
                out.as_mut_ptr(),
                out.len(),
                &mut out_len,
            )
        };
        if rc != 0 && out_len > 0 {
            out.resize(out_len as usize, 0);
            let _ = unsafe {
                blood_ffi::bm_blood_mask_stream_finish(
                    self.masker.handle,
                    self.pending.as_ptr(),
                    self.pending.len(),
                    self.masked_prefix as u64,
                    out.as_mut_ptr(),
                    out.len(),
                    &mut out_len,
                )
            };
        }
        self.zeroize_pending();
        out.truncate(out_len as usize);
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
