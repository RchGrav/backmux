//! Native Agent Launcher picker panel opened by `Ctrl-Space /`.
//!
//! Lists registry-backed and locally installed agent CLIs (`claude`, `codex`,
//! `agy`, `gemini`, `opencode`, etc.) alongside a bottom
//! `"Backmux Interface (ACP)"` fallback entry and a target machine selector
//! (`local` or linked remote `@<machine>`). Launching a native CLI injects
//! Backmux MCP configuration automatically (`crate::mcp::inject`) so every
//! launched agent acts as a Backmux concierge out of the box.
mod render;

use crate::acp::{
    harnesses::all_harnesses,
    registry::{
        detect_registry_agents, find_on_path, load_registry_cached_only, resolve_home_dir,
        AgentAvailability, Platform,
    },
};
use crate::api::{self, linked_machines, CallerScope};
use crate::mcp::inject::{prepare, prepare_remote, McpInjectOpts};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Span styled by role for the thin C floating-window adapter (`mux_launcher.c`).
#[derive(Clone, Debug)]
pub struct LauncherSpan {
    pub row: u16,
    pub role: u8,
    pub text: String,
}

/// Rendered frame returned across `include/backmux/app_launcher.h`.
#[derive(Clone, Debug)]
pub struct LauncherFrame {
    pub title: String,
    pub title_right: String,
    pub spans: Vec<LauncherSpan>,
}

/// Outcome returned by key/mouse handlers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LauncherAction {
    None,
    Redraw,
    Close,
    Notice(String),
    OpenPane {
        id: String,
        name: String,
        machine: Option<String>,
    },
    OpenInterface,
}

const ENTRY_INSTALLED: u8 = 1 << 0;
const ENTRY_INTERFACE_FALLBACK: u8 = 1 << 1;

const PANEL_OPEN: u8 = 1 << 0;
const PANEL_MSG_ERR: u8 = 1 << 1;

/// One selectable harness entry in the launcher list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LauncherEntry {
    pub id: String,
    pub display_name: String,
    pub bin: String,
    pub flags: u8,
}

impl LauncherEntry {
    pub fn is_installed(&self) -> bool {
        (self.flags & ENTRY_INSTALLED) != 0
    }

    pub fn is_interface_fallback(&self) -> bool {
        (self.flags & ENTRY_INTERFACE_FALLBACK) != 0
    }
}

/// State machine for the floating Native Agent Launcher window.
pub struct LauncherPanel {
    store_dir: PathBuf,
    active_cwd: Option<PathBuf>,
    parent_id: Option<String>,
    entries: Vec<LauncherEntry>,
    machines: Vec<Option<String>>, // None = local
    machine_idx: u16,
    selected: u16,
    scroll: u16,
    flags: u8,
    message: Option<String>,
    path_override: Option<String>,
}

impl LauncherPanel {
    pub fn new(store_dir: PathBuf, active_cwd: Option<PathBuf>) -> Self {
        let parent_id = std::env::var("BACKMUX_ID").ok().filter(|s| !s.is_empty());
        Self {
            store_dir,
            active_cwd,
            parent_id,
            entries: Vec::new(),
            machines: vec![None],
            machine_idx: 0,
            selected: 0,
            scroll: 0,
            flags: 0,
            message: None,
            path_override: None,
        }
    }

    pub fn is_open(&self) -> bool {
        (self.flags & PANEL_OPEN) != 0
    }

    pub(super) fn set_msg(&mut self, msg: String, is_err: bool) {
        self.message = Some(msg);
        if is_err {
            self.flags |= PANEL_MSG_ERR;
        } else {
            self.flags &= !PANEL_MSG_ERR;
        }
    }

    pub(super) fn clear_msg(&mut self) {
        self.message = None;
        self.flags &= !PANEL_MSG_ERR;
    }

    pub(super) fn msg_is_err(&self) -> bool {
        (self.flags & PANEL_MSG_ERR) != 0
    }

    pub fn entries(&self) -> &[LauncherEntry] {
        &self.entries
    }

    pub fn selected_machine(&self) -> Option<&str> {
        self.machines
            .get(usize::from(self.machine_idx))
            .and_then(|m| m.as_deref())
    }

    pub fn toggle(&mut self, cwd: Option<&Path>) {
        if self.is_open() {
            self.hide();
        } else {
            self.show(cwd);
        }
    }

    pub fn show(&mut self, cwd: Option<&Path>) {
        if let Some(c) = cwd {
            self.active_cwd = Some(c.to_path_buf());
        }
        self.flags |= PANEL_OPEN;
        self.clear_msg();
        self.refresh();
    }

    pub fn hide(&mut self) {
        self.flags &= !PANEL_OPEN;
        self.clear_msg();
    }

    pub fn refresh(&mut self) {
        let path_var = self
            .path_override
            .clone()
            .or_else(|| std::env::var("PATH").ok())
            .unwrap_or_default();
        let home = resolve_home_dir().unwrap_or_else(|_| PathBuf::from("."));
        let mut seen = BTreeSet::new();
        let mut list = Vec::new();

        // 1. Built-in known agent harnesses (native CLIs first).
        for spec in all_harnesses() {
            if !seen.insert(spec.name.to_string()) {
                continue;
            }
            let found = find_on_path(&path_var, spec.name);
            list.push(LauncherEntry {
                id: spec.name.to_string(),
                display_name: spec.display_name.to_string(),
                bin: found
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| spec.name.to_string()),
                flags: if found.is_some() { ENTRY_INSTALLED } else { 0 },
            });
        }

        // 2. Additional locally detected CLI candidates from cached ACP registry.
        let reg = load_registry_cached_only(&home);
        let platform = Platform::current();
        for item in detect_registry_agents(&reg, &path_var, &home, &platform) {
            let cli_name = item.agent.id.trim_end_matches("-acp").to_string();
            if cli_name.is_empty() || !seen.insert(cli_name.clone()) {
                continue;
            }
            let found = find_on_path(&path_var, &cli_name);
            let installed = found.is_some()
                || matches!(item.availability, AgentAvailability::Available(_));
            list.push(LauncherEntry {
                id: cli_name.clone(),
                display_name: item.agent.display_name().to_string(),
                bin: found
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or(cli_name),
                flags: if installed { ENTRY_INSTALLED } else { 0 },
            });
        }

        // Sort installed harnesses first, preserving deterministic alpha order within groups.
        list.sort_by(|a, b| {
            b.is_installed()
                .cmp(&a.is_installed())
                .then_with(|| a.display_name.to_ascii_lowercase().cmp(&b.display_name.to_ascii_lowercase()))
        });

        // 3. Always include the ACP `backmux interface` fallback at the bottom.
        list.push(LauncherEntry {
            id: "interface".into(),
            display_name: "Backmux Interface (ACP)".into(),
            bin: "interface".into(),
            flags: ENTRY_INSTALLED | ENTRY_INTERFACE_FALLBACK,
        });

        self.entries = list;
        let entry_count = self.entries.len().min(usize::from(u16::MAX)) as u16;
        if self.selected >= entry_count {
            self.selected = entry_count.saturating_sub(1);
        }

        let mut machines = vec![None];
        for m in linked_machines(&self.store_dir) {
            machines.push(Some(m));
        }
        self.machines = machines;
        let mach_count = self.machines.len().min(usize::from(u16::MAX)) as u16;
        if self.machine_idx >= mach_count {
            self.machine_idx = 0;
        }
    }

    pub fn cycle_machine(&mut self) {
        let len = self.machines.len().min(usize::from(u16::MAX)) as u16;
        if len > 0 {
            self.machine_idx = (self.machine_idx + 1) % len;
        }
    }

    pub fn launch_selected(&mut self) -> LauncherAction {
        let Some(entry) = self.entries.get(usize::from(self.selected)).cloned() else {
            return LauncherAction::None;
        };
        if entry.is_interface_fallback() {
            self.hide();
            return LauncherAction::OpenInterface;
        }
        let remote = self.selected_machine().map(str::to_owned);
        if remote.is_none() && !entry.is_installed() {
            self.set_msg(
                format!("{} ('{}') is not installed on PATH.", entry.display_name, entry.id),
                true,
            );
            return LauncherAction::Redraw;
        }
        match self.launch_native(&entry, remote.as_deref()) {
            Ok((id, name)) => {
                self.hide();
                LauncherAction::OpenPane {
                    id,
                    name,
                    machine: remote,
                }
            }
            Err(e) => {
                self.set_msg(e, true);
                LauncherAction::Redraw
            }
        }
    }

    fn build_launch_payload(
        &self,
        entry: &LauncherEntry,
        remote: Option<&str>,
        backmux_bin: &str,
    ) -> Result<Value, String> {
        let base_argv = vec![if remote.is_some() {
            entry.id.clone()
        } else {
            entry.bin.clone()
        }];
        let (extra_args, env) = if remote.is_some() {
            // Never leak local config paths, local binary path, or local cwd to a remote host.
            prepare_remote(
                &entry.id,
                "backmux",
                Some(&entry.id),
                self.parent_id.as_deref(),
                &base_argv,
            )
        } else {
            let inj = prepare(
                &McpInjectOpts {
                    harness: entry.id.clone(),
                    store_dir: self.store_dir.clone(),
                    backmux_bin: backmux_bin.to_string(),
                    session_id: None,
                    agent_name: Some(entry.id.clone()),
                    parent_id: self.parent_id.clone(),
                    mcp_http_url: None,
                    mcp_bearer_token: None,
                },
                &base_argv,
            )?;
            (inj.extra_args, inj.env)
        };
        let mut argv = base_argv;
        argv.extend(extra_args);
        let env_obj: serde_json::Map<String, Value> = env
            .into_iter()
            .map(|(k, v)| (k, Value::String(v)))
            .collect();
        let mut args = json!({
            "mode": "pty",
            "argv": argv,
            "name": entry.id,
            "cols": 120,
            "rows": 40,
            "env": Value::Object(env_obj),
        });
        if remote.is_none() {
            if let Some(cwd) = self.active_cwd.as_deref().filter(|p| p.is_dir()) {
                args["cwd"] = json!(cwd.display().to_string());
            }
        }
        if let Some(host) = remote {
            args["host"] = json!(host);
        }
        Ok(args)
    }

    fn launch_native(
        &self,
        entry: &LauncherEntry,
        remote: Option<&str>,
    ) -> Result<(String, String), String> {
        let backmux_bin = std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "backmux".into());
        let mut args = self.build_launch_payload(entry, remote, &backmux_bin)?;
        let cfg = api::Config {
            session_id: "launcher".into(),
            store_dir: self.store_dir.clone(),
            vault_path: Some(self.store_dir.join("vault")),
            control: true,
            verbs: vec!["run".into(), "detach".into(), "manager".into(), "acp".into()],
            backmux_bin,
            caller: CallerScope {
                operator: true,
                local_account: true,
                cwd: self.active_cwd.clone(),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut host = api::Host::open(cfg).map_err(|e| e.to_string())?;
        let mut reply = host
            .call("process.launch", args.clone(), Some(false))
            .map_err(|e| e.to_string())?;
        // Allow launching the same harness more than once (or after an ended record).
        if reply.body["status"] != "ok"
            && reply.body["error"]["message"]
                .as_str()
                .is_some_and(|m| m.contains("already exists"))
        {
            if let Some(obj) = args.as_object_mut() {
                obj.remove("name");
            }
            reply = host
                .call("process.launch", args, Some(false))
                .map_err(|e| e.to_string())?;
        }
        if reply.body["status"] != "ok" {
            let msg = reply.body["error"]["message"]
                .as_str()
                .unwrap_or("Failed to launch native agent.");
            return Err(msg.to_string());
        }
        let id = reply.body["data"]["execution"]["process"]
            .as_str()
            .or_else(|| reply.body["data"]["process"].as_str())
            .unwrap_or("")
            .to_string();
        if id.is_empty() {
            return Err("Launcher did not receive a process ID.".into());
        }
        Ok((id, entry.id.clone()))
    }

    pub fn handle_key(&mut self, key: &[u8]) -> LauncherAction {
        if !self.is_open() {
            return LauncherAction::None;
        }
        let len = self.entries.len().min(usize::from(u16::MAX)) as u16;
        match key {
            b"\x1b" | b"q" => {
                self.hide();
                LauncherAction::Close
            }
            b"\x1b[A" | b"\x1bOA" | b"k" => {
                if len > 0 {
                    self.selected = (self.selected + len - 1) % len;
                }
                LauncherAction::Redraw
            }
            b"\x1b[B" | b"\x1bOB" | b"j" => {
                if len > 0 {
                    self.selected = (self.selected + 1) % len;
                }
                LauncherAction::Redraw
            }
            b"\t" | b"m" | b"M" => {
                self.cycle_machine();
                LauncherAction::Redraw
            }
            b"i" | b"I" => {
                self.hide();
                LauncherAction::OpenInterface
            }
            b"\r" | b"\n" => self.launch_selected(),
            b"r" | b"R" => {
                self.refresh();
                LauncherAction::Redraw
            }
            _ => LauncherAction::None,
        }
    }

    pub fn handle_mouse(&mut self, button: u8, body_row: i16, _body_col: i16, release: bool) -> LauncherAction {
        if !self.is_open() || release || (button & 99) != 0 {
            return LauncherAction::None;
        }
        if body_row == 0 {
            self.cycle_machine();
            return LauncherAction::Redraw;
        }
        // Row 1 is separator; list rows start at body_row == 2.
        if body_row >= 2 {
            let idx = self.scroll.saturating_add((body_row - 2) as u16);
            if usize::from(idx) < self.entries.len() {
                self.selected = idx;
                return self.launch_selected();
            }
        }
        LauncherAction::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn discovers_fake_cli_cycles_machine_and_injects_mcp() {
        let tmp = tempfile::tempdir().unwrap();
        let bin_dir = tmp.path().join("bin");
        let store = tmp.path().join("store");
        let links = store.join("links");
        std::fs::create_dir_all(&bin_dir).unwrap();
        std::fs::create_dir_all(&links).unwrap();

        let fake_claude = bin_dir.join("claude");
        std::fs::write(&fake_claude, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&fake_claude, std::fs::Permissions::from_mode(0o755)).unwrap();

        std::fs::write(
            links.join("linuxbox.list"),
            format!("pid {}\nmachine xyz\n", std::process::id()),
        )
        .unwrap();

        let mut panel = LauncherPanel::new(store.clone(), Some(tmp.path().to_path_buf()));
        panel.path_override = Some(bin_dir.display().to_string());
        panel.show(None);
        assert!(panel.is_open());

        let claude = panel.entries().iter().find(|e| e.id == "claude").unwrap().clone();
        assert!(claude.is_installed());
        assert!(panel.entries().last().unwrap().is_interface_fallback());

        // Machine selector starts at local, cycles to linuxbox.
        assert_eq!(panel.selected_machine(), None);
        panel.handle_key(b"\t");
        assert_eq!(panel.selected_machine(), Some("linuxbox"));

        // Payload injects --mcp-config and BACKMUX_MCP_CONFIG.
        let payload = panel.build_launch_payload(&claude, None, "/bin/backmux").unwrap();
        assert_eq!(payload["mode"], "pty");
        let argv = payload["argv"].as_array().unwrap();
        assert!(argv.iter().any(|v| v == "--mcp-config"), "{argv:?}");
        assert!(payload["env"]["BACKMUX_MCP_CONFIG"].as_str().is_some());

        // Shortcut 'i' triggers ACP interface fallback.
        assert_eq!(panel.handle_key(b"i"), LauncherAction::OpenInterface);
        assert!(!panel.is_open());
    }

    #[test]
    fn remote_launch_emits_zero_local_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let store = tmp.path().join("store");
        let store_str = store.display().to_string();
        let panel = LauncherPanel::new(store.clone(), Some(PathBuf::from("/Users/local/proj")));

        for id in ["claude", "codex", "opencode"] {
            let entry = LauncherEntry {
                id: id.into(),
                display_name: id.into(),
                bin: format!("/Users/local/bin/{id}"),
                flags: ENTRY_INSTALLED,
            };
            let payload = panel
                .build_launch_payload(&entry, Some("linuxbox"), "/Users/local/backmux")
                .unwrap();
            assert!(payload.get("cwd").is_none(), "{id}: {payload}");
            assert_eq!(payload["host"], "linuxbox");

            let argv = payload["argv"].as_array().unwrap();
            assert!(!argv.iter().any(|v| v == "--mcp-config"), "{id}: {argv:?}");
            for a in argv {
                let s = a.as_str().unwrap();
                assert!(!s.contains("/Users/"), "{id}: {s}");
                assert!(!s.contains(&store_str), "{id}: {s}");
            }
            if id == "codex" {
                assert!(
                    argv.iter().any(|v| v == "mcp_servers.backmux.command=\"backmux\""),
                    "{argv:?}"
                );
            }

            let env = payload["env"].as_object().unwrap();
            assert!(!env.contains_key("BACKMUX_MCP_CONFIG"), "{id}: {env:?}");
            assert!(!env.contains_key("OPENCODE_CONFIG"), "{id}: {env:?}");
            assert_eq!(env["BACKMUX_MCP_BIN"], "backmux");
            assert_eq!(env["BACKMUX_NAME"], id);
            assert!(env["BACKMUX_CONCIERGE_HINT"].as_str().is_some());
            for (k, v) in env {
                let s = v.as_str().unwrap();
                assert!(!s.contains("/Users/"), "{id} env {k}={s}");
                assert!(!s.contains(&store_str), "{id} env {k}={s}");
            }
        }
        assert!(!store.join("mcp-launch").exists());
    }
}
