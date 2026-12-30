#[cfg(test)]
use super::*;
use crate::web::tls_resolver::load_certified_key_from_pem;

#[test]
fn lan_ca_persists_and_signs_leaf_with_loopback_sans() {
    let dir = tempfile::tempdir().unwrap();
    let (ca1, _) = load_or_create_lan_ca(dir.path()).unwrap();
    let (ca2, _) = load_or_create_lan_ca(dir.path()).unwrap();
    assert_eq!(ca1, ca2, "Root CA must persist across restarts");
    let fp = ca_fingerprint_sha256(dir.path()).unwrap();
    assert_eq!(fp.len(), 64);

    let (chain, key) = issue_lan_server_pem(dir.path(), &["192.168.72.91".into()]).unwrap();
    let loaded = load_certified_key_from_pem(chain.as_bytes(), key.as_bytes()).unwrap();
    assert!(loaded.dns_names.contains(&"localhost".to_string()));
    assert!(loaded.ip_addrs.contains(&"127.0.0.1".parse().unwrap()));
    assert!(loaded.ip_addrs.contains(&"192.168.72.91".parse().unwrap()));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let (_, key_path) = lan_ca_paths(dir.path());
        assert_eq!(
            std::fs::metadata(&key_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

use std::process::Command;
use x509_parser::extensions::ParsedExtension;

fn assert_leaf_identifiers(ca_pem: &str, chain_pem: &str) {
    let ca_der = CertificateDer::from_pem_slice(ca_pem.as_bytes()).unwrap();
    let ca_ski = cert_subject_key_identifier(ca_der.as_ref()).expect("Root CA must include SKI");
    let leaf_der = CertificateDer::from_pem_slice(chain_pem.as_bytes()).unwrap();
    let leaf_ski = cert_subject_key_identifier(leaf_der.as_ref()).expect("Leaf must include SKI");
    let (_, leaf) = x509_parser::parse_x509_certificate(leaf_der.as_ref()).unwrap();
    let leaf_aki = leaf
        .extensions()
        .iter()
        .find_map(|ext| match ext.parsed_extension() {
            ParsedExtension::AuthorityKeyIdentifier(aki) => {
                aki.key_identifier.as_ref().map(|id| id.0.to_vec())
            }
            _ => None,
        })
        .expect("Leaf must include AKI");
    assert_eq!(
        leaf_aki, ca_ski,
        "Leaf AKI must match the persisted root SKI"
    );
    assert_ne!(leaf_ski, ca_ski, "Leaf SKI must identify its own key");
    assert!(!leaf.basic_constraints().unwrap().unwrap().value.ca);
    assert!(
        leaf.extended_key_usage()
            .unwrap()
            .unwrap()
            .value
            .server_auth
    );
}

// Python's default SSLContext uses the platform OpenSSL validator, independently
// checking the generated certificates instead of reusing the Rust TLS verifier.
fn assert_python_strict_tls(store: &Path, chain: &str, key: &str, expected_error: &str) {
    let chain_path = store.join("server-chain.pem");
    let key_path = store.join("server-key.pem");
    write_atomic_private(&chain_path, chain.as_bytes()).unwrap();
    write_atomic_private(&key_path, key.as_bytes()).unwrap();
    let (ca_path, _) = lan_ca_paths(store);
    let output = Command::new("python3")
        .args(["-c", include_str!("lan_ca_tls_test.py")])
        .arg(ca_path)
        .arg(chain_path)
        .arg(key_path)
        .arg(expected_error)
        .output()
        .expect("LAN CA interoperability tests require python3 with ssl support");
    assert!(
        output.status.success(),
        "Python strict TLS handshake failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    println!("{}", String::from_utf8_lossy(&output.stdout).trim());
}

#[test]
fn lan_ca_python_strict_tls_accepts_generated_leaf_and_rejects_missing_aki() {
    let dir = tempfile::tempdir().unwrap();
    let (ca, ca_key) = load_or_create_lan_ca(dir.path()).unwrap();
    let (chain, key) = issue_lan_server_pem(dir.path(), &[]).unwrap();
    assert_leaf_identifiers(&ca, &chain);
    assert_python_strict_tls(dir.path(), &chain, &key, "");

    // Recreate the pre-fix leaf to prove the strict validator catches the
    // reported failure; this fixture uses the same root, identity, and key.
    let issuer = Issuer::new(
        build_ca_params().unwrap(),
        KeyPair::from_pem(&ca_key).unwrap(),
    );
    let leaf_key = KeyPair::from_pem(&key).unwrap();
    let mut params = CertificateParams::new(vec!["localhost".into()]).unwrap();
    params.is_ca = IsCa::ExplicitNoCa;
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    params.use_authority_key_identifier_extension = false;
    let legacy_chain = format!(
        "{}{}",
        params.signed_by(&leaf_key, &issuer).unwrap().pem(),
        ca
    );
    assert_python_strict_tls(
        dir.path(),
        &legacy_chain,
        &key,
        "Missing Authority Key Identifier",
    );
}

fn persist_ca(store: &Path, params: CertificateParams) -> (String, String) {
    let key = KeyPair::generate().unwrap();
    let cert = params.self_signed(&key).unwrap().pem();
    let key_pem = key.serialize_pem();
    let (cert_path, key_path) = lan_ca_paths(store);
    write_atomic_private(&cert_path, cert.as_bytes()).unwrap();
    write_atomic_private(&key_path, key_pem.as_bytes()).unwrap();
    (cert, key_pem)
}

#[test]
fn lan_ca_legacy_persisted_root_is_preserved_and_issues_strict_tls_leaf() {
    let dir = tempfile::tempdir().unwrap();
    let mut params = build_ca_params().unwrap();
    // Backmux's original self-signed roots had SKI but omitted optional root AKI.
    params.use_authority_key_identifier_extension = false;
    let original = persist_ca(dir.path(), params);
    assert_eq!(load_or_create_lan_ca(dir.path()).unwrap(), original);
    let (chain, key) = issue_lan_server_pem(dir.path(), &[]).unwrap();
    assert_leaf_identifiers(&original.0, &chain);
    assert_python_strict_tls(dir.path(), &chain, &key, "");
    assert_eq!(load_or_create_lan_ca(dir.path()).unwrap(), original);
}

#[test]
fn lan_ca_leaf_aki_uses_persisted_custom_root_ski() {
    let dir = tempfile::tempdir().unwrap();
    let mut params = build_ca_params().unwrap();
    params.key_identifier_method = KeyIdMethod::PreSpecified(vec![0x42; 20]);
    let original = persist_ca(dir.path(), params);
    let (chain, key) = issue_lan_server_pem(dir.path(), &[]).unwrap();
    assert_leaf_identifiers(&original.0, &chain);
    assert_python_strict_tls(dir.path(), &chain, &key, "");
    assert_eq!(load_or_create_lan_ca(dir.path()).unwrap(), original);
}

#[test]
fn lan_ca_missing_ski_is_upgraded_without_rotating_signing_key() {
    let dir = tempfile::tempdir().unwrap();
    let mut params = build_ca_params().unwrap();
    // Explicitly construct a CA without SKI; rcgen's normal CA mode adds SKI.
    params.is_ca = IsCa::NoCa;
    params.use_authority_key_identifier_extension = false;
    let mut constraints = rcgen::CustomExtension::from_oid_content(
        &[2, 5, 29, 19],
        vec![0x30, 0x06, 0x01, 0x01, 0xff, 0x02, 0x01, 0x00],
    );
    constraints.set_criticality(true);
    params.custom_extensions.push(constraints);
    let (old_cert, old_key) = persist_ca(dir.path(), params);
    let old_der = CertificateDer::from_pem_slice(old_cert.as_bytes()).unwrap();
    assert!(cert_subject_key_identifier(old_der.as_ref()).is_none());

    let upgraded = load_or_create_lan_ca(dir.path()).unwrap();
    assert_ne!(upgraded.0, old_cert);
    assert_eq!(
        upgraded.1, old_key,
        "Migration must retain the existing signing key"
    );
    assert_eq!(load_or_create_lan_ca(dir.path()).unwrap(), upgraded);
    let (chain, key) = issue_lan_server_pem(dir.path(), &[]).unwrap();
    assert_leaf_identifiers(&upgraded.0, &chain);
    assert_python_strict_tls(dir.path(), &chain, &key, "");
}
