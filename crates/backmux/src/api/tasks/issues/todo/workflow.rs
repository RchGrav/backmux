//! Symphony's YAML + Liquid contract with a Backmux tracker and ACP runners.
use super::*;
use serde::Deserialize;
use std::{fs::File, io::Read, os::unix::fs::OpenOptionsExt};

const DEFAULT: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../WORKFLOW.md"));

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    tracker: Option<Tracker>,
    agent: Limits,
    hooks: Hooks,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tracker {
    kind: String,
}
#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Limits {
    pub max_concurrent_agents: i64,
    pub max_attempts: i64,
    pub max_turns: i64,
    pub max_retry_backoff_ms: i64,
    pub stall_timeout_ms: i64,
    pub turn_timeout_ms: i64,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_concurrent_agents: 1,
            max_attempts: 2,
            max_turns: 3,
            max_retry_backoff_ms: 300000,
            stall_timeout_ms: 300000,
            turn_timeout_ms: 1800000,
        }
    }
}
#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Hooks {
    pub after_create: Option<String>,
    pub before_run: Option<String>,
    pub after_run: Option<String>,
    pub timeout_ms: u64,
}
impl Default for Hooks {
    fn default() -> Self {
        Self {
            after_create: None,
            before_run: None,
            after_run: None,
            timeout_ms: 60000,
        }
    }
}
impl Hooks {
    pub fn configured(&self) -> bool {
        self.after_create.is_some() || self.before_run.is_some() || self.after_run.is_some()
    }
}
pub(super) struct Flow {
    pub hooks: Hooks,
    pub limits: Limits,
    template: liquid::Template,
    source: String,
}

pub(super) fn load(root: &Path, x: &Value) -> Result<Flow> {
    let name = x["workflow"].as_str().unwrap_or("WORKFLOW.md");
    if !name.starts_with("WORKFLOW")
        || !name.ends_with(".md")
        || name.contains('/')
        || name.chars().any(char::is_control)
    {
        return Err(invalid(
            "Use a project file named WORKFLOW.md or WORKFLOW-<name>.md.",
        ));
    }
    let mut text = String::new();
    let mut source = name.to_owned();
    match File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(root.join(name))
    {
        Ok(file)
            if file
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() <= 65536) =>
        {
            file.take(65537)
                .read_to_string(&mut text)
                .map_err(|_| invalid("Cannot read the workflow."))?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && x.get("workflow").is_none() => {
            text = DEFAULT.into();
            source = "builtin:WORKFLOW.md".into()
        }
        _ => {
            return Err(invalid(
                "Use a readable, regular project workflow up to 64 KiB.",
            ))
        }
    }
    parse(&text, &source, x)
}
fn parse(text: &str, source: &str, x: &Value) -> Result<Flow> {
    let text = text.replace("\r\n", "\n");
    let (cfg, body) = if let Some(s) = text.strip_prefix("---\n") {
        let (yaml, body) = s
            .split_once("\n---\n")
            .ok_or_else(|| invalid("Close the workflow YAML with ---."))?;
        (
            serde_yaml_ng::from_str::<Settings>(yaml)
                .map_err(|_| invalid("Check the workflow YAML and supported settings."))?,
            body,
        )
    } else {
        (Settings::default(), text.as_str())
    };
    if cfg.tracker.is_some_and(|t| t.kind != "backmux") {
        return Err(invalid("Use the Backmux tracker."));
    }
    let mut l = cfg.agent;
    if let Some(j) = x["jobs"].as_i64() {
        l.max_concurrent_agents = j
    }
    if let Some(n) = x["max_attempts"].as_i64() {
        l.max_attempts = n
    }
    if let Some(n) = x["timeout_ms"].as_i64() {
        l.turn_timeout_ms = n
    }
    if !(100..=86400000).contains(&cfg.hooks.timeout_ms)
        || !(1..=16).contains(&l.max_concurrent_agents)
        || !(1..=20).contains(&l.max_attempts)
        || !(1..=20).contains(&l.max_turns)
        || [
            l.max_retry_backoff_ms,
            l.turn_timeout_ms,
            l.stall_timeout_ms,
        ]
        .iter()
        .any(|n| !(100..=86400000).contains(n))
        || body.trim().is_empty()
    {
        return Err(invalid(
            "Check the workflow body, concurrency, attempts, turns and time limits.",
        ));
    }
    let template = liquid::ParserBuilder::with_stdlib()
        .build()
        .and_then(|p| p.parse(body))
        .map_err(|_| invalid("Invalid workflow template or unknown filter."))?;
    Ok(Flow {
        limits: l,
        hooks: cfg.hooks,
        template,
        source: source.into(),
    })
}
impl Flow {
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
        issue["labels"] = json!([]);
        issue["url"] = json!(format!("backmux todo show {id}"));
        issue["blocked_by"] = item["blocked_by"].clone();
        let vars = liquid::to_object(
            &json!({"issue":issue,"role":role,"attempt":(attempt>0).then_some(attempt)}),
        )
        .map_err(|_| invalid("Invalid issue context."))?;
        let prompt = self
            .template
            .render(&vars)
            .map_err(|_| invalid("Cannot render workflow. Check the issue variables."))?;
        if prompt.trim().is_empty() || prompt.len() > 65536 {
            return Err(invalid("Rendered prompt must contain 1 to 65536 bytes."));
        }
        Ok(
            json!({"workflow":self.source,"settings":self.limits,"hooks":self.hooks,"prompt":prompt}),
        )
    }
}
