package com.goldenglass.airdrop

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.Typeface
import android.net.Uri
import android.net.wifi.p2p.WifiP2pDevice
import android.os.Build
import android.os.Bundle
import android.view.Gravity
import android.view.View
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AppCompatActivity
import androidx.core.content.ContextCompat

class MainActivity : AppCompatActivity() {
    private lateinit var statusView: TextView
    private lateinit var pendingBanner: TextView
    private lateinit var peersContainer: LinearLayout
    private lateinit var p2pContainer: LinearLayout
    private lateinit var receivedContainer: LinearLayout

    private lateinit var wifiDirect: WifiDirectHelper
    private var p2pDevices: List<WifiP2pDevice> = emptyList()
    private var pendingUris: List<Uri> = emptyList()
    private var targetPeerAfterPick: Peer? = null

    private val pickFiles = registerForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        val peer = targetPeerAfterPick
        targetPeerAfterPick = null
        if (peer != null && uris.isNotEmpty()) {
            sendFiles(peer, uris)
        }
    }

    private val reqPerms = registerForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        startAirDropService()
        wifiDirect.discoverPeers()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(buildUi())

        wifiDirect = WifiDirectHelper(
            this,
            onPeersChanged = { list ->
                p2pDevices = list
                renderP2p()
            },
            onConnected = { ownerIp ->
                val p = Peer(
                    id = "p2p-$ownerIp",
                    name = "Dispositivo Wi-Fi Direct ($ownerIp)",
                    kind = "android",
                    ip = ownerIp,
                    port = AirDropProtocol.HTTP_PORT,
                    lastSeenMs = System.currentTimeMillis(),
                    viaWifiDirect = true
                )
                AirDropState.peers[p.id] = p
                AirDropState.status = "Wi-Fi Direct conectado ($ownerIp)"
                runOnUiThread { renderAll() }
            },
            onStatus = { msg ->
                AirDropState.status = msg
                runOnUiThread { statusView.text = msg }
            }
        )

        AirDropState.listener = { runOnUiThread { renderAll() } }
        handleShareIntent(intent)
        ensurePermissions()
        startAirDropService()
        renderAll()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleShareIntent(intent)
        renderAll()
    }

    override fun onResume() {
        super.onResume()
        wifiDirect.register()
        renderAll()
    }

    override fun onPause() {
        wifiDirect.unregister()
        super.onPause()
    }

    override fun onDestroy() {
        AirDropState.listener = null
        super.onDestroy()
    }

    private fun handleShareIntent(intent: Intent?) {
        when (intent?.action) {
            Intent.ACTION_SEND -> {
                @Suppress("DEPRECATION")
                val u = intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM)
                if (u != null) pendingUris = listOf(u)
            }
            Intent.ACTION_SEND_MULTIPLE -> {
                @Suppress("DEPRECATION")
                val list = intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM)
                if (!list.isNullOrEmpty()) pendingUris = list
            }
        }
    }

    private fun ensurePermissions() {
        val needed = ArrayList<String>()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            needed += Manifest.permission.NEARBY_WIFI_DEVICES
            needed += Manifest.permission.POST_NOTIFICATIONS
        } else {
            needed += Manifest.permission.ACCESS_FINE_LOCATION
            if (Build.VERSION.SDK_INT <= Build.VERSION_CODES.P) {
                needed += Manifest.permission.WRITE_EXTERNAL_STORAGE
            }
        }
        val missing = needed.filter {
            ContextCompat.checkSelfPermission(this, it) != PackageManager.PERMISSION_GRANTED
        }
        if (missing.isNotEmpty()) {
            reqPerms.launch(missing.toTypedArray())
        }
    }

    private fun startAirDropService() {
        val svc = Intent(this, AirDropService::class.java)
        ContextCompat.startForegroundService(this, svc)
    }

    private fun sendFiles(peer: Peer, uris: List<Uri>) {
        AirDropState.status = "Enviando ${uris.size} arquivo(s) para ${peer.name}…"
        statusView.text = AirDropState.status
        Thread({
            var okCount = 0
            var lastErr = ""
            for (u in uris) {
                val res = AirDropProtocol.sendUriToPeer(this, peer, u)
                if (res.isSuccess) okCount++ else lastErr = res.exceptionOrNull()?.message.orEmpty()
            }
            AirDropState.status = if (okCount == uris.size) {
                "Enviado $okCount/${uris.size} para ${peer.name} ✓"
            } else {
                "Enviado $okCount/${uris.size} · erro: $lastErr"
            }
            pendingUris = emptyList()
            runOnUiThread { renderAll() }
        }, "gg-send").start()
    }

    private fun dp(v: Int): Int = (v * resources.displayMetrics.density).toInt()

    private fun buildUi(): View {
        val scroll = ScrollView(this).apply {
            setBackgroundColor(Color.parseColor("#0A0F1D"))
            isFillViewport = true
        }
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(20), dp(28), dp(20), dp(32))
        }

        val title = TextView(this).apply {
            text = "Golden Glass AirDrop"
            textSize = 24f
            setTextColor(Color.WHITE)
            typeface = Typeface.DEFAULT_BOLD
        }
        val sub = TextView(this).apply {
            text = "Descoberta automática na rede e Wi-Fi Direct — sem navegador e sem pedir confirmação."
            textSize = 13f
            setTextColor(Color.parseColor("#B0B8CC"))
            setPadding(0, dp(4), 0, dp(12))
        }
        statusView = TextView(this).apply {
            text = AirDropState.status
            textSize = 12.5f
            setTextColor(Color.parseColor("#64B5FF"))
            setPadding(0, 0, 0, dp(12))
        }
        pendingBanner = TextView(this).apply {
            visibility = View.GONE
            setBackgroundResource(R.drawable.bg_btn_primary)
            setTextColor(Color.WHITE)
            textSize = 13f
            typeface = Typeface.DEFAULT_BOLD
            setPadding(dp(16), dp(12), dp(16), dp(12))
        }

        // LAN Peers Card
        val peersCard = makeCard("DISPOSITIVOS NA REDE (AUTOMÁTICO)")
        peersContainer = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        peersCard.addView(peersContainer)

        // Wi-Fi Direct Card
        val p2pCard = makeCard("WI-FI DIRECT (SEM ROTEADOR)")
        val scanBtn = TextView(this).apply {
            text = "Buscar via Wi-Fi Direct"
            textSize = 13.5f
            gravity = Gravity.CENTER
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(Color.WHITE)
            setBackgroundResource(R.drawable.bg_btn_primary)
            setPadding(dp(14), dp(12), dp(14), dp(12))
            setOnClickListener { wifiDirect.discoverPeers() }
        }
        p2pCard.addView(scanBtn)
        p2pContainer = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(0, dp(10), 0, 0)
        }
        p2pCard.addView(p2pContainer)

        // Received Card
        val recCard = makeCard("RECEBIDOS (DOWNLOADS/GOLDENGLASS AIRDROP)")
        receivedContainer = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        recCard.addView(receivedContainer)

        root.addView(title)
        root.addView(sub)
        root.addView(statusView)
        root.addView(pendingBanner, marginBottom(12))
        root.addView(peersCard, marginBottom(14))
        root.addView(p2pCard, marginBottom(14))
        root.addView(recCard)
        scroll.addView(root)
        return scroll
    }

    private fun makeCard(header: String): LinearLayout {
        return LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundResource(R.drawable.bg_card)
            setPadding(dp(16), dp(14), dp(16), dp(14))
            addView(TextView(this@MainActivity).apply {
                text = header
                textSize = 11f
                typeface = Typeface.DEFAULT_BOLD
                setTextColor(Color.parseColor("#9AA4BA"))
                setPadding(0, 0, 0, dp(10))
            })
        }
    }

    private fun marginBottom(mb: Int): LinearLayout.LayoutParams {
        return LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT,
            LinearLayout.LayoutParams.WRAP_CONTENT
        ).apply { bottomMargin = dp(mb) }
    }

    private fun renderAll() {
        statusView.text = AirDropState.status
        if (pendingUris.isNotEmpty()) {
            pendingBanner.visibility = View.VISIBLE
            pendingBanner.text = "${pendingUris.size} arquivo(s) pronto(s) — toque no PC ou celular abaixo para enviar"
        } else {
            pendingBanner.visibility = View.GONE
        }
        renderPeers()
        renderP2p()
        renderReceived()
    }

    private fun renderPeers() {
        peersContainer.removeAllViews()
        val list = AirDropState.activePeers()
        if (list.isEmpty()) {
            peersContainer.addView(emptyText("Procurando PCs e celulares com Golden Glass AirDrop na mesma rede…"))
            return
        }
        for (peer in list) {
            val row = LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                setBackgroundResource(R.drawable.bg_btn_ghost)
                setPadding(dp(14), dp(12), dp(14), dp(12))
                setOnClickListener {
                    if (pendingUris.isNotEmpty()) {
                        sendFiles(peer, pendingUris)
                    } else {
                        targetPeerAfterPick = peer
                        pickFiles.launch(arrayOf("*/*"))
                    }
                }
            }
            val icon = if (peer.kind == "pc") "PC" else "Celular"
            val tag = if (peer.viaWifiDirect) "Wi-Fi Direct" else peer.ip
            row.addView(TextView(this).apply {
                text = "$icon · ${peer.name}"
                textSize = 14.5f
                typeface = Typeface.DEFAULT_BOLD
                setTextColor(Color.WHITE)
            })
            row.addView(TextView(this).apply {
                text = "$tag — toque para enviar arquivo"
                textSize = 12f
                setTextColor(Color.parseColor("#9CC8FF"))
                setPadding(0, dp(2), 0, 0)
            })
            peersContainer.addView(row, marginBottom(8))
        }
    }

    private fun renderP2p() {
        p2pContainer.removeAllViews()
        if (p2pDevices.isEmpty()) {
            p2pContainer.addView(emptyText("Nenhum dispositivo P2P encontrado ainda."))
            return
        }
        for (dev in p2pDevices) {
            val row = LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                setBackgroundResource(R.drawable.bg_btn_ghost)
                setPadding(dp(14), dp(10), dp(14), dp(10))
                setOnClickListener { wifiDirect.connect(dev) }
            }
            row.addView(TextView(this).apply {
                text = dev.deviceName.ifBlank { dev.deviceAddress }
                textSize = 14f
                typeface = Typeface.DEFAULT_BOLD
                setTextColor(Color.WHITE)
            })
            row.addView(TextView(this).apply {
                text = "${dev.deviceAddress} — toque para conectar via Wi-Fi Direct"
                textSize = 11.5f
                setTextColor(Color.parseColor("#B0B8CC"))
            })
            p2pContainer.addView(row, marginBottom(8))
        }
    }

    private fun renderReceived() {
        receivedContainer.removeAllViews()
        val list = AirDropState.received
        if (list.isEmpty()) {
            receivedContainer.addView(emptyText("Nenhum arquivo recebido ainda. Qualquer envio chega automaticamente aqui."))
            return
        }
        for (item in list) {
            receivedContainer.addView(TextView(this).apply {
                text = "• $item"
                textSize = 12.5f
                setTextColor(Color.parseColor("#E6ECF8"))
                setPadding(0, dp(3), 0, dp(3))
            })
        }
    }

    private fun emptyText(msg: String): TextView {
        return TextView(this).apply {
            text = msg
            textSize = 12.5f
            setTextColor(Color.parseColor("#8D96AA"))
        }
    }
}
