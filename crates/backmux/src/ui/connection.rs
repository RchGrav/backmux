//! Selection and event handling for the agent connection screen.
mod accounts;
mod proxies;
mod links;
mod signin;
mod credentials;
pub(crate) use signin::TerminalLogin;
mod usage;
mod launch;
mod review;
mod render;
mod agents;
use super::{agent_picker::PickerAction, wakeup::WakeSender};
use crate::{
    acp::{probe_io::CancelPipe, registry::AgentEntry},
    bmux::{
        evaluation, journal,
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
    Terminal,
    Key,
    Inventory,
    Setup,
    Budget,
    Help,
}
enum Reply {
    Link(String),
    Checked(Vec<credentials::Check>),
    Providers(Vec<Endpoint>,String,Option<String>),
    Account(crate::acp::probe::AccountReport),
    Catalog(Result<(Vec<Model>, Option<String>), String>),
    Test(Value),
    Prepared(Result<(), String>),
}
#[derive(Default)]
pub struct Browser {
    info:crate::bmux::provider_info::Directory,
    link_row:std::cell::RefCell<Option<(usize,String)>>,
    info_rx:Option<Receiver<crate::bmux::provider_info::Directory>>,
    pub(super) rejected: bool,
    terminal: Option<TerminalLogin>,
    key_form: Option<credentials::KeyForm>,
    checks: Vec<credentials::Check>,
    client: String,
    previous_index: usize,
    provider_filter: String,
    filtering: bool,
    proxy_only: bool,
    catalog_summary: String,
    account: Option<crate::acp::probe::AccountReport>,
    page: Page,
    store: PathBuf,
    cwd: PathBuf,
    providers: Vec<Endpoint>,
    provider: usize,
    keys: Vec<(String, String)>,
    invalid_keys: std::collections::HashSet<String>,
    models: Vec<Model>,
    index: usize,
    history: Vec<Value>,
    offline_matrix: bool,
    usage: Option<usage::Usage>,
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
    budget_draft: String,
    fields: [String; 3],
    field: usize,
    pub(super) area: Cell<ratatui::layout::Rect>,
    pub(super) list_width: Cell<u16>,
    row: Cell<(usize, usize, usize)>,
    review_hits: std::cell::RefCell<Vec<review::Hit>>,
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
        self.refresh_keys();
        self.budget = "0.10".into();
        self.reload();
    }
    fn reload(&mut self) {
        self.history = journal::latest_tests(&self.store, self.route.as_ref())
            .unwrap_or_else(|e| { self.note = e; Vec::new() });
    }
    pub fn height(&self) -> u16 {
        match self.page {
            Page::Review => 16,
            Page::Budget => 4,
            Page::Setup => 7,
            Page::Help => 12,
            Page::Providers => (self.providers.len() + self.choices().len() + 8).min(23) as u16,
            Page::Key | Page::Terminal => 14,
            Page::Inventory => 18,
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
        self.editing || !self.agents() || "/cvuh?pPmg".contains(c)
    }
    fn rows(&self) -> Vec<&Model> {
        Model::matching(&self.models, &self.search[1], self.tools, self.cheap)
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
        self.search[1].clear();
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
        let updated=self.pump_info();
        let Some(rx) = &self.pending else {
            return updated;
        };
        match rx.try_recv() {
            Err(TryRecvError::Empty) => return updated,
            Ok(Reply::Link(message))=>self.note=message,
            Err(_) => self.note = "Request interrupted.".into(),
            Ok(Reply::Providers(list,summary,note))=>{
                self.info=crate::bmux::provider_info::Directory::read(&self.store);
                self.info.merge(crate::bmux::models_dev::Catalog::read(&self.store).info);
                self.catalog_summary=summary;
                self.update_providers(list);
                self.note=note.unwrap_or_default();
            }
            Ok(Reply::Checked(result)) => self.checked_reply(result),
            Ok(Reply::Account(report)) => {
                self.note.clear();
                if report.discovered && report.bindings.is_empty() {
                    self.note = "ACP reported no usable provider configuration.".into();
                }
                self.account = Some(report);
            }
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
    pub fn key(
        &mut self,
        k: KeyCode,
        entry: Option<&AgentEntry>,
        wake: Option<WakeSender>,
    ) -> Option<PickerAction> {
        use KeyCode::*;

        if matches!(self.page,Page::Key|Page::Providers|Page::Models) && self.pending.is_none(){
            if let F(i @ 2..=4)=k {
                self.open_link(['w','b','d'][(i-2) as usize],wake);
                return Some(PickerAction::Stay)
            }
        }
        if matches!(self.page, Page::Key | Page::Terminal) {
            return Some(self.signin_key(k, entry?, wake));
        }
        if self.page == Page::Providers && self.filter_providers(k) {
            return Some(PickerAction::Stay);
        }
        if self.page == Page::Inventory {
            self.inventory_key(k);
            return Some(PickerAction::Stay);
        }
        if self.page != Page::Providers && self.page != Page::Setup {
            self.account = None;
        }
        if self.page == Page::Providers && self.pending.is_some() {
            if !matches!(k, Esc | Char('P')) {
                return Some(PickerAction::Stay);
            }
            if let Some(cancel) = self.cancel.take() {
                cancel.cancel();
            }
            self.pending = None;
            self.note.clear();
        }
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
        if let Some(action) = self.confirm {
            if k == Esc {
                self.confirm = None;
            } else if k == Char('y') {
                self.confirm = None;
                return Some(self.launch(action, entry?, wake, true));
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
                self.rejected = false;
                self.page = Page::Agents
            }
            return Some(PickerAction::Stay);
        }
        if k == Char('/') && matches!(self.page, Page::Models | Page::Agents) {
            self.editing = true;
            return Some(PickerAction::Stay);
        }
        if self.providers.is_empty() && self.page != Page::Providers && !matches!(k, Char('p' | 'P')) {
            return None;
        }
        if matches!(k, Tab | BackTab | Right | Left)
            && matches!(self.page, Page::Agents | Page::Models)
        {
            if self.agents() {
                if let Some(e)=entry {self.browse_proxies(e,false,wake)}
            } else {self.page=Page::Agents}
            return Some(PickerAction::Stay);
        }
        match (self.page, k) {
            (Page::Providers|Page::Models, Char(c@('w'|'b'|'d'))) =>self.open_link(c,wake),
            (_, Char('?')) => self.page = Page::Help,
            (Page::Agents, Char('c')) if self.route.is_none() && entry.is_some()=>self.browse_proxies(entry?,false,wake),
            (_, Char('g')) if entry.is_some()=>self.browse_proxies(entry?,false,wake),
            (_, Char('p' | 'P')) => {
                self.proxy_only=false;
                self.provider_filter.clear();
                self.client = entry.map(|e|e.agent.id.clone()).unwrap_or_default();
                self.page = Page::Providers;
                self.index = 0;
                self.account = None;
                if k == Char('p') {
                    if let Some(e) = entry {
                        self.check_account(e, wake);
                    }
                }
            }
            (Page::Matrix, Char('t')) => self.offline_matrix = !self.offline_matrix,
            (_, Char('v')) => {
                self.page = Page::Matrix;
                self.reload()
            }
            (_, Char('h')) => return Some(PickerAction::Resume),
            (_, Char('u')) | (Page::Usage, Char('r')) => self.open_usage(),
            (Page::Usage, Up | Down | Home | End | PageUp | PageDown) => self.navigate_usage(k),
            (Page::Agents, Char('m')) if entry.is_some()=>self.browse_proxies(entry?,false,wake),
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
                    self.proxy_indices().len() + self.choices().len()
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
            (Page::Providers, Char('r')) if self.proxy_only=>self.browse_proxies(entry?,true,wake),
            (Page::Providers, Char('r')) => self.check_account(entry?, wake),
            (Page::Providers, Char('T')) => self.check_saved(entry?,wake),
            (Page::Providers, Char('i')) => {
                self.refresh_keys();
                self.previous_index = self.index;
                self.page = Page::Inventory;
                self.index = 0;
            }
            (Page::Providers, Enter | Char('k' | 't')) => {
                let choices = self.choices();
                let offset = choices.len();
                match choices.into_iter().nth(self.index).map(|(_,c)|c) {
                    Some(signin::Choice::Native) if k==Enter => {
                        self.page = Page::Agents;
                        return None;
                    }
                    Some(choice) if k==Enter => return Some(self.select_signin(entry?,choice,wake)),
                    Some(signin::Choice::Key(binding,name,saved)) => {
                        if k==Char('t') && saved && !self.invalid_keys.contains(&name) {
                            self.check_key(entry?, binding,name,wake);
                        } else {
                            self.edit_key(binding,name,saved,true);
                        }
                    }
                    None => {
                        if let Some(&i)=self.proxy_indices().get(self.index-offset) {
                            if k==Char('k') {self.proxy_editor(i)}
                            else if k==Enter {self.provider=i; self.catalog(false,wake)}
                        }
                    }
                    _ => {}
                }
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
                        credential: self.route.as_ref().filter(|r| r.provider == m.provider_id)
                            .and_then(|r| r.credential.clone()),
                        ..Default::default()
                    });
                    self.save();
                    self.reload();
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
            (Page::Review, Char('k')) if self.providers[self.provider].catalog_variable.is_some() ||
                 (self.provider<2 && !self.has_proxy_key(&self.providers[self.provider])) => {
                self.client=entry?.agent.id.clone();
                self.proxy_editor(self.provider)
            }
            (Page::Review, Char('k')) => self.change_key(),
            (Page::Review, Char('b')) => {
                self.budget_draft.clone_from(&self.budget);
                self.page = Page::Budget;
            }
            (Page::Review, Enter | Char('t' | 'o' | 'c' | 'l')) => {
                if let Some(e) = entry {
                    let action = if let Char(c) = k { c } else { 'c' };
                    if matches!(action,'c'|'l') && harness::verified_proxy(&e.agent.id)
                        && (self.provider<2||self.providers[self.provider].catalog_variable.is_some())
                        && !self.has_proxy_key(&self.providers[self.provider])
                        && self.route.as_ref().is_some_and(|r|r.credential.is_none()){
                        self.client=e.agent.id.clone();
                        self.proxy_editor(self.provider);
                        return Some(PickerAction::Stay)
                    }
                    return Some(self.launch(action, e, wake, false));
                }
            }
            (Page::Review, Char('a')) => self.page = Page::Agents,
            _ => {}
        }
        Some(PickerAction::Stay)
    }
    fn edit(&mut self, k: KeyCode) {
        use KeyCode::*;
        let budget = self.page == Page::Budget;
        let s = if budget {
            &mut self.budget_draft
        } else {
            &mut self.fields[self.field]
        };
        match k {
            Char(c) if !c.is_control() && s.len() < 256 => s.push(c),
            Backspace => {
                s.pop();
            }
            Delete => s.clear(),
            Enter if budget => {
                if !self.budget_draft.parse::<f64>().is_ok_and(|v| v.is_finite() && v > 0.) {
                    self.note = "Enter a positive USD amount.".into();
                    return;
                }
                self.note.clear();
                self.budget.clone_from(&self.budget_draft);
                self.page = Page::Review
            }
            Esc if budget => {
                self.note.clear();
                self.page = Page::Review;
            }
            Esc => self.page = Page::Providers,
            Enter if self.field == 2 => {
                let [id, base, key] = self.fields.clone();
                let ep = Endpoint {
                    catalog_variable: None,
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
                        self.models.clear();
                        self.index = self
                            .providers
                            .iter()
                            .position(|p| p.id == ep.id)
                            .unwrap_or(0);
                        self.provider = self.index;
                        self.provider_filter.clear();
                        self.index=self.choices().len()+self.proxy_indices().iter().position(|i|*i==self.provider).unwrap_or(0);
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

#[cfg(test)]
mod tests;
