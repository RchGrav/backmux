//! Phase 1 CLI subcommands: `backmux web password`, `ca-export`, `oauth`, and `passkey`.
use super::auth_config::{Fido2Mode, WebAuthConfig};
use super::lan_ca::{ca_fingerprint_sha256, lan_ca_paths, load_or_create_lan_ca};
use std::io::{BufRead, Write};
use std::path::Path;
use zeroize::Zeroizing;

pub fn cmd_password(args: &[String], store_dir: &Path) -> Result<i32, String> {
    match args.first().map(String::as_str) {
        Some("--status") => {
            let cfg = WebAuthConfig::load(store_dir);
            if let Some(v) = cfg.spake2 {
                println!(
                    "password=configured pbkdf2_iters={} updated_unix={}",
                    v.pbkdf2_iters, v.updated_unix
                );
            } else {
                println!("password=unset");
            }
            return Ok(0);
        }
        Some("--clear") => {
            let mut cfg = WebAuthConfig::load(store_dir);
            cfg.spake2 = None;
            cfg.save(store_dir)?;
            println!("Cleared web password verifier.");
            return Ok(0);
        }
        Some(other) => {
            return Err(format!(
                "Unknown web password option '{other}'. Use --status or --clear."
            ));
        }
        None => {}
    }

    let is_tty = unsafe { libc::isatty(0) } == 1;
    let pw = if is_tty {
        let p1 = read_hidden_line("New web password (min 8 chars): ")?;
        let p2 = read_hidden_line("Confirm web password: ")?;
        if *p1 != *p2 {
            return Err("Passwords do not match.".into());
        }
        p1
    } else {
        let mut line = String::new();
        std::io::stdin()
            .lock()
            .read_line(&mut line)
            .map_err(|e| format!("Failed to read password from stdin: {e}"))?;
        Zeroizing::new(line.trim_end_matches(['\r', '\n']).to_string())
    };
    let path = WebAuthConfig::set_password(store_dir, &pw)?;
    println!("Saved SPAKE2+ password verifier to {}", path.display());
    Ok(0)
}

#[cfg(unix)]
pub(super) fn read_hidden_line(prompt: &str) -> Result<Zeroizing<String>, String> {
    let mut stderr = std::io::stderr();
    let _ = write!(stderr, "{prompt}");
    let _ = stderr.flush();
    let fd = 0;
    let mut old: libc::termios = unsafe { std::mem::zeroed() };
    if unsafe { libc::tcgetattr(fd, &mut old) } != 0 {
        return Err("Failed to read terminal attributes.".into());
    }
    let mut new = old;
    new.c_lflag &= !libc::ECHO;
    if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &new) } != 0 {
        return Err("Failed to disable terminal echo.".into());
    }
    let mut line = String::new();
    let res = std::io::stdin().lock().read_line(&mut line);
    unsafe {
        libc::tcsetattr(fd, libc::TCSANOW, &old);
    }
    let _ = writeln!(stderr);
    res.map_err(|e| format!("Failed to read password: {e}"))?;
    Ok(Zeroizing::new(
        line.trim_end_matches(['\r', '\n']).to_string(),
    ))
}

#[cfg(not(unix))]
pub(super) fn read_hidden_line(prompt: &str) -> Result<Zeroizing<String>, String> {
    let _ = write!(std::io::stderr(), "{prompt}");
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    Ok(Zeroizing::new(
        line.trim_end_matches(['\r', '\n']).to_string(),
    ))
}

pub fn cmd_ca_export(args: &[String], store_dir: &Path) -> Result<i32, String> {
    let mut out_path: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--out" => {
                i += 1;
                out_path = Some(args.get(i).cloned().ok_or("Provide a path for -o/--out.")?);
            }
            other => return Err(format!("Unknown ca-export option '{other}'.")),
        }
        i += 1;
    }
    let (ca_pem, _) = load_or_create_lan_ca(store_dir)?;
    if let Some(p) = out_path {
        std::fs::write(&p, ca_pem.as_bytes()).map_err(|e| format!("Failed to write {p}: {e}"))?;
        let fp = ca_fingerprint_sha256(store_dir).unwrap_or_default();
        println!("Exported LAN Root CA to {p} (sha256={fp})");
    } else {
        print!("{ca_pem}");
        let _ = std::io::stdout().flush();
    }
    let _ = lan_ca_paths(store_dir);
    Ok(0)
}

pub fn cmd_oauth(args: &[String], store_dir: &Path) -> Result<i32, String> {
    match args.first().map(String::as_str).unwrap_or("status") {
        "status" => {
            let cfg = WebAuthConfig::load(store_dir);
            println!(
                "oidc={} issuer={} client_id={} allowed_subs={} allowed_emails={}",
                cfg.oidc_configured(),
                cfg.oidc.issuer,
                cfg.oidc.client_id,
                cfg.oidc.allowed_subs.join(","),
                cfg.oidc.allowed_emails.join(",")
            );
            Ok(0)
        }
        "clear" => {
            let mut cfg = WebAuthConfig::load(store_dir);
            cfg.oidc = Default::default();
            cfg.save(store_dir)?;
            println!("Cleared OIDC configuration.");
            Ok(0)
        }
        "set" => {
            let mut cfg = WebAuthConfig::load(store_dir);
            cfg.oidc.enabled = true;
            let mut i = 1;
            while i < args.len() {
                let flag = args[i].as_str();
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| format!("Provide a value for {flag}."))?;
                match flag {
                    "--issuer" => cfg.oidc.issuer = val.clone(),
                    "--client-id" => cfg.oidc.client_id = val.clone(),
                    "--client-secret-vault" => cfg.oidc.client_secret_vault = Some(val.clone()),
                    "--auth-url" => cfg.oidc.authorization_endpoint = Some(val.clone()),
                    "--token-url" => cfg.oidc.token_endpoint = Some(val.clone()),
                    "--jwks-url" => cfg.oidc.jwks_uri = Some(val.clone()),
                    "--allow-sub" => {
                        if !cfg.oidc.allowed_subs.contains(val) {
                            cfg.oidc.allowed_subs.push(val.clone());
                        }
                    }
                    "--allow-email" => {
                        if !cfg.oidc.allowed_emails.contains(val) {
                            cfg.oidc.allowed_emails.push(val.clone());
                        }
                    }
                    other => return Err(format!("Unknown oauth set option '{other}'.")),
                }
                i += 1;
            }
            if !cfg.oidc_configured() {
                return Err(
                    "Provide --issuer, --client-id, and at least one --allow-sub or --allow-email."
                        .into(),
                );
            }
            cfg.save(store_dir)?;
            println!("Saved OIDC configuration for issuer {}.", cfg.oidc.issuer);
            Ok(0)
        }
        other => Err(format!(
            "Unknown oauth subcommand '{other}'. Use set, status, or clear."
        )),
    }
}

pub fn cmd_passkey(args: &[String], store_dir: &Path) -> Result<i32, String> {
    match args.first().map(String::as_str).unwrap_or("list") {
        "list" => {
            let cfg = WebAuthConfig::load(store_dir);
            println!("fido2_mode={}", cfg.fido2_mode.as_str());
            for c in cfg.webauthn_creds {
                println!(
                    "{} label={:?} alg={} sign_count={}",
                    c.id_b64url, c.label, c.cose_alg, c.sign_count
                );
            }
            Ok(0)
        }
        "remove" => {
            let id = args
                .get(1)
                .ok_or("Provide a passkey credential ID to remove.")?;
            let mut cfg = WebAuthConfig::load(store_dir);
            let before = cfg.webauthn_creds.len();
            cfg.webauthn_creds.retain(|c| c.id_b64url != *id);
            if cfg.webauthn_creds.len() == before {
                return Err(format!("Passkey '{id}' not found."));
            }
            cfg.save(store_dir)?;
            println!("Removed passkey {id}.");
            Ok(0)
        }
        "mode" => {
            let raw = args.get(1).ok_or("Provide 'optional' or 'required-2fa'.")?;
            let mut cfg = WebAuthConfig::load(store_dir);
            cfg.fido2_mode = match raw.as_str() {
                "optional" => Fido2Mode::Optional,
                "required-2fa" => Fido2Mode::RequiredWithOauth,
                other => {
                    return Err(format!(
                        "Unknown passkey mode '{other}'. Use optional or required-2fa."
                    ))
                }
            };
            cfg.save(store_dir)?;
            println!("fido2_mode={}", cfg.fido2_mode.as_str());
            Ok(0)
        }
        other => Err(format!(
            "Unknown passkey subcommand '{other}'. Use list, remove, or mode."
        )),
    }
}
