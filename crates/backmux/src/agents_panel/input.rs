//! Keyboard and mouse input handling for the floating Agents toolbar panel.

use std::path::Path;

use crate::bmux::profiles;
use crate::changes_inbox::InboxAction;

use super::form::{AgentForm, FormFocus};
use super::{AgentsMode, AgentsPanel, PanelTab};

impl AgentsPanel {
    pub fn handle_key(
        &mut self,
        key: &[u8],
        body_rows: usize,
        home: Option<&Path>,
    ) -> InboxAction {
        if !self.open || key.is_empty() {
            return InboxAction::None;
        }
        let _ = self.poll_worker();
        if self.tab == PanelTab::Changes {
            if key == b"\t" {
                self.switch_tab(PanelTab::Agents);
                return InboxAction::Redraw;
            }
            let act = self
                .changes
                .handle_key(key, body_rows.saturating_sub(1).max(1), home);
            if matches!(act, InboxAction::Close) {
                self.open = false;
            }
            return act;
        }
        match &self.mode {
            AgentsMode::List => self.handle_list_key(key),
            AgentsMode::Rename { .. } => self.handle_rename_key(key),
            AgentsMode::Form(_) => self.handle_form_key(key),
        }
    }

    fn handle_list_key(&mut self, key: &[u8]) -> InboxAction {
        self.notice = None;
        match key {
            b"\x1b" | b"q" => {
                self.hide();
                InboxAction::Close
            }
            b"\t" => {
                self.switch_tab(PanelTab::Changes);
                InboxAction::Redraw
            }
            b"v" | b"V" => {
                self.view = self.view.next();
                self.selected = 0;
                self.refresh_matrix();
                InboxAction::Redraw
            }
            b"l" | b"L" => {
                self.view = if self.view == super::AgentsView::Leaderboard {
                    super::AgentsView::Profiles
                } else {
                    super::AgentsView::Leaderboard
                };
                self.selected = 0;
                self.refresh_matrix();
                InboxAction::Redraw
            }
            b"x" | b"X" => {
                self.start_custom_recipe();
                InboxAction::Redraw
            }
            b"\x1b[A" if self.list_len() > 0 => {
                self.selected = self.selected.saturating_sub(1);
                InboxAction::Redraw
            }
            b"\x1b[B" if self.list_len() > 0 => {
                self.selected = (self.selected + 1).min(self.list_len() - 1);
                InboxAction::Redraw
            }
            b"n" | b"N" => {
                let form = AgentForm::new_profile(&self.store, &self.profiles);
                self.mode = AgentsMode::Form(Box::new(form));
                self.start_form_meta_load();
                InboxAction::Redraw
            }
            b"e" | b"E" if self.view == super::AgentsView::Profiles => self.edit_selected(false),
            b"g" | b"G" if self.view == super::AgentsView::Profiles => self.toggle_global(),
            b"r" | b"R" => {
                if let Some(p) = self.profiles.get(self.selected) {
                    self.mode = AgentsMode::Rename {
                        old: p.name.clone(),
                        draft: p.name.clone(),
                    };
                } else {
                    self.notice = Some("Select a saved agent profile to rename.".into());
                }
                InboxAction::Redraw
            }
            b"k" | b"K" => {
                if let Some(p) = self.profiles.get(self.selected).cloned() {
                    let mut updated = p;
                    updated.keep = !updated.keep;
                    match profiles::upsert_profile(&self.store, updated) {
                        Ok(list) => self.profiles = list,
                        Err(e) => self.notice = Some(e),
                    }
                }
                InboxAction::Redraw
            }
            b"d" | b"D" => {
                if let Some(p) = self.profiles.get(self.selected).cloned() {
                    match profiles::delete_profile(&self.store, &p.name) {
                        Ok(list) => {
                            if self.selected_global() {
                                if let Err(err) = self.set_global(None) {
                                    self.profile_write_failed(err, list);
                                    return InboxAction::Redraw;
                                }
                            } else {
                                self.notice = Some(format!("Deleted saved agent '{}'.", p.name));
                            }
                            self.profiles = list;
                            if self.selected >= self.list_len() && self.selected > 0 {
                                self.selected -= 1;
                            }
                        }
                        Err(e) => self.notice = Some(e),
                    }
                } else {
                    self.notice = Some("Select a saved profile to delete (use Records to end a live process).".into());
                }
                InboxAction::Redraw
            }
            b"\r" | b"\n" => self.launch_selected(),
            _ => InboxAction::None,
        }
    }

    fn handle_rename_key(&mut self, key: &[u8]) -> InboxAction {
        let AgentsMode::Rename { old, draft } = &mut self.mode else {
            return InboxAction::None;
        };
        match key {
            b"\x1b" => {
                self.mode = AgentsMode::List;
            }
            b"\r" | b"\n" => {
                let old_name = old.clone();
                let new_name = draft.trim().to_string();
                match profiles::rename_profile(&self.store, &old_name, &new_name) {
                    Ok(list) => {
                        self.mode = AgentsMode::List;
                        if self.global_profile(&old_name) {
                            if let Err(err) = self.set_global(Some(&new_name)) {
                                self.profile_write_failed(err, list);
                                return InboxAction::Redraw;
                            }
                        } else {
                            self.notice = Some(format!("Renamed '{old_name}' to '{new_name}'."));
                        }
                        self.profiles = list;
                    }
                    Err(e) => {
                        self.mode = AgentsMode::List;
                        self.notice = Some(e);
                    }
                }
            }
            b"\x15" => draft.clear(),
            b"\x7f" | b"\x08" => {
                draft.pop();
            }
            bytes => {
                if let Ok(s) = std::str::from_utf8(bytes) {
                    for c in s.chars().filter(|c| !c.is_control()) {
                        draft.push(c);
                    }
                }
            }
        }
        InboxAction::Redraw
    }

    fn handle_form_key(&mut self, key: &[u8]) -> InboxAction {
        let store = self.store.clone();
        let existing = self.profiles.clone();
        let AgentsMode::Form(form) = &mut self.mode else {
            return InboxAction::None;
        };
        match &form.focus {
            FormFocus::EditingName => {
                match key {
                    b"\x1b" | b"\r" | b"\n" => form.focus = FormFocus::Fields,
                    b"\x15" => {
                        form.name.clear();
                        form.name_touched = true;
                    }
                    b"\x7f" | b"\x08" => {
                        form.name.pop();
                        form.name_touched = true;
                    }
                    bytes => {
                        if let Ok(s) = std::str::from_utf8(bytes) {
                            for c in s.chars().filter(|c| !c.is_control()) {
                                form.name.push(c);
                                form.name_touched = true;
                            }
                        }
                    }
                }
                return InboxAction::Redraw;
            }
            FormFocus::EnteringKey { .. } => {
                let mut save: Option<(String, String)> = None;
                let mut cancel = false;
                if let FormFocus::EnteringKey { cred_name, draft } = &mut form.focus {
                    match key {
                        b"\x1b" => cancel = true,
                        b"\r" | b"\n" => save = Some((cred_name.clone(), draft.clone())),
                        b"\x7f" | b"\x08" => {
                            draft.pop();
                        }
                        b"\x15" => draft.clear(),
                        bytes => {
                            if let Ok(s) = std::str::from_utf8(bytes) {
                                let clean = s.replace("\x1b[200~", "").replace("\x1b[201~", "");
                                for c in clean.chars().filter(|c| !c.is_control()) {
                                    draft.push(c);
                                }
                            }
                        }
                    }
                }
                if cancel {
                    form.focus = FormFocus::Fields;
                } else if let Some((cred, val)) = save {
                    match form.save_vault_key(&store, &cred, &val) {
                        Ok(()) => form.focus = FormFocus::Fields,
                        Err(e) => form.note = Some(e),
                    }
                }
                return InboxAction::Redraw;
            }
            FormFocus::PickHarness { query, .. } => {
                let matches: Vec<usize> = form
                    .filtered_harnesses(query)
                    .into_iter()
                    .map(|(i, _)| i)
                    .collect();
                let count = matches.len();
                let mut chosen = None;
                let mut close = false;
                if let FormFocus::PickHarness { query, selected } = &mut form.focus {
                    match key {
                        b"\x1b" => close = true,
                        b"\x1b[A" if count > 0 => *selected = selected.saturating_sub(1),
                        b"\x1b[B" if count > 0 => *selected = (*selected + 1).min(count - 1),
                        b"\x1b[5~" if count > 0 => *selected = selected.saturating_sub(10),
                        b"\x1b[6~" if count > 0 => *selected = (*selected + 10).min(count - 1),
                        b"\r" | b"\n" => {
                            if let Some(&orig) = matches.get((*selected).min(count.saturating_sub(1))) {
                                chosen = Some(orig);
                            }
                            close = true;
                        }
                        b"\x7f" | b"\x08" => {
                            query.pop();
                            *selected = 0;
                        }
                        bytes => {
                            if let Ok(s) = std::str::from_utf8(bytes) {
                                for c in s.chars().filter(|c| !c.is_control()) {
                                    query.push(c);
                                    *selected = 0;
                                }
                            }
                        }
                    }
                }
                if close {
                    form.focus = FormFocus::Fields;
                }
                if let Some(idx) = chosen {
                    form.select_harness(idx, &store, &existing);
                }
                return InboxAction::Redraw;
            }
            FormFocus::PickModel { query, custom, .. } => {
                let is_custom = *custom || form.models.is_empty();
                let matches: Vec<String> = if is_custom {
                    Vec::new()
                } else {
                    form.filtered_models(query).into_iter().map(|m| m.id.clone()).collect()
                };
                let count = matches.len();
                let mut picked = None;
                let mut close = false;
                let mut refresh = false;
                if let FormFocus::PickModel { query, selected, custom } = &mut form.focus {
                    if is_custom {
                        match key {
                            b"\x1b" => close = true,
                            b"\x12" => refresh = true,
                            b"\r" | b"\n" => {
                                if !query.trim().is_empty() {
                                    picked = Some(query.trim().to_string());
                                }
                                close = true;
                            }
                            b"\x7f" | b"\x08" => {
                                query.pop();
                            }
                            bytes => {
                                if let Ok(s) = std::str::from_utf8(bytes) {
                                    for c in s.chars().filter(|c| !c.is_control()) {
                                        query.push(c);
                                    }
                                }
                            }
                        }
                    } else {
                        match key {
                            b"\x1b" => close = true,
                            b"\x12" => refresh = true,
                            b"\x14" => {
                                *custom = true;
                                query.clear();
                            }
                            b"\x1b[A" if count > 0 => *selected = selected.saturating_sub(1),
                            b"\x1b[B" if count > 0 => *selected = (*selected + 1).min(count - 1),
                            b"\x1b[5~" if count > 0 => *selected = selected.saturating_sub(10),
                            b"\x1b[6~" if count > 0 => *selected = (*selected + 10).min(count - 1),
                            b"\r" | b"\n" => {
                                if let Some(mid) = matches.get((*selected).min(count.saturating_sub(1))) {
                                    picked = Some(mid.clone());
                                }
                                close = true;
                            }
                            b"\x7f" | b"\x08" => {
                                query.pop();
                                *selected = 0;
                            }
                            bytes => {
                                if let Ok(s) = std::str::from_utf8(bytes) {
                                    for c in s.chars().filter(|c| !c.is_control()) {
                                        query.push(c);
                                        *selected = 0;
                                    }
                                }
                            }
                        }
                    }
                }
                if close {
                    form.focus = FormFocus::Fields;
                }
                if let Some(m) = picked {
                    form.model = m;
                }
                if refresh {
                    self.start_catalog_fetch(true);
                }
                return InboxAction::Redraw;
            }
            FormFocus::Fields => {}
        }

        let max_field = form.field_count() - 1;
        match key {
            b"g" | b"G" => {
                form.global = !form.global;
                InboxAction::Redraw
            }
            b"\x1b" => {
                self.mode = AgentsMode::List;
                InboxAction::Redraw
            }
            b"\x1b[A" => {
                form.field = form.field.saturating_sub(1);
                InboxAction::Redraw
            }
            b"\x1b[B" => {
                form.field = (form.field + 1).min(max_field);
                InboxAction::Redraw
            }
            b"\x1b[D" => {
                match form.field {
                    1 if !form.harnesses.is_empty() => {
                        let next = form.harness_idx.checked_sub(1).unwrap_or(form.harnesses.len() - 1);
                        form.select_harness(next, &store, &existing);
                    }
                    i if i == max_field - 1 => form.global = !form.global,
                    2 => form.cycle_connection(&store, false, &existing),
                    _ => {}
                }
                InboxAction::Redraw
            }
            b"\x1b[C" => {
                match form.field {
                    1 if !form.harnesses.is_empty() => {
                        let next = (form.harness_idx + 1) % form.harnesses.len();
                        form.select_harness(next, &store, &existing);
                    }
                    i if i == max_field - 1 => form.global = !form.global,
                    2 => form.cycle_connection(&store, true, &existing),
                    _ => {}
                }
                InboxAction::Redraw
            }
            b"k" | b"K" => {
                if let Some(cred_name) = form.provider_credential_name() {
                    form.note = None;
                    form.focus = FormFocus::EnteringKey {
                        cred_name,
                        draft: String::new(),
                    };
                } else {
                    form.note = Some("Agent settings use the agent's own sign-in or API key (no Backmux vault key).".into());
                }
                InboxAction::Redraw
            }
            b"s" | b"S" => self.commit_form(false),
            b"\r" | b"\n" => {
                let f = form.field;
                let has_proxy = form.provider_idx.is_some();
                match f {
                    0 => {
                        form.focus = FormFocus::EditingName;
                        InboxAction::Redraw
                    }
                    1 => {
                        form.focus = FormFocus::PickHarness {
                            query: String::new(),
                            selected: form.harness_idx,
                        };
                        InboxAction::Redraw
                    }
                    2 => {
                        form.cycle_connection(&store, true, &existing);
                        InboxAction::Redraw
                    }
                    i if i == max_field - 1 => {
                        form.global = !form.global;
                        InboxAction::Redraw
                    }
                    3 if has_proxy => {
                        let custom = form.models.is_empty();
                        let need_fetch = custom && !form.catalog_loading;
                        let q = if custom { form.model.clone() } else { String::new() };
                        form.focus = FormFocus::PickModel {
                            query: q,
                            selected: form.models.iter().position(|m| m.id == form.model).unwrap_or(0),
                            custom,
                        };
                        if need_fetch {
                            self.start_catalog_fetch(false);
                        }
                        InboxAction::Redraw
                    }
                    _ => self.commit_form(true),
                }
            }
            _ => InboxAction::None,
        }
    }
}

#[path = "pointer.rs"]
mod pointer;
