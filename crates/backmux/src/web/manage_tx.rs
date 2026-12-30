//! Transactional `Apply` and post-stop rollback for the Server panel (`#197` / `#84`).
//!
//! Ensures configuration edits are preflighted before overwriting `config.json` or
//! stopping a live listener, and automatically restores and restarts the last working
//! listener if post-stop startup fails.
use super::diag::{describe_active_listener, scrub_secrets, WebFailureDiag};
use super::service::{start_service, stop_service};
use super::state::{read_live_status, WebConfigFile, WebStatusFile};
use std::path::Path;

fn primary_config_endpoint(cfg: &WebConfigFile) -> String {
    if cfg.is_local_enabled() {
        if let Some(lan) = cfg.lan_addr {
            return lan.to_string();
        }
        return cfg.http_only_addr.clone();
    }
    if cfg.is_remote_enabled() {
        return cfg.https_addr.clone();
    }
    if cfg.is_proxy_enabled() {
        return cfg.proxy_addr.clone();
    }
    cfg.http_only_addr.clone()
}

pub fn apply_config_transaction(
    store_dir: &Path,
    project_root: Option<&Path>,
    new_cfg: WebConfigFile,
    start_when_stopped: bool,
) -> Result<(WebStatusFile, String), Box<WebFailureDiag>> {
    apply_with_service(
        store_dir,
        new_cfg,
        start_when_stopped,
        read_live_status(store_dir),
        |start| {
            if start {
                start_service(store_dir, project_root, None)
            } else {
                stop_service(store_dir)
            }
        },
    )
}

fn apply_with_service(
    store_dir: &Path,
    mut new_cfg: WebConfigFile,
    start_when_stopped: bool,
    prev_live: WebStatusFile,
    mut service: impl FnMut(bool) -> Result<WebStatusFile, String>,
) -> Result<(WebStatusFile, String), Box<WebFailureDiag>> {
    new_cfg.sync_legacy_mode();
    let cfg_path = WebConfigFile::path(store_dir);
    let previous = match std::fs::read(&cfg_path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            return Err(Box::new(WebFailureDiag::classify(
                "Read previous configuration",
                &cfg_path.display().to_string(),
                &e.to_string(),
                Some(&prev_live),
                store_dir,
                None,
            )))
        }
    };
    let restore = || -> Result<(), String> {
        if let Some(bytes) = &previous {
            super::acme::write_atomic_private(&cfg_path, bytes).map_err(|e| e.to_string())
        } else {
            match std::fs::remove_file(&cfg_path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e.to_string()),
            }
        }
    };
    let ep = primary_config_endpoint(&new_cfg);

    if let Err(e) = new_cfg.validate() {
        return Err(Box::new(WebFailureDiag::classify(
            "Apply",
            &ep,
            &e,
            Some(&prev_live),
            store_dir,
            None,
        )));
    }

    let any_enabled =
        new_cfg.is_local_enabled() || new_cfg.is_proxy_enabled() || new_cfg.is_remote_enabled();

    if prev_live.running && !any_enabled {
        new_cfg.save(store_dir).map_err(|e| {
            Box::new(WebFailureDiag::classify(
                "Apply",
                &ep,
                &e,
                Some(&prev_live),
                store_dir,
                None,
            ))
        })?;
        let stopped = service(false).map_err(|e| {
            let e = restoration_error(e, restore());
            let cur = read_live_status(store_dir);
            Box::new(WebFailureDiag::classify(
                "Stop sharing",
                &ep,
                &e,
                Some(&cur),
                store_dir,
                None,
            ))
        })?;
        return Ok((stopped, "Stopped sharing.".into()));
    }

    if any_enabled && (prev_live.running || start_when_stopped) {
        let op = if prev_live.running {
            "Apply & Restart"
        } else {
            "Start"
        };
        if let Err(e) = super::listeners::check(store_dir, &new_cfg, &prev_live) {
            return Err(Box::new(WebFailureDiag::classify(
                op,
                &ep,
                &e,
                Some(&prev_live),
                store_dir,
                None,
            )));
        }
    }

    new_cfg.save(store_dir).map_err(|e| {
        Box::new(WebFailureDiag::classify(
            "Save config",
            &ep,
            &e,
            Some(&prev_live),
            store_dir,
            None,
        ))
    })?;

    if !prev_live.running {
        if !any_enabled {
            return Ok((
                prev_live,
                "Saved configuration. Sharing is disabled.".into(),
            ));
        }
        if !start_when_stopped {
            return Ok((prev_live, "Saved configuration. Press s to start.".into()));
        }
        return match service(true) {
            Ok(started) => Ok((started, "Applied configuration and started server.".into())),
            Err(e) => {
                let e = match service(false) {
                    Ok(_) => e,
                    Err(stop) => format!("{e} Could not stop failed startup: {stop}"),
                };
                let e = restoration_error(e, restore());
                let cur = read_live_status(store_dir);
                Err(Box::new(WebFailureDiag::classify(
                    "Start",
                    &ep,
                    &e,
                    Some(&cur),
                    store_dir,
                    None,
                )))
            }
        };
    }

    if let Err(stop_err) = service(false) {
        let stop_err = restoration_error(stop_err, restore());
        let cur = read_live_status(store_dir);
        return Err(Box::new(WebFailureDiag::classify(
            "Apply & Restart",
            &ep,
            &stop_err,
            Some(&cur),
            store_dir,
            None,
        )));
    }

    match service(true) {
        Ok(restarted) => Ok((
            restarted,
            "Applied configuration and restarted server.".into(),
        )),
        Err(start_err) => {
            // A readiness timeout can leave a managed process alive without
            // published listeners. Stop that execution before restoring settings.
            if let Err(stop_err) = service(false) {
                let cause = restoration_error(
                    format!("{start_err} Could not stop failed startup: {stop_err}"),
                    restore(),
                );
                return Err(Box::new(WebFailureDiag::classify(
                    "Apply & Restart",
                    &ep,
                    &cause,
                    Some(&read_live_status(store_dir)),
                    store_dir,
                    None,
                )));
            }
            if let Err(restore_err) = restore() {
                return Err(Box::new(WebFailureDiag::classify(
                    "Restore previous configuration",
                    &ep,
                    &format!("{start_err} Configuration rollback failed: {restore_err}"),
                    Some(&read_live_status(store_dir)),
                    store_dir,
                    None,
                )));
            }
            // Saved settings may have changed since the old execution started.
            // Restart its immutable launch snapshot, then restore the operator's
            // saved edits independently once the replacement reports readiness.
            if let Some(active_cfg) = &prev_live.launch_config {
                if let Err(e) = active_cfg.save(store_dir) {
                    let cause = restoration_error(
                        format!("{start_err} Cannot restore active launch settings: {e}"),
                        restore(),
                    );
                    return Err(Box::new(WebFailureDiag::classify(
                        "Restore active launch configuration",
                        &ep,
                        &cause,
                        None,
                        store_dir,
                        None,
                    )));
                }
            }
            let rollback = service(true);
            let saved_restored = restore();
            let start_err = restoration_error(start_err, saved_restored);
            match rollback {
                Ok(restored) => {
                    let note = format!(
                        "Rolled back to previous working listener ({})",
                        describe_active_listener(&restored)
                    );
                    Err(Box::new(
                        WebFailureDiag::classify(
                            "Apply & Restart",
                            &ep,
                            &start_err,
                            None,
                            store_dir,
                            None,
                        )
                        .with_surviving_note(note),
                    ))
                }
                Err(rb_err) => {
                    let cleanup = match service(false) {
                        Ok(_) => {
                            "The process manager stopped the failed rollback launch.".to_string()
                        }
                        Err(e) => format!("Could not stop the rollback launch: {e}"),
                    };
                    let note = scrub_secrets(
                        &format!(
                            "Previous listener stopped; rollback also failed ({rb_err}). {cleanup}"
                        ),
                        store_dir,
                        None,
                    );
                    Err(Box::new(
                        WebFailureDiag::classify(
                            "Apply & Restart",
                            &ep,
                            &start_err,
                            None,
                            store_dir,
                            None,
                        )
                        .with_surviving_note(note),
                    ))
                }
            }
        }
    }
}

fn restoration_error(original: String, restored: Result<(), String>) -> String {
    match restored {
        Ok(()) => original,
        Err(e) => format!("{original} Configuration rollback failed: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live(dir: &Path) -> WebStatusFile {
        let status = WebStatusFile {
            running: true,
            pid: Some(std::process::id()),
            http_addr: Some("127.0.0.1:42421".into()),
            ..Default::default()
        };
        std::fs::create_dir_all(dir.join("web")).unwrap();
        std::fs::write(
            super::super::state::status_path(dir),
            serde_json::to_vec(&status).unwrap(),
        )
        .unwrap();
        status
    }

    #[test]
    fn failed_stop_restores_exact_saved_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let live = live(dir.path());
        let saved = b"{\"http_only_addr\":\"127.0.0.1:42421\"}\n";
        std::fs::write(WebConfigFile::path(dir.path()), saved).unwrap();
        let cfg = WebConfigFile {
            local_enabled: Some(false),
            ..Default::default()
        };
        let err = apply_with_service(dir.path(), cfg, false, live, |start| {
            assert!(!start);
            Err("stop denied".into())
        })
        .unwrap_err();
        assert!(err.cause.contains("stop denied"));
        assert!(err.surviving_listener.unwrap().contains("42421"));
        assert_eq!(
            std::fs::read(WebConfigFile::path(dir.path())).unwrap(),
            saved
        );
    }

    #[test]
    fn disabled_configuration_does_not_start_a_service() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = WebConfigFile {
            local_enabled: Some(false),
            ..Default::default()
        };
        let (status, note) =
            apply_with_service(dir.path(), cfg, true, WebStatusFile::default(), |_| {
                panic!("disabled configuration must not start")
            })
            .unwrap();
        assert!(!status.running);
        assert!(note.contains("disabled"));
    }

    #[test]
    fn failed_initial_start_removes_new_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = WebConfigFile {
            http_only_addr: "127.0.0.1:0".into(),
            ..Default::default()
        };
        apply_with_service(dir.path(), cfg, true, WebStatusFile::default(), |start| {
            if start {
                Err("startup failed".into())
            } else {
                Ok(WebStatusFile::default())
            }
        })
        .unwrap_err();
        assert!(!WebConfigFile::path(dir.path()).exists());
    }

    #[test]
    fn failed_config_restoration_does_not_restart_new_settings() {
        let dir = tempfile::tempdir().unwrap();
        let live = live(dir.path());
        WebConfigFile::default().save(dir.path()).unwrap();
        let cfg = WebConfigFile {
            http_only_addr: "127.0.0.1:0".into(),
            ..Default::default()
        };
        let mut calls = Vec::new();
        let err = apply_with_service(dir.path(), cfg, true, live, |start| {
            calls.push(start);
            match calls.len() {
                1 | 3 => Ok(WebStatusFile::default()),
                2 => {
                    let path = WebConfigFile::path(dir.path());
                    std::fs::remove_file(&path).unwrap();
                    std::fs::create_dir(path).unwrap();
                    Err("startup failed".into())
                }
                _ => panic!("must not launch with unrestored configuration"),
            }
        })
        .unwrap_err();
        assert_eq!(calls, [false, true, false]);
        assert!(err.cause.contains("Configuration rollback failed"));
    }

    #[test]
    fn rollback_restarts_actual_launch_and_preserves_independent_saved_edits() {
        for saved_exists in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut live = live(dir.path());
            let active = WebConfigFile {
                http_only_addr: "127.0.0.1:42421".into(),
                ..Default::default()
            };
            live.launch_config = Some(active.clone());
            let path = WebConfigFile::path(dir.path());
            let saved = b"{\"http_only_addr\":\"127.0.0.1:42422\"}\n";
            if saved_exists {
                std::fs::write(&path, saved).unwrap();
            }
            let edited = WebConfigFile {
                http_only_addr: "127.0.0.1:0".into(),
                ..Default::default()
            };
            let mut calls = Vec::new();
            let err = apply_with_service(dir.path(), edited, true, live.clone(), |start| {
                calls.push(start);
                match calls.len() {
                    1 | 3 => Ok(WebStatusFile::default()),
                    2 => Err("replacement failed".into()),
                    4 => {
                        assert_eq!(WebConfigFile::load(dir.path()), active);
                        Ok(live.clone())
                    }
                    _ => panic!("unexpected service operation"),
                }
            })
            .unwrap_err();
            assert_eq!(calls, [false, true, false, true]);
            assert!(err.surviving_listener.unwrap().contains("42421"));
            if saved_exists {
                assert_eq!(std::fs::read(&path).unwrap(), saved);
            } else {
                assert!(!path.exists());
            }
        }
    }

    #[test]
    fn failed_restart_restores_config_before_restarting_previous_listener() {
        let dir = tempfile::tempdir().unwrap();
        let live = live(dir.path());
        let previous = WebConfigFile {
            http_only_addr: "127.0.0.1:42421".into(),
            ..Default::default()
        };
        previous.save(dir.path()).unwrap();
        let cfg = WebConfigFile {
            http_only_addr: "127.0.0.1:0".into(),
            ..Default::default()
        };
        let mut calls = Vec::new();
        let err = apply_with_service(dir.path(), cfg, true, live.clone(), |start| {
            calls.push(start);
            match calls.len() {
                1 => Ok(WebStatusFile::default()),
                2 => Err("post-stop startup failure".into()),
                3 => Ok(WebStatusFile::default()),
                4 => {
                    assert_eq!(WebConfigFile::load(dir.path()), previous);
                    Ok(live.clone())
                }
                _ => panic!("unexpected service operation"),
            }
        })
        .unwrap_err();
        assert_eq!(calls, [false, true, false, true]);
        assert!(err.cause.contains("post-stop startup failure"));
        assert!(err.surviving_listener.unwrap().contains("Rolled back"));
    }
}
