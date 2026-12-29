//! Pure-core parsers for process records, `.history`, `~/.config/backmux/config`,
//! saved layouts (`from` lines), and linked-machine `.status`/`.said`/`.held` files.
use super::model::{
    valid_alias, valid_id, ConfigMeta, HeldInfo, HistoryMeta, ParsedRecord, PickDetail,
    RemoteConfigEntry, REMOTE_COLORS, REMOTE_MAX,
};
use backmux::agent_registry::AgentMatcher;

fn format_arg_human(arg: &str) -> String {
    if arg.is_empty() {
        return "''".to_string();
    }
    let needs_quote = arg.bytes().any(|b| {
        b.is_ascii_whitespace()
            || matches!(
                b,
                b'\'' | b'"' | b'\\' | b'$' | b'`' | b'!' | b'*' | b'?'
                    | b'[' | b']' | b'{' | b'}' | b'(' | b')'
                    | b'<' | b'>' | b'|' | b'&' | b';' | b'#'
            )
    });
    if !needs_quote {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('\'');
    for ch in arg.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

pub(crate) fn format_argv_human(argv: &[String]) -> String {
    let mut out = String::new();
    for (i, a) in argv.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&format_arg_human(a));
    }
    out
}

pub(crate) fn format_command_text(argv: &[String]) -> String {
    let Some(first) = argv.first() else {
        return String::new();
    };
    if first.is_empty() {
        return String::new();
    }
    let base = first.rsplit('/').next().unwrap_or(first);
    let prog = base.strip_prefix('-').unwrap_or(base);
    if argv.len() > 1 {
        format!("{prog} {}", format_argv_human(&argv[1..]))
    } else {
        prog.to_string()
    }
}

fn json_str_array(val: Option<&serde_json::Value>) -> Vec<String> {
    val.and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(ToOwned::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Parses `<id>.json` matching `src/store/record_read.c` and `session_list.c`.
pub(crate) fn parse_record_json(
    expected_id: &str,
    json: &str,
    current_boot: Option<&str>,
    agent_matcher: Option<&AgentMatcher>,
) -> Option<ParsedRecord> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let obj = v.as_object()?;
    let id = obj.get("id")?.as_str()?;
    if id != expected_id || !valid_id(id) {
        return None;
    }
    let pid = obj.get("pid")?.as_i64()?.try_into().ok()?;
    let broker_pid = obj
        .get("broker_pid")
        .and_then(|x| x.as_i64())
        .and_then(|x| i32::try_from(x).ok())
        .unwrap_or(0);
    let pid_ns = obj.get("pid_ns").and_then(|x| x.as_u64()).unwrap_or(0);
    let saved = obj.get("saved").and_then(|x| x.as_bool()).unwrap_or(false);
    let start_ns = obj
        .get("start_unix_ns")
        .and_then(|x| x.as_i64())
        .unwrap_or(0);
    let created_raw = obj
        .get("created_unix_ns")
        .and_then(|x| x.as_i64())
        .unwrap_or(0);
    let created_ns = if created_raw == 0 {
        start_ns
    } else {
        created_raw
    };
    let name = obj
        .get("name")
        .and_then(|x| x.as_str())
        .filter(|s| valid_alias(s))
        .unwrap_or("")
        .to_string();
    let started_at = obj
        .get("started_at")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let has_started_at = !started_at.is_empty();
    let has_ended_at = obj
        .get("ended_at")
        .and_then(|x| x.as_str())
        .is_some_and(|s| !s.is_empty());
    let exit_code_opt = obj
        .get("exit_code")
        .and_then(|x| x.as_i64())
        .and_then(|x| i32::try_from(x).ok());
    let has_exit_code = exit_code_opt.is_some();
    let has_term_signal = obj.get("term_signal").and_then(|x| x.as_i64()).is_some();
    let launch_error = obj
        .get("launch_error")
        .and_then(|x| x.as_str())
        .unwrap_or("");
    let has_launch_error = !launch_error.is_empty();
    let state = obj
        .get("state")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let boot_id = obj
        .get("boot_id")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let console_sock = obj
        .get("console_sock")
        .and_then(|x| x.as_str())
        .filter(|s| s.starts_with('/'))
        .unwrap_or("")
        .to_string();
    let has_console = !console_sock.is_empty();
    let has_host = obj
        .get("host")
        .and_then(|x| x.as_str())
        .is_some_and(valid_alias);

    let mode = obj.get("mode").and_then(|x| x.as_object());
    let mode_tty = mode
        .and_then(|m| m.get("tty"))
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    let mode_interactive = mode
        .and_then(|m| m.get("interactive"))
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    let mode_shell = mode
        .and_then(|m| m.get("shell"))
        .and_then(|x| x.as_bool())
        .unwrap_or(false);

    let keep_running = match obj.get("protected").and_then(|x| x.as_bool()) {
        Some(p) => p,
        None => !(has_console || mode_tty || (mode_interactive && !has_started_at)),
    };

    let boot_mismatch =
        !boot_id.is_empty() && current_boot.is_some_and(|b| !b.is_empty() && b != boot_id);
    let lost = if state == "lost" {
        true
    } else if has_exit_code
        || has_term_signal
        || has_launch_error
        || matches!(state.as_str(), "failed" | "created" | "exited")
    {
        false
    } else {
        boot_mismatch
    };

    let needs_prior_boot_reconcile = !has_host
        && !has_exit_code
        && !has_term_signal
        && !has_ended_at
        && !has_launch_error
        && (state.is_empty() || state == "running")
        && boot_mismatch;

    let argv = json_str_array(obj.get("argv"));
    let working = obj
        .get("working")
        .and_then(|x| x.as_str())
        .filter(|s| s.starts_with('/'))
        .or_else(|| {
            obj.get("observed")
                .and_then(|o| o.get("cwd"))
                .and_then(|x| x.as_str())
                .filter(|s| s.starts_with('/'))
        })
        .or_else(|| {
            obj.get("observed_cwd")
                .and_then(|x| x.as_str())
                .filter(|s| s.starts_with('/'))
        })
        .unwrap_or("")
        .to_string();

    let mut command = String::new();
    if let Some(term) = obj.get("terminal").and_then(|x| x.as_object()) {
        let hosting = term
            .get("hosting_shell")
            .and_then(|x| x.as_bool())
            .unwrap_or(false);
        if hosting {
            let w_argv = json_str_array(term.get("workload").and_then(|w| w.get("argv")));
            if !w_argv.is_empty() {
                command = format_command_text(&w_argv);
            }
        }
        if command.is_empty() {
            let t_argv = json_str_array(term.get("argv"));
            if !t_argv.is_empty() {
                command = format_command_text(&t_argv);
            }
        }
    }
    if command.is_empty() && !argv.is_empty() {
        command = format_command_text(&argv);
    }

    let agent = if let Some(matcher) = agent_matcher {
        let words: Vec<&str> = argv.iter().map(String::as_str).collect();
        matcher
            .label(&words, true)
            .map(ToOwned::to_owned)
            .unwrap_or_default()
    } else {
        String::new()
    };

    let detail = PickDetail {
        id: id.to_string(),
        name: if !name.is_empty() {
            name.clone()
        } else {
            id.to_string()
        },
        sock: console_sock.clone(),
        program: argv.first().cloned().unwrap_or_default(),
        args: if argv.len() > 1 {
            format_argv_human(&argv[1..])
        } else {
            String::new()
        },
        working,
        started: started_at,
        agent,
        tty: mode_tty,
        pipe: has_console && !mode_tty,
        shell: mode_shell,
        acp: false,
        exit_code: exit_code_opt.unwrap_or(-1),
        lost: state == "lost" || (!has_exit_code && !has_term_signal && boot_mismatch),
    };

    Some(ParsedRecord {
        id: id.to_string(),
        name,
        saved,
        keep_running,
        lost,
        created_ns,
        pid,
        broker_pid,
        pid_ns,
        has_console,
        console_sock,
        state,
        boot_id,
        has_exit_code,
        has_ended_at,
        has_term_signal,
        has_launch_error,
        has_host,
        mode_tty,
        command,
        detail,
        needs_prior_boot_reconcile,
    })
}

pub(crate) fn parse_history_json(json: &str) -> Option<HistoryMeta> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let obj = v.as_object()?;
    let log_protected = obj.get("log_protected")?.as_bool()?;
    let recording_protected = obj.get("recording_protected")?.as_bool()?;
    let created_ns = obj.get("created_ns").and_then(|x| x.as_i64()).unwrap_or(0);
    let name = obj
        .get("name")
        .and_then(|x| x.as_str())
        .filter(|s| valid_alias(s))
        .unwrap_or("")
        .to_string();
    Some(HistoryMeta {
        name,
        created_ns,
        log_protected,
        recording_protected,
    })
}

/// Parses `~/.config/backmux/config` matching `src/store/settings.c` and `remotes.c`.
pub(crate) fn parse_config_settings(text: &str) -> ConfigMeta {
    let mut meta = ConfigMeta::default();
    let mut lines: Vec<(&str, &str)> = Vec::new();
    for raw in text.lines() {
        let trimmed = raw.trim_start_matches([' ', '\t']);
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let split = trimmed.find([' ', '\t']).unwrap_or(trimmed.len());
        let key = &trimmed[..split];
        let val = trimmed[split..].trim_matches([' ', '\t', '\r']);
        lines.push((key, val));
    }

    for &(key, val) in &lines {
        if key == "agents" {
            meta.agents_extra = val.to_string();
        }
        if let Some(rest) = key.strip_prefix("remote.") {
            if meta.remotes.len() < REMOTE_MAX
                && valid_alias(rest)
                && !meta.remotes.iter().any(|r| r.name == rest)
            {
                let idx = meta.remotes.len() as i32;
                meta.remotes.push(RemoteConfigEntry {
                    name: rest.to_string(),
                    command: val.to_string(),
                    color: idx % REMOTE_COLORS,
                    linked: false,
                });
            }
        }
        if let Some(zstr) = key.strip_prefix("layout-default-") {
            if zstr.len() == 1 {
                if let Some(d) = zstr.as_bytes().first().copied() {
                    if (b'1'..=b'9').contains(&d) {
                        meta.autoload[(d - b'1') as usize] = val.to_string();
                    }
                }
            }
        }
    }

    for &(key, val) in &lines {
        if let Some(name) = key.strip_prefix("link.") {
            if let Some(r) = meta.remotes.iter_mut().find(|r| r.name == name) {
                r.linked = val == "on";
            }
        } else if let Some(name) = key.strip_prefix("color.") {
            let parsed = if val.len() == 1 {
                let b = val.as_bytes()[0];
                (b >= b'0' && b < b'0' + REMOTE_COLORS as u8).then_some((b - b'0') as i32)
            } else {
                None
            };
            if let Some(c) = parsed {
                meta.colors.insert(name.to_string(), c);
            }
            if let Some((idx, r)) = meta
                .remotes
                .iter_mut()
                .enumerate()
                .find(|(_, r)| r.name == name)
            {
                r.color = parsed.unwrap_or((idx as i32) % REMOTE_COLORS);
            }
        }
    }
    meta
}

/// Parses `from <place> <machine> <pane>` lines from a saved layout file.
pub(crate) fn parse_layout_came_from(text: &str) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        if parts.next() != Some("from") {
            continue;
        }
        let Some(_place) = parts.next() else { continue };
        let Some(machine) = parts.next() else { continue };
        let Some(pane) = parts.next() else { continue };
        if !out.is_empty() {
            out.push_str(", ");
        }
        out.push_str(pane);
        out.push('@');
        out.push_str(machine);
    }
    out
}

pub(crate) fn format_remote_state(has_entry: bool, linked: bool, link_status: &str) -> &'static str {
    if has_entry && !linked {
        return "Remote";
    }
    if link_status.starts_with("needs sign-in") {
        "Sign-in"
    } else if link_status.starts_with("unreachable") {
        "Unreachable"
    } else if link_status == "connecting" {
        "Connecting"
    } else if link_status == "linked" {
        "Linked"
    } else {
        "Unknown"
    }
}

pub(crate) fn parse_said_line(text: &str) -> String {
    let trimmed = text.trim_end_matches(['\n', ' ']);
    let last = trimmed.rsplit('\n').next().unwrap_or(trimmed);
    last.strip_prefix("backmux: ").unwrap_or(last).to_string()
}

pub(crate) fn parse_held_text(text: &str) -> Option<HeldInfo> {
    let mut parts = text.split_whitespace();
    let machine = parts.next()?.to_string();
    let addr = parts.next()?.to_string();
    let pid: i32 = parts.next()?.parse().ok()?;
    if pid <= 1 {
        return None;
    }
    let _gen = parts.next();
    let waiting = parts.next() == Some("waiting");
    Some(HeldInfo {
        machine,
        addr,
        pid,
        waiting,
    })
}
