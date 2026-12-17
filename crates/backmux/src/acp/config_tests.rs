//! Session option lookup and request encoding.
use super::*;
use serde_json::json;

fn sample() -> ConfigOptions {
    let mut c = ConfigOptions::default();
    c.replace(Some(&json!([
        {"id": "model", "name": "Model", "category": "model", "currentValue": "opus-4",
         "options": [{"group": "g", "name": "Anthropic", "options": [
             {"value": "opus-4", "name": "opus"}, {"value": "sonnet-4", "name": "sonnet"}]}]},
        {"id": "effort", "name": "Thinking", "category": "thought_level", "currentValue": "high",
         "options": [{"value": "low", "name": "low"}, {"value": "high", "name": "high"}]},
        {"id": "mode", "name": "Mode", "category": "mode", "currentValue": "plan",
         "options": [{"value": "default", "name": "Default"}, {"value": "plan", "name": "Plan"}]}
    ])));
    c
}

#[test]
fn names_current_values_by_category_through_groups() {
    let c = sample();
    assert_eq!(c.current_name("model").as_deref(), Some("opus"));
    assert_eq!(c.current_name("thought_level").as_deref(), Some("high"));
    assert_eq!(c.current_name("speed"), None);
}

#[test]
fn next_mode_wraps_and_set_current_moves_it() {
    let mut c = sample();
    let (id, next) = c.next_value("mode").unwrap();
    assert_eq!((id.as_str(), next.value.as_str()), ("mode", "default"));
    c.set_current("mode", "default");
    assert_eq!(c.next_value("mode").unwrap().1.name, "Plan");
    assert_eq!(c.current_name_of("mode").as_deref(), Some("Default"));
    assert_eq!(c.option_name("mode"), "Mode");
    assert_eq!(c.next_value("speed"), None);
}

#[test]
fn lists_finds_and_matches_values_by_value_or_display_name() {
    let c = sample();
    assert_eq!(c.list().len(), 3);
    let eff = c.find("thought_level").unwrap();
    assert_eq!(eff.id, "effort");
    let (_, m1) = c.match_value("model", "SONNET").unwrap();
    assert_eq!(m1.value, "sonnet-4");
    let (_, m2) = c.match_value("model", "opus-4").unwrap();
    assert_eq!(m2.name, "opus");
    assert!(c.match_value("model", "nope").is_none());
}

#[test]
fn synthesizes_legacy_v1_modes_when_config_options_omits_mode() {
    let mut c = ConfigOptions::default();
    c.replace_from_result(&json!({
        "configOptions": [
            {"id": "model", "name": "Model", "category": "model", "currentValue": "opus",
             "options": [{"value": "opus", "name": "opus"}]}
        ],
        "modes": {
            "currentModeId": "ask",
            "availableModes": [
                {"id": "ask", "name": "Ask"},
                {"id": "code", "name": "Code"}
            ]
        }
    }));
    let mode = c.find("mode").unwrap();
    assert!(mode.is_legacy_mode);
    assert!(c.is_legacy_mode("mode"));
    assert_eq!(mode.current_name.as_deref(), Some("Ask"));
    let (_, next) = c.next_value("mode").unwrap();
    assert_eq!(next.value, "code");
}

#[test]
fn synthesizes_legacy_models_when_config_options_omits_model() {
    let mut c = ConfigOptions::default();
    c.replace_from_result(&json!({
        "models": {
            "currentModelId": "claude-sonnet-4",
            "availableModels": [
                {"modelId": "claude-sonnet-4", "name": "Claude Sonnet 4"},
                {"modelId": "claude-opus-4", "name": "Claude Opus 4"}
            ]
        }
    }));
    let model = c.find("model").unwrap();
    assert!(c.is_legacy_model("model"));
    assert_eq!(model.current_name.as_deref(), Some("Claude Sonnet 4"));
    let (_, matched) = c.match_value("model", "Claude Opus 4").unwrap();
    assert_eq!(matched.value, "claude-opus-4");
}

#[test]
fn a_boolean_and_a_grouped_model_use_their_actual_option_ids_and_value_types() {
    let mut opts = ConfigOptions::default();
    opts.replace_from_result(&json!({"configOptions":[
        {"configId":"engine","type":"select","name":"Engine","category":"model","currentValue":"one",
         "options":[{"groupId":"test","options":[{"value":"one","name":"First"},{"value":"two","name":"Second"}]}]},
        {"configId":"cache","type":"boolean","name":"Cache","currentValue":false}
    ]}));
    assert_eq!(opts.list().len(), 2);
    assert_eq!(opts.current_name_of("cache").as_deref(), Some("Off"));
    assert_eq!(
        opts.request("s", 2, "model", &json!("Second")).unwrap(),
        (
            "session/set_config_option",
            json!({"sessionId":"s","type":"id","configId":"engine","value":"two"})
        )
    );
    for value in [json!(true), json!("On"), json!("true")] {
        assert_eq!(
            opts.request("s", 2, "cache", &value).unwrap().1,
            json!({"sessionId":"s","type":"boolean","configId":"cache","value":true})
        );
    }
    assert!(opts.request("s", 2, "cache", &json!(1)).is_err());
    assert_eq!(
        opts.request("s", 1, "model", &json!("one"))
            .unwrap()
            .1
            .get("type"),
        None
    );
    opts.replace_from_result(&json!({"sessionId":"fresh"}));
    assert!(opts.list().is_empty());
}

#[test]
fn legacy_models_do_not_override_declared_options() {
    let mut cfg = ConfigOptions::default();
    let mut session =
        json!({"models":{"currentModelId":"x","availableModels":[{"modelId":"x","name":"A"}]}});
    cfg.replace_from_result(&session);
    assert_eq!(
        cfg.request("s", 1, "model", &json!("A")).unwrap(),
        ("session/set_model", json!({"sessionId":"s","modelId":"x"}))
    );
    session["configOptions"] =
        json!([{"id":"engine","category":"model","options":[{"value":"y","name":"A"}]}]);
    cfg.replace_from_result(&session);
    assert_eq!(
        cfg.request("s", 1, "model", &json!("A")).unwrap(),
        (
            "session/set_config_option",
            json!({"sessionId":"s","configId":"engine","value":"y"})
        )
    );
}
