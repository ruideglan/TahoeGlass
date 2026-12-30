package com.goldenglass.airdrop

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.os.Build
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService

/**
 * Quick Settings Tile (Painel Rápido) to toggle Golden Glass AirDrop on/off with one tap.
 * Lets the user keep the service completely off (zero notification, zero battery) when not receiving.
 */
class AirDropTileService : TileService() {

    companion object {
        fun requestRefresh(ctx: Context) {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
                try {
                    requestListeningState(
                        ctx.applicationContext,
                        ComponentName(ctx.applicationContext, AirDropTileService::class.java)
                    )
                } catch (_: Exception) {}
            }
        }
    }

    override fun onStartListening() {
        super.onStartListening()
        updateTile()
    }

    override fun onClick() {
        super.onClick()
        val intent = Intent(this, AirDropService::class.java)
        if (AirDropState.isRunning) {
            stopService(intent)
        } else {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                startForegroundService(intent)
            } else {
                startService(intent)
            }
        }
        updateTile(!AirDropState.isRunning)
    }

    private fun updateTile(active: Boolean = AirDropState.isRunning) {
        val tile = qsTile ?: return
        tile.label = "AirDrop"
        tile.state = if (active) Tile.STATE_ACTIVE else Tile.STATE_INACTIVE
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            tile.subtitle = if (active) "Ativo" else "Inativo"
        }
        tile.updateTile()
    }
}
