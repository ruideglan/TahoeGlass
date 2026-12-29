package com.goldenglass.airdrop

import android.Manifest
import android.app.AlertDialog
import android.app.DownloadManager
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.Typeface
import android.net.Uri
import android.net.wifi.p2p.WifiP2pDevice
import android.os.Build
import android.os.Bundle
import android.view.Gravity
import android.view.View
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AppCompatActivity
import androidx.core.content.ContextCompat
import java.io.File

class MainActivity : AppCompatActivity() {
    private lateinit var scrollView: ScrollView
    private lateinit var deviceNameBtn: TextView
    private lateinit var statusView: TextView
    private lateinit var pendingBanner: TextView
    private lateinit var progressCard: LinearLayout
    private lateinit var progressTitle: TextView
    private lateinit var progressPct: TextView
    private lateinit var progressSub: TextView
    private lateinit var progressBar: ProgressBar
    private lateinit var peersContainer: LinearLayout
    private lateinit var p2pContainer: LinearLayout
    private lateinit var recCard: LinearLayout
    private lateinit var receivedContainer: LinearLayout

    private lateinit var wifiDirect: WifiDirectHelper
    private var p2pDevices: List<WifiP2pDevice> = emptyList()
    private var pendingUris: List<Uri> = emptyList()
    private var targetPeerAfterPick: Peer? = null
    private var lastReceivedVersion: Int = 0
    private var pendingScrollToReceived: Boolean = false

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
        lastReceivedVersion = AirDropState.receivedVersion
        handleShareIntent(intent)
        if (intent?.getBooleanExtra(AirDropService.EXTRA_OPEN_RECEIVED, false) == true) {
            pendingScrollToReceived = true
        }
        ensurePermissions()
        startAirDropService()
        renderAll()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleShareIntent(intent)
        if (intent.getBooleanExtra(AirDropService.EXTRA_OPEN_RECEIVED, false)) {
            pendingScrollToReceived = true
        }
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
            for ((idx, u) in uris.withIndex()) {
                val fname = AirDropProtocol.queryFileName(this, u)
                val label = if (uris.size > 1) "${idx + 1}/${uris.size} · $fname" else fname
                val res = AirDropProtocol.sendUriToPeer(this, peer, u) { done, total, pct ->
                    AirDropState.transfer = TransferProgress(
                        fileName = label,
                        peerName = peer.name,
                        sending = true,
                        bytesDone = done,
                        bytesTotal = total,
                        percent = pct
                    )
                    AirDropState.status = "Enviando $label ($pct%)…"
                    runOnUiThread { renderProgress() }
                }
                if (res.isSuccess) okCount++ else lastErr = res.exceptionOrNull()?.message.orEmpty()
            }
            val okAll = okCount == uris.size
            val summary = "$okCount/${uris.size} arquivo(s)"
            AirDropState.transfer = TransferProgress(
                fileName = summary,
                peerName = peer.name,
                sending = true,
                bytesDone = 0L,
                bytesTotal = 0L,
                percent = if (okAll) 100 else (okCount * 100) / uris.size.coerceAtLeast(1),
                finished = true,
                ok = okAll,
                error = if (okAll) null else lastErr
            )
            AirDropState.status = if (okAll) {
                "Enviado (100%): $summary para ${peer.name} ✓"
            } else {
                "Enviado $summary · erro: $lastErr"
            }
            AirDropService.notifySent(this, summary, peer.name, okAll, if (okAll) null else lastErr)
            pendingUris = emptyList()
            runOnUiThread {
                renderAll()
                val toastMsg = if (okAll) {
                    "Enviado (100%) para ${peer.name} ✓"
                } else {
                    "Falha no envio: $lastErr"
                }
                Toast.makeText(this, toastMsg, Toast.LENGTH_LONG).show()
            }
        }, "gg-send").start()
    }

    private fun dp(v: Int): Int = (v * resources.displayMetrics.density).toInt()

    private fun buildUi(): View {
        scrollView = ScrollView(this).apply {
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
            setPadding(0, 0, 0, dp(10))
        }
        deviceNameBtn = TextView(this).apply {
            text = "Este dispositivo: ${AirDropProtocol.deviceName(this@MainActivity)} · Renomear"
            textSize = 12.5f
            setTextColor(Color.parseColor("#E6ECF8"))
            setBackgroundResource(R.drawable.bg_btn_ghost)
            setPadding(dp(12), dp(9), dp(12), dp(9))
            setOnClickListener { showRenameDialog() }
        }
        pendingBanner = TextView(this).apply {
            visibility = View.GONE
            setBackgroundResource(R.drawable.bg_btn_primary)
            setTextColor(Color.WHITE)
            textSize = 13f
            typeface = Typeface.DEFAULT_BOLD
            setPadding(dp(16), dp(12), dp(16), dp(12))
        }

        // Transfer Progress Card
        progressCard = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundResource(R.drawable.bg_card)
            setPadding(dp(16), dp(14), dp(16), dp(14))
            visibility = View.GONE
        }
        val progHeadRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        progressTitle = TextView(this).apply {
            textSize = 13f
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(Color.WHITE)
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        }
        progressPct = TextView(this).apply {
            textSize = 13f
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(Color.parseColor("#0A84FF"))
        }
        progHeadRow.addView(progressTitle)
        progHeadRow.addView(progressPct)
        progressSub = TextView(this).apply {
            textSize = 11.5f
            setTextColor(Color.parseColor("#B0B8CC"))
            setPadding(0, dp(3), 0, dp(8))
        }
        progressBar = ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal).apply {
            max = 100
            progress = 0
            progressTintList = ColorStateList.valueOf(Color.parseColor("#0A84FF"))
            progressBackgroundTintList = ColorStateList.valueOf(Color.parseColor("#2A3347"))
        }
        progressCard.addView(progHeadRow)
        progressCard.addView(progressSub)
        progressCard.addView(progressBar)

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

        // Received Card with "Abrir pasta" button
        recCard = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundResource(R.drawable.bg_card)
            setPadding(dp(16), dp(14), dp(16), dp(14))
        }
        val recHead = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, 0, 0, dp(10))
        }
        recHead.addView(TextView(this).apply {
            text = "RECEBIDOS"
            textSize = 11f
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(Color.parseColor("#9AA4BA"))
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        })
        recHead.addView(TextView(this).apply {
            text = "Abrir pasta"
            textSize = 11.5f
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(Color.parseColor("#64B5FF"))
            setBackgroundResource(R.drawable.bg_btn_ghost)
            setPadding(dp(12), dp(6), dp(12), dp(6))
            setOnClickListener { openDownloadsFolder() }
        })
        recCard.addView(recHead)
        receivedContainer = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        recCard.addView(receivedContainer)

        root.addView(title)
        root.addView(sub)
        root.addView(deviceNameBtn, marginBottom(10))
        root.addView(statusView)
        root.addView(pendingBanner, marginBottom(12))
        root.addView(progressCard, marginBottom(14))
        root.addView(peersCard, marginBottom(14))
        root.addView(p2pCard, marginBottom(14))
        root.addView(recCard)
        scrollView.addView(root)
        return scrollView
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

    private fun showRenameDialog() {
        val input = EditText(this).apply {
            setText(AirDropProtocol.deviceName(this@MainActivity))
            setSelection(text.length)
            hint = "Ex.: Celular do Rui"
            setSingleLine(true)
        }
        AlertDialog.Builder(this)
            .setTitle("Nome no AirDrop")
            .setMessage("Como este aparelho aparece para o PC e outros celulares:")
            .setView(input)
            .setPositiveButton("Salvar") { _, _ ->
                val updated = AirDropProtocol.setDeviceName(this, input.text.toString())
                AirDropState.status = "Nome atualizado: $updated"
                renderAll()
                Toast.makeText(this, "Agora visível como: $updated", Toast.LENGTH_SHORT).show()
            }
            .setNeutralButton("Padrão") { _, _ ->
                val updated = AirDropProtocol.setDeviceName(this, "")
                AirDropState.status = "Nome padrão: $updated"
                renderAll()
            }
            .setNegativeButton("Cancelar", null)
            .show()
    }

    private fun renderAll() {
        deviceNameBtn.text = "Este dispositivo: ${AirDropProtocol.deviceName(this)} · Renomear"
        statusView.text = AirDropState.status
        if (pendingUris.isNotEmpty()) {
            pendingBanner.visibility = View.VISIBLE
            pendingBanner.text = "${pendingUris.size} arquivo(s) pronto(s) — toque no PC ou celular abaixo para enviar"
        } else {
            pendingBanner.visibility = View.GONE
        }
        renderProgress()
        renderPeers()
        renderP2p()
        renderReceived()

        if (AirDropState.receivedVersion > lastReceivedVersion) {
            lastReceivedVersion = AirDropState.receivedVersion
            pendingScrollToReceived = true
            AirDropState.received.firstOrNull()?.let { latest ->
                Toast.makeText(this, "Recebido (100%): ${latest.name} ✓", Toast.LENGTH_LONG).show()
            }
        }
        if (pendingScrollToReceived) {
            pendingScrollToReceived = false
            scrollView.post { scrollView.smoothScrollTo(0, recCard.top) }
        }
    }

    private fun renderProgress() {
        val t = AirDropState.transfer
        if (t == null) {
            progressCard.visibility = View.GONE
            return
        }
        progressCard.visibility = View.VISIBLE
        val verb = when {
            t.finished && t.ok -> "Concluído ✓"
            t.finished && !t.ok -> "Falha na transferência"
            t.sending -> "Enviando"
            else -> "Recebendo"
        }
        val arrow = if (t.sending) "→" else "←"
        progressTitle.text = "$verb $arrow ${t.peerName}"
        progressPct.text = "${t.percent}%"
        val accent = when {
            t.finished && !t.ok -> Color.parseColor("#FF453A")
            t.finished && t.ok -> Color.parseColor("#34C759")
            else -> Color.parseColor("#0A84FF")
        }
        progressPct.setTextColor(accent)
        progressBar.progressTintList = ColorStateList.valueOf(accent)
        progressBar.isIndeterminate = !t.finished && t.bytesTotal <= 0L
        progressBar.progress = t.percent
        progressSub.text = if (t.error != null) {
            t.error
        } else if (t.bytesTotal > 0L) {
            "${t.fileName} · ${AirDropProtocol.formatBytes(t.bytesDone)} / ${AirDropProtocol.formatBytes(t.bytesTotal)}"
        } else {
            t.fileName
        }
    }

    private fun openDownloadsFolder() {
        try {
            startActivity(Intent(DownloadManager.ACTION_VIEW_DOWNLOADS))
        } catch (_: Exception) {
            Toast.makeText(this, "Salvo em Downloads/GoldenGlass AirDrop", Toast.LENGTH_LONG).show()
        }
    }

    private fun openReceivedItem(item: ReceivedItem) {
        try {
            val uri = item.uri ?: item.filePath?.let { Uri.fromFile(File(it)) }
            if (uri != null) {
                val i = Intent(Intent.ACTION_VIEW).apply {
                    setDataAndType(uri, item.mimeType)
                    addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                }
                startActivity(Intent.createChooser(i, item.name))
                return
            }
        } catch (_: Exception) {}
        openDownloadsFolder()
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
        for ((idx, item) in list.withIndex()) {
            val row = LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                setBackgroundResource(if (idx == 0) R.drawable.bg_btn_primary else R.drawable.bg_btn_ghost)
                setPadding(dp(12), dp(10), dp(12), dp(10))
                setOnClickListener { openReceivedItem(item) }
            }
            row.addView(TextView(this).apply {
                text = item.name
                textSize = 13.5f
                typeface = Typeface.DEFAULT_BOLD
                setTextColor(Color.WHITE)
            })
            row.addView(TextView(this).apply {
                text = "De ${item.from} · toque para abrir"
                textSize = 11.5f
                setTextColor(if (idx == 0) Color.parseColor("#E6F2FF") else Color.parseColor("#9CC8FF"))
                setPadding(0, dp(2), 0, 0)
            })
            receivedContainer.addView(row, marginBottom(8))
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
