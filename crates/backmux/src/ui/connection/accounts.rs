use super::*;
use crate::acp::{
    probe::{agent_accounts, AccountState},
    registry::{resolve_home_dir, AgentAvailability},
};
use crate::ui::format_ui::sanitize_agent_text;

impl Browser {
    pub(super) fn check_account(&mut self, entry: &AgentEntry, wake: Option<WakeSender>) {
        self.account = None;
        self.load_info(false,wake.clone());
        self.client = entry.agent.id.clone();
        self.refresh_keys();
        self.index = 0;
        if !matches!(entry.availability, AgentAvailability::Installed { .. }) {
            self.note = "Install the adapter to check sign-in.".into();
            return;
        }
        let (Ok(home), Ok(cancel)) = (resolve_home_dir(), CancelPipe::new()) else {
            self.note = "Account check unavailable.".into();
            return;
        };
        let store = self.store.clone();
        let cwd = self.cwd.clone();
        let entry = entry.clone();
        self.cancel = Some(cancel.clone());
        self.note = "Checking account…   Esc Back".into();
        self.spawn(wake, move || {
            Reply::Account(agent_accounts(&entry, &store, &cwd, &home, &cancel))
        });
    }

    pub(super) fn account_text(&self) -> String {
        let Some(r) = &self.account else {
            return "Agent settings".into();
        };
        let state = match r.state {
            AccountState::Authenticated if self.rejected => "Adapter reports signed in, prompt rejected",
            AccountState::Authenticated => "Signed in",
            AccountState::Unauthenticated => "Sign-in required",
            AccountState::NotRequired => "No sign-in required",
            AccountState::Unsupported => "Adapter does not report sign-in",
            AccountState::NeedsAdapter => "Prepare the adapter first",
            AccountState::TimedOut => "Check timed out",
            AccountState::Cancelled => "Check cancelled",
            AccountState::Failed => "Account check failed",
            AccountState::Unknown => "Sign-in unknown",
        };
        state.into()
    }

    pub(super) fn account_lines(&self) -> Vec<String> {
        let Some(r) = &self.account else {
            return vec![];
        };
        let mut accounts = r.accounts.iter().collect::<Vec<_>>();
        accounts.sort_by_key(|a| a.active != Some(true));
        accounts
            .into_iter()
            .map(|a| {
                let label = sanitize_agent_text(&a.label);
                let source = a
                    .description
                    .as_deref()
                    .map(|s| format!(" · {}", sanitize_agent_text(s)))
                    .unwrap_or_default();
                let prefix = match a.active {
                    Some(true) => "Active",
                    Some(false) => "Inactive",
                    None => "Account",
                };
                format!(" {prefix} · {label}{source}")
            })
            .collect()
    }
}
