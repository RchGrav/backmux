//! Strict CLI parser and execution entrypoint for `backmux export`.

use super::{
    default_store_dir, export_bytes, export_video_to_path, resolve_target, write_output_atomic,
    ExportKind,
};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Strict CLI entrypoint for `backmux export`.
pub fn run_cli(args: &[String]) -> Result<i32, String> {
    let mut format: Option<ExportKind> = None;
    let mut out_opt: Option<String> = None;
    let mut overwrite = false;
    let mut to_stdout = false;
    let mut pos: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--format" | "-f" => {
                let v = args.get(i + 1).ok_or("--format requires a value.")?;
                format = Some(ExportKind::parse(v).ok_or_else(|| format!("Unknown export format '{v}'."))?);
                i += 2;
            }
            "-o" | "--output" => {
                let v = args.get(i + 1).ok_or("-o/--output requires a path or '-'.")?;
                out_opt = Some(v.clone());
                i += 2;
            }
            "--overwrite" => {
                overwrite = true;
                i += 1;
            }
            "--stdout" => {
                to_stdout = true;
                i += 1;
            }
            _ if a.starts_with('-') && a != "-" => {
                return Err(format!(
                    "Unknown flag '{a}'. Usage: backmux export [<target>] [--format FMT] (-o <path>|-) [--stdout] [--overwrite]"
                ));
            }
            _ => {
                pos.push(a.to_owned());
                i += 1;
            }
        }
    }

    let env_target = || {
        std::env::var("BACKMUX_ID")
            .ok()
            .filter(|v| !v.is_empty())
            .ok_or_else(|| "Specify <target> or run inside a Backmux pane ($BACKMUX_ID).".to_string())
    };
    let (target_tok, out_arg) = if let Some(explicit_out) = out_opt {
        match pos.as_slice() {
            [] => (env_target()?, explicit_out),
            [tgt] => (tgt.clone(), explicit_out),
            _ => return Err("Too many positional arguments with -o/--output.".into()),
        }
    } else if to_stdout {
        match pos.as_slice() {
            [] => (env_target()?, "-".to_owned()),
            [tgt] => (tgt.clone(), "-".to_owned()),
            _ => return Err("Too many positional arguments with --stdout.".into()),
        }
    } else {
        match pos.as_slice() {
            [out] => (env_target()?, out.clone()),
            [tgt, out] => (tgt.clone(), out.clone()),
            _ => return Err("usage: backmux export [<target>] [--format FMT] (-o <path> | --stdout) [--overwrite]".into()),
        }
    };

    if out_arg == "-" {
        to_stdout = true;
    }
    let pre_kind = format
        .or_else(|| (!to_stdout).then(|| ExportKind::infer_from_path(&out_arg)).flatten());
    if let Some(k) = pre_kind {
        if matches!(k, ExportKind::Html | ExportKind::Video) && !cfg!(feature = "player") {
            return Err(format!("{} export is not enabled in this build (FEAT_PLAYER=0).", k.as_str()));
        }
    }
    let store = default_store_dir()?;
    let is_remote = super::remote::split_remote_target(&target_tok).is_some();
    let (resolved_tok, kind) = if is_remote {
        let k = match pre_kind {
            Some(k) => k,
            None => {
                let caps = super::remote::export_remote_capabilities(&store, &target_tok, true)?;
                if caps["pinot"].as_bool() == Some(true) {
                    ExportKind::Pinot
                } else if caps["archive"].as_bool() == Some(true) {
                    ExportKind::Archive
                } else {
                    ExportKind::Log
                }
            }
        };
        (target_tok.clone(), k)
    } else {
        let target = resolve_target(&store, &target_tok)?;
        let k = pre_kind
            .unwrap_or_else(|| if target.has_pinot() { ExportKind::Pinot } else { ExportKind::Archive });
        if k == ExportKind::Video && !to_stdout {
            if !cfg!(feature = "player") {
                return Err("video export is not enabled in this build (FEAT_PLAYER=0).".into());
            }
            let dst = PathBuf::from(&out_arg);
            if dst.exists() && !overwrite {
                return Err(format!("Refusing to overwrite {} (pass --overwrite).", dst.display()));
            }
            let work = tempfile::Builder::new().prefix("bm-vid-").tempdir().map_err(|e| e.to_string())?;
            let gen_mp4 = work.path().join("out.mp4");
            export_video_to_path(&store, &target, &gen_mp4)?;
            let parent = dst.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            let mut src = fs::File::open(&gen_mp4).map_err(|e| e.to_string())?;
            let mut tmp = tempfile::Builder::new().prefix(".bm-export-").suffix(".mp4").tempfile_in(parent).map_err(|e| e.to_string())?;
            std::io::copy(&mut src, tmp.as_file_mut()).map_err(|e| e.to_string())?;
            tmp.flush().map_err(|e| e.to_string())?;
            let _ = fs::File::sync_all(tmp.as_file());
            tmp.persist(&dst).map_err(|e| e.error.to_string())?;
            return Ok(0);
        }
        (target.id().to_owned(), k)
    };

    if matches!(kind, ExportKind::Html | ExportKind::Video) && !cfg!(feature = "player") {
        return Err(format!("{} export is not enabled in this build (FEAT_PLAYER=0).", kind.as_str()));
    }
    let (_id, _ext, bytes) = export_bytes(&store, &resolved_tok, kind)?;
    if to_stdout {
        let mut out = std::io::stdout().lock();
        out.write_all(&bytes).map_err(|e| e.to_string())?;
        out.flush().map_err(|e| e.to_string())?;
    } else {
        write_output_atomic(Path::new(&out_arg), &bytes, overwrite)?;
    }
    Ok(0)
}
