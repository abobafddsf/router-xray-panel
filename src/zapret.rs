use anyhow::{anyhow, Context, Result};
use flate2::read::GzDecoder;
use std::io::{Cursor, Read};
use tar::Archive;

use crate::models::RouterConfig;
use crate::router::{probe_router, RouterPlatform};
use crate::ssh::{run_ssh, upload_bytes};

fn zapret_dir_for(plat: RouterPlatform, base_dir: &str) -> String {
    if let Some(prefix) = base_dir.strip_suffix("/xray") {
        if prefix.starts_with("/tmp/mnt/") {
            return format!("{prefix}/zapret");
        }
    }
    if base_dir.starts_with("/tmp/") {
        return "/tmp/zapret-panel".to_string();
    }
    match plat {
        RouterPlatform::Asuswrt => "/jffs/zapret".to_string(),
        RouterPlatform::OpenWrt => "/etc/zapret-panel".to_string(),
        RouterPlatform::Keenetic => "/opt/etc/zapret-panel".to_string(),
        RouterPlatform::Padavan => "/etc/storage/zapret-panel".to_string(),
        RouterPlatform::XiaomiMiWifi => "/data/zapret-panel".to_string(),
        RouterPlatform::GenericLinux => "/opt/zapret-panel".to_string(),
    }
}

fn nfqws_arch_dir(arch: &str) -> Result<&'static str> {
    match arch.trim() {
        "armv7l" | "armv7" | "arm" => Ok("linux-arm"),
        "aarch64" | "arm64" => Ok("linux-arm64"),
        "mipsel" | "mipsle" => Ok("linux-mipsel"),
        "mips" => Ok("linux-mips"),
        "x86_64" | "amd64" => Ok("linux-x86_64"),
        other => Err(anyhow!("Неподдерживаемая архитектура для Zapret: {other}")),
    }
}

pub fn preset_args(preset: &str, dir: &str, custom_args: &str) -> String {
    match preset {
        "multisplit" => format!(
            "--filter-tcp=80,443 --dpi-desync=multisplit --dpi-desync-split-seqovl=681 --dpi-desync-split-pos=1 --dpi-desync-split-seqovl-pattern={dir}/tls_clienthello_www_google_com.bin --new --filter-udp=443 --dpi-desync=fake --dpi-desync-repeats=6 --dpi-desync-fake-quic={dir}/quic_initial_www_google_com.bin --new --filter-udp=50000-50100 --filter-l7=discord,stun --dpi-desync=fake --dpi-desync-repeats=6"
        ),
        "fakedsplit" => format!(
            "--filter-tcp=80,443 --dpi-desync=fake,fakedsplit --dpi-desync-repeats=6 --dpi-desync-fooling=md5sig,badseq --dpi-desync-fake-tls={dir}/tls_clienthello_www_google_com.bin --new --filter-udp=443 --dpi-desync=fake --dpi-desync-repeats=11 --dpi-desync-fake-quic={dir}/quic_initial_www_google_com.bin --new --filter-udp=50000-50100 --filter-l7=discord,stun --dpi-desync=fake --dpi-desync-repeats=6"
        ),
        "custom" => {
            let trimmed = custom_args.trim();
            if trimmed.is_empty() {
                preset_args("general_alt", dir, "")
            } else {
                trimmed.replace("{DIR}", dir)
            }
        }
        _ => format!(
            "--filter-tcp=80,443 --dpi-desync=fake,multisplit --dpi-desync-repeats=6 --dpi-desync-fooling=badseq --dpi-desync-split-pos=1,sniext+1 --dpi-desync-fake-tls={dir}/tls_clienthello_www_google_com.bin --new --filter-udp=443 --dpi-desync=fake --dpi-desync-repeats=6 --dpi-desync-fake-quic={dir}/quic_initial_www_google_com.bin --new --filter-udp=50000-50100 --filter-l7=discord,stun --dpi-desync=fake --dpi-desync-repeats=6"
        ),
    }
}

pub async fn install_zapret_on_router(cfg: &RouterConfig) -> Result<String> {
    let status = probe_router(cfg).await?;
    if !status.nfqueue_supported {
        return Err(anyhow!(
            "В ядре роутера не найден модуль NFQUEUE (xt_NFQUEUE). На OpenWrt установите kmod-nft-queue / iptables-mod-nfqueue."
        ));
    }

    let plat = RouterPlatform::from_tag(&status.platform);
    let dir = zapret_dir_for(plat, &status.base_dir);
    let arch_dir = nfqws_arch_dir(&status.arch)?;

    let client = reqwest::Client::builder()
        .user_agent("router-xray-panel/0.3")
        .timeout(std::time::Duration::from_secs(120))
        .build()?;

    let release: serde_json::Value = client
        .get("https://api.github.com/repos/bol-van/zapret/releases/latest")
        .send()
        .await?
        .json()
        .await
        .context("Не удалось получить релиз bol-van/zapret с GitHub")?;

    let tag = release["tag_name"].as_str().unwrap_or("latest").to_string();
    let download_url = release["assets"]
        .as_array()
        .and_then(|arr| {
            arr.iter()
                .find(|a| {
                    a["name"]
                        .as_str()
                        .map(|n| n.ends_with("openwrt-embedded.tar.gz"))
                        .unwrap_or(false)
                })
                .and_then(|a| a["browser_download_url"].as_str())
        })
        .ok_or_else(|| anyhow!("Архив openwrt-embedded.tar.gz не найден в релизе bol-van/zapret"))?
        .to_string();

    let tgz_bytes = client
        .get(&download_url)
        .send()
        .await?
        .bytes()
        .await
        .context("Ошибка скачивания bol-van/zapret")?;

    let target_suffix = format!("/binaries/{arch_dir}/nfqws");
    let (nfqws_bin, fake_tls, fake_quic) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>, Vec<u8>)> {
        let dec = GzDecoder::new(Cursor::new(tgz_bytes));
        let mut archive = Archive::new(dec);
        let mut nfqws = Vec::new();
        let mut tls_bin = Vec::new();
        let mut quic_bin = Vec::new();

        for entry in archive.entries()? {
            let mut e = entry?;
            let path = e.path()?.to_string_lossy().replace('\\', "/");
            if path.ends_with(&target_suffix) {
                e.read_to_end(&mut nfqws)?;
            } else if path.ends_with("/files/fake/tls_clienthello_www_google_com.bin") {
                e.read_to_end(&mut tls_bin)?;
            } else if path.ends_with("/files/fake/quic_initial_www_google_com.bin") {
                e.read_to_end(&mut quic_bin)?;
            }
        }
        if nfqws.is_empty() {
            return Err(anyhow!("Бинарник {target_suffix} не найден в архиве"));
        }
        Ok((nfqws, tls_bin, quic_bin))
    })
    .await??;

    let kb = nfqws_bin.len() / 1024;
    run_ssh(cfg, &format!("mkdir -p '{dir}'")).await?;
    upload_bytes(cfg, &format!("{dir}/nfqws"), &nfqws_bin).await?;
    if !fake_tls.is_empty() {
        upload_bytes(cfg, &format!("{dir}/tls_clienthello_www_google_com.bin"), &fake_tls).await?;
    }
    if !fake_quic.is_empty() {
        upload_bytes(cfg, &format!("{dir}/quic_initial_www_google_com.bin"), &fake_quic).await?;
    }
    run_ssh(cfg, &format!("chmod +x '{dir}/nfqws'")).await?;

    write_zapret_scripts(cfg, &dir, "general_alt", "").await?;

    Ok(format!(
        "[{}] Zapret {tag} (nfqws/{arch_dir}, {kb} КБ) установлен в {dir}!",
        plat.as_str()
    ))
}

async fn write_zapret_scripts(
    cfg: &RouterConfig,
    dir: &str,
    preset: &str,
    custom_args: &str,
) -> Result<()> {
    let args = preset_args(preset, dir, custom_args);

    let stop_script = r#"#!/bin/sh
killall nfqws 2>/dev/null || true

while iptables -t mangle -D POSTROUTING -j ZAPRET_OUT 2>/dev/null; do :; done
iptables -t mangle -F ZAPRET_OUT 2>/dev/null || true
iptables -t mangle -X ZAPRET_OUT 2>/dev/null || true

WAN_IF=$(ip route show default 2>/dev/null | awk '/default/ {for(i=1;i<=NF;i++) if($i=="dev") {print $(i+1); exit}}')
if [ -z "$WAN_IF" ] && command -v nvram >/dev/null 2>&1; then
    WAN_IF=$(nvram get wan0_pppoe_ifname 2>/dev/null)
    [ -z "$WAN_IF" ] && WAN_IF=$(nvram get wan0_ifname 2>/dev/null)
fi
if [ -n "$WAN_IF" ]; then
    while iptables -D FORWARD -o "$WAN_IF" -p udp --dport 443 -j REJECT --reject-with icmp-port-unreachable 2>/dev/null; do :; done
fi
"#;

    let start_script = format!(
        r#"#!/bin/sh
{dir}/stop.sh

if [ ! -x {dir}/nfqws ]; then
    echo "ERROR: nfqws не найден в {dir} — сначала нажмите 'Установить Zapret (1 клик)'"
    exit 1
fi

modprobe nfnetlink_queue 2>/dev/null || true
modprobe xt_NFQUEUE 2>/dev/null || true
modprobe xt_connbytes 2>/dev/null || true
modprobe xt_multiport 2>/dev/null || true

WAN_IF=$(ip route show default 2>/dev/null | awk '/default/ {{for(i=1;i<=NF;i++) if($i=="dev") {{print $(i+1); exit}}}}')
if [ -z "$WAN_IF" ] && command -v nvram >/dev/null 2>&1; then
    WAN_IF=$(nvram get wan0_pppoe_ifname 2>/dev/null)
    [ -z "$WAN_IF" ] && WAN_IF=$(nvram get wan0_ifname 2>/dev/null)
fi
if [ -z "$WAN_IF" ]; then
    echo "ERROR: не удалось определить WAN-интерфейс"
    exit 1
fi
echo "WAN_IF=$WAN_IF"

# Start nfqws daemon on NFQUEUE 200 with mark 0x40000000 to avoid loops
{dir}/nfqws --daemon --qnum=200 --dpi-desync-fwmark=0x40000000 {args} >/tmp/zapret.log 2>&1
sleep 1

iptables -t mangle -N ZAPRET_OUT
# Bypass packets already processed by nfqws
iptables -t mangle -A ZAPRET_OUT -m mark --mark 0x40000000/0x40000000 -j RETURN
# Only intercept initial handshake packets on WAN for YouTube / Discord (fallback without connbytes if missing)
if ! iptables -t mangle -A ZAPRET_OUT -o "$WAN_IF" -p tcp -m multiport --dports 80,443 -m connbytes --connbytes-dir=original --connbytes-mode=packets --connbytes 1:9 -j NFQUEUE --queue-num 200 --queue-bypass 2>/dev/null; then
    if ! iptables -t mangle -A ZAPRET_OUT -o "$WAN_IF" -p tcp -m multiport --dports 80,443 -j NFQUEUE --queue-num 200 --queue-bypass 2>/dev/null; then
        iptables -t mangle -A ZAPRET_OUT -o "$WAN_IF" -p tcp --dport 443 -j NFQUEUE --queue-num 200 --queue-bypass
        iptables -t mangle -A ZAPRET_OUT -o "$WAN_IF" -p tcp --dport 80 -j NFQUEUE --queue-num 200 --queue-bypass
    fi
fi
iptables -t mangle -A ZAPRET_OUT -o "$WAN_IF" -p udp --dport 50000:50100 -m connbytes --connbytes-dir=original --connbytes-mode=packets --connbytes 1:6 -j NFQUEUE --queue-num 200 --queue-bypass 2>/dev/null || iptables -t mangle -A ZAPRET_OUT -o "$WAN_IF" -p udp --dport 50000:50100 -j NFQUEUE --queue-num 200 --queue-bypass 2>/dev/null || true

iptables -t mangle -I POSTROUTING 1 -j ZAPRET_OUT
# Reject QUIC (UDP 443) so Chrome / YouTube app instantly fall back to TCP 443 handled by nfqws
iptables -I FORWARD 1 -o "$WAN_IF" -p udp --dport 443 -j REJECT --reject-with icmp-port-unreachable 2>/dev/null || iptables -I FORWARD 1 -o "$WAN_IF" -p udp --dport 443 -j DROP 2>/dev/null || true
"#
    );

    run_ssh(cfg, &format!("mkdir -p '{dir}'")).await?;
    upload_bytes(cfg, &format!("{dir}/stop.sh"), stop_script.as_bytes()).await?;
    upload_bytes(cfg, &format!("{dir}/start.sh"), start_script.as_bytes()).await?;
    run_ssh(cfg, &format!("chmod +x '{dir}/start.sh' '{dir}/stop.sh'")).await?;
    Ok(())
}

pub async fn start_zapret(cfg: &RouterConfig, preset: &str, custom_args: &str) -> Result<String> {
    let status = probe_router(cfg).await?;
    let plat = RouterPlatform::from_tag(&status.platform);
    let dir = zapret_dir_for(plat, &status.base_dir);

    write_zapret_scripts(cfg, &dir, preset, custom_args).await?;
    let out = run_ssh(
        cfg,
        &format!("'{dir}/start.sh' && sleep 1 && (ps w 2>/dev/null | grep '[n]fqws' || ps | grep '[n]fqws' || echo 'NFQWS_NOT_RUNNING') && iptables -t mangle -L ZAPRET_OUT -n -v 2>/dev/null | head -n 8"),
    )
    .await?;

    if out.contains("NFQWS_NOT_RUNNING") {
        let log = run_ssh(cfg, "cat /tmp/zapret.log 2>/dev/null || true").await.unwrap_or_default();
        return Err(anyhow!("nfqws не смог запуститься.\n{out}\n{log}"));
    }

    Ok(format!(
        "[{}] Zapret (nfqws) запущен на ВСЮ сеть (пресет: {preset})!\n{}",
        plat.as_str(),
        out.trim()
    ))
}

pub async fn stop_zapret(cfg: &RouterConfig) -> Result<String> {
    let status = probe_router(cfg).await?;
    let plat = RouterPlatform::from_tag(&status.platform);
    let dir = zapret_dir_for(plat, &status.base_dir);
    run_ssh(cfg, &format!("'{dir}/stop.sh' 2>/dev/null || /jffs/zapret/stop.sh 2>/dev/null || /tmp/zapret-panel/stop.sh 2>/dev/null || killall nfqws 2>/dev/null || true")).await?;
    Ok(format!("[{}] Zapret остановлен.", plat.as_str()))
}
