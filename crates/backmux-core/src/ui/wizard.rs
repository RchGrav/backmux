//! The first-run wizard's questions, answers, and key handling, without
//! drawing (`wizard_view.rs` draws it) or saving (`wizard_flow.rs` saves).

use super::setup::{chat_name_error, Harness};
use crate::acp::harnesses::same_harness_or_id;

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

/// One ACP registry agent selectable as `default-agent` in the wizard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WizardAgent {
    pub id: String,
    pub name: String,
    pub installed: bool,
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

/// Number of question steps shown in the progress mark (`2/5`).
pub const QUESTION_COUNT: usize = 5;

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

/// The answers so far, with harness-like defaults before the person answers.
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
        agents.sort_by_key(|a| !a.installed);
        self.registry_agents = agents;
    }

    /// Starts the answers from saved settings, so a second run shows them.
    pub fn with_saved(mut self, agents: bool, start: StartWith) -> Self {
        self.answers.agents = agents;
        self.answers.start = start;
        self
    }

    /// Preselects a saved `default-agent` value.
    pub fn with_default_agent(mut self, default_agent: Option<String>) -> Self {
        self.answers.default_agent = default_agent;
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

    /// Shows a save failure on the summary.
    pub fn set_error(&mut self, msg: String) {
        self.error = Some(msg);
    }

    /// The progress mark's step number, 1 to `QUESTION_COUNT`; `None` on the
    /// summary.
    pub fn progress(&self) -> Option<usize> {
        match self.step {
            Step::Harnesses => Some(1),
            Step::Usage | Step::DefaultAgent => Some(2),
            Step::ChatName => Some(3),
            Step::Remote | Step::Address => Some(4),
            Step::Start => Some(5),
            Step::Summary => None,
        }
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
                let mut out = vec!["None (start idle)".into()];
                for a in &self.registry_agents {
                    let tag = if a.installed { "installed" } else { "available" };
                    out.push(format!("{} ({tag})", a.display_name()));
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

    fn choose(&mut self) -> Outcome {
        let next = match self.step {
            Step::Harnesses => Step::Usage,
            Step::Usage => {
                self.answers.agents = self.selected == 0;
                if !self.answers.agents {
                    self.answers.default_agent = None;
                    Step::ChatName
                } else if self.registry_agents.is_empty() {
                    Step::ChatName
                } else {
                    Step::DefaultAgent
                }
            }
            Step::DefaultAgent => {
                self.answers.default_agent = self
                    .selected
                    .checked_sub(1)
                    .and_then(|i| self.registry_agents.get(i))
                    .map(|a| a.id.clone());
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
                    self.error =
                        Some("Type an address, such as pi.local or alice@192.168.1.20.".to_string());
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
            Step::DefaultAgent => self
                .answers
                .default_agent
                .as_deref()
                .and_then(|id| {
                    self.registry_agents
                        .iter()
                        .position(|a| a.id.eq_ignore_ascii_case(id))
                        .or_else(|| {
                            self.registry_agents
                                .iter()
                                .position(|a| same_harness_or_id(id, &a.id))
                        })
                })
                .map(|i| i + 1)
                .unwrap_or(0),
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

#[cfg(test)]
mod tests {
    use super::*;
    use WizardKey::*;

    fn wizard() -> Wizard {
        Wizard::new(Vec::new(), "alice".to_string())
    }

    fn press(w: &mut Wizard, keys: &[WizardKey]) -> Outcome {
        keys.iter().fold(Outcome::Stay, |_, k| w.handle_key(*k))
    }

    fn type_text(w: &mut Wizard, s: &str) {
        s.chars().for_each(|c| {
            w.handle_key(Char(c));
        });
    }

    #[test]
    fn defaults_walk_every_step_in_order_to_save() {
        let mut w = wizard();
        let mut seen = vec![w.step()];
        for _ in 0..5 {
            w.handle_key(Enter);
            seen.push(w.step());
        }
        use Step::*;
        assert_eq!(seen, [Harnesses, Usage, ChatName, Remote, Start, Summary]);
        assert_eq!(w.handle_key(Enter), Outcome::Save);
        let a = w.answers();
        assert!(a.agents);
        assert_eq!(a.chat_name, "alice");
        assert_eq!(a.connect, None);
        assert_eq!(a.start, StartWith::Shell);
    }

    #[test]
    fn esc_on_first_step_leaves_and_elsewhere_goes_back() {
        let mut w = wizard();
        assert_eq!(w.handle_key(Esc), Outcome::Leave);
        press(&mut w, &[Enter, Down, Enter]);
        assert_eq!(w.step(), Step::ChatName);
        assert_eq!(press(&mut w, &[Esc]), Outcome::Stay);
        assert_eq!(w.step(), Step::Usage);
        assert_eq!(w.selected(), 1, "back shows the answer given");
        press(&mut w, &[Esc]);
        assert_eq!(w.step(), Step::Harnesses);
        assert_eq!(w.handle_key(Esc), Outcome::Leave);
    }

    #[test]
    fn no_agents_path_with_a_chat_name() {
        let mut w = wizard();
        press(&mut w, &[Enter, Down, Enter]);
        press(&mut w, &[Backspace; 5]);
        type_text(&mut w, "rich-9");
        press(&mut w, &[Enter, Enter, Down, Enter]);
        assert_eq!(w.step(), Step::Summary);
        assert_eq!(w.progress(), None);
        let a = w.answers();
        assert!(!a.agents);
        assert_eq!(a.chat_name, "rich-9");
        assert_eq!(a.start, StartWith::Interface);
        press(&mut w, &[Esc]);
        assert_eq!(w.step(), Step::Start);
        assert_eq!(w.selected(), 1);
    }

    #[test]
    fn invalid_chat_name_stays_with_an_error() {
        let mut w = wizard();
        press(&mut w, &[Enter, Enter, Backspace, Backspace, Backspace, Backspace, Backspace]);
        assert_eq!(w.handle_key(Enter), Outcome::Stay);
        assert_eq!(w.step(), Step::ChatName);
        assert!(w.error().is_some());
        type_text(&mut w, "a b");
        assert!(w.error().is_none(), "typing clears the error");
        w.handle_key(Enter);
        assert_eq!(w.step(), Step::ChatName);
        assert!(w.error().is_some());
    }

    #[test]
    fn remote_now_asks_an_address_and_back_keeps_it() {
        let mut w = wizard();
        press(&mut w, &[Enter, Enter, Enter, Down, Enter]);
        assert_eq!(w.step(), Step::Address);
        assert_eq!(w.progress(), Some(4));
        w.handle_key(Enter);
        assert!(w.error().is_some(), "an empty address is refused");
        type_text(&mut w, "pi@nas");
        press(&mut w, &[Enter]);
        assert_eq!(w.step(), Step::Start);
        assert_eq!(w.answers().connect.as_deref(), Some("pi@nas"));
        press(&mut w, &[Esc]);
        assert_eq!(w.step(), Step::Address);
        assert_eq!(w.text(), "pi@nas");
        press(&mut w, &[Esc]);
        assert_eq!(w.step(), Step::Remote);
        assert_eq!(w.selected(), 1);
        press(&mut w, &[Up, Enter]);
        assert_eq!(w.step(), Step::Start);
        assert_eq!(w.answers().connect, None, "Later drops the address");
    }

    #[test]
    fn choices_wrap_and_text_keys_are_ignored_on_choice_steps() {
        let mut w = wizard();
        press(&mut w, &[Enter, Up]);
        assert_eq!(w.selected(), 1);
        press(&mut w, &[Down]);
        assert_eq!(w.selected(), 0);
        press(&mut w, &[Char('x'), Backspace]);
        assert_eq!(w.text(), "");
        assert_eq!(w.step(), Step::Usage);
    }

    #[test]
    fn saved_settings_preselect_their_choices() {
        let mut w = wizard().with_saved(false, StartWith::Interface);
        press(&mut w, &[Enter]);
        assert_eq!(w.selected(), 1, "no agents preselected");
        press(&mut w, &[Enter, Enter, Enter]);
        assert_eq!(w.step(), Step::Start);
        assert_eq!(w.selected(), 1, "interface preselected");
    }

    #[test]
    fn progress_counts_questions() {
        let mut w = wizard();
        let mut marks = Vec::new();
        while w.step() != Step::Summary {
            marks.push(w.progress().unwrap());
            w.handle_key(Enter);
        }
        assert_eq!(marks, [1, 2, 3, 4, 5]);
        assert_eq!(QUESTION_COUNT, 5);
    }
}
