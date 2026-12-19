//! Symphony workflow settings. The Backmux adapter owns approval and scope.
use super::*;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
};

const DEFAULT: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../WORKFLOW.md"));
fn problem(code: &str, message: &str) -> Reply {
    Reply::fail(code, message, "workflow")
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Settings {
    tracker: Tracker,
    agent: Limits,
    hooks: Hooks,
    workspace: Workspace,
    polling: Polling,
    acp: Acp,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Workspace {
    root: Option<String>,
}
#[derive(Deserialize)]
struct Polling {
    interval_ms: u64,
}
impl Default for Polling {
    fn default() -> Self {
        Self { interval_ms: 30000 }
    }
}
#[derive(Deserialize, Default, Clone, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Acp {
    pub harness: Option<String>,
    pub command: Option<Vec<String>>,
    pub reviewer: Option<String>,
    pub review_command: Option<Vec<String>>,
    pub read_timeout_ms: Option<u64>,
    turn_timeout_ms: Option<i64>,
    stall_timeout_ms: Option<i64>,
}
#[derive(Deserialize, serde::Serialize)]
#[serde(default)]
pub(super) struct Tracker {
    kind: String,
    provider: BTreeMap<String, Value>,
    required_labels: Vec<String>,
    active_states: Vec<String>,
    terminal_states: Vec<String>,
}
impl Default for Tracker {
    fn default() -> Self {
        Self {
            kind: "backmux".into(),
            provider: BTreeMap::new(),
            required_labels: vec![],
            active_states: vec!["approved".into(), "in-progress".into()],
            terminal_states: vec!["closed".into(), "duplicate".into(), "wont-fix".into()],
        }
    }
}
impl Tracker {
    pub fn terminal(&self, state: &str) -> bool {
        self.terminal_states.iter().any(|s| s == state)
    }
    pub fn routes(&self, j: &Journal, id: i64, state: &str) -> Result<bool> {
        if !self.active_states.iter().any(|s| s == state) || self.terminal(state) {
            return Ok(false);
        }
        if self.required_labels.is_empty() {
            return Ok(true);
        }
        let labels = j.labels(id)?;
        Ok(self.required_labels.iter().all(|s| labels.contains(s)))
    }
}
#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(default)]
pub(super) struct Limits {
    pub max_concurrent_agents: i64,
    pub max_attempts: i64,
    pub max_turns: i64,
    pub max_retry_backoff_ms: i64,
    pub stall_timeout_ms: i64,
    pub turn_timeout_ms: i64,
    pub max_concurrent_agents_by_state: BTreeMap<String, Value>,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_concurrent_agents: 10,
            max_attempts: 2,
            max_turns: 20,
            max_retry_backoff_ms: 300000,
            stall_timeout_ms: 300000,
            turn_timeout_ms: 3600000,
            max_concurrent_agents_by_state: BTreeMap::new(),
        }
    }
}
#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Hooks {
    pub after_create: Option<String>,
    pub before_run: Option<String>,
    pub after_run: Option<String>,
    pub before_remove: Option<String>,
    pub timeout_ms: u64,
}
impl Default for Hooks {
    fn default() -> Self {
        Self {
            after_create: None,
            before_run: None,
            after_run: None,
            before_remove: None,
            timeout_ms: 60000,
        }
    }
}
impl Hooks {
    pub fn configured(&self) -> bool {
        self.after_create.is_some()
            || self.before_run.is_some()
            || self.after_run.is_some()
            || self.before_remove.is_some()
    }
}
pub(super) struct Flow {
    pub hooks: Hooks,
    pub limits: Limits,
    pub tracker: Tracker,
    pub root: Option<PathBuf>,
    pub watch_dir: PathBuf,
    pub interval_ms: u64,
    pub acp: Acp,
    template: std::result::Result<liquid::Template, ()>,
    source: String,
}
pub(super) fn init(root: &Path) -> Result<Value> {
    let path = root.join("WORKFLOW.md");
    let mut f = File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)
        .map_err(|_| invalid("Cannot create WORKFLOW.md. Existing files are never overwritten."))?;
    f.write_all(DEFAULT.as_bytes())
        .and_then(|_| f.sync_all())
        .map_err(|_| invalid("Cannot save WORKFLOW.md."))?;
    Ok(json!({"created":path}))
}
fn expand(root: &Path, s: &str) -> Result<PathBuf> {
    let bad = || invalid("Check the configured workspace root and its environment variable.");
    let mut raw = s.to_owned();
    if let Some(key) = s.strip_prefix('$') {
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(bad());
        }
        raw = std::env::var(key).map_err(|_| bad())?;
    }
    if raw.trim().is_empty() {
        return Err(bad());
    }
    let path = if raw == "~" || raw.starts_with("~/") {
        std::env::home_dir()
            .ok_or_else(bad)?
            .join(raw.strip_prefix("~/").unwrap_or(""))
    } else {
        root.join(raw)
    };
    let mut clean = PathBuf::new();
    for c in path.components() {
        match c {
            std::path::Component::ParentDir => {
                if !clean.pop() {
                    return Err(bad());
                }
            }
            std::path::Component::CurDir => (),
            v => clean.push(v),
        }
    }
    Ok(clean)
}
pub(super) fn load(root: &Path, x: &Value) -> Result<Flow> {
    let name = x["workflow"].as_str().unwrap_or("WORKFLOW.md");
    if name == "builtin" {
        return parse(DEFAULT, "builtin", root, x);
    }
    if name.chars().any(char::is_control) || !name.ends_with(".md") {
        return Err(invalid("Select a Markdown workflow file."));
    }
    let missing = || {
        problem(
            "missing_workflow_file",
            "Workflow missing. Run backmux todo init or select a workflow.",
        )
    };
    let path = root.join(name);
    let dir = path
        .parent()
        .ok_or_else(missing)?
        .canonicalize()
        .map_err(|_| missing())?;
    if !dir.starts_with(root) {
        return Err(invalid("Keep workflow files inside this project."));
    }
    let mut text = String::new();
    let f = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
        .map_err(|_| missing())?;
    if !f.metadata().is_ok_and(|m| m.is_file() && m.len() <= 65536) {
        return Err(invalid("Use a regular workflow file up to 64 KiB."));
    }
    f.take(65537)
        .read_to_string(&mut text)
        .map_err(|_| invalid("Cannot read workflow."))?;
    if text.len() > 65536 {
        return Err(invalid("The workflow exceeds 64 KiB."));
    }
    parse(&text, name, &dir, x)
}
fn parse(text: &str, source: &str, dir: &Path, x: &Value) -> Result<Flow> {
    let text = text.replace("\r\n", "\n");
    let bad = || {
        problem(
            "workflow_parse_error",
            "Check the YAML and typed workflow settings.",
        )
    };
    let (mut cfg, body) = if let Some(s) = text.strip_prefix("---\n") {
        let (yaml, body) = s
            .split_once("\n---\n")
            .or_else(|| s.strip_suffix("\n---").map(|y| (y, "")))
            .ok_or_else(bad)?;
        let raw = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(yaml).map_err(|_| bad())?;
        if !raw.is_mapping() {
            return Err(problem(
                "workflow_front_matter_not_a_map",
                "Workflow front matter must be a mapping.",
            ));
        }
        (
            serde_yaml_ng::from_value::<Settings>(raw).map_err(|_| bad())?,
            body,
        )
    } else {
        (Settings::default(), text.as_str())
    };
    if cfg.tracker.kind != "backmux" {
        return Err(problem(
            "unsupported_tracker_kind",
            "Use the Backmux tracker.",
        ));
    }
    for names in [
        &mut cfg.tracker.active_states,
        &mut cfg.tracker.terminal_states,
        &mut cfg.tracker.required_labels,
    ] {
        for s in names {
            *s = s.trim().to_lowercase();
        }
    }
    let mut l = cfg.agent;
    l.max_concurrent_agents_by_state = l
        .max_concurrent_agents_by_state
        .into_iter()
        .filter(|(_, n)| n.as_u64().is_some_and(|v| v > 0))
        .map(|(s, n)| (s.trim().to_lowercase(), n))
        .collect();
    if let Some(j) = x["jobs"].as_i64() {
        l.max_concurrent_agents = j;
    }
    if let Some(n) = x["max_attempts"].as_i64() {
        l.max_attempts = n;
    }
    if let Some(n) = x["timeout_ms"].as_i64().or(cfg.acp.turn_timeout_ms) {
        l.turn_timeout_ms = n;
    }
    if let Some(n) = cfg.acp.stall_timeout_ms {
        l.stall_timeout_ms = n;
    }
    if !(1..=86400000).contains(&cfg.polling.interval_ms)
        || !(1..=86400000).contains(&cfg.hooks.timeout_ms)
        || !(1..=86400000).contains(&cfg.acp.read_timeout_ms.unwrap_or(5000))
        || !(1..=16).contains(&l.max_concurrent_agents)
        || !(1..=20).contains(&l.max_attempts)
        || !(1..=1000).contains(&l.max_turns)
        || l.stall_timeout_ms > 86400000
        || [l.max_retry_backoff_ms, l.turn_timeout_ms]
            .iter()
            .any(|n| !(1..=86400000).contains(n))
    {
        return Err(bad());
    }
    let root = cfg
        .workspace
        .root
        .as_deref()
        .map(|s| expand(dir, s))
        .transpose()?;
    let body = if body.trim().is_empty() {
        "You are working on {{ issue.identifier }}. {{ issue.description }}"
    } else {
        body.trim()
    };
    let template = liquid::ParserBuilder::with_stdlib()
        .build()
        .and_then(|p| p.parse(body))
        .map_err(|_| ());
    Ok(Flow {
        limits: l,
        hooks: cfg.hooks,
        tracker: cfg.tracker,
        root,
        watch_dir: dir.into(),
        interval_ms: cfg.polling.interval_ms,
        acp: cfg.acp,
        template,
        source: source.into(),
    })
}
impl Flow {
    pub fn bindings(&self, x: &Value) -> Result<Value> {
        let mut args = x.clone();
        let acp = serde_json::to_value(&self.acp).map_err(|_| invalid("Invalid ACP adapter."))?;
        for (key, cmd) in [("harness", "command"), ("reviewer", "review_command")] {
            if x.get(key).is_none() && x.get(cmd).is_none() {
                if !acp[key].is_null() {
                    args[key] = acp[key].clone();
                }
                if !acp[cmd].is_null() {
                    if x["hooks"] != true {
                        return Err(invalid(
                            "Review workflow commands and pass --hooks to authorize them.",
                        ));
                    }
                    args[cmd] = acp[cmd].clone();
                }
            }
            if args.get(key).is_some() && args.get(cmd).is_some()
                || args[key].as_str().is_some_and(|v| v.trim().is_empty())
                || args[cmd].as_array().is_some_and(|v| {
                    v.is_empty()
                        || v.len() > 64
                        || v.iter().any(|a| a.as_str().is_none_or(str::is_empty))
                })
            {
                return Err(invalid(
                    "Use one ACP harness or one command array per role.",
                ));
            }
        }
        if args.get("command").is_none() && args.get("harness").is_none() {
            return Err(invalid(
                "Select an ACP harness or command in the workflow or run options.",
            ));
        }
        Ok(args)
    }

    pub fn render(&self, j: &Journal, id: i64, role: &str, attempt: i64) -> Result<Value> {
        let item = j.issue_show(&json!({"id":id,"limit":1}))?;
        let mut issue = item["issue"].clone();
        let previous:Option<String>=j.db.query_row("SELECT output FROM todo_runs WHERE issue=? AND revision=? AND output IS NOT NULL ORDER BY run DESC LIMIT 1",
 params![id,issue["revision"].as_i64()],|r|r.get(0)).optional().map_err(failure)?;
        let description = format!(
            "{}\nInvestigation: {}\nProposal (revision {}): {}\nPrevious report: {}",
            item["events"][0]["note"].as_str().unwrap_or(""),
            item["latest"]["investigate"].as_str().unwrap_or(""),
            issue["revision"],
            item["latest"]["propose"].as_str().unwrap_or(""),
            previous.as_deref().unwrap_or("None")
        );
        issue["description"] = json!(description);
        issue["identifier"] = json!(format!("BM-{id}"));
        issue["labels"] = json!(j.labels(id)?);
        issue["dispatchable"] = json!(
            matches!(issue["state"].as_str(), Some("approved" | "in-progress"))
                && !j.blocked(id)?
        );
        issue["native_ref"] = json!({"id":id,"revision":issue["revision"]});
        issue["branch_name"] = Value::Null;
        issue["created_at"] = item["events"][0]["time_utc"].clone();
        issue["updated_at"] = json!(j
            .db
            .query_row(
                "SELECT datetime(updated_ms/1000,'unixepoch') FROM issues WHERE id=?",
                [id],
                |r| r.get::<_, String>(0)
            )
            .map_err(failure)?);
        issue["url"] = json!(format!("backmux todo show {id}"));
        let mut blockers = vec![];
        for dep in item["blocked_by"].as_array().unwrap() {
            let other = j.summary(dep.as_i64().unwrap())?;
            blockers
                .push(json!({"id":dep,"identifier":format!("BM-{dep}"),"state":other["state"]}));
        }
        issue["blocked_by"] = json!(blockers);
        let vars = liquid::to_object(
            &json!({"issue":issue,"role":role,"attempt":(attempt>0).then_some(attempt)}),
        )
        .map_err(|_| invalid("Invalid issue context."))?;
        let prompt = self
            .template
            .as_ref()
            .map_err(|_| problem("template_parse_error", "Invalid Liquid template or filter."))?
            .render(&vars)
            .map_err(|_| {
                problem(
                    "template_render_error",
                    "Cannot render workflow. Check the issue variables.",
                )
            })?;
        if prompt.trim().is_empty() || prompt.len() > 65536 {
            return Err(problem(
                "template_render_error",
                "Rendered prompt must contain 1 to 65536 bytes.",
            ));
        }
        Ok(
            json!({"workflow":self.source,"settings":self.limits,"hooks":self.hooks,"polling":{"interval_ms":self.interval_ms},"required_labels":self.tracker.required_labels,"active_states":self.tracker.active_states,"terminal_states":self.tracker.terminal_states,"prompt":prompt}),
        )
    }
}
