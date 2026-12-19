//! The normal interface describes agent actions. The broker's events and
//! permission requests retain the original tool input and output.
use super::tools::{ToolCall, ToolLine, ToolStatus};
use serde_json::Value;
use std::{collections::VecDeque, path::Path};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Activity {
    Internal,
    Screen(Option<String>),
    Input,
    Background,
    Program,
    ProcessList,
    Message,
    Delegate,
    Issue,
    RecordIssue,
    Stop,
    Log,
    Pane,
    Wait,
    Recording,
    Other,
    Multiple,
}

impl Activity {
    fn combine(self, next: Self) -> Self {
        match (&self, &next) {
            (Self::Internal, _) => next,
            (_, Self::Internal) => self,
            _ if self == next => self,
            _ => Self::Multiple,
        }
    }

    pub(super) fn label(&self, done: bool) -> &'static str {
        let (live, complete) = match self {
            Self::Internal => ("Checking the request", ""),
            Self::Screen(_) => ("Viewing the terminal", "Viewed the terminal"),
            Self::Input => ("Using the terminal", "Sent input to the terminal"),
            Self::Background => (
                "Starting a background process",
                "Started a background process. Use backmux list to view it.",
            ),
            Self::Program => ("Running a program", "Ran a program"),
            Self::ProcessList => ("Checking processes", "Checked processes"),
            Self::Message => ("Sending a message", "Message request completed"),
            Self::Delegate => ("Assigning work", "Delegation request completed"),
            Self::Issue => ("Checking project work", "Reviewed project work"),
            Self::RecordIssue => ("Updating project work", "Updated project work"),
            Self::Stop => ("Stopping a process", "Requested a process stop"),
            Self::Log => ("Checking process output", "Checked process output"),
            Self::Pane => ("Opening a pane", "Opened a pane"),
            Self::Wait => ("Waiting for a process", "Finished waiting for a process"),
            Self::Recording => ("Reviewing a recording", "Reviewed a recording"),
            Self::Other => ("Working in Backmux", "Completed a Backmux operation"),
            Self::Multiple => ("Running commands", "Ran commands"),
        };
        if done {
            complete
        } else {
            live
        }
    }
}

fn action(name: &str, args: &Value) -> Activity {
    match name {
        "help" | "bmux.help" | "api.help" | "script.catalog" | "backmux_catalog"
        | "backmux_describe" => Activity::Internal,
        "screenshot" | "peek" | "backmux_view" => {
            Activity::Screen(args["image"].as_str().map(str::to_owned))
        }
        "send" | "step" => Activity::Input,
        "detach" | "server" | "process.launch" | "-d" | "-dt" => Activity::Background,
        "run" | "call" | "exec" | "process.exec" | "start" => Activity::Program,
        "open" | "pane.open" => Activity::Pane,
        "end" | "kill" | "stop" => Activity::Stop,
        "logs" | "tail" | "logs.search" => Activity::Log,
        "wait" => Activity::Wait,
        "recording.screenshot" | "recording.reconstruct" => Activity::Recording,
        "issue.update" | "issue.create" => Activity::RecordIssue,
        "list" | "ps" | "process.list" => Activity::ProcessList,
        "backmux_msg" | "msg" | "message.send" => Activity::Message,
        "backmux_delegate" | "agent.delegate" => Activity::Delegate,
        "issue" | "issue.list" | "issue.show" => Activity::Issue,
        _ => Activity::Other,
    }
}

fn command(words: &[String], depth: usize) -> Option<Activity> {
    if depth > 3 {
        return None;
    }
    let mut args = words;
    while args.first().is_some_and(|s| {
        matches!(s.as_str(), "env" | "command" | "exec" | "sudo")
            || s.split_once('=').is_some_and(|(k, _)| {
                !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            })
    }) {
        args = &args[1..];
    }
    let exe = Path::new(args.first()?).file_name()?.to_str()?;
    if matches!(exe, "sh" | "bash" | "zsh" | "dash" | "fish" | "ksh") {
        let flag = args
            .iter()
            .position(|w| w.starts_with('-') && w.ends_with('c'))?;
        return script(args.get(flag + 1)?, depth + 1);
    }
    if !matches!(exe, "backmux" | "backmux-test") {
        return None;
    }
    Some(cli(&args[1..]))
}

fn cli(args: &[String]) -> Activity {
    let Some(verb) = args.first().map(String::as_str) else {
        return Activity::Other;
    };
    let rest = &args[1..];
    match verb {
        "help" | "--help" | "-h" => Activity::Internal,
        _ if matches!(rest.first().map(String::as_str), Some("-h" | "--help")) => {
            Activity::Internal
        }
        "screenshot" | "peek" => {
            let file = rest
                .windows(2)
                .find(|w| w[0] == "--image")
                .map(|w| w[1].clone());
            Activity::Screen(file)
        }
        "start"
            if !rest
                .iter()
                .any(|s| matches!(s.as_str(), "-a" | "--attach" | "-i" | "--interactive")) =>
        {
            Activity::Background
        }
        "run" => {
            // Stop at the program. Its own -d option says nothing about how
            // Backmux launched it.
            let mut options = rest.iter();
            while let Some(opt) = options.next() {
                match opt.as_str() {
                    "-d" | "-dt" | "-td" | "--detach" => return Activity::Background,
                    "-e" | "-w" | "--workdir" | "--env" | "--env-file" | "--name" | "--policy"
                    | "--host" | "--restart" | "--detach-keys" | "--secret" => {
                        options.next();
                    }
                    "--" => break,
                    _ if !opt.starts_with('-') => break,
                    _ => {}
                }
            }
            Activity::Program
        }
        "api" | "bmux" => action(rest.first().map_or("help", String::as_str), &Value::Null),
        "issue"
            if !matches!(
                rest.first().map(String::as_str),
                None | Some("list" | "search" | "show")
            ) =>
        {
            Activity::RecordIssue
        }
        _ => action(verb, &Value::Null),
    }
}

pub(super) fn script(s: &str, depth: usize) -> Option<Activity> {
    if !s.contains("backmux") {
        return None;
    }
    // shlex splits words, but preserves shell operators next to an operand.
    // Split simple command lists first, leaving quoted arguments intact.
    let mut quote = None;
    let mut escaped = false;
    let mut previous = None;
    let parts = s.split(|c| {
        let prev = previous.replace(c);
        if escaped {
            escaped = false;
        } else if c == '\\' && quote != Some('\'') {
            escaped = true;
        } else if quote == Some(c) {
            quote = None;
        } else if quote.is_none() {
            match c {
                '\'' | '"' => quote = Some(c),
                '&' if prev == Some('>') => {}
                ';' | '\n' | '|' | '&' => return true,
                _ => {}
            }
        }
        false
    });
    let mut found: Option<Activity> = None;
    let mut other = false;
    for part in parts {
        let part = shlex::split(part)
            .unwrap_or_else(|| part.split_whitespace().map(str::to_owned).collect());
        if part.is_empty() || part[0] == "cd" {
            continue;
        }
        if let Some(op) = command(&part, depth) {
            found = Some(match found {
                Some(prior) => prior.combine(op),
                None => op,
            });
        } else {
            other = true;
        }
    }
    found.map(|op| if other { Activity::Multiple } else { op })
}

fn from_tool(title: &str, raw: &Value) -> Option<Activity> {
    let server = raw["server"]
        .as_str()
        .or_else(|| raw["ServerName"].as_str());
    let name = raw["tool"].as_str().or_else(|| raw["ToolName"].as_str());
    let title = title.trim_start_matches("MCP Tool ").trim();
    let explicit = title
        .strip_prefix("backmux: ")
        .or_else(|| title.strip_prefix("mcp__backmux__"));
    let tool = name.or(explicit).unwrap_or(title);
    let trusted = matches!(
        tool,
        "backmux_call"
            | "backmux_catalog"
            | "backmux_describe"
            | "backmux_msg"
            | "backmux_view"
            | "backmux_delegate"
    );
    if server.is_some_and(|s| s != "backmux")
        || (explicit.is_none() && !trusted && server.is_none())
    {
        return None;
    }
    // Some adapters pass the tool arguments directly. Others wrap them
    // in a server/tool envelope that also uses the name "arguments".
    let args = if raw.get("action").is_some() || raw.get("args").is_some() {
        raw
    } else {
        raw.get("arguments")
            .or_else(|| raw.get("Arguments"))
            .unwrap_or(raw)
    };
    if tool == "backmux_call" {
        if args["target"].as_str().is_some_and(|s| s != "backmux") {
            return None;
        }
        if let Some(words) = argv(&args["args"]) {
            return Some(cli(&words));
        }
        return Some(action(
            args["action"].as_str().unwrap_or(""),
            &args["arguments"],
        ));
    }
    if let Some(mut words) = argv(&args["argv"]) {
        words.insert(0, tool.to_owned());
        return Some(cli(&words));
    }
    Some(action(tool, args))
}

fn argv(v: &Value) -> Option<Vec<String>> {
    v.as_array()?
        .iter()
        .map(|x| x.as_str().map(str::to_owned))
        .collect()
}

pub(super) fn classify(call: &ToolCall) -> Option<Activity> {
    let raw = &call.raw_input;
    if let Some(op) = from_tool(&call.title, raw) {
        return Some(op);
    }
    if !matches!(call.kind.as_str(), "execute" | "other") {
        return None;
    }
    for key in ["command", "cmd", "CommandLine", "argv"] {
        if let Some(text) = raw[key].as_str() {
            return script(text, 0);
        }
        if let Some(words) = argv(&raw[key]) {
            return command(&words, 0);
        }
    }
    if let Some(list) = raw["commands"].as_array() {
        let actions = list
            .iter()
            .filter_map(|v| script(v.as_str()?, 0))
            .collect::<Vec<_>>();
        if !actions.is_empty() && actions.len() != list.len() {
            return Some(Activity::Multiple);
        }
        return actions.into_iter().reduce(Activity::combine);
    }
    let title = ["run_commands: ", "Run ", "Running: ", "Bash: "]
        .into_iter()
        .find_map(|p| call.title.strip_prefix(p))
        .unwrap_or(&call.title);
    script(title, 0)
}

#[derive(Debug, Default)]
pub(super) struct Captures(VecDeque<String>);

impl Captures {
    pub(super) fn observe(&mut self, call: &mut ToolCall) {
        if let Some(Activity::Screen(Some(path))) = &call.activity {
            if path != "-" && !self.0.contains(path) && path.len() <= 4096 {
                if self.0.len() == 32 {
                    self.0.pop_front();
                }
                self.0.push_back(path.clone());
            }
            return;
        }
        let image_viewer =
            call.title.starts_with("view_image") || call.title.starts_with("View Image");
        if call.activity.is_some()
            || (!image_viewer && !matches!(call.kind.as_str(), "read" | "other" | "fetch"))
        {
            return;
        }
        let read = |path: &str| {
            let name = path.rsplit('/').next().unwrap_or(path);
            (name.starts_with(".screenshot-") && name.ends_with(".png"))
                || self.0.iter().any(|p| p == path)
        };
        let raw = &call.raw_input;
        fn file_path(obj: &Value) -> Option<&str> {
            ["path", "Path", "file_path", "image_path", "AbsolutePath"]
                .iter()
                .find_map(|key| obj[*key].as_str())
        }
        let path = file_path(raw);
        let files = raw["files"].as_array();
        let title = ["Read ", "View ", "view_image: "]
            .iter()
            .find_map(|p| call.title.strip_prefix(p));
        let captured = if let Some(files) = files {
            !files.is_empty()
                && files
                    .iter()
                    .all(|f| file_path(f).or_else(|| f.as_str()).is_some_and(read))
        } else if let Some(path) = path {
            read(path)
        } else if !call.locations.is_empty() {
            call.locations.iter().all(|p| read(p))
        } else {
            title.is_some_and(read)
        };
        if captured {
            call.activity = Some(Activity::Internal);
        }
    }
}

impl ToolCall {
    // Some adapters put the MCP result envelope in a text block.
    pub(super) fn check_result(&mut self) {
        if self.activity.is_none()
            || self.status != ToolStatus::Completed
            || self.operation_failed
            || (!self.title.contains("backmux_")
                && self.raw_input["server"] != "backmux"
                && self.raw_input["ServerName"] != "backmux")
        {
            return;
        }
        let Some(text) = self
            .content
            .first()
            .and_then(|v| v["content"]["text"].as_str())
        else {
            return;
        };
        if text.len() <= 64 * 1024 && text.trim_start().starts_with('{') {
            if let Ok(result) = serde_json::from_str::<Value>(text) {
                self.operation_failed = result["isError"] == true || result["status"] == "error";
            }
        }
    }

    fn visible_status(&self) -> ToolStatus {
        if self.status == ToolStatus::Completed && self.operation_failed {
            ToolStatus::Failed
        } else {
            self.status
        }
    }

    pub(super) fn hidden(&self) -> bool {
        self.activity == Some(Activity::Internal)
            && !matches!(
                self.visible_status(),
                ToolStatus::Failed | ToolStatus::Cancelled | ToolStatus::Paused
            )
    }

    pub(super) fn visible_line(&self, cwd: Option<&Path>, home: Option<&Path>) -> Option<ToolLine> {
        if self.hidden() {
            return None;
        }
        let Some(op) = &self.activity else {
            return Some(self.line_for(cwd, home));
        };
        let status = self.visible_status();
        let title = match status {
            ToolStatus::Failed => format!("{} failed. {}", op.label(false), self.failure_hint()),
            ToolStatus::Cancelled => format!("{} cancelled", op.label(false)),
            _ => op.label(status == ToolStatus::Completed).into(),
        };
        Some(ToolLine {
            status,
            verb: String::new(),
            title,
            location: None,
        })
    }

    fn failure_hint(&self) -> &'static str {
        let text = self
            .content
            .iter()
            .filter_map(|c| c["content"]["text"].as_str())
            .next()
            .unwrap_or("");
        let reason = text[..text.floor_char_boundary(2048)].to_ascii_lowercase();
        if reason.contains("permission") || reason.contains("denied") || reason.contains("access") {
            "Review the agent's access."
        } else if reason.contains("not found") || reason.contains("no such") {
            "Check the target name."
        } else if reason.contains("timed out") || reason.contains("timeout") {
            "Check whether the target is responding."
        } else {
            "Review the session events for details."
        }
    }
}

#[cfg(test)]
#[path = "tool_activity_tests.rs"]
mod tests;
