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

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AppState {
    pub router: RouterConfig,
    pub subscriptions: Vec<Subscription>,
    pub servers: Vec<ServerNode>,
    pub primary_server_id: Option<String>,
    #[serde(default)]
    pub backup_server_ids: Vec<String>,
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
    pub wifi_interfaces: Vec<WifiInterfaceInfo>,
    pub ebt_packets: String,
    pub nat_packets: String,
    pub raw_info: String,
}
