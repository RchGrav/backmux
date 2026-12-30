//! Render compiled help for the current reader or for action discovery.
//! Only a narrow terminal needs additional line breaks.
mod layout;
mod pages;
mod search;

#[derive(Default)]
struct Reader {
    full: bool,
    agent: bool,
    inside: bool,
    vars: Vec<(String, String)>,
}

const KEYS: &[&str] = &[
    "name",
    "name_raw",
    "id",
    "persona_id",
    "parent",
    "parent_raw",
    "last_from",
    "last_from_raw",
    "last_at",
    "inbox",
    "inbox_raw",
    "vault",
    "vault_help",
    "mcp_status",
    "next",
    "chat",
];

impl Reader {
    fn block(&self, line: &str) -> Option<bool> {
        let tags = line
            .trim_end_matches('\n')
            .strip_prefix('[')?
            .strip_suffix(']')?;
        if tags.is_empty() {
            return None;
        }
        let (mut agent, mut inside) = (None, None);
        for tag in tags.split(' ').filter(|tag| !tag.is_empty()) {
            match tag {
                // A complete public reference still omits private instructions.
                "managed" => {
                    return Some(
                        !self.full
                            && self
                                .vars
                                .iter()
                                .any(|(key, value)| key == "vault" && !value.is_empty()),
                    )
                }
                "agent" => agent = Some(true),
                "person" => agent = Some(false),
                "inside" => inside = Some(true),
                "outside" => inside = Some(false),
                "all" => (),
                _ => return None,
            }
        }
        Some(
            self.full
                || (agent.is_none_or(|a| a == self.agent)
                    && inside.is_none_or(|i| i == self.inside)),
        )
    }

    fn fill(&self, mut line: &str, out: &mut String) -> bool {
        while let Some((prefix, rest)) = line.split_once('{') {
            out.push_str(prefix);
            if let Some((expr, suffix)) = rest.split_once('}') {
                let key = expr.strip_prefix('!').unwrap_or(expr);
                if KEYS.contains(&key) {
                    if self.full {
                        return false;
                    }
                    let value = self
                        .vars
                        .iter()
                        .find(|(k, _)| k == key)
                        .map_or("", |(_, v)| v.as_str());
                    if expr.starts_with('!') != value.is_empty() {
                        return false;
                    }
                    out.push_str(value);
                    line = suffix;
                    continue;
                }
            }
            // Examples can contain JSON, shell variables and literal braces.
            out.push('{');
            line = rest;
        }
        out.push_str(line);
        true
    }

    fn render(&self, lines: impl IntoIterator<Item = impl AsRef<str>>, columns: usize) -> String {
        let mut show = true;
        let mut page = String::new();
        let mut filled = String::new();
        for line in lines {
            let line = line.as_ref();
            if let Some(visible) = self.block(line) {
                show = visible;
                continue;
            }
            if !show {
                continue;
            }
            filled.clear();
            if !self.fill(line, &mut filled) {
                continue;
            }
            page.push_str(&filled);
        }
        if (20..80).contains(&columns) {
            layout::narrow(&page, columns)
        } else {
            page
        }
    }
}

fn sanitize_help_token(raw: &str, max_len: usize) -> String {
    raw.trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(max_len)
        .collect()
}

pub(super) fn todo_task_card(get: impl Fn(&str) -> Option<String>) -> Option<String> {
    let raw_id = get("BACKMUX_TODO_ID")?;
    let id = sanitize_help_token(&raw_id, 24);
    if id.is_empty() {
        return None;
    }
    let role = get("BACKMUX_TODO_ROLE")
        .map(|s| sanitize_help_token(&s, 24))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "implementation".into());
    let card = if role == "supervisor_review" {
        let target = get("BACKMUX_TODO_REVIEW_TARGET")
            .map(|s| sanitize_help_token(&s, 24))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "previous".into());
        format!(
            "Active Todo Supervisor Review: BM-{id} (target: {target})\n  Inspect:  backmux todo show {id}\n  Review:   backmux todo review {id} --score <0..5> --note \"<summary>\"\n  Verdict:  backmux todo state {id} Merging   (or Done / Rework)\n"
        )
    } else if role == "review" {
        let target = get("BACKMUX_TODO_REVIEW_TARGET")
            .map(|s| sanitize_help_token(&s, 24))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "previous".into());
        format!(
            "Active Todo Review: BM-{id} (target: {target})\n  Inspect:  backmux todo show {id}\n  Review:   backmux todo review {id} --score <0..5> --note \"<summary>\"\n  Verdict:  backmux todo state {id} Merging   (or Rework)\n"
        )
    } else {
        format!(
            "Active Todo Ticket: BM-{id} (role: {role})\n  Inspect:  backmux todo show {id}\n  Workpad:  backmux todo comment {id} \"<progress>\"\n  Hand off: backmux todo state {id} \"Supervisor Review\"\n"
        )
    };
    Some(card)
}

/// Format the returning-agent earned identity briefing card for `backmux help` (#133 / #160).
pub(super) fn format_persona_help_card(card: &backmux::personas::HelpPersonaCard) -> String {
    backmux::personas::briefing::format_welcome_briefing(card, card.account.reincarnations > 0)
}

#[cfg(not(test))]
mod platform {
    use super::{search::Index, Reader};
    use libc::c_char;
    use std::{
        ffi::{CStr, CString},
        io::{self, Write},
        slice,
    };

    #[repr(C)]
    struct Var {
        key: *const c_char,
        value: *const c_char,
    }
    #[repr(C)]
    struct View {
        full: bool,
        agent: bool,
        inside: bool,
        _operator_role: bool,
        vars: *const Var,
        count: usize,
        page: usize,
    }

    extern "C" {
        fn backmux_help_lines(name: *const c_char) -> *const *const c_char;
    }

    #[repr(C)]
    struct Page {
        name: *const c_char,
        lines: *const *const c_char,
    }

    // The CLI lends the compiled, null-terminated table and the query for
    // this call. Search descriptions without expanding any reader variables.
    #[no_mangle]
    unsafe extern "C" fn bm_search_help(
        mut pages: *const Page,
        query: *const c_char,
        agent: bool,
        tasks_only: bool,
    ) -> bool {
        if pages.is_null() || query.is_null() {
            return false;
        }
        let query = CStr::from_ptr(query).to_string_lossy();
        let mut index = Index::default();
        while !(*pages).name.is_null() {
            let name = CStr::from_ptr((*pages).name).to_string_lossy();
            let text = render((*pages).lines, &Reader::default(), 0);
            index.add(&name, &text);
            pages = pages.add(1);
        }
        let result = index.search(&query, agent, tasks_only);
        !result.is_empty() && io::stdout().lock().write_all(result.as_bytes()).is_ok()
    }

    // The compiled page is immutable, ends with a null pointer and remains valid until exit.
    unsafe fn render(mut lines: *const *const c_char, reader: &Reader, cols: usize) -> String {
        let source = std::iter::from_fn(|| {
            let line = *lines;
            if line.is_null() {
                return None;
            }
            lines = lines.add(1);
            Some(CStr::from_ptr(line).to_string_lossy())
        });
        reader.render(source, cols)
    }

    pub(crate) fn command(verb: &str) -> Option<String> {
        let name = CString::new(format!("commands/{verb}")).ok()?;
        unsafe {
            let lines = backmux_help_lines(name.as_ptr());
            if lines.is_null() {
                return None;
            }
            let text = render(
                lines,
                &Reader {
                    full: true,
                    ..Default::default()
                },
                0,
            );
            super::pages::screen(&text, verb, true, 1).ok()
        }
    }

    #[no_mangle]
    unsafe extern "C" fn bm_print_help(
        names: *const *const c_char,
        count: usize,
        view: *const View,
    ) -> bool {
        let mut reader = Reader {
            full: true,
            ..Default::default()
        };
        if let Some(v) = view.as_ref() {
            reader.full = v.full;
            reader.agent = v.agent;
            reader.inside = v.inside;
            if !v.vars.is_null() {
                for var in slice::from_raw_parts(v.vars, v.count) {
                    let key = CStr::from_ptr(var.key).to_string_lossy().into_owned();
                    let value = if var.value.is_null() {
                        String::new()
                    } else {
                        CStr::from_ptr(var.value).to_string_lossy().into_owned()
                    };
                    reader.vars.push((key, value));
                }
            }
        }
        let mut ws: libc::winsize = std::mem::zeroed();
        let cols = if libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) == 0 {
            ws.ws_col as usize
        } else {
            0
        };
        let names = slice::from_raw_parts(names, count);
        let name = CStr::from_ptr(names[0]).to_string_lossy();
        let topic = match name.as_ref() {
            _ if count > 1 => "keys",
            "index" | "topics" => "all",
            "tasks/index" => "agents",
            "commands/agents" => "personas",
            "overview" => "",
            "keys/interface-keyboard" => "interface-keys",
            _ => name.rsplit('/').next().unwrap_or_default(),
        };
        if matches!(topic, "agents" | "operator") {
            let hint = "Use backmux_msg (MCP) or backmux msg to reply.";
            reader.vars.push(("mcp_status".into(), hint.into()));
        }
        let mut text = String::new();
        for &name in names {
            let lines = backmux_help_lines(name);
            if lines.is_null() {
                return false;
            }
            text.push_str(&render(lines, &reader, cols));
        }
        let mut persona_prefix = String::new();
        if !reader.full
            && (reader.agent || view.as_ref().is_some_and(|v| v._operator_role))
            && matches!(topic, "" | "agents" | "operator")
        {
            let store_val = reader
                .vars
                .iter()
                .find(|(k, _)| k == "broker_store")
                .map(|(_, v)| v.as_str())
                .filter(|s| !s.is_empty());
            if let Some(store_str) = store_val {
                let run_id = reader
                    .vars
                    .iter()
                    .find(|(k, _)| k == "id")
                    .map(|(_, v)| v.as_str())
                    .filter(|s| !s.is_empty());
                let persona_id = reader
                    .vars
                    .iter()
                    .find(|(k, _)| k == "persona_id")
                    .map(|(_, v)| v.as_str())
                    .filter(|s| !s.is_empty());
                let cwd = std::env::current_dir().ok();
                if let Some(card) = backmux::personas::read_only_help_card_for_project(
                    std::path::Path::new(store_str),
                    run_id,
                    persona_id,
                    cwd.as_deref(),
                ) {
                    let rendered = super::format_persona_help_card(&card);
                    // The retained card supplies the identity greeting once.
                    text = text
                        .lines()
                        .filter(|line| !line.starts_with("Hello, "))
                        .map(|line| format!("{line}\n"))
                        .collect();
                    persona_prefix = rendered;
                }
            }
        }
        if !reader.full
            && (reader.agent || view.as_ref().is_some_and(|v| v._operator_role))
            && matches!(topic, "" | "agents" | "operator" | "todo")
        {
            if let Some(card) = super::todo_task_card(|k| std::env::var(k).ok()) {
                persona_prefix.push_str(&card);
            }
        }
        text = format!("{persona_prefix}{text}");
        let page = view.as_ref().map_or(1, |v| v.page.max(1));
        match super::pages::screen(&text, topic, reader.full, page) {
            Ok(text) => {
                let mut out = io::stdout().lock();
                out.write_all(text.as_bytes())
                    .and_then(|_| out.flush())
                    .is_ok()
            }
            Err(limit) => {
                eprintln!("Page {page} is out of range. Choose a page from 1 to {limit}.");
                false
            }
        }
    }
}
#[cfg(not(test))]
pub(crate) use platform::command;

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthStr;
    #[test]
    fn preserve_literals_and_filter_each_readers_page() {
        let lines = [
            "[agent inside]\n",
            "Hello {name}\n",
            "{!name}Choose a name\n",
            "[person]\n",
            "person\n",
            "[all]\n",
            "[literal]\n",
            "{\"a\":{\"b\":1}}\n",
        ];
        let mut reader = Reader {
            agent: true,
            inside: true,
            ..Default::default()
        };
        assert_eq!(
            reader.render(lines, 0),
            "Choose a name\n[literal]\n{\"a\":{\"b\":1}}\n"
        );
        reader.vars.push(("name".into(), "demo".into()));
        assert!(reader.render(lines, 0).starts_with("Hello demo\n"));
        reader.full = true;
        assert_eq!(
            reader.render(lines, 0),
            "person\n[literal]\n{\"a\":{\"b\":1}}\n"
        );
    }

    #[test]
    fn narrow_prose_wraps_by_cells_and_command_examples_stay_verbatim() {
        let text = "    Choose a provider with a model named 漢字.\n";
        let cmd = "  backmux api help '{\"method\":\"sessions.changes\"}'\n";
        let r = Reader::default();
        assert_eq!(r.render([text, cmd], 0), format!("{text}{cmd}"));
        let wrapped = r.render([text], 24);
        assert!(wrapped
            .lines()
            .all(|l| l.width() <= 24 && l.starts_with("    ")));
        assert!(wrapped.split_whitespace().eq(text.split_whitespace()));
        assert_eq!(r.render([cmd], 24), cmd);
    }

    #[test]
    fn todo_task_card_formats_implementation_and_review() {
        assert_eq!(todo_task_card(|_| None), None);
        assert_eq!(todo_task_card(|_| Some("  \n ".into())), None);
        let impl_card = todo_task_card(|k| match k {
            "BACKMUX_TODO_ID" => Some("42".into()),
            "BACKMUX_TODO_ROLE" => Some("implementation".into()),
            _ => None,
        })
        .unwrap();
        assert!(impl_card.contains("Active Todo Ticket: BM-42 (role: implementation)"));
        assert!(impl_card.contains("backmux todo show 42"));
        assert!(impl_card.contains("Supervisor Review"));
        assert!(!impl_card.contains("Human Review"));
        assert!(impl_card.lines().all(|l| l.width() <= 80));

        let rev_card = todo_task_card(|k| match k {
            "BACKMUX_TODO_ID" => Some("42".into()),
            "BACKMUX_TODO_ROLE" => Some("review".into()),
            "BACKMUX_TODO_REVIEW_TARGET" => Some("claude".into()),
            _ => None,
        })
        .unwrap();
        assert!(rev_card.contains("Active Todo Review: BM-42 (target: claude)"));
        assert!(rev_card.contains("Merging"));
        assert!(rev_card.contains("backmux todo review 42 --score <0..5>"));
        assert!(rev_card.lines().all(|l| l.width() <= 80));
    }

    #[test]
    fn persona_help_card_renders_welcome_back_briefing_and_new_incarnation() {
        let acct = backmux::personas::PersonaAccount {
            persona_id: "ag_111111111111".into(),
            display_name: "regal_fleet".into(),
            status: backmux::personas::PersonaStatus::Active,
            total_coins: 46,
            evaluated_tickets: 3,
            last_review_score: Some(4),
            reincarnations: 3,
            ..Default::default()
        };
        let card = backmux::personas::HelpPersonaCard {
            account: acct,
            run_id: Some("a1b2c3d4e5f6".into()),
            leaderboard_rank: 7,
            accomplishments: vec![backmux::personas::AccomplishmentRecord {
                id: 1,
                persona_id: "ag_111111111111".into(),
                earned_by_persona_id: "ag_111111111111".into(),
                project_id: "git:p1".into(),
                project_label: "Backmux".into(),
                issue_id: Some(133),
                award_kind: "ticket_completion".into(),
                supervisor_id: "account:501".into(),
                summary: "Identified and eliminated redundant terminal rendering.".into(),
                created_ms: 1,
            }],
            project_notes: vec![backmux::personas::SelfNoteRecord {
                id: 1,
                project_id: "git:p1".into(),
                persona_id: "ag_111111111111".into(),
                body: "Investigate damage propagation next.".into(),
                created_ms: 1,
            }],
            current_project_label: Some("Backmux".into()),
        };
        let rendered = format_persona_help_card(&card);
        assert!(rendered.starts_with("Hello, regal_fleet (ag_111111111111) · Practitioner"));
        assert!(rendered.contains("Score: 4/5 · Tickets: 3 · Rating: 15.3 · Total Coins: 46"));
        assert!(rendered.lines().all(|line| line.chars().count() < 80));
        assert_eq!(rendered.lines().count(), 4);
        assert!(!rendered.contains("leaderboard"));
        let mut fresh = card.clone();
        fresh.account.total_coins = 0;
        fresh.account.evaluated_tickets = 0;
        fresh.account.last_review_score = None;
        assert!(format_persona_help_card(&fresh)
            .contains("Score: — · Tickets: 0 · Rating: — · Total Coins: 0"));
        assert!(rendered.contains("Identified and eliminated redundant terminal rendering."));
        assert!(rendered.contains("Investigate damage propagation next."));
    }
    #[test]
    fn compact_persona_and_active_todo_fit_first_80_by_24_help_page() {
        use unicode_width::UnicodeWidthStr;
        let card = backmux::personas::HelpPersonaCard {
            account: backmux::personas::PersonaAccount {
                persona_id: "ag_111111111111".into(),
                display_name: "amber_sentinel".into(),
                ..Default::default()
            },
            run_id: None,
            leaderboard_rank: 0,
            accomplishments: vec![],
            project_notes: vec![],
            current_project_label: None,
        };
        let identity = format_persona_help_card(&card);
        let task = todo_task_card(|key| match key {
            "BACKMUX_TODO_ID" => Some("225".into()),
            _ => None,
        })
        .unwrap();
        for prefix in [identity.clone(), format!("{identity}{task}")] {
            let text = format!("{prefix}{}", "Help command reference\n".repeat(30));
            let page = pages::screen(&text, "agents", false, 1).unwrap();
            assert!(page.contains("Hello, amber_sentinel"));
            assert!(page.contains("Score: — · Tickets: 0 · Rating: — · Total Coins: 0"));
            if prefix.contains("Active Todo") {
                assert!(page.contains("Active Todo Ticket: BM-225"));
            }
            assert!(page.lines().all(|line| line.width() <= 80));
        }
    }
}
