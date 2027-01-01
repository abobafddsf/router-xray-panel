use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouterConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub wifi_interface: String,
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self {
            host: "192.168.50.1".to_string(),
            port: 22,
            username: "admin".to_string(),
            password: String::new(),
            wifi_interface: "wl0.2".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerNode {
    pub id: String,
    pub name: String,
    pub raw_uri: String,
    pub source_id: String,
    pub uuid: String,
    pub address: String,
    pub port: u16,
    pub flow: String,
    pub encryption: String,
    pub security: String,
    pub network: String,
    pub sni: String,
    pub fp: String,
    pub pbk: String,
    pub sid: String,
    pub spx: String,
    pub path: String,
    pub host_header: String,
    pub service_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Subscription {
    pub id: String,
    pub name: String,
    pub url: String,
    pub server_count: usize,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppState {
    pub router: RouterConfig,
    pub subscriptions: Vec<Subscription>,
    pub servers: Vec<ServerNode>,
    pub primary_server_id: Option<String>,
    #[serde(default)]
    pub backup_server_ids: Vec<String>,
    #[serde(default = "default_true")]
    pub bypass_ru_default: bool,
    #[serde(default)]
    pub custom_direct_domains: Vec<String>,
    #[serde(default)]
    pub bypass_macs: Vec<String>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            router: RouterConfig::default(),
            subscriptions: Vec::new(),
            servers: Vec::new(),
            primary_server_id: None,
            backup_server_ids: Vec::new(),
            bypass_ru_default: true,
            custom_direct_domains: Vec::new(),
            bypass_macs: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientDevice {
    pub ip: String,
    pub mac: String,
    pub hostname: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WifiInterfaceInfo {
    pub iface: String,
    pub ssid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouterStatus {
    pub connected: bool,
    pub platform: String,
    #[serde(default)]
    pub base_dir: String,
    pub arch: String,
    pub storage_free: String,
    pub xray_installed: bool,
    pub xray_running: bool,
    #[serde(default)]
    pub zapret_installed: bool,
    #[serde(default)]
    pub zapret_running: bool,
    #[serde(default)]
    pub nfqueue_supported: bool,
    #[serde(default)]
    pub router_model: String,
    pub wifi_interfaces: Vec<WifiInterfaceInfo>,
    pub ebt_packets: String,
    pub nat_packets: String,
    pub raw_info: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagIssue {
    pub severity: String, // "err" | "warn" | "ok"
    pub title: String,
    pub description: String,
    pub fix_action: Option<String>,
    pub fix_label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagReport {
    pub platform: String,
    pub arch: String,
    pub ram_free_mb: u64,
    pub ram_total_mb: u64,
    pub tmp_free_mb: u64,
    pub jffs_free_mb: u64,
    pub xray_running: bool,
    pub watchdog_running: bool,
    pub zapret_running: bool,
    pub oom_count: u64,
    pub ebt_rules: u64,
    pub nat_rules: u64,
    pub ebt_packets: u64,
    pub issues: Vec<DiagIssue>,
    pub xray_log: String,
    pub zapret_log: String,
    pub kernel_oom_log: String,
}
