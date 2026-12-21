//! Launch-provenance masked `.env` Vault uncovering (BM-62).
//!
//! Masked `.env` line format:
//! `<ENV_KEY>=bmv1:<vault_name>:<masked_5char_tail>`
//! where `<masked_5char_tail>` is `...<last5>` (or `...` when secret length <= 5).
//! Raw secrets are uncovered ONLY for verified Backmux-launched child/descendant
//! processes matching an exact `agent_registry` command and matching 5-char tail.

use crate::agent_registry::{verify_registry_command, NativeAgentManifest};
use crate::vault::{validate_secret_name, Vault};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
const MAX_DESCENDANT_DEPTH: u8 = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaskedDotenvEntry {
    pub env_key: String,
    pub vault_name: String,
    pub masked_tail: String,
}

/// Returns `...<last5>` for secrets longer than 5 characters, else `...`.
pub fn masked_tail(secret: &str) -> String {
    let count = secret.chars().count();
    if count <= 5 {
        return "...".to_string();
    }
    let tail: String = secret.chars().skip(count - 5).collect();
    format!("...{tail}")
}

/// Atomically writes a `0600` masked `.env` file containing zero plaintext secrets.
pub fn write_masked_dotenv(
    path: &Path,
    mappings: &[(&str, &str)],
    vault: &Vault,
) -> Result<usize, String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
    }
    let mut out = String::new();
    let mut written = 0usize;
    for &(env_key, vault_name) in mappings {
        if !valid_env_key(env_key) {
            return Err(format!("invalid env key: {env_key}"));
        }
        validate_secret_name(vault_name).map_err(|e| e.to_string())?;
        let Some(secret) = vault.get(vault_name) else {
            return Err(format!("vault secret not found: {vault_name}"));
        };
        out.push_str(&format!(
            "{env_key}=bmv1:{vault_name}:{}\n",
            masked_tail(secret)
        ));
        written += 1;
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("env.tmp.{}.{seq}", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| format!("cannot create masked .env tmp: {e}"))?;
    file.write_all(out.as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("cannot write masked .env: {e}")
        })?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("cannot replace masked .env: {e}")
    })?;
    Ok(written)
}

pub fn parse_masked_dotenv(text: &str) -> Vec<MaskedDotenvEntry> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if !valid_env_key(key) {
            continue;
        }
        let Some(rest) = val.trim().strip_prefix("bmv1:") else {
            continue;
        };
        let Some((vault_name, tail)) = rest.split_once(':') else {
            continue;
        };
        if validate_secret_name(vault_name).is_ok() && tail.starts_with("...") {
            out.push(MaskedDotenvEntry {
                env_key: key.to_string(),
                vault_name: vault_name.to_string(),
                masked_tail: tail.to_string(),
            });
        }
    }
    out
}

fn valid_env_key(k: &str) -> bool {
    let mut bytes = k.bytes();
    k.len() <= 128
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[cfg(target_os = "linux")]
fn parent_pid(pid: u32) -> Option<u32> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after = stat.rsplit_once(')')?.1;
    let ppid_str = after.split_whitespace().nth(1)?;
    ppid_str.parse::<u32>().ok()
}

#[cfg(target_os = "macos")]
fn parent_pid(pid: u32) -> Option<u32> {
    const PROC_PIDTBSDINFO: libc::c_int = 3;
    const PROC_BSDINFO_SIZE: usize = 136;
    const PBI_PPID_OFFSET: usize = 16;
    extern "C" {
        fn proc_pidinfo(
            pid: libc::c_int,
            flavor: libc::c_int,
            arg: u64,
            buffer: *mut libc::c_void,
            buffersize: libc::c_int,
        ) -> libc::c_int;
    }
    let mut buf = [0u8; PROC_BSDINFO_SIZE];
    let n = unsafe {
        proc_pidinfo(
            pid as libc::c_int,
            PROC_PIDTBSDINFO,
            0,
            buf.as_mut_ptr().cast(),
            PROC_BSDINFO_SIZE as libc::c_int,
        )
    };
    if n < (PBI_PPID_OFFSET + 4) as libc::c_int {
        return None;
    }
    let ppid = u32::from_ne_bytes([
        buf[PBI_PPID_OFFSET],
        buf[PBI_PPID_OFFSET + 1],
        buf[PBI_PPID_OFFSET + 2],
        buf[PBI_PPID_OFFSET + 3],
    ]);
    (ppid > 0).then_some(ppid)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn parent_pid(_pid: u32) -> Option<u32> {
    None
}

/// Returns true iff `pid` equals `ancestor_pid` or descends from it within `MAX_DESCENDANT_DEPTH` hops.
pub fn is_descendant_of(pid: u32, ancestor_pid: u32) -> bool {
    if pid == 0 || ancestor_pid == 0 {
        return false;
    }
    let mut cur = pid;
    for _ in 0..MAX_DESCENDANT_DEPTH {
        if cur == ancestor_pid {
            return true;
        }
        let Some(ppid) = parent_pid(cur) else {
            return false;
        };
        if ppid <= 1 || ppid == cur {
            return ppid == ancestor_pid;
        }
        cur = ppid;
    }
    false
}

/// Uncovers masked `.env` entries ONLY when:
/// 1. `program` matches `registry_id` in `manifest`,
/// 2. `child_pid` is `launcher_pid` or a verified live descendant of `launcher_pid`, and
/// 3. each entry exists in `vault` and matches its 5-character masked tail.
///
/// Returns `(env_pairs, masker_pairs)` where `masker_pairs` are `(vault_name, secret_value)`.
#[allow(clippy::type_complexity)]
pub fn uncover_for_verified_launch(
    entries: &[MaskedDotenvEntry],
    vault: &Vault,
    registry_id: &str,
    program: &str,
    child_pid: u32,
    launcher_pid: u32,
    manifest: &NativeAgentManifest,
) -> Result<(Vec<(String, String)>, Vec<(String, String)>), String> {
    if !verify_registry_command(registry_id, program, manifest) {
        return Err("command does not match verified agent registry entry".into());
    }
    if !is_descendant_of(child_pid, launcher_pid) {
        return Err("process is not a verified descendant of Backmux launcher".into());
    }
    let mut env_pairs = Vec::with_capacity(entries.len());
    let mut mask_pairs = Vec::with_capacity(entries.len());
    for entry in entries {
        let Some(secret) = vault.get(&entry.vault_name) else {
            return Err(format!("vault secret missing: {}", entry.vault_name));
        };
        if masked_tail(secret) != entry.masked_tail {
            return Err(format!("masked tail mismatch for {}", entry.vault_name));
        }
        env_pairs.push((entry.env_key.clone(), secret.to_string()));
        mask_pairs.push((entry.vault_name.clone(), secret.to_string()));
    }
    Ok((env_pairs, mask_pairs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_registry::builtin_manifest;

    #[test]
    fn write_parse_and_verify_masked_dotenv_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = Vault::open(dir.path().join("vault")).unwrap();
        vault.set("anthropic-api-key", "sk-ant-secret-xyz99").unwrap();
        let dotenv = dir.path().join(".env");
        assert_eq!(
            write_masked_dotenv(&dotenv, &[("ANTHROPIC_API_KEY", "anthropic-api-key")], &vault).unwrap(),
            1
        );
        let text = fs::read_to_string(&dotenv).unwrap();
        assert!(!text.contains("secret-xyz99"));
        assert_eq!(text.trim(), "ANTHROPIC_API_KEY=bmv1:anthropic-api-key:...xyz99");

        let parsed = parse_masked_dotenv(&text);
        let manifest = builtin_manifest();
        let rid = "backmux-registry://native/claude@latest";
        let pid = std::process::id();
        let (env, mask) = uncover_for_verified_launch(&parsed, &vault, rid, "/usr/local/bin/claude", pid, pid, &manifest).unwrap();
        assert_eq!(env, vec![("ANTHROPIC_API_KEY".into(), "sk-ant-secret-xyz99".into())]);
        assert_eq!(mask[0].0, "anthropic-api-key");

        // Unverified binary rejected.
        assert!(uncover_for_verified_launch(&parsed, &vault, rid, "/tmp/impostor", pid, pid, &manifest).is_err());
        // Unrelated PID ancestry rejected.
        assert!(uncover_for_verified_launch(&parsed, &vault, rid, "claude", pid, u32::MAX - 7, &manifest).is_err());
        // Tail mismatch rejected.
        let mut bad = parsed.clone();
        bad[0].masked_tail = "...00000".into();
        assert!(uncover_for_verified_launch(&bad, &vault, rid, "claude", pid, pid, &manifest).is_err());
    }

    #[test]
    fn short_secrets_stay_fully_masked() {
        assert_eq!(masked_tail("12345"), "...");
        assert_eq!(masked_tail("123456"), "...23456");
    }
}
