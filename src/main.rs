mod cli;
mod models;
mod mtproto;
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

pub(crate) struct SharedState {
    pub(crate) data: RwLock<AppState>,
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

    pub(crate) async fn save(&self) {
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

#[derive(Deserialize)]
struct MtgStartReq {
    #[serde(default = "default_mtg_port")]
    port: u16,
    #[serde(default = "default_mtg_domain")]
    domain: String,
    #[serde(default = "default_true_flag")]
    use_xray_socks: bool,
}
fn default_mtg_port() -> u16 { 4433 }
fn default_mtg_domain() -> String { "google.com".to_string() }
fn default_true_flag() -> bool { true }

#[derive(Deserialize)]
struct TgAllReq {
    enable: bool,
}

async fn mtproto_status_api(State(st): State<Arc<SharedState>>) -> impl IntoResponse {
    let cfg = st.data.read().await.router.clone();
    match mtproto::mtproto_status(&cfg).await {
        Ok(val) => (StatusCode::OK, Json(json!({ "ok": true, "status": val }))),
        Err(e) => api_err(e),
    }
}

async fn mtproto_install_api(State(st): State<Arc<SharedState>>) -> impl IntoResponse {
    let cfg = st.data.read().await.router.clone();
    match mtproto::install_mtg_on_router(&cfg).await {
        Ok(msg) => (StatusCode::OK, Json(json!({ "ok": true, "message": msg }))),
        Err(e) => api_err(e),
    }
}

async fn mtproto_start_api(
    State(st): State<Arc<SharedState>>,
    Json(req): Json<MtgStartReq>,
) -> impl IntoResponse {
    let cfg = st.data.read().await.router.clone();
    match mtproto::start_mtg(&cfg, req.port, &req.domain, req.use_xray_socks).await {
        Ok(val) => (StatusCode::OK, Json(val)),
        Err(e) => api_err(e),
    }
}

async fn mtproto_stop_api(State(st): State<Arc<SharedState>>) -> impl IntoResponse {
    let cfg = st.data.read().await.router.clone();
    match mtproto::stop_mtg(&cfg).await {
        Ok(msg) => (StatusCode::OK, Json(json!({ "ok": true, "message": msg }))),
        Err(e) => api_err(e),
    }
}

async fn telegram_all_net_api(
    State(st): State<Arc<SharedState>>,
    Json(req): Json<TgAllReq>,
) -> impl IntoResponse {
    let cfg = st.data.read().await.router.clone();
    match mtproto::enable_telegram_all_network(&cfg, req.enable).await {
        Ok(msg) => (StatusCode::OK, Json(json!({ "ok": true, "message": msg }))),
        Err(e) => api_err(e),
    }
}

async fn router_wizard_api(State(st): State<Arc<SharedState>>) -> impl IntoResponse {
    let cfg = st.data.read().await.router.clone();
    match router::detect_router_wizard(&cfg).await {
        Ok(val) => (StatusCode::OK, Json(json!({ "ok": true, "wizard": val }))),
        Err(e) => api_err(e),
    }
}

async fn full_logs_api(State(st): State<Arc<SharedState>>) -> impl IntoResponse {
    let cfg = st.data.read().await.router.clone();
    match router::collect_full_debug_logs(&cfg).await {
        Ok(logs) => (StatusCode::OK, Json(json!({ "ok": true, "logs": logs }))),
        Err(e) => api_err(e),
    }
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
        Ok(msg) => {
            // Best-effort sync of subscriptions/servers to router so Android/other PCs can pull them
            let sync_payload = {
                let d = st.data.read().await;
                json!({
                    "subscriptions": d.subscriptions,
                    "servers": d.servers,
                    "primary_server_id": d.primary_server_id,
                    "backup_server_ids": d.backup_server_ids,
                    "bypass_ru_default": d.bypass_ru_default,
                    "custom_direct_domains": d.custom_direct_domains,
                    "bypass_macs": d.bypass_macs
                })
            };
            let _ = router::push_sync_to_router(&cfg, &sync_payload).await;
            (StatusCode::OK, Json(json!({ "ok": true, "message": msg })))
        }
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

fn expected_release_asset() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "router-xray-panel-windows-x64.exe"
    }
    #[cfg(target_os = "macos")]
    {
        "router-xray-panel-macos-arm64"
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        "router-xray-panel-linux-x64"
    }
}

pub(crate) async fn fetch_latest_release() -> anyhow::Result<(String, String, Option<String>)> {
    let asset_name = expected_release_asset();
    // Primary: web redirect /releases/latest -> /releases/tag/vX.Y.Z (no 60 req/hr API rate limit)
    if let Ok(no_redir) = reqwest::Client::builder()
        .user_agent("Mozilla/5.0 RouterXrayPanel")
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(10))
        .build()
    {
        if let Ok(resp) = no_redir
            .get("https://github.com/abobafddsf/router-xray-panel/releases/latest")
            .send()
            .await
        {
            if let Some(loc) = resp.headers().get("location").and_then(|v| v.to_str().ok()) {
                if let Some(idx) = loc.find("/releases/tag/") {
                    let raw_tag = loc[idx + "/releases/tag/".len()..]
                        .split(['?', '#'])
                        .next()
                        .unwrap_or("")
                        .trim();
                    let tag = raw_tag.trim_start_matches('v').to_string();
                    if !tag.is_empty() {
                        let html_url = if loc.starts_with("http") {
                            loc.to_string()
                        } else {
                            format!("https://github.com{loc}")
                        };
                        let dl_url = format!(
                            "https://github.com/abobafddsf/router-xray-panel/releases/download/{raw_tag}/{asset_name}"
                        );
                        return Ok((tag, html_url, Some(dl_url)));
                    }
                }
            }
        }
    }

    let client = reqwest::Client::builder()
        .user_agent("router-xray-panel")
        .timeout(std::time::Duration::from_secs(10))
        .build()?;
    let val: serde_json::Value = client
        .get("https://api.github.com/repos/abobafddsf/router-xray-panel/releases/latest")
        .send()
        .await?
        .json()
        .await?;
    let tag = val["tag_name"]
        .as_str()
        .unwrap_or("")
        .trim_start_matches('v')
        .to_string();
    let html_url = val["html_url"].as_str().unwrap_or("").to_string();
    let dl_url = val["assets"]
        .as_array()
        .and_then(|arr| {
            arr.iter()
                .find(|a| a["name"].as_str() == Some(asset_name))
                .and_then(|a| a["browser_download_url"].as_str())
        })
        .map(String::from);
    Ok((tag, html_url, dl_url))
}

async fn update_check_api() -> impl IntoResponse {
    let current = env!("CARGO_PKG_VERSION");
    match fetch_latest_release().await {
        Ok((tag, url, dl_url)) => {
            let has_update = !tag.is_empty() && tag != current;
            Json(json!({
                "ok": true,
                "current": current,
                "latest": tag,
                "has_update": has_update,
                "can_self_update": dl_url.is_some(),
                "release_url": url
            }))
        }
        Err(_) => Json(json!({ "ok": true, "current": current, "has_update": false })),
    }
}

async fn update_apply_api() -> impl IntoResponse {
    let (tag, _url, dl_url) = match fetch_latest_release().await {
        Ok(v) => v,
        Err(e) => return api_err(format!("Не удалось проверить релиз: {e:#}")),
    };
    let Some(dl_url) = dl_url else {
        return api_err(format!(
            "В релизе v{tag} нет бинарника {}",
            expected_release_asset()
        ));
    };

    let client = match reqwest::Client::builder()
        .user_agent("router-xray-panel")
        .timeout(std::time::Duration::from_secs(120))
        .build()
    {
        Ok(c) => c,
        Err(e) => return api_err(e),
    };

    let bytes = match client.get(&dl_url).send().await {
        Ok(r) if r.status().is_success() => match r.bytes().await {
            Ok(b) => b,
            Err(e) => return api_err(format!("Ошибка загрузки обновления: {e:#}")),
        },
        Ok(r) => return api_err(format!("GitHub вернул HTTP {}", r.status())),
        Err(e) => return api_err(format!("Ошибка сети при скачивании: {e:#}")),
    };

    if bytes.len() < 500_000 {
        return api_err("Скачанный файл слишком мал (возможно, повреждён)");
    }
    #[cfg(target_os = "windows")]
    if !bytes.starts_with(b"MZ") {
        return api_err("Скачанный файл не является Windows .exe");
    }

    let cur_exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => return api_err(format!("Не удалось определить путь .exe: {e}")),
    };
    let new_exe = cur_exe.with_extension("new.exe");
    let old_exe = cur_exe.with_extension("old.exe");

    if let Err(e) = std::fs::write(&new_exe, &bytes) {
        return api_err(format!("Не удалось записать временный файл обновления: {e}"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&new_exe, std::fs::Permissions::from_mode(0o755));
    }

    let _ = std::fs::remove_file(&old_exe);
    if let Err(e) = std::fs::rename(&cur_exe, &old_exe) {
        let _ = std::fs::remove_file(&new_exe);
        return api_err(format!("Не удалось переименовать текущий файл: {e}"));
    }
    if let Err(e) = std::fs::rename(&new_exe, &cur_exe) {
        let _ = std::fs::rename(&old_exe, &cur_exe);
        return api_err(format!("Не удалось подменить бинарник: {e}"));
    }

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "latest": tag,
            "message": format!("Обновление v{tag} установлено! Нажмите «Перезапустить панель».")
        })),
    )
}

async fn update_restart_api() -> impl IntoResponse {
    let Ok(cur_exe) = std::env::current_exe() else {
        return api_err("Не удалось определить путь к программе");
    };
    let exe_str = cur_exe.to_string_lossy().to_string();

    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(350)).await;
        #[cfg(target_os = "windows")]
        {
            let _ = std::process::Command::new("cmd")
                .args([
                    "/C",
                    &format!("timeout /t 1 /nobreak >nul & set NO_BROWSER=1 & start \"\" \"{exe_str}\""),
                ])
                .spawn();
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = std::process::Command::new("sh")
                .args(["-c", &format!("sleep 1 && NO_BROWSER=1 '{exe_str}' &")])
                .spawn();
        }
        std::process::exit(0);
    });

    (
        StatusCode::OK,
        Json(json!({ "ok": true, "message": "Перезапускаю панель..." })),
    )
}

async fn sync_push_api(State(st): State<Arc<SharedState>>) -> impl IntoResponse {
    let (cfg, payload) = {
        let d = st.data.read().await;
        (
            d.router.clone(),
            json!({
                "subscriptions": d.subscriptions,
                "servers": d.servers,
                "primary_server_id": d.primary_server_id,
                "backup_server_ids": d.backup_server_ids,
                "bypass_ru_default": d.bypass_ru_default,
                "custom_direct_domains": d.custom_direct_domains,
                "bypass_macs": d.bypass_macs
            }),
        )
    };
    match router::push_sync_to_router(&cfg, &payload).await {
        Ok(msg) => (StatusCode::OK, Json(json!({ "ok": true, "message": msg }))),
        Err(e) => api_err(e),
    }
}

async fn sync_pull_api(State(st): State<Arc<SharedState>>) -> impl IntoResponse {
    let cfg = st.data.read().await.router.clone();
    match router::pull_sync_from_router(&cfg).await {
        Ok(val) => {
            let mode = val["mode"].as_str().unwrap_or("none");
            if mode == "sync" {
                let d_val = &val["data"];
                let mut d = st.data.write().await;
                if let Ok(subs) = serde_json::from_value(d_val["subscriptions"].clone()) {
                    d.subscriptions = subs;
                }
                if let Ok(srvs) = serde_json::from_value(d_val["servers"].clone()) {
                    d.servers = srvs;
                }
                d.primary_server_id = d_val["primary_server_id"].as_str().map(String::from);
                if let Ok(b) = serde_json::from_value(d_val["backup_server_ids"].clone()) {
                    d.backup_server_ids = b;
                }
                if let Some(bru) = d_val["bypass_ru_default"].as_bool() {
                    d.bypass_ru_default = bru;
                }
                if let Ok(doms) = serde_json::from_value(d_val["custom_direct_domains"].clone()) {
                    d.custom_direct_domains = doms;
                }
                if let Ok(macs) = serde_json::from_value(d_val["bypass_macs"].clone()) {
                    d.bypass_macs = macs;
                }
                let cnt = d.servers.len();
                let sub_cnt = d.subscriptions.len();
                drop(d);
                st.save().await;
                (StatusCode::OK, Json(json!({ "ok": true, "message": format!("Подтянуто с роутера: {sub_cnt} подписок, {cnt} серверов!") })))
            } else if mode == "config" {
                if let Ok(srvs) = serde_json::from_value::<Vec<crate::models::ServerNode>>(val["servers"].clone()) {
                    let cnt = srvs.len();
                    if cnt > 0 {
                        let mut d = st.data.write().await;
                        d.primary_server_id = Some(srvs[0].id.clone());
                        d.backup_server_ids = srvs.iter().skip(1).map(|s| s.id.clone()).collect();
                        d.servers = srvs;
                        drop(d);
                        st.save().await;
                        return (StatusCode::OK, Json(json!({ "ok": true, "message": format!("Импортировано {cnt} подключений из config.json роутера!") })));
                    }
                }
                (StatusCode::OK, Json(json!({ "ok": true, "message": "На роутере не найдено сохранённых серверов." })))
            } else {
                (StatusCode::OK, Json(json!({ "ok": true, "message": "На роутере ещё нет сохранённой синхронизации." })))
            }
        }
        Err(e) => api_err(e),
    }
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

pub(crate) async fn tcp_ping(address: String, port: u16) -> Option<u64> {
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
    // Clean up leftover .old.exe from previous self-update
    if let Ok(cur) = std::env::current_exe() {
        let _ = std::fs::remove_file(cur.with_extension("old.exe"));
    }

    let shared = Arc::new(SharedState::load());

    let args: Vec<String> = std::env::args().skip(1).collect();
    if cli::run_cli_args(shared.clone(), &args).await {
        return;
    }

    let app = Router::new()
        .route("/", get(serve_index))
        .route("/api/state", get(get_state))
        .route("/api/router/config", post(save_router))
        .route("/api/router/probe", post(probe_router_api))
        .route("/api/router/install", post(install_xray_api))
        .route("/api/router/start", post(start_vpn_api))
        .route("/api/router/stop", post(stop_vpn_api))
        .route("/api/router/diagnose", post(diagnose_router_api))
        .route("/api/router/full-logs", post(full_logs_api))
        .route("/api/router/wizard", post(router_wizard_api))
        .route("/api/router/fix", post(fix_router_api))
        .route("/api/router/clients", post(list_clients_api))
        .route("/api/router/autostart", post(autostart_api))
        .route("/api/router/speed", post(speed_sample_api))
        .route("/api/router/check-ip", post(check_ip_api))
        .route("/api/split-tunnel", post(save_split_tunnel_api))
        .route("/api/update-check", get(update_check_api))
        .route("/api/update/apply", post(update_apply_api))
        .route("/api/update/restart", post(update_restart_api))
        .route("/api/backup/export", get(export_backup_api))
        .route("/api/backup/import", post(import_backup_api))
        .route("/api/sync/push", post(sync_push_api))
        .route("/api/sync/pull", post(sync_pull_api))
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
        .route("/api/mtproto/status", post(mtproto_status_api))
        .route("/api/mtproto/install", post(mtproto_install_api))
        .route("/api/mtproto/start", post(mtproto_start_api))
        .route("/api/mtproto/stop", post(mtproto_stop_api))
        .route("/api/telegram/all-net", post(telegram_all_net_api))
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
