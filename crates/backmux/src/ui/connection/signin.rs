//! Direct authentication choices for the selected local registry entry.
use super::*;
use crate::acp::{
    auth,
    harnesses::find_harness,
    probe::AccountState,
    registry::{resolve_home_dir, validate_registry_env, AgentAvailability},
};
use crate::ui::format_ui::sanitize_agent_text as clean;
use crossterm::event::KeyCode::*;

pub struct TerminalLogin {
    pub harness: String,
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
}

#[derive(Default)]
pub(super) struct KeyForm {
    name: String,
    variable: String,
    confirm: bool,
}

pub(super) enum Choice {
    Agent(usize),
    Terminal(usize),
    Key,
    Prepare,
}

impl Browser {
    pub(super) fn choices(&self) -> Vec<(String, Choice)> {
        let Some(report) = &self.account else {
            return vec![];
        };
        if report.state == AccountState::NeedsAdapter {
            return vec![("Prepare adapter for sign-in".into(), Choice::Prepare)];
        }
        let mut rows = Vec::new();
        for (i, method) in report.choices.iter().enumerate() {
            let label = clean(&method.name);
            if method.kind == "terminal" {
                rows.push((format!("{label} · Terminal"), Choice::Terminal(i)));
            } else {
                rows.push((label, Choice::Agent(i)));
            }
        }
        rows.push(("Use a vault key directly".into(), Choice::Key));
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
            Choice::Prepare => {
                let entry = entry.clone();
                self.note = "Preparing adapter…".into();
                self.spawn(wake, move || {
                    if let Err(err) = crate::bmux::package::prepare(&entry) {
                        return Reply::Prepared(Err(err));
                    }
                    Reply::Prepared(Ok(()))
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
            Choice::Key => {
                self.refresh_keys();
                if self.keys.is_empty() {
                    if self.note.is_empty() {
                        self.note = "No keys. Use /secret set <name>.".into();
                    }
                    return PickerAction::Stay;
                }
                let name = self
                    .keys
                    .iter()
                    .map(|(k, _)| k)
                    .find(|k| self.variable(&id, k).is_some())
                    .unwrap_or(&self.keys[0].0)
                    .clone();
                self.set_key(&id, name);
                self.page = Page::Key;
            }
        }
        PickerAction::Stay
    }

    fn variable(&self, id: &str, key: &str) -> Option<String> {
        if id == "cline" && key == "openrouter" {
            return Some("CLINE_API_KEY".into());
        }
        find_harness(id)?
            .secret_mappings
            .iter()
            .find(|(_, name)| *name == key)
            .map(|(var, _)| var.to_string())
    }

    fn set_key(&mut self, id: &str, name: String) {
        let variable = self
            .variable(id, &name)
            .unwrap_or_else(|| match name.as_str() {
                "openrouter" => "OPENROUTER_API_KEY".into(),
                "venice" => "VENICE_API_KEY".into(),
                _ => String::new(),
            });
        self.key_form = KeyForm {
            name,
            variable,
            confirm: false,
        };
    }

    pub(super) fn signin_key(&mut self, k: KeyCode, entry: &AgentEntry) -> PickerAction {
        self.note.clear();
        let id = &entry.agent.id;
        if k == Esc {
            self.page = Page::Providers;
            self.terminal = None;
        } else if self.page == Page::Terminal {
            if k == Char('y') {
                if let Some(login) = self.terminal.take() {
                    return PickerAction::Terminal(login);
                }
            }
        } else if self.key_form.confirm {
            if k == Char('y') {
                self.refresh_keys();
                let key = &self.key_form;
                if !self.keys.iter().any(|(name, _)| name == &key.name) {
                    self.note = "Key unavailable. Press Esc to return.".into();
                    return PickerAction::Stay;
                }
                return PickerAction::Key(id.clone(), key.variable.clone(), key.name.clone());
            }
            self.key_form.confirm = false;
        } else {
            let key = &mut self.key_form;
            match k {
                Down | Up | Tab | BackTab if !self.keys.is_empty() => {
                    let n = self.keys.len();
                    let current = self
                        .keys
                        .iter()
                        .position(|(name, _)| *name == key.name)
                        .unwrap_or(0);
                    let next = (current + if matches!(k, Down | Tab) { 1 } else { n - 1 }) % n;
                    self.set_key(id, self.keys[next].0.clone());
                }
                Backspace => {
                    key.variable.pop();
                }
                Delete => key.variable.clear(),
                Char(c) if (c.is_ascii_alphanumeric() || c == '_') && key.variable.len() < 255 => {
                    key.variable.push(c);
                }
                Enter => {
                    let var = &key.variable;
                    if var.starts_with("BACKMUX_")
                        || validate_registry_env(
                            &[(var.clone(), String::new())].into_iter().collect(),
                        )
                        .is_err()
                    {
                        self.note = "Enter a valid key variable name.".into();
                    } else {
                        key.confirm = true;
                    }
                }
                _ => {}
            }
        }
        PickerAction::Stay
    }

    pub(super) fn key_lines(&self, id: &str) -> Vec<String> {
        let key = &self.key_form;
        let mut lines = vec![
            format!("Vault key   {}", clean(&key.name)),
            format!("Variable    {}", clean(&key.variable)),
        ];
        if id == "cline" && key.variable == "CLINE_API_KEY" && key.name == "openrouter" {
            lines.push("Provider    OpenRouter · CLINE_PROVIDER=openrouter".into());
        } else if self.variable(id, &key.name).as_ref() != Some(&key.variable) {
            lines.push("Check the agent's variable name.".into());
            lines.push("Provider support is unverified.".into());
        }
        lines.push(format!("{} receives the key directly.", clean(id)));
        lines.push("The agent can save or share the key.".into());
        lines.push("Provider charges may apply.".into());
        lines
    }

    pub(super) fn confirming_key(&self) -> bool {
        self.key_form.confirm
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
