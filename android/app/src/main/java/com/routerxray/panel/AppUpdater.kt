package com.routerxray.panel

import android.Manifest
import android.app.AlarmManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.SystemClock
import android.provider.Settings
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import androidx.work.Constraints
import androidx.work.CoroutineWorker
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.NetworkType
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import okhttp3.OkHttpClient
import okhttp3.Request
import org.json.JSONObject
import java.io.File
import java.io.FileOutputStream
import java.util.concurrent.TimeUnit

data class UpdateInfo(
    val currentVersion: String,
    val latestVersion: String,
    val hasUpdate: Boolean,
    val apkUrl: String?,
    val releaseUrl: String,
    val notes: String
)

data class ChangelogEntry(
    val version: String,
    val title: String,
    val items: List<String>
)

object AppUpdater {
    private const val REPO_LATEST_WEB = "https://github.com/abobafddsf/router-xray-panel/releases/latest"
    private const val REPO_API = "https://api.github.com/repos/abobafddsf/router-xray-panel/releases/latest"
    private const val FALLBACK_RELEASES = "https://github.com/abobafddsf/router-xray-panel/releases"
    private const val APK_ASSET_NAME = "router-xray-panel-android.apk"
    private const val NOTIF_CHANNEL_ID = "router_xray_updates_v2"
    private const val NOTIF_ID = 7074
    const val ACTION_CHECK_UPDATE = "com.routerxray.panel.ACTION_CHECK_UPDATE"
    private const val ALARM_INTERVAL_MS = 5L * 60L * 1000L // 5 minutes

    val LOCAL_CHANGELOG: List<ChangelogEntry> = listOf(
        ChangelogEntry(
            version = "0.8.2",
            title = "Мастер определения и настройки роутера",
            items = listOf(
                "Автоопределение бренда роутера по локальной веб-админке и порту SSH (ASUS, OpenWrt, GL.iNet, Keenetic, Padavan, Xiaomi, TP-Link, Cudy, Huawei, MikroTik).",
                "Пошаговая инструкция включения SSH, быстрый переход в админку роутера и ссылка на официальный OpenWrt Firmware Selector."
            )
        ),
        ChangelogEntry(
            version = "0.8.1",
            title = "Надёжные фоновые пуш-уведомления (каждые 5 минут)",
            items = listOf(
                "Добавлен Doze-устойчивый планировщик AlarmManager + автозапуск после перезагрузки (BOOT_COMPLETED).",
                "Уведомления об обновлениях теперь всплывают сверху экрана (IMPORTANCE_HIGH) даже при полностью закрытом приложении."
            )
        ),
        ChangelogEntry(
            version = "0.8.0",
            title = "Поддержка всех популярных Linux-роутеров",
            items = listOf(
                "Добавлена поддержка OpenWrt 22/23/24 и GL.iNet с nftables (fw4) без iptables.",
                "Добавлена нативная поддержка Padavan (/etc/storage + mtd_storage.sh save).",
                "Добавлена поддержка Xiaomi MiWiFi с открытым SSH (/data/xray-panel + UCI автозапуск).",
                "Добавлена поддержка универсальных Linux/Armbian/x86 роутеров."
            )
        ),
        ChangelogEntry(
            version = "0.7.6",
            title = "Автоматические фоновые пуш-уведомления об обновлениях",
            items = listOf(
                "Фоновая проверка новых релизов каждые 15 минут через Android WorkManager (работает даже при закрытом приложении и после перезагрузки).",
                "Автоматическое пуш-уведомление в шторке со списком изменений сразу после выхода новой версии (без повторного спама)."
            )
        ),
        ChangelogEntry(
            version = "0.7.5",
            title = "Точная модель и прошивка роутера в логах",
            items = listOf(
                "Автоопределение бренда, модели и версии прошивки роутера (ASUS, OpenWrt, Keenetic, Xiaomi и др.).",
                "Точная модель роутера отображается в шапке и автоматически передаётся в баг-репорты и диагностические логи."
            )
        ),
        ChangelogEntry(
            version = "0.7.4",
            title = "Уведомления об обновлениях и история изменений",
            items = listOf(
                "Системные уведомления Android в шторке при выходе новой версии.",
                "Показ списка исправлений (Changelog) прямо в баннере обновления перед загрузкой.",
                "Окно «История версий» в шапке приложения со списком всех фиксов."
            )
        ),
        ChangelogEntry(
            version = "0.7.3",
            title = "Чистый дизайн без эмодзи",
            items = listOf(
                "В Android APK все эмодзи заменены на векторные Material Icons Rounded.",
                "В Windows-панели все эмодзи заменены на векторные SVG-иконки в стиле GitHub."
            )
        ),
        ChangelogEntry(
            version = "0.7.2",
            title = "Локальный доступ к роутеру из VPN Wi-Fi",
            items = listOf(
                "Разрешён локальный SSH к роутеру даже при подключении к VPN / IoT Wi-Fi сети.",
                "Локальные имена (router.asus.com) резолвятся напрямую в шлюз Wi-Fi, минуя внешний DNS.",
                "Установка Xray, Zapret и MTProto переведена на безлимитный редирект GitHub (без HTTP 403)."
            )
        ),
        ChangelogEntry(
            version = "0.7.1",
            title = "Фикс SSH на Android 14/15",
            items = listOf(
                "Привязка локального SSH-сокета к Wi-Fi интерфейсу (исправлен timeout: socket is not established).",
                "Автоопределение IP шлюза текущей Wi-Fi сети + кнопка авто-IP в поле адреса."
            )
        ),
        ChangelogEntry(
            version = "0.7.0",
            title = "Telegram на всю сеть + MTProto (mtg)",
            items = listOf(
                "Авто-Telegram на всю сеть (перенаправление только IP-подсетей Telegram через Xray).",
                "Встроенный MTProto-прокси (9seconds/mtg FakeTLS) на роутере со ссылкой tg://proxy."
            )
        ),
        ChangelogEntry(
            version = "0.6.6",
            title = "Подробные диагностические логи в баг-репортах",
            items = listOf(
                "Автосбор системного SSH-дампа роутера, правил iptables/ebtables и логов при отправке репорта.",
                "Автоматическая очистка паролей, UUID и ключей перед отправкой."
            )
        )
    )

    fun showUpdateNotification(context: Context, info: UpdateInfo, force: Boolean = false) {
        if (!info.hasUpdate) return
        val prefs = context.getSharedPreferences("router_xray_updater", Context.MODE_PRIVATE)
        val lastNotified = prefs.getString("last_notified_version", "") ?: ""
        if (!force && lastNotified == info.latestVersion) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val granted = ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) ==
                PackageManager.PERMISSION_GRANTED
            if (!granted) return
        }
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val ch = NotificationChannel(
                NOTIF_CHANNEL_ID,
                "Обновления приложения",
                NotificationManager.IMPORTANCE_HIGH
            ).apply {
                description = "Уведомления о выходе новых версий Router Xray Panel"
                enableVibration(true)
            }
            nm.createNotificationChannel(ch)
        }
        val launchIntent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val pi = PendingIntent.getActivity(
            context,
            0,
            launchIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        val summary = info.notes.lines().firstOrNull { it.isNotBlank() }?.take(140)
            ?: "Нажмите, чтобы скачать и установить v${info.latestVersion}."
        val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            Notification.Builder(context, NOTIF_CHANNEL_ID)
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(context)
        }
        val notif = builder
            .setSmallIcon(R.drawable.ic_launcher)
            .setContentTitle("Доступно обновление v${info.latestVersion}")
            .setContentText(summary)
            .setStyle(Notification.BigTextStyle().bigText(info.notes.ifBlank { summary }))
            .setAutoCancel(true)
            .setContentIntent(pi)
            .build()
        nm.notify(NOTIF_ID, notif)
        prefs.edit().putString("last_notified_version", info.latestVersion).apply()
    }

    fun scheduleNextAlarm(context: Context, delayMs: Long = ALARM_INTERVAL_MS) {
        val am = context.getSystemService(Context.ALARM_SERVICE) as? AlarmManager ?: return
        val intent = Intent(context.applicationContext, UpdateAlarmReceiver::class.java).apply {
            action = ACTION_CHECK_UPDATE
        }
        val pi = PendingIntent.getBroadcast(
            context.applicationContext,
            7081,
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        val triggerAt = SystemClock.elapsedRealtime() + delayMs
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                am.setAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, triggerAt, pi)
            } else {
                am.set(AlarmManager.ELAPSED_REALTIME_WAKEUP, triggerAt, pi)
            }
        } catch (_: Exception) {}
    }

    fun scheduleBackgroundChecks(context: Context) {
        scheduleNextAlarm(context, ALARM_INTERVAL_MS)
        val constraints = Constraints.Builder()
            .setRequiredNetworkType(NetworkType.CONNECTED)
            .build()
        val req = PeriodicWorkRequestBuilder<UpdateCheckWorker>(15, TimeUnit.MINUTES)
            .setConstraints(constraints)
            .build()
        WorkManager.getInstance(context.applicationContext).enqueueUniquePeriodicWork(
            "router_xray_bg_update_check",
            ExistingPeriodicWorkPolicy.UPDATE,
            req
        )
    }

    private fun fetchReleaseNotesFromWeb(releaseUrl: String): String {
        return try {
            val req = Request.Builder()
                .url(releaseUrl)
                .header("User-Agent", "Mozilla/5.0 (Linux; Android 14) RouterXrayPanel")
                .header("Cache-Control", "no-cache")
                .build()
            client.newCall(req).execute().use { resp ->
                if (!resp.isSuccessful) return ""
                val html = resp.body?.string() ?: return ""
                val startIdx = html.indexOf("class=\"markdown-body")
                if (startIdx < 0) return ""
                val gt = html.indexOf('>', startIdx)
                if (gt < 0) return ""
                val endIdx = html.indexOf("</div>", gt)
                if (endIdx < 0) return ""
                val raw = html.substring(gt + 1, endIdx)
                raw.replace(Regex("<li[^>]*>"), "\n- ")
                    .replace(Regex("<br\\s*/?>"), "\n")
                    .replace(Regex("</p>|</h2>|</h3>"), "\n")
                    .replace(Regex("<[^>]+>"), "")
                    .replace("&amp;", "&")
                    .replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&quot;", "\"")
                    .lines()
                    .map { it.trim() }
                    .filter { it.isNotBlank() && !it.startsWith("Файлы релиза") && !it.contains("router-xray-panel-") }
                    .take(8)
                    .joinToString("\n")
            }
        } catch (_: Exception) {
            ""
        }
    }

    private val client = OkHttpClient.Builder()
        .connectTimeout(15, TimeUnit.SECONDS)
        .readTimeout(60, TimeUnit.SECONDS)
        .followRedirects(true)
        .build()

    private val noRedirectClient = OkHttpClient.Builder()
        .connectTimeout(15, TimeUnit.SECONDS)
        .readTimeout(20, TimeUnit.SECONDS)
        .followRedirects(false)
        .build()

    fun isNewerVersion(current: String, latest: String): Boolean {
        val c = current.trim().removePrefix("v").split(".").map { it.takeWhile { ch -> ch.isDigit() }.toIntOrNull() ?: 0 }
        val l = latest.trim().removePrefix("v").split(".").map { it.takeWhile { ch -> ch.isDigit() }.toIntOrNull() ?: 0 }
        val maxLen = maxOf(c.size, l.size)
        for (i in 0 until maxLen) {
            val cv = c.getOrElse(i) { 0 }
            val lv = l.getOrElse(i) { 0 }
            if (lv > cv) return true
            if (lv < cv) return false
        }
        return false
    }

    suspend fun checkForUpdate(): UpdateInfo = withContext(Dispatchers.IO) {
        val current = BuildConfig.VERSION_NAME

        // Primary method: GitHub web redirect /releases/latest -> /releases/tag/vX.Y.Z
        // Has NO 60 req/hr API rate limit (never hits HTTP 403 on shared/VPN/mobile IPs).
        try {
            val webReq = Request.Builder()
                .url(REPO_LATEST_WEB)
                .header("User-Agent", "Mozilla/5.0 (Linux; Android 14) RouterXrayPanel/$current")
                .header("Cache-Control", "no-cache")
                .build()
            noRedirectClient.newCall(webReq).execute().use { resp ->
                val loc = resp.header("Location") ?: resp.request.url.toString()
                val marker = "/releases/tag/"
                val idx = loc.indexOf(marker)
                if (idx >= 0) {
                    val rawTag = loc.substring(idx + marker.length).substringBefore("?").substringBefore("#").trim()
                    val cleanVer = rawTag.removePrefix("v")
                    if (cleanVer.isNotBlank()) {
                        val relUrl = if (loc.startsWith("http")) loc else "https://github.com$loc"
                        val apkUrl = "https://github.com/abobafddsf/router-xray-panel/releases/download/$rawTag/$APK_ASSET_NAME"
                        val newer = isNewerVersion(current, cleanVer)
                        val notes = if (newer) fetchReleaseNotesFromWeb(relUrl) else ""
                        return@withContext UpdateInfo(
                            currentVersion = current,
                            latestVersion = cleanVer,
                            hasUpdate = newer,
                            apkUrl = apkUrl,
                            releaseUrl = relUrl,
                            notes = notes
                        )
                    }
                }
            }
        } catch (_: Exception) {
            // Fall through to GitHub API fallback
        }

        val req = Request.Builder()
            .url(REPO_API)
            .header("User-Agent", "router-xray-panel-android/$current")
            .header("Accept", "application/vnd.github+json")
            .build()
        client.newCall(req).execute().use { resp ->
            if (!resp.isSuccessful) {
                throw IllegalStateException("GitHub вернул HTTP ${resp.code}")
            }
            val body = resp.body?.string() ?: throw IllegalStateException("Пустой ответ GitHub API")
            val json = JSONObject(body)
            val rawTag = json.optString("tag_name", "").ifBlank { "v$current" }
            val tag = rawTag.removePrefix("v")
            val htmlUrl = json.optString("html_url", FALLBACK_RELEASES)
            val notes = json.optString("body", "").trim()
            val assets = json.optJSONArray("assets")
            var apkUrl: String? = null
            if (assets != null) {
                for (i in 0 until assets.length()) {
                    val a = assets.optJSONObject(i) ?: continue
                    val name = a.optString("name", "")
                    val url = a.optString("browser_download_url", "")
                    if (name.endsWith(".apk", ignoreCase = true) && url.isNotBlank()) {
                        apkUrl = url
                        if (name.contains("android", ignoreCase = true)) break
                    }
                }
            }
            if (apkUrl.isNullOrBlank()) {
                apkUrl = "https://github.com/abobafddsf/router-xray-panel/releases/download/$rawTag/$APK_ASSET_NAME"
            }
            UpdateInfo(
                currentVersion = current,
                latestVersion = tag,
                hasUpdate = isNewerVersion(current, tag),
                apkUrl = apkUrl,
                releaseUrl = htmlUrl,
                notes = notes
            )
        }
    }

    suspend fun downloadApk(
        context: Context,
        apkUrl: String,
        onProgress: (downloaded: Long, total: Long) -> Unit
    ): File = withContext(Dispatchers.IO) {
        val dir = File(context.cacheDir, "updates").apply { mkdirs() }
        val outFile = File(dir, "router-xray-panel-update.apk")
        val tmpFile = File(dir, "router-xray-panel-update.apk.part")
        if (tmpFile.exists()) tmpFile.delete()

        val req = Request.Builder()
            .url(apkUrl)
            .header("User-Agent", "router-xray-panel-android/${BuildConfig.VERSION_NAME}")
            .build()

        client.newCall(req).execute().use { resp ->
            if (!resp.isSuccessful) {
                throw IllegalStateException("Не удалось скачать APK (HTTP ${resp.code})")
            }
            val respBody = resp.body ?: throw IllegalStateException("Пустой файл APK")
            val total = respBody.contentLength()
            var downloaded = 0L
            var lastEmit = 0L
            respBody.byteStream().use { input ->
                FileOutputStream(tmpFile).use { output ->
                    val buf = ByteArray(16 * 1024)
                    while (true) {
                        val read = input.read(buf)
                        if (read <= 0) break
                        output.write(buf, 0, read)
                        downloaded += read
                        val now = System.currentTimeMillis()
                        if (now - lastEmit >= 120 || downloaded == total) {
                            lastEmit = now
                            onProgress(downloaded, total)
                        }
                    }
                    output.flush()
                }
            }
        }
        if (outFile.exists()) outFile.delete()
        if (!tmpFile.renameTo(outFile)) {
            tmpFile.copyTo(outFile, overwrite = true)
            tmpFile.delete()
        }
        outFile
    }

    /**
     * Launches Android package installer for the downloaded APK.
     * Returns true if installer was launched, or false if the user was redirected to
     * "Install unknown apps" permission settings first.
     */
    fun installApk(context: Context, apkFile: File): Boolean {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && !context.packageManager.canRequestPackageInstalls()) {
            val permIntent = Intent(
                Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                Uri.parse("package:${context.packageName}")
            ).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            context.startActivity(permIntent)
            return false
        }

        val apkUri = FileProvider.getUriForFile(
            context,
            "${context.packageName}.fileprovider",
            apkFile
        )
        val installIntent = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(apkUri, "application/vnd.android.package-archive")
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        context.startActivity(installIntent)
        return true
    }
}

class UpdateAlarmReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent?) {
        val appCtx = context.applicationContext
        val action = intent?.action ?: ""
        if (action == Intent.ACTION_BOOT_COMPLETED || action == Intent.ACTION_MY_PACKAGE_REPLACED) {
            AppUpdater.scheduleBackgroundChecks(appCtx)
            return
        }
        // Re-schedule next check immediately so the chain never breaks
        AppUpdater.scheduleNextAlarm(appCtx)
        val pending = goAsync()
        CoroutineScope(Dispatchers.IO).launch {
            try {
                val info = AppUpdater.checkForUpdate()
                if (info.hasUpdate) {
                    AppUpdater.showUpdateNotification(appCtx, info, force = false)
                }
            } catch (_: Exception) {
            } finally {
                pending.finish()
            }
        }
    }
}

class UpdateCheckWorker(
    appContext: Context,
    params: WorkerParameters
) : CoroutineWorker(appContext, params) {
    override suspend fun doWork(): Result {
        AppUpdater.scheduleNextAlarm(applicationContext)
        return try {
            val info = AppUpdater.checkForUpdate()
            if (info.hasUpdate) {
                AppUpdater.showUpdateNotification(applicationContext, info, force = false)
            }
            Result.success()
        } catch (_: Exception) {
            Result.retry()
        }
    }
}
