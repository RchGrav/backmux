//! Indexed and plain `.log` export helpers shared by `crates/backmux/src/export.rs`.

use std::fs;
use std::path::Path;

const ZSTD_MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];

pub(super) fn read_plain_log_or_reject_zstd(log_path: &Path) -> Result<Vec<u8>, String> {
    if !log_path.is_file() {
        return Err(format!("Log file not found: {}", log_path.display()));
    }
    let bytes = fs::read(log_path).map_err(|e| format!("Failed to read log: {e}"))?;
    if bytes.starts_with(&ZSTD_MAGIC) {
        return Err(
            "Compressed .log requires its process record/index to decompress safely.".into(),
        );
    }
    Ok(bytes)
}

pub(super) fn export_process_log_kind(
    id: &str,
    record_dir: &Path,
    log_path: &Path,
    kind: &str,
    run_mgr: impl FnOnce(&str, &str, &str) -> Result<i32, String>,
) -> Result<Vec<u8>, String> {
    let rec_path = record_dir.join(format!("{id}.json"));
    let idx_path = log_path.with_extension("log.idx");
    if rec_path.is_file() || idx_path.is_file() {
        let dir = tempfile::Builder::new()
            .prefix("bm-exp-log-")
            .tempdir()
            .map_err(|e| e.to_string())?;
        let out = dir.path().join("out.log");
        let out_s = out.to_str().ok_or("Invalid temp path.")?;
        let rc = run_mgr(id, kind, out_s)?;
        if rc != 0 {
            return Err(format!("Log export failed (exit {rc})."));
        }
        return fs::read(&out).map_err(|e| format!("Failed to read exported log: {e}"));
    }
    read_plain_log_or_reject_zstd(log_path)
}
