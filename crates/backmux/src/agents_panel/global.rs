//! The default-agent setting identifies one registry harness or one profile.
//! Derive row markers from it so changing the selection clears the old marker.
use super::{profiles, AgentForm, AgentProfile, AgentsMode, AgentsPanel, InboxAction};
use crate::agent_registry::harness_label;
use crate::settings::{setting_in, settings_path};
use crate::util::sys::resolve_home_dir;
use std::fs;

const DEFAULT_AGENT_KEY: &str = "default-agent";

fn save_setting(key: &str, value: &str) -> Result<(), String> {
    let home = resolve_home_dir()?;
    let path = settings_path(&home);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let existing = fs::read_to_string(&path).unwrap_or_default();
    let mut lines: Vec<String> = existing
        .lines()
        .filter(|l| {
            let t = l.trim_start_matches([' ', '\t']);
            let end = t.find([' ', '\t']).unwrap_or(t.len());
            &t[..end] != key
        })
        .map(str::to_string)
        .collect();
    lines.push(format!("{key} {value}"));
    let mut out = lines.join("\n");
    out.push('\n');
    fs::write(&path, out).map_err(|e| e.to_string())
}

fn unset_setting(key: &str) -> Result<(), String> {
    let home = resolve_home_dir()?;
    let path = settings_path(&home);
    if !path.exists() {
        return Ok(());
    }
    let existing = fs::read_to_string(&path).unwrap_or_default();
    let lines: Vec<&str> = existing
        .lines()
        .filter(|l| {
            let t = l.trim_start_matches([' ', '\t']);
            let end = t.find([' ', '\t']).unwrap_or(t.len());
            &t[..end] != key
        })
        .collect();
    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    fs::write(&path, out).map_err(|e| e.to_string())
}

pub(super) fn configured() -> Option<String> {
    resolve_home_dir()
        .ok()
        .and_then(|home| fs::read_to_string(settings_path(&home)).ok())
        .and_then(|text| setting_in(&text, DEFAULT_AGENT_KEY))
}

pub(super) fn label(value: &str) -> &str {
    value.strip_prefix("profile:").unwrap_or_else(|| harness_label(value))
}

impl AgentForm {
    // None leaves the selection alone. Some(None) clears it.
    pub(super) fn global_change(&self, name: &str) -> Option<Option<String>> {
        if self.global {
            if self.was_global && self.editing_original.as_deref() == Some(name) {
                return None;
            }
            Some(Some(name.to_owned()))
        } else {
            self.was_global.then_some(None)
        }
    }
}

impl AgentsPanel {
    pub(super) fn registry_default(&self) -> Option<&str> {
        self.global
            .as_deref()
            .filter(|id| !id.starts_with("profile:"))
    }

    pub(super) fn global_profile(&self, name: &str) -> bool {
        self.global
            .as_deref()
            .and_then(|s| s.strip_prefix("profile:"))
            .is_some_and(|id| id.eq_ignore_ascii_case(name))
    }

    pub(super) fn selected_global(&self) -> bool {
        if let Some(p) = self.profiles.get(self.selected) {
            self.global_profile(&p.name)
        } else {
            self.selected == self.profiles.len() + self.live.len()
                && self.registry_default().is_some()
        }
    }

    pub(super) fn edit_selected(&mut self, make_global: bool) -> InboxAction {
        let mut form = if let Some(p) = self.profiles.get(self.selected) {
            AgentForm::edit_profile(&self.store, p)
        } else {
            let (profile, source, note) =
                if let Some(live) = self.live.get(self.selected - self.profiles.len()) {
                    (live.profile.clone(), live.profile.name.clone(), live.note.clone())
                } else if let Some(id) = self.registry_default() {
                    (
                        AgentProfile {
                            name: profiles::generate_name(id, &self.profiles),
                            harness: id.into(),
                            connection: profiles::ConnectionMode::Direct,
                            cwd: None,
                            policy: None,
                            keep: false,
                        },
                        label(id).to_owned(),
                        None,
                    )
                } else {
                    return InboxAction::None;
                };
            let mut form = AgentForm::edit_profile(&self.store, &profile);
            form.editing_original = None;
            form.source = Some(source);
            if self
                .profiles
                .iter()
                .any(|p| p.name.eq_ignore_ascii_case(&form.name))
            {
                form.name = profiles::generate_name(&form.name, &self.profiles);
            }
            if form.note.is_none() {
                form.note = note;
            }
            form
        };
        form.was_global = self.selected_global();
        form.global = make_global || form.was_global;
        self.mode = AgentsMode::Form(Box::new(form));
        self.start_form_meta_load();
        InboxAction::Redraw
    }

    pub(super) fn toggle_global(&mut self) -> InboxAction {
        let next = if self.selected_global() {
            None
        } else if let Some(p) = self.profiles.get(self.selected) {
            Some(p.name.clone())
        } else {
            return self.edit_selected(true);
        };
        if let Err(err) = self.set_global(next.as_deref()) {
            self.notice = Some(err);
        }
        self.refresh_agents();
        InboxAction::Redraw
    }

    pub(super) fn set_global(&mut self, name: Option<&str>) -> Result<(), String> {
        let previous = configured();
        if self.global != previous {
            return Err("The global agent changed. Check the selection and try again.".into());
        }
        let prior = previous.as_deref().map(label).unwrap_or("none");
        let next = name.map(|n| format!("profile:{n}"));
        let notice = match (name, next.as_deref()) {
            (Some(n), Some(value)) => {
                save_setting(DEFAULT_AGENT_KEY, value)?;
                if previous.is_some() {
                    format!("{n} is now the global agent (previously {prior}).")
                } else {
                    format!("{n} is now the global agent.")
                }
            }
            _ => {
                unset_setting(DEFAULT_AGENT_KEY)?;
                format!("Cleared global agent {prior}. New interfaces start idle.")
            }
        };
        self.global = next;
        self.notice = Some(notice);
        Ok(())
    }

    pub(super) fn profile_write_failed(&mut self, error: String, updated: Vec<AgentProfile>) {
        // A failed settings update must not leave a renamed or deleted global profile.
        if profiles::load_profiles(&self.store) != updated {
            self.notice = Some(format!("{error} Profiles changed. Reopen Agents."));
            return;
        }
        let message = match profiles::save_profiles(&self.store, &self.profiles) {
            Ok(()) => format!("Profile change cancelled. {error}"),
            Err(rollback) => {
                self.profiles = updated;
                format!("{error} Could not restore profiles. {rollback}")
            }
        };
        self.notice = Some(message.clone());
        if let AgentsMode::Form(form) = &mut self.mode {
            form.note = Some(message);
        }
    }
}
