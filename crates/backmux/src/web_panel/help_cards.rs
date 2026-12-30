//! Plain-English 4-part help cards for the Server panel (`?` Help Mode).
//! The `PROXY protocol` card reproduces the user's exact specification verbatim.
use super::Field;

pub struct HelpCard {
    pub title: &'static str,
    pub body: &'static [&'static str],
}

pub fn help_card_for(field: Field) -> HelpCard {
    match field {
        Field::ProxyProtocol => HelpCard {
            title: "PROXY protocol",
            body: &[
                "The PROXY protocol option tells a web server whether to read a small metadata header prepended to the start of a TCP stream before normal traffic begins.",
                "",
                "What it does",
                "• Preserves real client IPs: When a reverse proxy or load balancer (such as HAProxy or NGINX) forwards TCP traffic at Layer 4, the web server normally sees the proxy's IP address instead of the user's. The PROXY protocol injects the original client IP and port into a header right after the TCP handshake.",
                "• Works with encrypted traffic: Because it sits at the TCP transport layer, it passes client IP details even during TLS passthrough when the proxy does not decrypt HTTPS traffic (unlike HTTP headers such as X-Forwarded-For).",
                "",
                "How the On/Off switch behaves",
                "• ON: The server expects every incoming connection on that port to start with a PROXY protocol header. Standard connections without this header will fail with a protocol error.",
                "• OFF: The server expects standard HTTP or TLS bytes immediately. If a proxy sends a PROXY header while this is off, the server will reject the connection as malformed.",
                "",
                "Security caveat",
                "Never enable it on a port exposed directly to the public internet without firewall restrictions, as any external client could spoof their own IP address by manually sending a forged PROXY header.",
            ],
        },
        Field::GuidedScope => HelpCard {
            title: "Guided sharing scope",
            body: &[
                "Guided and Advanced edit the same Server configuration without resetting custom addresses or ports.",
                "",
                "What it does",
                "• This computer: Binds loopback HTTP (127.0.0.1 or [::1]) for direct local browser access without pasting a token.",
                "• Local network: Binds LAN HTTPS using the Backmux LAN Root CA and enables 7-word SPAKE2+ device pairing.",
                "• Internet: Binds public HTTPS with automatic Let's Encrypt ACME certificates.",
                "",
                "How it behaves",
                "• Switch views any time with 1 (Guided) and 2 (Advanced). Press a (Apply) to save or restart cleanly.",
            ],
        },
        Field::ExportLanCa => HelpCard {
            title: "Trust LAN HTTPS in a browser",
            body: &[
                "Export LAN CA saves only the public certificate and shows its path and SHA-256 fingerprint.",
                "Transfer it privately to the other device and compare the fingerprint with this host before trusting it.",
                "macOS: import the certificate in Keychain Access and enable trust for SSL. Windows: import it into the current user Trusted Root Certification Authorities store.",
                "Linux: use the distribution certificate installation instructions. Browsers with a separate certificate store need an Authorities import and website trust.",
                "Trust changes are manual and may require OS approval. Remove this root when no longer needed. The native desktop helper avoids a system-wide trust change.",
                "After installation, open the host HTTPS address and /pair. Never bypass a certificate warning.",
            ],
        },
        Field::ConnectUrl | Field::ConnectHost | Field::ConnectBrowser => HelpCard {
            title: "Connect this desktop to a LAN host",
            body: &[
                "Install Backmux on this desktop before using this native helper path.",
                "Leave Host URL empty to discover an inviting host, or enter its https:// address when discovery is blocked.",
                "Choose Connect to host and type the seven-word phrase privately shown by that host. Input is masked and sent to the installed helper over standard input.",
                "The helper verifies the host, remembers the association, and opens a managed local browser relay. It does not install a system CA.",
                "Open browser Off starts the helper and shows its local URL without launching a browser.",
                "Choose a remembered host's Reconnect row to reopen its browser view without entering a phrase.",
            ],
        },
        Field::PairDevice => HelpCard {
            title: "Pair LAN device (7-word SPAKE2+)",
            body: &[
                "Pairs another laptop or browser on your local network using a one-time 7-word SPAKE2+ phrase.",
                "",
                "What it does",
                "• Generates a CSPRNG 7-word phrase held only in local memory (never in URLs, QR codes, disk files, or logs).",
                "• Channel-binds the SPAKE2+ handshake to the server's exact TLS certificate key (SPKI) on first contact.",
                "",
                "How it behaves",
                "• Fresh computer: Install Backmux, open Server, and choose Connect to host to enter the phrase and open a local relay.",
                "• Trusted browser: Open https://<lan-ip>:<port>/pair when the Backmux LAN CA is already trusted.",
                "• Paired devices can reconnect automatically until revoked in the Server window.",
            ],
        },
        Field::LanDiscovery | Field::AdvertiseName => HelpCard {
            title: "LAN service discovery",
            body: &[
                "Advertises public connection metadata on the local network while Local network HTTPS is running.",
                "",
                "What it does",
                "• Lets backmux web pair locate this server's LAN HTTPS address and Server name automatically over UDP.",
                "• Never broadcasts tokens, passwords, or the 7-word pairing phrase.",
                "",
                "How the On/Off switch behaves",
                "• ON: Responds to local LAN discovery probes while the HTTPS server is running.",
                "• OFF: Disables UDP discovery responses; connect explicitly with backmux web pair --url https://<ip>:<port>.",
            ],
        },
        Field::Password => HelpCard {
            title: "Web password",
            body: &[
                "Choose a password of at least eight characters and enter it twice.",
                "Local access on this computer works without a password. LAN access can use 7-word device pairing or a password.",
                "Press Esc to cancel without saving.",
            ],
        },
        Field::LocalEnabled | Field::Lan | Field::LocalPort | Field::LocalAddr => HelpCard {
            title: "Local & LAN listener",
            body: &[
                "Local access uses HTTP on this computer. A non-loopback or 0.0.0.0 IP serves LAN HTTPS for other devices.",
                "",
                "What it does",
                "• Wildcard 0.0.0.0:<port> listens on all IPv4 interfaces on this host; other devices connect via your LAN IP.",
                "• Edit IP and port separately, or paste a full endpoint such as 0.0.0.0:8787 or [::1]:8787.",
                "",
                "Security caveat",
                "Only loopback addresses (127.0.0.1 or ::1) are allowed without TLS. Sensitive actions require step-up verification.",
            ],
        },
        Field::ProxyEnabled | Field::ProxyAddr | Field::ProxyPort | Field::ProxyTls => HelpCard {
            title: "Reverse proxy",
            body: &[
                "Listens on a dedicated port for traffic forwarded by an upstream reverse proxy such as NGINX, Caddy, or HAProxy.",
                "",
                "What it does",
                "• Separates proxied connections from Local machine traffic so enabling proxy settings never locks out localhost.",
                "• Honors forwarded client IPs only from explicitly authorized proxy IP addresses.",
                "",
                "How the On/Off switch behaves",
                "• ON: Requires at least one Authorized proxy IP and a configured sign-in method.",
                "• OFF: Disables the proxy listener completely; saved proxy fields have no effect on running modes.",
                "",
                "Security caveat",
                "Never authorize broad IP ranges or expose the proxy port directly to untrusted clients.",
            ],
        },
        Field::TrustedProxies => HelpCard {
            title: "Authorized proxy IPs",
            body: &[
                "Comma-separated list of proxy server IP addresses allowed to supply client IP metadata (X-Forwarded-For or PROXY protocol headers).",
                "",
                "What it does",
                "• Controls which TCP peers may send forwarded client addresses to the Proxy listener.",
                "• Walks X-Forwarded-For right-to-left and strips only addresses in this list.",
                "",
                "How it behaves",
                "• Empty: Proxy mode and PROXY protocol cannot be enabled.",
                "• Set (e.g. 127.0.0.1, 10.0.0.2): Only those exact proxy IPs are trusted.",
                "",
                "Security caveat",
                "Listing an untrusted host lets it forge client IP addresses and bypass off-LAN TLS or rate-limit checks.",
            ],
        },
        Field::Certificate => HelpCard {
            title: "HTTPS certificate",
            body: &[
                "Choose LAN for a private network. Backmux uses its local certificate authority (RFC 5280 SKI/AKI) and skips port 80.",
                "Use Pair device (backmux web pair) for zero-CA-install access, or export the CA with backmux web ca-export.",
                "ACME uses an additional HTTP listener for certificate validation, normally on port 80.",
            ],
        },
        Field::ValidationPort | Field::PublicPort => HelpCard {
            title: "Router mappings",
            body: &["Forward public TCP 80 to Validation port for HTTP-01. Keep it reachable for renewal.",
                    "Forward Public HTTPS to HTTPS port. Clear Public HTTPS to use the same port."],
        },
        Field::CertPath | Field::KeyPath => HelpCard {
            title: "Manual certificate",
            body: &["Enter absolute paths to the PEM chain and private key. Clear both fields to resume automatic certificates. Renew manual files yourself and restart."],
        },
        Field::RemoteEnabled | Field::Listen | Field::HttpsPort => HelpCard {
            title: "Remote HTTPS",
            body: &[
                "Exposes Backmux directly over HTTPS (TLS) on a LAN or public address.",
                "",
                "What it does",
                "• Binds the HTTPS listener and optionally runs HTTP-01 ACME certificate renewal.",
                "• Keeps unencrypted HTTP disabled except for ACME challenges and HTTPS redirects.",
                "",
                "How the On/Off switch behaves",
                "• ON: Requires a configured web password before binding any non-loopback address.",
                "• OFF: Stops binding the remote HTTPS/HTTP ports; Remote settings stay saved without affecting Local.",
                "",
                "Security caveat",
                "Public internet connections require a verified ACME or manual TLS certificate; LAN-CA certificates are blocked off-LAN.",
            ],
        },
        Field::Domains | Field::PublicIp | Field::AcmeEnv | Field::AcmeEmail | Field::NoIpCert => HelpCard {
            title: "Certificates & ACME",
            body: &[
                "Configures automatic TLS certificates issued for your domain names or public IP address.",
                "",
                "What it does",
                "• Staging certificates are for tests. Use production for browser trust.",
                "• Domains receive FQDN certificates; Public IP requests a short-lived IP certificate when enabled.",
                "",
                "How it behaves",
                "• Changes apply when the Remote HTTPS listener is enabled and you press Apply.",
                "",
                "Security caveat",
                "Press i for Access. Check public TCP 80 separately from the HTTPS service port.",
            ],
        },
        Field::NoHttpRedirect => HelpCard {
            title: "HTTP to HTTPS redirect",
            body: &[
                "Controls whether plain HTTP requests on the Remote HTTP-01 port redirect browsers to HTTPS.",
                "",
                "What it does",
                "• Automatically upgrades http:// visitors to https:// while still serving ACME challenge files.",
                "",
                "How the On/Off switch behaves",
                "• ON: Redirects ordinary HTTP traffic to HTTPS.",
                "• OFF: Serves only ACME challenge responses on the HTTP port.",
                "",
                "Security caveat",
                "Keep redirects ON for public deployments so credentials are never sent in cleartext.",
            ],
        },
        f if super::mcp::FIELDS.contains(&f) => super::mcp::help_card(f),
        _ => HelpCard {
            title: "Guided & Advanced views",
            body: &[
                "Guided and Advanced are two views over the same Server configuration.",
                "",
                "What it does",
                "• Guided focuses on This computer, Local network (including Pair device), and Internet.",
                "• Advanced exposes independent Local, Proxy, and Remote listeners without resetting Guided settings.",
            ],
        },
    }
}

pub fn wrap_lines(lines: &[&str], width: usize) -> Vec<String> {
    let w = width.max(16);
    let mut out = Vec::new();
    for &raw in lines {
        if raw.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut cur = String::new();
        for word in raw.split_whitespace() {
            if cur.is_empty() {
                cur.push_str(word);
            } else if cur.chars().count() + 1 + word.chars().count() <= w {
                cur.push(' ');
                cur.push_str(word);
            } else {
                out.push(std::mem::take(&mut cur));
                cur.push_str(word);
            }
        }
        if !cur.is_empty() {
            out.push(cur);
        }
    }
    out
}
