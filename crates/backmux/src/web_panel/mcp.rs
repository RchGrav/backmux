//! Todo service and outbound tunnel controls in the Server window.
use super::{help_cards::HelpCard, Field, WebAction, WebPanel};

pub(super) const FIELDS: &[Field] = &[
    Field::TodoEnabled,
    Field::TodoProject,
    Field::TodoEndpoint,
    Field::TunnelService,
    Field::TunnelId,
    Field::TunnelClient,
    Field::TunnelToken,
    Field::TunnelSettings,
    Field::ChatGptPlugins,
    Field::TunnelRunning,
    Field::TunnelConnected,
    Field::TunnelDiscovery,
    Field::TunnelLastCall,
    Field::TunnelDiagnostic,
    Field::TunnelRestart,
];

impl WebPanel {
    #[cfg(feature = "ai")]
    fn persist_todo_settings(&mut self) -> Result<(), String> {
        // MCP service selection applies immediately without publishing unrelated
        // unapplied listener edits from the Guided/Advanced draft.
        let mut cfg = crate::web::state::WebConfigFile::load(&self.store_dir);
        cfg.todo_mcp_enabled = self.draft.todo_mcp_enabled;
        cfg.todo_mcp_project = self.draft.todo_mcp_project.clone();
        cfg.save(&self.store_dir)?;
        self.saved = cfg;
        self.mark_draft_edited();
        Ok(())
    }

    #[cfg(feature = "ai")]
    fn run_mcp_job(
        &mut self,
        message: &'static str,
        work: impl FnOnce() -> Result<String, String> + Send + 'static,
    ) -> WebAction {
        let store = self.store_dir.clone();
        self.run_named_job(message, message, move || {
            work().map_err(|e| {
                Box::new(crate::web::diag::WebFailureDiag::classify(
                    "MCP", "", &e, None, &store, None,
                ))
            })
        })
    }
    pub(super) fn mcp_field_value(&self, field: Field) -> String {
        let tunnel = &self.tunnel_summary;
        let yes_no = |value: &serde_json::Value| {
            if value.as_bool() == Some(true) {
                "yes"
            } else {
                "no"
            }
        };
        match field {
            Field::TodoEnabled => if self.draft.todo_mcp_enabled {
                "[x] enabled"
            } else {
                "[ ] disabled"
            }
            .into(),
            Field::TodoProject => self
                .draft
                .todo_mcp_project
                .clone()
                .or_else(|| self.status.todo_mcp_project.clone())
                .or_else(|| self.project_root.as_ref().map(|p| p.display().to_string()))
                .unwrap_or_else(|| "(current project)".into()),
            Field::TodoEndpoint => {
                let fallback = format!(
                    "{}/mcp/todo",
                    self.status
                        .public_url
                        .clone()
                        .unwrap_or_else(|| crate::web::manage::local_base_url(
                            &self.status,
                            &self.draft
                        ))
                        .trim_end_matches('/')
                );
                let endpoint = self.mcp_summary["endpoint"].as_str().unwrap_or(&fallback);
                let state = if !self.draft.todo_mcp_enabled {
                    "disabled"
                } else if self.status.running {
                    "active"
                } else {
                    "server stopped"
                };
                format!("{endpoint} ({state})")
            }
            Field::TunnelService => if tunnel["running"]["active"] == true {
                "[x] Stop private tunnel"
            } else {
                "[ ] Start private tunnel"
            }
            .into(),
            Field::TunnelRestart => "Restart private tunnel".into(),
            Field::TunnelId | Field::TunnelClient => self.tunnel_config_value(field),
            Field::TunnelToken => if tunnel["links"]["credential_present"] == true {
                "Stored in Vault (Enter to replace)"
            } else {
                "Enter runtime API key (saved in Vault)"
            }
            .into(),
            Field::TunnelSettings => {
                "https://platform.openai.com/settings/organization/tunnels".into()
            }
            Field::ChatGptPlugins => "https://chatgpt.com/plugins".into(),
            Field::TunnelRunning
            | Field::TunnelConnected
            | Field::TunnelDiscovery
            | Field::TunnelLastCall
            | Field::TunnelDiagnostic
                if tunnel.is_null() =>
            {
                "Checking status…".into()
            }
            Field::TunnelRunning => yes_no(&tunnel["running"]["active"]).into(),
            Field::TunnelConnected => yes_no(&tunnel["connected"]["active"]).into(),
            Field::TunnelDiscovery => format!(
                "{} ({} tools)",
                yes_no(&tunnel["discovery"]["completed"]),
                tunnel["discovery"]["tool_count"].as_u64().unwrap_or(0)
            ),
            Field::TunnelLastCall => match tunnel["last_call"]["tool"].as_str() {
                Some(tool) => format!(
                    "{tool}: {}",
                    match tunnel["last_call"]["ok"].as_bool() {
                        Some(true) => "succeeded",
                        Some(false) => "failed",
                        None => "pending",
                    }
                ),
                None => "No tool call observed".into(),
            },
            Field::TunnelDiagnostic => format!(
                "{}: {}",
                tunnel["diagnostics"]["category"]
                    .as_str()
                    .unwrap_or("unavailable"),
                tunnel["diagnostics"]["message"]
                    .as_str()
                    .unwrap_or("Requires an AI-enabled build")
            ),
            _ => String::new(),
        }
    }

    #[cfg(feature = "ai")]
    fn tunnel_config_value(&self, field: Field) -> String {
        let cfg = crate::mcp::tunnel::TunnelConfigFile::load(&self.store_dir);
        if field == Field::TunnelId {
            cfg.tunnel_id
        } else {
            cfg.client_path
        }
    }

    #[cfg(not(feature = "ai"))]
    fn tunnel_config_value(&self, _field: Field) -> String {
        "Unavailable in this build".into()
    }

    #[cfg(feature = "ai")]
    pub(super) fn activate_mcp(&mut self, field: Field) -> WebAction {
        use crate::mcp::tunnel;
        match field {
            Field::TodoEnabled => {
                self.draft.todo_mcp_enabled = !self.draft.todo_mcp_enabled;
                match self.persist_todo_settings() {
                    Ok(_) => {
                        self.refresh();
                        self.report("Todo HTTP service selection saved")
                    }
                    Err(e) => self.report(e),
                }
            }
            Field::TodoProject | Field::TunnelId | Field::TunnelClient | Field::TunnelToken => {
                self.cancel_edit();
                self.notice = None;
                self.edit_buf = match field {
                    Field::TunnelToken => String::new(),
                    Field::TodoProject => self.draft.todo_mcp_project.clone().unwrap_or_default(),
                    _ => self.tunnel_config_value(field),
                };
                self.edit_cursor = self.edit_buf.len();
                self.editing = Some(field);
                WebAction::Redraw
            }
            Field::TunnelService | Field::TunnelRestart => {
                let stop = field == Field::TunnelService
                    && self.tunnel_summary["running"]["active"] == true;
                let dir = self.store_dir.clone();
                let project = self
                    .draft
                    .todo_mcp_project
                    .as_ref()
                    .map(std::path::PathBuf::from)
                    .or_else(|| self.project_root.clone());
                self.run_mcp_job("Updating private MCP tunnel…", move || {
                    let status = if stop {
                        tunnel::stop_tunnel_service(&dir)
                    } else if field == Field::TunnelRestart {
                        tunnel::restart_tunnel_service(&dir, project.as_deref())
                    } else {
                        tunnel::start_tunnel_service(&dir, project.as_deref())
                    }?;
                    Ok(if status.connected.active {
                        "Private MCP tunnel connected"
                    } else if status.running.active {
                        "Private MCP tunnel running; connection not yet verified"
                    } else {
                        "Private MCP tunnel stopped"
                    }
                    .into())
                })
            }
            Field::TunnelSettings | Field::ChatGptPlugins => {
                let url = self.mcp_field_value(field);
                self.run_mcp_job("Opening setup page…", move || {
                    match crate::web::browser::open_browser_url(&url) {
                        Ok(()) => Ok(format!("Opened {url}")),
                        Err(_) => Ok(format!("Open on your desktop: {url}")),
                    }
                })
            }
            _ => self.report(self.mcp_field_value(field)),
        }
    }

    #[cfg(not(feature = "ai"))]
    pub(super) fn activate_mcp(&mut self, _field: Field) -> WebAction {
        self.report("Todo MCP requires an AI-enabled Backmux build")
    }

    pub(super) fn mcp_edit_key(&mut self, field: Field, key: &[u8]) -> WebAction {
        match key {
            b"\x1b" => {
                self.cancel_edit();
                WebAction::Redraw
            }
            b"\r" | b"\n" => {
                let value = zeroize::Zeroizing::new(self.edit_buf.trim().to_owned());
                let result = self.save_mcp_field(field, &value);
                if let Err(error) = result {
                    return self.report(error);
                }
                self.cancel_edit();
                self.refresh();
                self.report("Saved. Restart a running tunnel to apply tunnel settings.")
            }
            _ => self.edit_text(key),
        }
    }

    #[cfg(feature = "ai")]
    fn save_mcp_field(&mut self, field: Field, value: &str) -> Result<(), String> {
        use crate::mcp::tunnel::{store_tunnel_secret, TunnelConfigFile};
        if field == Field::TodoProject {
            self.draft.todo_mcp_project = if value.is_empty() {
                None
            } else {
                let entry = crate::api::projects::resolve_registered_project_strict(
                    &self.store_dir,
                    self.project_root.as_deref(),
                    value,
                )?;
                Some(entry.root.display().to_string())
            };
            self.persist_todo_settings()?;
        } else {
            let mut cfg = TunnelConfigFile::load(&self.store_dir);
            match field {
                Field::TunnelToken => {
                    if value.is_empty() {
                        return Err("Enter a runtime API key or press Esc to cancel.".into());
                    }
                    store_tunnel_secret(&self.store_dir, &cfg.vault_secret, value)?;
                }
                Field::TunnelId => cfg.tunnel_id = value.to_owned(),
                Field::TunnelClient => cfg.client_path = value.into(),
                _ => return Err("This MCP field is read-only.".into()),
            }
            cfg.save(&self.store_dir)?;
        }
        Ok(())
    }

    #[cfg(not(feature = "ai"))]
    fn save_mcp_field(&mut self, _field: Field, _value: &str) -> Result<(), String> {
        Err("Todo MCP requires an AI-enabled Backmux build".into())
    }
}

pub(super) fn help_card(field: Field) -> HelpCard {
    if matches!(
        field,
        Field::TodoEnabled | Field::TodoProject | Field::TodoEndpoint
    ) {
        HelpCard {
            title: "Todo MCP service",
            body: &[
                "Enable Todo HTTP to expose scoped Todo tools at /mcp/todo on the existing web listener. The full MCP broker remains separate.",
                "Set Todo project to a registered project name or path. Empty uses the server's current project. The direct endpoint needs a running listener and client authentication; remote clients use MCP OAuth, independently of browser login.",
                "For a private connection with web sharing stopped, configure the outbound tunnel below. Local clients can use backmux mcp --todo -C PROJECT over stdio.",
            ],
        }
    } else {
        HelpCard {
            title: "Private ChatGPT MCP tunnel",
            body: &[
                "Install the official OpenAI tunnel-client executable and select its path in Tunnel client.",
                "Installation: https://developers.openai.com/api/docs/guides/secure-mcp-tunnels",
                "Open Tunnel settings to create a workspace-associated tunnel. Enter its tunnel ID and runtime API key here. Backmux saves the key in its local Vault and never displays it.",
                "Start Private tunnel. Its default target is local Todo stdio; it does not require inbound web sharing. Reconnect restarts the managed tunnel process.",
                "Open ChatGPT Plugins, choose Add custom MCP server > Tunnel, and select the associated workspace tunnel.",
                "Running reports the local process. Connected reports relay connectivity. Discovery and Last call report observed client activity separately. Account or workspace access failures appear in Tunnel status.",
                "https://platform.openai.com/settings/organization/tunnels",
                "https://chatgpt.com/plugins",
            ],
        }
    }
}
