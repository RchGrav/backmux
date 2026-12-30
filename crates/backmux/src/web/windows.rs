//! WSL LAN sharing. Linux stores the requested endpoint. Only an elevated
//! Windows ownership record authorizes removal of an existing forward.
use super::{
    acme::write_atomic_private,
    state::{read_live_status, WebConfigFile},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const PS: &str = "/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe";
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Interface {
    host: Ipv4Addr,
    idx: u32,
    prefix: u8,
    firewall: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Plan {
    mirrored: bool,
    nic: Interface,
    guest: Ipv4Addr,
    port: u16,
}
impl Plan {
    pub(crate) fn description(&self) -> String {
        let mode = if self.mirrored {
            "Mirrored"
        } else {
            "NAT forward"
        };
        format!(
            "{mode} • Private interface {} • https://{}:{} → {}:{} • {} • local subnet only",
            self.nic.idx, self.nic.host, self.port, self.guest, self.port, self.nic.firewall
        )
    }
    fn parameters(&self) -> String {
        let mask = u32::MAX
            .checked_shl(32 - self.nic.prefix as u32)
            .unwrap_or(0);
        let network = Ipv4Addr::from(u32::from(self.nic.host) & mask);
        format!("$mirrored=${}; $desktop='{}'; $guest='{}'; $port={}; $idx={}; $prefix={}; $subnet='{network}/{}';",
        self.mirrored,self.nic.host,self.guest,self.port,self.nic.idx,self.nic.prefix,self.nic.prefix)
    }
}
fn path(store: &Path) -> PathBuf {
    store.join("web/windows-share.json")
}
pub(crate) fn saved(store: &Path) -> Option<Plan> {
    serde_json::from_slice(&std::fs::read(path(store)).ok()?).ok()
}
fn powershell(script: &str) -> Result<String, String> {
    let mut command = Command::new(PS);
    if let Some(sock) = super::browser::interop_sockets()
        .into_iter()
        .find(|p| p.exists())
    {
        command.env("WSL_INTEROP", sock);
    }
    let out = command
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            script,
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Windows PowerShell unavailable. Check WSL interop. {e}"))?;
    if !out.status.success() {
        return Err(failure(out.status.code(), &out.stderr));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
fn failure(code: Option<i32>, stderr: &[u8]) -> String {
    match code {
        Some(10) => {
            "Windows approval declined or unavailable. No changes requested from Windows.".into()
        }
        Some(11) => "Windows port in use. Choose a free LAN port and retry.".into(),
        Some(12) => "Windows network changed. Preview sharing again.".into(),
        Some(13) => {
            "Windows could not apply sharing. Check firewall policy and IP Helper, then retry."
                .into()
        }
        _ => format!(
            "Windows check failed. {}",
            String::from_utf8_lossy(stderr)
                .lines()
                .next()
                .unwrap_or("Check WSL interop.")
        ),
    }
}
fn plan(mode: &str, nic: Interface, guest: Ipv4Addr, listener: SocketAddr) -> Result<Plan, String> {
    let mirrored = match mode {
        "mirrored" => true,
        "nat" => false,
        _ => return Err("Expected NAT or mirrored WSL networking.".into()),
    };
    if !nic.host.is_private()
        || !guest.is_private()
        || !(8..=32).contains(&nic.prefix)
        || mirrored != (guest == nic.host)
    {
        return Err("Cannot confirm a Private LAN route between Windows and WSL.".into());
    }
    if listener.port() == 0
        || !listener.is_ipv4()
        || !(listener.ip().is_unspecified() || listener.ip() == guest)
    {
        return Err(format!(
            "Select LAN IP {guest} or 0.0.0.0 and a fixed HTTPS port. Loopback cannot be shared."
        ));
    }
    Ok(Plan {
        mirrored,
        nic,
        guest,
        port: listener.port(),
    })
}
fn detect(listener: SocketAddr) -> Result<Plan, String> {
    let out = Command::new("wslinfo")
        .arg("--networking-mode")
        .output()
        .map_err(|_| "Windows sharing requires WSL 2 with wslinfo.")?;
    let mode = String::from_utf8_lossy(&out.stdout)
        .trim()
        .to_ascii_lowercase();
    if !out.status.success() || !matches!(mode.as_str(), "mirrored" | "nat") {
        return Err("Unsupported WSL mode. Use NAT or mirrored networking.".into());
    }
    let text = powershell(&format!(
        "$mirrored=${};\n{}",
        mode == "mirrored",
        include_str!("windows_probe.ps1")
    ))?;
    let nic: Interface =
        serde_json::from_str(&text).map_err(|_| "Cannot read Windows Private interface.")?;
    // UDP connect only asks the kernel which source address would reach this interface.
    let route = || -> std::io::Result<_> {
        let s = UdpSocket::bind("0.0.0.0:0")?;
        s.connect((nic.host, 443))?;
        s.local_addr()
    };
    let SocketAddr::V4(a) = route().map_err(|e| e.to_string())? else {
        return Err("IPv4 route required.".into());
    };
    plan(&mode, nic, *a.ip(), listener)
}
fn listener(store: &Path) -> Result<SocketAddr, String> {
    let cfg = WebConfigFile::load(store);
    let st = read_live_status(store);
    let addr = cfg
        .lan_addr
        .filter(|_| cfg.is_local_enabled())
        .ok_or("Enable Local > LAN access first.")?;
    if !st.running
        || !st.uses_lan_ca
        || st.https_addr != Some(addr.to_string())
        || !super::service::is_current(store, &st)?
    {
        return Err("Start or restart the managed LAN HTTPS server first.".into());
    }
    Ok(addr)
}
pub(crate) fn preview(store: &Path) -> Result<Plan, String> {
    detect(listener(store)?)
}

fn ownership_key(store: &Path) -> Result<String, String> {
    let mut hash = Sha256::new();
    hash.update(
        std::fs::canonicalize(store)
            .map_err(|e| e.to_string())?
            .as_os_str()
            .as_encoded_bytes(),
    );
    hash.update(std::fs::read("/etc/machine-id").map_err(|e| e.to_string())?);
    Ok(format!("{:x}", hash.finalize()))
}

fn installed(store: &Path, p: &Plan) -> Result<bool, String> {
    let script = format!(
        "$owner='{}'; {}\n{}",
        ownership_key(store)?,
        p.parameters(),
        include_str!("windows_check.ps1")
    );
    Ok(powershell(&script)? == "OK")
}

fn apply(store: &Path, request: Option<&Plan>) -> Result<(), String> {
    let owner = ownership_key(store)?;
    let parameters = request.map(Plan::parameters).unwrap_or_default();
    // Never run a writable script file as administrator. Only validated IP
    // literals, numbers, booleans and the store digest cross this boundary.
    let script = format!(
        r#"
$body = @'
$owner='{owner}'; $remove=${}; {parameters}
{}
'@
$encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($body))
try {{
    $child = Start-Process -FilePath "$PSHOME\powershell.exe" -ArgumentList "-NoProfile -NonInteractive -EncodedCommand $encoded" -Verb RunAs -Wait -PassThru -ErrorAction Stop
    exit $child.ExitCode
}} catch {{ exit 10 }}
"#,
        request.is_none(),
        include_str!("windows_share.ps1")
    );
    powershell(&script).map(|_| ())
}
fn install(store: &Path, p: &Plan) -> Result<(), String> {
    with_receipt(store, p, || apply(store, Some(p)))
}

fn with_receipt(
    store: &Path,
    p: &Plan,
    commit: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    // A failed local write must never tear down a working Windows share.
    // Keep the previous receipt available until Windows accepts the change.
    let receipt = path(store);
    let previous = match std::fs::read(&receipt) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.to_string()),
    };
    let bytes = serde_json::to_vec(p).map_err(|e| e.to_string())?;
    write_atomic_private(&receipt, &bytes)?;
    if let Err(error) = commit() {
        let rollback = match previous {
            Some(bytes) => write_atomic_private(&receipt, &bytes),
            None => std::fs::remove_file(&receipt).map_err(|e| e.to_string()),
        };
        rollback.map_err(|e| format!("{error} Cannot restore the saved Windows settings. {e}"))?;
        return Err(error);
    }
    Ok(())
}
pub(crate) fn enable(store: &Path, project: Option<&Path>, p: Plan) -> Result<(), String> {
    if preview(store)? != p {
        return Err("Network or listener changed. Preview sharing again.".into());
    }
    let replacing = saved(store).is_some();
    install(store, &p)?;
    if !p.mirrored {
        if let Err(error) = super::service::restart_service(store, project) {
            if replacing {
                return Err(format!(
                    "Windows sharing updated. Could not restart LAN HTTPS. {error}"
                ));
            }
            disable(store)?;
            return Err(format!(
                "Windows sharing removed. Could not restart LAN HTTPS. {error}"
            ));
        }
    }
    Ok(())
}
pub(crate) fn disable(store: &Path) -> Result<(), String> {
    if path(store).try_exists().map_err(|e| e.to_string())? {
        apply(store, None)?;
        std::fs::remove_file(path(store)).map_err(|e| e.to_string())?;
    }
    Ok(())
}
pub(super) fn reconcile(store: &Path, cfg: &WebConfigFile) -> Result<Option<Ipv4Addr>, String> {
    let Some(old) = saved(store) else {
        return Ok(None);
    };
    let Some(addr) = cfg.lan_addr.filter(|_| cfg.is_local_enabled()) else {
        disable(store)?;
        return Ok(None);
    };
    let new = detect(addr)?;
    if new != old || !installed(store, &new)? {
        install(store, &new)?
    }
    Ok(Some(new.nic.host))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn settings(mode: &str, guest: &str, addr: &str) -> Result<Plan, String> {
        plan(
            mode,
            Interface {
                host: "192.168.1.9".parse().unwrap(),
                idx: 3,
                prefix: 24,
                firewall: "Private".into(),
            },
            guest.parse().unwrap(),
            addr.parse().unwrap(),
        )
    }
    #[test]
    fn rejected_share_restores_the_exact_previous_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path();
        let first = settings("nat", "172.22.1.2", "0.0.0.0:8443").unwrap();
        let second = settings("nat", "172.22.2.4", "0.0.0.0:9443").unwrap();
        let declined = || Err(failure(Some(10), b""));
        assert!(with_receipt(store, &first, declined).is_err());
        assert!(!path(store).exists());
        with_receipt(store, &first, || Ok(())).unwrap();
        let before = std::fs::read(path(store)).unwrap();
        for code in [10, 11, 12, 13] {
            assert!(with_receipt(store, &second, || Err(failure(Some(code), b""))).is_err());
            assert_eq!(std::fs::read(path(store)).unwrap(), before);
        }
        with_receipt(store, &second, || Ok(())).unwrap();
        assert_eq!(saved(store), Some(second));
    }
    #[test]
    fn approval_and_collision_are_actionable() {
        assert!(failure(Some(10), b"").contains("declined"));
        assert!(failure(Some(11), b"").contains("port in use"));
    }
    #[test]
    fn mirrored_and_nat_require_distinct_routes_and_never_grant_operator() {
        let addr = "0.0.0.0:8443";
        let m = settings("mirrored", "192.168.1.9", addr).unwrap();
        let n = settings("nat", "172.20.3.2", addr).unwrap();
        assert!(m.parameters().contains("$mirrored=$true"));
        assert!(n.parameters().contains("192.168.1.0/24"));
        assert!(n.description().contains("https://192.168.1.9:8443"));
        assert_ne!(n, settings("nat", "172.20.3.3", addr).unwrap());
        assert_ne!(n, settings("nat", "172.20.3.2", "0.0.0.0:9443").unwrap());
        assert!(settings("nat", "192.168.1.9", addr).is_err());
        assert!(settings("mirrored", "172.20.3.2", addr).is_err());
        assert!(settings("nat", "172.20.3.2", "127.0.0.1:8443").is_err());
        let peer = Some("172.20.3.1".parse().unwrap());
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("host", "localhost".parse().unwrap());
        assert!(!super::super::auth::can_auto_bootstrap_loopback(
            false, false, peer, peer, &headers
        ));
    }
    #[test]
    #[ignore = "requires WSL and a Private Windows interface, read only"]
    fn read_only_preview() {
        println!(
            "{}",
            detect("0.0.0.0:8443".parse().unwrap())
                .unwrap()
                .description()
        );
    }
}
