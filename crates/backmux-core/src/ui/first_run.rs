//! First-run setup state machine and key handling (`first_run_view.rs` draws
//! it; `first_run_flow.rs` runs discovery, sign-in, and saving).
//!
//! Screens:
//! - `Probing`: bounded parallel ACP sign-in discovery in progress.
//! - `Reprobing`: non-blocking post-sign-in ACP verification in progress.
//! - `QuickStart`: at least one harness is installed and usable (signed in,
//!   needs adapter download, timed out, or failed with no signed-out option):
//!   single-question screen with other detected harnesses below and
//!   `"No agents (terminal multiplexer only)"`.
//! - `SignIn`: installed harnesses exist with at least one explicitly signed
//!   out and none signed in or awaiting adapter download: offers sign-in for
//!   each signed-out harness while keeping timed-out/failed harnesses visible.
//! - `NoneInstalled`: no harnesses installed: the five built-in harnesses plus
//!   `"No agents (terminal multiplexer only)"`.
//! - `AskStartWith`: final step asking whether bare `backmux` should keep
//!   opening the shell (`start shell`, default) or open the interface
//!   (`start interface`).

use crossterm::event::KeyCode;
use ratatui::text::Line;

use super::access_picker::{load_role, RoleEntry};
use super::first_run_view::render_first_run_lines;
use crate::acp::harnesses::{all_harnesses, same_harness_or_id};
use crate::acp::probe::{
    sandbox_unavailable_hint, DiscoveredHarness, DiscoveryReport, SignInState,
};
use crate::acp::registry::{AgentAvailability, AgentEntry, InstallMethod};

pub const OTHER_AGENTS_LABEL: &str = "Other agents (browse & install from registry)";
pub const NO_AGENTS_LABEL: &str = "No agents (terminal multiplexer only)";
pub const SKIP_SIGN_IN_LABEL: &str = "Skip setup (saves wizard skipped)";
pub const PROBING_TEXT: &str = "Checking installed agents… (Esc skips setup)";

/// One built-in harness entry shown when nothing is installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopularChoice {
    pub id: String,
    pub display_name: String,
    pub install_tag: Option<String>,
    unavailable: Option<String>,
}

/// Selected agent action carried into the final `AskStartWith` step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirstRunChoice {
    StartHarness(Box<DiscoveredHarness>),
    InstallPopular { id: String, display_name: String },
}

impl FirstRunChoice {
    pub fn display_name(&self) -> &str {
        match self {
            FirstRunChoice::StartHarness(h) => &h.display_name,
            FirstRunChoice::InstallPopular { display_name, .. } => display_name,
        }
    }
}

/// Active screen of the first-run flow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirstRunScreen {
    Probing,
    Reprobing { display_name: String },
    QuickStart { harnesses: Vec<DiscoveredHarness> },
    SignIn {
        harnesses: Vec<DiscoveredHarness>,
        unresponsive: Vec<DiscoveredHarness>,
    },
    NoneInstalled { popular: Vec<PopularChoice> },
    AskAccess {
        choice: FirstRunChoice,
        roles: Box<[Result<RoleEntry, String>; 2]>,
        previous: Box<FirstRunScreen>,
        previous_selection: usize,
    },
    AskStartWith {
        choice: FirstRunChoice,
        default_policy: String,
        previous: Box<FirstRunScreen>,
        previous_selection: usize,
    },
}

/// Action returned by `FirstRun::handle_key`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirstRunAction {
    Stay,
    Skip,
    CancelReprobe,
    OpenWizard,
    BrowseRegistry,
    NoAgents,
    ConfirmStart {
        choice: FirstRunChoice,
        default_policy: String,
        start_with_interface: bool,
    },
    SignInHarness(Box<DiscoveredHarness>),
}

/// State of the first-run discovery and quick-start flow.
#[derive(Debug, Clone)]
pub struct FirstRun {
    screen: FirstRunScreen,
    selected: usize,
    slash_buf: String,
    error: Option<String>,
    prefix_label: String,
    registry_entries: Vec<AgentEntry>,
    allow_local_archive: bool,
    sandbox_error: Option<String>,
}

impl FirstRun {
    /// Starts in the probing state before discovery results arrive.
    pub fn probing() -> Self {
        Self {
            screen: FirstRunScreen::Probing,
            selected: 0,
            slash_buf: String::new(),
            error: None,
            prefix_label: "Ctrl-Space".to_string(),
            registry_entries: Vec::new(),
            allow_local_archive: false,
            sandbox_error: None,
        }
    }

    /// Starts in the non-blocking post-sign-in re-probe state.
    pub fn reprobing(display_name: String) -> Self {
        Self {
            screen: FirstRunScreen::Reprobing { display_name },
            selected: 0,
            slash_buf: String::new(),
            error: None,
            prefix_label: "Ctrl-Space".to_string(),
            registry_entries: Vec::new(),
            allow_local_archive: false,
            sandbox_error: None,
        }
    }

    /// Opens the `AskAccess` step after post-sign-in verification
    /// succeeds, preserving `previous` so Esc can return to the earlier screen.
    pub fn ask_start_with(harness: DiscoveredHarness, mut previous: FirstRun) -> Self {
        previous.enter_ask_access(FirstRunChoice::StartHarness(Box::new(harness)));
        previous
    }

    /// Sets the configured pane prefix key label (e.g. `"Ctrl-Space"` or `"Ctrl-A"`).
    pub fn with_prefix_label(mut self, label: String) -> Self {
        if !label.is_empty() {
            self.prefix_label = label;
        }
        self
    }

    pub fn prefix_label(&self) -> &str {
        &self.prefix_label
    }

    /// Creates a fallback screen when background discovery cannot start.
    pub fn probe_failed(reason: String) -> Self {
        let mut fr = Self::from_report(DiscoveryReport {
            harnesses: Vec::new(),
            registry_entries: Vec::new(),
            allow_local_archive: false,
            sandbox_error: None,
        });
        fr.error = Some(reason);
        fr
    }

    /// Transitions from discovery results to the appropriate first-run screen.
    pub fn from_report(report: DiscoveryReport) -> Self {
        let popular = build_popular_choices(&report.registry_entries);
        let has_ready = report
            .harnesses
            .iter()
            .any(|h| matches!(h.sign_in, SignInState::SignedIn | SignInState::SessionReady | SignInState::NotRequired));
        let can_start_unverified = report
            .harnesses
            .iter()
            .any(|h| matches!(h.sign_in, SignInState::NeedsAdapter | SignInState::NotChecked));
        let signed_out: Vec<DiscoveredHarness> = report
            .harnesses
            .iter()
            .filter(|h| matches!(h.sign_in, SignInState::SignedOut { .. }))
            .cloned()
            .collect();
        let unresponsive: Vec<DiscoveredHarness> = report
            .harnesses
            .iter()
            .filter(|h| {
                matches!(
                    h.sign_in,
                    SignInState::TimedOut
                        | SignInState::Unknown(_)
                        | SignInState::SandboxUnavailable { .. }
                        | SignInState::SandboxFailed(_)
                )
            })
            .cloned()
            .collect();

        // Offer sign-in when a harness requested it and no other harness
        // confirmed access, opened a session or needs an adapter.
        // Timed-out or failed probes stay visible below (never labeled "signed out").
        let screen = if report.harnesses.is_empty() {
            FirstRunScreen::NoneInstalled { popular }
        } else if !has_ready && !can_start_unverified && !signed_out.is_empty() {
            FirstRunScreen::SignIn {
                harnesses: signed_out,
                unresponsive,
            }
        } else {
            FirstRunScreen::QuickStart {
                harnesses: report.harnesses,
            }
        };
        Self {
            screen,
            selected: 0,
            slash_buf: String::new(),
            error: None,
            prefix_label: "Ctrl-Space".to_string(),
            registry_entries: report.registry_entries,
            allow_local_archive: report.allow_local_archive,
            sandbox_error: report.sandbox_error,
        }
    }

    pub fn screen(&self) -> &FirstRunScreen {
        &self.screen
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn slash_input(&self) -> &str {
        &self.slash_buf
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn set_error(&mut self, msg: String) {
        self.slash_buf.clear();
        self.error = Some(msg);
    }

    pub fn clear_transient_input(&mut self) {
        self.slash_buf.clear();
    }

    pub fn registry_entries(&self) -> &[AgentEntry] {
        &self.registry_entries
    }

    pub fn allow_local_archive(&self) -> bool {
        self.allow_local_archive
    }

    pub fn choice_count(&self) -> usize {
        match &self.screen {
            FirstRunScreen::Probing | FirstRunScreen::Reprobing { .. } => 0,
            FirstRunScreen::QuickStart { harnesses } => harnesses.len() + 2,
            FirstRunScreen::SignIn { harnesses, .. } => harnesses.len() + 3,
            FirstRunScreen::NoneInstalled { popular } => popular.len() + 2,
            FirstRunScreen::AskAccess { .. } | FirstRunScreen::AskStartWith { .. } => 2,
        }
    }

    pub fn handle_key(&mut self, code: KeyCode) -> FirstRunAction {
        if matches!(self.screen, FirstRunScreen::Reprobing { .. }) {
            return match code {
                KeyCode::Esc => FirstRunAction::CancelReprobe,
                _ => FirstRunAction::Stay,
            };
        }
        if !self.slash_buf.is_empty() {
            return self.handle_slash_key(code);
        }
        match code {
            KeyCode::Esc => {
                if let FirstRunScreen::AskAccess { previous, previous_selection, .. }
                | FirstRunScreen::AskStartWith { previous, previous_selection, .. } = &self.screen
                {
                    self.selected = *previous_selection;
                    self.screen = (**previous).clone();
                    self.error = None;
                    return FirstRunAction::Stay;
                }
                FirstRunAction::Skip
            }
            KeyCode::Char('/') => {
                self.slash_buf.push('/');
                self.error = None;
                FirstRunAction::Stay
            }
            KeyCode::Up => {
                let n = self.choice_count();
                if n > 0 {
                    self.selected = (self.selected + n - 1) % n;
                    self.error = None;
                }
                FirstRunAction::Stay
            }
            KeyCode::Down => {
                let n = self.choice_count();
                if n > 0 {
                    self.selected = (self.selected + 1) % n;
                    self.error = None;
                }
                FirstRunAction::Stay
            }
            KeyCode::Enter => self.confirm(),
            _ => FirstRunAction::Stay,
        }
    }

    /// Renders compact lines fitting within `width` columns.
    pub fn render_lines(&self, width: u16) -> Vec<Line<'static>> {
        render_first_run_lines(self, width).lines
    }

    fn handle_slash_key(&mut self, code: KeyCode) -> FirstRunAction {
        match code {
            KeyCode::Esc => {
                self.slash_buf.clear();
                self.error = None;
                FirstRunAction::Stay
            }
            KeyCode::Backspace => {
                self.slash_buf.pop();
                self.error = None;
                FirstRunAction::Stay
            }
            KeyCode::Char(c) if !c.is_control() => {
                if self.slash_buf.chars().count() < 64 {
                    self.slash_buf.push(c);
                }
                self.error = None;
                FirstRunAction::Stay
            }
            KeyCode::Enter => {
                let typed = self.slash_buf.trim().to_string();
                self.slash_buf.clear();
                if typed == "/wizard" {
                    FirstRunAction::OpenWizard
                } else {
                    self.error = Some(
                        "Type /wizard for all settings, or press Esc to skip first-run setup."
                            .to_string(),
                    );
                    FirstRunAction::Stay
                }
            }
            _ => FirstRunAction::Stay,
        }
    }

    fn enter_ask_access(&mut self, choice: FirstRunChoice) -> FirstRunAction {
        let home = crate::acp::registry::resolve_home_dir();
        let roles = ["default", "system"].map(|name| {
            home.as_ref().map_err(Clone::clone).and_then(|dir| load_role(dir, name))
        });
        self.screen = FirstRunScreen::AskAccess {
            choice,
            roles: Box::new(roles),
            previous: Box::new(self.screen.clone()),
            previous_selection: self.selected,
        };
        self.slash_buf.clear();
        self.selected = 0;
        self.error = None;
        FirstRunAction::Stay
    }

    fn confirm(&mut self) -> FirstRunAction {
        match self.screen.clone() {
            FirstRunScreen::Probing | FirstRunScreen::Reprobing { .. } => FirstRunAction::Stay,
            FirstRunScreen::QuickStart { harnesses } => {
                if let Some(h) = harnesses.get(self.selected).cloned() {
                    match &h.sign_in {
                        SignInState::SignedOut { .. } => FirstRunAction::SignInHarness(Box::new(h)),
                        SignInState::SandboxUnavailable { reason, setup_cmd } => {
                            self.error = Some(sandbox_unavailable_hint(reason, setup_cmd));
                            FirstRunAction::Stay
                        }
                        SignInState::SandboxFailed(reason) => {
                            self.error = Some(format!("sandbox failed: {reason}"));
                            FirstRunAction::Stay
                        }
                        SignInState::Unknown(msg) if msg.contains("store unavailable") => {
                            self.error = Some(msg.clone());
                            FirstRunAction::Stay
                        }
                        _ => self.enter_ask_access(FirstRunChoice::StartHarness(Box::new(h))),
                    }
                } else if self.selected == harnesses.len() {
                    FirstRunAction::BrowseRegistry
                } else {
                    FirstRunAction::NoAgents
                }
            }
            FirstRunScreen::SignIn { harnesses, .. } => {
                if let Some(h) = harnesses.get(self.selected).cloned() {
                    FirstRunAction::SignInHarness(Box::new(h))
                } else if self.selected == harnesses.len() {
                    FirstRunAction::BrowseRegistry
                } else if self.selected == harnesses.len() + 1 {
                    FirstRunAction::Skip
                } else {
                    FirstRunAction::NoAgents
                }
            }
            FirstRunScreen::NoneInstalled { popular } => {
                if let Some(p) = popular.get(self.selected) {
                    if let Some(why) = &p.unavailable {
                        self.error = Some(format!("{} is unavailable ({why}). Select another agent or browse the registry.", p.display_name));
                        return FirstRunAction::Stay;
                    }
                    if let Some(err) = self.sandbox_error.clone() {
                        self.error = Some(err);
                        return FirstRunAction::Stay;
                    }
                    self.enter_ask_access(FirstRunChoice::InstallPopular {
                        id: p.id.clone(),
                        display_name: p.display_name.clone(),
                    })
                } else if self.selected == popular.len() {
                    FirstRunAction::BrowseRegistry
                } else {
                    FirstRunAction::NoAgents
                }
            }
            FirstRunScreen::AskAccess { choice, roles, .. } => {
                let role = match &roles[self.selected] {
                    Ok(role) => role,
                    Err(e) => {
                        self.set_error(e.clone());
                        return FirstRunAction::Stay;
                    }
                };
                self.screen = FirstRunScreen::AskStartWith {
                    choice,
                    default_policy: role.name.clone(),
                    previous: Box::new(self.screen.clone()),
                    previous_selection: self.selected,
                };
                self.selected = 0;
                self.error = None;
                FirstRunAction::Stay
            }
            FirstRunScreen::AskStartWith { choice, default_policy, .. } => FirstRunAction::ConfirmStart {
                choice,
                default_policy,
                start_with_interface: self.selected == 1,
            },
        }
    }
}

fn build_popular_choices(entries: &[AgentEntry]) -> Vec<PopularChoice> {
    all_harnesses()
        .iter()
        .map(|spec| {
            let entry = entries
                .iter()
                .find(|e| e.agent.id.eq_ignore_ascii_case(spec.registry_id))
                .or_else(|| entries.iter().find(|e| same_harness_or_id(&e.agent.id, spec.name)));
            let (id, install_tag) = match entry {
                Some(e) => {
                    let tag = match &e.availability {
                        AgentAvailability::Available(m) => Some(match m {
                            InstallMethod::Binary(_) => "install · binary".to_string(),
                            InstallMethod::Npx(_) => "install · npx".to_string(),
                            InstallMethod::Uvx(_) => "install · uvx".to_string(),
                        }),
                        AgentAvailability::Installed { .. } => Some("installed".to_string()),
                        AgentAvailability::InstalledNeedsAdapter { .. } => {
                            Some("installed · downloads its adapter when started".to_string())
                        }
                        AgentAvailability::Unsupported(why) => Some(why.clone()),
                    };
                    (e.agent.id.clone(), tag)
                }
                None => (spec.registry_id.to_string(), Some("check registry".into())),
            };
            PopularChoice {
                id,
                display_name: spec.display_name.to_string(),
                install_tag,
                unavailable: entry.and_then(|e| match &e.availability {
                    AgentAvailability::Unsupported(why) => Some(why.clone()),
                    _ => None,
                }),
            }
        })
        .collect()
}
