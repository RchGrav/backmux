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
        &plan, "codex", "mac-rev", 42, "review", remote_ws, "pi-host",
    );
    assert_eq!(env["BACKMUX_PROJECT_ROOT"], json!("/srv/pi-work/BM-42"));
    assert_eq!(env["BACKMUX_TODO_HOST"], json!("pi-host"));
    assert_eq!(
        env["BACKMUX_TODO_PROMPT_FILE"],
        json!("/srv/pi-work/BM-42/.backmux-prompt.md")
    );
    assert_eq!(env["BACKMUX_MCP_BIN"], json!("backmux"));
    assert!(!env.contains_key("BACKMUX_MCP_CONFIG"));
    assert!(!env.contains_key("OPENCODE_CONFIG"));
    assert!(argv
        .iter()
        .any(|a| a.contains("mcp_servers.backmux.command=\"backmux\"")));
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

#[test]
fn selected_model_and_effort_reach_native_and_remote_launches() {
    let dir = tempfile::tempdir().unwrap();
    let plan = json!({"target_model": "gpt-selected", "reasoning_effort": "high", "persona_id": "ag_stable"});
    let argv = build_argv(
        &plan,
        "codex",
        1,
        "implementation",
        dir.path(),
        &dir.path().join(PROMPT_FILE),
    );
    assert_eq!(
        &argv[..6],
        [
            "codex",
            "exec",
            "--model",
            "gpt-selected",
            "-c",
            "model_reasoning_effort=\"high\""
        ]
    );
    let (remote_argv, env) = prepare_remote_launch(
        &plan,
        "codex",
        "worker",
        1,
        "implementation",
        Path::new("/remote/work"),
        "remote",
    );
    assert!(remote_argv.iter().any(|arg| arg == "gpt-selected"));
    assert_eq!(env["BACKMUX_PERSONA_ID"], "ag_stable");
    assert_eq!(env["BACKMUX_REASONING_EFFORT"], "high");
    let google = build_argv(
        &json!({"target_model": "gemini-selected", "reasoning_effort": "low"}),
        "agy",
        1,
        "implementation",
        dir.path(),
        &dir.path().join(PROMPT_FILE),
    );
    assert_eq!(
        &google[1..5],
        ["--model", "gemini-selected", "--effort", "low"]
    );
}

#[test]
fn custom_commands_can_explicitly_place_routing_options() {
    let dir = tempfile::tempdir().unwrap();
    let plan = json!({"target_model": "custom-model", "reasoning_effort": "high", "persona_id": "stable", "command": ["custom", "--model", "{target_model}", "--effort", "{reasoning_effort}", "{persona_id}"]});
    let argv = build_argv(
        &plan,
        "custom",
        1,
        "implementation",
        dir.path(),
        &dir.path().join(PROMPT_FILE),
    );
    assert_eq!(
        argv,
        [
            "custom",
            "--model",
            "custom-model",
            "--effort",
            "high",
            "stable"
        ]
    );
}
