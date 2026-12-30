//! Cross-track draft, access-guide and MCP integration regressions.
use super::{Field, Page, RowItem, WebPanel};
use crate::web::state::WebConfigFile;

#[test]
fn access_fields_share_the_listener_draft_and_apply_boundary() {
    let dir = tempfile::tempdir().unwrap();
    let mut panel = WebPanel::new(dir.path().into(), None);
    panel.show(None);
    panel.handle_key(b"2");
    for (field, value) in [(Field::ValidationPort, "8080"), (Field::PublicPort, "9443")] {
        panel.sel = panel
            .visible_rows()
            .iter()
            .position(|item| *item == RowItem::Field(field))
            .unwrap();
        panel.handle_key(b"\r");
        panel.handle_key(value.as_bytes());
        panel.handle_key(b"\r");
        assert_eq!(panel.field_value(field), value);
        assert!(panel.editing.is_none());
    }
    assert!(panel.has_pending_changes());
    assert_eq!(WebConfigFile::load(dir.path()).external_https_port, None);
    panel.handle_key(b"i");
    assert!(panel.setup.guide.is_some());
    panel.handle_key(b"\x1b");
    assert_eq!(panel.page, Page::Advanced);
    panel.handle_key(b"a");
    let saved = WebConfigFile::load(dir.path());
    assert_eq!(saved.external_https_port, Some(9443));
    assert_eq!(saved.http_addr, "0.0.0.0:8080");
    assert!(!panel.has_pending_changes());
}

#[cfg(feature = "ai")]
#[test]
fn immediate_mcp_selection_does_not_publish_pending_listener_changes() {
    let dir = tempfile::tempdir().unwrap();
    let mut panel = WebPanel::new(dir.path().into(), None);
    panel.show(None);
    let old_listener = panel.saved.http_only_addr.clone();
    panel.update_endpoint(Field::LocalPort, "49123");
    panel.handle_key(b"5");
    assert_eq!(panel.page, Page::Mcp);
    let enabled = panel.draft.todo_mcp_enabled;
    panel.sel = 0;
    panel.handle_key(b" ");
    let saved = WebConfigFile::load(dir.path());
    assert_eq!(saved.todo_mcp_enabled, !enabled);
    assert_eq!(saved.http_only_addr, old_listener);
    assert_eq!(panel.endpoint_value(Field::LocalPort), "49123");
    assert!(panel.has_pending_changes());
    panel.handle_key(b"a");
    let applied = WebConfigFile::load(dir.path());
    assert_eq!(applied.todo_mcp_enabled, !enabled);
    assert_eq!(applied.http_only_addr, "127.0.0.1:49123");
    assert!(!panel.running());
}

#[test]
fn mcp_tab_does_not_append_lan_pairing_rows() {
    let dir = tempfile::tempdir().unwrap();
    let mut panel = WebPanel::new(dir.path().into(), None);
    panel.show(None);
    panel.update_endpoint(Field::LocalAddr, "0.0.0.0");
    panel.handle_key(b"5");
    assert_eq!(
        panel.visible_rows(),
        super::mcp::FIELDS
            .iter()
            .copied()
            .map(RowItem::Field)
            .collect::<Vec<_>>()
    );
    let frame = panel.render(24, 80);
    assert!(frame.spans.iter().any(|span| span.text.contains("[5] MCP")));
    assert!(frame
        .spans
        .iter()
        .any(|span| span.text.contains("Private: outbound only")));
    panel.handle_key(b"\t");
    assert_eq!(panel.page, Page::Guided);
}

#[test]
fn guided_internet_exposes_access_mapping_fields() {
    let dir = tempfile::tempdir().unwrap();
    let mut panel = WebPanel::new(dir.path().into(), None);
    panel.set_guided_scope(super::GuidedScope::Internet);
    let rows = panel.visible_rows();
    for field in [
        Field::ValidationPort,
        Field::PublicPort,
        Field::PublicIp,
        Field::Certificate,
    ] {
        assert!(rows.contains(&RowItem::Field(field)));
    }
}
