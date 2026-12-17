use super::*;

#[test]
fn glm_uses_the_local_chat_endpoint_and_session_token() {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = Command::new("glm-acp-agent");
    let id = "glm-acp-agent";
    assert!(supported(id));
    assert!(verified_proxy(id));
    setup(
        &mut cmd,
        id,
        "http://127.0.0.1:1234",
        "test-token",
        dir.path(),
    )
    .unwrap();
    let env = |name: &str| {
        cmd.get_envs()
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| value?.to_str())
    };
    assert_eq!(env("ACP_GLM_BASE_URL"), Some("http://127.0.0.1:1234/v1"));
    assert_eq!(env("ACP_GLM_MODEL"), Some("bmux"));
    assert_eq!(env("ACP_GLM_AVAILABLE_MODELS"), Some("bmux"));
    assert_eq!(env("Z_AI_API_KEY"), Some("test-token"));
    assert_eq!(env("OPENAI_API_KEY"), None);
    assert_eq!(env("HOME"), None);
}

#[test]
fn routed_claude_keeps_permission_checks_and_preserves_home() {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = Command::new("claude-acp");
    setup(
        &mut cmd,
        "claude-acp",
        "http://127.0.0.1:4321",
        "tok",
        dir.path(),
    )
    .unwrap();
    let env = |name: &str| {
        cmd.get_envs()
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| value?.to_str())
    };
    assert_eq!(env("HOME"), None);
    assert_eq!(env("XDG_STATE_HOME"), None);
    assert_eq!(env("ANTHROPIC_BASE_URL"), Some("http://127.0.0.1:4321"));
    assert_eq!(
        env("CLAUDE_CONFIG_DIR"),
        Some(dir.path().join(".claude").to_str().unwrap())
    );
    let settings: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join(".claude/settings.json")).unwrap(),
    )
    .unwrap();
    assert!(settings.get("permissions").is_none());
}

#[test]
fn cline_pins_the_local_provider_for_acp_and_chat() {
    let dir = tempfile::tempdir().unwrap();
    assert!(verified_proxy("cline"));
    let mut cmd = Command::new("cline");
    setup(
        &mut cmd,
        "cline",
        "http://127.0.0.1:4321",
        "local-token",
        dir.path(),
    )
    .unwrap();
    let env = |name: &str| {
        cmd.get_envs()
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| value?.to_str())
    };
    assert_eq!(env("HOME"), dir.path().to_str());
    assert_eq!(env("CLINE_PROVIDER"), Some("openai-compatible"));
    assert_eq!(env("CLINE_API_KEY"), Some("local-token"));
    let path = dir.path().join(".cline/data/settings/providers.json");
    let file: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let provider = &file["providers"]["openai-compatible"];
    assert_eq!(file["lastUsedProvider"].as_str(), env("CLINE_PROVIDER"));
    assert_eq!(provider["settings"]["baseUrl"], "http://127.0.0.1:4321/v1");
    assert_eq!(
        provider["settings"]["apiKey"].as_str(),
        env("CLINE_API_KEY")
    );
    assert_eq!(provider["settings"]["model"].as_str(), env("CLINE_MODEL"));
    assert!(
        crate::acp::records::parse_rfc3339_ms(provider["updatedAt"].as_str().unwrap()).is_some()
    );
}

#[test]
fn routed_gemini_isolates_home_while_preserving_xdg_state() {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = Command::new("gemini");
    setup(
        &mut cmd,
        "gemini",
        "http://127.0.0.1:4321",
        "tok",
        dir.path(),
    )
    .unwrap();
    let env = |name: &str| {
        cmd.get_envs()
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| value?.to_str())
    };
    assert_eq!(env("HOME"), Some(dir.path().to_str().unwrap()));
    if std::env::var_os("XDG_STATE_HOME").is_none() {
        assert!(env("XDG_STATE_HOME").is_some());
    }
}

fn setting<'a>(cmd: &'a Command, name: &str) -> Option<&'a str> {
    cmd.get_envs()
        .find(|(key, _)| *key == name)
        .and_then(|(_, value)| value?.to_str())
}

#[test]
fn copilot_and_dirac_select_the_local_chat_provider() {
    for (id, prefix, provider, model) in [
        (
            "github-copilot-cli",
            "COPILOT_PROVIDER",
            "COPILOT_PROVIDER_TYPE",
            "COPILOT_MODEL",
        ),
        ("dirac", "DIRAC", "DIRAC_PROVIDER", "DIRAC_MODEL"),
    ] {
        let home = tempfile::tempdir().unwrap();
        let mut cmd = Command::new(id);
        assert!(supported(id));
        setup(
            &mut cmd,
            id,
            "http://127.0.0.1:4321",
            "local-token",
            home.path(),
        )
        .unwrap();
        assert_eq!(setting(&cmd, "HOME"), home.path().to_str());
        assert_eq!(setting(&cmd, provider), Some("openai"));
        assert_eq!(setting(&cmd, model), Some("gpt-4o-mini"));
        assert_eq!(
            setting(&cmd, &format!("{prefix}_API_KEY")),
            Some("local-token")
        );
        assert_eq!(
            setting(&cmd, &format!("{prefix}_BASE_URL")),
            Some("http://127.0.0.1:4321/v1")
        );
        assert_eq!(setting(&cmd, "OPENAI_API_KEY"), None);
    }
}

#[test]
fn kimi_code_uses_a_private_model_definition_and_a_local_token_from_the_environment() {
    let home = tempfile::tempdir().unwrap();
    let mut cmd = Command::new("kimi");
    assert!(supported("kimi-code"));
    setup(
        &mut cmd,
        "kimi-code",
        "http://127.0.0.1:4321",
        "local-token",
        home.path(),
    )
    .unwrap();
    let root = home.path().join(".kimi-code");
    assert_eq!(setting(&cmd, "KIMI_CODE_HOME"), root.to_str());
    assert_eq!(setting(&cmd, "BACKMUX_LOCAL_KEY"), Some("local-token"));
    assert_eq!(setting(&cmd, "KIMI_CONFIG_FILE"), None);
    let text = std::fs::read_to_string(root.join("config.toml")).unwrap();
    assert!(text.contains("default_model = \"bmux\""));
    assert!(text.contains("[models.bmux]"));
    assert!(text.contains("base_url = \"http://127.0.0.1:4321/v1\""));
    assert!(text.contains("api_key_env = \"BACKMUX_LOCAL_KEY\""));
    assert!(!text.contains("local-token"));
}

#[test]
fn cline_uses_the_session_specific_mcp_command_and_no_provider_credentials() {
    use crate::acp::protocol::backmux_mcp_server_config_with_role;
    let acp =
        backmux_mcp_server_config_with_role("/path with spaces/backmux", "abc123", Some("worker"));
    let settings: serde_json::Value = serde_json::from_str(&cline_settings(&acp)).unwrap();
    let local = &settings["mcpServers"]["backmux"];
    assert_eq!(local["command"], acp.command);
    assert_eq!(
        local["args"],
        json!(["mcp", "--session", "abc123", "--control"])
    );
    assert_eq!(local["env"], json!({"BACKMUX_ROLE":"worker"}));
    let test = crate::bmux::test_sandbox::mcp_server();
    let settings: serde_json::Value = serde_json::from_str(&cline_settings(&test)).unwrap();
    let sandbox = &settings["mcpServers"]["backmux"];
    assert_eq!(sandbox["command"], "/tools/backmux");
    assert_eq!(sandbox["args"], json!(["mcp", "--control"]));
    assert_eq!(sandbox["env"], json!({}));
}

#[test]
fn only_claude_receives_the_selected_anthropic_model_family() {
    let model = "anthropic/claude-haiku-4.5";
    assert_eq!(
        claude_model("claude-acp", model).as_deref(),
        Some("claude-haiku-4-5")
    );
    assert_eq!(
        claude_model("claude", "claude-haiku-4-5").as_deref(),
        Some("claude-haiku-4-5")
    );
    assert_eq!(claude_model("claude-acp", "openai/gpt-4o-mini"), None);
    assert_eq!(claude_model("opencode", model), None);
    assert_eq!(
        claude_model("claude-acp", "anthropic/claude-haiku-4.5:batch"),
        None
    );
}

#[test]
fn chat_adapters_use_per_launch_settings_and_local_credentials() {
    for (id, path) in [
        ("mistral-vibe", ".vibe/config.toml"),
        ("crow-cli", ".agents/crow/config.yaml"),
        ("autohand", ".autohand/config.json"),
    ] {
        let home = tempfile::tempdir().unwrap();
        let mut cmd = Command::new(id);
        setup(
            &mut cmd,
            id,
            "http://127.0.0.1:4321",
            "local-token",
            home.path(),
        )
        .unwrap();
        assert!(supported(id));
        let config = std::fs::read_to_string(home.path().join(path)).unwrap();
        assert!(config.contains("http://127.0.0.1:4321/v1"));
        assert!(config.contains("gpt-4o-mini"));
        if id == "mistral-vibe" {
            assert_eq!(
                setting(&cmd, "VIBE_HOME"),
                home.path().join(".vibe").to_str()
            );
            assert!(config.contains("active_model = \"bmux\""));
        } else {
            assert_eq!(setting(&cmd, "HOME"), home.path().to_str());
        }
        if id == "autohand" {
            let cfg: serde_json::Value = serde_json::from_str(&config).unwrap();
            assert_eq!(cfg["provider"], "openai");
            assert_eq!(cfg["openai"]["apiKey"], "local-token");
        } else {
            assert_eq!(setting(&cmd, "BACKMUX_LOCAL_KEY"), Some("local-token"));
            assert!(!config.contains("local-token"));
            if id == "crow-cli" {
                assert!(config.contains("api_key: ${BACKMUX_LOCAL_KEY}"));
            }
        }
    }
}

#[test]
fn minion_resolves_its_named_model_and_default_to_the_same_local_provider() {
    assert!(verified_proxy("minion-code"));
    let home = tempfile::tempdir().unwrap();
    let mut cmd = Command::new("minion-code");
    setup(
        &mut cmd,
        "minion-code",
        "http://127.0.0.1:4321",
        "local-token",
        home.path(),
    )
    .unwrap();
    let load = |file: &str| -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(home.path().join(".minion").join(file)).unwrap())
            .unwrap()
    };
    let cfg = load("config.yaml");
    let selected = load("minion-code.json");
    let model = selected["model"].as_str().unwrap();
    assert_eq!(cfg["models"]["default"], cfg["models"][model]);
    assert_eq!(cfg["llm"], cfg["models"][model]);
    assert_eq!(cfg["llm"]["base_url"], "http://127.0.0.1:4321/v1");
    assert_eq!(
        cfg["llm"]["api_key"].as_str(),
        setting(&cmd, "OPENAI_API_KEY")
    );
    assert!(selected.get("skip_permissions").is_none());
    assert_eq!(setting(&cmd, "HOME"), home.path().to_str());
}

#[test]
fn routed_env_filter_strips_llm_keys_and_preserves_user_tool_keys() {
    for stripped in [
        "BMUX_SESSION_TOKEN",
        "BACKMUX_LOCAL_KEY",
        "OPENAI_API_KEY",
        "OPENAI_BASE_URL",
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_BASE_URL",
        "OPENROUTER_API_KEY",
        "VENICE_API_KEY",
        "GEMINI_API_KEY",
        "GOOGLE_GEMINI_BASE_URL",
        "Z_AI_API_KEY",
        "ACP_GLM_BASE_URL",
        "COPILOT_PROVIDER_API_KEY",
        "CLINE_API_KEY",
        "OPENAI_HOST",
    ] {
        assert!(is_routed_llm_env_var(stripped), "should strip {stripped}");
    }
    for kept in [
        "GITHUB_API_KEY",
        "BRAVE_API_KEY",
        "STRIPE_API_KEY",
        "SENTRY_AUTH_TOKEN",
        "NPM_AUTH_TOKEN",
        "UNRELATED_TOOL_API_KEY",
        "CUSTOM_SERVICE_BASE_URL",
        "HOME",
        "PATH",
    ] {
        assert!(!is_routed_llm_env_var(kept), "must preserve {kept}");
    }
}
