use super::*;

impl Browser {
    pub(super) fn save(&mut self) {
        if let Err(e) = providers::write(&self.store.join("inference/selection.json"), &self.route)
        {
            self.note = e
        }
    }

    pub(super) fn refresh_keys(&mut self) {
        match providers::credentials(&self.store) {
            Ok(keys) => self.keys = keys,
            Err(message) => {
                self.keys.clear();
                self.note = message;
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
            .filter(|name| Some(*name) != default);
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
            self.note = "No other keys. Use /secret set <name>.".into();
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
                if !self.keys.iter().any(|(key, _)| key == name) {
                    return Err(format!("Key missing. Press k or use /secret set {name}."));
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
