//! Public LAN certificate export and explicit, manual browser trust guidance.
use super::{WebAction, WebPanel};
use crate::web::{acme::write_atomic_private, diag::WebFailureDiag, lan_ca};
use std::path::Path;
use zeroize::Zeroize;

impl WebPanel {
    pub(super) fn export_lan_ca(&mut self) -> WebAction {
        let store = self.store_dir.clone();
        self.show_pair_card = false;
        self.show_trust_card = true;
        self.diag_scroll = 0;
        self.run_named_job("Exporting CA…", "Exporting LAN CA…", move || {
            export_certificate(&store).map_err(|error| {
                Box::new(WebFailureDiag::classify(
                    "Export LAN CA",
                    "",
                    &error,
                    None,
                    &store,
                    None,
                ))
            })
        })
    }
}

fn export_certificate(store: &Path) -> Result<String, String> {
    let (certificate, mut key) = lan_ca::load_or_create_lan_ca(store)?;
    key.zeroize();
    let path = store.join("web/lan-ca-export.crt");
    write_atomic_private(&path, certificate.as_bytes())?;
    let fingerprint =
        lan_ca::ca_fingerprint_sha256(store).ok_or("Cannot read exported CA fingerprint")?;
    Ok(format!(
        "Exported LAN CA: {}\nSHA-256: {fingerprint}\nTransfer this public certificate to the other device. Compare its fingerprint with this host before trusting it.\nmacOS: import in Keychain Access and enable SSL trust.\nWindows: import in Current User > Trusted Root Certification Authorities.\nLinux: follow your distribution's certificate installation instructions.\nFor browsers with their own certificate store, import under Authorities and enable website trust.\nOS approval may be required. Remove this root when no longer needed.\nThen open the host HTTPS address and /pair. Never bypass certificate warnings.\nNo system trust was changed. Esc closes these steps.",
        path.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeroize::Zeroizing;

    #[test]
    fn exports_public_certificate_with_fingerprint_and_manual_steps() {
        let dir = tempfile::tempdir().unwrap();
        let guidance = export_certificate(dir.path()).unwrap();
        let path = dir.path().join("web/lan-ca-export.crt");
        let pem = std::fs::read_to_string(&path).unwrap();
        assert!(pem.contains("BEGIN CERTIFICATE"));
        assert!(!pem.contains("PRIVATE KEY"));
        assert!(guidance.contains(&path.display().to_string()));
        assert!(guidance.contains(&lan_ca::ca_fingerprint_sha256(dir.path()).unwrap()));
        assert!(guidance.contains("No system trust was changed"));
        assert!(guidance.contains("Keychain Access"));
        assert!(guidance.contains("Trusted Root Certification Authorities"));
        let mut panel = WebPanel::new(dir.path().into(), None);
        panel.show_trust_card = true;
        panel.notice = Some(guidance);
        let mut text = String::new();
        for _ in 0..80 {
            text.push_str(
                &panel
                    .render(14, 60)
                    .spans
                    .iter()
                    .map(|s| s.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
            );
            panel.handle_key(b"]");
        }
        assert!(text.contains("No system trust was changed"));
    }

    #[test]
    fn recorded_panel_never_reveals_phrase_even_if_show_flag_is_set() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = WebPanel::new(dir.path().into(), None);
        panel.recorded_session = true;
        panel.active_pair_phrase = Some(Zeroizing::new("secret invite phrase".into()));
        panel.show_pair_card = true;
        panel.hide_pair_phrase = false;
        assert!(panel
            .render(20, 80)
            .spans
            .iter()
            .all(|s| !s.text.contains("secret invite")));
        panel.handle_key(b"v");
        assert!(panel.hide_pair_phrase);
        assert!(panel
            .notice
            .as_ref()
            .unwrap()
            .contains("top-level Server client"));
    }
}
