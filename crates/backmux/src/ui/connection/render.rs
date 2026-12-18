use crate::ui::format_ui::price;
use super::*;
use crate::ui::format_ui::sanitize_agent_text as clean;
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use serde_json::json;

pub(super) fn result(v: &Value) -> String {
    let kind = if v["route"]["offline"] == true {
        "Offline"
    } else {
        "Live"
    };
    let detail = v["stats"]["error"]
        .as_str()
        .or_else(|| v["error"].as_str())
        .unwrap_or_else(|| {
            if v["text"] == true {
                "Reply verified"
            } else {
                "Unexpected reply"
            }
        });
    format!("{kind} · {detail}")
}
pub(super) fn mark(v: &Value) -> &str {
    match v.as_bool() {
        Some(true) => "yes",
        Some(false) => "no",
        None => "—",
    }
}
fn item(name: &str, value: impl Into<String>) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!(" {name:<12}"), Style::default().fg(Color::Gray)),
        Span::raw(clean(&value.into())),
    ])
}
pub(super) fn hint(text: &str) -> Line<'static> {
    let mut spans = vec![Span::raw(" ")];
    for (i, group) in text.split("   ").enumerate() {
        if i > 0 {
            spans.push(Span::raw("   "));
        }
        if let Some((key, action)) = group.split_once(' ') {
            spans.push(Span::styled(
                key.to_owned(),
                Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(
                format!(" {action}"),
                Style::new().fg(Color::Gray),
            ));
        } else {
            spans.push(Span::raw(group.to_owned()));
        }
    }
    Line::from(spans)
}
impl Browser {
    pub(super) fn tabs(&self) -> Line<'static> {
        let active = |yes| {
            if yes {
                Style::new()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD | Modifier::REVERSED)
            } else {
                Style::default()
            }
        };
        let mut tabs = vec![Span::styled(" Agents ", active(self.agents()))];
        tabs.push(Span::styled(if self.agents() {" g Proxy providers ".into()} else {
            format!(" {} · g Proxy providers ",clean(&self.providers[self.provider].name))
        },active(!self.agents())));
        Line::from(tabs)
    }
    pub(super) fn search_line(&self, width: usize) -> Line<'static> {
        let mut query = self.query();
        while !query.is_empty()
            && crate::ui::input_wrap::display_width(query) > width.saturating_sub(12)
        {
            query = &query[query.chars().next().unwrap().len_utf8()..];
        }
        Line::styled(
            format!(" Search   {query}{}", if self.editing { "▏" } else { "" }),
            Color::Cyan,
        )
    }
    pub(super) fn latest(&self, id: &str) -> Option<&Value> {
        self.history.iter().find(|v| {
            v["id"] == id
                && (self.page != Page::Matrix || v["route"]["offline"] == self.offline_matrix)
                && self.route.as_ref().is_none_or(|r| {
                    v["route"]["model"] == r.model && v["route"]["provider"] == r.provider
                })
        })
    }
    pub fn mouse(&self, e: MouseEvent, current: usize) -> Vec<KeyCode> {
        use KeyCode::*;
        let a = self.area.get();
        if e.row < a.y || e.row >= a.bottom() || e.column < a.x || e.column >= a.right() {
            return vec![];
        }
        match e.kind {
            MouseEventKind::ScrollDown => return vec![Down],
            MouseEventKind::ScrollUp => return vec![Up],
            MouseEventKind::Down(MouseButton::Left) => {}
            _ => return vec![],
        }
        let y = (e.row - a.y) as usize;
        let x = e.column - a.x;
        if let Some(key)=self.link_at(y,x.into()){return vec![key]}
        if self.page == Page::Review {
            return self.review_key_at(y, x as usize).into_iter().collect();
        }
        if y == 0 && matches!(self.page, Page::Agents | Page::Models) {
            if x < 8 {
                return if self.agents() { vec![] } else { vec![Esc] };
            }
            return vec![Char('g')];
        }
        let (top, start, end) = self.row.get();
        if y < top || y >= end || x >= self.list_width.get() {
            return vec![];
        }
        let target = start + y - top;
        let source = if matches!(self.page, Page::Agents | Page::Matrix) {
            current
        } else {
            self.index
        };
        if source == target {
            return vec![if self.agents() { Char('c') } else { Enter }];
        }
        vec![if source < target { Down } else { Up }; target.abs_diff(source)]
    }
    pub fn lines(
        &self,
        entries: &[&AgentEntry],
        selected: usize,
        width: u16,
        height: usize,
    ) -> Vec<Line<'static>> {
        let accent = Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD);
        let selected_style = accent.add_modifier(Modifier::REVERSED);
        let typing=self.page==Page::Key||self.filtering;
        let mut head = vec![];
        let mut body = vec![];
        let mut foot = vec![];
        let mut index = 0;
        let entry = entries.get(selected);
        let id = entry.map(|a| a.agent.id.as_str()).unwrap_or_default();
        let title = |s: &str| Line::styled(format!(" {s} "), selected_style);
        let note = if !self.note.is_empty() {
            Some(Line::styled(
                format!(" {}", clean(&self.note)),
                Style::default().fg(Color::Yellow),
            ))
        } else {
            None
        };
        if self.page == Page::Models {
            head.push(self.tabs());
            if self.editing || !self.query().is_empty() {
                head.push(self.search_line(width.into()));
            }
        }
        let description = |text: String| {
            crate::ui::input_wrap::wrap_styled_lines(
                &[Line::styled(format!(" {text}"), Color::White)], width.max(1))
        };
        let mark_row = |s: String, on: bool| {
            Line::styled(
                format!("{}{}", if on { "▸ " } else { "  " }, s),
                if on { accent } else { Style::default() },
            )
        };
        match self.page {
            Page::Agents => unreachable!("agent list has its own layout"),
            Page::Models => {
                if height>=14 {
                    if let Some(ep)=self.providers.get(self.provider) {
                        let info=self.proxy_info(ep);
                        head.extend(description(info.description.clone().unwrap_or_else(||proxies::about(ep))).into_iter().take(2));
                        let links=links::links(&info,typing);
                        if !links.is_empty(){head.push(hint(&links))}
                    }
                }
                index = self.index;
                let rows = self.rows();
                if let Some(m) = rows.get(index) {
                    if height >= 14 && m.name != m.id {
                        foot.push(item("Model", &m.name));
                    }
                    foot.push(Line::styled(
                        format!(
                            " {} in · {} out / 1M tokens",
                            price(m.input_usd_per_million),
                            price(m.output_usd_per_million)
                        ),
                        accent,
                    ));
                    let num = |n: Option<u64>| n.map(|n| n.to_string()).unwrap_or("—".into());
                    foot.push(Line::from(format!(
                        " Context {} · Output {}",
                        num(m.context),
                        num(m.max_output)
                    )));
                    if height > 12 {
                        foot.push(Line::from(format!(
                            " Advertised · Tools {} · Vision {} · Reasoning {} · Stream {}",
                            mark(&json!(m.tools)),
                            mark(&json!(m.vision)),
                            mark(&json!(m.reasoning)),
                            mark(&json!(m.streaming))
                        )))
                    }
                }
                let model_col = usize::from(width).saturating_sub(22).clamp(24, 68);
                for (i, m) in rows.iter().enumerate() {
                    let label = if width >= 54 {
                        let id = crate::ui::menu_render::truncate_width(&m.id, model_col);
                        let pad = " ".repeat(model_col.saturating_sub(crate::ui::input_wrap::display_width(&id)));
                        format!(
                            "{id}{pad}  {:>9}  {}",
                            price(m.input_usd_per_million),
                            if m.tools == Some(true) { "tools" } else { "" }
                        )
                    } else {
                        m.id.clone()
                    };
                    body.push(mark_row(label, i == index))
                }
                foot.push(hint(&format!(
                    "t Tools {}   s {}   r Refresh",
                    if self.tools { "on" } else { "all" },
                    if self.cheap { "By price" } else { "By ID" }
                )));
                foot.push(hint("Enter Select   / Search   g Proxy providers   Esc Agents"))
            }
            Page::Review => return self.review_lines(entry.copied(), width.into(), height),
            Page::Providers => {
                let source=match &self.account {
                    Some(r) if r.discovered=>" · ACP discovery",
                    Some(r) if !r.bindings.is_empty()=>" · Installed settings",
                    _=>"",
                };
                let count=self.account.as_ref().filter(|r|!r.bindings.is_empty())
                    .map(|r|format!(" ({})",r.bindings.len())).unwrap_or_default();
                let proxies=self.proxy_indices();
                if self.proxy_only {
                    head.push(title(&format!("Proxy providers · {} · {} {}",clean(id),proxies.len(),if proxies.len()==1{"result"}else{"results"})));
                    if self.pending.is_none() {head.push(hint(&self.catalog_summary));}
                } else {
                    head.push(title(&format!("Sign-in and providers · {}{source}{count}", clean(id))));
                    if self.rejected {
                        head.push(hint("The agent rejected the prompt. Check sign-in before retrying."));
                    }
                }
                if self.filtering || !self.provider_filter.is_empty() {
                    head.push(hint(&format!("Find provider · {}", if self.provider_filter.is_empty(){"Type a name or key variable"}else{&self.provider_filter})));
                }
                index = self.index;
                let choices = self.choices();
                let offset = choices.len();
                for (i, (label, _)) in choices.iter().enumerate() {
                    body.push(mark_row(label.clone(), index == i));
                }
                for (i, &pos) in proxies.iter().enumerate() {
                    let p=&self.providers[pos];
                    let status=match p.credential.as_ref() {
                        Some(name) if self.keys.iter().any(|(k,_)|k==name && p.accepts(k) && !self.invalid_keys.contains(k))=>"Saved",
                        Some(_)=>"Missing key",
                        None=>"No key required",
                    };
                    body.push(mark_row(format!("Proxy · {} · {status} · {}",clean(&p.name),clean(&p.base)), index==i+offset))
                }
                if self.pending.is_none() {
                    match choices.get(index).map(|(_,c)|c) {
                        Some(signin::Choice::Find) => {
                            foot.push(hint("Enter Search by provider name or key variable"));
                        }
                        Some(signin::Choice::Native) => {
                            for account in self.account_lines().into_iter().take(height.saturating_sub(6)) {
                                foot.push(Line::styled(account, Color::Gray));
                            }
                            if self.rejected && self.account.as_ref().is_some_and(|r| r.choices.is_empty()) {
                                foot.push(hint(&super::super::session_errors::login_hint_for_harness(id)));
                            }
                            foot.push(hint("Enter Native start   r Check account"));
                        }
                        Some(signin::Choice::Key(b,name,saved)) => {
                            if height>=10 {
                                foot.extend(description(self.direct_info(b).description.unwrap_or_else(||b.key.description())).into_iter().take(2));
                            }
                            let detail = if b.slot.is_some() { b.setting(id) }
                                else { format!("{} · {}",b.variable(id),b.setting(id)) };
                            foot.push(hint(&detail));
                            foot.push(hint(if self.invalid_keys.contains(name) {"Enter Replace incompatible key"} else if !saved { "Enter Add key" }
                                else if self.checked(b,name)==Some(true) { "Enter Start   t Check again   k Replace" }
                                else { "Enter Review   t Check ACP   k Replace" }));
                        }
                        Some(signin::Choice::Terminal(_)) => foot.push(hint("Enter Review sign-in   Esc Back")),
                        Some(_) => foot.push(hint("Enter Select   r Check again")),
                        None => {
                            if let Some(&pos)=proxies.get(index.saturating_sub(offset)) {
                                let p=&self.providers[pos];
                                if height>=10 {foot.extend(description(self.proxy_info(p).description.unwrap_or_else(||proxies::about(p))).into_iter().take(2));}
                                if let Some(var)=&p.catalog_variable {
                                    foot.push(hint(&format!("Models.dev · {var} · {}", clean(&p.base))));
                                }
                                if harness::verified_proxy(id) && (p.catalog_variable.is_some() || pos<2) {
                                    foot.push(hint("Enter Show proxy models   k Add or replace key"));
                                } else {foot.push(hint("Enter Show proxy models"))}
                            } else {foot.push(hint("Esc Clear search"))}
                        }
                    }
                    if let Some(info)=self.selected_info(){
                        let links=links::links(&info,typing);
                        if !links.is_empty(){foot.push(hint(&links))}
                    }
                    foot.push(hint(if self.proxy_only {"/ Find   r Refresh   i All keys   a Add endpoint   p Sign-in   Esc Agents"}
                        else if harness::verified_proxy(id) {"/ Find   g Proxy providers   i All keys   T Check saved   r Refresh   Esc"}
                        else {"/ Find   i All keys   T Check saved   r Refresh   Esc Back"}))
                }
            }
            Page::Inventory => {
                head.push(title("Vault keys · Direct compatibility"));
                index = self.index;
                for (i,label) in self.inventory().into_iter().enumerate() {
                    body.push(mark_row(label,i==index));
                }
                foot.push(hint("↑↓ Scroll   Esc Providers"))
            }
            Page::Key => {
                head.push(title(&format!("{} key · {}", if self.proxy_form() {"Proxy"} else {"Direct"}, clean(id))));
                let (lines,help)=self.key_lines(id);
                for line in lines {
                    body.extend(description(line));
                }
                index=body.len().saturating_sub(1);
                if let Some(info)=self.selected_info(){
                    let labels=links::links(&info,typing);
                    if !labels.is_empty(){foot.push(hint(&labels))}
                }
                foot.push(hint(help));
            }
            Page::Terminal => {
                head.push(title(&format!("Terminal sign-in · {}", clean(id))));
                if let Some(login) = &self.terminal {
                    let header = crate::ui::first_run_flow::format_login_header(
                        id, Path::new(&login.argv[0]), &login.argv[1..], &login.env,
                    );
                    body.extend(crate::ui::input_wrap::wrap_styled_lines(&[Line::from(header)], width.max(1)));
                }
                body.push(hint("Success starts a new session. Send your prompt again."));
                foot.push(hint("y Run sign-in   Esc Cancel"));
            }
            Page::Setup => {
                head.push(title("OpenAI-compatible provider"));
                for (i, n) in ["ID", "Base URL", "Vault name"].iter().enumerate() {
                    body.push(mark_row(
                        format!("{n:<12} {}", self.fields[i]),
                        i == self.field,
                    ))
                }
                foot.push(Line::from(
                    " Use a vault name, never a key. Local endpoints may omit it.",
                ));
                foot.push(hint("Enter Next / Save   Esc Cancel"))
            }
            Page::Budget => {
                head.push(title("Live test budget"));
                body.push(item("USD", &self.budget_draft));
                foot.push(hint("Enter Apply   Esc Cancel   Delete Clear"))
            }
            Page::Matrix => {
                head.push(title(if self.offline_matrix {
                    "Compatibility · offline"
                } else {
                    "Compatibility · live"
                }));
                index = selected;
                if let Some(r) = &self.route {
                    head.push(item(&r.provider, &r.model))
                }
                head.push(Line::from(
                    " Agent                 ACP  Text Read Edit MCP    Method",
                ));
                for (i, e) in entries.iter().enumerate() {
                    let v = self.latest(&e.agent.id).unwrap_or(&Value::Null);
                    body.push(mark_row(
                        format!(
                            "{:<20.20} {:4} {:4} {:4} {:4} {:4}   {}",
                            clean(e.display_name()),
                            mark(&v["acp"]),
                            mark(&v["text"]),
                            mark(&v["read"]),
                            mark(&v["edit"]),
                            mark(&v["mcp"]),
                            match v["route"]["offline"].as_bool() {
                                Some(true) => "offline",
                                Some(false) => "live",
                                _ => "untested",
                            }
                        ),
                        i == index,
                    ))
                }
                if let Some(v) = self.latest(id) {
                    foot.push(Line::from(format!(" {}", result(v))))
                }
                foot.push(hint(
                    "t Live / offline   Enter Review or retest   Esc Agents",
                ))
            }
            Page::Usage => {
                index = self.index;
                if let Some(usage) = self.usage.as_ref() {
                    head.push(title(&usage.title()));
                    let (rows, detail) = usage.lines(index, width.into(), height);
                    body = rows;
                    foot = detail;
                } else {
                    head.push(title("Inference usage"));
                }
                foot.push(hint(if width >= 44 {
                    "PgUp/PgDn Page   r Refresh   Esc Agents"
                } else if width >= 34 {
                    "PgUp/PgDn Page   r Refresh   Esc"
                } else {"r Refresh   Esc Back"}))
            }
            Page::Help => {
                head.push(title("Agent connections"));
                for (page, keys) in [
                    (
                        "Agents",
                        "Enter Start or install   p Sign-in and providers",
                    ),
                    ("", "c Review route   h Resume session"),
                    ("Models", "g Proxy providers   p Sign-in   / Search"),
                    ("", "t Filter tools   s Sort by price   r Refresh"),
                    ("", "Enter Select model and review connection"),
                    ("Review", "k Change credential   b Set test budget"),
                    ("", "t Offline test   l Paid test   o Simulate"),
                    ("", "Enter Connect live   y Confirm   Esc Cancel"),
                    ("Tests", "v Compatibility   u Usage   — No result"),
                ] {
                    let mut line = hint(keys);
                    line.spans.insert(
                        0,
                        Span::styled(
                            format!(" {page:<9}"),
                            Style::new().add_modifier(Modifier::BOLD),
                        ),
                    );
                    body.push(line);
                }
                foot.push(hint("Esc Back to agents"));
            }
        }
        if self.filtering {
            foot.truncate(2);
            if let Some(info)=self.selected_info(){
                let labels=links::links(&info,typing);
                if !labels.is_empty() && !foot.iter().any(|l|l.to_string().trim()==labels){foot.push(hint(&labels))}
            }
            foot.push(hint("Enter Select   ↑↓ Navigate   Esc Clear"));
        }
        if self.editing {
            foot = vec![hint("Enter Apply   Esc Clear")]
        }
        if let Some(n) = note {
            foot.insert(0, n)
        }
        if body.is_empty() && self.pending.is_none() {
            body.push(Line::from(" No matching entries."))
        }
        while head.len() + foot.len() >= height && foot.len() > 1 {
            foot.pop();
        }
        let cap = height.saturating_sub(head.len() + foot.len());
        let start = index
            .saturating_sub(cap / 2)
            .min(body.len().saturating_sub(cap));
        self.row
            .set((head.len(), start, head.len() + cap.min(body.len())));
        head.extend(body.into_iter().skip(start).take(cap));
        head.resize(height.saturating_sub(foot.len()), Line::default());
        head.extend(foot);
        *self.link_row.borrow_mut()=None;
        if matches!(self.page,Page::Models|Page::Providers|Page::Key) && self.pending.is_none() && !self.editing {
            if let Some(info)=self.selected_info(){
                let labels=links::links(&info,typing);
                if !labels.is_empty(){
                    if let Some(row)=head.iter().position(|line|line.to_string().trim()==labels){
                        *self.link_row.borrow_mut()=Some((row,labels));
                    }
                }
            }
        }
        head
    }
}
