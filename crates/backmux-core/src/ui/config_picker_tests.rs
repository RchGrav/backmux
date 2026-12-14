//! Unit tests for `ConfigPicker` (`/model`, `/mode`, `/options`, `/permissions`).

use crossterm::event::KeyCode;

use super::config_picker::{ConfigPicker, PickerChoice, PolicyChoice, PolicyPickerItem};
use super::session_config::{ConfigOptionSummary, OptionValue};

fn sample_option() -> ConfigOptionSummary {
    ConfigOptionSummary {
        id: "model".into(),
        name: "Model".into(),
        category: Some("model".into()),
        current_value: Some("opus".into()),
        current_name: Some("opus".into()),
        values: vec![
            OptionValue { value: "opus".into(), name: "opus".into() },
            OptionValue { value: "sonnet".into(), name: "sonnet".into() },
        ],
        is_legacy_mode: false,
    }
}

#[test]
fn option_picker_navigates_and_selects() {
    let mut p = ConfigPicker::for_option(sample_option());
    assert_eq!(p.handle_key(KeyCode::Down), PickerChoice::Stay);
    assert_eq!(
        p.handle_key(KeyCode::Enter),
        PickerChoice::SetConfig {
            option_id: "model".into(),
            value: "sonnet".into(),
            value_name: "sonnet".into(),
            legacy_mode: false,
        }
    );
}

#[test]
fn all_options_drills_in_and_esc_returns() {
    let mut p = ConfigPicker::all_options(vec![sample_option()]);
    assert_eq!(p.handle_key(KeyCode::Enter), PickerChoice::Stay);
    assert_eq!(p.handle_key(KeyCode::Esc), PickerChoice::Stay);
    assert_eq!(p.handle_key(KeyCode::Esc), PickerChoice::Close);
}

fn policy_item(name: &str, any: bool, all: bool, sandbox_off: bool) -> PolicyPickerItem {
    PolicyPickerItem {
        name: name.into(),
        allows_any: any,
        allows_all: all,
        sandbox_off,
        builtin: false,
    }
}

#[test]
fn permissions_picker_is_honest_when_unsandboxed() {
    let mut p = ConfigPicker::permissions(
        &PolicyChoice::Ask,
        Some(false),
        vec![
            policy_item("default", true, true, false),
            policy_item("strict", true, false, false),
            policy_item("system", true, true, true),
        ],
    );
    let rendered: Vec<String> = p.lines(10, 120).iter().map(ToString::to_string).collect();
    let joined = rendered.join("\n");
    assert!(
        !joined.contains("Default sandbox"),
        "must not imply sandbox on unsandboxed agent: {joined}"
    );
    assert!(joined.contains("this agent is not sandboxed"), "{joined}");
    assert!(joined.contains("Not sandboxed: all allow rules ask instead"), "{joined}");
    assert!(joined.contains("Not sandboxed: allow rules ask instead"), "{joined}");
    assert!(
        joined.contains("Not sandboxed, as this policy sets: every tool call allowed"),
        "a sandbox-off policy keeps allow: {joined}"
    );
    assert_eq!(p.handle_key(KeyCode::Down), PickerChoice::Stay);
    assert_eq!(p.handle_key(KeyCode::Enter), PickerChoice::SetPolicy(PolicyChoice::AllowAll));
    assert_eq!(p.handle_key(KeyCode::Down), PickerChoice::Stay);
    assert_eq!(
        p.handle_key(KeyCode::Enter),
        PickerChoice::SetPolicy(PolicyChoice::Named("default".into()))
    );
}

#[test]
fn long_option_names_align_detail_column_dynamically() {
    let opt = ConfigOptionSummary {
        id: "model".into(),
        name: "Model".into(),
        category: Some("model".into()),
        current_value: Some("opus".into()),
        current_name: Some("Opus".into()),
        values: vec![
            OptionValue { value: "opus".into(), name: "Opus".into() },
            OptionValue {
                value: "gemini-pro-orchestrator-neon".into(),
                name: "Orchestrator (Neon)".into(),
            },
            OptionValue {
                value: "gemini-2.5-pro-exp".into(),
                name: "Gemini 2.5 Pro Experimental".into(),
            },
        ],
        is_legacy_mode: false,
    };
    let picker = ConfigPicker::for_option(opt);
    let lines: Vec<String> = picker.lines(10, 120).iter().map(ToString::to_string).collect();
    let char_col = |s: &str, needle: &str| s[..s.find(needle).unwrap()].chars().count();
    let col1 = char_col(&lines[1], "opus");
    let col2 = char_col(&lines[2], "gemini-pro-orchestrator-neon");
    let col3 = char_col(&lines[3], "gemini-2.5-pro-exp");
    assert_eq!(col1, col2, "rows misaligned:\n{}", lines.join("\n"));
    assert_eq!(col2, col3, "rows misaligned:\n{}", lines.join("\n"));

    let narrow: Vec<String> = picker.lines(10, 44).iter().map(ToString::to_string).collect();
    assert_eq!(char_col(&narrow[1], "opus"), char_col(&narrow[2], "gemini-pro"));
    assert_eq!(char_col(&narrow[2], "gemini-pro"), char_col(&narrow[3], "gemini-2.5"));
    assert!(narrow[3].contains('…'), "expected ellipsis on narrow width: {}", narrow[3]);
}

#[test]
fn missing_sandbox_metadata_is_unknown() {
    let picker = ConfigPicker::permissions(&PolicyChoice::Ask, None, vec![]);
    let lines: Vec<_> = picker.lines(10, 120).iter().map(ToString::to_string).collect();
    assert!(lines.join(" ").contains("Sandbox status unknown"));
}
