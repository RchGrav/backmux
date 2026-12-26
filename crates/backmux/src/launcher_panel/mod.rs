//! Deterministic Named System-Shell Native Agent Launcher (`Ctrl-Space /`).
//!
//! Lists saved named profiles (e.g., `omega`, `diamond`, `carboncore`) and
//! registry-backed native agent CLIs (`claude`, `codex`, `agy`, `gemini`,
//! `opencode`, etc.) with a target machine selector (`local` or linked remote
//! `@<machine>`). Launches inside a hosting system shell (`shell=on` frame) with
//! deterministic name reclamation (`<name>` when idle, `<name>-2..N` when
//! running), `BACKMUX_REGISTRY_ID`, and automatic Backmux MCP injection.
mod render;

use crate::agent_registry::{
    all_harnesses, find_harness, find_on_path, load_manifest_cached_only,
};
use crate::api::{self, linked_machines, CallerScope};
use crate::bmux::profiles::{load_profiles, resolve_deterministic_launch_name};
use crate::mcp::inject::{prepare, prepare_remote, McpInjectOpts};
use crate::util::sys::resolve_home_dir;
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
}

const ENTRY_INSTALLED: u8 = 1 << 0;
const ENTRY_PROFILE: u8 = 1 << 1;

const PANEL_OPEN: u8 = 1 << 0;
const PANEL_MSG_ERR: u8 = 1 << 1;

/// One selectable profile or native harness entry in the launcher list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LauncherEntry {
    pub id: String,
    pub harness_id: String,
    pub registry_id: String,
    pub display_name: String,
    pub bin: String,
    pub profile_cwd: Option<PathBuf>,
    pub profile_model: Option<String>,
    pub flags: u8,
}

impl LauncherEntry {
    pub fn is_installed(&self) -> bool {
        (self.flags & ENTRY_INSTALLED) != 0
    }

    pub fn is_profile(&self) -> bool {
        (self.flags & ENTRY_PROFILE) != 0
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
        let mut profiles_list = Vec::new();
        let mut list = Vec::new();
        let reg = load_manifest_cached_only(&home);

        // 1. Saved named profiles (free user names like `omega`, `diamond`, `carboncore`).
        for prof in load_profiles(&self.store_dir) {
            let hid = find_harness(&prof.harness)
                .map(|h| h.id.to_string())
                .unwrap_or_else(|| prof.harness.clone());
            let bin_name = find_harness(&hid)
                .map(|h| h.bin.to_string())
                .unwrap_or_else(|| hid.clone());
            let found = find_on_path(&path_var, &bin_name);
            let registry_id = reg
                .agents
                .iter()
                .find(|a| a.id == hid)
                .map(|a| a.registry_id.clone())
                .unwrap_or_else(|| format!("backmux-registry://native/{hid}@latest"));
            let profile_cwd = prof
                .cwd
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
            let profile_model = prof
                .connection
                .to_route()
                .map(|r| r.model)
                .filter(|m| !m.is_empty());
            profiles_list.push(LauncherEntry {
                id: prof.name.clone(),
                harness_id: hid,
                registry_id,
                display_name: prof.name,
                bin: found
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or(bin_name),
                profile_cwd,
                profile_model,
                flags: ENTRY_PROFILE | if found.is_some() { ENTRY_INSTALLED } else { 0 },
            });
        }

        // 2. Curated native agent harnesses (primary non-legacy entries first).
        for spec in all_harnesses().iter().filter(|h| !h.is_legacy()) {
            if !seen.insert(spec.id.to_string()) {
                continue;
            }
            let found = find_on_path(&path_var, spec.bin);
            let registry_id = reg
                .agents
                .iter()
                .find(|a| a.id == spec.id)
                .map(|a| a.registry_id.clone())
                .unwrap_or_else(|| format!("backmux-registry://native/{}@latest", spec.id));
            list.push(LauncherEntry {
                id: spec.id.to_string(),
                harness_id: spec.id.to_string(),
                registry_id,
                display_name: spec.display_name.to_string(),
                bin: found
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| spec.bin.to_string()),
                profile_cwd: None,
                profile_model: None,
                flags: if found.is_some() { ENTRY_INSTALLED } else { 0 },
            });
        }

        // 3. Additional locally detected CLI candidates from cached native registry.
        for agent in reg.agents {
            if agent.id.is_empty() || !seen.insert(agent.id.clone()) {
                continue;
            }
            let found = find_on_path(&path_var, &agent.bin);
            list.push(LauncherEntry {
                id: agent.id.clone(),
                harness_id: agent.id,
                registry_id: agent.registry_id,
                display_name: agent.name,
                bin: found
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or(agent.bin),
                profile_cwd: None,
                profile_model: None,
                flags: if found.is_some() { ENTRY_INSTALLED } else { 0 },
            });
        }

        // Sort installed harnesses first, preserving deterministic alpha order within groups.
        list.sort_by(|a, b| {
            b.is_installed()
                .cmp(&a.is_installed())
                .then_with(|| a.display_name.to_ascii_lowercase().cmp(&b.display_name.to_ascii_lowercase()))
        });
        profiles_list.extend(list);
        self.entries = profiles_list;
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
        let remote = self.selected_machine().map(str::to_owned);
        if remote.is_none() && !entry.is_installed() {
            self.set_msg(
                format!("{} ('{}') is not installed on PATH.", entry.display_name, entry.harness_id),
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
    ) -> Result<(Value, String), String> {
        let launch_name = if remote.is_some() {
            entry.id.clone()
        } else {
            resolve_deterministic_launch_name(&self.store_dir, &entry.id)
        };
        let mut cli_argv = vec![if remote.is_some() {
            entry.harness_id.clone()
        } else {
            entry.bin.clone()
        }];
        if let Some(m) = entry.profile_model.as_deref().filter(|s| !s.is_empty()) {
            if matches!(entry.harness_id.as_str(), "claude" | "codex" | "gemini" | "opencode" | "aider") {
                cli_argv.push("--model".into());
                cli_argv.push(m.to_string());
            }
        }
        let (extra_args, mut env) = if remote.is_some() {
            // Never leak local config paths, local binary path, or local cwd to a remote host.
            prepare_remote(
                &entry.harness_id,
                "backmux",
                Some(&launch_name),
                self.parent_id.as_deref(),
                &cli_argv,
            )
        } else {
            let inj = prepare(
                &McpInjectOpts {
                    harness: entry.harness_id.clone(),
                    store_dir: self.store_dir.clone(),
                    backmux_bin: backmux_bin.to_string(),
                    session_id: None,
                    agent_name: Some(launch_name.clone()),
                    parent_id: self.parent_id.clone(),
                    mcp_http_url: None,
                    mcp_bearer_token: None,
                },
                &cli_argv,
            )?;
            (inj.extra_args, inj.env)
        };
        env.insert("BACKMUX_REGISTRY_ID".into(), entry.registry_id.clone());
        let effective_cwd = if remote.is_none() {
            entry
                .profile_cwd
                .as_deref()
                .filter(|p| p.is_dir())
                .or_else(|| self.active_cwd.as_deref().filter(|p| p.is_dir()))
        } else {
            None
        };
        if let Some(cwd) = effective_cwd {
            let dotenv = cwd.join(".env");
            if std::fs::symlink_metadata(&dotenv).is_ok_and(|m| m.is_file()) {
                if let Ok(text) = std::fs::read_to_string(&dotenv) {
                    if !crate::vault::dotenv::parse_masked_dotenv(&text).is_empty() {
                        env.insert("BACKMUX_DOTENV_PATH".into(), dotenv.display().to_string());
                    }
                }
            }
        }
        // Host the native CLI inside the user's system shell (`shell=on` frame):
        // passes binary + auto-MCP flags via "$@" and drops to an interactive shell on exit.
        let mut argv = vec![
            "/bin/sh".into(),
            "-c".into(),
            r#""$@"; exec "${SHELL:-/bin/sh}" -i"#.into(),
            "--".into(),
        ];
        argv.extend(cli_argv);
        argv.extend(extra_args);
        let env_obj: serde_json::Map<String, Value> = env
            .into_iter()
            .map(|(k, v)| (k, Value::String(v)))
            .collect();
        let mut args = json!({
            "mode": "pty",
            "argv": argv,
            "name": launch_name,
            "cols": 120,
            "rows": 40,
            "env": Value::Object(env_obj),
        });
        if let Some(cwd) = effective_cwd {
            args["cwd"] = json!(cwd.display().to_string());
        }
        if let Some(host) = remote {
            args["host"] = json!(host);
        }
        Ok((args, launch_name))
    }

    fn launch_native(
        &self,
        entry: &LauncherEntry,
        remote: Option<&str>,
    ) -> Result<(String, String), String> {
        let backmux_bin = std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "backmux".into());
        let (mut args, mut launch_name) = self.build_launch_payload(entry, remote, &backmux_bin)?;
        let cfg = api::Config {
            session_id: "launcher".into(),
            store_dir: self.store_dir.clone(),
            vault_path: Some(self.store_dir.join("vault")),
            control: true,
            verbs: vec!["run".into(), "detach".into(), "manager".into()],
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
        // Deterministic <name>-2..N fallback if an ended store record holds <name>.
        let mut suffix: u16 = 2;
        while reply.body["status"] != "ok"
            && suffix < 64
            && reply.body["error"]["message"]
                .as_str()
                .is_some_and(|m| m.contains("already exists"))
        {
            launch_name = format!("{}-{suffix}", entry.id);
            suffix += 1;
            args["name"] = json!(launch_name);
            if let Some(env_obj) = args["env"].as_object_mut() {
                env_obj.insert("BACKMUX_NAME".into(), json!(launch_name));
            }
            reply = host
                .call("process.launch", args.clone(), Some(false))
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
        Ok((id, launch_name))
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
mod tests;
