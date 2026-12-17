//! The `/wizard` setup flow's questions, answers, and key handling, without
//! drawing (`wizard_view.rs` draws it) or saving (`wizard_flow.rs` saves).

use super::format_ui::sanitize_agent_text;
use super::setup::{chat_name_error, Harness};
use crate::acp::harnesses::{find_harness, same_harness_or_id};

/// One screen of the wizard, in the order the person sees them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Harnesses,
    Usage,
    DefaultAgent,
    ChatName,
    Remote,
    Address,
    Start,
    Summary,
}

/// One ACP agent selectable as `default-agent` in the wizard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WizardAgent {
    pub id: String,
    pub name: String,
    pub installed: bool,
    pub needs_adapter: bool,
}

impl WizardAgent {
    pub fn display_name(&self) -> &str {
        let trimmed = self.name.trim();
        if trimmed.is_empty() {
            &self.id
        } else {
            trimmed
        }
    }
}

/// What bare `backmux` opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartWith {
    Shell,
    Interface,
}

impl StartWith {
    /// The `start` setting's value.
    pub fn value(self) -> &'static str {
        match self {
            StartWith::Shell => "shell",
            StartWith::Interface => "interface",
        }
    }
}

/// The answers so far, with defaults before the person answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answers {
    pub agents: bool,
    pub default_agent: Option<String>,
    pub chat_name: String,
    /// `[user@]address` to sign in to with `backmux connect` after saving.
    pub connect: Option<String>,
    pub start: StartWith,
}

/// A key the wizard handles. Other keys are ignored while it is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WizardKey {
    Up,
    Down,
    Enter,
    Esc,
    Backspace,
    Char(char),
}

/// What the caller does after a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Stay,
    /// Esc on the first step: close the wizard without saving.
    Leave,
    /// Enter on the summary: save the answers.
    Save,
}

#[derive(Debug, Clone)]
pub struct Wizard {
    step: Step,
    back: Vec<Step>,
    selected: usize,
    text: String,
    error: Option<String>,
    harnesses: Vec<Harness>,
    registry_agents: Vec<WizardAgent>,
    answers: Answers,
}

impl Wizard {
    pub fn new(harnesses: Vec<Harness>, chat_name: String) -> Self {
        Self {
            step: Step::Harnesses,
            back: Vec::new(),
            selected: 0,
            text: String::new(),
            error: None,
            harnesses,
            registry_agents: Vec::new(),
            answers: Answers {
                agents: true,
                default_agent: None,
                chat_name,
                connect: None,
                start: StartWith::Shell,
            },
        }
    }

    /// Supplies detected installed and available ACP registry agents.
    pub fn with_registry_agents(mut self, agents: Vec<WizardAgent>) -> Self {
        self.set_registry_agents(agents);
        self
    }

    /// Updates detected ACP registry agents (called when background load finishes).
    pub fn set_registry_agents(&mut self, mut agents: Vec<WizardAgent>) {
        agents.sort_by_key(|a| (!a.installed, a.needs_adapter));
        self.registry_agents = agents;
        if self.step == Step::DefaultAgent {
            self.selected = self.default_agent_initial_selection();
        }
    }

    /// Starts the answers from saved settings, so a second run shows them.
    pub fn with_saved(mut self, agents: bool, start: StartWith) -> Self {
        self.answers.agents = agents;
        self.answers.start = start;
        self
    }

    /// Preselects a saved `default-agent` value.
    pub fn with_default_agent(mut self, default_agent: Option<String>) -> Self {
        self.answers.default_agent =
            default_agent.filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("none"));
        self
    }

    pub fn registry_agents(&self) -> &[WizardAgent] {
        &self.registry_agents
    }

    pub fn step(&self) -> Step {
        self.step
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn harnesses(&self) -> &[Harness] {
        &self.harnesses
    }

    pub fn answers(&self) -> &Answers {
        &self.answers
    }

    pub fn set_error(&mut self, msg: String) {
        self.error = Some(msg);
    }

    /// Unified list of selectable agents: every registry agent plus any
    /// locally installed built-in harness (e.g. `claude`, `codex`) not yet in
    /// the loaded registry. Installed agents always appear first.
    pub fn selectable_agents(&self) -> Vec<WizardAgent> {
        let mut out = self.registry_agents.clone();
        for h in &self.harnesses {
            if h.found.is_none() {
                continue;
            }
            let Some(spec) = find_harness(h.name) else {
                continue;
            };
            if out.iter().any(|a| same_harness_or_id(&a.id, spec.name)) {
                continue;
            }
            out.push(WizardAgent {
                id: spec.registry_id.to_string(),
                name: spec.display_name.to_string(),
                installed: true,
                needs_adapter: !spec.is_native_acp(),
            });
        }
        if let Some(id) = self.answers.default_agent.as_ref().filter(|s| s.starts_with("profile:")) {
            out.push(WizardAgent {
                name: id[8..].to_owned(),
                id: id.clone(),
                installed: true,
                needs_adapter: false,
            });
        }
        out.sort_by_key(|a| (!a.installed, a.needs_adapter));
        out
    }

    /// Consistent sequential step progress `(current, total)` for the active
    /// path; `None` on the summary screen.
    pub fn progress(&self) -> Option<(usize, usize)> {
        let agents_avail = !self.selectable_agents().is_empty();
        let has_default = match self.step {
            Step::Usage => self.selected == 0 && agents_avail,
            _ => self.answers.agents && agents_avail,
        };
        let has_address = match self.step {
            Step::Remote => self.selected == 1,
            Step::Address => true,
            _ => self.answers.connect.is_some(),
        };
        let total = 5 + usize::from(has_default) + usize::from(has_address);
        let cur = match self.step {
            Step::Harnesses => 1,
            Step::Usage => 2,
            Step::DefaultAgent => 3,
            Step::ChatName => 3 + usize::from(has_default),
            Step::Remote => 4 + usize::from(has_default),
            Step::Address => 5 + usize::from(has_default),
            Step::Start => 5 + usize::from(has_default) + usize::from(has_address),
            Step::Summary => return None,
        };
        Some((cur, total))
    }

    /// The choices of the current step; empty on a text or summary step.
    pub fn choice_labels(&self) -> Vec<String> {
        match self.step {
            Step::Harnesses => vec!["Continue".into()],
            Step::Usage => vec![
                "Terminal multiplexer with agents".into(),
                "Terminal multiplexer only (no agents)".into(),
            ],
            Step::DefaultAgent => {
                let agents = self.selectable_agents();
                let installed_count = agents.iter().filter(|a| a.installed).count();
                let mut out = Vec::with_capacity(agents.len() + 1);
                for a in &agents[..installed_count] {
                    let tag = if a.id.starts_with("profile:") {
                        "global profile"
                    } else if a.needs_adapter {
                        "installed · downloads its adapter when started"
                    } else {
                        "installed"
                    };
                    out.push(format!("{} ({tag})", sanitize_agent_text(a.display_name())));
                }
                out.push("None (start idle)".into());
                for a in &agents[installed_count..] {
                    out.push(format!("{} (available)", sanitize_agent_text(a.display_name())));
                }
                out
            }
            Step::Remote => vec!["Later".into(), "Add one now with backmux connect".into()],
            Step::Start => vec!["The shell (panes)".into(), "The interface".into()],
            Step::ChatName | Step::Address | Step::Summary => Vec::new(),
        }
    }

    /// True on a step that takes typed text.
    pub fn is_text_step(&self) -> bool {
        matches!(self.step, Step::ChatName | Step::Address)
    }

    pub fn handle_key(&mut self, key: WizardKey) -> Outcome {
        match key {
            WizardKey::Esc => return self.go_back(),
            WizardKey::Enter => return self.choose(),
            WizardKey::Up | WizardKey::Down => {
                let n = self.choice_labels().len();
                if n > 0 {
                    self.selected = if key == WizardKey::Up {
                        (self.selected + n - 1) % n
                    } else {
                        (self.selected + 1) % n
                    };
                }
            }
            WizardKey::Backspace if self.is_text_step() => {
                self.text.pop();
                self.error = None;
            }
            WizardKey::Char(c) if self.is_text_step() && !c.is_control() => {
                if self.text.chars().count() < 256 {
                    self.text.push(c);
                }
                self.error = None;
            }
            WizardKey::Backspace | WizardKey::Char(_) => {}
        }
        Outcome::Stay
    }

    fn default_agent_initial_selection(&self) -> usize {
        let agents = self.selectable_agents();
        let installed_count = agents.iter().filter(|a| a.installed).count();
        if let Some(id) = self.answers.default_agent.as_deref() {
            let pos = agents
                .iter()
                .position(|a| a.id.eq_ignore_ascii_case(id))
                .or_else(|| agents.iter().position(|a| same_harness_or_id(id, &a.id)));
            if let Some(i) = pos {
                return if i < installed_count { i } else { i + 1 };
            }
        }
        // When any agent is installed, index 0 is the first installed agent;
        // "None (start idle)" is at `installed_count` and is never preselected.
        0
    }

    fn choose(&mut self) -> Outcome {
        let next = match self.step {
            Step::Harnesses => Step::Usage,
            Step::Usage => {
                self.answers.agents = self.selected == 0;
                if !self.answers.agents {
                    self.answers.default_agent = None;
                    self.answers.start = StartWith::Shell;
                    Step::ChatName
                } else if self.selectable_agents().is_empty() {
                    Step::ChatName
                } else {
                    Step::DefaultAgent
                }
            }
            Step::DefaultAgent => {
                let agents = self.selectable_agents();
                let installed_count = agents.iter().filter(|a| a.installed).count();
                self.answers.default_agent = if self.selected < installed_count {
                    agents.get(self.selected).map(|a| a.id.clone())
                } else if self.selected == installed_count {
                    None
                } else {
                    agents.get(self.selected - 1).map(|a| a.id.clone())
                };
                Step::ChatName
            }
            Step::ChatName => {
                let name = self.text.trim().to_string();
                if let Some(e) = chat_name_error(&name) {
                    self.error = Some(e);
                    return Outcome::Stay;
                }
                self.answers.chat_name = name;
                Step::Remote
            }
            Step::Remote if self.selected == 0 => {
                self.answers.connect = None;
                Step::Start
            }
            Step::Remote => Step::Address,
            Step::Address => {
                let addr = self.text.trim().to_string();
                if addr.is_empty() || addr.starts_with('-') || addr.contains(char::is_whitespace) {
                    self.error = Some(
                        "Type an address, such as pi.local or alice@192.168.1.20.".to_string(),
                    );
                    return Outcome::Stay;
                }
                self.answers.connect = Some(addr);
                Step::Start
            }
            Step::Start => {
                self.answers.start = if self.selected == 0 {
                    StartWith::Shell
                } else {
                    StartWith::Interface
                };
                Step::Summary
            }
            Step::Summary => return Outcome::Save,
        };
        self.back.push(self.step);
        self.enter(next);
        Outcome::Stay
    }

    fn go_back(&mut self) -> Outcome {
        match self.back.pop() {
            Some(prev) => {
                self.enter(prev);
                Outcome::Stay
            }
            None => Outcome::Leave,
        }
    }

    /// Shows `step` with the current answer selected or filled in.
    fn enter(&mut self, step: Step) {
        self.step = step;
        self.error = None;
        self.selected = match step {
            Step::Usage => usize::from(!self.answers.agents),
            Step::DefaultAgent => self.default_agent_initial_selection(),
            Step::Remote => usize::from(self.answers.connect.is_some()),
            Step::Start => usize::from(self.answers.start == StartWith::Interface),
            _ => 0,
        };
        self.text = match step {
            Step::ChatName => self.answers.chat_name.clone(),
            Step::Address => self.answers.connect.clone().unwrap_or_default(),
            _ => String::new(),
        };
    }
}
