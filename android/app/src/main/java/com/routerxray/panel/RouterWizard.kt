package com.routerxray.panel

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.OkHttpClient
import okhttp3.Request
import java.net.InetSocketAddress
import java.net.Socket
import java.util.concurrent.TimeUnit

data class RouterWizardResult(
    val host: String,
    val brand: String,
    val supportLevel: String, // "supported", "firmware_needed", "unsupported"
    val sshOpen: Boolean,
    val summary: String,
    val steps: List<String>,
    val adminUrl: String,
    val firmwareUrl: String? = null
)

object RouterWizard {
    private fun checkTcpPort(host: String, port: Int, timeoutMs: Int = 2000): Boolean {
        return try {
            val wifi = SshClient.findWifiNetwork()
            val sock = wifi?.socketFactory?.createSocket() ?: Socket()
            sock.use { s ->
                s.connect(InetSocketAddress(host, port), timeoutMs)
                true
            }
        } catch (_: Exception) {
            false
        }
    }

    private fun probeHttpFingerprint(host: String): String {
        return try {
            val b = OkHttpClient.Builder()
                .connectTimeout(3, TimeUnit.SECONDS)
                .readTimeout(4, TimeUnit.SECONDS)
                .followRedirects(true)
            SshClient.findWifiNetwork()?.let { b.socketFactory(it.socketFactory) }
            val client = b.build()
            val req = Request.Builder()
                .url("http://$host/")
                .header("User-Agent", "Mozilla/5.0 RouterXrayPanel")
                .build()
            client.newCall(req).execute().use { resp ->
                val srv = resp.header("Server") ?: ""
                val loc = resp.request.url.toString()
                val auth = resp.header("WWW-Authenticate") ?: ""
                val body = resp.body?.string()?.take(6000) ?: ""
                "$srv\n$loc\n$auth\n$body".lowercase()
            }
        } catch (_: Exception) {
            ""
        }
    }

    suspend fun detect(cfg: RouterConfig): RouterWizardResult = withContext(Dispatchers.IO) {
        val rawHost = cfg.host.trim()
        val host = if (rawHost.isBlank() || rawHost == "router.asus.com" || rawHost == "my.keenetic.net") {
            SshClient.detectWifiGateway() ?: rawHost.ifBlank { "192.168.1.1" }
        } else {
            rawHost
        }
        val sshOpen = checkTcpPort(host, cfg.port)
        val fp = probeHttpFingerprint(host)
        val adminUrl = "http://$host/"

        when {
            fp.contains("asus") || fp.contains("main_login.asp") || fp.contains("asuswrt") -> RouterWizardResult(
                host = host,
                brand = "ASUS (ASUSWRT / Merlin)",
                supportLevel = "supported",
                sshOpen = sshOpen,
                summary = if (sshOpen) "Роутер полностью поддерживается и SSH уже открыт! Введите логин/пароль и нажмите «Проверить»."
                else "Роутер ASUS полностью поддерживается, нужно только включить SSH в админке.",
                steps = listOf(
                    "Откройте админку роутера ($adminUrl) и войдите под логином администратора.",
                    "Перейдите: Администрирование -> Система -> Служба -> Включить SSH = «Только LAN» (порт 22).",
                    "Нажмите «Применить» внизу страницы, затем вернитесь сюда и нажмите «Проверить»."
                ),
                adminUrl = adminUrl
            )

            fp.contains("openwrt") || fp.contains("immortalwrt") || fp.contains("gl.inet") || fp.contains("gl-inet") ||
                (fp.contains("luci") && !fp.contains("xiaoqiang") && !fp.contains("miwifi")) -> RouterWizardResult(
                host = host,
                brand = if (fp.contains("gl.inet") || fp.contains("gl-inet")) "GL.iNet (OpenWrt)" else "OpenWrt / ImmortalWrt",
                supportLevel = "supported",
                sshOpen = sshOpen,
                summary = "Полностью поддерживается (iptables и nftables/fw4). Обычно логин — root.",
                steps = listOf(
                    "Укажите логин root и пароль от веб-интерфейса LuCI.",
                    "Если SSH закрыт: откройте $adminUrl -> System -> Administration -> SSH Access (Interface: lan, Port: 22).",
                    "Нажмите «Проверить» и выберите интерфейс br-lan или Wi-Fi."
                ),
                adminUrl = adminUrl
            )

            fp.contains("padavan") || fp.contains("rt-n56u") -> RouterWizardResult(
                host = host,
                brand = "Padavan",
                supportLevel = "supported",
                sshOpen = sshOpen,
                summary = "Прошивка Padavan полностью поддерживается (/etc/storage/xray-panel).",
                steps = listOf(
                    "Откройте $adminUrl -> Администрирование -> Сервисы -> Включить SSH-сервер = Да.",
                    "Введите логин (обычно admin) и пароль роутера, затем нажмите «Проверить»."
                ),
                adminUrl = adminUrl
            )

            fp.contains("keenetic") || fp.contains("ndm") -> RouterWizardResult(
                host = host,
                brand = "Keenetic",
                supportLevel = if (sshOpen) "supported" else "firmware_needed",
                sshOpen = sshOpen,
                summary = "Keenetic поддерживается при установленном пакете OPKG (Entware).",
                steps = listOf(
                    "Откройте $adminUrl -> Общие настройки -> Изменить набор компонентов -> установите «Поддержка открытых пакетов (OPKG)».",
                    "Подключите USB-флешку (или встроенную память на Ultra/Peak) и включите Entware (порт SSH 222 или 22).",
                    "Укажите порт SSH Entware (обычно 222), логин root и пароль, затем нажмите «Проверить»."
                ),
                adminUrl = adminUrl
            )

            fp.contains("xiaoqiang") || fp.contains("miwifi") || fp.contains("mi router") -> RouterWizardResult(
                host = host,
                brand = "Xiaomi MiWiFi",
                supportLevel = if (sshOpen) "supported" else "firmware_needed",
                sshOpen = sshOpen,
                summary = if (sshOpen) "SSH уже открыт! Роутер Xiaomi MiWiFi поддерживается напрямую (/data/xray-panel)."
                else "На стоковом Xiaomi MiWiFi SSH закрыт по умолчанию. Нужен открытый SSH или перепрошивка на OpenWrt.",
                steps = listOf(
                    "Для моделей с поддержкой OpenWrt (AX3000T, AX3600, AX6000, 4A Gigabit) откройте OpenWrt Firmware Selector и проверьте точную ревизию.",
                    "Либо откройте SSH на стоковой прошивке (через xmir-patcher на ПК по кабелю), после чего наша панель сразу подключится к /data/xray-panel.",
                    "Важно: прошивку выполняйте строго по кабелю и под точную ревизию устройства."
                ),
                adminUrl = adminUrl,
                firmwareUrl = "https://firmware-selector.openwrt.org/"
            )

            fp.contains("huawei") || fp.contains("hilink") || fp.contains("echolife") || fp.contains("honor") -> RouterWizardResult(
                host = host,
                brand = "Huawei / Honor (HiLink / HarmonyOS)",
                supportLevel = "unsupported",
                sshOpen = sshOpen,
                summary = "Заводская прошивка Huawei закрыта: нет SSH и нет возможности запускать Xray / Zapret.",
                steps = listOf(
                    "Для современных Huawei (AX2, AX3, AX3 Pro, WS5200, WS7100/7200, BE3) прошивка OpenWrt не существует.",
                    "Оптимальное решение: использовать Huawei как оптический терминал (ONT) или точку доступа, а за ним поставить роутер с ASUSWRT / OpenWrt / Keenetic / Cudy / Xiaomi."
                ),
                adminUrl = adminUrl
            )

            fp.contains("tp-link") || fp.contains("tplink") || fp.contains("archer") || fp.contains("cudy") || fp.contains("netgear") || fp.contains("d-link") -> {
                val bName = when {
                    fp.contains("cudy") -> "Cudy"
                    fp.contains("netgear") -> "Netgear"
                    fp.contains("d-link") -> "D-Link"
                    else -> "TP-Link"
                }
                RouterWizardResult(
                    host = host,
                    brand = "$bName (стоковая прошивка)",
                    supportLevel = "firmware_needed",
                    sshOpen = sshOpen,
                    summary = "На стоковой прошивке $bName нет SSH. Для работы панели нужна прошивка OpenWrt (если модель поддерживается).",
                    steps = listOf(
                        "Посмотрите точную модель и аппаратную ревизию (например v1 / v2 / v4) на наклейке снизу роутера.",
                        "Откройте OpenWrt Firmware Selector, найдите свою модель + ревизию и скачайте файл Factory (.bin).",
                        "Подключитесь к роутеру по кабелю, откройте $adminUrl -> Обновление ПО и загрузите скачанный .bin (на некоторых Cudy сначала ставится промежуточный образ OpenWrt)."
                    ),
                    adminUrl = adminUrl,
                    firmwareUrl = "https://firmware-selector.openwrt.org/"
                )
            }

            fp.contains("mikrotik") || fp.contains("routeros") || fp.contains("webfig") -> RouterWizardResult(
                host = host,
                brand = "MikroTik (RouterOS)",
                supportLevel = "unsupported",
                sshOpen = sshOpen,
                summary = "У MikroTik своя ОС RouterOS (нет стандартного Linux iptables/shell).",
                steps = listOf(
                    "На MikroTik ARM/ARM64/x86 с RouterOS v7 Xray/sing-box ставится через пакет Container (Docker) или WireGuard.",
                    "Прямая настройка Linux-скриптами из этой панели для RouterOS не применяется."
                ),
                adminUrl = adminUrl
            )

            sshOpen -> RouterWizardResult(
                host = host,
                brand = "Linux-роутер (SSH открыт)",
                supportLevel = "supported",
                sshOpen = true,
                summary = "Порт SSH (${cfg.port}) на $host открыт! Введите логин и пароль и нажмите «Проверить».",
                steps = listOf(
                    "Укажите логин (обычно root или admin) и пароль роутера.",
                    "Нажмите «Проверить» — панель автоматически определит модель, платформу и файрвол (iptables / nftables)."
                ),
                adminUrl = adminUrl
            )

            else -> RouterWizardResult(
                host = host,
                brand = "Роутер не распознан ($host)",
                supportLevel = "firmware_needed",
                sshOpen = false,
                summary = "Не удалось подключиться к $host (порт SSH ${cfg.port} закрыт, веб-админка не ответила).",
                steps = listOf(
                    "Убедитесь, что телефон подключён к Wi-Fi нужного роутера и на телефоне выключен сторонний VPN.",
                    "Нажмите иконку авто-IP в поле «IP роутера» или проверьте адрес на наклейке роутера (обычно 192.168.1.1, 192.168.0.1 или 192.168.50.1).",
                    "Откройте админку роутера и включите SSH (или проверьте поддержку модели в OpenWrt Firmware Selector)."
                ),
                adminUrl = adminUrl,
                firmwareUrl = "https://firmware-selector.openwrt.org/"
            )
        }
    }
}
