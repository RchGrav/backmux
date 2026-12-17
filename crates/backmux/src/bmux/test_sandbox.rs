//! Isolated adapter checks use a private network and one inference socket.
use super::{gateway::harness, providers::Result};
use crate::acp::registry::*;
use std::{path::Path, process::Command};

#[cfg(target_os = "linux")]
fn bind_program(cmd: &mut Command) -> Result<()> {
    use std::os::{
        fd::AsRawFd,
        unix::{fs::MetadataExt, process::CommandExt},
    };

    // Bubblewrap may not read another process's /proc/PID/exe. Open this
    // image here, keeping it private until the child execs Bubblewrap.
    let program = std::fs::File::open("/proc/self/exe")
        .map_err(|e| format!("Cannot open the running Backmux executable. {e}"))?;
    let fd = program.as_raw_fd();
    if program.metadata().map_err(|e| e.to_string())?.nlink() == 0 {
        // An update unlinked this image. A bind mount needs a live path.
        cmd.args(["--perms", "0555", "--ro-bind-data"]);
    } else {
        cmd.arg("--ro-bind-fd");
    }
    cmd.arg(fd.to_string()).arg("/tools/backmux");
    // SAFETY: fcntl is async-signal-safe. The closure owns the file so
    // another thread cannot close or reuse the descriptor before spawn.
    unsafe {
        cmd.pre_exec(move || {
            if libc::fcntl(program.as_raw_fd(), libc::F_SETFD, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn bind_program(_: &mut Command) -> Result<()> {
    Err("Adapter tests require Bubblewrap on Linux.".into())
}

// An approved command can name the real file behind a shared cache link.
// Rebase the command and its adjacent resources onto the same private mount.
fn bind_cached(cmd: &mut Command, dir: &Path, exe: &Path) -> Result<String> {
    let program = exe
        .canonicalize()
        .map_err(|e| format!("Cannot open the cached adapter. {e}"))?;
    if let Ok(install) = dir.canonicalize() {
        if let Ok(relative) = program.strip_prefix(&install) {
            cmd.arg("--ro-bind").arg(&install).arg("/adapter");
            return Ok(Path::new("/adapter")
                .join(relative)
                .to_string_lossy()
                .into_owned());
        }
    }
    // A legacy acp-run has no private version directory.
    cmd.arg("--ro-bind").arg(program).arg("/tools/acp-run");
    Ok("/tools/acp-run".into())
}

pub(super) fn mcp_server() -> crate::acp::protocol::McpServerConfig {
    crate::acp::protocol::McpServerConfig {
        name: "backmux".into(),
        transport_type: "stdio".into(),
        command: "/tools/backmux".into(),
        args: vec!["mcp".into(), "--control".into()],
        env: vec![],
    }
}

// uvx creates its lock in the cache root. Keep that directory private to
// this evaluation and expose only the prepared subdirectories read-only.
fn minion_cache(cmd: &mut Command, cache: &Path) -> Result<()> {
    let root = cache.join(".cache/uv");
    cmd.args(["--dir", "/work/.cache/uv", "--dir", "/work/.local/share/uv"]);
    if root.is_dir() {
        for entry in std::fs::read_dir(&root).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
                cmd.arg("--ro-bind")
                    .arg(entry.path())
                    .arg(Path::new("/work/.cache/uv").join(entry.file_name()));
            }
        }
    }
    // tiktoken names the o200k_base vocabulary by the SHA-1 of its URL.
    // It verifies the vocabulary against its own SHA-256 before use.
    let name = harness::MINION_VOCAB;
    let vocab = cache.join(".cache/tiktoken").join(name);
    if vocab.symlink_metadata().is_ok_and(|m| m.is_file()) {
        cmd.env("TIKTOKEN_CACHE_DIR", "/work/.cache/tiktoken")
            .arg("--ro-bind")
            .arg(vocab)
            .arg(Path::new("/work/.cache/tiktoken").join(name));
    }
    Ok(())
}

pub(super) fn sandbox(entry: &AgentEntry, root: &Path, token: &str, model: &str) -> Result<Command> {
    let AgentAvailability::Installed {
        argv, env, source, ..
    } = &entry.availability
    else {
        return Err("Install the adapter first.".into());
    };
    let home = resolve_home_dir()?;
    let path = std::env::var("PATH").unwrap_or_default();
    let id = &entry.agent.id;
    let mut cmd = Command::new("bwrap");
    cmd.env_clear()
        .env("HOME", "/work")
        .env(
            "PATH",
            "/work/pi/node_modules/.bin:/node/bin:/tools:/usr/bin:/bin",
        )
        .env("LANG", "C.UTF-8")
        .env("USER", "tester")
        .env("NO_COLOR", "1")
        .env("npm_config_cache", "/work/.npm")
        .env("npm_config_offline", "true")
        .env("UV_OFFLINE", "1")
        .env("UV_CACHE_DIR", "/work/.cache/uv")
        .args([
            "--die-with-parent",
            "--unshare-all",
            "--new-session",
            "--ro-bind",
            "/usr",
            "/usr",
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib64",
            "/lib64",
            "--symlink",
            "usr/bin",
            "/bin",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--tmpfs",
            "/tmp",
            "--dir",
            "/work",
            "--bind",
        ])
        .arg(root.join("project"))
        .args(["/project", "--chdir", "/project"]);
    for file in ["/etc/ssl", "/etc/passwd", "/etc/group", "/etc/hosts"] {
        cmd.args(["--ro-bind", file, file]);
    }
    if let Some(node) = find_on_path(&path, "node").and_then(|p| p.canonicalize().ok()) {
        if let Some(dir) = node
            .parent()
            .and_then(Path::parent)
            .filter(|d| d.ends_with("usr") || d.join("bin/npm").exists())
        {
            cmd.arg("--ro-bind").arg(dir).arg("/node");
        }
    }
    for name in ["uv", "uvx"] {
        if let Some(binary) = find_on_path(&path, name) {
            cmd.arg("--ro-bind")
                .arg(binary)
                .arg(format!("/tools/{name}"));
        }
    }
    let cache = home.join(".cache/backmux/eval").join(id);
    if id == "minion-code" {
        minion_cache(&mut cmd, &cache)?;
    } else {
        for sub in ["pi", ".npm", ".cache/uv", ".local/share/uv"] {
            if cache.join(sub).is_dir() {
                cmd.arg("--ro-bind")
                    .arg(cache.join(sub))
                    .arg(format!("/work/{sub}"));
            }
        }
    }
    let mut argv = argv.clone();
    match source {
        InstallSource::Cache(exe) => {
            let dir = agent_install_dir(&home, id, &entry.agent.version);
            *argv
                .first_mut()
                .ok_or("The registry entry has no command.")? = bind_cached(&mut cmd, &dir, exe)?;
        }
        InstallSource::Path(p) => {
            cmd.arg("--ro-bind").arg(p).arg(p);
        }
        _ => {}
    }
    harness::resolve_package(id, &cache, Path::new("/work"), &mut argv)?;
    bind_program(&mut cmd)?;
    cmd.envs(env.iter().map(|(k, v)| (k, v)));
    if id == "cline" {
        cmd.env(harness::CLINE_MCP, harness::cline_settings(&mcp_server()));
    }
    if let Some(native) = harness::claude_model(id, model) {
        // A budgeted test caps the entire response at 1024 tokens. Claude
        // Code's default thinking budget alone can exceed that limit.
        cmd.env("ANTHROPIC_MODEL", native)
            .env("MAX_THINKING_TOKENS", "0");
    }
    cmd.env("BMUX_SESSION_TOKEN", token)
        .arg("--ro-bind")
        .arg(root.join("model"))
        .args([
            "/model",
            "--",
            "/tools/backmux",
            harness::RELAY,
            "/model",
            id,
        ])
        .args(argv);
    Ok(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn minion_cache_keeps_locks_private_and_packages_read_only() {
        let home = tempfile::tempdir().unwrap();
        let uv = home.path().join(".cache/uv");
        fs::create_dir_all(uv.join("archive-v0")).unwrap();
        fs::write(uv.join(".lock"), "").unwrap();
        symlink(home.path(), uv.join("external")).unwrap();
        let mut cmd = Command::new("bwrap");
        minion_cache(&mut cmd, home.path()).unwrap();
        let args = cmd.get_args().collect::<Vec<_>>();
        assert_eq!(args[0], "--dir");
        assert_eq!(args[1], "/work/.cache/uv");
        assert_eq!(args[4], "--ro-bind");
        assert_eq!(args[5], uv.join("archive-v0"));
        assert_eq!(args[6], "/work/.cache/uv/archive-v0");
        assert_eq!(args.len(), 7);
        assert!(cmd.get_envs().next().is_none());
    }

    #[test]
    fn shared_adapter_cache_rebases_the_command_and_mount_together() {
        let home = tempfile::tempdir().unwrap();
        let real = home.path().join("shared");
        let link = home.path().join("cache");
        let exe = real.join("bin/agent");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, "").unwrap();
        symlink(&real, &link).unwrap();
        let mut cmd = Command::new("bwrap");
        assert_eq!(
            bind_cached(&mut cmd, &link, &exe).unwrap(),
            "/adapter/bin/agent"
        );
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(args[1], real.canonicalize().unwrap());
        assert_eq!(args[2], "/adapter");
    }

    #[test]
    fn legacy_command_does_not_expose_its_parent() {
        let home = tempfile::tempdir().unwrap();
        let exe = home.path().join("acp-run");
        fs::write(&exe, "").unwrap();
        let mut cmd = Command::new("bwrap");
        assert_eq!(
            bind_cached(&mut cmd, &home.path().join("v1"), &exe).unwrap(),
            "/tools/acp-run"
        );
        assert_eq!(cmd.get_args().nth(1).unwrap(), exe.canonicalize().unwrap());
    }
}
