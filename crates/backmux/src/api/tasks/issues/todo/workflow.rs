//! Backmux Todo workflow settings.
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
    tracker: Option<Tracker>,
    agent: Limits,
    hooks: Hooks,
    workspace: Workspace,
    worker: Worker,
    polling: Polling,
    acp: Acp,
    runner: Option<pool::RunnerKind>,
    pool: Vec<pool::PoolEntry>,
    review: review_lane::ReviewConfig,
}
#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct Worker {
    pub ssh_hosts: Vec<String>,
    pub max_concurrent_agents_per_host: Option<usize>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Workspace {
    root: Option<String>,
}
#[derive(Deserialize)]
#[serde(default)]
struct Polling {
    interval_ms: u64,
}
impl Default for Polling {
    fn default() -> Self {
        Self { interval_ms: 30000 }
    }
}
#[derive(Deserialize, Default, Clone, serde::Serialize)]
#[serde(default)]
pub(super) struct Acp {
    pub harness: Option<String>,
    pub codex_config: Option<BTreeMap<String, Value>>,
    pub command: Option<Vec<String>>,
    pub read_timeout_ms: Option<u64>,
    turn_timeout_ms: Option<i64>,
    stall_timeout_ms: Option<i64>,
}
#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(default)]
pub(super) struct Tracker {
    kind: String,
    provider: BTreeMap<String, Value>,
    required_labels: Vec<String>,
    active_states: Vec<String>,
    pub terminal_states: Vec<String>,
}
impl Default for Tracker {
    fn default() -> Self {
        Self {
            kind: "backmux".into(),
            provider: BTreeMap::new(),
            required_labels: vec![],
            active_states: ["todo", "in progress", "agent review", "merging", "rework"]
                .map(String::from)
                .to_vec(),
            terminal_states: ["done", "closed", "duplicate", "cancelled", "canceled"]
                .map(String::from)
                .to_vec(),
        }
    }
}
// Before the supervisor claims an approved revision it remains a manual
// issue. Apply the same workflow routes and capacity limits as a new ticket.
pub(super) fn queue_state(state: &str) -> &str {
    if state == "approved" { "Todo" } else { state }
}

impl Tracker {
    pub fn terminal(&self, state: &str) -> bool {
        self.terminal_states
            .iter()
            .any(|s| s.eq_ignore_ascii_case(state.trim()))
    }
    pub fn dispatchable(&self, j: &Journal, id: i64, state: &str) -> Result<bool> {
        if state != "approved" && !j.ticket(id)? {
            return Ok(false);
        }
        if let Some(assignee) = self.provider.get("assignee").and_then(Value::as_str) {
            if j.summary(id)?["assignee"] != assignee {
                return Ok(false);
            }
        }
        if queue_state(state).eq_ignore_ascii_case("Todo") {
            // Follow a manual duplicate to its original. A manual issue can
            // close as wont-fix, which is not a native ticket state.
            let mut stmt = j.db.prepare(
                "WITH RECURSIVE deps(id) AS (
                    SELECT requires FROM issue_dependencies WHERE issue=?
                    UNION SELECT duplicate_of FROM issues i JOIN deps ON i.id=deps.id
                          WHERE duplicate_of IS NOT NULL
                 ) SELECT i.state,t.issue IS NOT NULL FROM deps d JOIN issues i ON d.id=i.id
                   LEFT JOIN todo_tickets t ON i.id=t.issue"
            ).map_err(failure)?;
            let mut rows = stmt.query([id]).map_err(failure)?;
            while let Some(row) = rows.next().map_err(failure)? {
                let dep: String = row.get(0).map_err(failure)?;
                let ticket: bool = row.get(1).map_err(failure)?;
                let closed = if ticket {
                    self.terminal(&dep)
                } else {
                    matches!(dep.as_str(), "closed" | "duplicate" | "wont-fix")
                };
                if !closed {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
    pub fn active(&self, state: &str) -> bool {
        self.active_states
            .iter()
            .any(|s| s.eq_ignore_ascii_case(state.trim()))
            && !self.terminal(state)
    }
    pub fn routes(&self, j: &Journal, id: i64, state: &str) -> Result<bool> {
        if !self.active(queue_state(state)) || !self.dispatchable(j, id, state)? {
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
    pub max_turns: i64,
    pub max_retry_backoff_ms: i64,
    pub stall_timeout_ms: i64,
    pub turn_timeout_ms: i64,
    pub max_concurrent_agents_by_state: BTreeMap<String, Value>,
}
impl Limits {
    pub fn backoff(&self, attempt: i64) -> i64 {
        10000_i64
            .saturating_mul(1_i64 << attempt.saturating_sub(1).clamp(0, 50))
            .min(self.max_retry_backoff_ms)
    }
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_concurrent_agents: 10,
            max_turns: 20,
            max_retry_backoff_ms: 300000,
            stall_timeout_ms: 300000,
            turn_timeout_ms: 3600000,
            max_concurrent_agents_by_state: BTreeMap::new(),
        }
    }
}
#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(default)]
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
    pub worker: Worker,
    pub remote_root: String,
    pub watch_dir: PathBuf,
    pub watch_file: Option<PathBuf>,
    pub interval_ms: u64,
    pub acp: Acp,
    pub runner: pool::RunnerKind,
    pub pool: Vec<pool::PoolEntry>,
    pub review: review_lane::ReviewConfig,
    template: std::result::Result<liquid::Template, ()>,
    source: String,
    integration_branch: String,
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
        let home = std::env::home_dir().ok_or_else(bad)?;
        home.canonicalize()
            .unwrap_or(home)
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
pub(super) fn cwd(r: &Runner<'_>, p: &Project) -> PathBuf {
    r.config
        .caller
        .cwd
        .clone()
        .or_else(|| std::env::current_dir().ok())
        .and_then(|v| v.canonicalize().ok())
        .filter(|dir| dir.starts_with(&p.root))
        .unwrap_or_else(|| p.root.clone())
}
pub(super) fn load(root: &Path, cwd: &Path, x: &Value) -> Result<Flow> {
    load_with(root, cwd, x, true)
}
pub(super) fn load_tracker(root: &Path, cwd: &Path) -> Result<Tracker> {
    load_with(root, cwd, &json!({}), false).map(|f| f.tracker)
}
fn load_with(root: &Path, cwd: &Path, x: &Value, compile_template: bool) -> Result<Flow> {
    let branch = Project::integration_branch(root).map_err(invalid)?;
    let name = match x["workflow"].as_str() {
        Some(explicit) => explicit,
        None if cwd.join(".backmux/workflow.md").is_file() => ".backmux/workflow.md",
        None => "WORKFLOW.md",
    };
    if name == "builtin" {
        return parse(DEFAULT, "builtin", root, x, branch, compile_template);
    }
    if name.chars().any(char::is_control) {
        return Err(invalid("Select a Markdown workflow file."));
    }
    let missing = || {
        problem(
            "missing_workflow_file",
            "Workflow missing. Run backmux todo init or select a workflow.",
        )
    };
    let path = cwd.join(name);
    let dir = path
        .parent()
        .ok_or_else(missing)?
        .canonicalize()
        .map_err(|_| missing())?;
    let mut text = String::new();
    let mut f = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
        .map_err(|_| missing())?;
    if !f.metadata().is_ok_and(|m| m.is_file()) {
        return Err(invalid("Use a regular workflow file."));
    }
    f.read_to_string(&mut text)
        .map_err(|_| invalid("Cannot read workflow."))?;
    parse(&text, name, &dir, x, branch, compile_template)
}
fn parse(
    text: &str,
    source: &str,
    dir: &Path,
    x: &Value,
    branch: Option<String>,
    compile_template: bool,
) -> Result<Flow> {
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
        if raw.get("tracker").and_then(|t| t.get("kind")).is_none() {
            return Err(problem(
                "missing_tracker_kind",
                "Set tracker.kind to backmux.",
            ));
        }
        (
            serde_yaml_ng::from_value::<Settings>(raw).map_err(|_| bad())?,
            body,
        )
    } else {
        (Settings::default(), text.as_str())
    };
    // Keep the remote's default checkout when a project has no explicit base.
    if let Some(script) = &mut cfg.hooks.after_create {
        *script = script.replace("{{ integration_branch }}", branch.as_deref().unwrap_or(""));
    }
    let esc = cfg.review.normalized_escalation_state()?;
    cfg.review.escalation_state = esc.into();
    let mut tracker = cfg
        .tracker
        .ok_or_else(|| problem("missing_tracker_kind", "Set tracker.kind to backmux."))?;
    if tracker.kind != "backmux" {
        return Err(problem(
            "unsupported_tracker_kind",
            "Use the Backmux tracker.",
        ));
    }
    for names in [
        &mut tracker.active_states,
        &mut tracker.terminal_states,
        &mut tracker.required_labels,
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
    if let Some(n) = x["timeout_ms"].as_i64().or(cfg.acp.turn_timeout_ms) {
        l.turn_timeout_ms = n;
    }
    if let Some(n) = cfg.acp.stall_timeout_ms {
        l.stall_timeout_ms = n;
    }
    if cfg.polling.interval_ms == 0
        || cfg.hooks.timeout_ms == 0
        || cfg.acp.read_timeout_ms == Some(0)
        || l.max_concurrent_agents < 1
        || l.max_turns < 1
        || l.max_retry_backoff_ms < 1
        || l.turn_timeout_ms < 1
    {
        return Err(bad());
    }
    if cfg.worker.max_concurrent_agents_per_host == Some(0)
        || cfg
            .worker
            .ssh_hosts
            .iter()
            .any(|s| s.trim().is_empty() || s.starts_with('-') || s.chars().any(char::is_control))
        || cfg.pool.iter().any(|e| {
            e.host
                .as_deref()
                .is_some_and(|s| s.trim().is_empty() || s.starts_with('-') || s.chars().any(char::is_control))
                || e.remote_root
                    .as_deref()
                    .is_some_and(|s| s.trim().is_empty() || s.chars().any(char::is_control))
                || e.remote_repo
                    .as_deref()
                    .is_some_and(|s| s.trim().is_empty() || s.chars().any(char::is_control))
        })
    {
        return Err(bad());
    }
    let remote_root = cfg
        .workspace
        .root
        .clone()
        .unwrap_or_else(|| "/tmp/symphony_workspaces".into());
    let root = if cfg.worker.ssh_hosts.is_empty() {
        cfg.workspace
            .root
            .as_deref()
            .map(|s| expand(dir, s))
            .transpose()?
    } else {
        None
    };
    let body = if body.trim().is_empty() {
        "You are working on an issue from the configured tracker.\n\nIdentifier: {{ issue.identifier }}\nTitle: {{ issue.title }}\n\nBody:\n{% if issue.description %}\n{{ issue.description }}\n{% else %}\nNo description provided.\n{% endif %}"
    } else {
        body.trim()
    };
    let template = if compile_template {
        liquid::ParserBuilder::with_stdlib()
            .build()
            .and_then(|p| p.parse(body))
            .map_err(|_| ())
    } else {
        Err(())
    };
    Ok(Flow {
        limits: l,
        hooks: cfg.hooks,
        tracker,
        root,
        worker: cfg.worker,
        remote_root,
        watch_dir: dir.into(),
        watch_file: (source != "builtin").then(|| {
            Path::new(source)
                .file_name()
                .map_or_else(|| dir.join(source), |f| dir.join(f))
        }),
        interval_ms: cfg.polling.interval_ms,
        acp: cfg.acp,
        runner: cfg.runner.unwrap_or(pool::RunnerKind::Native),
        pool: cfg.pool,
        review: cfg.review,
        template,
        source: source.into(),
        integration_branch: branch.unwrap_or_else(|| "main".into()),
    })
}
impl Flow {
    pub fn uses_native_only(&self) -> bool {
        if !self.pool.is_empty() {
            return self
                .pool
                .iter()
                .all(|e| e.effective_runner(self.runner) == pool::RunnerKind::Native);
        }
        self.runner == pool::RunnerKind::Native
    }

    pub fn all_remote_hosts(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        for host in &self.worker.ssh_hosts {
            let pair = (host.clone(), self.remote_root.clone());
            if !out.contains(&pair) {
                out.push(pair);
            }
        }
        for entry in &self.pool {
            if let Some(host) = &entry.host {
                let root = entry
                    .remote_root
                    .clone()
                    .unwrap_or_else(|| self.remote_root.clone());
                let pair = (host.clone(), root);
                if !out.contains(&pair) {
                    out.push(pair);
                }
            }
        }
        out
    }

    pub fn bindings(&self, x: &Value) -> Result<Value> {
        let mut args = x.clone();
        let acp = serde_json::to_value(&self.acp).map_err(|_| invalid("Invalid ACP adapter."))?;
        {
            let (key, cmd) = ("harness", "command");
            if x.get(key).is_none() && x.get(cmd).is_none() {
                if !acp[key].is_null() {
                    args[key] = acp[key].clone();
                }
                if !acp[cmd].is_null() {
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
                return Err(invalid("Use one ACP harness or one command array."));
            }
        }
        if args.get("command").is_none() && args.get("harness").is_none() {
            args["harness"] = json!("codex-acp");
        }
        Ok(args)
    }

    pub fn render(&self, j: &Journal, id: i64, attempt: i64) -> Result<Value> {
        let sdir = j.db.path().filter(|p| !p.is_empty()).and_then(|p| Path::new(p).parent()?.parent()).map(Path::to_path_buf);
        self.render_issue_with_store(j.normalized(id, &self.tracker)?, attempt, sdir.as_deref())
    }
    pub fn render_issue(&self, issue: Value, attempt: i64) -> Result<Value> {
        self.render_issue_with_store(issue, attempt, None)
    }
    pub(crate) fn render_issue_with_store(&self, issue: Value, attempt: i64, store_dir: Option<&Path>) -> Result<Value> {
        let vars =
            liquid::to_object(&json!({"issue":issue,"attempt":(attempt>0).then_some(attempt),"integration_branch":self.integration_branch}))
                .map_err(|_| invalid("Invalid issue context."))?;
        let mut prompt = self
            .template
            .as_ref()
            .map_err(|_| problem("template_parse_error", "Invalid Liquid template or filter."))?
            .render(&vars)
            .map_err(|_| problem("template_render_error", "Cannot render workflow. Check the issue variables."))?;
        if prompt.trim().is_empty() {
            return Err(problem("template_render_error", "The rendered prompt is empty."));
        }
        if let Some(b) = crate::personas::briefing::workflow_briefing_for_assignee(store_dir, &self.watch_dir, issue["assignee"].as_str()) {
            prompt = format!("{b}\n{prompt}");
        }
        Ok(
            json!({"workflow":self.source,"issue":issue,"settings":self.limits,"acp":self.acp,"worker":{"ssh_hosts":self.worker.ssh_hosts,"max_concurrent_agents_per_host":self.worker.max_concurrent_agents_per_host},"hooks":self.hooks,"polling":{"interval_ms":self.interval_ms},"required_labels":self.tracker.required_labels,"active_states":self.tracker.active_states,"terminal_states":self.tracker.terminal_states,"prompt":prompt}),
        )
    }
}
