//! Interaction regressions shared by the Guided and Advanced views.
use super::*;

fn panel() -> (tempfile::TempDir, WebPanel) {
    let dir = tempfile::tempdir().unwrap();
    let mut panel = WebPanel::new(dir.path().to_owned(), None);
    panel.show(None);
    (dir, panel)
}

#[test]
fn endpoint_cursor_edit_cancel_retry_and_paste_at_supported_sizes() {
    for (rows, cols) in [(14, 60), (20, 76), (36, 116)] {
        let (_dir, mut panel) = panel();
        panel.update_endpoint(Field::LocalPort, "9123");
        panel.sel = 1;
        panel.handle_key(b"\r");
        for key in [b"\x1b[H".as_slice(), b"\x1b[C", b"\x1b[3~", b"3", b"\x1b[F"] {
            panel.handle_key(key);
        }
        assert_eq!(panel.edit_buf, "137.0.0.1");
        let frame = panel.render(rows, cols);
        assert!(frame.cursor_visible);
        assert!(frame.cursor_col >= 0 && frame.cursor_col < cols as i16);
        assert!(frame.cursor_row >= 0 && frame.cursor_row < rows as i16);
        panel.handle_key(b"\x1b");
        assert_eq!(panel.endpoint_value(Field::LocalAddr), "127.0.0.1");
        assert_eq!(panel.endpoint_value(Field::LocalPort), "9123");

        // Paste on a selected field starts an editable draft, including invalid values.
        panel.handle_key(b"\x1b[200~invalid-host\x1b[201~");
        assert_eq!(panel.editing, Some(Field::LocalAddr));
        panel.handle_key(b"\r");
        assert_eq!(panel.editing, Some(Field::LocalAddr));
        panel.handle_key(b"\x15");
        panel.handle_key(b"\x1b[200~0.0.0.0:8787\x1b[201~");
        panel.handle_key(b"\r");
        assert_eq!(panel.endpoint_value(Field::LocalPort), "8787");
        panel.handle_key(b"2");
        panel.handle_key(b"1");
        assert_eq!(panel.endpoint_value(Field::LocalAddr), "0.0.0.0");
        panel.sel = 1;
        panel.handle_key(b"\r");
        panel.handle_key(b"\x1b[200~");
        panel.handle_key(b"[::1]:9091");
        panel.handle_key(b"\x1b[201~");
        panel.handle_key(b"\r");
        assert_eq!(panel.endpoint_value(Field::LocalAddr), "::1");
        assert_eq!(panel.endpoint_value(Field::LocalPort), "9091");
        panel.hide();
        panel.show(None);
        panel.handle_key(b"a");
        assert_eq!(
            WebConfigFile::load(_dir.path()).http_only_addr,
            "[::1]:9091"
        );
    }
}

#[test]
fn compact_view_keeps_pending_changes_visible_and_status_clicks_do_not_edit_fields() {
    let (_dir, mut panel) = panel();
    panel.update_endpoint(Field::LocalAddr, "[2001:db8:1234:5678::1]:9123");
    panel.handle_key(b"2");
    let frame = panel.render(14, 60);
    assert!(frame
        .spans
        .iter()
        .any(|span| span.text.contains("Pending changes")));
    let selection = panel.sel;
    panel.handle_mouse(0, 12, 20, false);
    assert_eq!(panel.sel, selection);
    assert_eq!(panel.editing, None);
}

#[test]
fn pairing_phrase_wraps_without_losing_words_at_compact_width() {
    let (_dir, mut panel) = panel();
    let phrase = "strawberry telescope waterfall mountains lightning sunflower butterfly";
    panel.active_pair_phrase = Some(Zeroizing::new(phrase.into()));
    panel.show_pair_card = true;
    panel.hide_pair_phrase = false;
    panel.recorded_session = false;
    let frame = panel.render(14, 60);
    let text = frame
        .spans
        .iter()
        .map(|span| span.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    for word in phrase.split_whitespace() {
        assert!(text.contains(word), "missing {word}: {text}");
    }
}

#[test]
fn existing_oidc_or_passkey_auth_does_not_force_a_password_for_remote_mode() {
    let (_dir, mut panel) = panel();
    panel.auth_configured = true;
    panel.handle_key(b"2");
    panel.sel = panel
        .visible_rows()
        .iter()
        .position(|r| *r == RowItem::Field(Field::RemoteEnabled))
        .unwrap();
    panel.handle_key(b"\r");
    assert!(panel.draft.is_remote_enabled());
    assert_eq!(panel.editing, None);
}

#[test]
fn compact_details_scroll_reaches_every_lan_interface() {
    let (_dir, mut panel) = panel();
    panel.status.running = true;
    panel.status.tls = true;
    panel.status.https_addr = Some("0.0.0.0:9443".into());
    panel.status.uses_lan_ca = true;
    panel.setup.addresses = (1..=8)
        .map(|octet| std::net::IpAddr::from([192, 168, octet, 1]))
        .collect();
    let mut seen = String::new();
    for _ in 0..40 {
        for span in panel.render(14, 60).spans {
            seen.push_str(&span.text);
        }
        panel.handle_key(b"]");
    }
    assert!(seen.contains("Scroll details"));
    for octet in 1..=8 {
        assert!(seen.contains(&format!("https://192.168.{octet}.1:9443")));
    }
    for _ in 0..40 {
        panel.handle_key(b"[");
    }
    assert_eq!(panel.diag_scroll, 0);
}
