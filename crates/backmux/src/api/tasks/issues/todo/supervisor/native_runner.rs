//! Native CLI PTY runner for `backmux todo` (`runner: native`).
//!
//! Launches real harness CLIs (`agy`, `claude`, `codex`, `gemini`, or custom
//! `command`) directly inside managed Backmux PTY sessions, injects the
//! rendered ticket prompt via `<workspace>/.backmux-prompt.md` and environment
//! variables, tracks `.pinot` recording identity (`recording:<proc_id>`), waits
//! on event-driven process exit (`wait`), and reads optional quota/usage reports
//! from `<workspace>/.backmux-quota.json`.
use super::*;
use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;

pub(super) const PROMPT_FILE: &str = ".backmux-prompt.md";
pub(super) const QUOTA_FILE: &str = ".backmux-quota.json";

fn write_prompt_file(workspace: &Path, text: &str) -> Result<PathBuf> {
    let path = workspace.join(PROMPT_FILE);
    let tmp = workspace.join(format!(".backmux-prompt.{}.tmp", std::process::id()));
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| error(format!("Cannot write prompt file: {e}")))?;
    f.write_all(text.as_bytes())
        .and_then(|()| f.sync_all())
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            error(format!("Cannot persist prompt file: {e}"))
        })?;
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        error(format!("Cannot finalize prompt file: {e}"))
    })?;
    Ok(path)
}

fn default_argv(harness: &str, prompt_file: &Path) -> Vec<String> {
    let pf = prompt_file.display().to_string();
    match harness {
        "claude" | "claude-code" => vec!["claude".into(), "-p".into(), pf],
        "codex" | "codex-acp" => vec!["codex".into(), "exec".into(), pf],
        "gemini" => vec!["gemini".into(), "-p".into(), pf],
        "agy" | "antigravity" => vec![
            "agy".into(),
            "--dangerously-skip-permissions".into(),
            "-p".into(),
            format!("Read every instruction in {pf} and execute the task completely."),
        ],
        other => vec![other.into(), pf],
    }
}

fn substitute(tpl: &str, vars: &BTreeMap<&str, String>) -> String {
    let mut out = tpl.to_string();
    for (k, v) in vars {
        out = out.replace(&format!("{{{k}}}"), v);
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_argv_with_extra(
    plan: &Value,
    harness: &str,
    issue_id: i64,
    role: &str,
    workspace: &Path,
    prompt_file: &Path,
    extra_args: &[String],
    mcp_config: Option<&Path>,
) -> Vec<String> {
    let mut vars = BTreeMap::new();
    vars.insert("prompt_file", prompt_file.display().to_string());
    vars.insert("issue_id", issue_id.to_string());
    vars.insert("role", role.to_string());
    vars.insert("workspace", workspace.display().to_string());
    vars.insert("harness", harness.to_string());
    if let Some(cfg) = mcp_config {
        vars.insert("mcp_config", cfg.display().to_string());
    }
    if let Some(arr) = plan["command"].as_array() {
        arr.iter()
            .filter_map(|v| v.as_str().map(|s| substitute(s, &vars)))
            .collect()
    } else {
        let mut argv = default_argv(harness, prompt_file);
        if !extra_args.is_empty() && !argv.is_empty() {
            argv.splice(1..1, extra_args.iter().cloned());
        }
        argv
    }
}

pub(super) fn build_argv_with_mcp(
    plan: &Value,
    harness: &str,
    issue_id: i64,
    role: &str,
    workspace: &Path,
    prompt_file: &Path,
    inj: Option<&crate::mcp::inject::McpInjection>,
) -> Vec<String> {
    let extra = inj.map_or(&[][..], |i| i.extra_args.as_slice());
    let cfg = inj.map(|i| i.config_path.as_path());
    build_argv_with_extra(plan, harness, issue_id, role, workspace, prompt_file, extra, cfg)
}

/// Build remote argv and env without touching the local filesystem or leaking local host paths.
pub(super) fn prepare_remote_launch(
    plan: &Value,
    harness: &str,
    agent_name: &str,
    issue_id: i64,
    role: &str,
    remote_workspace: &Path,
    remote_host: &str,
) -> (Vec<String>, serde_json::Map<String, Value>) {
    let prompt_file = remote_workspace.join(PROMPT_FILE);
    let quota_file = remote_workspace.join(QUOTA_FILE);
    let base_argv = build_argv(plan, harness, issue_id, role, remote_workspace, &prompt_file);
    let (extra_args, mcp_env) = crate::mcp::inject::prepare_remote(
        harness,
        "backmux",
        Some(agent_name),
        None,
        &base_argv,
    );
    let mut env_map = serde_json::Map::new();
    env_map.insert("BACKMUX_PROJECT_ROOT".into(), json!(remote_workspace));
    env_map.insert("BACKMUX_TODO_ID".into(), json!(issue_id.to_string()));
    env_map.insert("BACKMUX_TODO_ROLE".into(), json!(role));
    env_map.insert("BACKMUX_TODO_HARNESS".into(), json!(agent_name));
    env_map.insert("BACKMUX_TODO_HOST".into(), json!(remote_host));
    env_map.insert("BACKMUX_TODO_PROMPT_FILE".into(), json!(prompt_file));
    env_map.insert("BACKMUX_TODO_QUOTA_FILE".into(), json!(quota_file));
    if let Some(target) = plan["review_target"].as_str() {
        env_map.insert("BACKMUX_TODO_REVIEW_TARGET".into(), json!(target));
    }
    if let Some(extra) = plan["env"].as_object() {
        for (k, v) in extra {
            if let Some(s) = v.as_str() {
                env_map.insert(k.clone(), json!(s));
            }
        }
    }
    for (k, v) in mcp_env {
        env_map.entry(k).or_insert_with(|| Value::String(v));
    }
    let argv = build_argv_with_extra(
        plan,
        harness,
        issue_id,
        role,
        remote_workspace,
        &prompt_file,
        &extra_args,
        None,
    );
    (argv, env_map)
}

pub(super) fn build_argv(
    plan: &Value,
    harness: &str,
    issue_id: i64,
    role: &str,
    workspace: &Path,
    prompt_file: &Path,
) -> Vec<String> {
    build_argv_with_mcp(plan, harness, issue_id, role, workspace, prompt_file, None)
}

pub(super) fn compose_role_prompt(
    role: &str,
    id: i64,
    review_target: Option<&str>,
    base_prompt: &str,
) -> String {
    match role {
        "supervisor_review" => {
            let target = review_target.unwrap_or("previous implementation");
            format!(
                "[Supervisor Review]\nReview the diff, verification evidence, and architectural alignment for BM-{id} (implemented by {target}).\nVerify compliance with `AGENTS.md`, every specification linked under `# Authoritative specifications`, and `make lint`; send rule or spec violations to Rework.\nAdvance passing work to Merging, send findings to Rework, or escalate to Human Review.\n\n{base_prompt}"
            )
        }
        "review" => {
            let target = review_target.unwrap_or("previous implementation");
            format!(
                "[Autonomous Agent Review]\nReview the diff, tests, and Feature-Retention Checklist for BM-{id} (implemented by {target}).\nVerify compliance with `AGENTS.md`, every specification linked under `# Authoritative specifications`, and `make lint`; send rule or spec violations to Rework.\nAdvance passing work to Merging or send findings to Rework.\n\n{base_prompt}"
            )
        }
        _ => format!(
            "[Repository Rules & Specifications]\nBefore planning or modifying code, read and follow `AGENTS.md` (plus any directory-scoped `AGENTS.md` such as `crates/libth/AGENTS.md`) and every specification linked under `# Authoritative specifications`, and pass `make lint` (when present) before leaving In Progress.\n\n{base_prompt}"
        ),
    }
}

/// Launch a native CLI process in a managed Backmux PTY, link its `.pinot`
/// recording identity onto `todo_runs.session`, and arm an event-driven exit wait.
pub(super) fn launch(live: &mut Live, c: &Context, wake: &Notification) -> Result<()> {
    live.check(c)?;
    let rendered = live
        .flow
        .render_issue(live.claim.issue.clone(), live.claim.attempt)?;
    let base_prompt = live
        .host
        .masker
        .mask_str(rendered["prompt"].as_str().unwrap_or(""));
    let prompt = compose_role_prompt(
        &live.claim.role,
        live.claim.id,
        live.claim.plan["review_target"].as_str(),
        &base_prompt,
    );

    let agent_name = live.claim.plan["agent_name"]
        .as_str()
        .or_else(|| live.claim.plan["harness"].as_str())
        .unwrap_or("native")
        .to_string();
    let harness = live.claim.plan["harness"]
        .as_str()
        .unwrap_or(agent_name.as_str())
        .to_string();
    let proc_name = format!("todo-{}-{}", live.claim.id, live.claim.run);

    let launch_args = if let Some(remote) = &live.remote {
        let mut files = BTreeMap::new();
        files.insert(PROMPT_FILE.to_string(), prompt.clone());
        remote.stage_files(&files, &[QUOTA_FILE])?;
        let (argv, env_map) = prepare_remote_launch(
            &live.claim.plan,
            &harness,
            &agent_name,
            live.claim.id,
            &live.claim.role,
            &live.claim.workspace,
            &remote.host,
        );
        remote::native_launch_plan(
            &remote.host,
            &live.claim.workspace,
            &env_map,
            &argv,
            &c.project.root,
            &proc_name,
        )?
    } else {
        workspace::validate(c.path, &live.claim.workspace)?;
        skills::deploy(&live.claim.workspace, &c.skills)?;
        let prompt_file = write_prompt_file(&live.claim.workspace, &prompt)?;
        let quota_file = live.claim.workspace.join(QUOTA_FILE);
        let _ = std::fs::remove_file(&quota_file);
        let base_argv = build_argv(
            &live.claim.plan,
            &harness,
            live.claim.id,
            &live.claim.role,
            &live.claim.workspace,
            &prompt_file,
        );
        let mut env_map = serde_json::Map::new();
        env_map.insert("BACKMUX_PROJECT_ROOT".into(), json!(c.project.root));
        env_map.insert("BACKMUX_TODO_ID".into(), json!(live.claim.id.to_string()));
        env_map.insert("BACKMUX_TODO_ROLE".into(), json!(live.claim.role));
        env_map.insert("BACKMUX_TODO_HARNESS".into(), json!(agent_name));
        env_map.insert("BACKMUX_TODO_PROMPT_FILE".into(), json!(prompt_file));
        env_map.insert("BACKMUX_TODO_QUOTA_FILE".into(), json!(quota_file));
        if let Some(target) = live.claim.plan["review_target"].as_str() {
            env_map.insert("BACKMUX_TODO_REVIEW_TARGET".into(), json!(target));
        }
        if let Some(extra) = live.claim.plan["env"].as_object() {
            for (k, v) in extra {
                if let Some(s) = v.as_str() {
                    env_map.insert(k.clone(), json!(s));
                }
            }
        }
        let inj = crate::mcp::inject::prepare_native_launch(
            &mut env_map,
            &harness,
            &live.host.config.store_dir,
            &live.host.config.backmux_bin,
            &agent_name,
            &base_argv,
        );
        let argv = build_argv_with_mcp(
            &live.claim.plan,
            &harness,
            live.claim.id,
            &live.claim.role,
            &live.claim.workspace,
            &prompt_file,
            inj.as_ref(),
        );
        json!({
            "mode": "pty",
            "argv": argv,
            "name": proc_name,
            "cwd": live.claim.workspace,
            "cols": 120,
            "rows": 40,
            "env": Value::Object(env_map),
        })
    };

    let receipt = call(&mut live.host, "process.launch", launch_args)?;
    live.execution = receipt["execution"].clone();
    let run_id = live.claim.run;
    // Drop the journal lock before `live.record` / `wait` reopen or yield control.
    {
        let j = open(c.path, false)?;
        j.execution_started(run_id, c.actor, &live.execution)?;
        // Link `.pinot` recording identity so `BM-10` `todo.replay` works on native runs.
        let proc_id = live.execution["process"]
            .as_str()
            .or_else(|| receipt["process"].as_str())
            .unwrap_or("");
        if !proc_id.is_empty() {
            j.session_started(run_id, c.actor, Some(&format!("recording:{proc_id}")))?;
        }
        j.run_prompt(run_id, &prompt)?;
    }
    live.record(c, "turn", &live.execution, Some(&prompt))?;
    live.turn += 1;

    live.host.background_timeout =
        Some(Duration::from_millis(live.limits.turn_timeout_ms as u64) + Duration::from_secs(5));
    let wait = call(
        &mut live.host,
        "wait",
        json!({
            "target": live.execution,
            "when": {"exit": true, "timeout_ms": live.limits.turn_timeout_ms}
        }),
    )?;
    live.listen(wake, &wait)
}

/// Read optional `<workspace>/.backmux-quota.json` emitted by a native CLI run
/// and update `todo_quota` / `todo_usage`. Returns `true` if quota was exhausted.
fn ingest_quota_file(c: &Context, live: &Live) -> bool {
    let raw = if let Some(remote) = &live.remote {
        match remote.read_file(QUOTA_FILE) {
            Ok(Some(text)) => text.into_bytes(),
            _ => return false,
        }
    } else {
        let path = live.claim.workspace.join(QUOTA_FILE);
        let Ok(bytes) = std::fs::read(&path) else {
            return false;
        };
        bytes
    };
    let Ok(val) = serde_json::from_slice::<Value>(&raw) else {
        return false;
    };
    let agent = live.claim.plan["agent_name"]
        .as_str()
        .or_else(|| live.claim.plan["harness"].as_str())
        .unwrap_or("native");
    let remaining = val["remaining"].as_i64();
    let exhausted = val["exhausted"].as_bool().unwrap_or(false) || remaining == Some(0);
    let q = pool::QuotaRow {
        remaining,
        quota_limit: val["quota_limit"].as_i64(),
        context_headroom: val["context_headroom"].as_i64(),
        reset_at_ms: val["reset_at_ms"].as_i64(),
        exhausted,
    };
    if let Ok(j) = open(c.path, false) {
        let _ = pool::record_quota(&j, agent, &q);
        let input = val["input_tokens"].as_i64();
        let output = val["output_tokens"].as_i64();
        let total = val["total_tokens"]
            .as_i64()
            .or_else(|| Some(input?.saturating_add(output?)));
        if input.is_some() || output.is_some() || total.is_some() {
            let _ = j.db.execute(
                "INSERT INTO todo_usage(run,input,output,total,used,capacity,limits,changed_ms)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
                 ON CONFLICT(run) DO UPDATE SET
                   input=coalesce(excluded.input,input),
                   output=coalesce(excluded.output,output),
                   total=coalesce(excluded.total,total),
                   used=coalesce(excluded.used,used),
                   capacity=coalesce(excluded.capacity,capacity),
                   changed_ms=excluded.changed_ms",
                params![
                    live.claim.run,
                    input,
                    output,
                    total,
                    val["context_used"].as_i64(),
                    val["context_size"].as_i64(),
                    val.get("rate_limits").map(Value::to_string),
                    now(),
                ],
            );
        }
    }
    exhausted
}

/// Handle process exit for a native CLI PTY run.
pub(super) fn handle_exit(
    live: &mut Live,
    c: &Context,
    result: &Value,
) -> Result<Option<String>> {
    let exhausted = ingest_quota_file(c, live);
    let code = result["data"]["exit_code"].as_i64();
    if result["status"] == "ok" && code == Some(0) && !exhausted {
        live.recorded(c, "ok", "native cli exit 0")?;
        return Ok(Some("native cli completed".into()));
    }
    if exhausted {
        let agent = live.claim.plan["agent_name"]
            .as_str()
            .or_else(|| live.claim.plan["harness"].as_str())
            .unwrap_or("native");
        return Err(error(format!(
            "Harness '{agent}' quota exhausted; failing over to alternate pool capacity."
        )));
    }
    let reason = result["error"]["message"]
        .as_str()
        .map(String::from)
        .unwrap_or_else(|| format!("Native CLI exited with code {}.", code.unwrap_or(-1)));
    Err(error(reason))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splices_mcp_extra_args_and_substitutes_mcp_config() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        let pf = ws.join(PROMPT_FILE);
        let plan_default = json!({});

        let mut env = serde_json::Map::new();
        let base_claude = build_argv(&plan_default, "claude", 7, "implementation", ws, &pf);
        let inj_claude = crate::mcp::inject::prepare_native_launch(
            &mut env,
            "claude",
            ws,
            "/bin/backmux",
            "claude-worker",
            &base_claude,
        )
        .unwrap();
        let argv_claude = build_argv_with_mcp(
            &plan_default,
            "claude",
            7,
            "implementation",
            ws,
            &pf,
            Some(&inj_claude),
        );
        assert_eq!(argv_claude[0], "claude");
        assert_eq!(argv_claude[1], "--mcp-config");
        assert_eq!(argv_claude[2], inj_claude.config_path.display().to_string());
        assert_eq!(argv_claude[3], "-p");

        let mut env_codex = serde_json::Map::new();
        let base_codex = build_argv(&plan_default, "codex", 8, "implementation", ws, &pf);
        let inj_codex = crate::mcp::inject::prepare_native_launch(
            &mut env_codex,
            "codex",
            ws,
            "/bin/backmux",
            "codex-worker",
            &base_codex,
        )
        .unwrap();
        let argv_codex = build_argv_with_mcp(
            &plan_default,
            "codex",
            8,
            "implementation",
            ws,
            &pf,
            Some(&inj_codex),
        );
        assert_eq!(argv_codex[0], "codex");
        assert_eq!(argv_codex[1], "-c");
        assert!(argv_codex[2].contains("mcp_servers.backmux.command="));

        let plan_cmd = json!({
            "command": ["claude", "--mcp-config", "{mcp_config}", "-p", "{prompt_file}"]
        });
        let argv_cmd = build_argv_with_mcp(
            &plan_cmd,
            "claude",
            9,
            "implementation",
            ws,
            &pf,
            Some(&inj_claude),
        );
        assert_eq!(
            argv_cmd,
            vec![
                "claude".to_string(),
                "--mcp-config".to_string(),
                inj_claude.config_path.display().to_string(),
                "-p".to_string(),
                pf.display().to_string(),
            ]
        );

        let argv_agy = build_argv(&plan_default, "agy", 10, "implementation", ws, &pf);
        assert_eq!(argv_agy[0], "agy");
        assert!(argv_agy.contains(&"-p".to_string()));
        assert!(!argv_agy.contains(&"--prompt-file".to_string()));
        assert!(argv_agy.last().unwrap().contains(&pf.display().to_string()));
    }

    #[test]
    fn remote_launch_leaks_zero_local_paths() {
        let remote_ws = Path::new("/srv/pi-work/BM-42");
        let plan = json!({"review_target": "pi-worker"});
        let (argv, env) = prepare_remote_launch(
            &plan,
            "codex",
            "mac-rev",
            42,
            "review",
            remote_ws,
            "pi-host",
        );
        assert_eq!(env["BACKMUX_PROJECT_ROOT"], json!("/srv/pi-work/BM-42"));
        assert_eq!(env["BACKMUX_TODO_HOST"], json!("pi-host"));
        assert_eq!(env["BACKMUX_TODO_PROMPT_FILE"], json!("/srv/pi-work/BM-42/.backmux-prompt.md"));
        assert_eq!(env["BACKMUX_MCP_BIN"], json!("backmux"));
        assert!(!env.contains_key("BACKMUX_MCP_CONFIG"));
        assert!(!env.contains_key("OPENCODE_CONFIG"));
        assert!(argv.iter().any(|a| a.contains("mcp_servers.backmux.command=\"backmux\"")));
        assert!(!argv.iter().any(|a| a.contains("--mcp-config")));
    }

    #[test]
    fn role_prompts_enforce_agents_md_specs_and_lint() {
        for (role, tag) in [
            ("implementation", "[Repository Rules & Specifications]"),
            ("review", "[Autonomous Agent Review]"),
            ("supervisor_review", "[Supervisor Review]"),
        ] {
            let p = compose_role_prompt(role, 7, Some("worker"), "Do task.");
            assert!(p.contains(tag), "{role}: {p}");
            assert!(p.contains("AGENTS.md"), "{role}: {p}");
            assert!(p.contains("# Authoritative specifications"), "{role}: {p}");
            assert!(p.contains("make lint"), "{role}: {p}");
            assert!(p.ends_with("Do task."), "{role}: {p}");
        }
    }
}
