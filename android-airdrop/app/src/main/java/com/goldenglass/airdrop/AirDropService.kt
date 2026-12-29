package com.goldenglass.airdrop

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Environment
import android.os.IBinder
import android.provider.MediaStore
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
    val received = CopyOnWriteArrayList<String>()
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
        private const val CH_ID = "gg_airdrop_channel"
        private const val NOTIF_ID = 1001
        private var nextRecNotif = 2000
    }

    override fun onCreate() {
        super.onCreate()
        deviceId = AirDropProtocol.getOrCreateId(this)
        deviceName = AirDropProtocol.deviceName()
        createChannel()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        startForeground(NOTIF_ID, buildNotification("Golden Glass AirDrop ativo na rede"))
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
                val body = """{"ok":true,"proto":"${AirDropProtocol.PROTO}","id":"$deviceId","name":"${deviceName.replace("\"", "")}","kind":"android","port":${AirDropProtocol.HTTP_PORT}}""".toByteArray(Charsets.UTF_8)
                sendResp(out, "200 OK", "application/json; charset=utf-8", body)
                return
            }

            if (method == "POST" && path == "/upload") {
                val params = parseQuery(query)
                val rawName = params["name"] ?: "arquivo"
                val from = params["from"] ?: "Dispositivo"
                val safeName = AirDropProtocol.sanitizeFileName(rawName)
                val ok = saveIncomingFile(safeName, input, contentLength)
                if (ok) {
                    AirDropState.received.add(0, "$safeName  (de $from)")
                    while (AirDropState.received.size > 30) {
                        AirDropState.received.removeAt(AirDropState.received.lastIndex)
                    }
                    AirDropState.status = "Recebido: $safeName ✓"
                    AirDropState.notifyChanged()
                    notifyReceived(safeName, from)
                    sendResp(out, "200 OK", "application/json", """{"ok":true}""".toByteArray())
                } else {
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

    private fun saveIncomingFile(name: String, input: BufferedInputStream, length: Long): Boolean {
        val buf = ByteArray(16 * 1024)
        return try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                val values = ContentValues().apply {
                    put(MediaStore.Downloads.DISPLAY_NAME, name)
                    put(MediaStore.Downloads.RELATIVE_PATH, "${Environment.DIRECTORY_DOWNLOADS}/GoldenGlass AirDrop")
                    put(MediaStore.Downloads.IS_PENDING, 1)
                }
                val uri = contentResolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values) ?: return false
                contentResolver.openOutputStream(uri)?.use { out ->
                    copyLimited(input, out, length, buf)
                } ?: return false
                values.clear()
                values.put(MediaStore.Downloads.IS_PENDING, 0)
                contentResolver.update(uri, values, null, null)
                true
            } else {
                @Suppress("DEPRECATION")
                val dir = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), "GoldenGlass AirDrop")
                dir.mkdirs()
                val dest = uniqueFile(dir, name)
                FileOutputStream(dest).use { out ->
                    copyLimited(input, out, length, buf)
                }
                true
            }
        } catch (_: Exception) {
            false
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

    private fun copyLimited(input: BufferedInputStream, out: java.io.OutputStream, length: Long, buf: ByteArray) {
        var remaining = length
        while (remaining != 0L) {
            val want = if (remaining > 0L) minOf(remaining, buf.size.toLong()).toInt() else buf.size
            val n = input.read(buf, 0, want)
            if (n <= 0) break
            out.write(buf, 0, n)
            if (remaining > 0L) remaining -= n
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
                    val bytes = AirDropProtocol.buildBeacon(deviceId, deviceName, AirDropProtocol.HTTP_PORT)
                    while (running.get()) {
                        try {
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
            nm.createNotificationChannel(
                NotificationChannel(CH_ID, "Golden Glass AirDrop", NotificationManager.IMPORTANCE_LOW)
            )
        }
    }

    private fun buildNotification(text: String): Notification {
        val pi = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        return NotificationCompat.Builder(this, CH_ID)
            .setSmallIcon(R.drawable.ic_airdrop)
            .setContentTitle("Golden Glass AirDrop")
            .setContentText(text)
            .setContentIntent(pi)
            .setOngoing(true)
            .build()
    }

    private fun notifyReceived(fileName: String, from: String) {
        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val n = NotificationCompat.Builder(this, CH_ID)
            .setSmallIcon(R.drawable.ic_airdrop)
            .setContentTitle("Arquivo recebido de $from")
            .setContentText("$fileName · salvo em Downloads/GoldenGlass AirDrop")
            .setAutoCancel(true)
            .build()
        nm.notify(nextRecNotif++, n)
    }
}
