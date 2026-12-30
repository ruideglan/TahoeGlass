package com.goldenglass.airdrop

import android.app.DownloadManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Environment
import android.os.IBinder
import android.provider.MediaStore
import android.webkit.MimeTypeMap
import androidx.core.app.NotificationCompat
import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.File
import java.io.FileOutputStream
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.net.URLDecoder
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicBoolean

object AirDropState {
    val peers = ConcurrentHashMap<String, Peer>()
    val received = CopyOnWriteArrayList<ReceivedItem>()
    @Volatile
    var receivedVersion: Int = 0
    @Volatile
    var transfer: TransferProgress? = null
    @Volatile
    var isRunning: Boolean = false
    @Volatile
    var status: String = "Ativo — procurando dispositivos…"
    @Volatile
    var listener: (() -> Unit)? = null

    fun notifyChanged() {
        listener?.invoke()
    }

    fun activePeers(): List<Peer> {
        val now = System.currentTimeMillis()
        peers.entries.removeIf { !it.value.viaWifiDirect && now - it.value.lastSeenMs > AirDropProtocol.PEER_TTL_MS }
        return peers.values.sortedBy { it.name.lowercase() }
    }
}

class AirDropService : Service() {
    private val running = AtomicBoolean(false)
    private var multicastLock: WifiManager.MulticastLock? = null
    private var serverSocket: ServerSocket? = null
    private var rxSocket: DatagramSocket? = null
    private lateinit var deviceId: String
    private lateinit var deviceName: String

    companion object {
        private const val OLD_CH_ID = "gg_airdrop_channel"
        private const val CH_ID = "gg_airdrop_bg"
        const val CH_ALERTS = "gg_airdrop_alerts"
        const val ACTION_STOP = "com.goldenglass.airdrop.STOP"
        private const val NOTIF_ID = 1001
        private const val TRANSFER_NOTIF_ID = 1002
        const val EXTRA_OPEN_RECEIVED = "open_received"
        private var nextRecNotif = 2000

        fun notifySent(ctx: Context, fileName: String, to: String, ok: Boolean, error: String? = null) {
            val nm = ctx.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                nm.createNotificationChannel(
                    NotificationChannel(CH_ALERTS, "Avisos de Transferência", NotificationManager.IMPORTANCE_HIGH).apply {
                        description = "Alertas sonoros e visuais ao concluir envios e recebimentos"
                    }
                )
            }
            val openIntent = Intent(ctx, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            }
            val pi = PendingIntent.getActivity(
                ctx, nextRecNotif + 2000, openIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            )
            val title = if (ok) "Enviado (100%) para $to ✓" else "Falha ao enviar para $to"
            val text = if (ok) fileName else (error?.takeIf { it.isNotBlank() } ?: "Verifique a conexão Wi-Fi")
            val n = NotificationCompat.Builder(ctx, CH_ALERTS)
                .setSmallIcon(R.drawable.ic_airdrop)
                .setContentTitle(title)
                .setContentText(text)
                .setPriority(NotificationCompat.PRIORITY_HIGH)
                .setDefaults(NotificationCompat.DEFAULT_ALL)
                .setContentIntent(pi)
                .setAutoCancel(true)
                .build()
            nm.notify(nextRecNotif++, n)
        }
    }

    override fun onCreate() {
        super.onCreate()
        deviceId = AirDropProtocol.getOrCreateId(this)
        deviceName = AirDropProtocol.deviceName(this)
        createChannel()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf()
            return START_NOT_STICKY
        }
        startForeground(NOTIF_ID, buildNotification("Toque para abrir · ou desative pelo Painel Rápido"))
        AirDropState.isRunning = true
        AirDropTileService.requestRefresh(this)
        if (running.compareAndSet(false, true)) {
            acquireMulticastLock()
            startHttpServer()
            startDiscoveryRx()
            startDiscoveryTx()
        }
        return START_STICKY
    }

    override fun onDestroy() {
        running.set(false)
        AirDropState.isRunning = false
        AirDropTileService.requestRefresh(this)
        try { serverSocket?.close() } catch (_: Exception) {}
        try { rxSocket?.close() } catch (_: Exception) {}
        try { multicastLock?.release() } catch (_: Exception) {}
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private fun acquireMulticastLock() {
        try {
            val wm = applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
            multicastLock = wm.createMulticastLock("GoldenGlassAirDrop").apply {
                setReferenceCounted(false)
                acquire()
            }
        } catch (_: Exception) {}
    }

    private fun startHttpServer() {
        Thread({
            try {
                val ss = ServerSocket().apply {
                    reuseAddress = true
                    bind(InetSocketAddress(AirDropProtocol.HTTP_PORT))
                }
                serverSocket = ss
                while (running.get()) {
                    val client = try { ss.accept() } catch (_: Exception) { break }
                    Thread({ handleClient(client) }, "gg-http-req").start()
                }
            } catch (e: Exception) {
                AirDropState.status = "Erro no servidor local: ${e.message}"
                AirDropState.notifyChanged()
            }
        }, "gg-http").start()
    }

    private fun handleClient(socket: Socket) {
        socket.use { s ->
            s.soTimeout = 60_000
            val input = BufferedInputStream(s.getInputStream())
            val out = BufferedOutputStream(s.getOutputStream())
            val headerBytes = ArrayList<Byte>(1024)
            while (headerBytes.size < 64 * 1024) {
                val b = input.read()
                if (b == -1) return
                headerBytes.add(b.toByte())
                val n = headerBytes.size
                if (n >= 4 &&
                    headerBytes[n - 4] == 13.toByte() &&
                    headerBytes[n - 3] == 10.toByte() &&
                    headerBytes[n - 2] == 13.toByte() &&
                    headerBytes[n - 1] == 10.toByte()
                ) {
                    break
                }
            }
            val head = String(headerBytes.toByteArray(), Charsets.UTF_8)
            val lines = head.split("\r\n")
            val first = lines.firstOrNull().orEmpty().split(" ")
            val method = first.getOrNull(0).orEmpty()
            val target = first.getOrNull(1).orEmpty()
            val path = target.substringBefore('?')
            val query = target.substringAfter('?', "")

            var contentLength = -1L
            for (l in lines.drop(1)) {
                val idx = l.indexOf(':')
                if (idx > 0 && l.substring(0, idx).trim().equals("content-length", ignoreCase = true)) {
                    contentLength = l.substring(idx + 1).trim().toLongOrNull() ?: -1L
                }
            }

            if (method == "GET" && path == "/ping") {
                val currentName = AirDropProtocol.deviceName(this).replace("\"", "")
                val body = """{"ok":true,"proto":"${AirDropProtocol.PROTO}","id":"$deviceId","name":"$currentName","kind":"android","port":${AirDropProtocol.HTTP_PORT}}""".toByteArray(Charsets.UTF_8)
                sendResp(out, "200 OK", "application/json; charset=utf-8", body)
                return
            }

            if (method == "POST" && path == "/upload") {
                val params = parseQuery(query)
                val rawName = params["name"] ?: "arquivo"
                val from = params["from"] ?: "Dispositivo"
                val safeName = AirDropProtocol.sanitizeFileName(rawName)
                val mime = guessMime(safeName)

                AirDropState.transfer = TransferProgress(
                    fileName = safeName,
                    peerName = from,
                    sending = false,
                    bytesDone = 0L,
                    bytesTotal = contentLength,
                    percent = 0
                )
                AirDropState.status = "Recebendo $safeName de $from (0%)…"
                AirDropState.notifyChanged()
                updateTransferNotification("Recebendo $safeName", from, 0, contentLength <= 0L)

                val saved = saveIncomingFile(safeName, input, contentLength) { done, total, pct ->
                    AirDropState.transfer = TransferProgress(
                        fileName = safeName,
                        peerName = from,
                        sending = false,
                        bytesDone = done,
                        bytesTotal = total,
                        percent = pct
                    )
                    AirDropState.status = "Recebendo $safeName de $from ($pct%)…"
                    AirDropState.notifyChanged()
                    updateTransferNotification("Recebendo $safeName · $pct%", from, pct, total <= 0L)
                }

                val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
                nm.cancel(TRANSFER_NOTIF_ID)

                if (saved != null) {
                    val item = ReceivedItem(
                        name = safeName,
                        from = from,
                        uri = saved.first,
                        filePath = saved.second,
                        mimeType = mime
                    )
                    AirDropState.received.add(0, item)
                    while (AirDropState.received.size > 30) {
                        AirDropState.received.removeAt(AirDropState.received.lastIndex)
                    }
                    AirDropState.receivedVersion++
                    val finalTotal = if (contentLength > 0L) contentLength else 0L
                    AirDropState.transfer = TransferProgress(
                        fileName = safeName,
                        peerName = from,
                        sending = false,
                        bytesDone = finalTotal,
                        bytesTotal = finalTotal,
                        percent = 100,
                        finished = true,
                        ok = true
                    )
                    AirDropState.status = "Recebido (100%): $safeName ✓"
                    AirDropState.notifyChanged()
                    notifyReceived(safeName, from)
                    sendResp(out, "200 OK", "application/json", """{"ok":true}""".toByteArray())
                } else {
                    AirDropState.transfer = TransferProgress(
                        fileName = safeName,
                        peerName = from,
                        sending = false,
                        bytesDone = 0L,
                        bytesTotal = contentLength,
                        percent = 0,
                        finished = true,
                        ok = false,
                        error = "Erro ao salvar arquivo"
                    )
                    AirDropState.status = "Erro ao receber: $safeName"
                    AirDropState.notifyChanged()
                    sendResp(out, "500 Internal Server Error", "text/plain", "Erro ao salvar".toByteArray())
                }
                return
            }

            sendResp(out, "404 Not Found", "text/plain", "Not found".toByteArray())
        }
    }

    private fun parseQuery(q: String): Map<String, String> {
        val map = HashMap<String, String>()
        if (q.isBlank()) return map
        for (pair in q.split('&')) {
            val idx = pair.indexOf('=')
            if (idx > 0) {
                val k = pair.substring(0, idx)
                val v = try { URLDecoder.decode(pair.substring(idx + 1), "UTF-8") } catch (_: Exception) { pair.substring(idx + 1) }
                map[k] = v
            }
        }
        return map
    }

    private fun guessMime(name: String): String {
        val ext = name.substringAfterLast('.', "").lowercase()
        if (ext.isEmpty()) return "*/*"
        return MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext) ?: "*/*"
    }

    private fun saveIncomingFile(
        name: String,
        input: BufferedInputStream,
        length: Long,
        onProgress: (done: Long, total: Long, pct: Int) -> Unit
    ): Pair<Uri?, String?>? {
        val buf = ByteArray(16 * 1024)
        return try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                val values = ContentValues().apply {
                    put(MediaStore.Downloads.DISPLAY_NAME, name)
                    put(MediaStore.Downloads.RELATIVE_PATH, "${Environment.DIRECTORY_DOWNLOADS}/GoldenGlass AirDrop")
                    put(MediaStore.Downloads.IS_PENDING, 1)
                }
                val uri = contentResolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values) ?: return null
                contentResolver.openOutputStream(uri)?.use { out ->
                    copyLimited(input, out, length, buf, onProgress)
                } ?: return null
                values.clear()
                values.put(MediaStore.Downloads.IS_PENDING, 0)
                contentResolver.update(uri, values, null, null)
                Pair(uri, null)
            } else {
                @Suppress("DEPRECATION")
                val dir = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), "GoldenGlass AirDrop")
                dir.mkdirs()
                val dest = uniqueFile(dir, name)
                FileOutputStream(dest).use { out ->
                    copyLimited(input, out, length, buf, onProgress)
                }
                Pair(null, dest.absolutePath)
            }
        } catch (_: Exception) {
            null
        }
    }

    private fun uniqueFile(dir: File, name: String): File {
        var f = File(dir, name)
        if (!f.exists()) return f
        val dot = name.lastIndexOf('.')
        val stem = if (dot > 0) name.substring(0, dot) else name
        val ext = if (dot > 0) name.substring(dot) else ""
        var i = 1
        while (f.exists() && i < 1000) {
            f = File(dir, "$stem ($i)$ext")
            i++
        }
        return f
    }

    private fun copyLimited(
        input: BufferedInputStream,
        out: java.io.OutputStream,
        length: Long,
        buf: ByteArray,
        onProgress: (done: Long, total: Long, pct: Int) -> Unit
    ) {
        var remaining = length
        var done = 0L
        var lastPct = -1
        var lastTime = 0L
        while (remaining != 0L) {
            val want = if (remaining > 0L) minOf(remaining, buf.size.toLong()).toInt() else buf.size
            val n = input.read(buf, 0, want)
            if (n <= 0) break
            out.write(buf, 0, n)
            done += n
            if (remaining > 0L) remaining -= n
            val pct = if (length > 0L) ((done * 100L) / length).toInt().coerceIn(0, 100) else 0
            val now = System.currentTimeMillis()
            if (pct != lastPct || now - lastTime >= 150L) {
                lastPct = pct
                lastTime = now
                onProgress(done, length, pct)
            }
        }
        out.flush()
    }

    private fun sendResp(out: BufferedOutputStream, status: String, ct: String, body: ByteArray) {
        val head = "HTTP/1.1 $status\r\nContent-Type: $ct\r\nContent-Length: ${body.size}\r\nConnection: close\r\n\r\n"
        out.write(head.toByteArray(Charsets.UTF_8))
        out.write(body)
        out.flush()
    }

    private fun startDiscoveryRx() {
        Thread({
            try {
                val sock = DatagramSocket(null).apply {
                    reuseAddress = true
                    broadcast = true
                    bind(InetSocketAddress(AirDropProtocol.DISCOVERY_PORT))
                    soTimeout = 1_500
                }
                rxSocket = sock
                val buf = ByteArray(2048)
                while (running.get()) {
                    try {
                        val pkt = DatagramPacket(buf, buf.size)
                        sock.receive(pkt)
                        val ip = pkt.address?.hostAddress ?: continue
                        val peer = AirDropProtocol.parseBeacon(pkt.data, pkt.length, ip, deviceId) ?: continue
                        AirDropState.peers[peer.id] = peer
                        AirDropState.notifyChanged()
                    } catch (_: java.net.SocketTimeoutException) {
                        AirDropState.notifyChanged()
                    } catch (_: Exception) {
                        if (!running.get()) break
                    }
                }
            } catch (_: Exception) {}
        }, "gg-udp-rx").start()
    }

    private fun startDiscoveryTx() {
        Thread({
            try {
                DatagramSocket().use { sock ->
                    sock.broadcast = true
                    val bcast = InetAddress.getByName("255.255.255.255")
                    while (running.get()) {
                        try {
                            val bytes = AirDropProtocol.buildBeacon(
                                deviceId,
                                AirDropProtocol.deviceName(this@AirDropService),
                                AirDropProtocol.HTTP_PORT
                            )
                            sock.send(DatagramPacket(bytes, bytes.size, bcast, AirDropProtocol.DISCOVERY_PORT))
                        } catch (_: Exception) {}
                        Thread.sleep(2_000)
                    }
                }
            } catch (_: Exception) {}
        }, "gg-udp-tx").start()
    }

    private fun createChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            try { nm.deleteNotificationChannel(OLD_CH_ID) } catch (_: Exception) {}
            nm.createNotificationChannel(
                NotificationChannel(CH_ID, "Serviço em segundo plano (silencioso)", NotificationManager.IMPORTANCE_MIN).apply {
                    description = "Notificação mínima silenciosa para manter o AirDrop visível na rede Wi-Fi"
                    setShowBadge(false)
                    setSound(null, null)
                    enableVibration(false)
                    enableLights(false)
                }
            )
            nm.createNotificationChannel(
                NotificationChannel(CH_ALERTS, "Avisos de Transferência", NotificationManager.IMPORTANCE_HIGH).apply {
                    description = "Alertas sonoros e visuais ao concluir envios e recebimentos"
                }
            )
        }
    }

    private fun buildNotification(text: String): Notification {
        val pi = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        val stopIntent = Intent(this, AirDropService::class.java).apply {
            action = ACTION_STOP
        }
        val stopPi = PendingIntent.getService(
            this, 1, stopIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        return NotificationCompat.Builder(this, CH_ID)
            .setSmallIcon(R.drawable.ic_airdrop)
            .setContentTitle("Golden Glass AirDrop ativo")
            .setContentText(text)
            .setPriority(NotificationCompat.PRIORITY_MIN)
            .setSilent(true)
            .setShowWhen(false)
            .setContentIntent(pi)
            .addAction(0, "Desligar", stopPi)
            .setOngoing(true)
            .build()
    }

    private fun updateTransferNotification(title: String, from: String, pct: Int, indeterminate: Boolean) {
        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val openIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            putExtra(EXTRA_OPEN_RECEIVED, true)
        }
        val pi = PendingIntent.getActivity(
            this, 10, openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        val n = NotificationCompat.Builder(this, CH_ID)
            .setSmallIcon(R.drawable.ic_airdrop)
            .setContentTitle(title)
            .setContentText("De $from")
            .setProgress(100, pct, indeterminate)
            .setOnlyAlertOnce(true)
            .setOngoing(true)
            .setContentIntent(pi)
            .build()
        nm.notify(TRANSFER_NOTIF_ID, n)
    }

    private fun notifyReceived(fileName: String, from: String) {
        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val openListIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            putExtra(EXTRA_OPEN_RECEIVED, true)
        }
        val openListPi = PendingIntent.getActivity(
            this, nextRecNotif, openListIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        val openFolderIntent = Intent(DownloadManager.ACTION_VIEW_DOWNLOADS).apply {
            flags = Intent.FLAG_ACTIVITY_NEW_TASK
        }
        val openFolderPi = PendingIntent.getActivity(
            this, nextRecNotif + 1000, openFolderIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        val n = NotificationCompat.Builder(this, CH_ALERTS)
            .setSmallIcon(R.drawable.ic_airdrop)
            .setContentTitle("Recebido (100%) de $from ✓")
            .setContentText("$fileName · toque para abrir a lista")
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setDefaults(NotificationCompat.DEFAULT_ALL)
            .setContentIntent(openListPi)
            .addAction(0, "Abrir pasta", openFolderPi)
            .setAutoCancel(true)
            .build()
        nm.notify(nextRecNotif++, n)
    }
}
