//! Remote ACP harness probing and user-space installation.
//!
//! Uses the remote machine's configured transport command (such as `ssh host`
//! or `boat ssh <id> --`) rather than assuming `ssh`, wraps remote scripts in
//! POSIX `sh -c`, verifies binary archive SHA-256 digests fail-closed, stages
//! installs into a temporary directory before atomic swap, and tracks pinned
//! versions with a `.version` marker.

use std::path::Path;
use std::process::{Command, Stdio};

use crate::acp::harnesses::{find_harness, CLAUDE_ACP_VERSION, CODEX_ACP_VERSION};

/// Outcome of `remote_install`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeployState {
    AlreadyInstalled,
    Installed,
}

/// Structured result returned by `remote_install`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeployResult {
    pub state: DeployState,
    pub os: String,
    pub arch: String,
    pub acp_path: String,
}

const AGY_VERSION: &str = "1.5.2";
const OPENCODE_VERSION: &str = "2.4.6";
const GEMINI_CLI_VERSION: &str = "0.72.1";

#[derive(Clone, Copy)]
enum ArchiveKind {
    Zip,
    TarGz,
}

struct BinaryRelease {
    url: &'static str,
    sha256: &'static str,
    kind: ArchiveKind,
    extra_args: &'static str,
}

const AGY_RELEASES: &[(&str, &str, BinaryRelease)] = &[
    ("linux", "x86_64", BinaryRelease {
        url: "https://dl.google.com/agy-extensions/releases/linux/agy-acp-server-1.5.2-linux-x86_64.zip",
        sha256: "99dd8612450805011619d7b8447ce374c289e00549d8557f36790e1dd6256852",
        kind: ArchiveKind::Zip, extra_args: "--uid=",
    }),
    ("linux", "aarch64", BinaryRelease {
        url: "https://dl.google.com/agy-extensions/releases/linux/agy-acp-server-1.5.2-linux-arm64.zip",
        sha256: "e729e05ef54ef0763e48900032466b47fa7c9939cde257f93ba49410ab577acb",
        kind: ArchiveKind::Zip, extra_args: "--uid=",
    }),
    ("darwin", "x86_64", BinaryRelease {
        url: "https://dl.google.com/agy-extensions/releases/macos/agy-acp-server-1.5.2-darwin-x86_64.zip",
        sha256: "92addb5580577b5356d35484d72d1a113d9c5312ad766bcb304983aa8e3fbb06",
        kind: ArchiveKind::Zip, extra_args: "",
    }),
    ("darwin", "aarch64", BinaryRelease {
        url: "https://dl.google.com/agy-extensions/releases/macos/agy-acp-server-1.5.2-darwin-arm64.zip",
        sha256: "123a16d5c40a8ac99e20f01a62b68dd860fd96b1c528dfb8eaa37ca8733d4845",
        kind: ArchiveKind::Zip, extra_args: "",
    }),
];

const OPENCODE_RELEASES: &[(&str, &str, BinaryRelease)] = &[
    ("linux", "x86_64", BinaryRelease {
        url: "https://github.com/anomalyco/opencode/releases/download/v2.4.6/opencode-linux-x64.tar.gz",
        sha256: "fea03236fe825c9fcdebe879dc227d88031580656769fb38742ccdd7cce90fa9",
        kind: ArchiveKind::TarGz, extra_args: "acp",
    }),
    ("linux", "aarch64", BinaryRelease {
        url: "https://github.com/anomalyco/opencode/releases/download/v2.4.6/opencode-linux-arm64.tar.gz",
        sha256: "80cc40d5e38bdd55b70582cb640b94a2f66d336868d3683d1265304119df65b1",
        kind: ArchiveKind::TarGz, extra_args: "acp",
    }),
    ("darwin", "x86_64", BinaryRelease {
        url: "https://github.com/anomalyco/opencode/releases/download/v2.4.6/opencode-darwin-x64.zip",
        sha256: "ecf2329ac511fa2f70931035a0e978c599d0c5691bcc6151275af1899c727129",
        kind: ArchiveKind::Zip, extra_args: "acp",
    }),
    ("darwin", "aarch64", BinaryRelease {
        url: "https://github.com/anomalyco/opencode/releases/download/v2.4.6/opencode-darwin-arm64.zip",
        sha256: "95a6c89aa5e6a73ba96ce74ac991c2a9069e15dee55b06abc3ef0b8c8bcc952e",
        kind: ArchiveKind::Zip, extra_args: "acp",
    }),
];

fn lookup_release(
    table: &'static [(&'static str, &'static str, BinaryRelease)],
    harness: &str,
    os: &str,
    arch: &str,
) -> Result<&'static BinaryRelease, String> {
    table
        .iter()
        .find(|(o, a, _)| *o == os && *a == arch)
        .map(|(_, _, r)| r)
        .ok_or_else(|| format!("unsupported remote platform for {harness}: {os}-{arch}"))
}

pub fn pinned_version(harness: &str) -> Option<&'static str> {
    match harness {
        "agy" => Some(AGY_VERSION),
        "claude" => Some(CLAUDE_ACP_VERSION),
        "codex" => Some(CODEX_ACP_VERSION),
        "opencode" => Some(OPENCODE_VERSION),
        "gemini" => Some(GEMINI_CLI_VERSION),
        _ => None,
    }
}

fn is_ssh_command(program: &str) -> bool {
    Path::new(program)
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|name| name == "ssh")
}

fn normalize_os(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "linux" => "linux".to_string(),
        "darwin" => "darwin".to_string(),
        other => other.to_string(),
    }
}

fn normalize_arch(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "x86_64" | "amd64" => "x86_64".to_string(),
        "aarch64" | "arm64" => "aarch64".to_string(),
        other => other.to_string(),
    }
}

/// Wraps a POSIX shell script in `sh -c '...'` so non-POSIX remote login
/// shells (fish, csh, tcsh) still execute it cleanly.
pub fn wrap_posix_sh(script: &str) -> String {
    let escaped = script.replace('\'', "'\\''");
    format!("sh -c '{escaped}'")
}

pub(crate) fn script_command(transport: &[String], script: &str) -> Result<Command, String> {
    if transport.is_empty() {
        return Err("remote transport command is empty".to_string());
    }
    let wrapped = wrap_posix_sh(script);
    let mut cmd = Command::new(&transport[0]);
    if is_ssh_command(&transport[0]) {
        cmd.arg("-o").arg("BatchMode=yes");
    }
    if transport.len() > 1 {
        cmd.args(&transport[1..]);
    }
    cmd.arg(&wrapped);
    cmd.stdin(Stdio::null());

    Ok(cmd)
}

fn run_remote_script(transport: &[String], script: &str) -> Result<String, String> {
    let out = script_command(transport, script)?
        .output()
        .map_err(|e| format!("failed to run {}: {e}", transport[0]))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !out.status.success() {
        return Err(failure_detail(
            &stdout,
            &stderr,
            out.status.code().unwrap_or(-1),
        ));
    }
    Ok(stdout)
}

pub(crate) fn failure_detail(stdout: &str, stderr: &str, status: i32) -> String {
    let detail = if stderr.trim().is_empty() {
        stdout.trim()
    } else {
        stderr.trim()
    };
    if detail.is_empty() {
        format!("remote command exited with status {status}")
    } else {
        detail.to_owned()
    }
}

fn parse_kv(output: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    output
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix(&prefix))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn probe_script(harness: &str, version: &str) -> String {
    format!(
        "dir=\"$HOME/.cache/backmux/agents/{harness}\"; \
         printf \"BM_OS=%s\\n\" \"$(uname -s)\"; \
         printf \"BM_ARCH=%s\\n\" \"$(uname -m)\"; \
         found=\"\"; \
         if [ -x \"$dir/acp-run\" ] && [ -f \"$dir/.version\" ] && [ \"$(cat \"$dir/.version\")\" = \"{version}\" ]; then \
           found=\"$dir/acp-run\"; \
         fi; \
         printf \"BM_FOUND=%s\\n\" \"$found\""
    )
}

fn archive_install_script(
    harness: &str,
    version: &str,
    rel: &BinaryRelease,
    bin_pattern: &str,
) -> String {
    let extract = match rel.kind {
        ArchiveKind::Zip => {
            "if command -v unzip >/dev/null 2>&1; then \
               unzip -oq \"$arc\" -d \"$tmp\"; \
             elif command -v python3 >/dev/null 2>&1; then \
               python3 -m zipfile -e \"$arc\" \"$tmp\"; \
             else \
               echo \"backmux: unzip or python3 is required to extract archive\" >&2; exit 1; \
             fi"
        }
        ArchiveKind::TarGz => {
            "if command -v tar >/dev/null 2>&1; then \
               tar -xzf \"$arc\" -C \"$tmp\"; \
             else \
               echo \"backmux: tar is required to extract archive\" >&2; exit 1; \
             fi"
        }
    };
    let args_part = if rel.extra_args.is_empty() {
        String::new()
    } else {
        format!(" {}", rel.extra_args)
    };
    format!(
        "set -eu; \
         base=\"$HOME/.cache/backmux/agents\"; \
         dir=\"$base/{harness}\"; \
         lock=\"$dir.lock\"; \
         tmp=\"$dir.tmp.$$\"; \
         mkdir -p \"$base\"; \
         w=0; while ! mkdir \"$lock\" 2>/dev/null; do \
           lpid=$(cat \"$lock/pid\" 2>/dev/null || true); \
           if [ -n \"$lpid\" ] && ! kill -0 \"$lpid\" 2>/dev/null; then mv \"$lock\" \"$lock.stale.$$\" 2>/dev/null && rm -rf \"$lock.stale.$$\"; continue; fi; \
           w=$((w+1)); if [ \"$w\" -ge 120 ]; then echo \"backmux: timed out waiting for {harness} install lock\" >&2; exit 1; fi; \
           sleep 0.5; \
         done; \
         printf \"%s\\n\" \"$$\" > \"$lock/pid\"; \
         trap \"rm -rf \\\"$tmp\\\" \\\"$lock\\\"\" EXIT; \
         mkdir -p \"$tmp\"; \
         arc=\"$tmp/archive.pkg\"; \
         if command -v curl >/dev/null 2>&1; then \
           curl --proto =https --tlsv1.2 -fsSL \"{url}\" -o \"$arc\"; \
         elif command -v wget >/dev/null 2>&1; then \
           wget --https-only --secure-protocol=TLSv1_2 -qO \"$arc\" \"{url}\"; \
         else \
           echo \"backmux: curl or wget is required to download {harness}\" >&2; exit 1; \
         fi; \
         if command -v sha256sum >/dev/null 2>&1; then \
           printf \"%s  %s\\n\" \"{sha}\" \"$arc\" | sha256sum -c - >/dev/null; \
         elif command -v shasum >/dev/null 2>&1; then \
           printf \"%s  %s\\n\" \"{sha}\" \"$arc\" | shasum -a 256 -c - >/dev/null; \
         else \
           echo \"backmux: neither sha256sum nor shasum found\" >&2; exit 1; \
         fi; \
         {extract}; \
         rm -f \"$arc\"; \
         relbin=$(cd \"$tmp\" && find . -maxdepth 3 -type f -name \"{bin_pattern}\" | head -n 1 | sed \"s|^\\./||\"); \
         if [ -z \"$relbin\" ]; then echo \"backmux: {harness} binary missing from archive\" >&2; exit 1; fi; \
         chmod 755 \"$tmp/$relbin\"; \
         printf \"#!/bin/sh\\nexec \\\"%s/%s\\\"{args_part} \\\"\\$@\\\"\\n\" \"$dir\" \"$relbin\" > \"$tmp/acp-run\"; \
         chmod 755 \"$tmp/acp-run\"; \
         printf \"%s\\n\" \"{version}\" > \"$tmp/.version\"; \
         rm -rf \"$dir.old\"; \
         if [ -e \"$dir\" ]; then mv \"$dir\" \"$dir.old\"; fi; \
         mv \"$tmp\" \"$dir\"; \
         rm -rf \"$dir.old\"; \
         printf \"BM_INSTALLED=%s\\n\" \"$dir/acp-run\"",
        url = rel.url,
        sha = rel.sha256,
    )
}

fn npm_install_script(
    harness: &str,
    pkg_spec: &str,
    version: &str,
    bin_name: &str,
    extra_args: &str,
) -> String {
    let args_part = if extra_args.is_empty() {
        String::new()
    } else {
        format!(" {extra_args}")
    };
    // Pass --ignore-scripts so npm never executes arbitrary package postinstall
    // scripts on the remote host (pinned ACP adapters and gemini-cli ship JS
    // entrypoints and optional platform binary packages without postinstall).
    format!(
        "set -eu; \
         PATH=\"$HOME/.local/bin:$PATH\"; \
         if ! command -v npm >/dev/null 2>&1; then \
           echo \"backmux: npm is required to install {harness}\" >&2; exit 1; \
         fi; \
         base=\"$HOME/.cache/backmux/agents\"; \
         dir=\"$base/{harness}\"; \
         lock=\"$dir.lock\"; \
         tmp=\"$dir.tmp.$$\"; \
         mkdir -p \"$base\"; \
         w=0; while ! mkdir \"$lock\" 2>/dev/null; do \
           lpid=$(cat \"$lock/pid\" 2>/dev/null || true); \
           if [ -n \"$lpid\" ] && ! kill -0 \"$lpid\" 2>/dev/null; then mv \"$lock\" \"$lock.stale.$$\" 2>/dev/null && rm -rf \"$lock.stale.$$\"; continue; fi; \
           w=$((w+1)); if [ \"$w\" -ge 120 ]; then echo \"backmux: timed out waiting for {harness} install lock\" >&2; exit 1; fi; \
           sleep 0.5; \
         done; \
         printf \"%s\\n\" \"$$\" > \"$lock/pid\"; \
         trap \"rm -rf \\\"$tmp\\\" \\\"$lock\\\"\" EXIT; \
         mkdir -p \"$tmp\"; \
         npm install --ignore-scripts --no-audit --no-fund --prefix \"$tmp\" \"{pkg_spec}\" >/dev/null; \
         if [ ! -x \"$tmp/node_modules/.bin/{bin_name}\" ]; then \
           echo \"backmux: {bin_name} not found after npm install\" >&2; exit 1; \
         fi; \
         printf \"#!/bin/sh\\nPATH=\\\"%s/node_modules/.bin:\\$HOME/.local/bin:\\$PATH\\\"\\nexec \\\"%s/node_modules/.bin/{bin_name}\\\"{args_part} \\\"\\$@\\\"\\n\" \"$dir\" \"$dir\" > \"$tmp/acp-run\"; \
         chmod 755 \"$tmp/acp-run\"; \
         printf \"%s\\n\" \"{version}\" > \"$tmp/.version\"; \
         rm -rf \"$dir.old\"; \
         if [ -e \"$dir\" ]; then mv \"$dir\" \"$dir.old\"; fi; \
         mv \"$tmp\" \"$dir\"; \
         rm -rf \"$dir.old\"; \
         printf \"BM_INSTALLED=%s\\n\" \"$dir/acp-run\""
    )
}

fn install_script(harness: &str, os: &str, arch: &str) -> Result<String, String> {
    match harness {
        "agy" => {
            let rel = lookup_release(AGY_RELEASES, "agy", os, arch)?;
            Ok(archive_install_script(
                "agy",
                AGY_VERSION,
                rel,
                "agy_acp_server*",
            ))
        }
        "opencode" => {
            let rel = lookup_release(OPENCODE_RELEASES, "opencode", os, arch)?;
            Ok(archive_install_script(
                "opencode",
                OPENCODE_VERSION,
                rel,
                "opencode",
            ))
        }
        "claude" => Ok(npm_install_script(
            "claude",
            &format!("@agentclientprotocol/claude-agent-acp@{CLAUDE_ACP_VERSION}"),
            CLAUDE_ACP_VERSION,
            "claude-agent-acp",
            "",
        )),
        "codex" => Ok(npm_install_script(
            "codex",
            &format!("@agentclientprotocol/codex-acp@{CODEX_ACP_VERSION}"),
            CODEX_ACP_VERSION,
            "codex-acp",
            "",
        )),
        "gemini" => Ok(npm_install_script(
            "gemini",
            &format!("@google/gemini-cli@{GEMINI_CLI_VERSION}"),
            GEMINI_CLI_VERSION,
            "gemini",
            "--acp",
        )),
        _ => Err(format!("unknown ACP harness: {harness}")),
    }
}

/// Probes the remote machine over `transport` and installs `harness` into
/// user space (`~/.cache/backmux/agents/<harness>/`) if missing or outdated.
pub fn remote_install(transport: &[String], harness: &str) -> Result<DeployResult, String> {
    install_with(harness, |_, script| run_remote_script(transport, script))
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Stage {
    Probe,
    Install,
}

pub(crate) fn install_with(
    harness: &str,
    mut run: impl FnMut(Stage, &str) -> Result<String, String>,
) -> Result<DeployResult, String> {
    let spec = find_harness(harness).ok_or_else(|| {
        format!("unknown harness '{harness}' (supported: claude, codex, agy, opencode, gemini)")
    })?;
    let version = pinned_version(spec.name)
        .ok_or_else(|| format!("no pinned version for harness '{}'", spec.name))?;
    let probe_out = run(Stage::Probe, &probe_script(spec.name, version))?;
    let os = normalize_os(
        &parse_kv(&probe_out, "BM_OS")
            .ok_or_else(|| "remote probe did not report OS".to_string())?,
    );
    let arch = normalize_arch(
        &parse_kv(&probe_out, "BM_ARCH")
            .ok_or_else(|| "remote probe did not report architecture".to_string())?,
    );

    // Only an explicit empty marker means the wrapper needs installation.
    if !probe_out.lines().any(|line| line.starts_with("BM_FOUND=")) {
        return Err("remote probe did not report the adapter check".into());
    }
    if let Some(existing) = parse_kv(&probe_out, "BM_FOUND") {
        return Ok(DeployResult {
            state: DeployState::AlreadyInstalled,
            os,
            arch,
            acp_path: existing,
        });
    }

    let script = install_script(spec.name, &os, &arch)?;
    let install_out = run(Stage::Install, &script)?;
    let acp_path = parse_kv(&install_out, "BM_INSTALLED")
        .ok_or_else(|| "remote installer completed without reporting installed path".to_string())?;

    Ok(DeployResult {
        state: DeployState::Installed,
        os,
        arch,
        acp_path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn probe_requires_matching_version_marker() {
        let tmp = std::env::temp_dir().join(format!("backmux-deploy-ver-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let dir = tmp.join(".cache/backmux/agents/agy");
        let wrapper = dir.join("acp-run");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&wrapper, "#!/bin/sh\necho ok\n").unwrap();
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(dir.join(".version"), format!("{AGY_VERSION}\n")).unwrap();

        let transport = vec![
            "/bin/sh".to_string(),
            "-c".to_string(),
            format!("HOME=\"{}\" eval \"$1\"", tmp.display()),
            "--".to_string(),
        ];
        let res = remote_install(&transport, "agy").expect("matching version should be reused");
        assert_eq!(res.state, DeployState::AlreadyInstalled);
        assert_eq!(res.acp_path, wrapper.to_string_lossy());

        // Stale version marker must NOT be treated as already installed.
        fs::write(dir.join(".version"), "0.0.1\n").unwrap();
        let probe_out = run_remote_script(&transport, &probe_script("agy", AGY_VERSION)).unwrap();
        assert!(parse_kv(&probe_out, "BM_FOUND").is_none());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn install_scripts_enforce_https_fail_closed_checksum_atomic_swap_and_no_pipe_bash() {
        for harness in ["agy", "opencode", "claude", "codex", "gemini"] {
            let script = install_script(harness, "linux", "x86_64").unwrap();
            assert!(!script.contains("| bash"), "{harness} must not pipe to bash");
            assert!(!script.contains("| sh ") && !script.contains("| sh;"), "{harness} must not pipe to sh");
            assert!(script.contains(".tmp.$$"), "{harness} must stage atomically");
            assert!(script.contains("$dir.lock"), "{harness} must lock concurrent installs");
            assert!(script.contains(".version"), "{harness} must write .version");
            let wrapped = wrap_posix_sh(&script);
            assert!(wrapped.starts_with("sh -c '") && wrapped.ends_with('\''));
        }
        for harness in ["claude", "codex", "gemini"] {
            let script = install_script(harness, "linux", "x86_64").unwrap();
            assert!(script.contains("--ignore-scripts"), "{harness} must pass --ignore-scripts");
        }
        for harness in ["agy", "opencode"] {
            let script = install_script(harness, "linux", "x86_64").unwrap();
            assert!(script.contains("--proto =https --tlsv1.2"));
            assert!(script.contains("neither sha256sum nor shasum found"));
            assert!(script.contains("exit 1"));
        }
    }

    #[test]
    fn rejects_unknown_harness_and_unsupported_platform() {
        assert!(remote_install(&["sh".to_string(), "-c".to_string()], "bogus").is_err());
        assert!(remote_install(&[], "agy").is_err());
        assert!(lookup_release(AGY_RELEASES, "agy", "freebsd", "x86_64").is_err());
        assert!(lookup_release(OPENCODE_RELEASES, "opencode", "freebsd", "x86_64").is_err());
    }
}
