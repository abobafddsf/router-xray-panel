use anyhow::{anyhow, Context, Result};
use flate2::read::GzDecoder;
use std::io::{Cursor, Read};
use tar::Archive;

use crate::models::RouterConfig;
use crate::router::{probe_router, RouterPlatform};
use crate::ssh::{run_ssh, upload_bytes};

const TG_CIDRS: &[&str] = &[
    "91.108.4.0/22",
    "91.108.8.0/22",
    "91.108.12.0/22",
    "91.108.16.0/22",
    "91.108.20.0/22",
    "91.108.56.0/22",
    "149.154.160.0/20",
    "91.105.192.0/23",
    "95.161.76.0/24",
    "185.76.151.0/24",
];

fn mtg_dir_for(plat: RouterPlatform, base_dir: &str) -> String {
    if let Some(prefix) = base_dir.strip_suffix("/xray") {
        if prefix.starts_with("/tmp/mnt/") {
            return format!("{prefix}/mtg");
        }
    }
    if base_dir.starts_with("/tmp/") {
        return "/tmp/mtg-panel".to_string();
    }
    match plat {
        RouterPlatform::Asuswrt => "/jffs/mtg".to_string(),
        RouterPlatform::OpenWrt => "/etc/mtg-panel".to_string(),
        RouterPlatform::Keenetic => "/opt/etc/mtg-panel".to_string(),
        RouterPlatform::Padavan => "/etc/storage/mtg-panel".to_string(),
        RouterPlatform::XiaomiMiWifi => "/data/mtg-panel".to_string(),
        RouterPlatform::GenericLinux => "/opt/mtg-panel".to_string(),
    }
}

fn mtg_arch_suffix(arch: &str) -> Result<&'static str> {
    match arch.trim() {
        "armv7l" | "armv7" | "arm" => Ok("linux-armv7"),
        "aarch64" | "arm64" => Ok("linux-arm64"),
        "mipsel" | "mipsle" => Ok("linux-mipsle"),
        "mips" => Ok("linux-mips"),
        "x86_64" | "amd64" => Ok("linux-amd64"),
        other => Err(anyhow!("Неподдерживаемая архитектура для MTProto (mtg): {other}")),
    }
}

pub async fn enable_telegram_all_network(cfg: &RouterConfig, enable: bool) -> Result<String> {
    let status = probe_router(cfg).await?;
    if !enable {
        let cmd = r#"
while iptables -t nat -D PREROUTING -p tcp -j XRAY_TG_ALL 2>/dev/null; do :; done
iptables -t nat -F XRAY_TG_ALL 2>/dev/null || true
iptables -t nat -X XRAY_TG_ALL 2>/dev/null || true
echo "TG_ALL_OFF"
"#;
        run_ssh(cfg, cmd).await?;
        return Ok("Telegram на всю сеть (через Xray) отключён.".into());
    }

    if !status.xray_running {
        return Err(anyhow!(
            "Сначала запустите Xray VPN (на вкладке «Роутер» или «Серверы»), чтобы Telegram на всю сеть мог идти через туннель."
        ));
    }

    let mut rules = String::new();
    for cidr in TG_CIDRS {
        rules.push_str(&format!(
            "iptables -t nat -A XRAY_TG_ALL -d {cidr} -p tcp -j REDIRECT --to-ports 12345\n"
        ));
    }

    let cmd = format!(
        r#"
while iptables -t nat -D PREROUTING -p tcp -j XRAY_TG_ALL 2>/dev/null; do :; done
iptables -t nat -F XRAY_TG_ALL 2>/dev/null || true
iptables -t nat -X XRAY_TG_ALL 2>/dev/null || true
iptables -t nat -N XRAY_TG_ALL
{rules}
iptables -t nat -I PREROUTING 1 -p tcp -j XRAY_TG_ALL
iptables -C INPUT -p tcp --dport 12345 -j ACCEPT 2>/dev/null || iptables -I INPUT 1 -p tcp --dport 12345 -j ACCEPT 2>/dev/null || true
echo "TG_ALL_ON"
"#
    );
    run_ssh(cfg, &cmd).await?;
    Ok("✈️ Telegram включён на ВСЮ сеть дома! На всех устройствах (даже без VPN и без прокси) Telegram теперь идёт через Xray, а остальные сайты — напрямую.".into())
}

pub async fn install_mtg_on_router(cfg: &RouterConfig) -> Result<String> {
    let status = probe_router(cfg).await?;
    let plat = RouterPlatform::from_tag(&status.platform);
    let dir = mtg_dir_for(plat, &status.base_dir);
    let arch_suffix = mtg_arch_suffix(&status.arch)?;

    // Resolve latest 9seconds/mtg tag via web redirect (no GitHub API 403 rate-limit)
    let no_redir = reqwest::Client::builder()
        .user_agent("Mozilla/5.0 RouterXrayPanel")
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(15))
        .build()?;
    let mut tag = "v2.3.0".to_string();
    if let Ok(resp) = no_redir
        .get("https://github.com/9seconds/mtg/releases/latest")
        .send()
        .await
    {
        if let Some(loc) = resp.headers().get("location").and_then(|v| v.to_str().ok()) {
            if let Some(idx) = loc.find("/releases/tag/") {
                let t = loc[idx + "/releases/tag/".len()..]
                    .split(['?', '#'])
                    .next()
                    .unwrap_or("")
                    .trim();
                if !t.is_empty() {
                    tag = t.to_string();
                }
            }
        }
    }
    let ver = tag.trim_start_matches('v');
    let dl_url = format!(
        "https://github.com/9seconds/mtg/releases/download/{tag}/mtg-{ver}-{arch_suffix}.tar.gz"
    );

    let client = reqwest::Client::builder()
        .user_agent("router-xray-panel")
        .timeout(std::time::Duration::from_secs(120))
        .build()?;
    let tgz_bytes = client
        .get(&dl_url)
        .send()
        .await?
        .error_for_status()
        .context("Не удалось скачать mtg с GitHub")?
        .bytes()
        .await?;

    let mtg_bin = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
        let dec = GzDecoder::new(Cursor::new(tgz_bytes));
        let mut archive = Archive::new(dec);
        let mut bin = Vec::new();
        for entry in archive.entries()? {
            let mut e = entry?;
            let path = e.path()?.to_string_lossy().replace('\\', "/");
            if path == "mtg" || path.ends_with("/mtg") {
                e.read_to_end(&mut bin)?;
                break;
            }
        }
        if bin.is_empty() {
            return Err(anyhow!("Бинарник mtg не найден внутри архива"));
        }
        Ok(bin)
    })
    .await??;

    let mb = mtg_bin.len() as f64 / (1024.0 * 1024.0);
    run_ssh(cfg, &format!("mkdir -p '{dir}'")).await?;
    upload_bytes(cfg, &format!("{dir}/mtg"), &mtg_bin).await?;
    run_ssh(cfg, &format!("chmod +x '{dir}/mtg'")).await?;

    let ram_note = if dir.starts_with("/tmp/mtg") {
        " (установлен в ОЗУ, т.к. мало места в /jffs)"
    } else {
        ""
    };
    Ok(format!(
        "[{}] MTProto-прокси mtg {tag} ({arch_suffix}, {mb:.1} МБ) установлен в {dir}{ram_note}!",
        plat.as_str()
    ))
}

pub async fn start_mtg(
    cfg: &RouterConfig,
    port: u16,
    domain: &str,
    use_xray_socks: bool,
) -> Result<serde_json::Value> {
    let status = probe_router(cfg).await?;
    let plat = RouterPlatform::from_tag(&status.platform);
    let dir = mtg_dir_for(plat, &status.base_dir);
    let port = if port == 0 { 4433 } else { port };
    let clean_domain = domain
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
        .collect::<String>();
    let domain = if clean_domain.is_empty() {
        "google.com".to_string()
    } else {
        clean_domain
    };

    let socks_flag = if use_xray_socks {
        " -s socks5://127.0.0.1:10808"
    } else {
        ""
    };

    let stop_script = format!(
        r#"#!/bin/sh
killall mtg 2>/dev/null || true
while iptables -D INPUT -p tcp --dport {port} -j ACCEPT 2>/dev/null; do :; done
"#
    );

    let start_script = format!(
        r#"#!/bin/sh
{dir}/stop.sh
if [ ! -x {dir}/mtg ]; then
    echo "ERROR: mtg не найден в {dir} — нажмите сначала 'Установить MTProto'"
    exit 1
fi
if [ ! -s {dir}/secret.txt ]; then
    {dir}/mtg generate-secret --hex {domain} > {dir}/secret.txt 2>/dev/null
fi
SECRET=$(cat {dir}/secret.txt | tr -d '\r\n ')
if [ -z "$SECRET" ]; then
    echo "ERROR: не удалось сгенерировать секрет mtg"
    exit 1
fi
iptables -I INPUT 1 -p tcp --dport {port} -j ACCEPT 2>/dev/null || true
GOMEMLIMIT=20MiB GOGC=30 {dir}/mtg simple-run 0.0.0.0:{port} "$SECRET" -i only-ipv4 -c 256 -a 512KB{socks_flag} >/tmp/mtg.log 2>&1 &
sleep 1
echo "SECRET=$SECRET"
"#
    );

    run_ssh(cfg, &format!("mkdir -p '{dir}'")).await?;
    upload_bytes(cfg, &format!("{dir}/stop.sh"), stop_script.as_bytes()).await?;
    upload_bytes(cfg, &format!("{dir}/start.sh"), start_script.as_bytes()).await?;
    run_ssh(cfg, &format!("chmod +x '{dir}/start.sh' '{dir}/stop.sh'")).await?;

    let out = run_ssh(
        cfg,
        &format!("'{dir}/start.sh' && sleep 1 && (ps w 2>/dev/null | grep '[m]tg simple-run' || ps 2>/dev/null | grep '[m]tg simple-run' || echo 'MTG_NOT_RUNNING')"),
    )
    .await?;

    if out.contains("MTG_NOT_RUNNING") {
        let log = run_ssh(cfg, "cat /tmp/mtg.log 2>/dev/null || true")
            .await
            .unwrap_or_default();
        return Err(anyhow!("MTProto (mtg) не смог запуститься.\n{out}\n{log}"));
    }

    let secret = out
        .lines()
        .find_map(|l| l.trim().strip_prefix("SECRET="))
        .unwrap_or("")
        .trim()
        .to_string();
    let host = cfg.host.trim();
    let tg_link = format!("tg://proxy?server={host}&port={port}&secret={secret}");
    let tme_link = format!("https://t.me/proxy?server={host}&port={port}&secret={secret}");

    Ok(serde_json::json!({
        "ok": true,
        "secret": secret,
        "port": port,
        "tg_link": tg_link,
        "tme_link": tme_link,
        "message": format!("[{}] MTProto-прокси запущен на {host}:{port}{}!", plat.as_str(), if use_xray_socks { " (через Xray SOCKS5)" } else { " (напрямую)" })
    }))
}

pub async fn stop_mtg(cfg: &RouterConfig) -> Result<String> {
    let status = probe_router(cfg).await?;
    let plat = RouterPlatform::from_tag(&status.platform);
    let dir = mtg_dir_for(plat, &status.base_dir);
    run_ssh(
        cfg,
        &format!("'{dir}/stop.sh' 2>/dev/null || /jffs/mtg/stop.sh 2>/dev/null || /tmp/mtg-panel/stop.sh 2>/dev/null || killall mtg 2>/dev/null || true"),
    )
    .await?;
    Ok(format!("[{}] MTProto-прокси остановлен.", plat.as_str()))
}

pub async fn mtproto_status(cfg: &RouterConfig) -> Result<serde_json::Value> {
    let cmd = r#"
MTG_INST=$( ( [ -x /jffs/mtg/mtg ] || [ -x /tmp/mtg-panel/mtg ] || [ -x /etc/mtg-panel/mtg ] || [ -x /opt/etc/mtg-panel/mtg ] ) && echo 1 || echo 0 )
MTG_RUN=$( (ps w 2>/dev/null | grep '[m]tg simple-run' >/dev/null || ps 2>/dev/null | grep '[m]tg simple-run' >/dev/null) && echo 1 || echo 0 )
TG_ALL=$(iptables -t nat -L PREROUTING -n 2>/dev/null | grep -q 'XRAY_TG_ALL' && echo 1 || echo 0)
SECRET=$(cat /jffs/mtg/secret.txt /tmp/mtg-panel/secret.txt /etc/mtg-panel/secret.txt /opt/etc/mtg-panel/secret.txt 2>/dev/null | head -n 1 | tr -d '\r\n ')
echo "MTG_INST=$MTG_INST"
echo "MTG_RUN=$MTG_RUN"
echo "TG_ALL=$TG_ALL"
echo "SECRET=$SECRET"
"#;
    let out = run_ssh(cfg, cmd).await?;
    let mut inst = false;
    let mut run = false;
    let mut tg_all = false;
    let mut secret = String::new();
    for line in out.lines() {
        let t = line.trim();
        if t == "MTG_INST=1" { inst = true; }
        else if t == "MTG_RUN=1" { run = true; }
        else if t == "TG_ALL=1" { tg_all = true; }
        else if let Some(v) = t.strip_prefix("SECRET=") { secret = v.to_string(); }
    }
    let host = cfg.host.trim();
    let tg_link = if !secret.is_empty() {
        format!("tg://proxy?server={host}&port=4433&secret={secret}")
    } else {
        String::new()
    };
    Ok(serde_json::json!({
        "mtg_installed": inst,
        "mtg_running": run,
        "tg_all_enabled": tg_all,
        "secret": secret,
        "tg_link": tg_link
    }))
}
