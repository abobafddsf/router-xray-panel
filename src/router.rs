use anyhow::{anyhow, Context, Result};
use flate2::write::GzEncoder;
use flate2::Compression;
use std::collections::HashSet;
use std::io::{Cursor, Read, Write};
use std::net::IpAddr;

use crate::models::{ClientDevice, DiagIssue, DiagReport, RouterConfig, RouterStatus, ServerNode, WifiInterfaceInfo};
use crate::ssh::{run_ssh, upload_bytes};
use crate::vless::{build_direct_domains, build_xray_config};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouterPlatform {
    Asuswrt,
    OpenWrt,
    Keenetic,
    Padavan,
    XiaomiMiWifi,
    GenericLinux,
}

impl RouterPlatform {
    pub fn as_str(&self) -> &'static str {
        match self {
            RouterPlatform::Asuswrt => "ASUSWRT",
            RouterPlatform::OpenWrt => "OpenWrt",
            RouterPlatform::Keenetic => "Keenetic (Entware)",
            RouterPlatform::Padavan => "Padavan",
            RouterPlatform::XiaomiMiWifi => "Xiaomi MiWiFi",
            RouterPlatform::GenericLinux => "Linux Router",
        }
    }

    pub fn from_tag(s: &str) -> Self {
        let low = s.trim().to_lowercase();
        if low.contains("miwifi") || low.contains("xiaomi") {
            RouterPlatform::XiaomiMiWifi
        } else if low.contains("padavan") {
            RouterPlatform::Padavan
        } else if low.contains("openwrt") || low.contains("gl.inet") {
            RouterPlatform::OpenWrt
        } else if low.contains("keenetic") {
            RouterPlatform::Keenetic
        } else if low.contains("linux") {
            RouterPlatform::GenericLinux
        } else {
            RouterPlatform::Asuswrt
        }
    }

    pub fn base_dir(&self) -> &'static str {
        match self {
            RouterPlatform::Asuswrt => "/jffs/xray",
            RouterPlatform::OpenWrt => "/etc/xray-panel",
            RouterPlatform::Keenetic => "/opt/etc/xray-panel",
            RouterPlatform::Padavan => "/etc/storage/xray-panel",
            RouterPlatform::XiaomiMiWifi => "/data/xray-panel",
            RouterPlatform::GenericLinux => "/opt/xray-panel",
        }
    }
}

pub async fn probe_router(cfg: &RouterConfig) -> Result<RouterStatus> {
    let cmd = r#"
if [ -f /usr/share/xiaoqiang/xiaoqiang_version ] || [ -d /data/userdisk ]; then
    PLAT="miwifi"
    AVAIL=$(df -k /data 2>/dev/null | awk 'NR==2{print $4}')
    if [ "${AVAIL:-0}" -ge 16384 ]; then BASE="/data/xray-panel"; else BASE="/tmp/xray-panel"; fi
    STOR=$(df -h "$BASE" 2>/dev/null | awk 'NR==2{print $4" / "$2}')
elif [ -f /etc/storage/post_wan_script.sh ] || [ -x /sbin/mtd_storage.sh ]; then
    PLAT="padavan"
    AVAIL=$(df -k /etc/storage 2>/dev/null | awk 'NR==2{print $4}')
    if [ "${AVAIL:-0}" -ge 16384 ]; then BASE="/etc/storage/xray-panel"; else BASE="/tmp/xray-panel"; fi
    STOR=$(df -h "$BASE" 2>/dev/null | awk 'NR==2{print $4" / "$2}')
elif [ -f /etc/openwrt_release ]; then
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
elif [ -d /jffs ] || command -v nvram >/dev/null 2>&1; then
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
else
    PLAT="linux"
    AVAIL=$(df -k /opt 2>/dev/null | awk 'NR==2{print $4}')
    if [ -w /opt ] && [ "${AVAIL:-0}" -ge 16384 ]; then BASE="/opt/xray-panel"; else BASE="/tmp/xray-panel"; fi
    STOR=$(df -h "$BASE" 2>/dev/null | awk 'NR==2{print $4" / "$2}')
fi

RMODEL=""
if [ -f /usr/share/xiaoqiang/xiaoqiang_version ]; then
    HW=$(grep -m1 'HARDWARE' /usr/share/xiaoqiang/xiaoqiang_version 2>/dev/null | cut -d"'" -f2)
    ROM=$(grep -m1 'ROM' /usr/share/xiaoqiang/xiaoqiang_version 2>/dev/null | cut -d"'" -f2)
    [ -n "$HW" ] && RMODEL="Xiaomi $HW (MiWiFi $ROM)"
fi
if [ -z "$RMODEL" ] && [ -f /tmp/sysinfo/model ]; then
    RMODEL=$(tr -d '\0\r\n' < /tmp/sysinfo/model 2>/dev/null)
elif [ -z "$RMODEL" ] && [ -f /proc/device-tree/model ]; then
    RMODEL=$(tr -d '\0\r\n' < /proc/device-tree/model 2>/dev/null)
fi
if [ -z "$RMODEL" ] && command -v nvram >/dev/null 2>&1; then
    PID=$(nvram get productid 2>/dev/null)
    [ -z "$PID" ] && PID=$(nvram get model 2>/dev/null)
    FW=$(nvram get firmver 2>/dev/null)
    BLD=$(nvram get buildno 2>/dev/null)
    if [ -n "$PID" ]; then
        RMODEL="ASUS $PID"
        [ -n "$FW" ] && RMODEL="$RMODEL (fw $FW.$BLD)"
    fi
fi
if [ -z "$RMODEL" ] && command -v ndmc >/dev/null 2>&1; then
    RMODEL=$(ndmc -c "show version" 2>/dev/null | awk -F': ' '/model|title/ {print $2; exit}')
fi
[ -z "$RMODEL" ] && RMODEL=$(grep -m1 -E '^(Hardware|machine|model name)' /proc/cpuinfo 2>/dev/null | cut -d: -f2 | xargs)
echo "ROUTER_MODEL=$RMODEL"
echo "PLATFORM=$PLAT"
echo "BASE_DIR=$BASE"
echo "ARCH=$(uname -m)"
echo "STORAGE=$STOR"
echo "INSTALLED=$( ( [ -f "$BASE/xray.gz" ] || [ -x /tmp/xray ] ) && echo 1 || echo 0 )"
echo "RUNNING=$(ps w 2>/dev/null | grep '[x]ray run' >/dev/null || ps 2>/dev/null | grep '[x]ray run' >/dev/null && echo 1 || echo 0)"
modprobe nfnetlink_queue 2>/dev/null || true
modprobe xt_NFQUEUE 2>/dev/null || true
echo "ZAPRET_INSTALLED=$( ( [ -x /jffs/zapret/nfqws ] || [ -x /tmp/zapret-panel/nfqws ] || [ -x /etc/zapret-panel/nfqws ] || [ -x /opt/etc/zapret-panel/nfqws ] || [ -x "$(dirname "$BASE")/zapret/nfqws" ] ) && echo 1 || echo 0 )"
echo "ZAPRET_RUNNING=$(ps w 2>/dev/null | grep '[n]fqws' >/dev/null || ps 2>/dev/null | grep '[n]fqws' >/dev/null && echo 1 || echo 0)"
echo "NFQUEUE=$(grep -q 'NFQUEUE' /proc/net/ip_tables_targets 2>/dev/null && echo 1 || echo 0)"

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
    let mut zapret_installed = false;
    let mut zapret_running = false;
    let mut nfqueue_supported = false;
    let mut router_model = String::new();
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
        } else if let Some(v) = l.strip_prefix("ZAPRET_INSTALLED=") {
            zapret_installed = v == "1";
        } else if let Some(v) = l.strip_prefix("ZAPRET_RUNNING=") {
            zapret_running = v == "1";
        } else if let Some(v) = l.strip_prefix("NFQUEUE=") {
            nfqueue_supported = v == "1";
        } else if let Some(v) = l.strip_prefix("ROUTER_MODEL=") {
            router_model = v.trim().to_string();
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
        zapret_installed,
        zapret_running,
        nfqueue_supported,
        router_model,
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

    let no_redir = reqwest::Client::builder()
        .user_agent("Mozilla/5.0 RouterXrayPanel")
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(15))
        .build()?;
    let mut tag = String::new();
    if let Ok(resp) = no_redir
        .get("https://github.com/XTLS/Xray-core/releases/latest")
        .send()
        .await
    {
        if let Some(loc) = resp.headers().get("location").and_then(|v| v.to_str().ok()) {
            if let Some(idx) = loc.find("/releases/tag/") {
                tag = loc[idx + "/releases/tag/".len()..]
                    .split(['?', '#'])
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string();
            }
        }
    }

    let client = reqwest::Client::builder()
        .user_agent("router-xray-panel/0.7")
        .timeout(std::time::Duration::from_secs(120))
        .build()?;

    let download_url = if !tag.is_empty() {
        format!("https://github.com/XTLS/Xray-core/releases/download/{tag}/{asset_name}")
    } else {
        let release: serde_json::Value = client
            .get("https://api.github.com/repos/XTLS/Xray-core/releases/latest")
            .send()
            .await?
            .json()
            .await
            .context("Не удалось получить список релизов Xray-core с GitHub")?;
        tag = release["tag_name"].as_str().unwrap_or("latest").to_string();
        release["assets"]
            .as_array()
            .and_then(|arr| {
                arr.iter()
                    .find(|a| a["name"].as_str() == Some(asset_name))
                    .and_then(|a| a["browser_download_url"].as_str())
            })
            .ok_or_else(|| anyhow!("Файл {asset_name} не найден в последнем релизе Xray-core"))?
            .to_string()
    };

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

    let check = if base_dir.starts_with("/tmp") {
        // RAM mode: unpack directly to /tmp/xray and remove xray.gz to save ~13 MB RAM
        run_ssh(
            cfg,
            &format!("gzip -dc '{base_dir}/xray.gz' > /tmp/xray && chmod +x /tmp/xray && rm -f '{base_dir}/xray.gz' && echo UNPACKED_RAM_OK && df -h /tmp | tail -n 1"),
        )
        .await?
    } else {
        run_ssh(
            cfg,
            &format!("gzip -t '{base_dir}/xray.gz' && echo GZIP_OK && df -h '{base_dir}' | tail -n 1"),
        )
        .await?
    };

    let ifaces = matching_asus_ifaces(&status, &cfg.wifi_interface);
    write_router_scripts(cfg, plat, &base_dir, &ifaces, &[], &[]).await?;

    let ram_note = if base_dir.starts_with("/tmp") {
        "\n⚠️ На роутере мало места во флеш-памяти (/jffs), поэтому Xray распакован прямо в ОЗУ (/tmp/xray, архив удалён для экономии +13 МБ RAM). Работает до перезагрузки; для постоянного хранения подключите USB-флешку."
    } else {
        ""
    };

    Ok(format!(
        "[{plat_name}] Xray-core {tag} ({asset_name}, {size_mb:.2} МБ) установлен!{ram_note}\n{}",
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

fn matching_asus_ifaces(status: &RouterStatus, selected_iface: &str) -> Vec<String> {
    let target = selected_iface.trim();
    if target.is_empty() {
        return vec!["wl0.2".to_string()];
    }
    if let Some(found) = status.wifi_interfaces.iter().find(|w| w.iface == target) {
        let mut all: Vec<String> = status
            .wifi_interfaces
            .iter()
            .filter(|w| w.ssid == found.ssid)
            .map(|w| w.iface.clone())
            .collect();
        if !all.is_empty() {
            all.sort();
            all.dedup();
            return all;
        }
    }
    vec![target.to_string()]
}

pub async fn write_router_scripts(
    cfg: &RouterConfig,
    plat: RouterPlatform,
    base_dir: &str,
    ifaces: &[String],
    bypass_ips: &[String],
    bypass_macs: &[String],
) -> Result<()> {
    let primary_iface = ifaces
        .first()
        .map(|s| s.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(match plat {
            RouterPlatform::Asuswrt => "wl0.2",
            RouterPlatform::OpenWrt | RouterPlatform::XiaomiMiWifi => "br-lan",
            RouterPlatform::Keenetic | RouterPlatform::Padavan | RouterPlatform::GenericLinux => "br0",
        });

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
if [ -f /tmp/xray_wd.pid ]; then
    kill $(cat /tmp/xray_wd.pid) 2>/dev/null || true
    rm -f /tmp/xray_wd.pid
fi
killall xray 2>/dev/null || true

for IF in wl0 wl0.1 wl0.2 wl0.3 wl0.4 wl1 wl1.1 wl1.2 wl1.3 wl1.4 wl2 wl2.1 wl2.2; do
    while ebtables -t broute -D BROUTING -i "$IF" -p IPv4 -j mark --mark-or 0x4800 --mark-target ACCEPT 2>/dev/null; do :; done
done

while iptables -t nat -D PREROUTING -m mark --mark 0x4800/0x4800 -p udp --dport 53 -j REDIRECT --to-ports 1053 2>/dev/null; do :; done
while iptables -t nat -D PREROUTING -m mark --mark 0x4800/0x4800 -p tcp -j XRAY_IOT 2>/dev/null; do :; done
iptables -t nat -F XRAY_IOT 2>/dev/null || true
iptables -t nat -X XRAY_IOT 2>/dev/null || true

while iptables -D INPUT -m mark --mark 0x4800/0x4800 -p tcp --dport 12345 -j ACCEPT 2>/dev/null; do :; done
while iptables -D INPUT -m mark --mark 0x4800/0x4800 -p udp --dport 1053 -j ACCEPT 2>/dev/null; do :; done
while iptables -D FORWARD -m mark --mark 0x4800/0x4800 -p udp --dport 443 -j DROP 2>/dev/null; do :; done
"#
            .to_string();

            let ebt_rules: String = ifaces
                .iter()
                .map(|i| {
                    format!(
                        "if ip link show {i} >/dev/null 2>&1; then ebtables -t broute -A BROUTING -i {i} -p IPv4 -j mark --mark-or 0x4800 --mark-target ACCEPT; fi"
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");

            let mac_bypass_rules: String = bypass_macs
                .iter()
                .map(|m| m.trim().to_string())
                .filter(|m| m.len() == 17 && m.contains(':'))
                .map(|m| format!("iptables -t nat -I XRAY_IOT 1 -m mac --mac-source {m} -j RETURN 2>/dev/null || true"))
                .collect::<Vec<_>>()
                .join("\n");

            let ssh_port = if cfg.port == 0 { 22 } else { cfg.port };
            let start = format!(
                r#"#!/bin/sh
{base_dir}/stop.sh

if [ ! -x /tmp/xray ] && [ ! -f {base_dir}/xray.gz ]; then
    echo "ERROR: xray missing — нажмите сначала 'Установить Xray (1 клик)'"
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

# Start Xray with low-RAM Go GC limits + auto-restart watchdog
(
    while true; do
        GOMEMLIMIT=36MiB GOGC=30 /tmp/xray run -c {base_dir}/config.json >/tmp/xray.log 2>&1
        sleep 2
    done
) </dev/null >/dev/null 2>&1 &
echo $! > /tmp/xray_wd.pid
sleep 2

{ebt_rules}

iptables -t nat -N XRAY_IOT
for net in {bypass_str}; do
    iptables -t nat -A XRAY_IOT -d "$net" -j RETURN
done
{mac_bypass_rules}
iptables -t nat -A XRAY_IOT -p tcp -j REDIRECT --to-ports 12345

iptables -t nat -I PREROUTING 1 -m mark --mark 0x4800/0x4800 -p udp --dport 53 -j REDIRECT --to-ports 1053
iptables -t nat -I PREROUTING 2 -m mark --mark 0x4800/0x4800 -p tcp -j XRAY_IOT

iptables -I INPUT 1 -m mark --mark 0x4800/0x4800 -p tcp --dport 12345 -j ACCEPT
iptables -I INPUT 2 -m mark --mark 0x4800/0x4800 -p udp --dport 1053 -j ACCEPT
iptables -I INPUT 3 -m mark --mark 0x4800/0x4800 -p tcp --dport {ssh_port} -j ACCEPT
iptables -I FORWARD 1 -m mark --mark 0x4800/0x4800 -p udp --dport 443 -j DROP
"#
            );
            (stop, start)
        }
        RouterPlatform::OpenWrt | RouterPlatform::Keenetic | RouterPlatform::Padavan | RouterPlatform::XiaomiMiWifi | RouterPlatform::GenericLinux => {
            let stop = format!(
                r#"#!/bin/sh
if [ -f /tmp/xray_wd.pid ]; then kill $(cat /tmp/xray_wd.pid) 2>/dev/null || true; rm -f /tmp/xray_wd.pid; fi
killall xray 2>/dev/null || true

if command -v iptables >/dev/null 2>&1; then
    while iptables -t nat -D PREROUTING -i {primary_iface} -p udp --dport 53 -j REDIRECT --to-ports 1053 2>/dev/null; do :; done
    while iptables -t nat -D PREROUTING -i {primary_iface} -p tcp -j XRAY_IOT 2>/dev/null; do :; done
    iptables -t nat -F XRAY_IOT 2>/dev/null || true
    iptables -t nat -X XRAY_IOT 2>/dev/null || true
    while iptables -D INPUT -i {primary_iface} -p tcp --dport 12345 -j ACCEPT 2>/dev/null; do :; done
    while iptables -D INPUT -i {primary_iface} -p udp --dport 1053 -j ACCEPT 2>/dev/null; do :; done
    while iptables -D FORWARD -i {primary_iface} -p udp --dport 443 -j DROP 2>/dev/null; do :; done
fi
if command -v nft >/dev/null 2>&1; then
    nft delete table ip xray_panel 2>/dev/null || true
fi
"#
            );

            let start = format!(
                r#"#!/bin/sh
{base_dir}/stop.sh

if [ ! -x /tmp/xray ] && [ ! -f {base_dir}/xray.gz ]; then
    echo "ERROR: xray missing — нажмите сначала 'Установить Xray (1 клик)'"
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

(
    while true; do
        GOMEMLIMIT=36MiB GOGC=30 /tmp/xray run -c {base_dir}/config.json >/tmp/xray.log 2>&1
        sleep 2
    done
) </dev/null >/dev/null 2>&1 &
echo $! > /tmp/xray_wd.pid
sleep 2

if command -v iptables >/dev/null 2>&1 && iptables -t nat -L PREROUTING >/dev/null 2>&1; then
    iptables -t nat -N XRAY_IOT
    for net in {bypass_str}; do
        iptables -t nat -A XRAY_IOT -d "$net" -j RETURN
    done
    iptables -t nat -A XRAY_IOT -p tcp -j REDIRECT --to-ports 12345
    iptables -t nat -I PREROUTING 1 -i {primary_iface} -p udp --dport 53 -j REDIRECT --to-ports 1053
    iptables -t nat -I PREROUTING 2 -i {primary_iface} -p tcp -j XRAY_IOT
    iptables -I INPUT 1 -i {primary_iface} -p tcp --dport 12345 -j ACCEPT
    iptables -I INPUT 2 -i {primary_iface} -p udp --dport 1053 -j ACCEPT
    iptables -I FORWARD 1 -i {primary_iface} -p udp --dport 443 -j DROP
elif command -v nft >/dev/null 2>&1; then
    nft add table ip xray_panel
    nft add chain ip xray_panel prerouting '{{ type nat hook prerouting priority dstnat - 10; policy accept; }}'
    for net in {bypass_str}; do
        nft add rule ip xray_panel prerouting ip daddr "$net" return
    done
    nft add rule ip xray_panel prerouting iifname "{primary_iface}" udp dport 53 redirect to :1053
    nft add rule ip xray_panel prerouting iifname "{primary_iface}" tcp dport 1-65535 redirect to :12345
    nft add chain ip xray_panel forward '{{ type filter hook forward priority 0; policy accept; }}'
    nft add rule ip xray_panel forward iifname "{primary_iface}" udp dport 443 drop
else
    echo "ERROR: не найден ни iptables, ни nft (nftables)"
    exit 1
fi
"#
            );
            (stop, start)
        }
    };

    run_ssh(cfg, &format!("mkdir -p '{base_dir}'")).await?;
    upload_bytes(cfg, &format!("{base_dir}/stop.sh"), stop_script.as_bytes()).await?;
    upload_bytes(cfg, &format!("{base_dir}/start.sh"), start_script.as_bytes()).await?;
    run_ssh(cfg, &format!("chmod +x '{base_dir}/start.sh' '{base_dir}/stop.sh'")).await?;
    Ok(())
}

async fn detect_platform_and_dir(cfg: &RouterConfig) -> Result<(RouterPlatform, String, RouterStatus)> {
    let status = probe_router(cfg).await?;
    let plat = RouterPlatform::from_tag(&status.platform);
    let base_dir = status.base_dir.clone();
    Ok((plat, base_dir, status))
}

pub async fn deploy_config_and_start(
    cfg: &RouterConfig,
    primary: &ServerNode,
    backups: &[ServerNode],
    bypass_ru: bool,
    custom_domains: &[String],
    bypass_macs: &[String],
) -> Result<String> {
    let (plat, base_dir, status) = detect_platform_and_dir(cfg).await?;
    let ifaces = matching_asus_ifaces(&status, &cfg.wifi_interface);
    let config_json = build_xray_config(primary, backups, bypass_ru, custom_domains);
    let config_str = serde_json::to_string_pretty(&config_json)?;

    let mut nodes: Vec<&ServerNode> = vec![primary];
    for b in backups {
        nodes.push(b);
    }
    let bypass_ips = resolve_server_ips(&nodes).await;

    write_router_scripts(cfg, plat, &base_dir, &ifaces, &bypass_ips, bypass_macs).await?;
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
        "[{}] Применено ({})! Основной: {}{}\n{}",
        plat.as_str(),
        ifaces.join(", "),
        primary.name,
        backup_summary,
        out.trim()
    ))
}

pub async fn start_vpn(cfg: &RouterConfig) -> Result<String> {
    let (plat, base_dir, _) = detect_platform_and_dir(cfg).await?;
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
    let (plat, base_dir, _) = detect_platform_and_dir(cfg).await?;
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

pub async fn deploy_custom_json(
    cfg: &RouterConfig,
    raw_json: &str,
    adapt_inbounds: bool,
    bypass_ru: bool,
    custom_domains: &[String],
    bypass_macs: &[String],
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

        // Extract only real proxy outbounds (drop client loopback/blackhole/dns/freedom boilerplate)
        let mut proxy_outbounds: Vec<serde_json::Value> = parsed
            .get("outbounds")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|ob| {
                let proto = ob
                    .get("protocol")
                    .and_then(|p| p.as_str())
                    .unwrap_or("")
                    .to_lowercase();
                !matches!(proto.as_str(), "freedom" | "blackhole" | "dns" | "loopback" | "")
            })
            .collect();

        if proxy_outbounds.is_empty() {
            return Err(anyhow!(
                "В JSON не найдено ни одного прокси-outbound (vless/vmess/trojan/shadowsocks)"
            ));
        }

        // Assign clean sequential tags proxy-1, proxy-2, ...
        for (idx, ob) in proxy_outbounds.iter_mut().enumerate() {
            if let Some(m) = ob.as_object_mut() {
                m.insert("tag".into(), serde_json::json!(format!("proxy-{}", idx + 1)));
            }
        }

        let mut clean_root = serde_json::Map::new();
        clean_root.insert(
            "log".into(),
            serde_json::json!({
                "access": "none",
                "loglevel": "warning"
            }),
        );
        clean_root.insert(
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
                },
                {
                    "tag": "socks-local",
                    "listen": "127.0.0.1",
                    "port": 10808,
                    "protocol": "socks",
                    "settings": {
                        "udp": false
                    }
                }
            ]),
        );

        let ob_count = proxy_outbounds.len();
        proxy_outbounds.push(serde_json::json!({
            "tag": "direct",
            "protocol": "freedom"
        }));
        clean_root.insert("outbounds".into(), serde_json::Value::Array(proxy_outbounds));

        let direct_domains = build_direct_domains(bypass_ru, custom_domains);
        let mut rules: Vec<serde_json::Value> = Vec::new();
        if !direct_domains.is_empty() {
            rules.push(serde_json::json!({
                "type": "field",
                "inboundTag": ["tproxy-tcp"],
                "domain": direct_domains,
                "outboundTag": "direct"
            }));
        }

        if ob_count > 1 {
            let costs: Vec<serde_json::Value> = (0..ob_count)
                .map(|i| {
                    serde_json::json!({
                        "regexp": false,
                        "match": format!("proxy-{}", i + 1),
                        "value": if i == 0 { 0.1 } else { i as f64 }
                    })
                })
                .collect();

            rules.push(serde_json::json!({
                "type": "field",
                "inboundTag": ["tproxy-tcp", "dns-udp", "socks-local"],
                "balancerTag": "vpn-balancer"
            }));

            clean_root.insert(
                "observatory".into(),
                serde_json::json!({
                    "subjectSelector": ["proxy-"],
                    "probeUrl": "https://www.gstatic.com/generate_204",
                    "probeInterval": "60s",
                    "enableConcurrency": false
                }),
            );
            clean_root.insert(
                "routing".into(),
                serde_json::json!({
                    "domainStrategy": "AsIs",
                    "balancers": [
                        {
                            "tag": "vpn-balancer",
                            "selector": ["proxy-"],
                            "fallbackTag": "proxy-1",
                            "strategy": {
                                "type": "leastLoad",
                                "settings": {
                                    "expected": 1,
                                    "maxRTT": "2000ms",
                                    "tolerance": 0.1,
                                    "baselines": ["150ms", "500ms", "1200ms"],
                                    "costs": costs
                                }
                            }
                        }
                    ],
                    "rules": rules
                }),
            );
        } else {
            rules.push(serde_json::json!({
                "type": "field",
                "inboundTag": ["tproxy-tcp", "dns-udp", "socks-local"],
                "outboundTag": "proxy-1"
            }));
            clean_root.insert(
                "routing".into(),
                serde_json::json!({
                    "domainStrategy": "AsIs",
                    "rules": rules
                }),
            );
        }

        parsed = serde_json::Value::Object(clean_root);
    }

    let bypass_ips = resolve_host_pairs(&host_pairs).await;

    let (plat, base_dir, status) = detect_platform_and_dir(cfg).await?;
    let ifaces = matching_asus_ifaces(&status, &cfg.wifi_interface);
    let config_str = serde_json::to_string_pretty(&parsed)?;

    write_router_scripts(cfg, plat, &base_dir, &ifaces, &bypass_ips, bypass_macs).await?;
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
        "[{}] JSON-конфиг применён ({})! Исключено IP из NAT: {}{}\n{}",
        plat.as_str(),
        ifaces.join(", "),
        bypass_ips.len(),
        if adapt_inbounds { " (лёгкий роутерный режим)" } else { " (raw JSON)" },
        out.trim()
    ))
}

pub async fn diagnose_router(cfg: &RouterConfig) -> Result<DiagReport> {
    let status = probe_router(cfg).await?;
    let cmd = r#"
RAM_TOTAL=$(free 2>/dev/null | awk '/Mem:/ {print int($2/1024)}')
RAM_FREE=$(free 2>/dev/null | awk '/-\/\+ buffers\/cache:/ {print int($4/1024)}')
[ -z "$RAM_FREE" ] && RAM_FREE=$(free 2>/dev/null | awk '/Mem:/ {print int($4/1024)}')
TMP_FREE=$(df -m /tmp 2>/dev/null | awk 'NR==2{print int($4)}')
JFFS_FREE=$(df -m /jffs 2>/dev/null | awk 'NR==2{print int($4)}')
WD_RUN=$([ -f /tmp/xray_wd.pid ] && kill -0 $(cat /tmp/xray_wd.pid) 2>/dev/null && echo 1 || echo 0)
EBT_CNT=$(ebtables -t broute -L 2>/dev/null | grep -c '0x4800' || echo 0)
NAT_CNT=$(iptables -t nat -L PREROUTING -n 2>/dev/null | grep -c '0x4800' || echo 0)
EBT_PKTS=$(ebtables -t broute -L --Lc 2>/dev/null | grep '0x4800' | awk -F'pcnt = ' '{sum += $2} END {print int(sum)}')
OOM_CNT=$(dmesg 2>/dev/null | grep -ciE 'out of memory|killed process.*xray' || echo 0)

echo "RAM_TOTAL=${RAM_TOTAL:-0}"
echo "RAM_FREE=${RAM_FREE:-0}"
echo "TMP_FREE=${TMP_FREE:-0}"
echo "JFFS_FREE=${JFFS_FREE:-999}"
echo "WD_RUN=${WD_RUN:-0}"
echo "EBT_CNT=${EBT_CNT:-0}"
echo "NAT_CNT=${NAT_CNT:-0}"
echo "EBT_PKTS=${EBT_PKTS:-0}"
echo "OOM_CNT=${OOM_CNT:-0}"
echo "===XRAY_LOG==="
tail -n 30 /tmp/xray.log 2>/dev/null || echo "(лог пуст)"
echo "===ZAPRET_LOG==="
tail -n 20 /tmp/zapret.log 2>/dev/null || echo "(лог пуст)"
echo "===OOM_LOG==="
dmesg 2>/dev/null | grep -iE 'out of memory|killed process|oom' | tail -n 15 || echo "(OOM-событий нет)"
"#;

    let out = run_ssh(cfg, cmd).await?;
    let mut ram_total_mb = 0u64;
    let mut ram_free_mb = 0u64;
    let mut tmp_free_mb = 0u64;
    let mut jffs_free_mb = 999u64;
    let mut watchdog_running = false;
    let mut ebt_rules = 0u64;
    let mut nat_rules = 0u64;
    let mut ebt_packets = 0u64;
    let mut oom_count = 0u64;
    let mut xray_log = String::new();
    let mut zapret_log = String::new();
    let mut kernel_oom_log = String::new();

    let mut sec = "";
    for line in out.lines() {
        let t = line.trim();
        if t == "===XRAY_LOG===" { sec = "xray"; continue; }
        if t == "===ZAPRET_LOG===" { sec = "zapret"; continue; }
        if t == "===OOM_LOG===" { sec = "oom"; continue; }

        match sec {
            "xray" => { xray_log.push_str(line); xray_log.push('\n'); }
            "zapret" => { zapret_log.push_str(line); zapret_log.push('\n'); }
            "oom" => { kernel_oom_log.push_str(line); kernel_oom_log.push('\n'); }
            _ => {
                if let Some(v) = t.strip_prefix("RAM_TOTAL=") { ram_total_mb = v.parse().unwrap_or(0); }
                else if let Some(v) = t.strip_prefix("RAM_FREE=") { ram_free_mb = v.parse().unwrap_or(0); }
                else if let Some(v) = t.strip_prefix("TMP_FREE=") { tmp_free_mb = v.parse().unwrap_or(0); }
                else if let Some(v) = t.strip_prefix("JFFS_FREE=") { jffs_free_mb = v.parse().unwrap_or(999); }
                else if let Some(v) = t.strip_prefix("WD_RUN=") { watchdog_running = v == "1"; }
                else if let Some(v) = t.strip_prefix("EBT_CNT=") { ebt_rules = v.parse().unwrap_or(0); }
                else if let Some(v) = t.strip_prefix("NAT_CNT=") { nat_rules = v.parse().unwrap_or(0); }
                else if let Some(v) = t.strip_prefix("EBT_PKTS=") { ebt_packets = v.parse().unwrap_or(0); }
                else if let Some(v) = t.strip_prefix("OOM_CNT=") { oom_count = v.parse().unwrap_or(0); }
            }
        }
    }

    let mut issues = Vec::new();

    if !status.xray_running && nat_rules > 0 {
        issues.push(DiagIssue {
            severity: "err".into(),
            title: "Xray остановлен, но правила перенаправления активны (нет интернета на Wi-Fi)".into(),
            description: "Трафик целевой Wi-Fi сети заворачивается на порт 12345/1053, который сейчас закрыт, поэтому сайты не открываются.".into(),
            fix_action: Some("reset_rules".into()),
            fix_label: Some("🚑 Аварийно вернуть интернет".into()),
        });
    }

    if oom_count > 0 || (ram_total_mb > 0 && ram_free_mb < 32) {
        issues.push(DiagIssue {
            severity: if oom_count > 0 { "err".into() } else { "warn".into() },
            title: format!("Нехватка оперативной памяти (свободно {ram_free_mb} МБ, OOM-киллов: {oom_count})"),
            description: "На роутерах с 256 МБ ОЗУ ядро Linux может убивать Xray при нагрузке (например, при открытии банковских приложений).".into(),
            fix_action: Some("clean_ram_restart".into()),
            fix_label: Some("🧹 Освободить ОЗУ и перезапустить Xray".into()),
        });
    }

    if nat_rules > 2 || ebt_rules > 2 {
        issues.push(DiagIssue {
            severity: "warn".into(),
            title: format!("Дублирующиеся правила файрвола (ebtables: {ebt_rules}, NAT: {nat_rules})"),
            description: "Скорее всего, кнопка «Применить» была нажата дважды подряд. Дубли можно безопасно вычистить в 1 клик.".into(),
            fix_action: Some("dedup_restart".into()),
            fix_label: Some("🧽 Очистить дубли и перезапустить".into()),
        });
    }

    if status.platform == "ASUSWRT" && jffs_free_mb < 2 {
        issues.push(DiagIssue {
            severity: "err".into(),
            title: format!("Флеш-память /jffs переполнена (свободно {jffs_free_mb} МБ)"),
            description: "При забитом /jffs роутер может не сохранять настройки. Удалите лишний /jffs/xray/xray.gz и используйте режим RAM или USB-флешку.".into(),
            fix_action: Some("clean_jffs".into()),
            fix_label: Some("🗑️ Очистить /jffs/xray".into()),
        });
    }

    if status.xray_running && ebt_rules > 0 && ebt_packets == 0 {
        issues.push(DiagIssue {
            severity: "warn".into(),
            title: "Xray работает, но трафика на выбранном Wi-Fi интерфейсе пока 0 пакетов".into(),
            description: "Убедитесь, что телефон/ПК подключён именно к выбранной Wi-Fi сети (проверьте диапазон 2.4 / 5 ГГц).".into(),
            fix_action: None,
            fix_label: None,
        });
    }

    if !status.xray_installed {
        issues.push(DiagIssue {
            severity: "warn".into(),
            title: "Xray ещё не установлен на роутер".into(),
            description: "Перейдите на вкладку «Роутер» и нажмите «Установить Xray (1 клик)».".into(),
            fix_action: None,
            fix_label: None,
        });
    }

    if issues.is_empty() {
        issues.push(DiagIssue {
            severity: "ok".into(),
            title: "Всё работает стабильно — проблем не обнаружено".into(),
            description: format!(
                "Xray активен, свободно {ram_free_mb} МБ ОЗУ, обработано {ebt_packets} пакетов, OOM-сбоев нет."
            ),
            fix_action: None,
            fix_label: None,
        });
    }

    Ok(DiagReport {
        platform: status.platform,
        arch: status.arch,
        ram_free_mb,
        ram_total_mb,
        tmp_free_mb,
        jffs_free_mb,
        xray_running: status.xray_running,
        watchdog_running,
        zapret_running: status.zapret_running,
        oom_count,
        ebt_rules,
        nat_rules,
        ebt_packets,
        issues,
        xray_log: xray_log.trim().to_string(),
        zapret_log: zapret_log.trim().to_string(),
        kernel_oom_log: kernel_oom_log.trim().to_string(),
    })
}

pub async fn run_auto_fix(cfg: &RouterConfig, action: &str) -> Result<String> {
    let (_plat, base_dir, _) = detect_platform_and_dir(cfg).await?;
    match action {
        "reset_rules" => {
            let cmd = format!(
                r#"
if [ -f /tmp/xray_wd.pid ]; then kill $(cat /tmp/xray_wd.pid) 2>/dev/null || true; rm -f /tmp/xray_wd.pid; fi
killall xray 2>/dev/null || true
for IF in wl0 wl0.1 wl0.2 wl0.3 wl0.4 wl1 wl1.1 wl1.2 wl1.3 wl1.4 wl2 wl2.1 wl2.2; do
    while ebtables -t broute -D BROUTING -i "$IF" -p IPv4 -j mark --mark-or 0x4800 --mark-target ACCEPT 2>/dev/null; do :; done
done
while iptables -t nat -D PREROUTING -m mark --mark 0x4800/0x4800 -p udp --dport 53 -j REDIRECT --to-ports 1053 2>/dev/null; do :; done
while iptables -t nat -D PREROUTING -m mark --mark 0x4800/0x4800 -p tcp -j XRAY_IOT 2>/dev/null; do :; done
iptables -t nat -F XRAY_IOT 2>/dev/null || true
iptables -t nat -X XRAY_IOT 2>/dev/null || true
while iptables -D INPUT -m mark --mark 0x4800/0x4800 -p tcp --dport 12345 -j ACCEPT 2>/dev/null; do :; done
while iptables -D INPUT -m mark --mark 0x4800/0x4800 -p udp --dport 1053 -j ACCEPT 2>/dev/null; do :; done
while iptables -D FORWARD -m mark --mark 0x4800/0x4800 -p udp --dport 443 -j DROP 2>/dev/null; do :; done
echo "RULES_CLEARED"
"#
            );
            run_ssh(cfg, &cmd).await?;
            Ok("Все правила перенаправления сброшены — обычный интернет на Wi-Fi восстановлен!".into())
        }
        "clean_ram_restart" => {
            let cmd = format!(
                "rm -f /tmp/xray-panel/xray.gz /tmp/xray.log; sync; echo 3 > /proc/sys/vm/drop_caches 2>/dev/null || true; '{base_dir}/start.sh' && sleep 1 && free | head -n 3"
            );
            let out = run_ssh(cfg, &cmd).await?;
            Ok(format!("Кэш ОЗУ очищен, Xray перезапущен!\n{}", out.trim()))
        }
        "dedup_restart" | "restart_xray" => {
            let cmd = format!(
                "'{base_dir}/stop.sh' 2>/dev/null || true; '{base_dir}/start.sh' && sleep 1 && (ps w 2>/dev/null | grep '[x]ray run' || echo 'XRAY_NOT_RUNNING')"
            );
            let out = run_ssh(cfg, &cmd).await?;
            if out.contains("XRAY_NOT_RUNNING") {
                return Err(anyhow!("Xray не запустился после перезапуска:\n{out}"));
            }
            Ok(format!("Дубли правил очищены, Xray перезапущен!\n{}", out.trim()))
        }
        "clean_jffs" => {
            let out = run_ssh(cfg, "rm -rf /jffs/xray/xray.gz && df -h /jffs | tail -n 1").await?;
            Ok(format!("Архив /jffs/xray/xray.gz удалён!\n{}", out.trim()))
        }
        other => Err(anyhow!("Неизвестное действие фикса: {other}")),
    }
}

pub async fn list_router_clients(cfg: &RouterConfig) -> Result<Vec<ClientDevice>> {
    let cmd = r#"
for f in /var/lib/misc/dnsmasq.leases /tmp/dhcp.leases /tmp/var/lib/misc/dnsmasq.leases; do
    if [ -f "$f" ]; then
        awk '{print $2 "|" $3 "|" $4}' "$f"
        break
    fi
done
"#;
    let out = run_ssh(cfg, cmd).await?;
    let mut clients = Vec::new();
    for line in out.lines() {
        let parts: Vec<&str> = line.trim().split('|').collect();
        if parts.len() >= 3 {
            let mac = parts[0].trim().to_uppercase();
            let ip = parts[1].trim().to_string();
            let hostname = parts[2].trim().to_string();
            if mac.len() == 17 && !ip.is_empty() {
                clients.push(ClientDevice {
                    ip,
                    mac,
                    hostname: if hostname == "*" || hostname.is_empty() {
                        "Устройство".to_string()
                    } else {
                        hostname
                    },
                });
            }
        }
    }
    Ok(clients)
}

pub async fn configure_autostart(cfg: &RouterConfig, enable: bool) -> Result<String> {
    let (plat, base_dir, _) = detect_platform_and_dir(cfg).await?;
    match plat {
        RouterPlatform::OpenWrt => {
            if enable {
                let init = format!(
                    "#!/bin/sh /etc/rc.common\nSTART=99\nstart() {{\n  '{base_dir}/start.sh' &\n}}\nstop() {{\n  '{base_dir}/stop.sh'\n}}\n"
                );
                upload_bytes(cfg, "/etc/init.d/xray-panel", init.as_bytes()).await?;
                run_ssh(cfg, "chmod +x /etc/init.d/xray-panel && /etc/init.d/xray-panel enable").await?;
                Ok("[OpenWrt] Автозапуск включён (/etc/init.d/xray-panel)!".into())
            } else {
                run_ssh(cfg, "/etc/init.d/xray-panel disable 2>/dev/null || true; rm -f /etc/init.d/xray-panel").await?;
                Ok("[OpenWrt] Автозапуск отключён.".into())
            }
        }
        RouterPlatform::Keenetic => {
            if enable {
                let init = format!(
                    "#!/bin/sh\ncase \"$1\" in\n  start) '{base_dir}/start.sh' ;;\n  stop) '{base_dir}/stop.sh' ;;\nesac\n"
                );
                upload_bytes(cfg, "/opt/etc/init.d/S99xray-panel", init.as_bytes()).await?;
                run_ssh(cfg, "chmod +x /opt/etc/init.d/S99xray-panel").await?;
                Ok("[Keenetic] Автозапуск включён (/opt/etc/init.d/S99xray-panel)!".into())
            } else {
                run_ssh(cfg, "rm -f /opt/etc/init.d/S99xray-panel").await?;
                Ok("[Keenetic] Автозапуск отключён.".into())
            }
        }
        RouterPlatform::Padavan => {
            if enable {
                let cmd = format!(
                    "grep -q '{base_dir}/start.sh' /etc/storage/post_wan_script.sh 2>/dev/null || printf '\\n{base_dir}/start.sh &\\n' >> /etc/storage/post_wan_script.sh; mtd_storage.sh save 2>/dev/null || true"
                );
                run_ssh(cfg, &cmd).await?;
                Ok("[Padavan] Автозапуск добавлен в /etc/storage/post_wan_script.sh и сохранён в NVRAM!".into())
            } else {
                run_ssh(cfg, "sed -i '/xray-panel\\/start.sh/d' /etc/storage/post_wan_script.sh 2>/dev/null || true; mtd_storage.sh save 2>/dev/null || true").await?;
                Ok("[Padavan] Автозапуск отключён.".into())
            }
        }
        RouterPlatform::XiaomiMiWifi => {
            if enable {
                let cmd = format!(
                    "nvram set boot_wait=on && uci set firewall.xray_panel=include && uci set firewall.xray_panel.type=script && uci set firewall.xray_panel.path='{base_dir}/start.sh' && uci set firewall.xray_panel.enabled=1 && uci commit firewall"
                );
                run_ssh(cfg, &cmd).await?;
                Ok("[Xiaomi MiWiFi] Автозапуск включён через UCI firewall include!".into())
            } else {
                run_ssh(cfg, "uci delete firewall.xray_panel 2>/dev/null || true; uci commit firewall 2>/dev/null || true").await?;
                Ok("[Xiaomi MiWiFi] Автозапуск отключён.".into())
            }
        }
        RouterPlatform::GenericLinux => {
            if enable {
                let cmd = format!(
                    "grep -q '{base_dir}/start.sh' /etc/rc.local 2>/dev/null || sed -i 's|^exit 0|{base_dir}/start.sh \\&\\nexit 0|' /etc/rc.local 2>/dev/null || true"
                );
                run_ssh(cfg, &cmd).await?;
                Ok("[Linux] Автозапуск добавлен в /etc/rc.local!".into())
            } else {
                run_ssh(cfg, "sed -i '/xray-panel\\/start.sh/d' /etc/rc.local 2>/dev/null || true").await?;
                Ok("[Linux] Автозапуск отключён.".into())
            }
        }
        RouterPlatform::Asuswrt => {
            if enable {
                let cmd = format!(
                    "nvram set script_usbmount='{base_dir}/start.sh' && nvram commit && mkdir -p /jffs/scripts && printf '#!/bin/sh\\nsleep 15\\n{base_dir}/start.sh &\\n' > /jffs/scripts/services-start && chmod +x /jffs/scripts/services-start"
                );
                run_ssh(cfg, &cmd).await?;
                Ok(format!(
                    "[ASUSWRT] Автозапуск настроен (script_usbmount={base_dir}/start.sh + /jffs/scripts/services-start).\nНа стоковой прошивке ASUS для срабатывания после ребута должна быть вставлена любая USB-флешка; на Merlin работает и без флешки."
                ))
            } else {
                run_ssh(cfg, "nvram set script_usbmount='' && nvram commit && rm -f /jffs/scripts/services-start").await?;
                Ok("[ASUSWRT] Автозапуск отключён.".into())
            }
        }
    }
}

pub async fn get_router_speed_sample(cfg: &RouterConfig) -> Result<serde_json::Value> {
    let cmd = r#"
WAN_IF=$(ip route show default 2>/dev/null | awk '/default/ {print $5; exit}')
if [ -n "$WAN_IF" ]; then
    awk -v dev="${WAN_IF}:" '$1==dev {print "WAN_RX="$2"\nWAN_TX="$10}' /proc/net/dev 2>/dev/null
fi
VPN_B=$(ebtables -t broute -L --Lc 2>/dev/null | grep '0x4800' | awk -F'bcnt = ' '{sum += $2} END {print int(sum)}')
echo "VPN_BYTES=${VPN_B:-0}"
"#;
    let out = run_ssh(cfg, cmd).await?;
    let mut wan_rx = 0u64;
    let mut wan_tx = 0u64;
    let mut vpn_bytes = 0u64;
    for line in out.lines() {
        let t = line.trim();
        if let Some(v) = t.strip_prefix("WAN_RX=") { wan_rx = v.parse().unwrap_or(0); }
        else if let Some(v) = t.strip_prefix("WAN_TX=") { wan_tx = v.parse().unwrap_or(0); }
        else if let Some(v) = t.strip_prefix("VPN_BYTES=") { vpn_bytes = v.parse().unwrap_or(0); }
    }
    let ts_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    Ok(serde_json::json!({
        "wan_rx": wan_rx,
        "wan_tx": wan_tx,
        "vpn_bytes": vpn_bytes,
        "ts_ms": ts_ms
    }))
}

pub async fn check_router_ip(cfg: &RouterConfig) -> Result<serde_json::Value> {
    let cmd = r#"
VPN_JSON=$(curl -s --max-time 8 --socks5 127.0.0.1:10808 http://ip-api.com/json 2>/dev/null || true)
WAN_JSON=$(curl -s --max-time 6 http://ip-api.com/json 2>/dev/null || true)
echo "===VPN==="
echo "$VPN_JSON"
echo "===WAN==="
echo "$WAN_JSON"
"#;
    let out = run_ssh(cfg, cmd).await?;
    let mut vpn_str = String::new();
    let mut wan_str = String::new();
    let mut sec = "";
    for line in out.lines() {
        let t = line.trim();
        if t == "===VPN===" { sec = "vpn"; continue; }
        if t == "===WAN===" { sec = "wan"; continue; }
        if sec == "vpn" { vpn_str.push_str(line); }
        else if sec == "wan" { wan_str.push_str(line); }
    }
    let vpn_val: serde_json::Value = serde_json::from_str(vpn_str.trim()).unwrap_or(serde_json::json!(null));
    let wan_val: serde_json::Value = serde_json::from_str(wan_str.trim()).unwrap_or(serde_json::json!(null));
    Ok(serde_json::json!({
        "vpn": vpn_val,
        "wan": wan_val
    }))
}

pub async fn detect_router_wizard(cfg: &RouterConfig) -> Result<serde_json::Value> {
    let host = if cfg.host.trim().is_empty() {
        "192.168.1.1".to_string()
    } else {
        cfg.host.trim().to_string()
    };
    let port = if cfg.port == 0 { 22 } else { cfg.port };
    let ssh_open = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        tokio::net::TcpStream::connect((host.as_str(), port)),
    )
    .await
    .map(|r| r.is_ok())
    .unwrap_or(false);

    let admin_url = format!("http://{host}/");
    let mut fp = String::new();
    if let Ok(client) = reqwest::Client::builder()
        .user_agent("Mozilla/5.0 RouterXrayPanel")
        .timeout(std::time::Duration::from_secs(4))
        .build()
    {
        if let Ok(resp) = client.get(&admin_url).send().await {
            let srv = resp
                .headers()
                .get("server")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            let auth = resp
                .headers()
                .get("www-authenticate")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            let final_url = resp.url().to_string();
            let body = resp.text().await.unwrap_or_default();
            let snippet: String = body.chars().take(6000).collect();
            fp = format!("{srv}\n{final_url}\n{auth}\n{snippet}").to_lowercase();
        }
    }

    let (brand, support_level, summary, steps, fw_url): (&str, &str, String, Vec<&str>, Option<&str>) =
        if fp.contains("asus") || fp.contains("main_login.asp") || fp.contains("asuswrt") {
            (
                "ASUS (ASUSWRT / Merlin)",
                "supported",
                if ssh_open {
                    "Роутер полностью поддерживается и SSH уже открыт! Нажмите «Проверить роутер».".into()
                } else {
                    "Роутер ASUS полностью поддерживается, нужно только включить SSH в админке.".into()
                },
                vec![
                    "Откройте админку роутера и войдите под логином администратора.",
                    "Администрирование -> Система -> Служба -> Включить SSH = «Только LAN» (порт 22).",
                    "Нажмите «Применить» и вернитесь в панель.",
                ],
                None,
            )
        } else if fp.contains("openwrt") || fp.contains("immortalwrt") || fp.contains("gl.inet") || fp.contains("gl-inet")
            || (fp.contains("luci") && !fp.contains("xiaoqiang") && !fp.contains("miwifi"))
        {
            (
                if fp.contains("gl.inet") || fp.contains("gl-inet") { "GL.iNet (OpenWrt)" } else { "OpenWrt / ImmortalWrt" },
                "supported",
                "Полностью поддерживается (iptables и nftables/fw4). Обычно логин — root.".into(),
                vec![
                    "Укажите логин root и пароль от веб-интерфейса LuCI.",
                    "Если SSH закрыт: System -> Administration -> SSH Access (Interface: lan, Port: 22).",
                ],
                None,
            )
        } else if fp.contains("padavan") || fp.contains("rt-n56u") {
            (
                "Padavan",
                "supported",
                "Прошивка Padavan полностью поддерживается (/etc/storage/xray-panel).".into(),
                vec![
                    "Откройте админку -> Администрирование -> Сервисы -> Включить SSH-сервер = Да.",
                    "Введите логин (обычно admin) и пароль роутера.",
                ],
                None,
            )
        } else if fp.contains("keenetic") || fp.contains("ndm") {
            (
                "Keenetic",
                if ssh_open { "supported" } else { "firmware_needed" },
                "Keenetic поддерживается при установленном пакете OPKG (Entware).".into(),
                vec![
                    "В админке Keenetic установите компонент «Поддержка открытых пакетов (OPKG)».",
                    "Настройте Entware (порт SSH обычно 222) и подключитесь под логином root.",
                ],
                None,
            )
        } else if fp.contains("xiaoqiang") || fp.contains("miwifi") || fp.contains("mi router") {
            (
                "Xiaomi MiWiFi",
                if ssh_open { "supported" } else { "firmware_needed" },
                if ssh_open {
                    "SSH открыт! Xiaomi MiWiFi поддерживается напрямую (/data/xray-panel).".into()
                } else {
                    "На стоковом Xiaomi MiWiFi SSH закрыт. Откройте SSH (xmir-patcher) или прошейте OpenWrt.".into()
                },
                vec![
                    "Проверьте модель и точную ревизию в OpenWrt Firmware Selector (AX3000T, AX3600, AX6000, 4A Gigabit).",
                    "Либо откройте SSH на стоковой прошивке по кабелю — после этого панель сразу заработает.",
                ],
                Some("https://firmware-selector.openwrt.org/"),
            )
        } else if fp.contains("huawei") || fp.contains("hilink") || fp.contains("echolife") || fp.contains("honor") {
            (
                "Huawei / Honor (HiLink / HarmonyOS)",
                "unsupported",
                "Заводская прошивка Huawei закрыта: нет SSH и нет OpenWrt для современных моделей.".into(),
                vec![
                    "На Huawei AX2/AX3/AX3 Pro/WS5200/WS7100/BE3 нельзя загрузить Xray или OpenWrt.",
                    "Используйте Huawei как ONT/мост, а за ним поставьте роутер ASUS, Keenetic, OpenWrt, GL.iNet или Cudy.",
                ],
                None,
            )
        } else if fp.contains("tp-link") || fp.contains("tplink") || fp.contains("archer") || fp.contains("cudy") || fp.contains("netgear") || fp.contains("d-link") {
            (
                "TP-Link / Cudy / Netgear / D-Link (сток)",
                "firmware_needed",
                "На стоковой прошивке нет SSH. Для работы панели нужна прошивка OpenWrt (если модель поддерживается).".into(),
                vec![
                    "Посмотрите точную модель и аппаратную ревизию (v1/v2/v4) на наклейке снизу роутера.",
                    "Найдите её в OpenWrt Firmware Selector и скачайте Factory (.bin) строго под вашу ревизию.",
                    "Прошивайте по кабелю через веб-админку роутера.",
                ],
                Some("https://firmware-selector.openwrt.org/"),
            )
        } else if fp.contains("mikrotik") || fp.contains("routeros") || fp.contains("webfig") {
            (
                "MikroTik (RouterOS)",
                "unsupported",
                "У MikroTik собственная ОС RouterOS без стандартного Linux shell/iptables.".into(),
                vec![
                    "На MikroTik ARM/ARM64/x86 с RouterOS v7 Xray ставится через Container (Docker) или WireGuard.",
                ],
                None,
            )
        } else if ssh_open {
            (
                "Linux-роутер (SSH открыт)",
                "supported",
                format!("Порт SSH ({port}) на {host} открыт! Введите логин/пароль и нажмите «Проверить роутер»."),
                vec!["Введите логин (root или admin) и пароль роутера."],
                None,
            )
        } else {
            (
                "Роутер не распознан",
                "firmware_needed",
                format!("Порт SSH ({port}) на {host} закрыт, а веб-админка не определилась."),
                vec![
                    "Проверьте, что вы подключены к сети роутера и указали верный IP (192.168.1.1 / 192.168.0.1 / 192.168.50.1).",
                    "Откройте веб-админку роутера и включите SSH (или проверьте модель в OpenWrt Firmware Selector).",
                ],
                Some("https://firmware-selector.openwrt.org/"),
            )
        };

    Ok(serde_json::json!({
        "host": host,
        "brand": brand,
        "support_level": support_level,
        "ssh_open": ssh_open,
        "summary": summary,
        "steps": steps,
        "admin_url": admin_url,
        "firmware_url": fw_url
    }))
}

pub async fn collect_full_debug_logs(cfg: &RouterConfig) -> Result<String> {
    let cmd = r#"
echo "=== ROUTER MODEL & FIRMWARE ==="
[ -f /tmp/sysinfo/model ] && echo "sysinfo_model=$(tr -d '\0\r\n' < /tmp/sysinfo/model 2>/dev/null)"
[ -f /proc/device-tree/model ] && echo "dt_model=$(tr -d '\0\r\n' < /proc/device-tree/model 2>/dev/null)"
[ -f /etc/openwrt_release ] && cat /etc/openwrt_release 2>/dev/null
if command -v nvram >/dev/null 2>&1; then
    echo "asus_productid=$(nvram get productid 2>/dev/null)"
    echo "asus_model=$(nvram get model 2>/dev/null)"
    echo "asus_odmpid=$(nvram get odmpid 2>/dev/null)"
    echo "asus_firmver=$(nvram get firmver 2>/dev/null).$(nvram get buildno 2>/dev/null)_$(nvram get extendno 2>/dev/null)"
fi
if command -v ndmc >/dev/null 2>&1; then
    ndmc -c "show version" 2>/dev/null | head -n 10
fi
grep -m3 -E '^(Hardware|machine|model name|system type)' /proc/cpuinfo 2>/dev/null || true
echo "=== SYSTEM ==="
uname -a 2>/dev/null || true
uptime 2>/dev/null || true
free 2>/dev/null || true
df -h / /jffs /tmp 2>/dev/null || true
echo "=== ROUTES & WAN ==="
ip route show 2>/dev/null | head -n 20 || true
if command -v nvram >/dev/null 2>&1; then
    echo "wan0_ifname=$(nvram get wan0_ifname 2>/dev/null)"
    echo "wan0_pppoe_ifname=$(nvram get wan0_pppoe_ifname 2>/dev/null)"
    echo "ctf_disable=$(nvram get ctf_disable 2>/dev/null)"
    echo "fc_disable=$(nvram get fc_disable 2>/dev/null)"
fi
echo "=== PROCESSES ==="
(ps w 2>/dev/null || ps 2>/dev/null) | grep -iE 'xray|nfqws|zapret' | grep -v grep || echo "(none)"
echo "=== DIRS ==="
ls -la /jffs/xray /tmp/xray-panel /jffs/zapret /tmp/zapret-panel /etc/xray-panel /etc/zapret-panel 2>/dev/null || true
echo "=== KERNEL TARGETS/MATCHES ==="
cat /proc/net/ip_tables_targets 2>/dev/null | tr '\n' ' '; echo ""
cat /proc/net/ip_tables_matches 2>/dev/null | tr '\n' ' '; echo ""
echo "=== EBTABLES ==="
ebtables -t broute -L --Lc 2>/dev/null || echo "(no ebtables)"
echo "=== IPTABLES NAT ==="
iptables -t nat -L PREROUTING -n -v 2>/dev/null | head -n 30 || true
iptables -t nat -L XRAY_IOT -n -v 2>/dev/null | head -n 30 || true
echo "=== IPTABLES MANGLE (ZAPRET) ==="
iptables -t mangle -L POSTROUTING -n -v 2>/dev/null | head -n 25 || true
iptables -t mangle -L ZAPRET_OUT -n -v 2>/dev/null | head -n 25 || true
echo "=== IPTABLES FORWARD (QUIC) ==="
iptables -L FORWARD -n -v 2>/dev/null | head -n 25 || true
echo "=== ZAPRET START.SH ==="
cat /jffs/zapret/start.sh /tmp/zapret-panel/start.sh /etc/zapret-panel/start.sh 2>/dev/null | head -n 45 || echo "(none)"
echo "=== XRAY LOG (tail 80) ==="
tail -n 80 /tmp/xray.log 2>/dev/null || echo "(empty)"
echo "=== ZAPRET LOG (tail 80) ==="
tail -n 80 /tmp/zapret.log 2>/dev/null || echo "(empty)"
echo "=== DMESG (errors/oom/nfq) ==="
dmesg 2>/dev/null | grep -iE 'oom|out of memory|killed process|nfq|xt_|xray|nfqws|segfault' | tail -n 35 || echo "(none)"
"#;
    run_ssh(cfg, cmd).await
}

pub async fn push_sync_to_router(cfg: &RouterConfig, sync_payload: &serde_json::Value) -> Result<String> {
    let (_plat, base_dir, _) = detect_platform_and_dir(cfg).await?;
    let data = serde_json::to_string(sync_payload)?;
    run_ssh(cfg, &format!("mkdir -p '{base_dir}'")).await?;
    upload_bytes(cfg, &format!("{base_dir}/panel_sync.json"), data.as_bytes()).await?;
    Ok(format!("Подписки и серверы синхронизированы на роутер ({base_dir}/panel_sync.json)!"))
}

pub async fn pull_sync_from_router(cfg: &RouterConfig) -> Result<serde_json::Value> {
    let (_plat, base_dir, _) = detect_platform_and_dir(cfg).await?;
    let cmd = format!(
        "if [ -f '{base_dir}/panel_sync.json' ]; then echo 'MODE=SYNC'; cat '{base_dir}/panel_sync.json'; elif [ -f '{base_dir}/config.json' ]; then echo 'MODE=CONFIG'; cat '{base_dir}/config.json'; else echo 'MODE=NONE'; fi"
    );
    let out = run_ssh(cfg, &cmd).await?;
    let mut lines = out.lines();
    let mode = lines.next().unwrap_or("MODE=NONE").trim();
    let body: String = lines.collect::<Vec<_>>().join("\n");

    if mode == "MODE=SYNC" {
        let val: serde_json::Value = serde_json::from_str(body.trim())
            .context("Не удалось прочитать panel_sync.json с роутера")?;
        return Ok(serde_json::json!({ "mode": "sync", "data": val }));
    }
    if mode == "MODE=CONFIG" {
        let cfg_val: serde_json::Value = serde_json::from_str(body.trim())
            .context("Не удалось прочитать config.json с роутера")?;
        let mut servers = Vec::new();
        if let Some(outbounds) = cfg_val.get("outbounds").and_then(|v| v.as_array()) {
            for (idx, ob) in outbounds.iter().enumerate() {
                if ob.get("protocol").and_then(|p| p.as_str()) != Some("vless") {
                    continue;
                }
                let Some(set) = ob.get("settings") else { continue };
                let addr = set.get("address").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let port = set.get("port").and_then(|v| v.as_u64()).unwrap_or(443) as u16;
                let uuid = set.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                if addr.is_empty() || uuid.is_empty() { continue; }
                let flow = set.get("flow").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let enc = set.get("encryption").and_then(|v| v.as_str()).unwrap_or("none").to_string();
                let st = ob.get("streamSettings");
                let net = st.and_then(|s| s.get("network")).and_then(|v| v.as_str()).unwrap_or("tcp").to_string();
                let sec = st.and_then(|s| s.get("security")).and_then(|v| v.as_str()).unwrap_or("none").to_string();
                let rset = st.and_then(|s| s.get("realitySettings"));
                let sni = rset.and_then(|r| r.get("serverName")).and_then(|v| v.as_str())
                    .or_else(|| st.and_then(|s| s.get("tlsSettings")).and_then(|t| t.get("serverName")).and_then(|v| v.as_str()))
                    .unwrap_or("").to_string();
                let fp = rset.and_then(|r| r.get("fingerprint")).and_then(|v| v.as_str()).unwrap_or("chrome").to_string();
                let pbk = rset.and_then(|r| r.get("publicKey")).and_then(|v| v.as_str()).unwrap_or("").to_string();
                let sid = rset.and_then(|r| r.get("shortId")).and_then(|v| v.as_str()).unwrap_or("").to_string();
                let tag = ob.get("tag").and_then(|v| v.as_str()).unwrap_or("router-vless");
                servers.push(crate::models::ServerNode {
                    id: uuid::Uuid::new_v4().simple().to_string(),
                    name: format!("Роутер #{}: {} ({})", idx + 1, tag, addr),
                    raw_uri: String::new(),
                    source_id: "router".to_string(),
                    uuid,
                    address: addr,
                    port,
                    flow,
                    encryption: enc,
                    security: sec,
                    network: net,
                    sni,
                    fp,
                    pbk,
                    sid,
                    spx: String::new(),
                    path: "/".to_string(),
                    host_header: String::new(),
                    service_name: String::new(),
                });
            }
        }
        return Ok(serde_json::json!({ "mode": "config", "servers": servers }));
    }
    Ok(serde_json::json!({ "mode": "none" }))
}
