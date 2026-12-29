mod models;
mod router;
mod ssh;
mod vless;
mod zapret;

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{Html, IntoResponse},
    routing::{delete, get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::models::{AppState, RouterConfig, Subscription};

const INDEX_HTML: &str = include_str!("../ui/index.html");

struct SharedState {
    data: RwLock<AppState>,
    state_path: PathBuf,
}

impl SharedState {
    fn load() -> Self {
        let state_path = std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("state.json");

        let data = std::fs::read_to_string(&state_path)
            .ok()
            .and_then(|s| serde_json::from_str::<AppState>(&s).ok())
            .unwrap_or_default();

        Self {
            data: RwLock::new(data),
            state_path,
        }
    }

    async fn save(&self) {
        let guard = self.data.read().await;
        if let Ok(json) = serde_json::to_string_pretty(&*guard) {
            let _ = std::fs::write(&self.state_path, json);
        }
    }
}

fn api_err(msg: impl std::fmt::Display) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "ok": false, "error": format!("{msg:#}") })),
    )
}

async fn serve_index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn get_state(State(st): State<Arc<SharedState>>) -> impl IntoResponse {
    let data = st.data.read().await.clone();
    Json(json!({ "ok": true, "state": data }))
}

async fn save_router(
    State(st): State<Arc<SharedState>>,
    Json(cfg): Json<RouterConfig>,
) -> impl IntoResponse {
    {
        let mut data = st.data.write().await;
        data.router = cfg;
    }
    st.save().await;
    Json(json!({ "ok": true }))
}

async fn probe_router_api(State(st): State<Arc<SharedState>>) -> impl IntoResponse {
    let cfg = st.data.read().await.router.clone();
    match router::probe_router(&cfg).await {
        Ok(status) => (StatusCode::OK, Json(json!({ "ok": true, "status": status }))),
        Err(e) => api_err(e),
    }
}

async fn install_xray_api(State(st): State<Arc<SharedState>>) -> impl IntoResponse {
    let cfg = st.data.read().await.router.clone();
    match router::install_xray_on_router(&cfg).await {
        Ok(msg) => (StatusCode::OK, Json(json!({ "ok": true, "message": msg }))),
        Err(e) => api_err(e),
    }
}

async fn start_vpn_api(State(st): State<Arc<SharedState>>) -> impl IntoResponse {
    let cfg = st.data.read().await.router.clone();
    match router::start_vpn(&cfg).await {
        Ok(msg) => (StatusCode::OK, Json(json!({ "ok": true, "message": msg }))),
        Err(e) => api_err(e),
    }
}

async fn stop_vpn_api(State(st): State<Arc<SharedState>>) -> impl IntoResponse {
    let cfg = st.data.read().await.router.clone();
    match router::stop_vpn(&cfg).await {
        Ok(msg) => (StatusCode::OK, Json(json!({ "ok": true, "message": msg }))),
        Err(e) => api_err(e),
    }
}

async fn diagnose_router_api(State(st): State<Arc<SharedState>>) -> impl IntoResponse {
    let cfg = st.data.read().await.router.clone();
    match router::diagnose_router(&cfg).await {
        Ok(report) => (StatusCode::OK, Json(json!({ "ok": true, "report": report }))),
        Err(e) => api_err(e),
    }
}

#[derive(Deserialize)]
struct FixReq {
    action: String,
}

async fn fix_router_api(
    State(st): State<Arc<SharedState>>,
    Json(req): Json<FixReq>,
) -> impl IntoResponse {
    let cfg = st.data.read().await.router.clone();
    match router::run_auto_fix(&cfg, &req.action).await {
        Ok(msg) => (StatusCode::OK, Json(json!({ "ok": true, "message": msg }))),
        Err(e) => api_err(e),
    }
}

#[derive(Deserialize)]
struct AddSubReq {
    name: Option<String>,
    url: String,
}

async fn add_subscription_api(
    State(st): State<Arc<SharedState>>,
    Json(req): Json<AddSubReq>,
) -> impl IntoResponse {
    let url = req.url.trim().to_string();
    if url.is_empty() {
        return api_err("URL подписки не может быть пустым");
    }
    let sub_id = Uuid::new_v4().simple().to_string();
    let nodes = match vless::fetch_subscription(&url, &sub_id).await {
        Ok(n) => n,
        Err(e) => return api_err(e),
    };

    let name = req
        .name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            url::Url::parse(&url)
                .ok()
                .and_then(|u| u.host_str().map(|h| h.to_string()))
                .unwrap_or_else(|| "Подписка".to_string())
        });

    let count = nodes.len();
    {
        let mut data = st.data.write().await;
        data.subscriptions.push(Subscription {
            id: sub_id,
            name,
            url,
            server_count: count,
        });
        data.servers.extend(nodes);
    }
    st.save().await;
    (
        StatusCode::OK,
        Json(json!({ "ok": true, "message": format!("Добавлено серверов: {count}") })),
    )
}

async fn refresh_subscription_api(
    State(st): State<Arc<SharedState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let url = {
        let data = st.data.read().await;
        data.subscriptions
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.url.clone())
    };
    let Some(url) = url else {
        return api_err("Подписка не найдена");
    };

    let nodes = match vless::fetch_subscription(&url, &id).await {
        Ok(n) => n,
        Err(e) => return api_err(e),
    };
    let count = nodes.len();
    {
        let mut data = st.data.write().await;
        data.servers.retain(|srv| srv.source_id != id);
        data.servers.extend(nodes);
        if let Some(sub) = data.subscriptions.iter_mut().find(|s| s.id == id) {
            sub.server_count = count;
        }
    }
    st.save().await;
    (
        StatusCode::OK,
        Json(json!({ "ok": true, "message": format!("Подписка обновлена ({count} серверов)") })),
    )
}

async fn delete_subscription_api(
    State(st): State<Arc<SharedState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    {
        let mut data = st.data.write().await;
        data.subscriptions.retain(|s| s.id != id);
        data.servers.retain(|srv| srv.source_id != id);
    }
    st.save().await;
    Json(json!({ "ok": true }))
}

#[derive(Deserialize)]
struct AddVlessReq {
    uri: String,
}

async fn add_vless_api(
    State(st): State<Arc<SharedState>>,
    Json(req): Json<AddVlessReq>,
) -> impl IntoResponse {
    let Some(node) = vless::parse_vless_uri(&req.uri, "manual") else {
        return api_err("Не удалось разобрать ссылку vless://");
    };
    let name = node.name.clone();
    {
        let mut data = st.data.write().await;
        data.servers.push(node);
    }
    st.save().await;
    (
        StatusCode::OK,
        Json(json!({ "ok": true, "message": format!("Сервер '{name}' добавлен") })),
    )
}

async fn delete_server_api(
    State(st): State<Arc<SharedState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    {
        let mut data = st.data.write().await;
        data.servers.retain(|s| s.id != id);
        if data.primary_server_id.as_deref() == Some(&id) {
            data.primary_server_id = None;
        }
        data.backup_server_ids.retain(|b| b != &id);
    }
    st.save().await;
    Json(json!({ "ok": true }))
}

#[derive(Deserialize, Serialize)]
struct DeployReq {
    primary_id: String,
    #[serde(default)]
    backup_ids: Vec<String>,
}

async fn deploy_api(
    State(st): State<Arc<SharedState>>,
    Json(req): Json<DeployReq>,
) -> impl IntoResponse {
    let (cfg, primary, backups, bypass_ru, custom_domains, bypass_macs) = {
        let mut data = st.data.write().await;
        let primary = data
            .servers
            .iter()
            .find(|s| s.id == req.primary_id)
            .cloned();

        let mut seen = std::collections::HashSet::new();
        seen.insert(req.primary_id.clone());
        let mut backups = Vec::new();
        let mut clean_ids = Vec::new();

        for bid in &req.backup_ids {
            if !bid.is_empty() && seen.insert(bid.clone()) {
                if let Some(node) = data.servers.iter().find(|s| &s.id == bid).cloned() {
                    clean_ids.push(bid.clone());
                    backups.push(node);
                }
            }
        }

        if primary.is_some() {
            data.primary_server_id = Some(req.primary_id.clone());
            data.backup_server_ids = clean_ids;
        }
        (
            data.router.clone(),
            primary,
            backups,
            data.bypass_ru_default,
            data.custom_direct_domains.clone(),
            data.bypass_macs.clone(),
        )
    };
    st.save().await;

    let Some(primary) = primary else {
        return api_err("Основной сервер не найден");
    };

    match router::deploy_config_and_start(
        &cfg,
        &primary,
        &backups,
        bypass_ru,
        &custom_domains,
        &bypass_macs,
    )
    .await
    {
        Ok(msg) => (StatusCode::OK, Json(json!({ "ok": true, "message": msg }))),
        Err(e) => api_err(e),
    }
}

#[derive(Deserialize)]
struct DeployJsonReq {
    json: String,
    #[serde(default = "default_true")]
    adapt_inbounds: bool,
}

fn default_true() -> bool {
    true
}

async fn deploy_json_api(
    State(st): State<Arc<SharedState>>,
    Json(req): Json<DeployJsonReq>,
) -> impl IntoResponse {
    let (cfg, bypass_ru, custom_domains, bypass_macs) = {
        let d = st.data.read().await;
        (
            d.router.clone(),
            d.bypass_ru_default,
            d.custom_direct_domains.clone(),
            d.bypass_macs.clone(),
        )
    };
    match router::deploy_custom_json(
        &cfg,
        &req.json,
        req.adapt_inbounds,
        bypass_ru,
        &custom_domains,
        &bypass_macs,
    )
    .await
    {
        Ok(msg) => (StatusCode::OK, Json(json!({ "ok": true, "message": msg }))),
        Err(e) => api_err(e),
    }
}

#[derive(Deserialize)]
struct SplitTunnelReq {
    bypass_ru_default: bool,
    custom_direct_domains: Vec<String>,
    bypass_macs: Vec<String>,
}

async fn save_split_tunnel_api(
    State(st): State<Arc<SharedState>>,
    Json(req): Json<SplitTunnelReq>,
) -> impl IntoResponse {
    {
        let mut data = st.data.write().await;
        data.bypass_ru_default = req.bypass_ru_default;
        data.custom_direct_domains = req
            .custom_direct_domains
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        data.bypass_macs = req
            .bypass_macs
            .into_iter()
            .map(|s| s.trim().to_uppercase())
            .filter(|s| !s.is_empty())
            .collect();
    }
    st.save().await;
    Json(json!({ "ok": true, "message": "Правила исключений сохранены! Нажмите «Применить на роутер» для активации." }))
}

async fn list_clients_api(State(st): State<Arc<SharedState>>) -> impl IntoResponse {
    let cfg = st.data.read().await.router.clone();
    match router::list_router_clients(&cfg).await {
        Ok(clients) => (StatusCode::OK, Json(json!({ "ok": true, "clients": clients }))),
        Err(e) => api_err(e),
    }
}

#[derive(Deserialize)]
struct AutostartReq {
    enable: bool,
}

async fn autostart_api(
    State(st): State<Arc<SharedState>>,
    Json(req): Json<AutostartReq>,
) -> impl IntoResponse {
    let cfg = st.data.read().await.router.clone();
    match router::configure_autostart(&cfg, req.enable).await {
        Ok(msg) => (StatusCode::OK, Json(json!({ "ok": true, "message": msg }))),
        Err(e) => api_err(e),
    }
}

async fn speed_sample_api(State(st): State<Arc<SharedState>>) -> impl IntoResponse {
    let cfg = st.data.read().await.router.clone();
    match router::get_router_speed_sample(&cfg).await {
        Ok(sample) => (StatusCode::OK, Json(json!({ "ok": true, "sample": sample }))),
        Err(e) => api_err(e),
    }
}

async fn check_ip_api(State(st): State<Arc<SharedState>>) -> impl IntoResponse {
    let cfg = st.data.read().await.router.clone();
    match router::check_router_ip(&cfg).await {
        Ok(info) => (StatusCode::OK, Json(json!({ "ok": true, "info": info }))),
        Err(e) => api_err(e),
    }
}

async fn update_check_api() -> impl IntoResponse {
    let current = env!("CARGO_PKG_VERSION");
    let client = reqwest::Client::builder()
        .user_agent("router-xray-panel")
        .timeout(std::time::Duration::from_secs(6))
        .build();
    let Ok(client) = client else {
        return Json(json!({ "ok": true, "current": current, "has_update": false }));
    };
    let resp = client
        .get("https://api.github.com/repos/abobafddsf/router-xray-panel/releases/latest")
        .send()
        .await;
    let Ok(resp) = resp else {
        return Json(json!({ "ok": true, "current": current, "has_update": false }));
    };
    let Ok(val) = resp.json::<serde_json::Value>().await else {
        return Json(json!({ "ok": true, "current": current, "has_update": false }));
    };
    let tag = val["tag_name"].as_str().unwrap_or("").trim_start_matches('v');
    let url = val["html_url"].as_str().unwrap_or("");
    let has_update = !tag.is_empty() && tag != current;
    Json(json!({
        "ok": true,
        "current": current,
        "latest": tag,
        "has_update": has_update,
        "release_url": url
    }))
}

async fn export_backup_api(State(st): State<Arc<SharedState>>) -> impl IntoResponse {
    let mut data = st.data.read().await.clone();
    // Do not leak SSH password in exported backup by default
    data.router.password = String::new();
    Json(json!({ "ok": true, "backup": data }))
}

async fn import_backup_api(
    State(st): State<Arc<SharedState>>,
    Json(incoming): Json<AppState>,
) -> impl IntoResponse {
    {
        let mut data = st.data.write().await;
        let keep_pass = data.router.password.clone();
        *data = incoming;
        if data.router.password.is_empty() {
            data.router.password = keep_pass;
        }
    }
    st.save().await;
    Json(json!({ "ok": true, "message": "Бэкап успешно импортирован!" }))
}

async fn zapret_install_api(State(st): State<Arc<SharedState>>) -> impl IntoResponse {
    let cfg = st.data.read().await.router.clone();
    match zapret::install_zapret_on_router(&cfg).await {
        Ok(msg) => (StatusCode::OK, Json(json!({ "ok": true, "message": msg }))),
        Err(e) => api_err(e),
    }
}

#[derive(Deserialize)]
struct ZapretStartReq {
    #[serde(default)]
    preset: String,
    #[serde(default)]
    custom_args: String,
}

async fn zapret_start_api(
    State(st): State<Arc<SharedState>>,
    Json(req): Json<ZapretStartReq>,
) -> impl IntoResponse {
    let cfg = st.data.read().await.router.clone();
    let preset = if req.preset.trim().is_empty() {
        "general_alt"
    } else {
        req.preset.trim()
    };
    match zapret::start_zapret(&cfg, preset, &req.custom_args).await {
        Ok(msg) => (StatusCode::OK, Json(json!({ "ok": true, "message": msg }))),
        Err(e) => api_err(e),
    }
}

async fn zapret_stop_api(State(st): State<Arc<SharedState>>) -> impl IntoResponse {
    let cfg = st.data.read().await.router.clone();
    match zapret::stop_zapret(&cfg).await {
        Ok(msg) => (StatusCode::OK, Json(json!({ "ok": true, "message": msg }))),
        Err(e) => api_err(e),
    }
}

#[derive(Serialize)]
struct PingResult {
    id: String,
    name: String,
    latency_ms: Option<u64>,
    ok: bool,
}

async fn tcp_ping(address: String, port: u16) -> Option<u64> {
    let start = std::time::Instant::now();
    let res = tokio::time::timeout(
        std::time::Duration::from_millis(2500),
        tokio::net::TcpStream::connect((address.as_str(), port)),
    )
    .await;
    match res {
        Ok(Ok(_stream)) => Some(start.elapsed().as_millis() as u64),
        _ => None,
    }
}

async fn ping_all_api(State(st): State<Arc<SharedState>>) -> impl IntoResponse {
    let servers = st.data.read().await.servers.clone();
    let mut set = tokio::task::JoinSet::new();

    for srv in servers {
        set.spawn(async move {
            let ms = tcp_ping(srv.address, srv.port).await;
            PingResult {
                id: srv.id,
                name: srv.name,
                latency_ms: ms,
                ok: ms.is_some(),
            }
        });
    }

    let mut results = Vec::new();
    while let Some(res) = set.join_next().await {
        if let Ok(item) = res {
            results.push(item);
        }
    }
    results.sort_by_key(|r| r.latency_ms.unwrap_or(u64::MAX));

    Json(json!({ "ok": true, "results": results }))
}

async fn ping_one_api(
    State(st): State<Arc<SharedState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let srv = {
        let data = st.data.read().await;
        data.servers.iter().find(|s| s.id == id).cloned()
    };
    let Some(srv) = srv else {
        return api_err("Сервер не найден");
    };
    let ms = tcp_ping(srv.address, srv.port).await;
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "result": PingResult {
                id: srv.id,
                name: srv.name,
                latency_ms: ms,
                ok: ms.is_some(),
            }
        })),
    )
}

fn open_browser(url: &str) {
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

#[tokio::main]
async fn main() {
    let shared = Arc::new(SharedState::load());

    let app = Router::new()
        .route("/", get(serve_index))
        .route("/api/state", get(get_state))
        .route("/api/router/config", post(save_router))
        .route("/api/router/probe", post(probe_router_api))
        .route("/api/router/install", post(install_xray_api))
        .route("/api/router/start", post(start_vpn_api))
        .route("/api/router/stop", post(stop_vpn_api))
        .route("/api/router/diagnose", post(diagnose_router_api))
        .route("/api/router/fix", post(fix_router_api))
        .route("/api/router/clients", post(list_clients_api))
        .route("/api/router/autostart", post(autostart_api))
        .route("/api/router/speed", post(speed_sample_api))
        .route("/api/router/check-ip", post(check_ip_api))
        .route("/api/split-tunnel", post(save_split_tunnel_api))
        .route("/api/update-check", get(update_check_api))
        .route("/api/backup/export", get(export_backup_api))
        .route("/api/backup/import", post(import_backup_api))
        .route("/api/subscriptions", post(add_subscription_api))
        .route("/api/subscriptions/:id/refresh", post(refresh_subscription_api))
        .route("/api/subscriptions/:id", delete(delete_subscription_api))
        .route("/api/servers", post(add_vless_api))
        .route("/api/servers/:id", delete(delete_server_api))
        .route("/api/ping", post(ping_all_api))
        .route("/api/ping/:id", post(ping_one_api))
        .route("/api/deploy", post(deploy_api))
        .route("/api/deploy/json", post(deploy_json_api))
        .route("/api/zapret/install", post(zapret_install_api))
        .route("/api/zapret/start", post(zapret_start_api))
        .route("/api/zapret/stop", post(zapret_stop_api))
        .with_state(shared);

    let addr = "127.0.0.1:8787";
    let url = format!("http://{addr}");
    println!("================================================");
    println!("  Router Xray VPN Panel запущена: {url}");
    println!("  Нажмите Ctrl+C для выхода");
    println!("================================================");

    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("Не удалось открыть порт 127.0.0.1:8787");

    if std::env::var("NO_BROWSER").is_err() {
        open_browser(&url);
    }

    axum::serve(listener, app).await.unwrap();
}
