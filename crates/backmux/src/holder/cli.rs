//! CLI entry for `backmux holder run|attach|inspect` and standalone `backmux-holder`.
//! Works in ALL build variants (`full`, `mux`, `slim`, and standalone holder binary).

use super::hooks::{build_masker_from_pairs, make_wake_pipe, BackmuxHolderHooks, MetaStampConfig};
use super::wss_client::{run_wss_holder, WssHolderConfig};
use std::path::PathBuf;
use th::pinot::archive::PinotArchive;
use th::pinot::attach::run_attach;
use th::pinot::holder::{run_holder, HolderConfig};
use th::pinot::pty_unix::terminal_size;
use th::pinot::spool::SpoolDir;
use th::pinot::Codec;

pub fn run_cli(args: &[String]) -> Result<i32, String> {
    let sub = args.first().map(String::as_str).unwrap_or("--help");
    match sub {
        "run" => cmd_run(&args[1..]),
        "attach" => cmd_attach(&args[1..]),
        "inspect" => cmd_inspect(&args[1..]),
        "-h" | "--help" | "help" => {
            println!("usage: backmux holder <run|attach|inspect> [options]");
            println!("  run [--socket PATH] [--stdio] [--wss URL] [--token TOK | --token-env VAR]");
            println!("      [--ca-cert PEM] [--spool-dir DIR] [--out FILE] [--web ADDR:PORT]");
            println!("      [--orphan-ttl MS] [--secret-env VAR]... [--meta-out FILE]");
            println!("      [--session-id ID] [--codec stored|zstd] -- CMD...");
            println!("  attach <socket> [--readonly] [--headless]");
            println!("  inspect <file.pinot | spool_dir>");
            Ok(0)
        }
        other => Err(format!("Unknown holder subcommand '{other}'. Run 'backmux holder --help'.")),
    }
}

fn cmd_run(args: &[String]) -> Result<i32, String> {
    let mut socket_path: Option<PathBuf> = None;
    let mut out_path: Option<PathBuf> = None;
    let mut spool_dir: Option<PathBuf> = None;
    let mut web_bind: Option<String> = None;
    let mut wss_url: Option<String> = None;
    let mut token: Option<String> = None;
    let mut ca_cert: Option<PathBuf> = None;
    let mut meta_out: Option<PathBuf> = None;
    let mut session_id: Option<String> = None;
    let mut orphan_ttl_ms: Option<u64> = None;
    let mut secret_envs: Vec<String> = Vec::new();
    let mut stdio_cord = false;
    let mut codec = Codec::Zstd;
    let mut i = 0;

    while i < args.len() {
        let next = |idx: &mut usize| -> Result<String, String> {
            *idx += 1;
            args.get(*idx)
                .cloned()
                .ok_or_else(|| format!("Missing value for {}", args[*idx - 1]))
        };
        match args[i].as_str() {
            "-s" | "--socket" => socket_path = Some(PathBuf::from(next(&mut i)?)),
            "-o" | "--out" => out_path = Some(PathBuf::from(next(&mut i)?)),
            "--spool-dir" => spool_dir = Some(PathBuf::from(next(&mut i)?)),
            "--web" => web_bind = Some(next(&mut i)?),
            "--wss" | "--ws" => wss_url = Some(next(&mut i)?),
            "--token" => token = Some(next(&mut i)?),
            "--token-env" => {
                let var = next(&mut i)?;
                token = Some(
                    std::env::var(&var)
                        .map_err(|_| format!("Environment variable '{var}' is not set."))?,
                );
            }
            "--ca-cert" => ca_cert = Some(PathBuf::from(next(&mut i)?)),
            "--meta-out" => meta_out = Some(PathBuf::from(next(&mut i)?)),
            "--session-id" => session_id = Some(next(&mut i)?),
            "--orphan-ttl" => {
                orphan_ttl_ms = Some(
                    next(&mut i)?
                        .parse()
                        .map_err(|_| "Invalid --orphan-ttl value.")?,
                );
            }
            "--secret-env" => secret_envs.push(next(&mut i)?),
            "--stdio" => stdio_cord = true,
            "--codec" => {
                codec = match next(&mut i)?.as_str() {
                    "stored" => Codec::Stored,
                    "zstd" => Codec::Zstd,
                    other => return Err(format!("Invalid codec '{other}'.")),
                };
            }
            "--" => {
                i += 1;
                break;
            }
            other if other.starts_with('-') => {
                return Err(format!("Unknown holder run option '{other}'."));
            }
            _ => break,
        }
        i += 1;
    }

    let command: Vec<String> = if i < args.len() {
        args[i..].to_vec()
    } else {
        vec![std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into())]
    };

    let mut pairs = Vec::new();
    for var in &secret_envs {
        if let Ok(val) = std::env::var(var) {
            pairs.push((var.clone(), val));
        }
    }
    let masker = build_masker_from_pairs(&pairs)?;
    let meta = meta_out.map(|path| MetaStampConfig {
        path,
        session_id: session_id.clone().unwrap_or_else(|| "local".into()),
    });
    let (wake_rd, wake_wr) = make_wake_pipe().map_err(|e| e.to_string())?;
    let hooks = BackmuxHolderHooks::new(masker, meta).with_wake_fd(wake_wr);
    let (rows, cols) = terminal_size();

    let res = if let Some(url) = wss_url {
        let tok = token.ok_or("Provide --token or --token-env with --wss.")?;
        let sp = spool_dir.ok_or("Provide --spool-dir with --wss.")?;
        let cfg = WssHolderConfig {
            url,
            token: tok,
            ca_cert,
            spool_dir: sp,
            command,
            rows,
            cols,
            codec,
        };
        run_wss_holder(&cfg, hooks).map_err(|e| e.to_string())
    } else {
        let cfg = HolderConfig {
            command,
            rows,
            cols,
            socket_path,
            out_path: out_path.clone(),
            web_bind,
            ready_notify: None,
            codec,
            stdio_cord,
            spool_dir,
            orphan_ttl_ms,
            wake_fd: Some(wake_rd),
        };
        let (code, rec) = run_holder(&cfg, hooks).map_err(|e| e.to_string())?;
        if let Some(path) = out_path {
            let bytes = rec
                .finish()
                .encode()
                .map_err(|e| format!("encode error: {e:?}"))?;
            std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
        }
        Ok(code)
    };
    unsafe {
        libc::close(wake_rd);
        libc::close(wake_wr);
    }
    res
}

fn cmd_attach(args: &[String]) -> Result<i32, String> {
    let sock = args.first().ok_or("attach requires <socket>.")?;
    let readonly = args.iter().any(|a| a == "--readonly");
    let headless = args.iter().any(|a| a == "--headless");
    run_attach(sock, readonly, headless)
}

fn cmd_inspect(args: &[String]) -> Result<i32, String> {
    let target = args.first().ok_or("inspect requires <file.pinot | spool_dir>.")?;
    let path = PathBuf::from(target);
    if path.is_dir() {
        let sp = SpoolDir::open_or_create(&path, 24, 80, Codec::Zstd)
            .map_err(|e| e.to_string())?;
        let arch = sp.assemble_archive().map_err(|e| format!("spool error: {e:?}"))?;
        println!(
            "SPOOL {} confirmed={} next={} chunks={} blocks={} total_beats={} logical_lines={}",
            path.display(),
            sp.confirmed_offset(),
            sp.next_offset(),
            sp.chunk_count(),
            arch.blocks.len(),
            arch.total_beats,
            arch.logical.scoped_count()
        );
    } else {
        let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
        let arch = PinotArchive::decode(&bytes).map_err(|e| format!("decode error: {e:?}"))?;
        println!(
            "PINOT002 v{} codec={:?} size={}x{} blocks={} total_beats={} logical_lines={} bytes={}",
            arch.version,
            arch.codec,
            arch.initial_cols,
            arch.initial_rows,
            arch.blocks.len(),
            arch.total_beats,
            arch.logical.scoped_count(),
            bytes.len()
        );
    }
    Ok(0)
}
