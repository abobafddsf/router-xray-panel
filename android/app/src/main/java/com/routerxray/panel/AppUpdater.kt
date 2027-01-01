package com.routerxray.panel

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.core.content.FileProvider
import kotlinx.coroutines.Dispatchers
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

object AppUpdater {
    private const val REPO_LATEST_WEB = "https://github.com/abobafddsf/router-xray-panel/releases/latest"
    private const val REPO_API = "https://api.github.com/repos/abobafddsf/router-xray-panel/releases/latest"
    private const val FALLBACK_RELEASES = "https://github.com/abobafddsf/router-xray-panel/releases"
    private const val APK_ASSET_NAME = "router-xray-panel-android.apk"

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
                        val apkUrl = "https://github.com/abobafddsf/router-xray-panel/releases/download/$rawTag/$APK_ASSET_NAME"
                        return@withContext UpdateInfo(
                            currentVersion = current,
                            latestVersion = cleanVer,
                            hasUpdate = isNewerVersion(current, cleanVer),
                            apkUrl = apkUrl,
                            releaseUrl = if (loc.startsWith("http")) loc else "https://github.com$loc",
                            notes = ""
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
