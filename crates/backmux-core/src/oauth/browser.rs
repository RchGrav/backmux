//! Local browser launcher for OAuth sign-in URLs.
//!
//! - WSL2: `/mnt/c/Windows/System32/rundll32.exe url.dll,FileProtocolHandler <url>`
//!   (avoids `cmd.exe` `&` escaping issues).
//! - Linux: `xdg-open <url>` (returns fallback when headless).
//! - macOS: `open <url>`.

use std::process::{Command, Stdio};

use crate::vault::machine_id;

pub const WSL_RUNDLL32_EXE: &str = "/mnt/c/Windows/System32/rundll32.exe";

/// Command specification constructed for launching the local browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserCommand {
    pub program: String,
    pub args: Vec<String>,
}

/// Outcome of attempting to open a URL in the local browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserStatus {
    Launched,
    Fallback { reason: String },
}

/// Builds the platform-specific browser launch command without executing it.
pub fn build_browser_command(url: &str, is_wsl: bool, os: &str) -> Option<BrowserCommand> {
    if is_wsl {
        return Some(BrowserCommand {
            program: WSL_RUNDLL32_EXE.to_string(),
            args: vec!["url.dll,FileProtocolHandler".to_string(), url.to_string()],
        });
    }
    match os {
        "macos" => Some(BrowserCommand {
            program: "open".to_string(),
            args: vec![url.to_string()],
        }),
        "linux" => Some(BrowserCommand {
            program: "xdg-open".to_string(),
            args: vec![url.to_string()],
        }),
        _ => None,
    }
}

fn is_headless_linux() -> bool {
    let has_display = std::env::var_os("DISPLAY")
        .map(|v| !v.is_empty())
        .unwrap_or(false);
    let has_wayland = std::env::var_os("WAYLAND_DISPLAY")
        .map(|v| !v.is_empty())
        .unwrap_or(false);
    !has_display && !has_wayland
}

/// Attempts to open `url` in the user's local browser. Never blocks waiting for
/// the browser process to exit. Returns `BrowserStatus::Fallback` in headless
/// environments or when the launcher command cannot be spawned.
pub fn open_browser(url: &str) -> BrowserStatus {
    let wsl = machine_id::is_wsl();
    let os = std::env::consts::OS;

    if os == "linux" && !wsl && is_headless_linux() {
        return BrowserStatus::Fallback {
            reason: "no graphical session (DISPLAY and WAYLAND_DISPLAY are unset)".to_string(),
        };
    }

    let Some(cmd) = build_browser_command(url, wsl, os) else {
        return BrowserStatus::Fallback {
            reason: format!("no browser launcher configured for platform {os}"),
        };
    };

    match Command::new(&cmd.program)
        .args(&cmd.args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            let _ = std::thread::Builder::new()
                .name("bm-browser-reap".to_string())
                .spawn(move || {
                    let _ = child.wait();
                });
            BrowserStatus::Launched
        }
        Err(e) => BrowserStatus::Fallback {
            reason: format!("failed to start {}: {e}", cmd.program),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_wsl_rundll32_command() {
        let url = "https://example.com/auth?a=1&redirect_uri=http%3A%2F%2F127.0.0.1%3A8080%2Fcb";
        let cmd = build_browser_command(url, true, "linux").unwrap();
        assert_eq!(cmd.program, WSL_RUNDLL32_EXE);
        assert_eq!(cmd.args, vec!["url.dll,FileProtocolHandler", url]);
    }

    #[test]
    fn builds_linux_xdg_open_command() {
        let url = "https://example.com/auth?redirect_uri=http%3A%2F%2Flocalhost%3A8080%2Fcb";
        let cmd = build_browser_command(url, false, "linux").unwrap();
        assert_eq!(cmd.program, "xdg-open");
        assert_eq!(cmd.args, vec![url]);
    }

    #[test]
    fn builds_macos_open_command() {
        let url = "https://example.com/auth?redirect_uri=http%3A%2F%2Flocalhost%3A8080%2Fcb";
        let cmd = build_browser_command(url, false, "macos").unwrap();
        assert_eq!(cmd.program, "open");
        assert_eq!(cmd.args, vec![url]);
    }

    #[test]
    fn returns_none_for_unknown_platform() {
        assert_eq!(build_browser_command("https://example.com", false, "plan9"), None);
    }
}
