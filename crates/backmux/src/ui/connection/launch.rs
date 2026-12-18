use super::*;

impl Browser {
    pub(super) fn save(&mut self) {
        if let Err(e) = providers::write(&self.store.join("inference/selection.json"), &self.route)
        {
            self.note = e
        }
    }

    pub(super) fn refresh_keys(&mut self) {
        use crate::acp::provider_keys::{by_name,usable};
        self.invalid_keys.clear();
        match crate::vault::Vault::open(self.store.join("vault")) {
            Ok(vault) => {
                self.keys=vault.previews();
                for (name,_) in &self.keys {
                    if let Some(k)=by_name(name) {
                        if !vault.get(name).is_some_and(|v|usable(k,v)) {
                            self.invalid_keys.insert(name.clone());
                        }
                    }
                }
            }
            Err(_) => {
                self.keys.clear();
                self.note = "Cannot open the vault.".into();
            }
        }
    }

    pub(super) fn change_key(&mut self) {
        self.refresh_keys();
        let Some(route) = &mut self.route else {
            return;
        };
        let default = self.providers[self.provider].credential.as_ref();
        let mut choices = self
            .keys
            .iter()
            .map(|(name, _)| name)
            .filter(|name| Some(*name) != default && self.providers[self.provider].accepts(name));
        let current = route
            .credential
            .as_ref()
            .filter(|name| Some(*name) != default);
        if let Some(name) = current {
            // A deleted override must return to the endpoint default before
            // another credential can be selected.
            choices.find(|other| *other == name);
        }
        let from_default = current.is_none();
        route.credential = choices.next().cloned();
        if from_default && route.credential.is_none() && self.note.is_empty() {
            self.note = "No other compatible keys. Press p to manage keys.".into();
        }
        self.save();
    }

    pub(super) fn review(&mut self, wake: Option<WakeSender>) {
        let Some(route) = &self.route else {
            self.catalog(false, wake);
            return;
        };
        let Some(index) = self.providers.iter().position(|p| p.id == route.provider) else {
            self.index = 0;
            self.page = Page::Providers;
            self.note = "Saved provider missing. Choose another.".into();
            return;
        };
        self.provider = index;
        self.refresh_keys();
        self.page = Page::Review;
    }

    fn checked_route(&self, action: char, entry: &AgentEntry) -> Result<Route, String> {
        let mut route = self.route.clone().ok_or("Choose a model first.")?;
        route.offline = matches!(action, 't' | 'o');
        route.budget = None;
        if !entry.is_runnable() {
            return Err("Install first. Press Esc, then Enter.".into());
        }
        if matches!(action, 'o' | 'c') && !harness::verified_proxy(&entry.agent.id) {
            return Err(format!(
                "{} cannot be proxied through Backmux ({}). Press Esc, then Enter to launch Direct (harness login).",
                entry.display_name(),
                harness::proxy_summary(&entry.agent.id)
            ));
        }
        if action == 'l' {
            route.budget = Some(
                self.budget
                    .parse()
                    .map_err(|_| "Set a test budget with b.")?,
            );
        }
        route.validate()?;
        if !route.offline {
            let ep = Endpoint::get(&self.store, &route.provider)?;
            if self.providers.get(self.provider) != Some(&ep) {
                return Err("Provider changed. Reopen /agent list.".into());
            }
            if let Some(name) = route.credential_for(&ep) {
                if !ep.accepts(name) {return Err("Choose a compatible key with k.".into())}
                if self.invalid_keys.contains(name) || !self.keys.iter().any(|(key, _)| key == name) {
                    return Err("Key missing. Add it in Proxy providers.".into());
                }
            }
            if action == 'l' && ep.current(&self.store) {
                let cached = ep.cached(&self.store);
                let model = cached
                    .as_ref()
                    .and_then(|rows| rows.iter().find(|m| m.id == route.model));
                if model.is_some_and(|m| m.prices().is_none()) {
                    return Err("Live tests need prices. Press t to test offline.".into());
                }
            }
        }
        Ok(route)
    }

    pub(super) fn launch(
        &mut self,
        action: char,
        entry: &AgentEntry,
        wake: Option<WakeSender>,
        confirmed: bool,
    ) -> PickerAction {
        if matches!(action, 'c' | 'l') {
            self.refresh_keys();
        }
        let route = match self.checked_route(action, entry) {
            Ok(route) => route,
            Err(message) => {
                self.note = message;
                return PickerAction::Stay;
            }
        };
        if !route.offline && !confirmed {
            self.confirm = Some(action);
            return PickerAction::Stay;
        }
        if !route.offline && confirmed {
            if let Err(e)=self.providers[self.provider].approve_destination(&self.store){
                self.note=e;
                return PickerAction::Stay;
            }
        }
        if matches!(action, 'o' | 'c') {
            return PickerAction::Routed(entry.agent.id.clone(), route);
        }
        let Ok(cancel) = CancelPipe::new() else {
            self.note = "Cannot create test cancellation pipe.".into();
            return PickerAction::Stay;
        };
        self.cancel = Some(cancel.clone());
        let store = self.store.clone();
        let entry = entry.clone();
        self.note = format!(
            "Testing {} · {} · Esc cancels",
            entry.display_name(),
            if route.offline { "offline" } else { "live" }
        );
        self.spawn(wake, move || {
            Reply::Test(evaluation::test(&store, &entry, route, None, cancel))
        });
        PickerAction::Stay
    }
}
