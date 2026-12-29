package com.goldenglass.airdrop

import android.content.Context
import android.net.Uri
import android.os.Build
import android.provider.OpenableColumns
import org.json.JSONObject
import java.io.BufferedOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder
import java.util.UUID

data class Peer(
    val id: String,
    val name: String,
    val kind: String, // "pc" | "android"
    val ip: String,
    val port: Int,
    val lastSeenMs: Long,
    val viaWifiDirect: Boolean = false
)

data class TransferProgress(
    val fileName: String,
    val peerName: String,
    val sending: Boolean,
    val bytesDone: Long,
    val bytesTotal: Long,
    val percent: Int,
    val finished: Boolean = false,
    val ok: Boolean = false,
    val error: String? = null
)

data class ReceivedItem(
    val name: String,
    val from: String,
    val uri: Uri? = null,
    val filePath: String? = null,
    val mimeType: String = "*/*"
)

object AirDropProtocol {
    const val HTTP_PORT = 45123
    const val DISCOVERY_PORT = 45124
    const val PROTO = "goldenglass-airdrop-v1"
    const val PEER_TTL_MS = 12_000L

    fun defaultDeviceName(): String {
        val mfr = Build.MANUFACTURER.orEmpty().replaceFirstChar { it.uppercase() }
        val model = Build.MODEL.orEmpty()
        return when {
            model.isBlank() -> "Android Golden Glass"
            model.startsWith(mfr, ignoreCase = true) -> model
            else -> "$mfr $model".trim()
        }
    }

    fun deviceName(ctx: Context? = null): String {
        if (ctx != null) {
            val prefs = ctx.getSharedPreferences("gg_airdrop", Context.MODE_PRIVATE)
            val custom = prefs.getString("device_name", null)?.trim()
            if (!custom.isNullOrEmpty()) return custom
        }
        return defaultDeviceName()
    }

    fun setDeviceName(ctx: Context, rawName: String): String {
        val clean = rawName.trim().take(40)
        val prefs = ctx.getSharedPreferences("gg_airdrop", Context.MODE_PRIVATE)
        if (clean.isEmpty()) {
            prefs.edit().remove("device_name").apply()
        } else {
            prefs.edit().putString("device_name", clean).apply()
        }
        return deviceName(ctx)
    }

    fun getOrCreateId(ctx: Context): String {
        val prefs = ctx.getSharedPreferences("gg_airdrop", Context.MODE_PRIVATE)
        val existing = prefs.getString("device_id", null)
        if (!existing.isNullOrBlank()) return existing
        val created = "android-${UUID.randomUUID().toString().take(12)}"
        prefs.edit().putString("device_id", created).apply()
        return created
    }

    fun buildBeacon(id: String, name: String, port: Int): ByteArray {
        val obj = JSONObject()
            .put("proto", PROTO)
            .put("id", id)
            .put("name", name)
            .put("kind", "android")
            .put("port", port)
        return obj.toString().toByteArray(Charsets.UTF_8)
    }

    fun parseBeacon(raw: ByteArray, length: Int, ip: String, myId: String): Peer? {
        return try {
            val text = String(raw, 0, length, Charsets.UTF_8)
            val obj = JSONObject(text)
            if (obj.optString("proto") != PROTO) return null
            val id = obj.optString("id")
            if (id.isBlank() || id == myId) return null
            Peer(
                id = id,
                name = obj.optString("name", "Dispositivo"),
                kind = obj.optString("kind", "pc"),
                ip = ip,
                port = obj.optInt("port", HTTP_PORT),
                lastSeenMs = System.currentTimeMillis()
            )
        } catch (_: Exception) {
            null
        }
    }

    fun queryFileName(ctx: Context, uri: Uri): String {
        return try {
            ctx.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst()) c.getString(0) else null
            } ?: uri.lastPathSegment?.substringAfterLast('/') ?: "arquivo"
        } catch (_: Exception) {
            "arquivo"
        }
    }

    fun queryFileSize(ctx: Context, uri: Uri): Long {
        return try {
            ctx.contentResolver.query(uri, arrayOf(OpenableColumns.SIZE), null, null, null)?.use { c ->
                if (c.moveToFirst()) c.getLong(0) else -1L
            } ?: -1L
        } catch (_: Exception) {
            -1L
        }
    }

    fun sanitizeFileName(raw: String): String {
        val base = raw.substringAfterLast('/').substringAfterLast('\\')
        val clean = base.replace(Regex("[<>:\"/\\\\|?*\\x00-\\x1F]"), "_").trim().trim('.')
        return clean.ifEmpty { "arquivo" }
    }

    fun formatBytes(bytes: Long): String {
        return when {
            bytes >= 1_073_741_824L -> String.format("%.2f GB", bytes / 1_073_741_824.0).replace('.', ',')
            bytes >= 1_048_576L -> String.format("%.1f MB", bytes / 1_048_576.0).replace('.', ',')
            bytes >= 1024L -> "${(bytes + 512L) / 1024L} KB"
            bytes >= 0L -> "$bytes B"
            else -> "…"
        }
    }

    fun sendUriToPeer(
        ctx: Context,
        peer: Peer,
        uri: Uri,
        onProgress: ((done: Long, total: Long, pct: Int) -> Unit)? = null
    ): Result<String> {
        return try {
            val name = sanitizeFileName(queryFileName(ctx, uri))
            val size = queryFileSize(ctx, uri)
            val encName = URLEncoder.encode(name, "UTF-8")
            val encFrom = URLEncoder.encode(deviceName(ctx), "UTF-8")
            val endpoint = URL("http://${peer.ip}:${peer.port}/upload?name=$encName&from=$encFrom")
            val conn = (endpoint.openConnection() as HttpURLConnection).apply {
                requestMethod = "POST"
                doOutput = true
                connectTimeout = 8_000
                readTimeout = 60_000
                setRequestProperty("Content-Type", "application/octet-stream")
                if (size >= 0) {
                    setFixedLengthStreamingMode(size)
                } else {
                    setChunkedStreamingMode(16 * 1024)
                }
            }
            onProgress?.invoke(0L, size, 0)
            var sent = 0L
            var lastPct = -1
            var lastTime = 0L
            ctx.contentResolver.openInputStream(uri)?.use { input ->
                BufferedOutputStream(conn.outputStream).use { out ->
                    val buf = ByteArray(16 * 1024)
                    while (true) {
                        val n = input.read(buf)
                        if (n <= 0) break
                        out.write(buf, 0, n)
                        sent += n
                        val pct = if (size > 0) ((sent * 100L) / size).toInt().coerceIn(0, 100) else 0
                        val now = System.currentTimeMillis()
                        if (pct != lastPct || now - lastTime >= 120L) {
                            lastPct = pct
                            lastTime = now
                            onProgress?.invoke(sent, size, pct)
                        }
                    }
                    out.flush()
                }
            } ?: return Result.failure(IllegalStateException("Não foi possível ler o arquivo."))

            val code = conn.responseCode
            conn.disconnect()
            if (code in 200..299) {
                onProgress?.invoke(if (size >= 0) size else sent, if (size >= 0) size else sent, 100)
                Result.success(name)
            } else {
                Result.failure(IllegalStateException("Falha no envio (HTTP $code)"))
            }
        } catch (e: Exception) {
            Result.failure(e)
        }
    }
}
