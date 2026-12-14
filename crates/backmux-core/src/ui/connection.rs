//! Selection and event handling for the agent connection screen.
mod render;
mod agents;
use super::{agent_picker::PickerAction, wakeup::WakeSender};
use crate::{
    acp::{probe_io::CancelPipe, registry::AgentEntry},
    bmux::{
        evaluation,
        gateway::{harness, Route},
        providers::{self, Endpoint},
        Model,
    },
};
use crossterm::event::KeyCode;
use serde_json::Value;
use std::{
    cell::Cell,
    path::{Path, PathBuf},
    sync::{
        mpsc::{channel, Receiver, TryRecvError},
        Arc,
    },
};

#[derive(Debug, PartialEq, Default, Clone, Copy)]
enum Page {
    #[default]
    Agents,
    Models,
    Review,
    Matrix,
    Usage,
    Providers,
    Setup,
    Budget,
    Help,
}
enum Reply {
    Catalog(Result<(Vec<Model>, Option<String>), String>),
    Test(Value),
    Prepared(Result<(), String>),
}
#[derive(Default)]
pub struct Browser {
    page: Page,
    store: PathBuf,
    cwd: PathBuf,
    providers: Vec<Endpoint>,
    provider: usize,
    keys: Vec<(String, String)>,
    key: usize,
    models: Vec<Model>,
    index: usize,
    history: Vec<Value>,
    offline_matrix: bool,
    usage: Vec<Value>,
    search: [String; 2],
    editing: bool,
    tools: bool,
    cheap: bool,
    route: Option<Route>,
    pending: Option<Receiver<Reply>>,
    cancel: Option<Arc<CancelPipe>>,
    note: String,
    confirm: Option<char>,
    budget: String,
    fields: [String; 3],
    field: usize,
    pub(super) area: Cell<ratatui::layout::Rect>,
    pub(super) list_width: Cell<u16>,
    row: Cell<(usize, usize, usize)>,
}
impl std::fmt::Debug for Browser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Browser").field("page", &self.page).finish()
    }
}
impl Drop for Browser {
    fn drop(&mut self) {
        if let Some(c) = &self.cancel {
            c.cancel()
        }
    }
}
impl Browser {
    pub fn init(&mut self, store: Option<&Path>, cwd: &Path) {
        let Some(store) = store else { return };
        self.store = store.into();
        self.cwd = cwd.into();
        self.providers = Endpoint::list(store);
        self.route = std::fs::read(store.join("inference/selection.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Route>(&b).ok())
            .filter(|r| r.validate().is_ok());
        self.provider = self
            .providers
            .iter()
            .position(|p| Some(&p.id) == self.route.as_ref().map(|r| &r.provider))
            .unwrap_or(0);
        self.keys = providers::credentials(store).unwrap_or_default();
        self.choose_key();
        self.budget = "0.10".into();
        self.reload();
    }
    fn reload(&mut self) {
        self.history = providers::records(&self.store, "compatibility.jsonl");
        self.usage = providers::records(&self.store, "usage.jsonl");
    }
    fn choose_key(&mut self) {
        let p = &self.providers[self.provider];
        let wanted = self
            .route
            .as_ref()
            .filter(|r| r.provider == p.id)
            .and_then(|r| r.credential.as_ref())
            .or(p.credential.as_ref());
        self.key = self
            .keys
            .iter()
            .position(|k| Some(&k.0) == wanted)
            .unwrap_or(self.keys.len());
    }
    pub fn height(&self) -> u16 {
        match self.page {
            Page::Review => 15,
            Page::Budget => 4,
            Page::Setup => 7,
            Page::Help => 12,
            Page::Providers => (self.providers.len() + 3).min(23) as u16,
            _ => 23,
        }
    }
    pub fn agents(&self) -> bool {
        self.page == Page::Agents
    }
    pub fn agent_query(&self) -> &str {
        &self.search[0]
    }
    fn query(&self) -> &str {
        &self.search[usize::from(self.page == Page::Models)]
    }
    pub fn captures(&self, c: char) -> bool {
        self.editing || !self.agents() || "/cvuh?pm".contains(c)
    }
    fn rows(&self) -> Vec<&Model> {
        let q = self.search[1].trim().to_lowercase();
        let mut rows: Vec<_> = self
            .models
            .iter()
            .filter(|m| {
                (!self.tools || m.tools == Some(true))
                    && (m.id.to_lowercase().contains(&q) || m.name.to_lowercase().contains(&q))
            })
            .collect();
        if self.cheap {
            rows.sort_by(|a, b| {
                a.input_usd_per_million
                    .unwrap_or(f64::MAX)
                    .total_cmp(&b.input_usd_per_million.unwrap_or(f64::MAX))
            })
        }
        rows
    }
    fn spawn(&mut self, wake: Option<WakeSender>, job: impl FnOnce() -> Reply + Send + 'static) {
        let (tx, rx) = channel();
        self.pending = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(job());
            if let Some(w) = wake {
                w.wake()
            }
        });
    }
    fn catalog(&mut self, force: bool, wake: Option<WakeSender>) {
        self.page = Page::Models;
        self.index = 0;
        let ep = self.providers[self.provider].clone();
        if !force && self.models.first().is_some_and(|m| m.provider_id == ep.id) {
            return;
        }
        if self.models.first().is_some_and(|m| m.provider_id != ep.id) {
            self.models.clear();
            self.search[1].clear()
        }
        let store = self.store.clone();
        self.note = "Loading text models…".into();
        self.spawn(wake, move || Reply::Catalog(ep.catalog(&store, force)))
    }
    pub fn pump(&mut self) -> bool {
        let Some(rx) = &self.pending else {
            return false;
        };
        match rx.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Err(_) => self.note = "Request interrupted.".into(),
            Ok(Reply::Catalog(Ok((models, note)))) => {
                self.models = models;
                self.index = 0;
                self.note = note.unwrap_or_default()
            }
            Ok(Reply::Catalog(Err(e))) => self.note = e,
            Ok(Reply::Prepared(status)) => {
                self.note = status
                    .map(|_| "Adapter ready.".into())
                    .unwrap_or_else(|e| e)
            }
            Ok(Reply::Test(r)) => {
                self.reload();
                self.note = if r["storage_error"].is_null() {
                    String::new()
                } else {
                    "Could not save the test result.".into()
                };
            }
        }
        self.pending = None;
        self.cancel = None;
        true
    }
    fn save(&mut self) {
        if let Err(e) = providers::write(&self.store.join("inference/selection.json"), &self.route)
        {
            self.note = e
        }
    }
    fn change_key(&mut self) {
        self.key = (self.key + 1) % (self.keys.len() + 1);
        if let Some(route) = self.route.as_mut() {
            route.credential = self.keys.get(self.key).map(|k| k.0.clone());
            self.save()
        }
    }
    fn review(&mut self, wake: Option<WakeSender>) {
        if let Some(r) = &self.route {
            self.provider = self
                .providers
                .iter()
                .position(|p| p.id == r.provider)
                .unwrap_or(0);
            self.choose_key();
            self.page = Page::Review;
        } else {
            self.catalog(false, wake)
        }
    }
    fn launch(
        &mut self,
        action: char,
        entry: &AgentEntry,
        wake: Option<WakeSender>,
    ) -> PickerAction {
        let Some(mut route) = self.route.clone() else {
            return PickerAction::Stay;
        };
        route.offline = matches!(action, 't' | 'o');
        if !entry.is_runnable() {
            self.note = "Install this adapter from Agents first.".into();
            return PickerAction::Stay;
        }
        if !route.offline
            && self.keys.get(self.key).is_none()
            && self.providers[self.provider].credential.is_some()
        {
            self.note = "Choose a stored key with k.".into();
            return PickerAction::Stay;
        }
        if matches!(action, 'o' | 'c') {
            if !harness::supported(&entry.agent.id) {
                self.note = "No supported endpoint. Use Enter on Agents for native sign-in.".into();
                return PickerAction::Stay;
            }
            route.budget = None;
            return PickerAction::Routed(entry.agent.id.clone(), route);
        }
        if !route.offline {
            route.budget = self.budget.parse().ok();
            if route.budget.is_none() || route.validate().is_err() {
                self.note = "Set a positive USD test budget with b.".into();
                return PickerAction::Stay;
            }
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
    pub fn key(
        &mut self,
        k: KeyCode,
        entry: Option<&AgentEntry>,
        wake: Option<WakeSender>,
    ) -> Option<PickerAction> {
        use KeyCode::*;

        if self.pending.is_some() {
            if k == Esc {
                if let Some(cancel) = &self.cancel {
                    cancel.cancel();
                    self.note = "Cancelling…".into()
                } else {
                    self.pending = None;
                    self.page = Page::Agents;
                    self.note.clear()
                }
            }
            return Some(PickerAction::Stay);
        }
        if let Some(action) = self.confirm.take() {
            if k == Char('y') {
                return Some(self.launch(action, entry?, wake));
            }
            return Some(PickerAction::Stay);
        }
        if matches!(self.page, Page::Setup | Page::Budget) {
            self.edit(k);
            return Some(PickerAction::Stay);
        }
        if self.editing {
            let search = &mut self.search[usize::from(self.page == Page::Models)];
            match k {
                Char(c) if !c.is_control() && search.len() < 100 => search.push(c),
                Backspace => {
                    search.pop();
                }
                Esc => {
                    search.clear();
                    self.editing = false
                }
                Enter | Up | Down | Tab => self.editing = false,
                _ => {}
            }
            self.index = 0;
            if !matches!(k, Up | Down | Tab) {
                return Some(PickerAction::Stay);
            }
        }
        self.note.clear();
        if k == Esc {
            if matches!(self.page, Page::Agents | Page::Models) && !self.query().is_empty() {
                self.search[usize::from(self.page == Page::Models)].clear();
                self.index = 0
            } else if self.agents() {
                return None;
            } else {
                self.page = Page::Agents
            }
            return Some(PickerAction::Stay);
        }
        if k == Char('/') && matches!(self.page, Page::Models | Page::Agents) {
            self.editing = true;
            return Some(PickerAction::Stay);
        }
        if self.providers.is_empty() {
            return None;
        }
        if matches!(k, Tab | BackTab | Right | Left)
            && matches!(self.page, Page::Agents | Page::Models)
        {
            let n = self.providers.len() + 1;
            let t = if self.agents() { 0 } else { self.provider + 1 };
            let next = (t + if matches!(k, Tab | Right) { 1 } else { n - 1 }) % n;
            if next == 0 {
                self.page = Page::Agents
            } else {
                self.provider = next - 1;
                self.choose_key();
                self.catalog(false, wake)
            }
            return Some(PickerAction::Stay);
        }
        match (self.page, k) {
            (_, Char('?')) => self.page = Page::Help,
            (_, Char('p')) => {
                self.page = Page::Providers;
                self.index = self.provider
            }
            (Page::Matrix, Char('t')) => self.offline_matrix = !self.offline_matrix,
            (_, Char('v')) => {
                self.page = Page::Matrix;
                self.reload()
            }
            (_, Char('h')) => return Some(PickerAction::Resume),
            (_, Char('u')) => {
                self.page = Page::Usage;
                self.reload()
            }
            (_, Char('m')) => self.catalog(false, wake),
            (Page::Agents | Page::Matrix, Char('c')) | (Page::Matrix, Enter) => {
                if entry.is_some() {
                    self.review(wake)
                }
            }
            (Page::Agents, _) => return None,
            (Page::Matrix, Up | Down | Home | End | PageDown | PageUp) => return None,
            (Page::Models | Page::Providers, Up | Down | Home | End | PageDown | PageUp) => {
                let last = if self.page == Page::Models {
                    self.rows().len()
                } else {
                    self.providers.len()
                }
                .saturating_sub(1);
                self.index = match k {
                    Up => self.index.saturating_sub(1),
                    Down => (self.index + 1).min(last),
                    Home => 0,
                    End => last,
                    PageDown => (self.index + 8).min(last),
                    _ => self.index.saturating_sub(8),
                }
            }
            (Page::Providers, Char('a')) => {
                self.page = Page::Setup;
                self.fields = Default::default();
                self.field = 0
            }
            (Page::Providers, Enter) => {
                self.provider = self.index;
                self.choose_key();
                self.catalog(false, wake)
            }
            (Page::Models, Char('t')) => {
                self.tools = !self.tools;
                self.index = 0
            }
            (Page::Models, Char('s')) => {
                self.cheap = !self.cheap;
                self.index = 0
            }
            (Page::Models, Char('r')) => self.catalog(true, wake),
            (Page::Models, Enter) => {
                if let Some(m) = self.rows().get(self.index) {
                    self.route = Some(Route {
                        provider: m.provider_id.clone(),
                        model: m.id.clone(),
                        credential: self.keys.get(self.key).map(|k| k.0.clone()),
                        ..Default::default()
                    });
                    self.save();
                    self.page = if entry.is_some() {
                        Page::Review
                    } else {
                        self.search[0].clear();
                        self.note = "Choose an agent and press c to review this model.".into();
                        Page::Agents
                    };
                }
            }
            (Page::Review, Char('i')) => {
                let entry = entry?.clone();
                self.note = "Preparing approved dependencies…".into();
                self.spawn(wake, move || {
                    Reply::Prepared(crate::bmux::package::prepare(&entry))
                });
            }
            (Page::Review, Char('k')) => self.change_key(),
            (Page::Review, Char('b')) => self.page = Page::Budget,
            (Page::Review, Char('t' | 'o')) => {
                if let (Some(e), Char(c)) = (entry, k) {
                    return Some(self.launch(c, e, wake));
                }
            }
            (Page::Review, Char('l')) => self.confirm = Some('l'),
            (Page::Review, Enter | Char('c')) => self.confirm = Some('c'),
            (Page::Review, Char('a')) => self.page = Page::Agents,
            _ => {}
        }
        Some(PickerAction::Stay)
    }
    fn edit(&mut self, k: KeyCode) {
        use KeyCode::*;
        let budget = self.page == Page::Budget;
        let s = if budget {
            &mut self.budget
        } else {
            &mut self.fields[self.field]
        };
        match k {
            Char(c) if !c.is_control() && s.len() < 256 => s.push(c),
            Backspace => {
                s.pop();
            }
            Delete => s.clear(),
            Enter | Esc if budget => self.page = Page::Review,
            Esc => self.page = Page::Providers,
            Enter if self.field == 2 => {
                let [id, base, key] = self.fields.clone();
                let ep = Endpoint {
                    id: id.clone(),
                    name: id,
                    base,
                    credential: (!key.is_empty()).then_some(key),
                    responses: false,
                    messages: false,
                };
                match ep.configure(&self.store) {
                    Ok(()) => {
                        self.providers = Endpoint::list(&self.store);
                        self.index = self
                            .providers
                            .iter()
                            .position(|p| p.id == ep.id)
                            .unwrap_or(0);
                        self.page = Page::Providers;
                        self.note.clear()
                    }
                    Err(e) => self.note = e,
                }
            }
            Tab | Enter | Down => self.field = (self.field + 1) % 3,
            Up => self.field = (self.field + 2) % 3,
            _ => {}
        }
    }
}
