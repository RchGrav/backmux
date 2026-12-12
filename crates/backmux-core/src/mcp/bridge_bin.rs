//! Host-side check ensuring the MCP bridge never executes a `backmux` binary
//! inside a directory writable by the sandboxed agent (worktree top, `cwd`, or
//! any writable policy volume).

use std::fs;
use std::path::{Path, PathBuf};

use crate::acp::policy::BrokerPolicy;
use crate::acp::transport::resolve_backmux_bin;
use crate::mcp::bridge::CallerSandboxPolicy;

fn find_git_worktree_top(cwd: &Path, home: Option<&Path>) -> Option<PathBuf> {
    let mut cur = cwd.to_path_buf();
    loop {
        if home.is_some_and(|h| cur == h) || cur == Path::new("/") {
            break;
        }
        let dotgit = cur.join(".git");
        if let Ok(md) = fs::symlink_metadata(&dotgit) {
            if md.is_dir() || md.is_file() {
                return Some(cur);
            }
        }
        if !cur.pop() {
            break;
        }
    }
    None
}

fn collect_writable_roots(caller: &CallerSandboxPolicy) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let home = crate::acp::registry::resolve_home_dir().ok();
    if let Some(cwd) = caller.cwd.as_deref() {
        roots.push(cwd.to_path_buf());
        if let Some(top) = find_git_worktree_top(cwd, home.as_deref()) {
            if !roots.iter().any(|r| r == &top) {
                roots.push(top);
            }
        }
    }
    if let Some(lp) = &caller.live_policy {
        if let BrokerPolicy::Named(spec) = &*lp.lock().unwrap_or_else(|e| e.into_inner()) {
            for v in &spec.volumes {
                let parts: Vec<&str> = v.split(':').collect();
                let is_ro = parts.get(2).is_some_and(|m| *m == "ro");
                if !is_ro {
                    if let Some(host) = parts.first().filter(|h| !h.is_empty()) {
                        let p = PathBuf::from(host);
                        let abs = if p.is_absolute() {
                            p
                        } else if let Some(cwd) = caller.cwd.as_deref() {
                            cwd.join(p)
                        } else {
                            p
                        };
                        roots.push(abs);
                    }
                }
            }
        }
    }
    roots
}

fn path_is_inside_dir(candidate: &Path, dir: &Path) -> bool {
    if candidate.starts_with(dir) {
        return true;
    }
    let c_res = fs::canonicalize(candidate).ok();
    let d_res = fs::canonicalize(dir).ok();
    match (c_res.as_deref(), d_res.as_deref()) {
        (Some(c), Some(d)) => c.starts_with(d) || c.starts_with(dir),
        (Some(c), None) => c.starts_with(dir),
        (None, Some(d)) => candidate.starts_with(d),
        (None, None) => false,
    }
}

fn path_in_any(candidate: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|r| path_is_inside_dir(candidate, r))
}

fn is_executable_file(p: &Path) -> bool {
    let Ok(md) = fs::metadata(p) else {
        return false;
    };
    if !md.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        md.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn resolve_with_fallbacks(
    configured: &str,
    caller: &CallerSandboxPolicy,
    fallbacks: &[PathBuf],
) -> Result<String, String> {
    if !caller.sandboxed {
        return Ok(configured.to_string());
    }
    let roots = collect_writable_roots(caller);
    if roots.is_empty() {
        return Ok(configured.to_string());
    }
    let resolved =
        resolve_backmux_bin(Some(configured), None).unwrap_or_else(|| configured.to_string());
    if !path_in_any(Path::new(&resolved), &roots) && !path_in_any(Path::new(configured), &roots) {
        return Ok(resolved);
    }
    for cand in fallbacks {
        if is_executable_file(cand) && !path_in_any(cand, &roots) {
            return Ok(cand.to_string_lossy().into_owned());
        }
    }
    Err(format!(
        "refusing to run MCP bridge binary '{resolved}' inside an agent-writable mount"
    ))
}

pub(crate) fn resolve_safe_bridge_bin(
    configured: &str,
    caller_sandbox: &CallerSandboxPolicy,
) -> Result<String, String> {
    // Pin the running broker when a writable checkout and an older installed
    // binary coexist. The agent cannot replace this inode by editing the checkout.
    #[cfg(target_os = "linux")]
    if caller_sandbox.sandboxed && std::env::current_exe().is_ok_and(|p| p == Path::new(configured)) {
        return Ok("/proc/self/exe".into());
    }
    let mut fallbacks = vec![
        PathBuf::from("/usr/local/bin/backmux"),
        PathBuf::from("/usr/bin/backmux"),
    ];
    if let Ok(home) = crate::acp::registry::resolve_home_dir() {
        fallbacks.push(home.join(".local/bin/backmux"));
    }
    if let Some(path_env) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_env) {
            fallbacks.push(dir.join("backmux"));
        }
    }
    match resolve_with_fallbacks(configured, caller_sandbox, &fallbacks) {
        Ok(bin) => Ok(bin),
        #[cfg(target_os = "linux")]
        Err(_) => {
            // On Linux, /proc/self/exe pins the host broker's own immutable
            // executable inode regardless of what the agent writes in cwd.
            Ok("/proc/self/exe".to_string())
        }
        #[cfg(not(target_os = "linux"))]
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_binary_in_worktree_top_even_when_cwd_is_subdir() {
        let base = std::env::temp_dir().join(format!("bm-bridge-wt-{}", std::process::id()));
        let repo = base.join("repo");
        let sub = repo.join("src");
        let ext = base.join("installed");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir_all(&sub).unwrap();
        fs::create_dir_all(&ext).unwrap();
        let repo_bin = repo.join("backmux");
        let ext_bin = ext.join("backmux");
        for b in [&repo_bin, &ext_bin] {
            fs::write(b, "#!/bin/sh\n").unwrap();
            #[cfg(unix)]
            fs::set_permissions(b, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        }
        let caller = CallerSandboxPolicy {
            sandboxed: true,
            cwd: Some(sub),
            ..Default::default()
        };
        assert!(resolve_with_fallbacks(repo_bin.to_str().unwrap(), &caller, &[]).is_err());
        assert_eq!(
            resolve_with_fallbacks(repo_bin.to_str().unwrap(), &caller, std::slice::from_ref(&ext_bin))
                .unwrap(),
            ext_bin.to_str().unwrap()
        );
        assert_eq!(
            resolve_with_fallbacks(ext_bin.to_str().unwrap(), &caller, &[]).unwrap(),
            ext_bin.to_str().unwrap()
        );
        let _ = fs::remove_dir_all(&base);
    }
}
