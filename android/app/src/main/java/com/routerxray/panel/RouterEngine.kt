package com.routerxray.panel

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.Request
import org.apache.commons.compress.archivers.tar.TarArchiveInputStream
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.net.Inet4Address
import java.net.InetAddress
import java.util.zip.GZIPInputStream
import java.util.zip.GZIPOutputStream
import java.util.zip.ZipInputStream

object RouterEngine {

    private fun zapretDirFor(status: RouterStatus): String = when {
        status.baseDir.startsWith("/tmp/mnt/") -> status.baseDir.removeSuffix("/xray") + "/zapret"
        status.baseDir.startsWith("/tmp/") -> "/tmp/zapret-panel"
        status.platform.equals("OpenWrt", ignoreCase = true) -> "/etc/zapret-panel"
        status.platform.contains("Keenetic", ignoreCase = true) -> "/opt/etc/zapret-panel"
        status.platform.equals("Padavan", ignoreCase = true) -> "/etc/storage/zapret-panel"
        status.platform.contains("MiWiFi", ignoreCase = true) -> "/data/zapret-panel"
        status.platform.contains("Linux", ignoreCase = true) -> "/opt/zapret-panel"
        else -> "/jffs/zapret"
    }

    private fun xrayAssetForArch(arch: String): String = when (arch.trim()) {
        "armv7l", "armv7", "arm" -> "Xray-linux-arm32-v7a.zip"
        "aarch64", "arm64" -> "Xray-linux-arm64-v8a.zip"
        "mipsel", "mipsle" -> "Xray-linux-mips32le.zip"
        "mips" -> "Xray-linux-mips32.zip"
        "x86_64", "amd64" -> "Xray-linux-64.zip"
        else -> throw RuntimeException("Неподдерживаемая архитектура: $arch")
    }

    private fun nfqwsArchDir(arch: String): String = when (arch.trim()) {
        "armv7l", "armv7", "arm" -> "linux-arm"
        "aarch64", "arm64" -> "linux-arm64"
        "mipsel", "mipsle" -> "linux-mipsel"
        "mips" -> "linux-mips"
        "x86_64", "amd64" -> "linux-x86_64"
        else -> throw RuntimeException("Неподдерживаемая архитектура для Zapret: $arch")
    }

    suspend fun probeRouter(cfg: RouterConfig): RouterStatus {
        val cmd = """
if [ -f /usr/share/xiaoqiang/xiaoqiang_version ] || [ -d /data/userdisk ]; then
    PLAT="Xiaomi MiWiFi"
    AVAIL=$(df -k /data 2>/dev/null | awk 'NR==2{print $4}')
    if [ "${'$'}{AVAIL:-0}" -ge 16384 ]; then BASE="/data/xray-panel"; else BASE="/tmp/xray-panel"; fi
    STOR=$(df -h "${'$'}BASE" 2>/dev/null | awk 'NR==2{print $4" / "$2}')
elif [ -f /etc/storage/post_wan_script.sh ] || [ -x /sbin/mtd_storage.sh ]; then
    PLAT="Padavan"
    AVAIL=$(df -k /etc/storage 2>/dev/null | awk 'NR==2{print $4}')
    if [ "${'$'}{AVAIL:-0}" -ge 16384 ]; then BASE="/etc/storage/xray-panel"; else BASE="/tmp/xray-panel"; fi
    STOR=$(df -h "${'$'}BASE" 2>/dev/null | awk 'NR==2{print $4" / "$2}')
elif [ -f /etc/openwrt_release ]; then
    PLAT="OpenWrt"
    AVAIL=$(df -k /overlay 2>/dev/null | awk 'NR==2{print $4}')
    [ -z "${'$'}AVAIL" ] && AVAIL=$(df -k / 2>/dev/null | awk 'NR==2{print $4}')
    if [ -f /etc/xray-panel/xray.gz ] && [ "${'$'}{AVAIL:-0}" -ge 256 ]; then BASE="/etc/xray-panel"
    elif [ "${'$'}{AVAIL:-0}" -ge 16384 ]; then BASE="/etc/xray-panel"
    else BASE="/tmp/xray-panel"; fi
    STOR=$(df -h "${'$'}BASE" 2>/dev/null | awk 'NR==2{print $4" / "$2}')
elif [ -f /opt/etc/entware_release ] && [ ! -d /jffs ]; then
    PLAT="Keenetic (Entware)"
    BASE="/opt/etc/xray-panel"
    STOR=$(df -h /opt 2>/dev/null | awk 'NR==2{print $4" / "$2}')
elif [ -d /jffs ] || command -v nvram >/dev/null 2>&1; then
    PLAT="ASUSWRT"
    JFFS_AVAIL=$(df -k /jffs 2>/dev/null | awk 'NR==2{print $4}')
    USB_BASE=""
    for d in /tmp/mnt/*; do
        [ -d "${'$'}d" ] || continue
        case "${'$'}d" in */defaults) continue ;; esac
        U_AVAIL=$(df -k "${'$'}d" 2>/dev/null | awk 'NR==2{print $4}')
        if [ "${'$'}{U_AVAIL:-0}" -ge 20480 ]; then USB_BASE="${'$'}d/xray"; break; fi
    done
    if [ -f /jffs/xray/xray.gz ] && [ "${'$'}{JFFS_AVAIL:-0}" -ge 256 ]; then
        BASE="/jffs/xray"; STOR=$(df -h /jffs 2>/dev/null | awk 'NR==2{print $4" / "$2}')
    elif [ -n "${'$'}USB_BASE" ]; then
        BASE="${'$'}USB_BASE"; STOR=$(df -h "$(dirname "${'$'}USB_BASE")" 2>/dev/null | awk 'NR==2{print $4" / "$2" (USB)"}')
    elif [ "${'$'}{JFFS_AVAIL:-0}" -ge 16384 ]; then
        BASE="/jffs/xray"; STOR=$(df -h /jffs 2>/dev/null | awk 'NR==2{print $4" / "$2}')
    else
        BASE="/tmp/xray-panel"; STOR=$(df -h /tmp 2>/dev/null | awk 'NR==2{print $4" / "$2" (RAM)"}')
    fi
else
    PLAT="Linux Router"
    AVAIL=$(df -k /opt 2>/dev/null | awk 'NR==2{print $4}')
    if [ -w /opt ] && [ "${'$'}{AVAIL:-0}" -ge 16384 ]; then BASE="/opt/xray-panel"; else BASE="/tmp/xray-panel"; fi
    STOR=$(df -h "${'$'}BASE" 2>/dev/null | awk 'NR==2{print $4" / "$2}')
fi
RMODEL=""
if [ -f /usr/share/xiaoqiang/xiaoqiang_version ]; then
    HW=$(grep -m1 'HARDWARE' /usr/share/xiaoqiang/xiaoqiang_version 2>/dev/null | cut -d"'" -f2)
    ROM=$(grep -m1 'ROM' /usr/share/xiaoqiang/xiaoqiang_version 2>/dev/null | cut -d"'" -f2)
    [ -n "${'$'}HW" ] && RMODEL="Xiaomi ${'$'}HW (MiWiFi ${'$'}ROM)"
fi
if [ -z "${'$'}RMODEL" ] && [ -f /tmp/sysinfo/model ]; then
    RMODEL=$(tr -d '\0\r\n' < /tmp/sysinfo/model 2>/dev/null)
elif [ -z "${'$'}RMODEL" ] && [ -f /proc/device-tree/model ]; then
    RMODEL=$(tr -d '\0\r\n' < /proc/device-tree/model 2>/dev/null)
fi
if [ -z "${'$'}RMODEL" ] && command -v nvram >/dev/null 2>&1; then
    PID=$(nvram get productid 2>/dev/null)
    [ -z "${'$'}PID" ] && PID=$(nvram get model 2>/dev/null)
    FW=$(nvram get firmver 2>/dev/null)
    BLD=$(nvram get buildno 2>/dev/null)
    if [ -n "${'$'}PID" ]; then
        RMODEL="ASUS ${'$'}PID"
        [ -n "${'$'}FW" ] && RMODEL="${'$'}RMODEL (fw ${'$'}FW.${'$'}BLD)"
    fi
fi
if [ -z "${'$'}RMODEL" ] && command -v ndmc >/dev/null 2>&1; then
    RMODEL=$(ndmc -c "show version" 2>/dev/null | awk -F': ' '/model|title/ {print $2; exit}')
fi
[ -z "${'$'}RMODEL" ] && RMODEL=$(grep -m1 -E '^(Hardware|machine|model name)' /proc/cpuinfo 2>/dev/null | cut -d: -f2 | xargs)
echo "ROUTER_MODEL=${'$'}RMODEL"
echo "PLATFORM=${'$'}PLAT"
echo "BASE_DIR=${'$'}BASE"
echo "ARCH=$(uname -m)"
echo "STORAGE=${'$'}STOR"
echo "INSTALLED=$( ( [ -f "${'$'}BASE/xray.gz" ] || [ -x /tmp/xray ] ) && echo 1 || echo 0 )"
echo "RUNNING=$(ps w 2>/dev/null | grep '[x]ray run' >/dev/null || ps 2>/dev/null | grep '[x]ray run' >/dev/null && echo 1 || echo 0)"
modprobe nfnetlink_queue 2>/dev/null || true
modprobe xt_NFQUEUE 2>/dev/null || true
echo "ZAPRET_INSTALLED=$( ( [ -x /jffs/zapret/nfqws ] || [ -x /tmp/zapret-panel/nfqws ] || [ -x /etc/zapret-panel/nfqws ] || [ -x /opt/etc/zapret-panel/nfqws ] || [ -x "$(dirname "${'$'}BASE")/zapret/nfqws" ] ) && echo 1 || echo 0 )"
echo "ZAPRET_RUNNING=$(ps w 2>/dev/null | grep '[n]fqws' >/dev/null || ps 2>/dev/null | grep '[n]fqws' >/dev/null && echo 1 || echo 0)"
echo "NFQUEUE=$(grep -q 'NFQUEUE' /proc/net/ip_tables_targets 2>/dev/null && echo 1 || echo 0)"
echo "===WIFI_START==="
if [ "${'$'}PLAT" = "ASUSWRT" ]; then
    nvram show 2>/dev/null | grep -E '^wl[0-9]+(\.[0-9]+)?_ssid=' | sort
else
    for dev in $(ip -o link show 2>/dev/null | awk -F': ' '{print $2}' | grep -E '^(br-|br0|wlan|ra|wl)'); do
        echo "${'$'}{dev}_ssid=${'$'}{dev}"
    done
fi
echo "===WIFI_END==="
echo "===EBT==="
ebtables -t broute -L --Lc 2>/dev/null | grep '0x4800' || echo "none"
echo "===NAT==="
iptables -t nat -L PREROUTING -n -v 2>/dev/null | grep -E '0x4800|XRAY_IOT' || echo "none"
        """.trimIndent()

        val out = SshClient.runCommand(cfg, cmd)
        var platform = "ASUSWRT"
        var baseDir = "/jffs/xray"
        var arch = ""
        var storage = ""
        var xrayInst = false
        var xrayRun = false
        var zapInst = false
        var zapRun = false
        var nfqueue = false
        var routerModel = ""
        val wifis = mutableListOf<WifiInterfaceInfo>()
        val ebt = StringBuilder()
        val nat = StringBuilder()
        var sec = ""

        for (line in out.lines()) {
            val l = line.trim()
            when (l) {
                "===WIFI_START===" -> { sec = "wifi"; continue }
                "===WIFI_END===" -> { sec = ""; continue }
                "===EBT===" -> { sec = "ebt"; continue }
                "===NAT===" -> { sec = "nat"; continue }
            }
            when (sec) {
                "wifi" -> {
                    val idx = l.indexOf('=')
                    if (idx > 0) {
                        val iface = l.substring(0, idx).removeSuffix("_ssid")
                        val ssid = l.substring(idx + 1).trim()
                        if (ssid.isNotEmpty()) wifis.add(WifiInterfaceInfo(iface, ssid))
                    }
                }
                "ebt" -> ebt.appendLine(l)
                "nat" -> nat.appendLine(l)
                else -> when {
                    l.startsWith("PLATFORM=") -> platform = l.removePrefix("PLATFORM=")
                    l.startsWith("BASE_DIR=") -> baseDir = l.removePrefix("BASE_DIR=")
                    l.startsWith("ARCH=") -> arch = l.removePrefix("ARCH=")
                    l.startsWith("STORAGE=") -> storage = l.removePrefix("STORAGE=")
                    l.startsWith("INSTALLED=") -> xrayInst = l.endsWith("=1")
                    l.startsWith("RUNNING=") -> xrayRun = l.endsWith("=1")
                    l.startsWith("ZAPRET_INSTALLED=") -> zapInst = l.endsWith("=1")
                    l.startsWith("ZAPRET_RUNNING=") -> zapRun = l.endsWith("=1")
                    l.startsWith("NFQUEUE=") -> nfqueue = l.endsWith("=1")
                    l.startsWith("ROUTER_MODEL=") -> routerModel = l.removePrefix("ROUTER_MODEL=").trim()
                }
            }
        }
        return RouterStatus(
            platform = platform,
            baseDir = baseDir,
            arch = arch,
            storageFree = storage,
            xrayInstalled = xrayInst,
            xrayRunning = xrayRun,
            zapretInstalled = zapInst,
            zapretRunning = zapRun,
            nfqueueSupported = nfqueue,
            routerModel = routerModel,
            wifiInterfaces = wifis,
            ebtPackets = ebt.toString().trim(),
            natPackets = nat.toString().trim()
        )
    }

    private fun matchingIfaces(status: RouterStatus, selected: String): List<String> {
        val target = selected.trim().ifEmpty { "wl0.2" }
        val found = status.wifiInterfaces.firstOrNull { it.iface == target }
        if (found != null) {
            val all = status.wifiInterfaces.filter { it.ssid == found.ssid }.map { it.iface }.distinct().sorted()
            if (all.isNotEmpty()) return all
        }
        return listOf(target)
    }

    private suspend fun resolveIpv4s(hosts: List<String>): List<String> = withContext(Dispatchers.IO) {
        val set = linkedSetOf<String>()
        for (h in hosts) {
            try {
                for (addr in InetAddress.getAllByName(h)) {
                    if (addr is Inet4Address) set.add("${addr.hostAddress}/32")
                }
            } catch (_: Exception) {}
        }
        set.toList()
    }

    private suspend fun writeXrayScripts(
        cfg: RouterConfig,
        status: RouterStatus,
        ifaces: List<String>,
        bypassIps: List<String>
    ) {
        val baseDir = status.baseDir
        val isAsus = status.platform == "ASUSWRT"
        val primaryIf = ifaces.firstOrNull() ?: if (isAsus) "wl0.2" else "br-lan"
        val bypassAll = (listOf(
            "127.0.0.0/8", "10.0.0.0/8", "172.16.0.0/12",
            "192.168.0.0/16", "169.254.0.0/16", "224.0.0.0/4", "240.0.0.0/4"
        ) + bypassIps).joinToString(" ")

        val stopScript = if (isAsus) {
            """#!/bin/sh
if [ -f /tmp/xray_wd.pid ]; then kill $(cat /tmp/xray_wd.pid) 2>/dev/null || true; rm -f /tmp/xray_wd.pid; fi
killall xray 2>/dev/null || true
for IF in wl0 wl0.1 wl0.2 wl0.3 wl0.4 wl1 wl1.1 wl1.2 wl1.3 wl1.4 wl2 wl2.1 wl2.2; do
    while ebtables -t broute -D BROUTING -i "${'$'}IF" -p IPv4 -j mark --mark-or 0x4800 --mark-target ACCEPT 2>/dev/null; do :; done
done
while iptables -t nat -D PREROUTING -m mark --mark 0x4800/0x4800 -p udp --dport 53 -j REDIRECT --to-ports 1053 2>/dev/null; do :; done
while iptables -t nat -D PREROUTING -m mark --mark 0x4800/0x4800 -p tcp -j XRAY_IOT 2>/dev/null; do :; done
iptables -t nat -F XRAY_IOT 2>/dev/null || true
iptables -t nat -X XRAY_IOT 2>/dev/null || true
while iptables -D INPUT -m mark --mark 0x4800/0x4800 -p tcp --dport 12345 -j ACCEPT 2>/dev/null; do :; done
while iptables -D INPUT -m mark --mark 0x4800/0x4800 -p udp --dport 1053 -j ACCEPT 2>/dev/null; do :; done
while iptables -D FORWARD -m mark --mark 0x4800/0x4800 -p udp --dport 443 -j DROP 2>/dev/null; do :; done
"""
        } else {
            """#!/bin/sh
if [ -f /tmp/xray_wd.pid ]; then kill $(cat /tmp/xray_wd.pid) 2>/dev/null || true; rm -f /tmp/xray_wd.pid; fi
killall xray 2>/dev/null || true
if command -v iptables >/dev/null 2>&1; then
    while iptables -t nat -D PREROUTING -i $primaryIf -p udp --dport 53 -j REDIRECT --to-ports 1053 2>/dev/null; do :; done
    while iptables -t nat -D PREROUTING -i $primaryIf -p tcp -j XRAY_IOT 2>/dev/null; do :; done
    iptables -t nat -F XRAY_IOT 2>/dev/null || true
    iptables -t nat -X XRAY_IOT 2>/dev/null || true
    while iptables -D INPUT -i $primaryIf -p tcp --dport 12345 -j ACCEPT 2>/dev/null; do :; done
    while iptables -D INPUT -i $primaryIf -p udp --dport 1053 -j ACCEPT 2>/dev/null; do :; done
    while iptables -D FORWARD -i $primaryIf -p udp --dport 443 -j DROP 2>/dev/null; do :; done
fi
if command -v nft >/dev/null 2>&1; then
    nft delete table ip xray_panel 2>/dev/null || true
fi
"""
        }

        val ebtLines = ifaces.joinToString("\n") { i ->
            "if ip link show $i >/dev/null 2>&1; then ebtables -t broute -A BROUTING -i $i -p IPv4 -j mark --mark-or 0x4800 --mark-target ACCEPT; fi"
        }

        val startScript = if (isAsus) {
            """#!/bin/sh
$baseDir/stop.sh
if [ ! -x /tmp/xray ] && [ ! -f $baseDir/xray.gz ]; then echo "ERROR: xray missing"; exit 1; fi
if [ ! -f $baseDir/config.json ]; then echo "ERROR: config.json missing"; exit 1; fi
if [ ! -x /tmp/xray ]; then gzip -dc $baseDir/xray.gz > /tmp/xray; chmod +x /tmp/xray; fi
( while true; do GOMEMLIMIT=36MiB GOGC=30 /tmp/xray run -c $baseDir/config.json >/tmp/xray.log 2>&1; sleep 2; done ) </dev/null >/dev/null 2>&1 &
echo ${'$'}! > /tmp/xray_wd.pid
sleep 2
$ebtLines
iptables -t nat -N XRAY_IOT
for net in $bypassAll; do iptables -t nat -A XRAY_IOT -d "${'$'}net" -j RETURN; done
iptables -t nat -A XRAY_IOT -p tcp -j REDIRECT --to-ports 12345
iptables -t nat -I PREROUTING 1 -m mark --mark 0x4800/0x4800 -p udp --dport 53 -j REDIRECT --to-ports 1053
iptables -t nat -I PREROUTING 2 -m mark --mark 0x4800/0x4800 -p tcp -j XRAY_IOT
iptables -I INPUT 1 -m mark --mark 0x4800/0x4800 -p tcp --dport 12345 -j ACCEPT
iptables -I INPUT 2 -m mark --mark 0x4800/0x4800 -p udp --dport 1053 -j ACCEPT
iptables -I INPUT 3 -m mark --mark 0x4800/0x4800 -p tcp --dport ${cfg.port} -j ACCEPT
iptables -I FORWARD 1 -m mark --mark 0x4800/0x4800 -p udp --dport 443 -j DROP
"""
        } else {
            """#!/bin/sh
$baseDir/stop.sh
if [ ! -x /tmp/xray ] && [ ! -f $baseDir/xray.gz ]; then echo "ERROR: xray missing"; exit 1; fi
if [ ! -f $baseDir/config.json ]; then echo "ERROR: config.json missing"; exit 1; fi
if [ ! -x /tmp/xray ]; then gzip -dc $baseDir/xray.gz > /tmp/xray; chmod +x /tmp/xray; fi
( while true; do GOMEMLIMIT=36MiB GOGC=30 /tmp/xray run -c $baseDir/config.json >/tmp/xray.log 2>&1; sleep 2; done ) </dev/null >/dev/null 2>&1 &
echo ${'$'}! > /tmp/xray_wd.pid
sleep 2
if command -v iptables >/dev/null 2>&1 && iptables -t nat -L PREROUTING >/dev/null 2>&1; then
    iptables -t nat -N XRAY_IOT
    for net in $bypassAll; do iptables -t nat -A XRAY_IOT -d "${'$'}net" -j RETURN; done
    iptables -t nat -A XRAY_IOT -p tcp -j REDIRECT --to-ports 12345
    iptables -t nat -I PREROUTING 1 -i $primaryIf -p udp --dport 53 -j REDIRECT --to-ports 1053
    iptables -t nat -I PREROUTING 2 -i $primaryIf -p tcp -j XRAY_IOT
    iptables -I INPUT 1 -i $primaryIf -p tcp --dport 12345 -j ACCEPT
    iptables -I INPUT 2 -i $primaryIf -p udp --dport 1053 -j ACCEPT
    iptables -I FORWARD 1 -i $primaryIf -p udp --dport 443 -j DROP
elif command -v nft >/dev/null 2>&1; then
    nft add table ip xray_panel
    nft add chain ip xray_panel prerouting '{ type nat hook prerouting priority dstnat - 10; policy accept; }'
    for net in $bypassAll; do nft add rule ip xray_panel prerouting ip daddr "${'$'}net" return; done
    nft add rule ip xray_panel prerouting iifname "$primaryIf" udp dport 53 redirect to :1053
    nft add rule ip xray_panel prerouting iifname "$primaryIf" tcp dport 1-65535 redirect to :12345
    nft add chain ip xray_panel forward '{ type filter hook forward priority 0; policy accept; }'
    nft add rule ip xray_panel forward iifname "$primaryIf" udp dport 443 drop
else
    echo "ERROR: не найден ни iptables, ни nft (nftables)"
    exit 1
fi
"""
        }

        SshClient.runCommand(cfg, "mkdir -p '$baseDir'")
        SshClient.uploadBytes(cfg, "$baseDir/stop.sh", stopScript.toByteArray())
        SshClient.uploadBytes(cfg, "$baseDir/start.sh", startScript.toByteArray())
        SshClient.runCommand(cfg, "chmod +x '$baseDir/start.sh' '$baseDir/stop.sh'")
    }

    suspend fun installXray(cfg: RouterConfig): String = withContext(Dispatchers.IO) {
        try {
            SshClient.runCommand(
                cfg,
                "if [ -f /jffs/xray/xray.gz ] && [ \"\$(df -k /jffs 2>/dev/null | awk 'NR==2{print \$4}')\" -lt 256 ]; then rm -f /jffs/xray/xray.gz; fi"
            )
        } catch (_: Exception) {}

        val status = probeRouter(cfg)
        val assetName = xrayAssetForArch(status.arch)
        var tag = ""
        try {
            val noRedir = VlessEngine.httpClient.newBuilder().followRedirects(false).build()
            noRedir.newCall(
                Request.Builder().url("https://github.com/XTLS/Xray-core/releases/latest")
                    .header("User-Agent", "Mozilla/5.0 RouterXrayPanel").build()
            ).execute().use { r ->
                val loc = r.header("Location") ?: ""
                val idx = loc.indexOf("/releases/tag/")
                if (idx >= 0) tag = loc.substring(idx + 14).substringBefore("?").substringBefore("#").trim()
            }
        } catch (_: Exception) {}
        val dlUrl = if (tag.isNotEmpty()) {
            "https://github.com/XTLS/Xray-core/releases/download/$tag/$assetName"
        } else {
            val relReq = Request.Builder()
                .url("https://api.github.com/repos/XTLS/Xray-core/releases/latest")
                .header("User-Agent", "router-xray-panel-android")
                .build()
            val relJson = VlessEngine.httpClient.newCall(relReq).execute().use { r ->
                if (!r.isSuccessful) throw RuntimeException("GitHub API HTTP ${r.code}")
                JSONObject(r.body?.string() ?: "{}")
            }
            tag = relJson.optString("tag_name", "latest")
            val assets = relJson.optJSONArray("assets") ?: JSONArray()
            var found = ""
            for (i in 0 until assets.length()) {
                val a = assets.getJSONObject(i)
                if (a.optString("name") == assetName) {
                    found = a.optString("browser_download_url")
                    break
                }
            }
            found
        }
        if (dlUrl.isEmpty()) throw RuntimeException("Файл $assetName не найден в релизе Xray")

        val zipBytes = VlessEngine.httpClient.newCall(Request.Builder().url(dlUrl).build()).execute().use { r ->
            if (!r.isSuccessful) throw RuntimeException("Ошибка скачивания Xray: HTTP ${r.code}")
            r.body?.bytes() ?: throw RuntimeException("Пустой архив Xray")
        }

        val gzBytes = ByteArrayOutputStream().use { out ->
            GZIPOutputStream(out).use { gz ->
                ZipInputStream(ByteArrayInputStream(zipBytes)).use { zis ->
                    var found = false
                    while (true) {
                        val entry = zis.nextEntry ?: break
                        if (entry.name == "xray") {
                            zis.copyTo(gz)
                            found = true
                            break
                        }
                    }
                    if (!found) throw RuntimeException("Бинарник xray не найден в архиве")
                }
            }
            out.toByteArray()
        }

        val baseDir = status.baseDir
        SshClient.runCommand(cfg, "mkdir -p '$baseDir'")
        try {
            SshClient.uploadBytes(cfg, "$baseDir/xray.gz", gzBytes, 120000)
        } catch (e: Exception) {
            try { SshClient.runCommand(cfg, "rm -f '$baseDir/xray.gz'") } catch (_: Exception) {}
            throw e
        }

        if (baseDir.startsWith("/tmp")) {
            SshClient.runCommand(cfg, "gzip -dc '$baseDir/xray.gz' > /tmp/xray && chmod +x /tmp/xray && rm -f '$baseDir/xray.gz'")
        } else {
            SshClient.runCommand(cfg, "gzip -t '$baseDir/xray.gz'")
        }
        val ifaces = matchingIfaces(status, cfg.wifiInterface)
        writeXrayScripts(cfg, status, ifaces, emptyList())
        "Xray $tag ($assetName) установлен в $baseDir!"
    }

    suspend fun deployServers(
        cfg: RouterConfig,
        primary: ServerNode,
        backups: List<ServerNode>,
        bypassRu: Boolean,
        customDomains: List<String>
    ): String {
        val status = probeRouter(cfg)
        val ifaces = matchingIfaces(status, cfg.wifiInterface)
        val jsonStr = VlessEngine.buildXrayConfig(primary, backups, bypassRu, customDomains)
        val hosts = (listOf(primary) + backups).map { it.address }.distinct()
        val ips = resolveIpv4s(hosts)
        writeXrayScripts(cfg, status, ifaces, ips)
        SshClient.uploadBytes(cfg, "${status.baseDir}/config.json", jsonStr.toByteArray())
        val out = SshClient.runCommand(
            cfg,
            "'${status.baseDir}/start.sh' && sleep 1 && (ps w 2>/dev/null | grep '[x]ray run' || echo 'XRAY_NOT_RUNNING')"
        )
        if (out.contains("XRAY_NOT_RUNNING")) throw RuntimeException("Xray не запустился:\n$out")
        return "Применено (${ifaces.joinToString(", ")})! Основной: ${primary.name}" +
            if (backups.isNotEmpty()) " | Резервов: ${backups.size}" else ""
    }

    suspend fun deployCustomJson(
        cfg: RouterConfig,
        rawJson: String,
        bypassRu: Boolean,
        customDomains: List<String>
    ): String {
        val cleaned = rawJson.trimStart('\uFEFF').trim()
        val parsed = JSONObject(cleaned)
        val outbounds = parsed.optJSONArray("outbounds") ?: throw RuntimeException("Нет поля outbounds в JSON")
        val proxyList = mutableListOf<JSONObject>()
        val hosts = mutableListOf<String>()

        for (i in 0 until outbounds.length()) {
            val ob = outbounds.getJSONObject(i)
            val proto = ob.optString("protocol", "").lowercase()
            if (proto in setOf("freedom", "blackhole", "dns", "loopback", "")) continue
            val settings = ob.optJSONObject("settings")
            if (settings != null) {
                if (settings.has("address")) hosts.add(settings.optString("address"))
                val vnext = settings.optJSONArray("vnext")
                if (vnext != null && vnext.length() > 0) {
                    val first = vnext.getJSONObject(0)
                    hosts.add(first.optString("address"))
                    if (proto == "vless") {
                        settings.remove("vnext")
                        settings.put("address", first.optString("address"))
                        settings.put("port", first.optInt("port", 443))
                        val user = first.optJSONArray("users")?.optJSONObject(0)
                        if (user != null) {
                            settings.put("id", user.optString("id"))
                            settings.put("encryption", user.optString("encryption", "none"))
                            val fl = user.optString("flow", "")
                            if (fl.isNotEmpty()) settings.put("flow", fl)
                        }
                    }
                }
            }
            ob.put("tag", "proxy-${proxyList.size + 1}")
            proxyList.add(ob)
        }
        if (proxyList.isEmpty()) throw RuntimeException("Не найдено прокси-серверов в outbounds")

        val finalOut = JSONArray()
        proxyList.forEach { finalOut.put(it) }
        finalOut.put(JSONObject().apply { put("tag", "direct"); put("protocol", "freedom") })

        val root = JSONObject().apply {
            put("log", JSONObject().apply { put("access", "none"); put("loglevel", "warning") })
            put("inbounds", VlessEngine.routerInboundsJson())
            put("outbounds", finalOut)
        }
        val rules = JSONArray()
        val directDoms = VlessEngine.buildDirectDomains(bypassRu, customDomains)
        if (directDoms.isNotEmpty()) {
            rules.put(JSONObject().apply {
                put("type", "field")
                put("inboundTag", JSONArray(listOf("tproxy-tcp")))
                put("domain", JSONArray(directDoms))
                put("outboundTag", "direct")
            })
        }
        if (proxyList.size > 1) {
            val costs = JSONArray()
            for (i in proxyList.indices) {
                costs.put(JSONObject().apply {
                    put("regexp", false)
                    put("match", "proxy-${i + 1}")
                    put("value", if (i == 0) 0.1 else i.toDouble())
                })
            }
            rules.put(JSONObject().apply {
                put("type", "field")
                put("inboundTag", JSONArray(listOf("tproxy-tcp", "dns-udp", "socks-local")))
                put("balancerTag", "vpn-balancer")
            })
            root.put("observatory", JSONObject().apply {
                put("subjectSelector", JSONArray(listOf("proxy-")))
                put("probeUrl", "https://www.gstatic.com/generate_204")
                put("probeInterval", "60s")
                put("enableConcurrency", false)
            })
            root.put("routing", JSONObject().apply {
                put("domainStrategy", "AsIs")
                put("balancers", JSONArray().apply {
                    put(JSONObject().apply {
                        put("tag", "vpn-balancer")
                        put("selector", JSONArray(listOf("proxy-")))
                        put("fallbackTag", "proxy-1")
                        put("strategy", JSONObject().apply {
                            put("type", "leastLoad")
                            put("settings", JSONObject().apply {
                                put("expected", 1); put("maxRTT", "2000ms"); put("tolerance", 0.1)
                                put("baselines", JSONArray(listOf("150ms", "500ms", "1200ms")))
                                put("costs", costs)
                            })
                        })
                    })
                })
                put("rules", rules)
            })
        } else {
            rules.put(JSONObject().apply {
                put("type", "field")
                put("inboundTag", JSONArray(listOf("tproxy-tcp", "dns-udp", "socks-local")))
                put("outboundTag", "proxy-1")
            })
            root.put("routing", JSONObject().apply { put("domainStrategy", "AsIs"); put("rules", rules) })
        }

        val status = probeRouter(cfg)
        val ifaces = matchingIfaces(status, cfg.wifiInterface)
        val ips = resolveIpv4s(hosts.distinct())
        writeXrayScripts(cfg, status, ifaces, ips)
        SshClient.uploadBytes(cfg, "${status.baseDir}/config.json", root.toString(2).toByteArray())
        val out = SshClient.runCommand(
            cfg,
            "'${status.baseDir}/start.sh' && sleep 1 && (ps w 2>/dev/null | grep '[x]ray run' || echo 'XRAY_NOT_RUNNING')"
        )
        if (out.contains("XRAY_NOT_RUNNING")) throw RuntimeException("Xray не запустился:\n$out")
        return "JSON-конфиг применён (${proxyList.size} серверов, ${ifaces.joinToString(", ")})!"
    }

    suspend fun startVpn(cfg: RouterConfig): String {
        val status = probeRouter(cfg)
        val out = SshClient.runCommand(
            cfg,
            "'${status.baseDir}/start.sh' && sleep 1 && (ps w 2>/dev/null | grep '[x]ray run' || echo 'XRAY_NOT_RUNNING')"
        )
        if (out.contains("XRAY_NOT_RUNNING")) throw RuntimeException("Не удалось запустить Xray:\n$out")
        return "VPN (Xray) запущен!"
    }

    suspend fun stopVpn(cfg: RouterConfig): String {
        val status = probeRouter(cfg)
        SshClient.runCommand(cfg, "'${status.baseDir}/stop.sh' 2>/dev/null || killall xray 2>/dev/null || true")
        return "VPN (Xray) остановлен."
    }

    suspend fun configureAutostart(cfg: RouterConfig, enable: Boolean): String {
        val status = probeRouter(cfg)
        val baseDir = status.baseDir
        return when {
            status.platform == "OpenWrt" -> {
                if (enable) {
                    val init = "#!/bin/sh /etc/rc.common\nSTART=99\nstart() {\n  '$baseDir/start.sh' &\n}\nstop() {\n  '$baseDir/stop.sh'\n}\n"
                    SshClient.uploadBytes(cfg, "/etc/init.d/xray-panel", init.toByteArray())
                    SshClient.runCommand(cfg, "chmod +x /etc/init.d/xray-panel && /etc/init.d/xray-panel enable")
                    "Автозапуск OpenWrt включён!"
                } else {
                    SshClient.runCommand(cfg, "/etc/init.d/xray-panel disable 2>/dev/null || true; rm -f /etc/init.d/xray-panel")
                    "Автозапуск отключён."
                }
            }
            status.platform.contains("Keenetic") -> {
                if (enable) {
                    val init = "#!/bin/sh\ncase \"\$1\" in\n  start) '$baseDir/start.sh' ;;\n  stop) '$baseDir/stop.sh' ;;\nesac\n"
                    SshClient.uploadBytes(cfg, "/opt/etc/init.d/S99xray-panel", init.toByteArray())
                    SshClient.runCommand(cfg, "chmod +x /opt/etc/init.d/S99xray-panel")
                    "Автозапуск Keenetic включён!"
                } else {
                    SshClient.runCommand(cfg, "rm -f /opt/etc/init.d/S99xray-panel")
                    "Автозапуск отключён."
                }
            }
            else -> {
                if (enable) {
                    SshClient.runCommand(
                        cfg,
                        "nvram set script_usbmount='$baseDir/start.sh' && nvram commit && mkdir -p /jffs/scripts && printf '#!/bin/sh\\nsleep 15\\n$baseDir/start.sh &\\n' > /jffs/scripts/services-start && chmod +x /jffs/scripts/services-start"
                    )
                    "Автозапуск ASUSWRT настроен (для стоковой прошивки нужна USB-флешка)."
                } else {
                    SshClient.runCommand(cfg, "nvram set script_usbmount='' && nvram commit && rm -f /jffs/scripts/services-start")
                    "Автозапуск отключён."
                }
            }
        }
    }

    suspend fun checkRouterIp(cfg: RouterConfig): String {
        val out = SshClient.runCommand(
            cfg,
            "V=$(curl -s --max-time 8 --socks5 127.0.0.1:10808 http://ip-api.com/json 2>/dev/null || true); W=$(curl -s --max-time 6 http://ip-api.com/json 2>/dev/null || true); echo \"VPN=\$V\"; echo \"WAN=\$W\""
        )
        var vpn = "—"
        var wan = "—"
        for (l in out.lines()) {
            if (l.startsWith("VPN=")) {
                try {
                    val j = JSONObject(l.removePrefix("VPN="))
                    vpn = "${j.optString("query")} (${j.optString("countryCode")})"
                } catch (_: Exception) {}
            } else if (l.startsWith("WAN=")) {
                try {
                    val j = JSONObject(l.removePrefix("WAN="))
                    wan = "${j.optString("query")} (${j.optString("countryCode")})"
                } catch (_: Exception) {}
            }
        }
        return "VPN IP: $vpn\nПрямой WAN: $wan"
    }

    suspend fun installZapret(cfg: RouterConfig): String = withContext(Dispatchers.IO) {
        val status = probeRouter(cfg)
        if (!status.nfqueueSupported) throw RuntimeException("В ядре роутера нет модуля NFQUEUE (xt_NFQUEUE)")
        val dir = zapretDirFor(status)
        val archDir = nfqwsArchDir(status.arch)

        var tag = ""
        try {
            val noRedir = VlessEngine.httpClient.newBuilder().followRedirects(false).build()
            noRedir.newCall(
                Request.Builder().url("https://github.com/bol-van/zapret/releases/latest")
                    .header("User-Agent", "Mozilla/5.0 RouterXrayPanel").build()
            ).execute().use { r ->
                val loc = r.header("Location") ?: ""
                val idx = loc.indexOf("/releases/tag/")
                if (idx >= 0) tag = loc.substring(idx + 14).substringBefore("?").substringBefore("#").trim()
            }
        } catch (_: Exception) {}
        val dlUrl = if (tag.isNotEmpty()) {
            "https://github.com/bol-van/zapret/releases/download/$tag/zapret-$tag-openwrt-embedded.tar.gz"
        } else {
            val relJson = VlessEngine.httpClient.newCall(
                Request.Builder().url("https://api.github.com/repos/bol-van/zapret/releases/latest")
                    .header("User-Agent", "router-xray-panel-android").build()
            ).execute().use { r -> JSONObject(r.body?.string() ?: "{}") }
            tag = relJson.optString("tag_name", "latest")
            val assets = relJson.optJSONArray("assets") ?: JSONArray()
            var found = ""
            for (i in 0 until assets.length()) {
                val a = assets.getJSONObject(i)
                if (a.optString("name").endsWith("openwrt-embedded.tar.gz")) {
                    found = a.optString("browser_download_url")
                    break
                }
            }
            found
        }
        if (dlUrl.isEmpty()) throw RuntimeException("openwrt-embedded.tar.gz не найден")

        val tgzBytes = VlessEngine.httpClient.newCall(Request.Builder().url(dlUrl).build()).execute().use {
            it.body?.bytes() ?: throw RuntimeException("Пустой архив Zapret")
        }

        val targetSuffix = "/binaries/$archDir/nfqws"
        var nfqwsBin = ByteArray(0)
        var tlsBin = ByteArray(0)
        var quicBin = ByteArray(0)

        TarArchiveInputStream(GZIPInputStream(ByteArrayInputStream(tgzBytes))).use { tis ->
            while (true) {
                val entry = tis.nextEntry ?: break
                val name = entry.name.replace('\\', '/')
                when {
                    name.endsWith(targetSuffix) -> nfqwsBin = tis.readBytes()
                    name.endsWith("/files/fake/tls_clienthello_www_google_com.bin") -> tlsBin = tis.readBytes()
                    name.endsWith("/files/fake/quic_initial_www_google_com.bin") -> quicBin = tis.readBytes()
                }
            }
        }
        if (nfqwsBin.isEmpty()) throw RuntimeException("nfqws ($archDir) не найден в архиве")

        SshClient.runCommand(cfg, "mkdir -p '$dir'")
        SshClient.uploadBytes(cfg, "$dir/nfqws", nfqwsBin)
        if (tlsBin.isNotEmpty()) SshClient.uploadBytes(cfg, "$dir/tls_clienthello_www_google_com.bin", tlsBin)
        if (quicBin.isNotEmpty()) SshClient.uploadBytes(cfg, "$dir/quic_initial_www_google_com.bin", quicBin)
        SshClient.runCommand(cfg, "chmod +x '$dir/nfqws'")
        val ramHint = if (dir.startsWith("/tmp/zapret")) " (в ОЗУ, т.к. мало места в /jffs)" else ""
        "Zapret $tag (nfqws, ${nfqwsBin.size / 1024} КБ) установлен в $dir$ramHint!"
    }

    suspend fun startZapret(cfg: RouterConfig, preset: String, customArgs: String): String {
        val status = probeRouter(cfg)
        val dir = zapretDirFor(status)
        val args = when (preset) {
            "multisplit" -> "--filter-tcp=80,443 --dpi-desync=multisplit --dpi-desync-split-seqovl=681 --dpi-desync-split-pos=1 --dpi-desync-split-seqovl-pattern=$dir/tls_clienthello_www_google_com.bin --new --filter-udp=443 --dpi-desync=fake --dpi-desync-repeats=6 --dpi-desync-fake-quic=$dir/quic_initial_www_google_com.bin --new --filter-udp=50000-50100 --filter-l7=discord,stun --dpi-desync=fake --dpi-desync-repeats=6"
            "fakedsplit" -> "--filter-tcp=80,443 --dpi-desync=fake,fakedsplit --dpi-desync-repeats=6 --dpi-desync-fooling=md5sig,badseq --dpi-desync-fake-tls=$dir/tls_clienthello_www_google_com.bin --new --filter-udp=443 --dpi-desync=fake --dpi-desync-repeats=11 --dpi-desync-fake-quic=$dir/quic_initial_www_google_com.bin --new --filter-udp=50000-50100 --filter-l7=discord,stun --dpi-desync=fake --dpi-desync-repeats=6"
            "custom" -> customArgs.trim().replace("{DIR}", dir).ifEmpty {
                "--filter-tcp=80,443 --dpi-desync=fake,multisplit --dpi-desync-repeats=6 --dpi-desync-fooling=badseq --dpi-desync-split-pos=1,sniext+1 --dpi-desync-fake-tls=$dir/tls_clienthello_www_google_com.bin --new --filter-udp=443 --dpi-desync=fake --dpi-desync-repeats=6 --dpi-desync-fake-quic=$dir/quic_initial_www_google_com.bin --new --filter-udp=50000-50100 --filter-l7=discord,stun --dpi-desync=fake --dpi-desync-repeats=6"
            }
            else -> "--filter-tcp=80,443 --dpi-desync=fake,multisplit --dpi-desync-repeats=6 --dpi-desync-fooling=badseq --dpi-desync-split-pos=1,sniext+1 --dpi-desync-fake-tls=$dir/tls_clienthello_www_google_com.bin --new --filter-udp=443 --dpi-desync=fake --dpi-desync-repeats=6 --dpi-desync-fake-quic=$dir/quic_initial_www_google_com.bin --new --filter-udp=50000-50100 --filter-l7=discord,stun --dpi-desync=fake --dpi-desync-repeats=6"
        }

        val detectWan = """
WAN_IF=$(ip route show default 2>/dev/null | awk '/default/ {for(i=1;i<=NF;i++) if(${'$'}i=="dev") {print ${'$'}(i+1); exit}}')
if [ -z "${'$'}WAN_IF" ] && command -v nvram >/dev/null 2>&1; then
    WAN_IF=$(nvram get wan0_pppoe_ifname 2>/dev/null)
    [ -z "${'$'}WAN_IF" ] && WAN_IF=$(nvram get wan0_ifname 2>/dev/null)
fi
""".trimIndent()

        val stopSh = """#!/bin/sh
killall nfqws 2>/dev/null || true
while iptables -t mangle -D POSTROUTING -j ZAPRET_OUT 2>/dev/null; do :; done
iptables -t mangle -F ZAPRET_OUT 2>/dev/null || true
iptables -t mangle -X ZAPRET_OUT 2>/dev/null || true
$detectWan
if [ -n "${'$'}WAN_IF" ]; then
    while iptables -D FORWARD -o "${'$'}WAN_IF" -p udp --dport 443 -j REJECT --reject-with icmp-port-unreachable 2>/dev/null; do :; done
fi
"""
        val startSh = """#!/bin/sh
$dir/stop.sh
if [ ! -x $dir/nfqws ]; then echo "ERROR: nfqws не найден в $dir — нажмите сначала 'Установить Zapret'"; exit 1; fi
modprobe nfnetlink_queue 2>/dev/null || true
modprobe xt_NFQUEUE 2>/dev/null || true
modprobe xt_connbytes 2>/dev/null || true
modprobe xt_multiport 2>/dev/null || true
$detectWan
if [ -z "${'$'}WAN_IF" ]; then echo "ERROR: не удалось определить WAN-интерфейс"; exit 1; fi
echo "WAN_IF=${'$'}WAN_IF"
$dir/nfqws --daemon --qnum=200 --dpi-desync-fwmark=0x40000000 $args >/tmp/zapret.log 2>&1
sleep 1
iptables -t mangle -N ZAPRET_OUT
iptables -t mangle -A ZAPRET_OUT -m mark --mark 0x40000000/0x40000000 -j RETURN
if ! iptables -t mangle -A ZAPRET_OUT -o "${'$'}WAN_IF" -p tcp -m multiport --dports 80,443 -m connbytes --connbytes-dir=original --connbytes-mode=packets --connbytes 1:9 -j NFQUEUE --queue-num 200 --queue-bypass 2>/dev/null; then
    if ! iptables -t mangle -A ZAPRET_OUT -o "${'$'}WAN_IF" -p tcp -m multiport --dports 80,443 -j NFQUEUE --queue-num 200 --queue-bypass 2>/dev/null; then
        iptables -t mangle -A ZAPRET_OUT -o "${'$'}WAN_IF" -p tcp --dport 443 -j NFQUEUE --queue-num 200 --queue-bypass
        iptables -t mangle -A ZAPRET_OUT -o "${'$'}WAN_IF" -p tcp --dport 80 -j NFQUEUE --queue-num 200 --queue-bypass
    fi
fi
iptables -t mangle -A ZAPRET_OUT -o "${'$'}WAN_IF" -p udp --dport 50000:50100 -m connbytes --connbytes-dir=original --connbytes-mode=packets --connbytes 1:6 -j NFQUEUE --queue-num 200 --queue-bypass 2>/dev/null || iptables -t mangle -A ZAPRET_OUT -o "${'$'}WAN_IF" -p udp --dport 50000:50100 -j NFQUEUE --queue-num 200 --queue-bypass 2>/dev/null || true
iptables -t mangle -I POSTROUTING 1 -j ZAPRET_OUT
iptables -I FORWARD 1 -o "${'$'}WAN_IF" -p udp --dport 443 -j REJECT --reject-with icmp-port-unreachable 2>/dev/null || iptables -I FORWARD 1 -o "${'$'}WAN_IF" -p udp --dport 443 -j DROP 2>/dev/null || true
"""
        SshClient.runCommand(cfg, "mkdir -p '$dir'")
        SshClient.uploadBytes(cfg, "$dir/stop.sh", stopSh.toByteArray())
        SshClient.uploadBytes(cfg, "$dir/start.sh", startSh.toByteArray())
        SshClient.runCommand(cfg, "chmod +x '$dir/start.sh' '$dir/stop.sh'")
        val out = SshClient.runCommand(
            cfg,
            "'$dir/start.sh' && sleep 1 && (ps w 2>/dev/null | grep '[n]fqws' || ps 2>/dev/null | grep '[n]fqws' || echo 'NFQWS_ERR') && echo '===RULES===' && iptables -t mangle -L ZAPRET_OUT -n -v 2>/dev/null | head -n 8 && echo '===HW===' && (nvram get ctf_disable 2>/dev/null; nvram get fc_disable 2>/dev/null) || true"
        )
        if (out.contains("NFQWS_ERR")) {
            val zlog = SshClient.runCommand(cfg, "cat /tmp/zapret.log 2>/dev/null || true")
            throw RuntimeException("nfqws не запустился:\n$out\n$zlog")
        }
        if (!out.contains("NFQUEUE")) {
            throw RuntimeException("nfqws запущен, но правила NFQUEUE не добавились!\n$out")
        }
        val wanLine = out.lines().firstOrNull { it.startsWith("WAN_IF=") } ?: ""
        val hwLines = out.substringAfter("===HW===", "").trim().lines().filter { it.isNotBlank() }
        val hwWarn = if (hwLines.any { it.trim() == "0" }) {
            "\n⚠️ На роутере включено аппаратное ускорение NAT (CTF/FlowCache). Если YouTube не открывается — отключите NAT Acceleration в настройках роутера (LAN → Switch Control)."
        } else ""
        return "Zapret запущен на ВСЮ сеть ($preset, $wanLine)!$hwWarn"
    }

    suspend fun stopZapret(cfg: RouterConfig): String {
        val status = probeRouter(cfg)
        val dir = zapretDirFor(status)
        SshClient.runCommand(cfg, "'$dir/stop.sh' 2>/dev/null || /jffs/zapret/stop.sh 2>/dev/null || /tmp/zapret-panel/stop.sh 2>/dev/null || killall nfqws 2>/dev/null || true")
        return "Zapret остановлен."
    }

    suspend fun diagnoseRouter(cfg: RouterConfig): DiagReport {
        val status = probeRouter(cfg)
        val cmd = """
RAM_TOTAL=$(free 2>/dev/null | awk '/Mem:/ {print int($2/1024)}')
RAM_FREE=$(free 2>/dev/null | awk '/-\/\+ buffers\/cache:/ {print int($4/1024)}')
[ -z "${'$'}RAM_FREE" ] && RAM_FREE=$(free 2>/dev/null | awk '/Mem:/ {print int($4/1024)}')
JFFS_FREE=$(df -m /jffs 2>/dev/null | awk 'NR==2{print int($4)}')
WD_RUN=$([ -f /tmp/xray_wd.pid ] && kill -0 $(cat /tmp/xray_wd.pid) 2>/dev/null && echo 1 || echo 0)
EBT_CNT=$(ebtables -t broute -L 2>/dev/null | grep -c '0x4800' || echo 0)
NAT_CNT=$(iptables -t nat -L PREROUTING -n 2>/dev/null | grep -c '0x4800' || echo 0)
EBT_PKTS=$(ebtables -t broute -L --Lc 2>/dev/null | grep '0x4800' | awk -F'pcnt = ' '{sum += $2} END {print int(sum)}')
OOM_CNT=$(dmesg 2>/dev/null | grep -ciE 'out of memory|killed process.*xray' || echo 0)
echo "RAM_TOTAL=${'$'}{RAM_TOTAL:-0}"
echo "RAM_FREE=${'$'}{RAM_FREE:-0}"
echo "JFFS_FREE=${'$'}{JFFS_FREE:-999}"
echo "WD_RUN=${'$'}{WD_RUN:-0}"
echo "EBT_CNT=${'$'}{EBT_CNT:-0}"
echo "NAT_CNT=${'$'}{NAT_CNT:-0}"
echo "EBT_PKTS=${'$'}{EBT_PKTS:-0}"
echo "OOM_CNT=${'$'}{OOM_CNT:-0}"
echo "===XRAY_LOG==="
tail -n 25 /tmp/xray.log 2>/dev/null || echo "(пусто)"
echo "===ZAPRET_LOG==="
tail -n 15 /tmp/zapret.log 2>/dev/null || echo "(пусто)"
echo "===OOM_LOG==="
dmesg 2>/dev/null | grep -iE 'out of memory|killed process|oom' | tail -n 10 || echo "(OOM нет)"
        """.trimIndent()
        val out = SshClient.runCommand(cfg, cmd)
        var ramTotal = 0L; var ramFree = 0L; var jffsFree = 999L
        var wdRun = false; var ebtCnt = 0L; var natCnt = 0L; var ebtPkts = 0L; var oomCnt = 0L
        val xLog = StringBuilder(); val zLog = StringBuilder(); val oLog = StringBuilder()
        var sec = ""
        for (line in out.lines()) {
            val t = line.trim()
            when (t) {
                "===XRAY_LOG===" -> { sec = "x"; continue }
                "===ZAPRET_LOG===" -> { sec = "z"; continue }
                "===OOM_LOG===" -> { sec = "o"; continue }
            }
            when (sec) {
                "x" -> xLog.appendLine(line)
                "z" -> zLog.appendLine(line)
                "o" -> oLog.appendLine(line)
                else -> when {
                    t.startsWith("RAM_TOTAL=") -> ramTotal = t.removePrefix("RAM_TOTAL=").toLongOrNull() ?: 0
                    t.startsWith("RAM_FREE=") -> ramFree = t.removePrefix("RAM_FREE=").toLongOrNull() ?: 0
                    t.startsWith("JFFS_FREE=") -> jffsFree = t.removePrefix("JFFS_FREE=").toLongOrNull() ?: 999
                    t.startsWith("WD_RUN=") -> wdRun = t.endsWith("=1")
                    t.startsWith("EBT_CNT=") -> ebtCnt = t.removePrefix("EBT_CNT=").toLongOrNull() ?: 0
                    t.startsWith("NAT_CNT=") -> natCnt = t.removePrefix("NAT_CNT=").toLongOrNull() ?: 0
                    t.startsWith("EBT_PKTS=") -> ebtPkts = t.removePrefix("EBT_PKTS=").toLongOrNull() ?: 0
                    t.startsWith("OOM_CNT=") -> oomCnt = t.removePrefix("OOM_CNT=").toLongOrNull() ?: 0
                }
            }
        }
        val issues = mutableListOf<DiagIssue>()
        if (!status.xrayRunning && natCnt > 0) {
            issues.add(DiagIssue("err", "Xray остановлен, но правила NAT активны", "Из-за этого на целевом Wi-Fi нет интернета.", "reset_rules", "Вернуть интернет"))
        }
        if (oomCnt > 0 || (ramTotal > 0 && ramFree < 32)) {
            issues.add(DiagIssue(if (oomCnt > 0) "err" else "warn", "Мало ОЗУ (${ramFree} МБ, OOM: $oomCnt)", "Ядро Linux может убивать Xray при нагрузке.", "clean_ram_restart", "Очистить ОЗУ + рестарт"))
        }
        if (natCnt > 2 || ebtCnt > 2) {
            issues.add(DiagIssue("warn", "Дубли правил файрвола ($ebtCnt / $natCnt)", "Очистите дубли в 1 клик.", "dedup_restart", "Очистить дубли"))
        }
        if (status.platform == "ASUSWRT" && jffsFree < 2) {
            issues.add(DiagIssue("err", "Память /jffs переполнена ($jffsFree МБ)", "Удалите лишний /jffs/xray/xray.gz.", "clean_jffs", "Очистить /jffs"))
        }
        if (issues.isEmpty()) {
            issues.add(DiagIssue("ok", "Всё работает стабильно", "Xray активен, свободно $ramFree МБ ОЗУ, $ebtPkts пакетов."))
        }
        return DiagReport(
            platform = status.platform, arch = status.arch,
            ramFreeMb = ramFree, ramTotalMb = ramTotal, jffsFreeMb = jffsFree,
            xrayRunning = status.xrayRunning, watchdogRunning = wdRun, zapretRunning = status.zapretRunning,
            oomCount = oomCnt, ebtRules = ebtCnt, natRules = natCnt, ebtPackets = ebtPkts,
            issues = issues, xrayLog = xLog.toString().trim(), zapretLog = zLog.toString().trim(), oomLog = oLog.toString().trim()
        )
    }

    suspend fun runAutoFix(cfg: RouterConfig, action: String): String {
        val status = probeRouter(cfg)
        val baseDir = status.baseDir
        return when (action) {
            "reset_rules" -> {
                SshClient.runCommand(
                    cfg,
                    "if [ -f /tmp/xray_wd.pid ]; then kill \$(cat /tmp/xray_wd.pid) 2>/dev/null || true; rm -f /tmp/xray_wd.pid; fi; killall xray 2>/dev/null || true; for IF in wl0 wl0.1 wl0.2 wl0.3 wl0.4 wl1 wl1.1 wl1.2 wl1.3 wl1.4; do while ebtables -t broute -D BROUTING -i \"\$IF\" -p IPv4 -j mark --mark-or 0x4800 --mark-target ACCEPT 2>/dev/null; do :; done; done; while iptables -t nat -D PREROUTING -m mark --mark 0x4800/0x4800 -p udp --dport 53 -j REDIRECT --to-ports 1053 2>/dev/null; do :; done; while iptables -t nat -D PREROUTING -m mark --mark 0x4800/0x4800 -p tcp -j XRAY_IOT 2>/dev/null; do :; done; iptables -t nat -F XRAY_IOT 2>/dev/null || true; iptables -t nat -X XRAY_IOT 2>/dev/null || true"
                )
                "Правила сброшены — обычный интернет восстановлен!"
            }
            "clean_ram_restart" -> {
                SshClient.runCommand(cfg, "rm -f /tmp/xray-panel/xray.gz /tmp/xray.log; sync; echo 3 > /proc/sys/vm/drop_caches 2>/dev/null || true; '$baseDir/start.sh'")
                "ОЗУ очищено, Xray перезапущен!"
            }
            "dedup_restart" -> {
                SshClient.runCommand(cfg, "'$baseDir/stop.sh' 2>/dev/null || true; '$baseDir/start.sh'")
                "Дубли очищены, Xray перезапущен!"
            }
            "clean_jffs" -> {
                SshClient.runCommand(cfg, "rm -f /jffs/xray/xray.gz")
                "/jffs/xray/xray.gz удалён!"
            }
            else -> "Неизвестный фикс"
        }
    }

    private fun mtgDirFor(status: RouterStatus): String = when {
        status.baseDir.startsWith("/tmp/mnt/") -> status.baseDir.removeSuffix("/xray") + "/mtg"
        status.baseDir.startsWith("/tmp/") -> "/tmp/mtg-panel"
        status.platform.equals("OpenWrt", ignoreCase = true) -> "/etc/mtg-panel"
        status.platform.contains("Keenetic", ignoreCase = true) -> "/opt/etc/mtg-panel"
        status.platform.equals("Padavan", ignoreCase = true) -> "/etc/storage/mtg-panel"
        status.platform.contains("MiWiFi", ignoreCase = true) -> "/data/mtg-panel"
        status.platform.contains("Linux", ignoreCase = true) -> "/opt/mtg-panel"
        else -> "/jffs/mtg"
    }

    private fun mtgArchSuffix(arch: String): String = when (arch.trim()) {
        "armv7l", "armv7", "arm" -> "linux-armv7"
        "aarch64", "arm64" -> "linux-arm64"
        "mipsel", "mipsle" -> "linux-mipsle"
        "mips" -> "linux-mips"
        "x86_64", "amd64" -> "linux-amd64"
        else -> throw RuntimeException("Неподдерживаемая архитектура для MTProto: $arch")
    }

    suspend fun enableTelegramAllNetwork(cfg: RouterConfig, enable: Boolean): String {
        val status = probeRouter(cfg)
        if (!enable) {
            SshClient.runCommand(
                cfg,
                "while iptables -t nat -D PREROUTING -p tcp -j XRAY_TG_ALL 2>/dev/null; do :; done; iptables -t nat -F XRAY_TG_ALL 2>/dev/null || true; iptables -t nat -X XRAY_TG_ALL 2>/dev/null || true"
            )
            return "Telegram на всю сеть (через Xray) выключен."
        }
        if (!status.xrayRunning) {
            throw RuntimeException("Сначала запустите Xray VPN (вкладка Роутер), чтобы Telegram на всю сеть мог идти через туннель.")
        }
        val cidrs = listOf(
            "91.108.4.0/22", "91.108.8.0/22", "91.108.12.0/22", "91.108.16.0/22",
            "91.108.20.0/22", "91.108.56.0/22", "149.154.160.0/20",
            "91.105.192.0/23", "95.161.76.0/24", "185.76.151.0/24"
        )
        val rules = cidrs.joinToString("\n") {
            "iptables -t nat -A XRAY_TG_ALL -d $it -p tcp -j REDIRECT --to-ports 12345"
        }
        val cmd = """
while iptables -t nat -D PREROUTING -p tcp -j XRAY_TG_ALL 2>/dev/null; do :; done
iptables -t nat -F XRAY_TG_ALL 2>/dev/null || true
iptables -t nat -X XRAY_TG_ALL 2>/dev/null || true
iptables -t nat -N XRAY_TG_ALL
$rules
iptables -t nat -I PREROUTING 1 -p tcp -j XRAY_TG_ALL
iptables -C INPUT -p tcp --dport 12345 -j ACCEPT 2>/dev/null || iptables -I INPUT 1 -p tcp --dport 12345 -j ACCEPT 2>/dev/null || true
        """.trimIndent()
        SshClient.runCommand(cfg, cmd)
        return "✈️ Telegram включён на ВСЮ сеть дома! Работает на всех телефонах и ПК без настройки прокси."
    }

    suspend fun installMtg(cfg: RouterConfig): String = withContext(Dispatchers.IO) {
        val status = probeRouter(cfg)
        val dir = mtgDirFor(status)
        val archSuffix = mtgArchSuffix(status.arch)

        var tag = "v2.3.0"
        try {
            val noRedir = VlessEngine.httpClient.newBuilder().followRedirects(false).build()
            noRedir.newCall(
                Request.Builder().url("https://github.com/9seconds/mtg/releases/latest")
                    .header("User-Agent", "Mozilla/5.0 RouterXrayPanel").build()
            ).execute().use { r ->
                val loc = r.header("Location") ?: ""
                val idx = loc.indexOf("/releases/tag/")
                if (idx >= 0) {
                    val t = loc.substring(idx + 14).substringBefore("?").substringBefore("#").trim()
                    if (t.isNotEmpty()) tag = t
                }
            }
        } catch (_: Exception) {}

        val ver = tag.removePrefix("v")
        val dlUrl = "https://github.com/9seconds/mtg/releases/download/$tag/mtg-$ver-$archSuffix.tar.gz"
        val tgzBytes = VlessEngine.httpClient.newCall(Request.Builder().url(dlUrl).build()).execute().use {
            if (!it.isSuccessful) throw RuntimeException("Ошибка скачивания mtg: HTTP ${it.code}")
            it.body?.bytes() ?: throw RuntimeException("Пустой архив mtg")
        }

        var mtgBin = ByteArray(0)
        TarArchiveInputStream(GZIPInputStream(ByteArrayInputStream(tgzBytes))).use { tis ->
            while (true) {
                val entry = tis.nextEntry ?: break
                val name = entry.name.replace('\\', '/')
                if (name == "mtg" || name.endsWith("/mtg")) {
                    mtgBin = tis.readBytes()
                    break
                }
            }
        }
        if (mtgBin.isEmpty()) throw RuntimeException("Бинарник mtg не найден в архиве")

        SshClient.runCommand(cfg, "mkdir -p '$dir'")
        SshClient.uploadBytes(cfg, "$dir/mtg", mtgBin)
        SshClient.runCommand(cfg, "chmod +x '$dir/mtg'")
        val ramHint = if (dir.startsWith("/tmp/mtg")) " (в ОЗУ)" else ""
        "MTProto mtg $tag (${mtgBin.size / 1024} КБ) установлен в $dir$ramHint!"
    }

    suspend fun startMtg(cfg: RouterConfig, port: Int, domain: String, useXraySocks: Boolean): Pair<String, String> {
        val status = probeRouter(cfg)
        val dir = mtgDirFor(status)
        val p = if (port in 1..65535) port else 4433
        val cleanDom = domain.trim().filter { it.isLetterOrDigit() || it == '.' || it == '-' }.ifEmpty { "google.com" }
        val socksFlag = if (useXraySocks) " -s socks5://127.0.0.1:10808" else ""

        val stopSh = """#!/bin/sh
killall mtg 2>/dev/null || true
while iptables -D INPUT -p tcp --dport $p -j ACCEPT 2>/dev/null; do :; done
"""
        val startSh = """#!/bin/sh
$dir/stop.sh
if [ ! -x $dir/mtg ]; then echo "ERROR: mtg не найден — нажмите сначала 'Установить MTProto'"; exit 1; fi
if [ ! -s $dir/secret.txt ]; then
    $dir/mtg generate-secret --hex $cleanDom > $dir/secret.txt 2>/dev/null
fi
SECRET=$(cat $dir/secret.txt | tr -d '\r\n ')
if [ -z "${'$'}SECRET" ]; then echo "ERROR: не удалось создать секрет mtg"; exit 1; fi
iptables -I INPUT 1 -p tcp --dport $p -j ACCEPT 2>/dev/null || true
GOMEMLIMIT=20MiB GOGC=30 $dir/mtg simple-run 0.0.0.0:$p "${'$'}SECRET" -i only-ipv4 -c 256 -a 512KB$socksFlag >/tmp/mtg.log 2>&1 &
sleep 1
echo "SECRET=${'$'}SECRET"
"""
        SshClient.runCommand(cfg, "mkdir -p '$dir'")
        SshClient.uploadBytes(cfg, "$dir/stop.sh", stopSh.toByteArray())
        SshClient.uploadBytes(cfg, "$dir/start.sh", startSh.toByteArray())
        SshClient.runCommand(cfg, "chmod +x '$dir/start.sh' '$dir/stop.sh'")
        val out = SshClient.runCommand(
            cfg,
            "'$dir/start.sh' && sleep 1 && (ps w 2>/dev/null | grep '[m]tg simple-run' || ps 2>/dev/null | grep '[m]tg simple-run' || echo 'MTG_ERR')"
        )
        if (out.contains("MTG_ERR")) {
            val log = SshClient.runCommand(cfg, "cat /tmp/mtg.log 2>/dev/null || true")
            throw RuntimeException("MTProto (mtg) не запустился:\n$out\n$log")
        }
        val secret = out.lines().firstOrNull { it.trim().startsWith("SECRET=") }?.trim()?.removePrefix("SECRET=") ?: ""
        val tgLink = "tg://proxy?server=${cfg.host.trim()}&port=$p&secret=$secret"
        val msg = "MTProto-прокси запущен на ${cfg.host.trim()}:$p" + if (useXraySocks) " (через Xray SOCKS5)!" else " (напрямую)!"
        return msg to tgLink
    }

    suspend fun stopMtg(cfg: RouterConfig): String {
        val status = probeRouter(cfg)
        val dir = mtgDirFor(status)
        SshClient.runCommand(cfg, "'$dir/stop.sh' 2>/dev/null || /jffs/mtg/stop.sh 2>/dev/null || /tmp/mtg-panel/stop.sh 2>/dev/null || killall mtg 2>/dev/null || true")
        return "MTProto-прокси остановлен."
    }

    suspend fun collectFullDebugLogs(cfg: RouterConfig): String {
        val cmd = """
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
        """.trimIndent()
        return SshClient.runCommand(cfg, cmd)
    }

    suspend fun pushSyncToRouter(state: AppState): String {
        val status = probeRouter(state.router)
        val baseDir = status.baseDir
        val j = JSONObject()
        val sa = JSONArray()
        for (s in state.subscriptions) {
            sa.put(JSONObject().apply {
                put("id", s.id); put("name", s.name); put("url", s.url); put("server_count", s.serverCount)
            })
        }
        j.put("subscriptions", sa)
        val va = JSONArray()
        for (s in state.servers) {
            va.put(JSONObject().apply {
                put("id", s.id); put("name", s.name); put("raw_uri", s.rawUri); put("source_id", s.sourceId)
                put("uuid", s.uuid); put("address", s.address); put("port", s.port); put("flow", s.flow)
                put("encryption", s.encryption); put("security", s.security); put("network", s.network)
                put("sni", s.sni); put("fp", s.fp); put("pbk", s.pbk); put("sid", s.sid); put("spx", s.spx)
                put("path", s.path); put("host_header", s.hostHeader); put("service_name", s.serviceName)
            })
        }
        j.put("servers", va)
        j.put("primary_server_id", state.primaryServerId ?: JSONObject.NULL)
        j.put("backup_server_ids", JSONArray(state.backupServerIds))
        j.put("bypass_ru_default", state.bypassRuDefault)
        j.put("custom_direct_domains", JSONArray(state.customDirectDomains))
        SshClient.runCommand(state.router, "mkdir -p '$baseDir'")
        SshClient.uploadBytes(state.router, "$baseDir/panel_sync.json", j.toString().toByteArray())
        return "Подписки и серверы сохранены на роутер!"
    }

    suspend fun pullSyncFromRouter(current: AppState): Pair<AppState, String> {
        val status = probeRouter(current.router)
        val baseDir = status.baseDir
        val out = SshClient.runCommand(
            current.router,
            "if [ -f '$baseDir/panel_sync.json' ]; then echo 'MODE=SYNC'; cat '$baseDir/panel_sync.json'; elif [ -f '$baseDir/config.json' ]; then echo 'MODE=CONFIG'; cat '$baseDir/config.json'; else echo 'MODE=NONE'; fi"
        )
        val lines = out.lines()
        val mode = lines.firstOrNull()?.trim() ?: "MODE=NONE"
        val body = lines.drop(1).joinToString("\n").trim()

        if (mode == "MODE=SYNC" && body.isNotEmpty()) {
            val j = JSONObject(body)
            val subs = mutableListOf<SubscriptionItem>()
            val sa = j.optJSONArray("subscriptions") ?: JSONArray()
            for (i in 0 until sa.length()) {
                val o = sa.getJSONObject(i)
                subs.add(
                    SubscriptionItem(
                        id = o.optString("id"),
                        name = o.optString("name"),
                        url = o.optString("url"),
                        serverCount = o.optInt("server_count", o.optInt("serverCount", 0))
                    )
                )
            }
            val srvs = mutableListOf<ServerNode>()
            val va = j.optJSONArray("servers") ?: JSONArray()
            for (i in 0 until va.length()) {
                val o = va.getJSONObject(i)
                srvs.add(
                    ServerNode(
                        id = o.optString("id"),
                        name = o.optString("name"),
                        rawUri = o.optString("raw_uri", o.optString("rawUri", "")),
                        sourceId = o.optString("source_id", o.optString("sourceId", "manual")),
                        uuid = o.optString("uuid"),
                        address = o.optString("address"),
                        port = o.optInt("port", 443),
                        flow = o.optString("flow", ""),
                        encryption = o.optString("encryption", "none"),
                        security = o.optString("security", "none"),
                        network = o.optString("network", "tcp"),
                        sni = o.optString("sni", ""),
                        fp = o.optString("fp", "chrome"),
                        pbk = o.optString("pbk", ""),
                        sid = o.optString("sid", ""),
                        spx = o.optString("spx", ""),
                        path = o.optString("path", "/"),
                        hostHeader = o.optString("host_header", o.optString("hostHeader", "")),
                        serviceName = o.optString("service_name", o.optString("serviceName", ""))
                    )
                )
            }
            val backups = mutableListOf<String>()
            val ba = j.optJSONArray("backup_server_ids") ?: JSONArray()
            for (i in 0 until ba.length()) backups.add(ba.getString(i))
            val doms = mutableListOf<String>()
            val da = j.optJSONArray("custom_direct_domains") ?: JSONArray()
            for (i in 0 until da.length()) doms.add(da.getString(i))
            val prim = if (j.isNull("primary_server_id")) null else j.optString("primary_server_id").ifEmpty { null }

            val next = current.copy(
                subscriptions = subs,
                servers = srvs,
                primaryServerId = prim,
                backupServerIds = backups,
                bypassRuDefault = j.optBoolean("bypass_ru_default", current.bypassRuDefault),
                customDirectDomains = doms
            )
            return next to "Подтянуто с роутера: ${subs.size} подписок, ${srvs.size} серверов!"
        }

        if (mode == "MODE=CONFIG" && body.isNotEmpty()) {
            val j = JSONObject(body)
            val obs = j.optJSONArray("outbounds") ?: JSONArray()
            val srvs = mutableListOf<ServerNode>()
            for (i in 0 until obs.length()) {
                val ob = obs.getJSONObject(i)
                if (!ob.optString("protocol").equals("vless", ignoreCase = true)) continue
                val set = ob.optJSONObject("settings") ?: continue
                val addr = set.optString("address")
                val port = set.optInt("port", 443)
                val uuid = set.optString("id")
                if (addr.isEmpty() || uuid.isEmpty()) continue
                val st = ob.optJSONObject("streamSettings")
                val rset = st?.optJSONObject("realitySettings")
                val tset = st?.optJSONObject("tlsSettings")
                val tag = ob.optString("tag", "router-vless")
                srvs.add(
                    ServerNode(
                        id = java.util.UUID.randomUUID().toString().replace("-", ""),
                        name = "Роутер #${srvs.size + 1}: $tag ($addr)",
                        rawUri = "",
                        sourceId = "router",
                        uuid = uuid,
                        address = addr,
                        port = port,
                        flow = set.optString("flow", ""),
                        encryption = set.optString("encryption", "none"),
                        security = st?.optString("security", "none") ?: "none",
                        network = st?.optString("network", "tcp") ?: "tcp",
                        sni = rset?.optString("serverName", "")?.ifEmpty { tset?.optString("serverName", "") ?: "" } ?: "",
                        fp = rset?.optString("fingerprint", "chrome") ?: "chrome",
                        pbk = rset?.optString("publicKey", "") ?: "",
                        sid = rset?.optString("shortId", "") ?: "",
                        spx = rset?.optString("spiderX", "") ?: "",
                        path = "/",
                        hostHeader = "",
                        serviceName = ""
                    )
                )
            }
            if (srvs.isNotEmpty()) {
                val next = current.copy(
                    servers = srvs,
                    primaryServerId = srvs.first().id,
                    backupServerIds = srvs.drop(1).map { it.id }
                )
                return next to "Импортировано ${srvs.size} подключений из config.json роутера!"
            }
        }
        return current to "На роутере не найдено сохранённых подписок или config.json."
    }
}
