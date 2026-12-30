//! Desktop-side pairing and remembered-host reconnect through the installed helper.
use super::edit::strip_bracketed_paste;
use super::{Field, RowItem, WebAction, WebPanel};
use crate::web::{diag::WebFailureDiag, pair_helper::load_paired_hosts, pairing::normalize_phrase};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use zeroize::{Zeroize, Zeroizing};

pub(super) struct RememberedHost {
    pub(super) server_url: String,
    device_id: String,
}

impl WebPanel {
    pub(super) fn refresh_remembered_hosts(&mut self) {
        self.remembered_hosts = load_paired_hosts(&self.store_dir)
            .into_iter()
            .map(|host| RememberedHost {
                server_url: host.server_url,
                device_id: host.device_id,
            })
            .collect();
    }

    pub(super) fn set_connect_url(&mut self, raw: &str) -> WebAction {
        let valid = reqwest::Url::parse(raw).is_ok_and(|url| {
            url.scheme() == "https"
                && url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && matches!(url.path(), "" | "/")
        });
        if !raw.is_empty() && !valid {
            return self.report("Enter an HTTPS host URL, or leave empty for LAN discovery.");
        }
        self.connect_url = raw.trim_end_matches('/').into();
        self.cancel_edit();
        self.report("Host selected. Choose Connect to host and enter its seven-word phrase.")
    }

    pub(super) fn begin_remote_pair(&mut self) -> WebAction {
        self.cancel_edit();
        self.sel = self
            .visible_rows()
            .iter()
            .position(|row| *row == RowItem::Field(Field::ConnectHost))
            .unwrap_or(self.sel);
        self.editing = Some(Field::ConnectHost);
        self.notice = None;
        WebAction::Redraw
    }

    pub(super) fn pair_phrase_key(&mut self, key: &[u8]) -> WebAction {
        if !self.in_bracketed_paste {
            match key {
                b"\x1b" => {
                    self.cancel_edit();
                    self.notice = None;
                    return WebAction::Redraw;
                }
                b"\x15" => {
                    self.edit_buf.zeroize();
                    return WebAction::Redraw;
                }
                b"\x7f" | b"\x08" => {
                    self.edit_buf.pop();
                    return WebAction::Redraw;
                }
                b"\r" | b"\n" => {
                    let phrase = match normalize_phrase(&self.edit_buf) {
                        Ok(phrase) => phrase,
                        Err(_) => {
                            return self
                                .report("Enter the host's seven words exactly, or Esc to cancel.")
                        }
                    };
                    self.cancel_edit();
                    return self.run_desktop_helper(Some(phrase), None);
                }
                _ => {}
            }
        }
        let (bytes, _) = strip_bracketed_paste(key, &mut self.in_bracketed_paste);
        if let Ok(text) = std::str::from_utf8(&bytes) {
            // Limit secret input independently of the terminal event size.
            if !text.chars().any(char::is_control) && self.edit_buf.len() + text.len() <= 512 {
                self.edit_buf.push_str(text);
                self.notice = None;
            }
        }
        WebAction::Redraw
    }

    pub(super) fn reconnect_host(&mut self, index: usize) -> WebAction {
        let Some(host) = self.remembered_hosts.get(index) else {
            return WebAction::None;
        };
        self.run_desktop_helper(None, Some(host.device_id.clone()))
    }

    fn run_desktop_helper(
        &mut self,
        phrase: Option<Zeroizing<String>>,
        device: Option<String>,
    ) -> WebAction {
        let store = self.store_dir.clone();
        let url = self.connect_url.clone();
        let reconnect = device.is_some();
        let open_browser = self.connect_browser;
        let operation = if reconnect {
            "Reconnect host"
        } else {
            "Pair host"
        };
        self.run_named_job(
            if reconnect {
                "Reconnecting…"
            } else {
                "Pairing host…"
            },
            "Connecting through the installed desktop helper…",
            move || {
                let result = std::env::current_exe()
                    .map_err(|e| e.to_string())
                    .and_then(|exe| {
                        execute_helper(
                            &exe,
                            &store,
                            &url,
                            phrase.as_deref().map(String::as_str),
                            device.as_deref(),
                            open_browser,
                        )
                    });
                result.map_err(|error| {
                    Box::new(WebFailureDiag::classify(
                        operation,
                        &url,
                        &error,
                        None,
                        &store,
                        phrase.as_deref().map(String::as_str),
                    ))
                })
            },
        )
    }
}

fn execute_helper(
    exe: &Path,
    store: &Path,
    url: &str,
    phrase: Option<&str>,
    device: Option<&str>,
    open_browser: bool,
) -> Result<String, String> {
    let state_home = store
        .parent()
        .filter(|_| store.is_absolute() && store.file_name().is_some_and(|name| name == "backmux"))
        .ok_or("Desktop helper requires a standard absolute user store ending in /backmux.")?;
    let mut command = Command::new(exe);
    command
        .args(["web", "pair", "--json"])
        .env("XDG_STATE_HOME", state_home)
        .env_remove("BACKMUX_STORE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if !open_browser {
        command.arg("--no-open");
    }
    if let Some(id) = device {
        command.args(["--reconnect", id]);
    } else if !url.is_empty() {
        command.args(["--url", url]);
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("Cannot start desktop helper: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        if let Some(secret) = phrase {
            if let Err(error) = writeln!(stdin, "{secret}") {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("Cannot send phrase to desktop helper: {error}"));
            }
        }
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("Desktop helper failed: {e}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "Desktop helper failed ({}): {}",
            output.status,
            detail.trim()
        ));
    }
    let result: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|_| "Desktop helper did not return its connection result.".to_string())?;
    let local = result["local_relay_url"]
        .as_str()
        .ok_or("Desktop helper did not report its local browser URL.")?;
    if !open_browser {
        Ok(format!("Ready at {local} via installed desktop helper."))
    } else if String::from_utf8_lossy(&output.stderr).contains("Browser launch failed") {
        Ok(format!(
            "Ready at {local}; browser launch unavailable (installed helper)."
        ))
    } else {
        Ok(format!("Opened {local} via installed desktop helper."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn phrase_is_masked_and_cancelled_without_changing_server_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = WebPanel::new(dir.path().into(), None);
        panel.show(None);
        let saved = panel.draft.clone();
        panel.begin_remote_pair();
        panel.handle_key(b"\x1b[200~private phrase\x1b[201~");
        let frame = panel.render(14, 60);
        assert!(frame
            .spans
            .iter()
            .all(|span| !span.text.contains("private phrase")));
        assert!(frame.cursor_visible);
        panel.handle_key(b"\r");
        assert_eq!(panel.editing, Some(Field::ConnectHost));
        assert!(panel.notice.as_ref().unwrap().contains("seven words"));
        panel.handle_key(b"\x1b");
        assert!(panel.edit_buf.is_empty());
        assert_eq!(panel.draft, saved);
        assert!(panel.in_flight_label().is_none());
    }

    #[test]
    fn empty_host_editor_never_includes_discovery_placeholder() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = WebPanel::new(dir.path().into(), None);
        panel.sel = panel
            .visible_rows()
            .iter()
            .position(|row| *row == RowItem::Field(Field::ConnectUrl))
            .unwrap();
        panel.handle_key(b"\r");
        assert!(panel.edit_buf.is_empty());
        panel.handle_key(b"\x1b[200~https://127.0.0.1:9443\x1b[201~");
        panel.handle_key(b"\r");
        assert!(panel.editing.is_none());
        assert_eq!(panel.connect_url, "https://127.0.0.1:9443");
        panel.handle_key(b"\x1b[B");
        panel.handle_key(b"\r");
        assert_eq!(panel.editing, Some(Field::ConnectHost));
    }

    #[test]
    fn host_url_is_separate_from_server_draft_and_remembered_rows_offer_help() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = WebPanel::new(dir.path().into(), None);
        panel.show(None);
        let saved = panel.draft.clone();
        assert!(matches!(
            panel.set_connect_url("http://192.168.1.2"),
            WebAction::Notice(_)
        ));
        assert!(panel.connect_url.is_empty());
        panel.set_connect_url("https://192.168.1.2:9443/");
        assert_eq!(panel.connect_url, "https://192.168.1.2:9443");
        assert_eq!(panel.draft, saved);
        assert!(!panel.has_pending_changes());
        panel.remembered_hosts.push(RememberedHost {
            server_url: panel.connect_url.clone(),
            device_id: "device-123".into(),
        });
        panel.sel = panel
            .visible_rows()
            .iter()
            .position(|r| *r == RowItem::RememberedHost(0))
            .unwrap();
        panel.handle_key(b"?");
        panel.handle_key(b"\r");
        assert_eq!(panel.active_help, Some(Field::ConnectHost));
        assert!(panel.in_flight_label().is_none());
    }

    #[test]
    fn helper_receives_phrase_only_on_stdin_and_reconnect_uses_device_id() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("helper");
        let store = dir.path().join("backmux");
        std::fs::create_dir(&store).unwrap();
        std::fs::write(&script, "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$XDG_STATE_HOME/backmux/args\"\ncat > \"$XDG_STATE_HOME/backmux/stdin\"\nprintf '%s\\n' '{\"ok\":true,\"local_relay_url\":\"http://127.0.0.1:12345\"}'\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        let secret = "seven words sent privately over standard input";
        let result = execute_helper(
            &script,
            &store,
            "https://192.168.1.2:9443",
            Some(secret),
            None,
            false,
        )
        .unwrap();
        assert!(result.contains("http://127.0.0.1:12345"));
        let args = std::fs::read_to_string(store.join("args")).unwrap();
        assert!(!args.contains(secret));
        assert!(args.contains("--no-open"));
        assert!(result.starts_with("Ready at"));
        assert!(args.contains("--url\nhttps://192.168.1.2:9443"));
        assert_eq!(
            std::fs::read_to_string(store.join("stdin")).unwrap(),
            format!("{secret}\n")
        );
        execute_helper(
            &script,
            &store,
            "https://ignored.invalid",
            None,
            Some("device-123"),
            true,
        )
        .unwrap();
        let args = std::fs::read_to_string(store.join("args")).unwrap();
        assert!(args.contains("--reconnect\ndevice-123"));
        assert!(!args.contains("--url"));
        assert!(!args.contains("--no-open"));
        assert!(std::fs::read(store.join("stdin")).unwrap().is_empty());
    }
}
