//! Direct authentication choices for the selected local registry entry.
use super::*;
use crate::acp::{
    auth,
    probe::AccountState,
    provider_setup::Binding,
    registry::{resolve_home_dir, AgentAvailability},
};
use crate::ui::format_ui::sanitize_agent_text as clean;

pub struct TerminalLogin {
    pub harness: String,
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
}

pub(super) enum Choice {
    Agent(usize),
    Terminal(usize),
    Native,
    Key(Binding, String, bool),
    Prepare,
    Browse,
    Find,
}

impl Browser {
    pub(super) fn choices(&self) -> Vec<(String, Choice)> {
        if self.proxy_only {
            return vec![];
        }
        let native = (format!("Native · {}", self.account_text()), Choice::Native);
        let Some(report) = &self.account else {
            return vec![native];
        };
        if report.state == AccountState::NeedsAdapter {
            return vec![
                ("Prepare adapter for sign-in".into(), Choice::Prepare),
                native,
            ];
        }
        let mut rows = self.provider_rows(report);
        if self.filtering || !self.provider_filter.is_empty() {
            let q = self.provider_filter.to_ascii_lowercase();
            rows.retain(|(_, c)| {
                matches!(c, Choice::Key(b,_,_) if
                [&b.key.provider, &b.key.label, &b.key.variable, b.variable(&self.client)]
                    .iter().any(|s| s.to_ascii_lowercase().contains(&q)))
            });
            return rows;
        }
        // Keep native sign-in and advertised methods in view even for
        // adapters with hundreds of providers.
        let saved = rows
            .iter()
            .take_while(|(_, choice)| matches!(choice, Choice::Key(_, _, true)))
            .count();
        let rest=rows.split_off(saved);
        if !report.bindings.is_empty(){
            rows.push(("Find a provider and add an API key".into(),Choice::Find));
        }
        rows.push(native);
        for (i, method) in report.choices.iter().enumerate() {
            let label = clean(&method.name);
            if method.kind == "terminal" {
                rows.push((format!("Sign in · {label} · Terminal"), Choice::Terminal(i)));
            } else {
                rows.push((label, Choice::Agent(i)));
            }
        }

        if harness::verified_proxy(&self.client) {
            rows.push(("Browse proxy providers · Models.dev".into(), Choice::Browse));
        }
        if self.rejected {
            rows.sort_by_key(|(_, choice)| !matches!(choice, Choice::Terminal(_) | Choice::Agent(_)));
        }
        rows.extend(rest);
        rows
    }

    pub(super) fn select_signin(
        &mut self,
        entry: &AgentEntry,
        choice: Choice,
        wake: Option<WakeSender>,
    ) -> PickerAction {
        let id = entry.agent.id.clone();
        match choice {
            Choice::Find => {
                self.filtering=true;
                self.provider_filter.clear();
                self.index=0;
            }
            Choice::Browse => self.browse_proxies(entry, false, wake),
            Choice::Prepare => {
                let entry = entry.clone();
                let (store, cwd) = (self.store.clone(), self.cwd.clone());
                let cancel = CancelPipe::new_or_unarmed();
                self.cancel = Some(cancel.clone());
                self.note = "Preparing adapter…".into();
                self.spawn(wake, move || {
                    if let Err(err) = crate::bmux::package::prepare(&entry) {
                        return Reply::Prepared(Err(err));
                    }
                    let Ok(home) = resolve_home_dir() else {
                        return Reply::Prepared(Err("Cannot find the adapter.".into()));
                    };
                    Reply::Account(crate::acp::probe::agent_accounts(
                        &entry, &store, &cwd, &home, &cancel,
                    ))
                });
            }
            Choice::Agent(i) => {
                let method = &self.account.as_ref().unwrap().choices[i];
                return PickerAction::Login(id, method.id.clone(), method.name.clone());
            }
            Choice::Terminal(i) => {
                let method = &self.account.as_ref().unwrap().choices[i];
                let AgentAvailability::Installed { argv, env, .. } = &entry.availability else {
                    return PickerAction::Stay;
                };
                let Some(mut argv) = resolve_home_dir()
                    .ok()
                    .and_then(|home| auth::installed_argv(&id, &home, argv))
                else {
                    self.note = "Adapter unavailable. Press r to check again.".into();
                    return PickerAction::Stay;
                };
                argv.extend_from_slice(&method.args);
                let mut env = env.clone();
                env.extend_from_slice(&method.env);
                self.terminal = Some(TerminalLogin {
                    harness: id,
                    argv,
                    env,
                });
                self.page = Page::Terminal;
            }
            Choice::Native => unreachable!(),
            Choice::Key(binding, name, saved) => {
                if self.checked(&binding, &name) == Some(true) {
                    return self.start_key(&id, &binding, &name);
                }
                self.edit_key(binding, name, saved, false);
            }
        }
        PickerAction::Stay
    }
}

impl TerminalLogin {
    pub(in crate::ui) fn run(
        self,
        agent: &mut crate::ui::agent_pane::AgentPane,
        terminal: &mut crate::ui::viewport::InlineTerminal,
    ) -> std::io::Result<Vec<crate::ui::commands::TranscriptEntry>> {
        use crate::ui::{commands::TranscriptEntry, first_run_flow::format_login_header, handoff};
        let prog = Path::new(&self.argv[0]);
        let args = &self.argv[1..];
        let header = format_login_header(&self.harness, prog, args, &self.env);
        let height = terminal.get_frame().area().height;
        terminal.capture_mouse(false)?;
        let (status, mut entries) = handoff::run_signin_on_terminal(
            terminal.inner_mut(),
            prog,
            args,
            &self.env,
            &agent.cwd,
            agent.store.as_deref(),
            &header,
        )?;
        let (w, h) = crossterm::terminal::size()?;
        terminal.replace_stdout(height, w, h)?;
        if status == Some(0) {
            entries.extend(agent.launch_broker(&self.harness, &[], None));
        } else {
            entries.push(TranscriptEntry::Notice(
                "Sign-in did not complete. Open /agent and press p to try again.".into(),
            ));
        }
        Ok(entries)
    }
}
