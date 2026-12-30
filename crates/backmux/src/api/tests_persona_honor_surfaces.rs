//! Surface contracts: retired verbs, operator governance, and free identity tools.
use super::*;
use crate::api::{CallerScope, Config};

fn config(store: &std::path::Path, operator: bool) -> Config {
    Config {
        store_dir: store.to_path_buf(),
        caller: CallerScope {
            operator,
            local_account: operator,
            cwd: Some(store.to_path_buf()),
            ..Default::default()
        },
        ..Default::default()
    }
}

#[test]
fn retired_actions_are_hidden_but_return_actionable_deprecation() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = config(dir.path(), false);
    let runner = Runner::new(&cfg, None);
    for method in [
        "persona.award",
        "persona.transfer",
        "persona.perk",
        "persona.economy",
    ] {
        assert!(!cfg.actions().any(|a| a["name"] == method));
        let reply = runner.persona(method, &json!({})).unwrap_err();
        assert_eq!(reply.body["error"]["code"], "deprecated_action");
    }
    assert!(!dir.path().join("personas").exists());
}

#[test]
fn untrusted_callers_cannot_govern_personas() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = config(dir.path(), false);
    let runner = Runner::new(&cfg, None);
    for method in [
        "persona.set_role",
        "persona.retire",
        "persona.consolidate",
        "persona.whammy",
    ] {
        let reply = runner.persona(method, &json!({"target":"nobody", "role":"supervisor", "from":"a", "into":"b", "reason":"regression"})).unwrap_err();
        assert_ne!(reply.body["status"], "ok");
    }
    assert!(!dir.path().join("personas").exists());
}

#[test]
fn rename_and_workspace_are_free_and_preserve_identity() {
    let dir = tempfile::tempdir().unwrap();
    let id = "ag_111111111111";
    {
        let store = PersonaStore::open(dir.path(), true).unwrap();
        store
            .create_persona(id, "before", "account:operator")
            .unwrap();
        store
            .create_persona("ag_222222222222", "taken_name", "account:operator")
            .unwrap();
    }
    let cfg = config(dir.path(), true);
    let runner = Runner::new(&cfg, None);
    let renamed = runner
        .persona("persona.rename", &json!({"target":id,"name":"after_name"}))
        .unwrap();
    assert_eq!(renamed.body["data"]["persona"]["persona_id"], id);
    assert_eq!(renamed.body["data"]["persona"]["total_coins"], 0);
    assert_eq!(
        renamed.body["data"]["persona"]["display_name"],
        "after_name"
    );
    for invalid in [
        "TAKEN_NAME",
        "../escape",
        "with space",
        "非ASCII",
        "help",
        "eightabc_short",
        "short_eightabc",
        "abc_1",
        "abc-def",
        "abc__def",
    ] {
        assert!(runner
            .persona("persona.rename", &json!({"target":id,"name":invalid}))
            .is_err());
    }
    let ws = runner
        .persona("persona.workspace", &json!({"target":id}))
        .unwrap();
    assert_eq!(ws.body["data"]["persona"]["total_coins"], 0);
    assert!(dir.path().join("workspaces").join(id).is_dir());
    assert_eq!(
        runner
            .persona("persona.workspace", &json!({"target":id}))
            .unwrap()
            .body["data"]["created"],
        false
    );
}

#[test]
fn renamed_display_names_use_exact_lowercase_two_word_boundaries() {
    for name in ["a_b", "abcdefg_hijklmn"] {
        assert!(crate::personas::perks::valid_custom_alias(name), "{name}");
    }
    for name in [
        "abcdefgh_ijklm",
        "abcde_fghijklm",
        "Upper_name",
        "abc_123",
        "abc-def",
        "abc__def",
        "a_b ",
        " a_b",
        "a_",
        "_b",
    ] {
        assert!(!crate::personas::perks::valid_custom_alias(name), "{name}");
    }
}
