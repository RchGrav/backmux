//! Read-only account discovery for a single registry entry.
use super::{probe_timeout, run_probe, CancelPipe, ProbeSandbox, SignInState};
use crate::acp::{
    discover::{is_package_runner_argv, open_store_vault},
    harnesses::find_harness,
    prepared::resolve_package,
    registry::{AgentAvailability, AgentEntry, InstallSource},
};
use serde::Serialize;
use std::path::Path;

#[derive(Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountState {
    Authenticated,
    Unauthenticated,
    NotRequired,
    Unsupported,
    NeedsAdapter,
    SandboxUnavailable,
    TimedOut,
    Cancelled,
    Failed,
    #[default]
    Unknown,
}

#[derive(Debug, Serialize)]
pub struct Account {
    pub label: String,
    pub active: Option<bool>,
    pub description: Option<String>,
    pub kind: Option<String>,
    pub plan: Option<String>,
}

#[derive(Debug, Default, Serialize)]
pub struct AccountReport {
    pub state: AccountState,
    pub supported: Option<bool>,
    pub logout: Option<&'static str>,
    pub accounts: Vec<Account>,
    pub methods: Vec<String>,
}

impl AccountReport {
    pub(crate) fn read_accounts(&mut self, result: &serde_json::Value) {
        self.accounts = result["accounts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| {
                let label = a["label"].as_str()?.trim();
                (!label.is_empty()).then(|| Account {
                    label: label.to_owned(),
                    active: a["active"].as_bool(),
                    description: a["description"].as_str().map(str::to_owned),
                    kind: a
                        .pointer("/_meta/claudeCode/kind")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned),
                    plan: a
                        .pointer("/_meta/claudeCode/plan")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned),
                })
            })
            .collect();
    }
}

/// Ask the installed adapter for display labels. Never install a package or create a session.
pub fn agent_accounts(
    entry: &AgentEntry,
    store: &Path,
    cwd: &Path,
    sandbox: &ProbeSandbox,
    cancel: &CancelPipe,
) -> AccountReport {
    let mut report = AccountReport::default();
    let AgentAvailability::Installed {
        argv, env, source, ..
    } = &entry.availability
    else {
        report.state = AccountState::NeedsAdapter;
        return report;
    };
    let mut argv = argv.clone();
    if is_package_runner_argv(&argv) {
        let cache = sandbox
            .home
            .join(".cache/backmux/eval")
            .join(&entry.agent.id);
        if *source != InstallSource::ApprovedPackage
            || resolve_package(&entry.agent.id, &cache, &cache, &mut argv).is_err()
            || is_package_runner_argv(&argv)
        {
            report.state = AccountState::NeedsAdapter;
            return report;
        }
    }
    let vault = open_store_vault(Some(store));
    let masker = vault.as_ref().and_then(|v| v.masker().ok());
    if masker.is_none() && store.join("vault").exists() {
        report.state = AccountState::Failed;
        return report;
    }
    let mut env = env.clone();
    if let Some(spec) = find_harness(&entry.agent.id) {
        env.extend(spec.resolve_env(vault.as_ref()));
    }
    let state = run_probe(
        &argv,
        &env,
        cwd,
        probe_timeout(),
        cancel,
        Some(sandbox),
        Some(&mut report),
    );
    report.state = match state {
        _ if cancel.is_cancelled() => {
            return AccountReport {
                state: AccountState::Cancelled,
                ..Default::default()
            }
        }
        SignInState::SignedIn => AccountState::Authenticated,
        SignInState::SignedOut { .. } => AccountState::Unauthenticated,
        SignInState::NotRequired => AccountState::NotRequired,
        SignInState::NotChecked if report.supported == Some(false) => AccountState::Unsupported,
        SignInState::NotChecked => AccountState::Unknown,
        SignInState::TimedOut => AccountState::TimedOut,
        SignInState::SandboxUnavailable { .. } | SignInState::SandboxFailed(_) => {
            AccountState::SandboxUnavailable
        }
        _ => AccountState::Failed,
    };
    for label in report
        .methods
        .iter_mut()
        .chain(report.accounts.iter_mut().flat_map(|a| {
            std::iter::once(&mut a.label)
                .chain(&mut a.description)
                .chain(&mut a.kind)
                .chain(&mut a.plan)
        }))
    {
        if let Some(m) = &masker {
            *label = m.mask_str(label);
        }
        label.retain(|c| !c.is_control());
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::Vault;
    use serde_json::json;

    #[test]
    fn provider_discovery_checks_only_advertised_status_and_never_opens_a_session() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        let sandbox = ProbeSandbox {
            home: cwd.into(),
            sandbox_mode: Some(false),
            policy_name: None,
            spawner: None,
            setup_cmd: String::new(),
        };
        let mut vault = Vault::open(cwd.join("vault")).unwrap();
        vault.set("test", "private-test-token").unwrap();
        let script = r#"
import json, sys
for line in sys.stdin:
    req = json.loads(line)
    with open('calls', 'a') as f:
        print(req['method'], file=f)
    if req['method'] == 'initialize':
        if req['params']['protocolVersion'] == 2:
            assert req['params']['capabilities']['auth']['terminal'] == {}
            print(json.dumps({'jsonrpc':'2.0','id':req['id'],'error':{'code':-32022,'data':{'supported':[1]}}}),flush=True)
            continue
        assert req['params']['clientCapabilities']['session']['configOptions']['boolean'] == {}
        caps = {'auth': {'status': {}}} if sys.argv[1] != 'unsupported' else {}
        result = {'protocolVersion': 1, 'agentCapabilities': caps, 'authMethods':[{'id':'login','name':'Browser','args':['private-argument']}]}
    else:
        result = {'state': sys.argv[1], 'accounts': [
            {'label':'Team plan','active':True,'description':'OAuth token','_meta':{'claudeCode':{'kind':'account','plan':'team'}}},
            {'label':'Key private-test-token','active':False},
            {'email':'private-address'}]}
    if sys.argv[1] == "delayed" and req['method'] == 'auth/status':
        print(json.dumps({'jsonrpc':'2.0','id':req['id'],'result':{'state':'unknown'}}),flush=True)
        result['state']='authenticated'
        print(json.dumps({'jsonrpc':'2.0','method':'auth/status_update','params':result}),flush=True)
    else:
        print(json.dumps({'jsonrpc':'2.0','id':req['id'],'result':result}),flush=True)
"#;
        for (mode, expected) in [
            ("delayed", AccountState::Authenticated),
            ("unsupported", AccountState::Unsupported),
            ("unknown", AccountState::Unknown),
            ("authenticated", AccountState::Authenticated),
            ("unauthenticated", AccountState::Unauthenticated),
        ] {
            let entry = AgentEntry {
                agent: serde_json::from_value(json!({"id":"example"})).unwrap(),
                availability: AgentAvailability::Installed {
                    source: InstallSource::Path("/usr/bin/python3".into()),
                    argv: vec!["python3".into(), "-c".into(), script.into(), mode.into()],
                    env: vec![],
                    registry_changed: false,
                },
            };
            std::fs::write(cwd.join("calls"), "").unwrap();
            let r = agent_accounts(&entry, cwd, cwd, &sandbox, &CancelPipe::new().unwrap());
            assert_eq!(r.state, expected, "{mode}");
            assert_eq!(r.methods, ["Browser"]);
            assert!(!json!(r).to_string().contains("private-"));
            let calls = std::fs::read_to_string(cwd.join("calls")).unwrap();
            if mode == "unsupported" {
                assert_eq!(calls, "initialize\ninitialize\n");
            } else {
                assert_eq!(calls, "initialize\ninitialize\nauth/status\n");
                assert_eq!(r.accounts.len(), 2);
                assert_eq!(r.accounts[0].label, "Team plan");
                assert_eq!(r.accounts[0].active, Some(true));
                assert_eq!(r.accounts[0].description.as_deref(), Some("OAuth token"));
                assert_eq!(r.accounts[0].kind.as_deref(), Some("account"));
                assert_eq!(r.accounts[0].plan.as_deref(), Some("team"));
                assert_eq!(r.accounts[1].active, Some(false));
            }
        }
    }
}
