//! Machine ID and account identity discovery for vault key derivation.
//!
//! - WSL: Windows `MachineGuid` via `/mnt/c/Windows/System32/reg.exe` (no fallback).
//! - Linux: `/etc/machine-id` (error if missing or empty).
//! - macOS: `IOPlatformUUID` via `/usr/sbin/ioreg`.

#[cfg(test)]
use std::cell::RefCell;
use std::fs;
use std::process::Command;

use crate::vault::VaultError;

#[cfg(target_os = "linux")]
const WSL_REG_EXE: &str = "/mnt/c/Windows/System32/reg.exe";

#[cfg(test)]
thread_local! {
    static TEST_MACHINE_ID: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Runs `f` with a thread-local machine ID override for deterministic tests.
#[cfg(test)]
pub(crate) fn with_machine_id_override<F, R>(id: impl Into<String>, f: F) -> R
where
    F: FnOnce() -> R,
{
    struct Guard(Option<String>);
    impl Drop for Guard {
        fn drop(&mut self) {
            TEST_MACHINE_ID.with(|cell| {
                *cell.borrow_mut() = self.0.take();
            });
        }
    }

    let prev = TEST_MACHINE_ID.with(|cell| cell.borrow_mut().replace(id.into()));
    let _guard = Guard(prev);
    f()
}

/// Current user account identity bound into the vault key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountIdentity {
    pub uid: u32,
    pub username: String,
}

/// Returns the platform machine ID used to derive the vault key.
pub fn read_machine_id() -> Result<String, VaultError> {
    #[cfg(test)]
    if let Some(override_id) = TEST_MACHINE_ID.with(|cell| cell.borrow().clone()) {
        if override_id.trim().is_empty() {
            return Err(VaultError::MachineId(
                "machine ID override is empty".to_string(),
            ));
        }
        return Ok(override_id);
    }

    read_platform_machine_id()
}

#[cfg(target_os = "linux")]
fn read_platform_machine_id() -> Result<String, VaultError> {
    if is_wsl() {
        return read_wsl_machine_guid();
    }
    read_linux_machine_id()
}

#[cfg(target_os = "macos")]
fn read_platform_machine_id() -> Result<String, VaultError> {
    let output = Command::new("/usr/sbin/ioreg")
        .args(["-rd1", "-c", "IOPlatformExpertDevice"])
        .output()
        .map_err(|e| {
            VaultError::MachineId(format!("failed to run ioreg for IOPlatformUUID: {e}"))
        })?;
    if !output.status.success() {
        return Err(VaultError::MachineId(format!(
            "ioreg exited with status {}",
            output.status
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_ioreg_platform_uuid(&stdout).ok_or_else(|| {
        VaultError::MachineId("IOPlatformUUID not found in ioreg output".to_string())
    })
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn read_platform_machine_id() -> Result<String, VaultError> {
    Err(VaultError::MachineId(
        "machine ID lookup is not supported on this platform".to_string(),
    ))
}

#[cfg(target_os = "linux")]
pub(crate) fn is_wsl() -> bool {
    if std::env::var_os("WSL_INTEROP").is_some() {
        return true;
    }
    if let Ok(version) = fs::read_to_string("/proc/version") {
        let lower = version.to_ascii_lowercase();
        if lower.contains("microsoft") || lower.contains("wsl") {
            return true;
        }
    }
    false
}

#[cfg(not(target_os = "linux"))]
#[allow(dead_code)]
pub(crate) fn is_wsl() -> bool {
    false
}

#[cfg(target_os = "linux")]
fn read_wsl_machine_guid() -> Result<String, VaultError> {
    let output = Command::new(WSL_REG_EXE)
        .args([
            "query",
            r"HKLM\SOFTWARE\Microsoft\Cryptography",
            "/v",
            "MachineGuid",
        ])
        .output()
        .map_err(|e| {
            VaultError::MachineId(format!(
                "vault requires WSL Windows interop to read MachineGuid ({WSL_REG_EXE}): {e}; \
                 will not fall back to /etc/machine-id"
            ))
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(VaultError::MachineId(format!(
            "vault requires WSL Windows interop to read MachineGuid; reg.exe failed ({}): {}; \
             will not fall back to /etc/machine-id",
            output.status,
            stderr.trim()
        )));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_reg_machine_guid(&stdout).ok_or_else(|| {
        VaultError::MachineId(
            "vault requires WSL Windows interop to read MachineGuid; reg.exe returned no \
             MachineGuid value; will not fall back to /etc/machine-id"
                .to_string(),
        )
    })
}

#[cfg(target_os = "linux")]
fn read_linux_machine_id() -> Result<String, VaultError> {
    let raw = fs::read_to_string("/etc/machine-id").map_err(|e| {
        VaultError::MachineId(format!("failed to read /etc/machine-id: {e}"))
    })?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(VaultError::MachineId(
            "/etc/machine-id is empty; cannot derive vault key".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

/// Parses `MachineGuid` from Windows `reg.exe query` output.
pub(crate) fn parse_reg_machine_guid(stdout: &str) -> Option<String> {
    for line in stdout.lines() {
        let mut parts = line.split_whitespace();
        let Some(name) = parts.next() else {
            continue;
        };
        if !name.eq_ignore_ascii_case("MachineGuid") {
            continue;
        }
        let Some(_reg_type) = parts.next() else {
            continue;
        };
        let Some(value) = parts.next() else {
            continue;
        };
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

/// Parses `IOPlatformUUID` from macOS `ioreg -rd1 -c IOPlatformExpertDevice` output.
#[allow(dead_code)]
pub(crate) fn parse_ioreg_platform_uuid(stdout: &str) -> Option<String> {
    for line in stdout.lines() {
        if !line.contains("IOPlatformUUID") {
            continue;
        }
        let Some((_, rhs)) = line.split_once('=') else {
            continue;
        };
        let trimmed = rhs.trim().trim_matches('"').trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

/// Reads the current numeric UID and username without invoking NSS `getpwuid`,
/// keeping static Linux builds free of dynamic NSS dependencies.
pub fn current_account() -> Result<AccountIdentity, VaultError> {
    #[cfg(unix)]
    {
        // SAFETY: geteuid has no preconditions and cannot fail.
        let uid = unsafe { libc::geteuid() } as u32;
        if let Some(username) = lookup_username_from_passwd(uid) {
            return Ok(AccountIdentity { uid, username });
        }
        if let Ok(user) = std::env::var("USER") {
            let trimmed = user.trim();
            if !trimmed.is_empty() {
                return Ok(AccountIdentity {
                    uid,
                    username: trimmed.to_string(),
                });
            }
        }
        Err(VaultError::MachineId(format!(
            "could not determine username for uid {uid}"
        )))
    }
    #[cfg(not(unix))]
    {
        Err(VaultError::MachineId(
            "account identity lookup is only supported on Unix".to_string(),
        ))
    }
}

#[cfg(unix)]
fn lookup_username_from_passwd(uid: u32) -> Option<String> {
    let contents = fs::read_to_string("/etc/passwd").ok()?;
    parse_passwd_username(&contents, uid)
}

pub(crate) fn parse_passwd_username(passwd: &str, uid: u32) -> Option<String> {
    let uid_str = uid.to_string();
    for line in passwd.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split(':');
        let Some(name) = fields.next() else {
            continue;
        };
        let Some(_pw) = fields.next() else {
            continue;
        };
        let Some(entry_uid) = fields.next() else {
            continue;
        };
        if entry_uid == uid_str && !name.is_empty() {
            return Some(name.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_reg_exe_output() {
        let sample = "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Cryptography\r\n    MachineGuid    REG_SZ    12345678-90ab-cdef-1234-567890abcdef\r\n\r\n";
        assert_eq!(
            parse_reg_machine_guid(sample).as_deref(),
            Some("12345678-90ab-cdef-1234-567890abcdef")
        );
        assert_eq!(parse_reg_machine_guid("unrelated output"), None);
    }

    #[test]
    fn parses_ioreg_output() {
        let sample = "  |   \"IOPlatformUUID\" = \"AABBCCDD-1122-3344-5566-778899AABBCC\"\n";
        assert_eq!(
            parse_ioreg_platform_uuid(sample).as_deref(),
            Some("AABBCCDD-1122-3344-5566-778899AABBCC")
        );
        assert_eq!(parse_ioreg_platform_uuid("no uuid here"), None);
    }

    #[test]
    fn parses_passwd_entries() {
        let sample = "root:x:0:0:root:/root:/bin/bash\nrich:x:1000:1000::/home/rich:/bin/bash\n";
        assert_eq!(parse_passwd_username(sample, 1000).as_deref(), Some("rich"));
        assert_eq!(parse_passwd_username(sample, 0).as_deref(), Some("root"));
        assert_eq!(parse_passwd_username(sample, 9999), None);
    }

    #[test]
    fn reads_host_machine_id_and_account() {
        let id = read_machine_id().expect("host machine ID should be readable");
        assert!(!id.is_empty());
        let acct = current_account().expect("current account should be readable");
        assert!(!acct.username.is_empty());
    }

    #[test]
    fn override_hook_is_scoped() {
        let real = read_machine_id().expect("real machine id");
        let overridden = with_machine_id_override("override-id-123", || {
            read_machine_id().expect("overridden machine id")
        });
        assert_eq!(overridden, "override-id-123");
        assert_eq!(read_machine_id().expect("restored machine id"), real);
    }
}
