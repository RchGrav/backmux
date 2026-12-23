//! Clean human-readable VT transcript rendering + Vault secret masking.

use crate::vault::mask::SecretMasker;
use crate::vault::Vault;
use serde_json::Value;
use std::fs;
use std::path::Path;

pub(crate) fn load_masker(store: Option<&Path>) -> SecretMasker {
    let Some(store) = store else {
        return SecretMasker::default();
    };
    let vdir = store.join("vault");
    if !vdir.exists() {
        return SecretMasker::default();
    }
    Vault::open(vdir)
        .and_then(|v| v.masker())
        .unwrap_or_default()
}

/// Render raw VT bytes into clean, human-readable UTF-8 text via `PinotVt`
/// and apply Vault secret masking when a store directory is supplied.
pub fn clean_and_mask_vt_bytes(
    store: Option<&Path>,
    raw: &[u8],
    rows: u16,
    cols: u16,
    is_pty: bool,
) -> String {
    let cleaned = th::pinot::clean_log::clean_vt_bytes(raw, rows, cols, is_pty);
    let masker = load_masker(store);
    masker.mask_str(&cleaned)
}

/// Mask an already-rendered transcript string using the store's Vault secrets.
pub fn mask_transcript(store: Option<&Path>, text: &str) -> String {
    let masker = load_masker(store);
    masker.mask_str(text)
}

/// Read `(rows, cols, is_pty)` from `<record_dir>/<id>.json` when available,
/// defaulting to `(0, 0, true)` when the process record was purged or absent.
pub fn record_term_meta(record_dir: &Path, id: &str) -> (u16, u16, bool) {
    let path = record_dir.join(format!("{id}.json"));
    let Ok(raw) = fs::read_to_string(path) else {
        return (0, 0, true);
    };
    let Ok(v) = serde_json::from_str::<Value>(&raw) else {
        return (0, 0, true);
    };
    let u16_field = |obj: &str, key: &str| {
        v.get(obj)
            .and_then(|o| o.get(key))
            .and_then(Value::as_u64)
            .and_then(|n| u16::try_from(n).ok())
            .filter(|&n| n > 0)
    };
    let rows = u16_field("term", "rows")
        .or_else(|| u16_field("recipe", "size_rows"))
        .unwrap_or(0);
    let cols = u16_field("term", "cols")
        .or_else(|| u16_field("recipe", "size_cols"))
        .unwrap_or(0);
    let is_pty = v
        .get("has_term")
        .and_then(Value::as_bool)
        .or_else(|| {
            v.get("recipe")
                .and_then(|r| r.get("mode_tty"))
                .and_then(Value::as_bool)
        })
        .unwrap_or(true);
    (rows, cols, is_pty)
}
