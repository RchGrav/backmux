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

fn policy_item(name: &str, any: bool, all: bool, builtin: bool) -> PolicyPickerItem {
    PolicyPickerItem {
        name: name.into(),
        allows_any: any,
        allows_all: all,
        builtin,
    }
}

#[test]
fn permissions_picker_lists_builtin_and_custom_policies() {
    let mut p = ConfigPicker::permissions(
        &PolicyChoice::Ask,
        vec![
            policy_item("default", true, true, true),
            policy_item("strict", true, false, false),
            policy_item("system", true, true, true),
        ],
    );
    let rendered: Vec<String> = p.lines(10, 120).iter().map(ToString::to_string).collect();
    let joined = rendered.join("\n");
    assert!(joined.contains("Show permission requests"), "{joined}");
    assert!(joined.contains("Allow every tool call"), "{joined}");
    assert!(joined.contains("Default policy: auto-approve tool calls"), "{joined}");
    assert!(joined.contains("Policy ~/.config/backmux/policies/strict.txt"), "{joined}");
    assert!(joined.contains("Built-in policy: system administration"), "{joined}");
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
fn values_picker_supports_paging_group_jump_and_search() {
    let mut values = Vec::new();
    for i in 0..15 {
        values.push(OptionValue {
            value: format!("anthropic/claude-{i}"),
            name: format!("anthropic/claude-{i}"),
        });
    }
    for i in 0..10 {
        values.push(OptionValue {
            value: format!("venice/deepseek-{i}"),
            name: format!("venice/deepseek-{i}"),
        });
    }
    let opt = ConfigOptionSummary {
        id: "model".into(),
        name: "Model".into(),
        category: Some("model".into()),
        current_value: Some("anthropic/claude-0".into()),
        current_name: Some("anthropic/claude-0".into()),
        values,
        is_legacy_mode: false,
    };
    let mut p = ConfigPicker::for_option(opt);
    // PageDown jumps by 12
    assert_eq!(p.handle_key(KeyCode::PageDown), PickerChoice::Stay);
    assert_eq!(
        p.handle_key(KeyCode::Enter),
        PickerChoice::SetConfig {
            option_id: "model".into(),
            value: "anthropic/claude-12".into(),
            value_name: "anthropic/claude-12".into(),
        }
    );
    // ']' jumps straight to next provider group ("venice/")
    assert_eq!(p.handle_key(KeyCode::Char(']')), PickerChoice::Stay);
    assert_eq!(
        p.handle_key(KeyCode::Enter),
        PickerChoice::SetConfig {
            option_id: "model".into(),
            value: "venice/deepseek-0".into(),
            value_name: "venice/deepseek-0".into(),
        }
    );
    // '[' jumps back to start of previous group ("anthropic/claude-0")
    assert_eq!(p.handle_key(KeyCode::Char('[')), PickerChoice::Stay);
    assert_eq!(
        p.handle_key(KeyCode::Enter),
        PickerChoice::SetConfig {
            option_id: "model".into(),
            value: "anthropic/claude-0".into(),
            value_name: "anthropic/claude-0".into(),
        }
    );
    // '/' live search filters to matching model and selects it
    assert_eq!(p.handle_key(KeyCode::Char('/')), PickerChoice::Stay);
    for c in "deepseek-7".chars() {
        assert_eq!(p.handle_key(KeyCode::Char(c)), PickerChoice::Stay);
    }
    assert_eq!(
        p.handle_key(KeyCode::Enter),
        PickerChoice::SetConfig {
            option_id: "model".into(),
            value: "venice/deepseek-7".into(),
            value_name: "venice/deepseek-7".into(),
        }
    );
}
