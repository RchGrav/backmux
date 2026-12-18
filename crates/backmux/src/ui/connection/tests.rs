use super::*;
use crate::acp::registry::{AgentAvailability, InstallSource};
use crate::vault::Vault;
use crossterm::event::KeyCode::{Char, Enter, Esc};
use serde_json::json;

fn agent() -> AgentEntry {
    AgentEntry {
        agent: serde_json::from_value(json!({"id":"opencode","name":"OpenCode"})).unwrap(),
        availability: AgentAvailability::Installed {
            source: InstallSource::ApprovedPackage,
            argv: vec![],
            env: vec![],
            registry_changed: false,
        },
    }
}

fn unverified_agent() -> AgentEntry {
    AgentEntry {
        agent: serde_json::from_value(json!({"id":"amp-acp","name":"Amp"})).unwrap(),
        availability: AgentAvailability::Installed {
            source: InstallSource::ApprovedPackage,
            argv: vec![],
            env: vec![],
            registry_changed: false,
        },
    }
}

fn browser(store: &Path) -> Browser {
    let ep = Endpoint {
        catalog_variable: None,
        id: "team".into(),
        name: "Team".into(),
        base: "http://127.0.0.1:8765/v1".into(),
        credential: Some("team".into()),
        responses: false,
        messages: false,
    };
    ep.configure(store).unwrap();
    let mut browser = Browser::default();
    browser.init(Some(store), store);
    browser.route = Some(Route {
        provider: ep.id,
        model: "test-model".into(),
        ..Default::default()
    });
    browser.review(None);
    browser
}

fn lines(browser: &Browser, w: usize, h: usize) -> Vec<String> {
    browser
        .review_lines(Some(&agent()), w, h)
        .iter()
        .map(ToString::to_string)
        .collect()
}

#[test]
fn review_uses_the_effective_credential_and_checks_before_live_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let mut b = browser(dir.path());
    b.key(Enter, Some(&agent()), None);
    assert_eq!(b.confirm, None);
    assert!(b.note.contains("Key missing"));
    let mut vault = Vault::open(dir.path().join("vault")).unwrap();
    vault.set("team", "private-team-credential").unwrap();
    vault.set("custom", "private-custom-credential").unwrap();
    b.review(None);
    let text = lines(&b, 64, 16).join("\n");
    assert!(
        text.contains("Custom key · default") && !text.contains("private-"),
        "{text}"
    );
    b.change_key();
    assert_eq!(
        b.route.as_ref().unwrap().credential.as_deref(),
        Some("custom")
    );
    b.change_key();
    assert_eq!(b.route.as_ref().unwrap().credential, None);
    b.key(Enter, Some(&agent()), None);
    assert_eq!(b.confirm, Some('c'));
    vault.remove("team").unwrap();
    assert!(matches!(
        b.key(Char('y'), Some(&agent()), None),
        Some(PickerAction::Stay)
    ));
    assert_eq!(b.confirm, None);
    assert!(b.note.contains("Key missing"));
}

#[test]
fn unverified_proxy_harness_blocks_routed_launch_with_clear_guidance() {
    let dir = tempfile::tempdir().unwrap();
    let mut b = browser(dir.path());
    b.key(Enter, Some(&unverified_agent()), None);
    assert_eq!(b.confirm, None);
    assert!(
        b.note.contains("Direct") && b.note.contains("Amp"),
        "expected Direct-only guidance, got: {}",
        b.note
    );
}

#[test]
fn removing_a_provider_never_substitutes_a_different_saved_key() {
    let dir = tempfile::tempdir().unwrap();
    let mut b = browser(dir.path());
    b.providers.retain(|ep| ep.id != "team");
    b.review(None);
    assert_eq!(b.page, Page::Providers);
    assert!(b.note.contains("missing"));
    assert_eq!(b.route.as_ref().unwrap().provider, "team");
}

#[test]
fn test_budget_applies_on_enter_and_escape_discards_the_draft() {
    let dir = tempfile::tempdir().unwrap();
    let mut b = browser(dir.path());
    let original = b.budget.clone();
    for k in [Char('b'), KeyCode::Delete, Char('-'), Char('1'), Enter] {
        b.key(k, Some(&agent()), None);
    }
    assert_eq!(b.page, Page::Budget);
    assert!(b.note.contains("positive"));
    b.key(Esc, Some(&agent()), None);
    assert_eq!(b.budget, original);
    for k in [Char('b'), KeyCode::Delete, Char('2'), Enter] {
        b.key(k, Some(&agent()), None);
    }
    assert_eq!(b.budget, "2");
    assert_eq!(b.page, Page::Review);
}

#[test]
fn review_clicks_follow_the_rendered_controls_through_resize_and_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let mut b = browser(dir.path());
    for (w, h) in [(80, 16), (44, 13), (42, 13), (41, 13), (35, 11), (29, 8)] {
        let rows = lines(&b, w, h);
        assert_eq!(rows.len(), h);
        for (row, text) in rows.iter().enumerate() {
            assert!(
                crate::ui::input_wrap::display_width(text) <= w,
                "{w} {text}"
            );
            for (action, key) in [("Enter Connect", Enter), ("Esc", Esc), ("k Key", Char('k'))] {
                if let Some(x) = text.find(action) {
                    assert_eq!(b.review_key_at(row, x), Some(key), "{w} {text}");
                }
            }
        }
        assert!(rows.iter().any(|s| s.contains("Esc")));
    }
    b.confirm = Some('c');
    for w in [80, 44, 29, 18] {
        let rows = lines(&b, w, 12);
        let x = rows[11].find("Esc").unwrap();
        assert_eq!(b.review_key_at(11, x - 1), None);
        assert_eq!(b.review_key_at(11, x), Some(Esc));
        assert_eq!(b.review_key_at(11, 1), Some(Char('y')));
        assert_eq!(b.review_key_at(1, 4), None);
    }
}

#[test]
fn native_provider_uses_the_agent_launch_even_with_a_saved_route() {
    use crate::acp::probe::{Account, AccountReport, AccountState};
    let dir = tempfile::tempdir().unwrap();
    let mut b = browser(dir.path());
    let e = agent();
    b.key(Char('P'), Some(&e), None);
    assert_eq!(b.index, 0);
    b.account = Some(AccountReport {
        state: AccountState::Authenticated,
        accounts: vec![Account {label: "Team plan".into(), active: Some(true), description: Some("OAuth token".into()), kind: None, plan: None}],
        ..Default::default()
    });
    let rows = b.lines(&[&e], 0, 80, 14);
    assert!(rows[1].to_string().contains("Native · Signed in"));
    assert!(rows.iter().any(|r|r.to_string().contains("Active · Team plan · OAuth token")));
    assert!(rows.iter().any(|r| r.to_string().contains(&b.providers[0].name)));
    assert!(rows.iter().any(|r| r.to_string().contains(&b.providers[1].name)));
    assert!(b.key(Enter, Some(&e), None).is_none());
    assert!(b.agents());
    assert_eq!(b.route.as_ref().unwrap().provider, "team");
}

#[test]
fn review_confirmation_shows_one_clear_launch_summary_before_paid_inference() {
    let dir = tempfile::tempdir().unwrap();
    let mut b = browser(dir.path());
    b.confirm = Some('c');
    let text = lines(&b, 80, 14).join("\n");
    assert!(
        text.contains("Review provider launch")
            && text.contains("Launch OpenCode via team (test-model) · provider charges apply"),
        "{text}"
    );
}

#[test]
fn advertised_signin_precedes_proxies_and_selects_by_id() {
    use crate::acp::probe::{AccountReport, AuthMethodInfo};
    let dir = tempfile::tempdir().unwrap();
    let mut b = browser(dir.path());
    let e = agent();
    b.key(Char('P'), Some(&e), None);
    b.account = Some(AccountReport {
        choices: vec![AuthMethodInfo {
            id: "custom-id".into(), name: "Browser login".into(), kind: "agent".into(),
            args: vec![], env: vec![],
        }],
        ..Default::default()
    });
    let rows = b.lines(&[&e], 0, 44, 14);
    assert!(rows[2].to_string().contains("Browser login"));
    b.key(KeyCode::Down, Some(&e), None);
    assert!(matches!(b.key(Enter, Some(&e), None),
        Some(PickerAction::Login(id, method, _)) if id == "opencode" && method == "custom-id"));
}

#[test]
fn direct_keys_filter_by_client_variable_and_hide_unrecognized_names() {
    use crate::acp::{probe::AccountReport,provider_setup::Binding,provider_keys::by_name};
    let dir=tempfile::tempdir().unwrap();
    let mut vault=Vault::open(dir.path().join("vault")).unwrap();
    vault.set("openrouter","legacy-12345").unwrap();
    vault.set("OPENROUTER_API_KEY","second-67890").unwrap();
    vault.set("venice","another-34567").unwrap();
    vault.set("private-name","unknown-00000").unwrap();
    let mut b=browser(dir.path());
    let mut e=agent();
    e.agent.id="cline".into();
    b.key(Char('P'),Some(&e),None);
    b.account=Some(AccountReport{bindings:["openrouter","anthropic-api-key","gemini-api-key"].map(|name|{ let mut b=Binding{key:by_name(name).unwrap().into(),slot:None}; if name=="gemini-api-key" {b.key.provider="gemini".into()} b }).to_vec(),..Default::default()});
    let labels=||b.choices().into_iter().map(|r|r.0).collect::<Vec<_>>();
    assert!(labels()[..2].iter().all(|s|s.starts_with("OpenRouter · Saved")));
    assert!(labels().iter().any(|s|s.contains("Anthropic · Add key")));
    assert!(labels().iter().all(|s|!s.contains("Venice")));
    let audit=b.inventory().join(" ");
    assert!(audit.contains("*12345") && audit.contains("*67890"));
    assert!(!audit.contains("legacy-") && !audit.contains("private-name"));
    assert!(audit.contains("No direct binding"));
    for c in "/gemini".chars() {b.key(Char(c),Some(&e),None);}
    b.key(Enter,Some(&e),None);
    let (lines,_)=b.key_lines("cline");
    let text=lines.join(" ");
    assert!(text.contains("CLINE_PROVIDER=gemini") && text.contains("GEMINI_API_KEY"));
    assert!(b.key_paste("sk-or-v1-wrong-provider"));
    b.key(Enter,Some(&e),None);
    assert!(b.note.contains("prefix"));
    assert!(!b.key_lines("cline").0.join(" ").contains("wrong-provider"));
    b.key(Esc,Some(&e),None);
    assert!(b.key_form.is_none());
    assert!(Vault::open(dir.path().join("vault")).unwrap().get("GEMINI_API_KEY").is_none());
}

#[test]
fn proxy_editor_never_delivers_keys_directly_or_overwrites_an_unseen_entry() {
    let dir=tempfile::tempdir().unwrap();
    let mut b=browser(dir.path());
    let e=agent();
    b.key(Char('P'),Some(&e),None);
    b.key(KeyCode::Down,Some(&e),None);
    b.key(Char('k'),Some(&e),None);
    assert!(b.proxy_form());
    let mut vault=Vault::open(dir.path().join("vault")).unwrap();
    vault.set("VENICE_API_KEY","concurrent-12345").unwrap();
    assert!(b.key_paste("example-replacement"));
    b.key(Enter,Some(&e),None);
    assert!(b.note.contains("Could not save"));
    assert!(Vault::open(dir.path().join("vault")).unwrap().get("VENICE_API_KEY")==Some("concurrent-12345"));
    assert!(!b.providers[0].accepts("openrouter"));
    assert!(!b.providers[2].accepts("OPENROUTER_API_KEY"));
}

#[test]
fn proxy_links_follow_the_selected_row_and_missing_keys_return_to_review(){
    let dir=tempfile::tempdir().unwrap();
    let mut b=browser(dir.path());
    let e=agent();
    b.client="opencode".into();
    b.page=Page::Providers;
    b.proxy_only=true;
    let mut ep=b.providers[0].clone();
    ep.id="example".into();
    ep.name="Example".into();
    ep.base="https://api.example.org/v1".into();
    ep.credential=Some("EXAMPLE_API_KEY".into());
    ep.catalog_variable=ep.credential.clone();
    b.providers=vec![ep];
    b.index=0;
    let rows=b.lines(&[&e],0,80,20);
    let row=rows.iter().position(|r|r.to_string().contains("w Site example.org")).unwrap();
    assert_eq!(b.link_at(row,4),Some(Char('w')));
    assert_eq!(b.link_at(row,30),None);
    b.route=Some(Route{provider:"example".into(),model:"test".into(),..Default::default()});
    b.provider=0;
    b.page=Page::Review;
    b.key(Enter,Some(&e),None);
    assert!(b.key_page());
    b.key(Esc,Some(&e),None);
    assert_eq!(b.page,Page::Review);
}
