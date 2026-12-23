//! Format 6 (`.th6` / `.runs`) and indexed `.log` export helpers.

use crate::vault::mask::SecretMasker;
use crate::vault::Vault;
use std::fs::{self, File};
use std::path::Path;
use th::io::FileStorage;
use th::reader::Reader;
use th::rec::file::Recording;

const ZSTD_MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];

fn load_masker(store: &Path) -> SecretMasker {
    let vdir = store.join("vault");
    if !vdir.exists() {
        return SecretMasker::default();
    }
    Vault::open(vdir)
        .and_then(|v| v.masker())
        .unwrap_or_default()
}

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

pub(super) fn export_process_archive(
    id: &str,
    th6_path: &Path,
    th6_tail_path: &Path,
    runs_path: &Path,
    run_mgr: impl FnOnce(&str, &str, &str) -> Result<i32, String>,
) -> Result<(&'static str, Vec<u8>), String> {
    let closing_path = {
        let mut s = th6_path.as_os_str().to_owned();
        s.push(".closing");
        std::path::PathBuf::from(s)
    };
    let has_live_sidecar = th6_tail_path.is_file() || closing_path.is_file();
    if has_live_sidecar {
        let dir = tempfile::Builder::new()
            .prefix("bm-exp-arch-")
            .tempdir()
            .map_err(|e| e.to_string())?;
        let out = dir.path().join("out.th6");
        let out_s = out.to_str().ok_or("Invalid temp path.")?;
        let rc = run_mgr(id, "archive", out_s)?;
        if rc != 0 {
            return Err(format!("Archive export failed (exit {rc})."));
        }
        let bytes = fs::read(&out).map_err(|e| format!("Failed to read exported archive: {e}"))?;
        return Ok(("th6", bytes));
    }
    if th6_path.is_file() {
        let bytes = fs::read(th6_path).map_err(|e| format!("Failed to read .th6: {e}"))?;
        return Ok(("th6", bytes));
    }
    if runs_path.is_file() {
        let bytes = fs::read(runs_path).map_err(|e| format!("Failed to read .runs: {e}"))?;
        return Ok(("runs", bytes));
    }
    Err("Target has no screen recording archive; use --format log or --format text.".into())
}

pub(super) fn render_th6_text(
    store: &Path,
    th6_path: &Path,
    runs_path: &Path,
) -> Result<String, String> {
    let mut rec = Recording::open(th6_path).map_err(|e| format!("Cannot open .th6: {e:?}"))?;
    let runs_file = File::open(runs_path).map_err(|e| format!("Cannot open .runs: {e}"))?;
    let runs = Reader::open(FileStorage::new(runs_file))
        .map_err(|e| format!("Cannot read .runs: {e:?}"))?;
    let masker = load_masker(store);
    let mut out = String::new();
    rec.run_text_page(&runs, Some(0), usize::MAX, |_, _, _, line| {
        out.push_str(&masker.mask_str(line));
        out.push('\n');
        true
    })
    .map_err(|e| format!("Cannot render .th6 transcript: {e:?}"))?;
    Ok(out)
}
