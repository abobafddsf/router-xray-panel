use anyhow::{anyhow, Context, Result};
use flate2::write::GzEncoder;
use flate2::Compression;
use std::collections::HashSet;
use std::io::{Cursor, Read, Write};
use std::net::IpAddr;

use crate::models::{RouterConfig, RouterStatus, ServerNode, WifiInterfaceInfo};
use crate::ssh::{run_ssh, upload_bytes};
use crate::vless::build_xray_config;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouterPlatform {
    Asuswrt,
    OpenWrt,
    Keenetic,
}

impl RouterPlatform {
    pub fn as_str(&self) -> &'static str {
        match self {
            RouterPlatform::Asuswrt => "ASUSWRT",
            RouterPlatform::OpenWrt => "OpenWrt",
            RouterPlatform::Keenetic => "Keenetic (Entware)",
        }
    }

    pub fn from_tag(s: &str) -> Self {
        match s.trim().to_lowercase().as_str() {
            "openwrt" => RouterPlatform::OpenWrt,
            "keenetic" => RouterPlatform::Keenetic,
            _ => RouterPlatform::Asuswrt,
        }
    }

    pub fn base_dir(&self) -> &'static str {
        match self {
            RouterPlatform::Asuswrt => "/jffs/xray",
            RouterPlatform::OpenWrt => "/etc/xray-panel",
            RouterPlatform::Keenetic => "/opt/etc/xray-panel",
        }
    }
}

pub async fn probe_router(cfg: &RouterConfig) -> Result<RouterStatus> {
    let cmd = r#"
if [ -f /etc/openwrt_release ]; then
    PLAT="openwrt"
    BASE="/etc/xray-panel"
    STOR=$(df -h /overlay 2>/dev/null | awk 'NR==2{print $4" / "$2}')
    [ -z "$STOR" ] && STOR=$(df -h / 2>/dev/null | awk 'NR==2{print $4" / "$2}')
elif [ -f /opt/etc/entware_release ] && [ ! -d /jffs ]; then
    PLAT="keenetic"
    BASE="/opt/etc/xray-panel"
    STOR=$(df -h /opt 2>/dev/null | awk 'NR==2{print $4" / "$2}')
else
    PLAT="asuswrt"
    BASE="/jffs/xray"
    STOR=$(df -h /jffs 2>/dev/null | awk 'NR==2{print $4" / "$2}')
fi

echo "PLATFORM=$PLAT"
echo "ARCH=$(uname -m)"
echo "STORAGE=$STOR"
echo "INSTALLED=$([ -f "$BASE/xray.gz" ] && echo 1 || echo 0)"
echo "RUNNING=$(ps w 2>/dev/null | grep '[x]ray run' >/dev/null || ps 2>/dev/null | grep '[x]ray run' >/dev/null && echo 1 || echo 0)"

echo "===WIFI_START==="
if [ "$PLAT" = "asuswrt" ]; then
    nvram show 2>/dev/null | grep -E '^wl[0-9]+(\.[0-9]+)?_ssid=' | sort
elif [ "$PLAT" = "openwrt" ]; then
    for dev in $(ip -o link show 2>/dev/null | awk -F': ' '{print $2}' | grep -E '^(br-|wlan|phy|ap|ra|wl)'); do
        echo "${dev}_ssid=${dev}"
    done
else
    for dev in $(ip -o link show 2>/dev/null | awk -F': ' '{print $2}' | grep -E '^(br|ra|wl|wifi)'); do
        echo "${dev}_ssid=${dev}"
    done
fi
echo "===WIFI_END==="

echo "===EBT==="
ebtables -t broute -L --Lc 2>/dev/null | grep '0x4800' || echo "none"
echo "===NAT==="
iptables -t nat -L PREROUTING -n -v 2>/dev/null | grep -E '0x4800|XRAY_IOT' || echo "none"
"#;

    let out = run_ssh(cfg, cmd).await?;
    let mut platform = RouterPlatform::Asuswrt;
    let mut arch = String::new();
    let mut storage_free = String::new();
    let mut xray_installed = false;
    let mut xray_running = false;
    let mut wifi_interfaces = Vec::new();
    let mut ebt_packets = String::new();
    let mut nat_packets = String::new();

    let mut section = "";
    for line in out.lines() {
        let l = line.trim();
        if l == "===WIFI_START===" {
            section = "wifi";
            continue;
        } else if l == "===WIFI_END===" {
            section = "";
            continue;
        } else if l == "===EBT===" {
            section = "ebt";
            continue;
        } else if l == "===NAT===" {
            section = "nat";
            continue;
        }

        if section == "wifi" {
            if let Some((k, v)) = l.split_once('=') {
                let iface = k.trim_end_matches("_ssid").to_string();
                let ssid = v.trim().to_string();
                if !ssid.is_empty() {
                    wifi_interfaces.push(WifiInterfaceInfo { iface, ssid });
                }
            }
        } else if section == "ebt" {
            if !ebt_packets.is_empty() {
                ebt_packets.push('\n');
            }
            ebt_packets.push_str(l);
        } else if section == "nat" {
            if !nat_packets.is_empty() {
                nat_packets.push('\n');
            }
            nat_packets.push_str(l);
        } else if let Some(v) = l.strip_prefix("PLATFORM=") {
            platform = RouterPlatform::from_tag(v);
        } else if let Some(v) = l.strip_prefix("ARCH=") {
            arch = v.to_string();
        } else if let Some(v) = l.strip_prefix("STORAGE=") {
            storage_free = v.to_string();
        } else if let Some(v) = l.strip_prefix("INSTALLED=") {
            xray_installed = v == "1";
        } else if let Some(v) = l.strip_prefix("RUNNING=") {
            xray_running = v == "1";
        }
    }

    Ok(RouterStatus {
        connected: true,
        platform: platform.as_str().to_string(),
        arch,
        storage_free,
        xray_installed,
        xray_running,
        wifi_interfaces,
        ebt_packets,
        nat_packets,
        raw_info: out,
    })
}

fn xray_asset_for_arch(arch: &str) -> Result<&'static str> {
    match arch.trim() {
        "armv7l" | "armv7" | "arm" => Ok("Xray-linux-arm32-v7a.zip"),
        "aarch64" | "arm64" => Ok("Xray-linux-arm64-v8a.zip"),
        "mipsel" | "mipsle" => Ok("Xray-linux-mips32le.zip"),
        "mips" => Ok("Xray-linux-mips32.zip"),
        "x86_64" | "amd64" => Ok("Xray-linux-64.zip"),
        other => Err(anyhow!("Неподдерживаемая архитектура роутера: {other}")),
    }
}

pub async fn install_xray_on_router(cfg: &RouterConfig) -> Result<String> {
    let status = probe_router(cfg).await?;
    let plat = RouterPlatform::from_tag(&status.platform);
    let base_dir = plat.base_dir();
    let asset_name = xray_asset_for_arch(&status.arch)?;

    let client = reqwest::Client::builder()
        .user_agent("router-xray-panel/0.2")
        .timeout(std::time::Duration::from_secs(120))
        .build()?;

    let release: serde_json::Value = client
        .get("https://api.github.com/repos/XTLS/Xray-core/releases/latest")
        .send()
        .await?
        .json()
        .await
        .context("Не удалось получить список релизов Xray-core с GitHub")?;

    let tag = release["tag_name"].as_str().unwrap_or("latest").to_string();
    let download_url = release["assets"]
        .as_array()
        .and_then(|arr| {
            arr.iter()
                .find(|a| a["name"].as_str() == Some(asset_name))
                .and_then(|a| a["browser_download_url"].as_str())
        })
        .ok_or_else(|| anyhow!("Файл {asset_name} не найден в последнем релизе Xray-core"))?
        .to_string();

    let zip_bytes = client
        .get(&download_url)
        .send()
        .await?
        .bytes()
        .await
        .context("Ошибка скачивания архива Xray-core")?;

    let gz_bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
        let reader = Cursor::new(zip_bytes);
        let mut archive = zip::ZipArchive::new(reader)?;
        let mut xray_file = archive
            .by_name("xray")
            .context("В архиве не найден бинарник xray")?;
        let mut raw_bin = Vec::with_capacity(xray_file.size() as usize);
        xray_file.read_to_end(&mut raw_bin)?;

        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&raw_bin)?;
        Ok(encoder.finish()?)
    })
    .await??;

    let size_mb = (gz_bytes.len() as f64) / (1024.0 * 1024.0);
    run_ssh(cfg, &format!("mkdir -p {base_dir}")).await?;
    upload_bytes(cfg, &format!("{base_dir}/xray.gz"), &gz_bytes).await?;

    let check = run_ssh(
        cfg,
        &format!("gzip -t {base_dir}/xray.gz && echo GZIP_OK && df -h {base_dir} | tail -n 1"),
    )
    .await?;

    write_router_scripts(cfg, plat, &[]).await?;

    Ok(format!(
        "[{plat_name}] Xray-core {tag} ({asset_name}, {size_mb:.2} МБ) установлен в {base_dir}/xray.gz!\n{}",
        check.trim(),
        plat_name = plat.as_str()
    ))
}

async fn resolve_server_ips(nodes: &[&ServerNode]) -> Vec<String> {
    let mut ips = HashSet::new();
    for node in nodes {
        if let Ok(ip) = node.address.parse::<IpAddr>() {
            if ip.is_ipv4() {
                ips.insert(format!("{ip}/32"));
            }
        } else if let Ok(addrs) = tokio::net::lookup_host((node.address.as_str(), node.port)).await
        {
            for sa in addrs {
                if sa.ip().is_ipv4() {
                    ips.insert(format!("{}/32", sa.ip()));
                }
            }
        }
    }
    ips.into_iter().collect()
}

pub async fn write_router_scripts(
    cfg: &RouterConfig,
    plat: RouterPlatform,
    bypass_ips: &[String],
) -> Result<()> {
    let base_dir = plat.base_dir();
    let iface = if cfg.wifi_interface.trim().is_empty() {
        match plat {
            RouterPlatform::Asuswrt => "wl0.2",
            RouterPlatform::OpenWrt => "br-lan",
            RouterPlatform::Keenetic => "br0",
        }
    } else {
        cfg.wifi_interface.trim()
    };

    let mut bypass_list = vec![
        "127.0.0.0/8".to_string(),
        "10.0.0.0/8".to_string(),
        "172.16.0.0/12".to_string(),
        "192.168.0.0/16".to_string(),
        "169.254.0.0/16".to_string(),
        "224.0.0.0/4".to_string(),
        "240.0.0.0/4".to_string(),
    ];
    bypass_list.extend(bypass_ips.iter().cloned());
    let bypass_str = bypass_list.join(" ");

    let (stop_script, start_script) = match plat {
        RouterPlatform::Asuswrt => {
            let stop = r#"#!/bin/sh
killall xray 2>/dev/null || true

for IF in wl0 wl0.1 wl0.2 wl0.3 wl0.4 wl1 wl1.1 wl1.2 wl1.3 wl2 wl2.1 wl2.2; do
    ebtables -t broute -D BROUTING -i "$IF" -p IPv4 -j mark --mark-or 0x4800 --mark-target ACCEPT 2>/dev/null || true
done

iptables -t nat -D PREROUTING -m mark --mark 0x4800/0x4800 -p udp --dport 53 -j REDIRECT --to-ports 1053 2>/dev/null || true
iptables -t nat -D PREROUTING -m mark --mark 0x4800/0x4800 -p tcp -j XRAY_IOT 2>/dev/null || true
iptables -t nat -F XRAY_IOT 2>/dev/null || true
iptables -t nat -X XRAY_IOT 2>/dev/null || true

iptables -D INPUT -m mark --mark 0x4800/0x4800 -p tcp --dport 12345 -j ACCEPT 2>/dev/null || true
iptables -D INPUT -m mark --mark 0x4800/0x4800 -p udp --dport 1053 -j ACCEPT 2>/dev/null || true
iptables -D FORWARD -m mark --mark 0x4800/0x4800 -p udp --dport 443 -j DROP 2>/dev/null || true
"#
            .to_string();

            let start = format!(
                r#"#!/bin/sh
{base_dir}/stop.sh

if [ ! -f {base_dir}/xray.gz ] || [ ! -f {base_dir}/config.json ]; then
    echo "ERROR: xray.gz or config.json missing"
    exit 1
fi

if [ ! -x /tmp/xray ]; then
    gzip -dc {base_dir}/xray.gz > /tmp/xray
    chmod +x /tmp/xray
fi

/tmp/xray run -c {base_dir}/config.json >/tmp/xray.log 2>&1 &
sleep 2

ebtables -t broute -A BROUTING -i {iface} -p IPv4 -j mark --mark-or 0x4800 --mark-target ACCEPT

iptables -t nat -N XRAY_IOT
for net in {bypass_str}; do
    iptables -t nat -A XRAY_IOT -d "$net" -j RETURN
done
iptables -t nat -A XRAY_IOT -p tcp -j REDIRECT --to-ports 12345

iptables -t nat -I PREROUTING 1 -m mark --mark 0x4800/0x4800 -p udp --dport 53 -j REDIRECT --to-ports 1053
iptables -t nat -I PREROUTING 2 -m mark --mark 0x4800/0x4800 -p tcp -j XRAY_IOT

iptables -I INPUT 1 -m mark --mark 0x4800/0x4800 -p tcp --dport 12345 -j ACCEPT
iptables -I INPUT 2 -m mark --mark 0x4800/0x4800 -p udp --dport 1053 -j ACCEPT
iptables -I FORWARD 1 -m mark --mark 0x4800/0x4800 -p udp --dport 443 -j DROP
"#
            );
            (stop, start)
        }
        RouterPlatform::OpenWrt | RouterPlatform::Keenetic => {
            let stop = format!(
                r#"#!/bin/sh
killall xray 2>/dev/null || true

iptables -t nat -D PREROUTING -i {iface} -p udp --dport 53 -j REDIRECT --to-ports 1053 2>/dev/null || true
iptables -t nat -D PREROUTING -i {iface} -p tcp -j XRAY_IOT 2>/dev/null || true
iptables -t nat -F XRAY_IOT 2>/dev/null || true
iptables -t nat -X XRAY_IOT 2>/dev/null || true

iptables -D INPUT -i {iface} -p tcp --dport 12345 -j ACCEPT 2>/dev/null || true
iptables -D INPUT -i {iface} -p udp --dport 1053 -j ACCEPT 2>/dev/null || true
iptables -D FORWARD -i {iface} -p udp --dport 443 -j DROP 2>/dev/null || true
"#
            );

            let start = format!(
                r#"#!/bin/sh
{base_dir}/stop.sh

if [ ! -f {base_dir}/xray.gz ] || [ ! -f {base_dir}/config.json ]; then
    echo "ERROR: xray.gz or config.json missing"
    exit 1
fi

if [ ! -x /tmp/xray ]; then
    gzip -dc {base_dir}/xray.gz > /tmp/xray
    chmod +x /tmp/xray
fi

/tmp/xray run -c {base_dir}/config.json >/tmp/xray.log 2>&1 &
sleep 2

iptables -t nat -N XRAY_IOT
for net in {bypass_str}; do
    iptables -t nat -A XRAY_IOT -d "$net" -j RETURN
done
iptables -t nat -A XRAY_IOT -p tcp -j REDIRECT --to-ports 12345

iptables -t nat -I PREROUTING 1 -i {iface} -p udp --dport 53 -j REDIRECT --to-ports 1053
iptables -t nat -I PREROUTING 2 -i {iface} -p tcp -j XRAY_IOT

iptables -I INPUT 1 -i {iface} -p tcp --dport 12345 -j ACCEPT
iptables -I INPUT 2 -i {iface} -p udp --dport 1053 -j ACCEPT
iptables -I FORWARD 1 -i {iface} -p udp --dport 443 -j DROP
"#
            );
            (stop, start)
        }
    };

    run_ssh(cfg, &format!("mkdir -p {base_dir}")).await?;
    upload_bytes(cfg, &format!("{base_dir}/stop.sh"), stop_script.as_bytes()).await?;
    upload_bytes(cfg, &format!("{base_dir}/start.sh"), start_script.as_bytes()).await?;
    run_ssh(cfg, &format!("chmod +x {base_dir}/start.sh {base_dir}/stop.sh")).await?;
    Ok(())
}

async fn detect_platform(cfg: &RouterConfig) -> Result<RouterPlatform> {
    let status = probe_router(cfg).await?;
    Ok(RouterPlatform::from_tag(&status.platform))
}

pub async fn deploy_config_and_start(
    cfg: &RouterConfig,
    primary: &ServerNode,
    backups: &[ServerNode],
) -> Result<String> {
    let plat = detect_platform(cfg).await?;
    let base_dir = plat.base_dir();
    let config_json = build_xray_config(primary, backups);
    let config_str = serde_json::to_string_pretty(&config_json)?;

    let mut nodes: Vec<&ServerNode> = vec![primary];
    for b in backups {
        nodes.push(b);
    }
    let bypass_ips = resolve_server_ips(&nodes).await;

    write_router_scripts(cfg, plat, &bypass_ips).await?;
    upload_bytes(cfg, &format!("{base_dir}/config.json"), config_str.as_bytes()).await?;

    let out = run_ssh(
        cfg,
        &format!("{base_dir}/start.sh && sleep 1 && (ps w 2>/dev/null | grep '[x]ray run' || ps | grep '[x]ray run' || echo 'XRAY_NOT_RUNNING') && tail -n 8 /tmp/xray.log 2>/dev/null"),
    )
    .await?;

    if out.contains("XRAY_NOT_RUNNING") {
        return Err(anyhow!("Xray не смог запуститься. Лог:\n{out}"));
    }

    let backup_summary = if backups.is_empty() {
        String::new()
    } else {
        let names: Vec<String> = backups
            .iter()
            .enumerate()
            .map(|(i, b)| format!("#{} {}", i + 1, b.name))
            .collect();
        format!(" | Резервы: {}", names.join(" → "))
    };

    Ok(format!(
        "[{}] Применено! Основной: {}{}\n{}",
        plat.as_str(),
        primary.name,
        backup_summary,
        out.trim()
    ))
}

pub async fn start_vpn(cfg: &RouterConfig) -> Result<String> {
    let plat = detect_platform(cfg).await?;
    let base_dir = plat.base_dir();
    let out = run_ssh(
        cfg,
        &format!("{base_dir}/start.sh && sleep 1 && (ps w 2>/dev/null | grep '[x]ray run' || ps | grep '[x]ray run' || echo 'XRAY_NOT_RUNNING')"),
    )
    .await?;
    if out.contains("XRAY_NOT_RUNNING") {
        return Err(anyhow!("Не удалось запустить Xray:\n{out}"));
    }
    Ok(format!("[{}] VPN запущен!\n{}", plat.as_str(), out.trim()))
}

pub async fn stop_vpn(cfg: &RouterConfig) -> Result<String> {
    let plat = detect_platform(cfg).await?;
    let base_dir = plat.base_dir();
    run_ssh(cfg, &format!("{base_dir}/stop.sh")).await?;
    Ok(format!(
        "[{}] VPN остановлен, маршрутизация возвращена в обычный режим.",
        plat.as_str()
    ))
}

fn collect_outbound_hosts(val: &serde_json::Value) -> Vec<(String, u16)> {
    let mut hosts = Vec::new();
    let Some(outbounds) = val.get("outbounds").and_then(|v| v.as_array()) else {
        return hosts;
    };
    for ob in outbounds {
        let Some(settings) = ob.get("settings") else {
            continue;
        };
        if let Some(addr) = settings.get("address").and_then(|v| v.as_str()) {
            let port = settings.get("port").and_then(|v| v.as_u64()).unwrap_or(443) as u16;
            hosts.push((addr.to_string(), port));
        }
        if let Some(vnext) = settings.get("vnext").and_then(|v| v.as_array()) {
            for item in vnext {
                if let Some(addr) = item.get("address").and_then(|v| v.as_str()) {
                    let port = item.get("port").and_then(|v| v.as_u64()).unwrap_or(443) as u16;
                    hosts.push((addr.to_string(), port));
                }
            }
        }
        if let Some(servers) = settings.get("servers").and_then(|v| v.as_array()) {
            for item in servers {
                if let Some(addr) = item.get("address").and_then(|v| v.as_str()) {
                    let port = item.get("port").and_then(|v| v.as_u64()).unwrap_or(443) as u16;
                    hosts.push((addr.to_string(), port));
                }
            }
        }
    }
    hosts
}

async fn resolve_host_pairs(pairs: &[(String, u16)]) -> Vec<String> {
    let mut ips = HashSet::new();
    for (addr, port) in pairs {
        if let Ok(ip) = addr.parse::<IpAddr>() {
            if ip.is_ipv4() {
                ips.insert(format!("{ip}/32"));
            }
        } else if let Ok(addrs) = tokio::net::lookup_host((addr.as_str(), *port)).await {
            for sa in addrs {
                if sa.ip().is_ipv4() {
                    ips.insert(format!("{}/32", sa.ip()));
                }
            }
        }
    }
    ips.into_iter().collect()
}

pub async fn deploy_custom_json(
    cfg: &RouterConfig,
    raw_json: &str,
    adapt_inbounds: bool,
) -> Result<String> {
    let mut parsed: serde_json::Value =
        serde_json::from_str(raw_json).context("Некорректный JSON-конфиг")?;
    let Some(obj) = parsed.as_object_mut() else {
        return Err(anyhow!("Корневой элемент JSON должен быть объектом {{ ... }}"));
    };

    if adapt_inbounds {
        obj.insert(
            "log".into(),
            serde_json::json!({
                "access": "none",
                "loglevel": "warning"
            }),
        );
        obj.insert(
            "inbounds".into(),
            serde_json::json!([
                {
                    "tag": "tproxy-tcp",
                    "listen": "0.0.0.0",
                    "port": 12345,
                    "protocol": "dokodemo-door",
                    "settings": {
                        "network": "tcp",
                        "followRedirect": true
                    },
                    "sniffing": {
                        "enabled": true,
                        "destOverride": ["http", "tls"]
                    }
                },
                {
                    "tag": "dns-udp",
                    "listen": "0.0.0.0",
                    "port": 1053,
                    "protocol": "dokodemo-door",
                    "settings": {
                        "address": "1.1.1.1",
                        "port": 53,
                        "network": "udp"
                    }
                }
            ]),
        );
    }

    let host_pairs = collect_outbound_hosts(&parsed);
    let bypass_ips = resolve_host_pairs(&host_pairs).await;

    let plat = detect_platform(cfg).await?;
    let base_dir = plat.base_dir();
    let config_str = serde_json::to_string_pretty(&parsed)?;

    write_router_scripts(cfg, plat, &bypass_ips).await?;
    upload_bytes(cfg, &format!("{base_dir}/config.json"), config_str.as_bytes()).await?;

    let out = run_ssh(
        cfg,
        &format!("{base_dir}/start.sh && sleep 1 && (ps w 2>/dev/null | grep '[x]ray run' || ps | grep '[x]ray run' || echo 'XRAY_NOT_RUNNING') && tail -n 10 /tmp/xray.log 2>/dev/null"),
    )
    .await?;

    if out.contains("XRAY_NOT_RUNNING") {
        return Err(anyhow!("Xray не смог запуститься с этим JSON. Лог:\n{out}"));
    }

    Ok(format!(
        "[{}] Пользовательский JSON-конфиг применён! Исключено IP из NAT: {}{}\n{}",
        plat.as_str(),
        bypass_ips.len(),
        if adapt_inbounds { " (inbounds адаптированы)" } else { " (raw JSON)" },
        out.trim()
    ))
}
