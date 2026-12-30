//! Editable listener, access and MCP fields shared by the Server views.
/// Editable fields shared across Guided and Advanced views.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Field {
    Mode,
    GuidedScope,
    LocalEnabled,
    Lan,
    LocalAddr,
    LocalPort,
    LanDiscovery,
    AdvertiseName,
    PairDevice,
    ConnectUrl,
    ConnectHost,
    ConnectBrowser,
    ExportLanCa,
    ProxyEnabled,
    ProxyAddr,
    ProxyPort,
    TrustedProxies,
    ProxyProtocol,
    ProxyTls,
    RemoteEnabled,
    Password,
    Listen,
    HttpsPort,
    Certificate,
    Domains,
    PublicIp,
    AcmeEnv,
    AcmeEmail,
    NoIpCert,
    NoHttpRedirect,
    TodoEnabled,
    TodoProject,
    TodoEndpoint,
    TunnelService,
    TunnelRestart,
    TunnelId,
    TunnelClient,
    TunnelToken,
    TunnelSettings,
    ChatGptPlugins,
    TunnelRunning,
    TunnelConnected,
    TunnelDiscovery,
    TunnelLastCall,
    TunnelDiagnostic,
    ValidationPort,
    PublicPort,
    CertPath,
    KeyPath,
}

impl Field {
    pub const ADVANCED: &'static [Self] = &[
        Self::LocalEnabled,
        Self::Lan,
        Self::LocalAddr,
        Self::LocalPort,
        Self::LanDiscovery,
        Self::AdvertiseName,
        Self::PairDevice,
        Self::ProxyEnabled,
        Self::ProxyAddr,
        Self::ProxyPort,
        Self::TrustedProxies,
        Self::ProxyProtocol,
        Self::ProxyTls,
        Self::RemoteEnabled,
        Self::Password,
        Self::Listen,
        Self::HttpsPort,
        Self::Certificate,
        Self::Domains,
        Self::PublicIp,
        Self::AcmeEnv,
        Self::AcmeEmail,
        Self::NoIpCert,
        Self::NoHttpRedirect,
        Self::ValidationPort,
        Self::PublicPort,
        Self::CertPath,
        Self::KeyPath,
        Self::ConnectUrl,
        Self::ConnectHost,
        Self::ConnectBrowser,
        Self::ExportLanCa,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::TodoEnabled => "Todo HTTP",
            Self::TodoProject => "Todo project",
            Self::TodoEndpoint => "Direct endpoint",
            Self::TunnelService => "Private tunnel",
            Self::TunnelRestart => "Reconnect",
            Self::TunnelId => "Tunnel ID",
            Self::TunnelClient => "Tunnel client",
            Self::TunnelToken => "Tunnel token",
            Self::TunnelSettings => "Tunnel settings",
            Self::ChatGptPlugins => "ChatGPT Plugins",
            Self::TunnelRunning => "Running",
            Self::TunnelConnected => "Connected",
            Self::TunnelDiscovery => "Discovery",
            Self::TunnelLastCall => "Last call",
            Self::TunnelDiagnostic => "Tunnel status",
            Self::ValidationPort => "Validation port",
            Self::PublicPort => "Public HTTPS",
            Self::CertPath => "PEM chain",
            Self::KeyPath => "PEM key path",
            Self::Mode => "View",
            Self::GuidedScope => "Share with",
            Self::Password => "Web password",
            Self::Lan => "LAN HTTPS",
            Self::LocalPort => "Local port",
            Self::LanDiscovery => "LAN discovery",
            Self::AdvertiseName => "Server name",
            Self::PairDevice => "Pair device",
            Self::ConnectUrl => "Host URL",
            Self::ConnectHost => "Connect to host",
            Self::ConnectBrowser => "Open browser",
            Self::ExportLanCa => "Export LAN CA",
            Self::ProxyPort => "Proxy port",
            Self::Certificate => "Certificate",
            Self::HttpsPort => "HTTPS port",
            Self::LocalEnabled => "Local mode",
            Self::LocalAddr => "Local IP",
            Self::ProxyEnabled => "Proxy mode",
            Self::ProxyAddr => "Proxy IP",
            Self::TrustedProxies => "Authorized IPs",
            Self::ProxyProtocol => "PROXY proto",
            Self::ProxyTls => "Proxy TLS",
            Self::RemoteEnabled => "Remote mode",
            Self::Listen => "HTTPS IP",
            Self::Domains => "Domains",
            Self::PublicIp => "Public IP",
            Self::AcmeEnv => "ACME",
            Self::AcmeEmail => "ACME Email",
            Self::NoIpCert => "IP Cert",
            Self::NoHttpRedirect => "HTTP->HTTPS",
        }
    }

    pub(super) fn is_port(self) -> bool {
        matches!(self, Self::LocalPort | Self::ProxyPort | Self::HttpsPort)
    }

    pub(super) fn is_endpoint(self) -> bool {
        self.is_port() || matches!(self, Self::LocalAddr | Self::ProxyAddr | Self::Listen)
    }

    pub fn is_text(self) -> bool {
        matches!(
            self,
            Self::ConnectUrl
                | Self::LocalAddr
                | Self::LocalPort
                | Self::AdvertiseName
                | Self::ProxyPort
                | Self::HttpsPort
                | Self::ProxyAddr
                | Self::Listen
                | Self::ValidationPort
                | Self::PublicPort
                | Self::CertPath
                | Self::KeyPath
                | Self::Domains
                | Self::PublicIp
                | Self::AcmeEmail
                | Self::TrustedProxies
                | Self::TodoProject
                | Self::TunnelId
                | Self::TunnelClient
                | Self::TunnelToken
        )
    }

    pub fn is_proxy_setting(self) -> bool {
        matches!(
            self,
            Self::ProxyAddr
                | Self::ProxyPort
                | Self::TrustedProxies
                | Self::ProxyProtocol
                | Self::ProxyTls
        )
    }

    pub fn is_remote_setting(self) -> bool {
        matches!(
            self,
            Self::Listen
                | Self::HttpsPort
                | Self::Certificate
                | Self::ValidationPort
                | Self::PublicPort
                | Self::CertPath
                | Self::KeyPath
                | Self::Domains
                | Self::PublicIp
                | Self::AcmeEnv
                | Self::AcmeEmail
                | Self::NoIpCert
                | Self::NoHttpRedirect
        )
    }
}
