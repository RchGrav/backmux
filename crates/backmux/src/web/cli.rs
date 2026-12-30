//! One-step CLI subcommands for re-entering and managing `backmux web`.
use super::auth::AuthStore;
use super::auth_config::WebAuthConfig;
use super::cli_auth;
use super::lan_ca::ca_fingerprint_sha256;
use super::manage;
use super::state::{read_live_status, WebConfigFile};
use base64::Engine;
use std::io::Write;
use std::path::Path;

/// Returns `Some(Ok(code))` / `Some(Err(msg))` when `args` starts with a management subcommand,
/// or `None` when `args` are server listener flags.
pub fn try_run_subcommand(
    args: &[String],
    store_dir: &Path,
    default_board: bool,
) -> Option<Result<i32, String>> {
    let sub = args.first()?.as_str();
    let rest = &args[1..];
    match sub {
        "open" => Some(cmd_open_or_link(rest, store_dir, default_board, true)),
        "link" => Some(cmd_open_or_link(rest, store_dir, default_board, false)),
        "token" => Some(cmd_token(rest, store_dir)),
        "pair" => Some(super::pair_helper::cmd_pair(rest, store_dir)),
        "password" => Some(cli_auth::cmd_password(rest, store_dir)),
        "ca-export" => Some(cli_auth::cmd_ca_export(rest, store_dir)),
        "oauth" => Some(cli_auth::cmd_oauth(rest, store_dir)),
        "passkey" => Some(cli_auth::cmd_passkey(rest, store_dir)),
        "status" | "--status" => Some(cmd_status(store_dir)),
        "start" => Some(cmd_start(store_dir, false)),
        "stop" => Some(cmd_stop(store_dir)),
        "restart" => Some(cmd_start(store_dir, true)),
        _ => None,
    }
}

fn emit_osc52(text: &str) {
    if unsafe { libc::isatty(1) } != 1 {
        return;
    }
    let b64 = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
    let mut stdout = std::io::stdout();
    let _ = write!(stdout, "\x1b]52;c;{b64}\x07");
    let _ = stdout.flush();
}

fn cmd_open_or_link(
    args: &[String],
    store_dir: &Path,
    default_board: bool,
    launch_browser: bool,
) -> Result<i32, String> {
    let mut board = default_board;
    let mut start_if_stopped = true;
    for arg in args {
        match arg.as_str() {
            "--board" => board = true,
            "--terminal" => board = false,
            "--no-start" => start_if_stopped = false,
            other => {
                return Err(format!(
                    "Unknown web option '{other}'. Run 'backmux help web' for usage."
                ))
            }
        }
    }
    let cwd = std::env::current_dir().ok();
    let (clean_url, login_url, launched, _started) = manage::mint_login_url(
        store_dir,
        cwd.as_deref(),
        start_if_stopped,
        launch_browser,
        board,
    )?;
    if launch_browser && launched {
        println!("Opened {clean_url} in default browser.");
    } else {
        emit_osc52(&login_url);
        println!("{login_url}");
    }
    Ok(0)
}

fn cmd_token(args: &[String], store_dir: &Path) -> Result<i32, String> {
    let mut viewer = false;
    for arg in args {
        match arg.as_str() {
            "--viewer" => viewer = true,
            other => return Err(format!("Unknown web token option '{other}'.")),
        }
    }
    let (_auth, op_token, viewer_token) = AuthStore::load_or_create(store_dir, None, None)?;
    let tok = if viewer { viewer_token } else { op_token }
        .ok_or_else(|| "Requested token is not available.".to_string())?;
    emit_osc52(&tok);
    println!("{tok}");
    Ok(0)
}

fn cmd_status(store_dir: &Path) -> Result<i32, String> {
    let st = read_live_status(store_dir);
    let cfg = WebConfigFile::load(store_dir);
    let url = manage::active_bound_open_url(&st).unwrap_or_else(|_| "unavailable".into());
    let tok_path = st.operator_token_path.clone().unwrap_or_else(|| {
        manage::read_operator_token_path(store_dir)
            .display()
            .to_string()
    });
    if st.running {
        println!(
            "running pid={} url={} mode={} tls={}",
            st.pid.unwrap_or(0),
            url,
            st.mode.as_str(),
            st.tls
        );
        super::listeners::print_active(&st);
    } else {
        println!("stopped url={} mode={} tls=false", url, cfg.mode.as_str());
    }
    println!("operator_token_file={tok_path}");
    let auth_cfg = WebAuthConfig::load(store_dir);
    println!(
        "auth password={} oidc={} passkeys={} fido2_mode={}",
        auth_cfg.spake2.is_some(),
        auth_cfg.oidc_configured(),
        auth_cfg.webauthn_creds.len(),
        auth_cfg.fido2_mode.as_str()
    );
    if st.running {
        super::access::print_status(&st, auth_cfg.oidc_configured());
    }
    if let Some(fp) = ca_fingerprint_sha256(store_dir) {
        println!("lan_ca_sha256={fp}");
    }
    Ok(0)
}

fn cmd_start(store_dir: &Path, restart: bool) -> Result<i32, String> {
    let cwd = std::env::current_dir().ok();
    let st = if restart {
        manage::restart_service(store_dir, cwd.as_deref())?
    } else {
        manage::start_service(store_dir, cwd.as_deref(), None)?
    };
    println!(
        "running pid={} url={}",
        st.pid.unwrap_or(0),
        manage::active_bound_open_url(&st).unwrap_or_else(|_| "unavailable".into())
    );
    super::listeners::print_active(&st);
    Ok(0)
}

fn cmd_stop(store_dir: &Path) -> Result<i32, String> {
    let st = manage::stop_service(store_dir)?;
    println!("{}", if st.running { "stopping" } else { "stopped" });
    Ok(0)
}
