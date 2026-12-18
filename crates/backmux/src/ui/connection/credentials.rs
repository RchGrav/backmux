//! Only the in-memory editor holds typed bytes. Picker actions identify a
//! known vault entry and an adapter binding, never its contents.
use super::{signin::Choice, *};
use crate::{
    acp::{
        probe::AccountReport,
        provider_keys,
        provider_setup::{self, Binding},
    },
    vault::Vault,
};
use crossterm::event::KeyCode::*;
use std::os::unix::fs::MetadataExt;
use zeroize::{Zeroize, Zeroizing};

pub(super) struct KeyForm {
    binding: Binding,
    name: String,
    saved: bool,
    edit: bool,
    replace: bool,
    value: Zeroizing<String>,
}

pub(super) struct Check {
    client: String,
    binding: Binding,
    name: String,
    version: Option<(u64, u64)>,
    ok: bool,
}

fn mask(preview: &str) -> String {
    let n = preview.chars().count();
    if n <= 18 {
        preview.into()
    } else {
        format!(
            "*************{}",
            preview.chars().skip(n - 5).collect::<String>()
        )
    }
}

impl Browser {
    pub(super) fn proxy_count(&self) -> usize {
        if self.account.is_none() || harness::verified_proxy(&self.client) {
            self.providers.len()
        } else {
            0
        }
    }
    fn version(&self) -> Option<(u64, u64)> {
        std::fs::metadata(self.store.join("vault"))
            .ok()
            .map(|m| (m.dev(), m.ino()))
    }
    pub(super) fn checked(&self, b: &Binding, name: &str) -> Option<bool> {
        self.checks
            .iter()
            .rev()
            .find(|c| {
                c.client == self.client
                    && c.binding == *b
                    && c.name == name
                    && c.version.is_some()
                    && c.version == self.version()
            })
            .map(|c| c.ok)
    }
    pub(super) fn provider_rows(&self, report: &AccountReport) -> Vec<(String, Choice)> {
        let mut rows = vec![];
        for b in &report.bindings {
            let key = b.key;
            let mut saved = false;
            let slot = if b.slot.is_some() {
                format!(" · ACP {:.8}", b.token())
            } else {
                String::new()
            };
            for (name, preview) in self.keys.iter().filter(|(k, _)| key.matches(k)) {
                saved = true;
                let (rank, status) = match self.checked(b, name) {
                    Some(true) => (0, "Ready · ACP"),
                    None => (1, "Saved"),
                    Some(false) => (2, "Check failed"),
                };
                let label = format!(
                    "{} · {status} · {} · {name}{slot}",
                    key.label,
                    mask(preview)
                );
                rows.push((rank, label, Choice::Key(b.clone(), name.clone(), true)));
            }
            if !saved {
                rows.push((
                    3,
                    format!("{} · Add key · {}{slot}", key.label, key.variable),
                    Choice::Key(b.clone(), key.variable.into(), false),
                ));
            }
        }
        rows.sort_by_key(|r| r.0);
        rows.into_iter().map(|(_, label, c)| (label, c)).collect()
    }
    pub(super) fn edit_key(&mut self, binding: Binding, name: String, saved: bool, replace: bool) {
        self.page = Page::Key;
        self.key_form = Some(KeyForm {
            binding,
            name,
            saved,
            edit: !saved || replace,
            replace: false,
            value: Zeroizing::new(String::with_capacity(4096)),
        });
    }
    pub fn key_page(&self) -> bool {
        self.page == Page::Key
    }
    pub fn key_paste(&mut self, text: &str) -> bool {
        if let Some(f) = self.key_form.as_mut().filter(|f| f.edit && !f.replace) {
            let text = text.trim_end_matches(['\r', '\n']);
            if f.value.len() + text.len() <= 4096 && text.bytes().all(|b| b.is_ascii_graphic()) {
                f.value.push_str(text);
                self.note.clear();
            } else {
                f.value.zeroize();
                self.note = "Enter a single key without spaces (up to 4096 bytes).".into();
            }
        }
        matches!(
            self.page,
            Page::Key | Page::Providers | Page::Inventory | Page::Terminal
        )
    }

    pub(super) fn start_key(&self, id: &str, b: &Binding, name: &str) -> PickerAction {
        if id != self.client || !b.key.matches(name) {
            return PickerAction::Stay;
        }
        PickerAction::Key(id.into(), b.variable(id).into(), name.into(), b.token())
    }
    pub(super) fn check_key(
        &mut self,
        entry: &AgentEntry,
        binding: Binding,
        name: String,
        wake: Option<WakeSender>,
    ) {
        if self.client != entry.agent.id {
            return;
        }
        let Ok(cancel) = CancelPipe::new() else {
            self.note = "Cannot start the check.".into();
            return;
        };
        self.cancel = Some(cancel.clone());
        let mut result = Check {
            client: self.client.clone(),
            binding,
            name,
            version: self.version(),
            ok: false,
        };
        let (store, cwd, entry) = (self.store.clone(), self.cwd.clone(), entry.clone());
        self.page = Page::Providers;
        self.note = format!(
            "Checking {} · ACP session…   Esc Cancel",
            result.binding.key.label
        );
        self.spawn(wake, move || {
            result.ok =
                provider_setup::check(&entry, &store, &cwd, &result.binding, &result.name, cancel)
                    .is_ok();
            Reply::Checked(result)
        })
    }
    pub(super) fn checked_reply(&mut self, result: Check) {
        self.refresh_keys();
        self.note = if result.version != self.version() {
            "Vault changed. Check again."
        } else if result.ok {
            "ACP session ready · No inference request sent."
        } else {
            "ACP check failed. Press k to replace the key or t to retry."
        }
        .into();
        let (b, name) = (result.binding.clone(), result.name.clone());
        self.checks
            .retain(|c| c.client != self.client || c.name != name || c.binding != b);
        self.checks.push(result);
        self.index = self
            .choices()
            .iter()
            .position(|(_, c)| matches!(c,Choice::Key(k,n,_) if k==&b && n==&name))
            .unwrap_or(0);
    }
    pub(super) fn signin_key(
        &mut self,
        k: KeyCode,
        entry: &AgentEntry,
        wake: Option<WakeSender>,
    ) -> PickerAction {
        self.note.clear();
        if k == Esc {
            self.page = Page::Providers;
            self.terminal = None;
            self.key_form = None;
        } else if self.page == Page::Terminal {
            if k == Char('y') {
                if let Some(login) = self.terminal.take() {
                    return PickerAction::Terminal(login);
                }
            }
        } else if let Some(f) = &mut self.key_form {
            if !f.edit {
                match k {
                    Char('k') => f.edit = true,
                    Enter | Char('t') => {
                        let f = self.key_form.take().unwrap();
                        self.check_key(entry, f.binding, f.name, wake)
                    }
                    Char('y') => {
                        let f = self.key_form.take().unwrap();
                        return self.start_key(&entry.agent.id, &f.binding, &f.name);
                    }
                    _ => {}
                }
            } else if f.replace && k != Char('y') {
                f.replace = false;
            } else if k == Enter || f.replace {
                if f.value.len() < crate::vault::mask::MIN_SECRET_LEN {
                    self.note = "Enter at least eight characters.".into();
                } else if let Err(e) = provider_keys::check_prefix(f.binding.key, &f.value) {
                    self.note = e;
                } else if f.saved && !f.replace {
                    f.replace = true;
                } else {
                    if Vault::open(self.store.join("vault"))
                        .and_then(|mut v| v.set(&f.name, &f.value))
                        .is_err()
                    {
                        self.note = "Could not save the key in the vault.".into();
                        return PickerAction::Stay;
                    }
                    let f = self.key_form.take().unwrap();
                    self.refresh_keys();
                    self.providers = Endpoint::list(&self.store);
                    self.check_key(entry, f.binding, f.name, wake);
                }
            } else {
                match k {
                    Char(c) if c.is_ascii_graphic() && f.value.len() < 4096 => f.value.push(c),
                    Backspace => {
                        f.value.pop();
                    }
                    Delete => f.value.zeroize(),
                    _ => {}
                }
            }
        }
        PickerAction::Stay
    }
    pub(super) fn key_lines(&self, id: &str) -> (Vec<String>, &'static str) {
        let f = self.key_form.as_ref().unwrap();
        let b = &f.binding;
        let mut lines = vec![
            format!("Provider    {}", b.key.label),
            format!("Vault       {}", f.name),
        ];
        if b.slot.is_none() {
            lines.push(format!("Variable    {}", b.variable(id)))
        }
        lines.push(b.setting(id));
        if let Some((_, p)) = self.keys.iter().find(|(n, _)| n == &f.name) {
            lines.push(format!("Saved       {}", mask(p)));
        }
        lines.push(format!(
            "{} receives the key during the ACP check or start.",
            crate::ui::format_ui::sanitize_agent_text(id)
        ));
        let hint = if !f.edit {
            "Enter Check   y Start   k Replace   Esc Cancel"
        } else if f.replace {
            "y Replace shared key and check   Esc Cancel"
        } else {
            lines.push(format!(
                "{} key    {}",
                if f.saved { "Replace" } else { "Add" },
                "*".repeat(f.value.len().min(42))
            ));
            if f.saved {
                "Enter Review replacement   Del Clear   Esc Cancel"
            } else {
                "Enter Save and check   Del Clear   Esc Cancel"
            }
        };
        (lines, hint)
    }
    pub(super) fn inventory(&self) -> Vec<String> {
        self.keys
            .iter()
            .enumerate()
            .map(|(i, (name, p))| {
                let Some(key) = provider_keys::by_name(name) else {
                    return format!("Other key {} · {}", i + 1, mask(p));
                };
                let available = self
                    .account
                    .as_ref()
                    .is_some_and(|r| r.bindings.iter().any(|b| b.key == key));
                format!(
                    "{} · {} · {} · {name}",
                    key.label,
                    mask(p),
                    if available {
                        "Compatible"
                    } else {
                        "No direct binding"
                    }
                )
            })
            .collect()
    }
    pub(super) fn inventory_key(&mut self, k: KeyCode) {
        let last = self.keys.len().saturating_sub(1);
        match k {
            Esc | Char('i') => {
                self.page = Page::Providers;
                self.index = self.previous_index
            }
            Home => self.index = 0,
            End => self.index = last,
            Down => self.index = (self.index + 1).min(last),
            Up => self.index = self.index.saturating_sub(1),
            PageUp => self.index = self.index.saturating_sub(8),
            PageDown => self.index = (self.index + 8).min(last),
            _ => {}
        }
    }
}
