//! Server window controls must not confuse HTTP sharing with a private tunnel.
use super::{Field, Page, WebAction, WebPanel};
use crate::mcp::tunnel::{has_tunnel_secret, TunnelConfigFile};
use crate::web::state::WebConfigFile;
use serde_json::json;

fn select(panel: &mut WebPanel, field: Field) {
    panel.sel = panel
        .visible_rows()
        .iter()
        .position(|&item| item == super::RowItem::Field(field))
        .unwrap();
}

#[test]
fn todo_service_selection_is_persisted_without_starting_web() {
    let store = tempfile::tempdir().unwrap();
    let mut panel = WebPanel::new(store.path().into(), None);
    panel.show(None);
    panel.handle_key(b"5");
    assert_eq!(panel.page, Page::Mcp);
    let before = panel.draft.todo_mcp_enabled;
    select(&mut panel, Field::TodoEnabled);
    panel.handle_key(b" ");
    assert_eq!(WebConfigFile::load(store.path()).todo_mcp_enabled, !before);
    assert!(!panel.running());
    assert!(panel.setup.fd().is_none());
    panel.handle_key(b"\t");
    assert_eq!(panel.page, Page::Guided);
}

#[test]
fn private_tunnel_status_is_distinct_from_web_and_each_field_is_reachable() {
    let store = tempfile::tempdir().unwrap();
    let mut panel = WebPanel::new(store.path().into(), None);
    panel.show(None);
    panel.handle_key(b"5");
    panel.draft.todo_mcp_enabled = true;
    panel.draft.todo_mcp_project = Some("/test/project".into());
    panel.mcp_summary =
        json!({"project":"/test/project", "endpoint":"https://host.example/mcp/todo"});
    panel.tunnel_summary = json!({
        "running":{"active":true}, "connected":{"active":false},
        "discovery":{"completed":true,"tool_count":12},
        "last_call":{"tool":"todo.issue.get","ok":false},
        "diagnostics":{"category":"external_account_or_workspace_permission","message":"Access denied"}
    });
    assert!(!panel.running());
    assert_eq!(panel.field_value(Field::TunnelRunning), "yes");
    assert_eq!(panel.field_value(Field::TunnelConnected), "no");
    assert_eq!(panel.field_value(Field::TunnelDiscovery), "yes (12 tools)");
    assert_eq!(
        panel.field_value(Field::TunnelLastCall),
        "todo.issue.get: failed"
    );
    assert!(panel
        .field_value(Field::TodoEndpoint)
        .contains("server stopped"));
    assert_eq!(panel.field_value(Field::TodoProject), "/test/project");
    assert!(panel
        .field_value(Field::TunnelDiagnostic)
        .contains("Access denied"));
    for (rows, cols) in [(12, 56), (24, 80)] {
        for &field in super::mcp::FIELDS {
            select(&mut panel, field);
            let rendered = panel.render(rows, cols);
            assert!(
                rendered
                    .spans
                    .iter()
                    .any(|s| s.text.contains(field.label())),
                "missing {field:?}"
            );
            assert!(rendered
                .spans
                .iter()
                .all(|s| usize::from(s.row) < rows && s.text.chars().count() <= cols));
        }
    }
}

#[test]
fn tunnel_credential_is_masked_stored_in_vault_and_zeroized_on_cancel() {
    let store = tempfile::tempdir().unwrap();
    let mut panel = WebPanel::new(store.path().into(), None);
    panel.show(None);
    panel.handle_key(b"5");
    select(&mut panel, Field::TunnelToken);
    panel.handle_key(b"\r");
    panel.handle_key(b"test-runtime-key-do-not-render");
    for frame in [panel.render(12, 56), panel.render(24, 80)] {
        assert!(!frame
            .spans
            .iter()
            .any(|s| s.text.contains("test-runtime-key")));
        assert!(frame.spans.iter().any(|s| s.text.contains("****")));
    }
    panel.handle_key(b"\x1b");
    assert!(panel.edit_buf.is_empty());
    assert_eq!(panel.editing, None);
    let cfg = TunnelConfigFile::load(store.path());
    assert!(!has_tunnel_secret(store.path(), &cfg.vault_secret));
    panel.handle_key(b"\r");
    panel.handle_key(b"test-runtime-key-do-not-render");
    panel.handle_key(b"\r");
    assert!(panel.edit_buf.is_empty());
    assert!(has_tunnel_secret(store.path(), &cfg.vault_secret));
    let cfg_text = std::fs::read_to_string(TunnelConfigFile::path(store.path())).unwrap();
    assert!(!cfg_text.contains("test-runtime-key"));
}

#[test]
fn invalid_todo_project_keeps_edit_open_and_saved_project_intact() {
    let store = tempfile::tempdir().unwrap();
    let mut panel = WebPanel::new(store.path().into(), None);
    panel.show(None);
    panel.handle_key(b"5");
    select(&mut panel, Field::TodoProject);
    panel.handle_key(b"\r");
    panel.handle_key(b"/not-a-registered-project");
    assert!(matches!(panel.handle_key(b"\r"), WebAction::Notice(_)));
    assert_eq!(panel.editing, Some(Field::TodoProject));
    assert_eq!(WebConfigFile::load(store.path()).todo_mcp_project, None);
    panel.handle_key(b"\x1b");
    assert!(panel.edit_buf.is_empty());
}

#[test]
fn mcp_setup_help_preserves_current_help_topic_when_switching_tabs() {
    let store = tempfile::tempdir().unwrap();
    let mut panel = WebPanel::new(store.path().into(), None);
    panel.show(None);
    panel.handle_key(b"5");
    select(&mut panel, Field::TunnelSettings);
    panel.handle_key(b"?");
    panel.handle_key(b"\r");
    let card = panel.render_help_card(40, 80).unwrap();
    assert_eq!(card.title, "Private ChatGPT MCP tunnel");
    let body = card
        .spans
        .iter()
        .map(|s| s.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(body.contains("Add custom MCP server > Tunnel"));
    assert!(body.contains("https://chatgpt.com/plugins"));
    panel.handle_key(b"1");
    assert_eq!(panel.active_help, Some(Field::TunnelSettings));
}
