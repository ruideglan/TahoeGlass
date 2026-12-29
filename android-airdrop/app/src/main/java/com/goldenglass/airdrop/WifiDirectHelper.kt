package com.goldenglass.airdrop

import android.annotation.SuppressLint
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.wifi.p2p.WifiP2pConfig
import android.net.wifi.p2p.WifiP2pDevice
import android.net.wifi.p2p.WifiP2pManager
import android.os.Build
import android.os.Looper

class WifiDirectHelper(
    private val context: Context,
    private val onPeersChanged: (List<WifiP2pDevice>) -> Unit,
    private val onConnected: (groupOwnerIp: String) -> Unit,
    private val onStatus: (String) -> Unit
) {
    private val manager: WifiP2pManager? =
        context.getSystemService(Context.WIFI_P2P_SERVICE) as? WifiP2pManager
    private val channel: WifiP2pManager.Channel? =
        manager?.initialize(context, Looper.getMainLooper(), null)
    private var registered = false

    private val receiver = object : BroadcastReceiver() {
        @SuppressLint("MissingPermission")
        override fun onReceive(ctx: Context, intent: Intent) {
            when (intent.action) {
                WifiP2pManager.WIFI_P2P_PEERS_CHANGED_ACTION -> {
                    manager?.requestPeers(channel) { list ->
                        onPeersChanged(list.deviceList.toList())
                    }
                }
                WifiP2pManager.WIFI_P2P_CONNECTION_CHANGED_ACTION -> {
                    manager?.requestConnectionInfo(channel) { info ->
                        val ip = info?.groupOwnerAddress?.hostAddress
                        if (info != null && info.groupFormed && !ip.isNullOrBlank()) {
                            onConnected(ip)
                        }
                    }
                }
            }
        }
    }

    fun register() {
        if (registered || manager == null) return
        val filter = IntentFilter().apply {
            addAction(WifiP2pManager.WIFI_P2P_STATE_CHANGED_ACTION)
            addAction(WifiP2pManager.WIFI_P2P_PEERS_CHANGED_ACTION)
            addAction(WifiP2pManager.WIFI_P2P_CONNECTION_CHANGED_ACTION)
            addAction(WifiP2pManager.WIFI_P2P_THIS_DEVICE_CHANGED_ACTION)
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            context.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
        } else {
            context.registerReceiver(receiver, filter)
        }
        registered = true
    }

    fun unregister() {
        if (!registered) return
        try { context.unregisterReceiver(receiver) } catch (_: Exception) {}
        registered = false
    }

    @SuppressLint("MissingPermission")
    fun discoverPeers() {
        val m = manager ?: run {
            onStatus("Wi-Fi Direct não disponível neste dispositivo.")
            return
        }
        onStatus("Buscando dispositivos Wi-Fi Direct…")
        m.discoverPeers(channel, object : WifiP2pManager.ActionListener {
            override fun onSuccess() {
                onStatus("Busca Wi-Fi Direct ativa.")
            }

            override fun onFailure(reason: Int) {
                onStatus("Wi-Fi Direct indisponível (código $reason). Verifique permissões e Wi-Fi.")
            }
        })
    }

    @SuppressLint("MissingPermission")
    fun connect(device: WifiP2pDevice) {
        val m = manager ?: return
        val cfg = WifiP2pConfig().apply {
            deviceAddress = device.deviceAddress
        }
        onStatus("Conectando via Wi-Fi Direct a ${device.deviceName}…")
        m.connect(channel, cfg, object : WifiP2pManager.ActionListener {
            override fun onSuccess() {
                onStatus("Conectado a ${device.deviceName} via Wi-Fi Direct.")
            }

            override fun onFailure(reason: Int) {
                onStatus("Falha ao conectar (código $reason).")
            }
        })
    }
}
