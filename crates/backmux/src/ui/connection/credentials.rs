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

enum Target {
    Direct(Binding),
    Proxy(Endpoint),
}
pub(super) struct KeyForm {
    target: Target,
    back: Page,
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
    pub(super) fn filter_providers(&mut self, k: KeyCode) -> bool {
        if self.pending.is_some() {
            return false;
        }
        if self.filtering {
            match k {
                Char(c) if !c.is_control() && self.provider_filter.len() < 64 => {
                    self.provider_filter.push(c)
                }
                Backspace => {
                    self.provider_filter.pop();
                }
                Esc => {
                    self.provider_filter.clear();
                    self.filtering = false;
                }
                Enter | Down | Up => {
                    self.filtering = false;
                    return false;
                }
                _ => {}
            }
        } else if k == Char('/') {
            self.filtering = true;
            self.provider_filter.clear();
        } else if k == Esc && !self.provider_filter.is_empty() {
            self.provider_filter.clear();
        } else {
            return false;
        }
        self.index = 0;
        self.note.clear();
        true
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
            let key = &b.key;
            let mut saved = false;
            let slot = if b.slot.is_some() {
                format!(" · ACP {:.8}", b.token())
            } else {
                String::new()
            };
            for (name, preview) in self.keys.iter().filter(|(k, _)| key.matches(k)) {
                saved = true;
                let (rank, status) = match self.checked(b, name) {
                    _ if self.invalid_keys.contains(name) => (2, "Check key · Replace"),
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
                    Choice::Key(b.clone(), key.variable.clone(), false),
                ));
            }
        }
        rows.sort_by_key(|r| r.0);
        rows.into_iter().map(|(_, label, c)| (label, c)).collect()
    }
    pub(super) fn edit_key(&mut self, binding: Binding, name: String, saved: bool, replace: bool) {
        self.page = Page::Key;
        self.key_form = Some(KeyForm {
            target: Target::Direct(binding),
            back: Page::Providers,
            saved,
            edit: !saved || replace || self.invalid_keys.contains(&name),
            name,
            replace: false,
            value: Zeroizing::new(String::with_capacity(4096)),
        });
    }
    pub(super) fn proxy_editor(&mut self, index: usize) {
        let ep = &self.providers[index];
        if !harness::verified_proxy(&self.client) {
            return;
        }
        if ep.catalog_variable.is_none() && !matches!(ep.id.as_str(), "venice" | "openrouter") {
            self.note = "Use the configured credential for this custom endpoint.".into();
            return;
        }
        let Some(var) = ep
            .catalog_variable
            .as_deref()
            .or_else(|| provider_keys::by_name(&ep.id).map(|k| k.variable))
        else {
            self.note = "Use the configured credential for this custom endpoint.".into();
            return;
        };
        let existing = ep
            .credential
            .as_ref()
            .filter(|name| self.keys.iter().any(|(n, _)| *name == n));
        self.key_form = Some(KeyForm {
            target: Target::Proxy(ep.clone()),
            back: self.page,
            name: existing
                .cloned()
                .or_else(|| ep.catalog_variable.as_ref().and(ep.credential.clone()))
                .unwrap_or_else(|| var.into()),
            saved: existing.is_some(),
            edit: true,
            replace: false,
            value: Zeroizing::new(String::with_capacity(4096)),
        });
        self.page = Page::Key;
    }
    pub(super) fn form_info(&self) -> Option<crate::bmux::provider_info::Info> {
        Some(match &self.key_form.as_ref()?.target {
            Target::Direct(b) => self.direct_info(b),
            Target::Proxy(ep) => self.proxy_info(ep),
        })
    }
    pub(super) fn proxy_form(&self) -> bool {
        self.key_form
            .as_ref()
            .is_some_and(|f| matches!(f.target, Target::Proxy(_)))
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
        self.check_many(entry, vec![(binding, name)], wake)
    }
    pub(super) fn check_saved(&mut self, entry: &AgentEntry, wake: Option<WakeSender>) {
        let keys = self
            .choices()
            .into_iter()
            .filter_map(|(_, c)| match c {
                Choice::Key(b, n, true) if !self.invalid_keys.contains(&n) => Some((b, n)),
                _ => None,
            })
            .collect();
        self.check_many(entry, keys, wake)
    }
    fn check_many(
        &mut self,
        entry: &AgentEntry,
        keys: Vec<(Binding, String)>,
        wake: Option<WakeSender>,
    ) {
        if self.client != entry.agent.id || keys.is_empty() {
            return;
        }
        let Ok(cancel) = CancelPipe::new() else {
            self.note = "Cannot start the check.".into();
            return;
        };
        self.cancel = Some(cancel.clone());
        let version = self.version();
        let (store, cwd, entry) = (self.store.clone(), self.cwd.clone(), entry.clone());
        self.page = Page::Providers;
        self.note = format!(
            "Checking {} saved key(s) with {}…   Esc Cancel",
            keys.len(),
            crate::ui::format_ui::sanitize_agent_text(&self.client)
        );
        self.spawn(wake, move || {
            let mut results = vec![];
            for (binding, name) in keys {
                if cancel.is_cancelled() {
                    break;
                }
                let ok =
                    provider_setup::check(&entry, &store, &cwd, &binding, &name, cancel.clone())
                        .is_ok();
                results.push(Check {
                    client: entry.agent.id.clone(),
                    binding,
                    name,
                    version,
                    ok,
                });
            }
            Reply::Checked(results)
        })
    }
    pub(super) fn checked_reply(&mut self, mut results: Vec<Check>) {
        if results.len() != 1 {
            let ready = results
                .iter()
                .filter(|c| c.ok && c.version == self.version())
                .count();
            self.note = format!(
                "{} of {} ACP sessions ready · No inference request sent.",
                ready,
                results.len()
            );
            self.checks.retain(|c| {
                !results
                    .iter()
                    .any(|r| c.client == r.client && c.binding == r.binding && c.name == r.name)
            });
            self.checks.extend(results);
            self.index = 0;
            self.refresh_keys();
            return;
        }
        let result = results.pop().unwrap();
        self.refresh_keys();
        self.note = if result.version != self.version() {
            "Vault changed. Check again."
        } else if result.ok {
            "ACP session ready · Provider access untested."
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
            self.page = self.key_form.as_ref().map_or(Page::Providers, |f| f.back);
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
                        if let Target::Direct(b) = f.target {
                            self.check_key(entry, b, f.name, wake)
                        }
                    }
                    Char('y') => {
                        let f = self.key_form.take().unwrap();
                        if let Target::Direct(b) = f.target {
                            return self.start_key(&entry.agent.id, &b, &f.name);
                        }
                    }
                    _ => {}
                }
            } else if f.replace && k != Char('y') {
                f.replace = false;
            } else if k == Enter || f.replace {
                if f.value.len() < crate::vault::mask::MIN_SECRET_LEN {
                    self.note = "Enter at least eight characters.".into();
                } else if provider_keys::by_name(&f.name).map_or_else(
                    || provider_keys::prefix(&f.value).is_some(),
                    |key| provider_keys::check_prefix(key, &f.value).is_err(),
                ) {
                    self.note = "The key prefix suggests another provider.".into();
                } else if f.saved && !f.replace {
                    f.replace = true;
                } else {
                    if Vault::open(self.store.join("vault"))
                        .and_then(|mut v| v.set_from_picker(&f.name, &f.value, f.saved))
                        .is_err()
                    {
                        self.note = "Could not save the key in the vault.".into();
                        return PickerAction::Stay;
                    }
                    let f = self.key_form.take().unwrap();
                    self.refresh_keys();
                    self.update_providers(Endpoint::list(&self.store));
                    match f.target {
                        Target::Direct(b) => self.check_key(entry, b, f.name, wake),
                        Target::Proxy(ep) => {
                            if f.back == Page::Review {
                                self.page = Page::Review;
                            } else {
                                self.page = Page::Providers;
                                self.index = self.choices().len()
                                    + self
                                        .proxy_indices()
                                        .iter()
                                        .position(|&i| self.providers[i].id == ep.id)
                                        .unwrap_or(0);
                            }
                            self.note = "Key saved in the vault.".into();
                        }
                    }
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
        let mut lines = match &f.target {
            Target::Direct(b) => {
                let mut lines = vec![
                    format!("Provider    {}", b.key.label),
                    self.direct_info(b)
                        .description
                        .unwrap_or_else(|| b.key.description()),
                    format!("Vault       {}", f.name),
                ];
                if b.slot.is_none() {
                    lines.push(format!("Variable    {}", b.variable(id)))
                }
                lines.push(b.setting(id));
                lines
            }
            Target::Proxy(ep) => vec![
                format!(
                    "Provider    {}",
                    crate::ui::format_ui::sanitize_agent_text(&ep.name)
                ),
                self.proxy_info(ep)
                    .description
                    .unwrap_or_else(|| proxies::about(ep)),
                format!("URL         {}", ep.base),
                format!(
                    "Variable    {}",
                    ep.catalog_variable
                        .as_deref()
                        .or_else(|| provider_keys::by_name(&ep.id).map(|k| k.variable))
                        .unwrap_or("Custom")
                ),
                format!("Vault       {}", f.name),
                format!("Backmux proxy · {}", harness::method(id)),
                "Only Backmux sends this key to the provider.".into(),
            ],
        };
        let proxy = matches!(f.target, Target::Proxy(_));
        if let Some((_, p)) = self.keys.iter().find(|(n, _)| n == &f.name) {
            lines.push(format!("Saved       {}", mask(p)));
        }
        if !proxy {
            lines.push(format!(
                "{} receives the key during the ACP check or start.",
                crate::ui::format_ui::sanitize_agent_text(id)
            ));
        }
        let hint = if !f.edit {
            "Enter Check   y Start   k Replace   Esc Cancel"
        } else if f.replace {
            if proxy {
                "y Replace shared key   Esc Cancel"
            } else {
                "y Replace shared key and check   Esc Cancel"
            }
        } else {
            lines.push(format!(
                "{} key    {}",
                if f.saved { "Replace" } else { "Add" },
                if f.value.is_empty() {
                    "Type or paste your key here".into()
                } else {
                    "*".repeat(f.value.len().min(42))
                }
            ));
            if f.saved {
                "Enter Review replacement   Del Clear   Esc Cancel"
            } else {
                if proxy {
                    "Enter Save key   Del Clear   Esc Cancel"
                } else {
                    "Enter Save and check   Del Clear   Esc Cancel"
                }
            }
        };
        (lines, hint)
    }
    pub(super) fn inventory(&self) -> Vec<String> {
        self.keys
            .iter()
            .enumerate()
            .map(|(i, (name, p))| {
                let direct = self
                    .account
                    .as_ref()
                    .and_then(|r| r.bindings.iter().find(|b| b.key.matches(name)));
                if let Some(b) = direct.filter(|_| provider_keys::by_name(name).is_none()) {
                    return format!(
                        "{} · {} · Compatible · {}",
                        b.key.label,
                        mask(p),
                        b.key.variable
                    );
                }
                let Some(key) = provider_keys::by_name(name) else {
                    if let Some(ep) = self.providers.iter().find(|ep| {
                        ep.catalog_variable.is_some() && ep.credential.as_ref() == Some(name)
                    }) {
                        return format!(
                            "{} · {} · Proxy · {}",
                            crate::ui::format_ui::sanitize_agent_text(&ep.name),
                            mask(p),
                            name
                        );
                    }
                    return format!("Other key {} · {}", i + 1, mask(p));
                };
                let available = self
                    .account
                    .as_ref()
                    .is_some_and(|r| r.bindings.iter().any(|b| b.key.matches(name)));
                format!(
                    "{} · {} · {} · {name}",
                    key.label,
                    mask(p),
                    if self.invalid_keys.contains(name) {
                        "Check key"
                    } else if available {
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
