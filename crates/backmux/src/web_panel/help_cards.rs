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
        Field::Password => HelpCard {
            title: "Web password",
            body: &["Choose a password of at least eight characters and enter it twice.",
                    "Local access on this computer works without a password. LAN access uses HTTPS and a password.",
                    "Press Esc to cancel without saving."],
        },
        Field::LocalEnabled | Field::Lan | Field::LocalPort | Field::LocalAddr => HelpCard {
            title: "Local machine",
            body: &[
                "Local access uses HTTP on this computer. Turn on LAN access for HTTPS from another device.",
                "",
                "What it does",
                "• LAN access listens on all IPv4 interfaces by default. Enter a specific IP to choose one interface.",
                "• Never expects PROXY protocol headers and rejects requests carrying forwarding headers.",
                "",
                "How the On/Off switch behaves",
                "• Edit the IP and port separately. A LAN IP enables HTTPS. A loopback IP restores local HTTP.",
                "• Use the server’s actual LAN IP in your browser. Export the LAN certificate with backmux web ca-export.",
                "",
                "Security caveat",
                "Only loopback addresses (127.0.0.1 or ::1) are allowed without TLS. Sensitive actions still require step-up verification.",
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
                "• ON: Requires at least one Authorized proxy IP and a configured sign-in method (password, OAuth, or passkey).",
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
                "Choose LAN for a private network. Backmux uses its local certificate authority and only opens the HTTPS port for Remote.",
                "Browsers need to trust the Backmux LAN certificate authority. Export it with backmux web ca-export.",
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
                "• Changes apply when the Remote HTTPS listener is enabled and the server restarts.",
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
        Field::Mode => HelpCard {
            title: "Operating modes",
            body: &[
                "Backmux lets you independently enable Local, Proxy, and Remote listeners.",
                "",
                "What it does",
                "• Each checked tab runs its own listener so enabling one never silently disables another.",
                "• Unchecked tabs stay dimmed and have zero effect on the running server.",
                "",
                "How it behaves",
                "• Switch tabs with 1-4 or click the tab header. Toggle a mode with Space or its [ ] box.",
                "",
                "Security caveat",
                "Remote and Proxy modes require authentication before accepting connections.",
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
