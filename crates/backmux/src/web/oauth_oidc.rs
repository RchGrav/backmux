//! OAuth 2.0 / OpenID Connect (`Authorization Code + PKCE S256`) with
//! `ChaCha20-Poly1305` sealed state cookie, JWKS `ES256`/`RS256` signature
//! verification via `ring`, and pinned `(sub, email_verified)` operator allowlist.
use super::auth_config::OidcConfig;
use crate::vault::Vault;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use rand::RngCore;
use ring::signature::{self, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const OAUTH_STATE_COOKIE: &str = "backmux_oauth_state";
const OAUTH_STATE_TTL_SECS: u64 = 300;

/// Sealed OIDC transaction state stored in an `HttpOnly; SameSite=Lax` cookie.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OAuthTxState {
    pub state: String,
    pub nonce: String,
    pub verifier: String,
    pub return_to: String,
    pub redirect_uri: String,
    pub exp_unix: u64,
}

#[derive(Clone, Debug)]
pub struct ResolvedOidcEndpoints {
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub jwks_uri: String,
}

pub fn build_http_client(ca_cert_pem: Option<&Path>) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .no_proxy();
    if let Some(path) = ca_cert_pem {
        let pem = std::fs::read(path)
            .map_err(|e| format!("Failed to read CA cert {}: {e}", path.display()))?;
        let cert = reqwest::Certificate::from_pem(&pem)
            .map_err(|e| format!("Invalid CA cert {}: {e}", path.display()))?;
        builder = builder.add_root_certificate(cert);
    }
    builder.build().map_err(|e| format!("HTTP client error: {e}"))
}

pub async fn resolve_endpoints(
    client: &reqwest::Client,
    cfg: &OidcConfig,
) -> Result<ResolvedOidcEndpoints, String> {
    if let (Some(a), Some(t), Some(j)) = (
        cfg.authorization_endpoint.as_deref().filter(|s| !s.is_empty()),
        cfg.token_endpoint.as_deref().filter(|s| !s.is_empty()),
        cfg.jwks_uri.as_deref().filter(|s| !s.is_empty()),
    ) {
        return Ok(ResolvedOidcEndpoints {
            authorization_endpoint: a.to_string(),
            token_endpoint: t.to_string(),
            jwks_uri: j.to_string(),
        });
    }
    let issuer = cfg.issuer.trim_end_matches('/');
    let url = format!("{issuer}/.well-known/openid-configuration");
    let doc: Value = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("OIDC discovery failed ({url}): {e}"))?
        .error_for_status()
        .map_err(|e| format!("OIDC discovery HTTP error: {e}"))?
        .json()
        .await
        .map_err(|e| format!("OIDC discovery JSON error: {e}"))?;
    let pick = |k: &str| {
        doc[k]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .ok_or_else(|| format!("OIDC discovery missing '{k}'"))
    };
    Ok(ResolvedOidcEndpoints {
        authorization_endpoint: cfg
            .authorization_endpoint
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or(pick("authorization_endpoint")?),
        token_endpoint: cfg
            .token_endpoint
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or(pick("token_endpoint")?),
        jwks_uri: cfg
            .jwks_uri
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or(pick("jwks_uri")?),
    })
}

pub fn create_tx_and_auth_url(
    cfg: &OidcConfig,
    ep: &ResolvedOidcEndpoints,
    redirect_uri: &str,
    return_to: &str,
) -> (OAuthTxState, String) {
    let mut buf = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut buf);
    let verifier = URL_SAFE_NO_PAD.encode(buf);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));

    let mut sbuf = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut sbuf);
    let state = URL_SAFE_NO_PAD.encode(sbuf);
    rand::thread_rng().fill_bytes(&mut sbuf);
    let nonce = URL_SAFE_NO_PAD.encode(sbuf);

    let safe_return = if return_to.starts_with('/') && !return_to.starts_with("//") {
        return_to.to_string()
    } else {
        "/".to_string()
    };
    let tx = OAuthTxState {
        state: state.clone(),
        nonce: nonce.clone(),
        verifier,
        return_to: safe_return,
        redirect_uri: redirect_uri.to_string(),
        exp_unix: now_unix() + OAUTH_STATE_TTL_SECS,
    };
    let sep = if ep.authorization_endpoint.contains('?') { '&' } else { '?' };
    let url = format!(
        "{}{sep}response_type=code&client_id={}&redirect_uri={}&scope=openid%20email%20profile&state={}&nonce={}&code_challenge={}&code_challenge_method=S256",
        ep.authorization_endpoint,
        pct_encode(&cfg.client_id),
        pct_encode(redirect_uri),
        pct_encode(&state),
        pct_encode(&nonce),
        pct_encode(&challenge),
    );
    (tx, url)
}

pub fn seal_tx_cookie(key: &[u8; 32], tx: &OAuthTxState) -> Result<String, String> {
    let plain = serde_json::to_vec(tx).map_err(|e| e.to_string())?;
    let mut nonce = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce);
    let cipher = ChaCha20Poly1305::new(key.into());
    let ct = cipher
        .encrypt(Nonce::from_slice(&nonce), plain.as_ref())
        .map_err(|_| "Failed to seal OAuth state cookie.".to_string())?;
    let mut out = Vec::with_capacity(12 + ct.len());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    Ok(URL_SAFE_NO_PAD.encode(out))
}

pub fn unseal_tx_cookie(key: &[u8; 32], cookie_val: &str) -> Result<OAuthTxState, String> {
    let raw = URL_SAFE_NO_PAD
        .decode(cookie_val.trim())
        .map_err(|_| "Malformed OAuth state cookie.".to_string())?;
    if raw.len() <= 12 {
        return Err("Truncated OAuth state cookie.".into());
    }
    let cipher = ChaCha20Poly1305::new(key.into());
    let plain = cipher
        .decrypt(Nonce::from_slice(&raw[..12]), &raw[12..])
        .map_err(|_| "Invalid OAuth state cookie.".to_string())?;
    let tx: OAuthTxState =
        serde_json::from_slice(&plain).map_err(|_| "Corrupt OAuth state payload.".to_string())?;
    if tx.exp_unix <= now_unix() {
        return Err("OAuth login attempt expired.".into());
    }
    Ok(tx)
}

/// Exchange authorization code for tokens and verify the ID token against JWKS and allowlist.
pub async fn exchange_and_verify(
    client: &reqwest::Client,
    store_dir: &Path,
    cfg: &OidcConfig,
    ep: &ResolvedOidcEndpoints,
    code: &str,
    tx: &OAuthTxState,
) -> Result<Value, String> {
    let mut form = vec![
        ("grant_type", "authorization_code".to_string()),
        ("code", code.to_string()),
        ("redirect_uri", tx.redirect_uri.clone()),
        ("client_id", cfg.client_id.clone()),
        ("code_verifier", tx.verifier.clone()),
    ];
    if let Some(secret_name) = cfg.client_secret_vault.as_deref().filter(|s| !s.is_empty()) {
        let vault = Vault::open(store_dir.join("vault")).map_err(|e| e.to_string())?;
        let secret = vault
            .get(secret_name)
            .ok_or_else(|| format!("Vault secret '{secret_name}' not found."))?;
        form.push(("client_secret", secret.to_string()));
    }
    let form_body = form
        .iter()
        .map(|(k, v)| format!("{}={}", pct_encode(k), pct_encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    let token_doc: Value = client
        .post(&ep.token_endpoint)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(form_body)
        .send()
        .await
        .map_err(|e| format!("OIDC token exchange failed: {e}"))?
        .error_for_status()
        .map_err(|e| format!("OIDC token endpoint rejected exchange: {e}"))?
        .json()
        .await
        .map_err(|e| format!("OIDC token JSON error: {e}"))?;
    let id_token = token_doc["id_token"]
        .as_str()
        .ok_or("OIDC token response missing id_token.")?;
    let jwks: Value = client
        .get(&ep.jwks_uri)
        .send()
        .await
        .map_err(|e| format!("OIDC JWKS fetch failed: {e}"))?
        .error_for_status()
        .map_err(|e| format!("OIDC JWKS HTTP error: {e}"))?
        .json()
        .await
        .map_err(|e| format!("OIDC JWKS JSON error: {e}"))?;
    let claims = verify_id_token_jws(id_token, &jwks, &cfg.issuer, &cfg.client_id, &tx.nonce)?;
    check_allowlist(&claims, cfg)?;
    Ok(claims)
}

/// Verify JWS `ES256` (64B fixed `r||s`) or `RS256` signature and core OIDC claims.
pub fn verify_id_token_jws(
    jwt: &str,
    jwks: &Value,
    expected_iss: &str,
    expected_aud: &str,
    expected_nonce: &str,
) -> Result<Value, String> {
    let parts: Vec<&str> = jwt.split('.').collect();
    if parts.len() != 3 {
        return Err("Malformed ID token JWT.".into());
    }
    let hdr_bytes = URL_SAFE_NO_PAD.decode(parts[0]).map_err(|_| "Bad JWT header.")?;
    let payload_bytes = URL_SAFE_NO_PAD.decode(parts[1]).map_err(|_| "Bad JWT payload.")?;
    let sig_bytes = URL_SAFE_NO_PAD.decode(parts[2]).map_err(|_| "Bad JWT signature.")?;
    let hdr: Value = serde_json::from_slice(&hdr_bytes).map_err(|_| "Bad JWT header JSON.")?;
    let alg = hdr["alg"].as_str().ok_or("JWT missing alg.")?;
    let kid = hdr["kid"].as_str();
    let signed = format!("{}.{}", parts[0], parts[1]);

    let keys = jwks["keys"].as_array().ok_or("JWKS missing keys array.")?;
    let mut verified = false;
    for k in keys {
        if let Some(want_kid) = kid {
            if k["kid"].as_str() != Some(want_kid) {
                continue;
            }
        }
        match (alg, k["kty"].as_str()) {
            ("ES256", Some("EC")) if k["crv"].as_str() == Some("P-256") => {
                let (Some(x_s), Some(y_s)) = (k["x"].as_str(), k["y"].as_str()) else {
                    continue;
                };
                let (Ok(x), Ok(y)) = (URL_SAFE_NO_PAD.decode(x_s), URL_SAFE_NO_PAD.decode(y_s)) else {
                    continue;
                };
                if x.len() != 32 || y.len() != 32 || sig_bytes.len() != 64 {
                    continue;
                }
                let mut pk = Vec::with_capacity(65);
                pk.push(0x04);
                pk.extend_from_slice(&x);
                pk.extend_from_slice(&y);
                if UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, pk)
                    .verify(signed.as_bytes(), &sig_bytes)
                    .is_ok()
                {
                    verified = true;
                    break;
                }
            }
            ("RS256", Some("RSA")) => {
                let (Some(n_s), Some(e_s)) = (k["n"].as_str(), k["e"].as_str()) else {
                    continue;
                };
                let (Ok(n), Ok(e)) = (URL_SAFE_NO_PAD.decode(n_s), URL_SAFE_NO_PAD.decode(e_s)) else {
                    continue;
                };
                let pk = signature::RsaPublicKeyComponents { n: &n, e: &e };
                if pk
                    .verify(&signature::RSA_PKCS1_2048_8192_SHA256, signed.as_bytes(), &sig_bytes)
                    .is_ok()
                {
                    verified = true;
                    break;
                }
            }
            _ => {}
        }
    }
    if !verified {
        return Err("ID token signature verification failed.".into());
    }

    let claims: Value = serde_json::from_slice(&payload_bytes).map_err(|_| "Bad JWT claims JSON.")?;
    let iss = claims["iss"].as_str().unwrap_or("");
    if iss.trim_end_matches('/') != expected_iss.trim_end_matches('/') {
        return Err("ID token issuer mismatch.".into());
    }
    let aud_ok = match &claims["aud"] {
        Value::String(s) => s == expected_aud,
        Value::Array(arr) => arr.iter().any(|v| v.as_str() == Some(expected_aud)),
        _ => false,
    };
    if !aud_ok {
        return Err("ID token audience mismatch.".into());
    }
    let exp = claims["exp"].as_u64().unwrap_or(0);
    if exp <= now_unix().saturating_sub(30) {
        return Err("ID token expired.".into());
    }
    if claims["nonce"].as_str() != Some(expected_nonce) {
        return Err("ID token nonce mismatch.".into());
    }
    Ok(claims)
}

pub fn check_allowlist(claims: &Value, cfg: &OidcConfig) -> Result<(), String> {
    let sub = claims["sub"].as_str().unwrap_or("");
    if !sub.is_empty() && cfg.allowed_subs.iter().any(|a| a == sub) {
        return Ok(());
    }
    let email_verified = claims["email_verified"].as_bool() == Some(true);
    let email = claims["email"].as_str().unwrap_or("");
    if email_verified
        && !email.is_empty()
        && cfg.allowed_emails.iter().any(|a| a.eq_ignore_ascii_case(email))
    {
        return Ok(());
    }
    Err("Authenticated account is not in the Backmux operator allowlist.".into())
}

fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}
