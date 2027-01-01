package com.routerxray.panel

import android.content.Context
import android.net.Uri
import android.os.Build
import android.provider.OpenableColumns
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.MediaType.Companion.toMediaTypeOrNull
import okhttp3.MultipartBody
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import org.json.JSONObject
import java.util.concurrent.TimeUnit

object BugReporter {
    private const val REPORT_URL = "http://217.25.220.231:8799/api/report"

    private val client = OkHttpClient.Builder()
        .connectTimeout(15, TimeUnit.SECONDS)
        .writeTimeout(120, TimeUnit.SECONDS)
        .readTimeout(60, TimeUnit.SECONDS)
        .build()

    fun getFileName(context: Context, uri: Uri): String {
        var name = "attachment"
        try {
            context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst()) {
                    val idx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    if (idx >= 0) name = c.getString(idx) ?: name
                }
            }
        } catch (_: Exception) {}
        if (!name.contains(".")) {
            val mime = context.contentResolver.getType(uri) ?: ""
            val ext = when {
                mime.contains("png") -> ".png"
                mime.contains("jpeg") || mime.contains("jpg") -> ".jpg"
                mime.contains("webp") -> ".webp"
                mime.contains("mp4") -> ".mp4"
                mime.contains("webm") -> ".webm"
                mime.contains("video") -> ".mp4"
                mime.contains("image") -> ".jpg"
                else -> ".bin"
            }
            name += ext
        }
        return name
    }

    fun sanitizeLogs(raw: String): String {
        var s = raw
        s = s.replace(Regex("vless://[^\\s\"']+"), "vless://***REDACTED***")
        s = s.replace(Regex("(?i)(password|passwd|secret|token|pbk|publicKey|privateKey)\\s*[:=]\\s*[^\\s,&\"'\\n]+"), "$1=***")
        s = s.replace(Regex("[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}"), "<UUID>")
        return s
    }

    fun deviceHeader(): String {
        return buildString {
            appendLine("=== CLIENT DEVICE ===")
            appendLine("App: Android v${BuildConfig.VERSION_NAME} (code ${BuildConfig.VERSION_CODE})")
            appendLine("Device: ${Build.MANUFACTURER} ${Build.MODEL}")
            appendLine("Android: ${Build.VERSION.RELEASE} (SDK ${Build.VERSION.SDK_INT})")
            appendLine("ABI: ${Build.SUPPORTED_ABIS.joinToString(", ")}")
        }
    }

    suspend fun sendReport(
        context: Context,
        text: String,
        contact: String,
        platform: String,
        logs: String,
        mediaUris: List<Uri>
    ): String = withContext(Dispatchers.IO) {
        val cleanLogs = if (logs.isNotBlank()) {
            sanitizeLogs(deviceHeader() + "\n" + logs).take(220_000)
        } else ""
        val bodyBuilder = MultipartBody.Builder().setType(MultipartBody.FORM)
            .addFormDataPart("text", text.trim())
            .addFormDataPart("contact", contact.trim())
            .addFormDataPart("app_version", "Android v${BuildConfig.VERSION_NAME}")
            .addFormDataPart("platform", platform)
            .addFormDataPart("logs", cleanLogs)

        var totalBytes = 0L
        for (uri in mediaUris.take(5)) {
            val fname = getFileName(context, uri)
            val mime = context.contentResolver.getType(uri) ?: "application/octet-stream"
            val bytes = context.contentResolver.openInputStream(uri)?.use { it.readBytes() }
                ?: continue
            totalBytes += bytes.size
            if (totalBytes > 45L * 1024L * 1024L) {
                throw IllegalStateException("Суммарный размер файлов превышает 45 МБ")
            }
            bodyBuilder.addFormDataPart(
                "files",
                fname,
                bytes.toRequestBody(mime.toMediaTypeOrNull())
            )
        }

        val req = Request.Builder()
            .url(REPORT_URL)
            .post(bodyBuilder.build())
            .build()

        client.newCall(req).execute().use { resp ->
            val raw = resp.body?.string() ?: ""
            val json = try { JSONObject(raw) } catch (_: Exception) { null }
            if (!resp.isSuccessful || json?.optBoolean("ok") != true) {
                val err = json?.optString("error")?.ifBlank { null } ?: "HTTP ${resp.code}"
                throw IllegalStateException("Не удалось отправить репорт: $err")
            }
            json.optString("message", "Репорт отправлен!")
        }
    }
}
