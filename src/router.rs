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
    AVAIL=$(df -k /overlay 2>/dev/null | awk 'NR==2{print $4}')
    [ -z "$AVAIL" ] && AVAIL=$(df -k / 2>/dev/null | awk 'NR==2{print $4}')
    if [ -f /etc/xray-panel/xray.gz ] && [ "${AVAIL:-0}" -ge 256 ]; then
        BASE="/etc/xray-panel"
    elif [ "${AVAIL:-0}" -ge 16384 ]; then
        BASE="/etc/xray-panel"
    else
        BASE="/tmp/xray-panel"
    fi
    STOR=$(df -h "$BASE" 2>/dev/null | awk 'NR==2{print $4" / "$2}')
    [ -z "$STOR" ] && STOR=$(df -h /overlay 2>/dev/null | awk 'NR==2{print $4" / "$2}')
elif [ -f /opt/etc/entware_release ] && [ ! -d /jffs ]; then
    PLAT="keenetic"
    BASE="/opt/etc/xray-panel"
    STOR=$(df -h /opt 2>/dev/null | awk 'NR==2{print $4" / "$2}')
else
    PLAT="asuswrt"
    JFFS_AVAIL=$(df -k /jffs 2>/dev/null | awk 'NR==2{print $4}')
    USB_BASE=""
    for d in /tmp/mnt/*; do
        [ -d "$d" ] || continue
        case "$d" in */defaults) continue ;; esac
        U_AVAIL=$(df -k "$d" 2>/dev/null | awk 'NR==2{print $4}')
        if [ "${U_AVAIL:-0}" -ge 20480 ]; then
            USB_BASE="$d/xray"
            break
        fi
    done

    if [ -f /jffs/xray/xray.gz ] && [ "${JFFS_AVAIL:-0}" -ge 256 ]; then
        BASE="/jffs/xray"
        STOR=$(df -h /jffs 2>/dev/null | awk 'NR==2{print $4" / "$2}')
    elif [ -n "$USB_BASE" ]; then
        BASE="$USB_BASE"
        STOR=$(df -h "$(dirname "$USB_BASE")" 2>/dev/null | awk 'NR==2{print $4" / "$2" (USB)"}')
    elif [ "${JFFS_AVAIL:-0}" -ge 16384 ]; then
        BASE="/jffs/xray"
        STOR=$(df -h /jffs 2>/dev/null | awk 'NR==2{print $4" / "$2}')
    else
        BASE="/tmp/xray-panel"
        STOR=$(df -h /tmp 2>/dev/null | awk 'NR==2{print $4" / "$2" (RAM)"}')
    fi
fi

echo "PLATFORM=$PLAT"
echo "BASE_DIR=$BASE"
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
    let mut base_dir = String::new();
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
        } else if let Some(v) = l.strip_prefix("BASE_DIR=") {
            base_dir = v.to_string();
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

    if base_dir.is_empty() {
        base_dir = platform.base_dir().to_string();
    }

    Ok(RouterStatus {
        connected: true,
        platform: platform.as_str().to_string(),
        base_dir,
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
    // Clean any broken partial xray.gz on full /jffs before probing space
    let _ = run_ssh(
        cfg,
        "if [ -f /jffs/xray/xray.gz ] && [ \"$(df -k /jffs 2>/dev/null | awk 'NR==2{print $4}')\" -lt 256 ]; then rm -f /jffs/xray/xray.gz; fi",
    )
    .await;

    let status = probe_router(cfg).await?;
    let plat = RouterPlatform::from_tag(&status.platform);
    let base_dir = status.base_dir.clone();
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
    run_ssh(cfg, &format!("mkdir -p '{base_dir}'")).await?;
    if let Err(e) = upload_bytes(cfg, &format!("{base_dir}/xray.gz"), &gz_bytes).await {
        let _ = run_ssh(cfg, &format!("rm -f '{base_dir}/xray.gz'")).await;
        return Err(e);
    }

    let check = run_ssh(
        cfg,
        &format!("gzip -t '{base_dir}/xray.gz' && echo GZIP_OK && df -h '{base_dir}' | tail -n 1"),
    )
    .await?;

    write_router_scripts(cfg, plat, &base_dir, &[]).await?;

    let ram_note = if base_dir.starts_with("/tmp") {
        "\n⚠️ На роутере мало места во флеш-памяти (/jffs), поэтому Xray установлен в ОЗУ (/tmp/xray-panel). Работает отлично до перезагрузки; для постоянного хранения подключите USB-флешку."
    } else {
        ""
    };

    Ok(format!(
        "[{plat_name}] Xray-core {tag} ({asset_name}, {size_mb:.2} МБ) установлен в {base_dir}/xray.gz!{ram_note}\n{}",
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
    base_dir: &str,
    bypass_ips: &[String],
) -> Result<()> {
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

if [ ! -f {base_dir}/xray.gz ]; then
    echo "ERROR: xray.gz missing — нажмите сначала 'Установить Xray (1 клик)'"
    exit 1
fi
if [ ! -f {base_dir}/config.json ]; then
    echo "ERROR: config.json missing — сначала выберите сервер или загрузите JSON"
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

if [ ! -f {base_dir}/xray.gz ]; then
    echo "ERROR: xray.gz missing — нажмите сначала 'Установить Xray (1 клик)'"
    exit 1
fi
if [ ! -f {base_dir}/config.json ]; then
    echo "ERROR: config.json missing — сначала выберите сервер или загрузите JSON"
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

async fn detect_platform_and_dir(cfg: &RouterConfig) -> Result<(RouterPlatform, String)> {
    let status = probe_router(cfg).await?;
    Ok((RouterPlatform::from_tag(&status.platform), status.base_dir))
}

pub async fn deploy_config_and_start(
    cfg: &RouterConfig,
    primary: &ServerNode,
    backups: &[ServerNode],
) -> Result<String> {
    let (plat, base_dir) = detect_platform_and_dir(cfg).await?;
    let config_json = build_xray_config(primary, backups);
    let config_str = serde_json::to_string_pretty(&config_json)?;

    let mut nodes: Vec<&ServerNode> = vec![primary];
    for b in backups {
        nodes.push(b);
    }
    let bypass_ips = resolve_server_ips(&nodes).await;

    write_router_scripts(cfg, plat, &base_dir, &bypass_ips).await?;
    upload_bytes(cfg, &format!("{base_dir}/config.json"), config_str.as_bytes()).await?;

    let out = run_ssh(
        cfg,
        &format!("'{base_dir}/start.sh' && sleep 1 && (ps w 2>/dev/null | grep '[x]ray run' || ps | grep '[x]ray run' || echo 'XRAY_NOT_RUNNING') && tail -n 8 /tmp/xray.log 2>/dev/null"),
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
    let (plat, base_dir) = detect_platform_and_dir(cfg).await?;
    let out = run_ssh(
        cfg,
        &format!("'{base_dir}/start.sh' && sleep 1 && (ps w 2>/dev/null | grep '[x]ray run' || ps | grep '[x]ray run' || echo 'XRAY_NOT_RUNNING')"),
    )
    .await?;
    if out.contains("XRAY_NOT_RUNNING") {
        return Err(anyhow!("Не удалось запустить Xray:\n{out}"));
    }
    Ok(format!("[{}] VPN запущен!\n{}", plat.as_str(), out.trim()))
}

pub async fn stop_vpn(cfg: &RouterConfig) -> Result<String> {
    let (plat, base_dir) = detect_platform_and_dir(cfg).await?;
    run_ssh(cfg, &format!("'{base_dir}/stop.sh'")).await?;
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

fn migrate_legacy_vless_outbounds(val: &mut serde_json::Value) {
    let Some(outbounds) = val.get_mut("outbounds").and_then(|v| v.as_array_mut()) else {
        return;
    };
    for ob in outbounds {
        let is_vless = ob
            .get("protocol")
            .and_then(|v| v.as_str())
            .map(|p| p.eq_ignore_ascii_case("vless"))
            .unwrap_or(false);
        if !is_vless {
            continue;
        }
        let Some(settings) = ob.get_mut("settings").and_then(|v| v.as_object_mut()) else {
            continue;
        };
        if let Some(vnext_val) = settings.remove("vnext") {
            if let Some(first) = vnext_val.as_array().and_then(|a| a.first()) {
                if let Some(addr) = first.get("address").cloned() {
                    settings.insert("address".into(), addr);
                }
                if let Some(port) = first.get("port").cloned() {
                    settings.insert("port".into(), port);
                }
                if let Some(user) = first
                    .get("users")
                    .and_then(|u| u.as_array())
                    .and_then(|a| a.first())
                {
                    if let Some(id) = user.get("id").cloned() {
                        settings.insert("id".into(), id);
                    }
                    if let Some(enc) = user.get("encryption").cloned() {
                        settings.insert("encryption".into(), enc);
                    }
                    if let Some(flow) = user.get("flow").and_then(|f| f.as_str()) {
                        if !flow.is_empty() {
                            settings.insert("flow".into(), serde_json::json!(flow));
                        }
                    }
                }
            }
        }
    }
}

fn strip_geo_references(val: &mut serde_json::Value) {
    let is_geo = |s: &str| s.starts_with("geosite:") || s.starts_with("geoip:");

    if let Some(servers) = val
        .get_mut("dns")
        .and_then(|d| d.get_mut("servers"))
        .and_then(|s| s.as_array_mut())
    {
        for srv in servers {
            if let Some(domains) = srv.get_mut("domains").and_then(|d| d.as_array_mut()) {
                domains.retain(|item| item.as_str().map(|s| !is_geo(s)).unwrap_or(true));
            }
        }
    }

    if let Some(rules) = val
        .get_mut("routing")
        .and_then(|r| r.get_mut("rules"))
        .and_then(|r| r.as_array_mut())
    {
        rules.retain_mut(|rule| {
            let had_domain = rule.get("domain").is_some();
            let had_ip = rule.get("ip").is_some();
            if let Some(doms) = rule.get_mut("domain").and_then(|d| d.as_array_mut()) {
                doms.retain(|item| item.as_str().map(|s| !is_geo(s)).unwrap_or(true));
            }
            if let Some(ips) = rule.get_mut("ip").and_then(|d| d.as_array_mut()) {
                ips.retain(|item| item.as_str().map(|s| !is_geo(s)).unwrap_or(true));
            }
            let empty_dom = rule
                .get("domain")
                .and_then(|d| d.as_array())
                .map(|a| a.is_empty())
                .unwrap_or(false);
            let empty_ip = rule
                .get("ip")
                .and_then(|d| d.as_array())
                .map(|a| a.is_empty())
                .unwrap_or(false);
            if empty_dom {
                if let Some(obj) = rule.as_object_mut() {
                    obj.remove("domain");
                }
            }
            if empty_ip {
                if let Some(obj) = rule.as_object_mut() {
                    obj.remove("ip");
                }
            }
            // Drop rule only if it lost all of its domain/ip matchers and has no other matcher
            let lost_all = (had_domain && empty_dom && !had_ip)
                || (had_ip && empty_ip && !had_domain)
                || (had_domain && empty_dom && had_ip && empty_ip);
            if lost_all {
                let has_other = rule.get("inboundTag").is_some()
                    || rule.get("port").is_some()
                    || rule.get("protocol").is_some()
                    || rule.get("network").is_some();
                has_other
            } else {
                true
            }
        });
    }
}

pub async fn deploy_custom_json(
    cfg: &RouterConfig,
    raw_json: &str,
    adapt_inbounds: bool,
) -> Result<String> {
    let cleaned = raw_json.trim_start_matches('\u{feff}').trim();
    let mut parsed: serde_json::Value =
        serde_json::from_str(cleaned).context("Некорректный JSON-конфиг")?;
    if !parsed.is_object() {
        return Err(anyhow!("Корневой элемент JSON должен быть объектом {{ ... }}"));
    }

    let host_pairs = collect_outbound_hosts(&parsed);

    if adapt_inbounds {
        migrate_legacy_vless_outbounds(&mut parsed);
        strip_geo_references(&mut parsed);

        if let Some(obj) = parsed.as_object_mut() {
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
    }

    let bypass_ips = resolve_host_pairs(&host_pairs).await;

    let (plat, base_dir) = detect_platform_and_dir(cfg).await?;
    let config_str = serde_json::to_string_pretty(&parsed)?;

    write_router_scripts(cfg, plat, &base_dir, &bypass_ips).await?;
    upload_bytes(cfg, &format!("{base_dir}/config.json"), config_str.as_bytes()).await?;

    let out = run_ssh(
        cfg,
        &format!("'{base_dir}/start.sh' && sleep 1 && (ps w 2>/dev/null | grep '[x]ray run' || ps | grep '[x]ray run' || echo 'XRAY_NOT_RUNNING') && tail -n 10 /tmp/xray.log 2>/dev/null"),
    )
    .await?;

    if out.contains("XRAY_NOT_RUNNING") {
        return Err(anyhow!("Xray не смог запуститься с этим JSON. Лог:\n{out}"));
    }

    Ok(format!(
        "[{}] Пользовательский JSON-конфиг применён! Исключено IP из NAT: {}{}\n{}",
        plat.as_str(),
        bypass_ips.len(),
        if adapt_inbounds { " (адаптировано под Xray 26 + роутер)" } else { " (raw JSON)" },
        out.trim()
    ))
}
