package dev.mothr.mobile.shell

import android.app.Notification
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import dev.mothr.bridge.disconnectUntilOpened
import kotlin.concurrent.thread

/**
 * Keeps the process, and with it Rust's connections to the computers, alive while the app is
 * closed. It only holds the foreground slot and shows a quiet ongoing notification ("Connected to
 * …" / "2 chats need you"). When the system restarts it after killing the process, the
 * application's start brings the connections back.
 */
class ConnectionService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_DISCONNECT) {
            thread { disconnectUntilOpened() }
            return START_NOT_STICKY
        }
        val type = if (Build.VERSION.SDK_INT >= 34) ServiceInfo.FOREGROUND_SERVICE_TYPE_REMOTE_MESSAGING else 0
        ServiceCompat.startForeground(this, NOTIFICATION_ID, build(this), type)
        running = true
        return START_STICKY
    }

    override fun onDestroy() {
        running = false
        super.onDestroy()
    }

    internal companion object {
        const val NOTIFICATION_ID = 1
        private const val ACTION_DISCONNECT = "dev.mothr.mobile.DISCONNECT"

        @Volatile
        var running = false
            private set

        @Volatile
        var text = "Connecting…"

        fun keep(context: Context, on: Boolean) {
            val intent = Intent(context, ConnectionService::class.java)
            if (!on) {
                context.stopService(intent)
                return
            }
            try {
                ContextCompat.startForegroundService(context, intent)
            } catch (e: IllegalStateException) {
                // Android 12+ refuses to start it from the background (e.g. after a notification
                // action restarted the process). It starts with the app next time.
                Log.w("mothr", "connection service", e)
            }
        }

        fun build(context: Context): Notification {
            val disconnect = PendingIntent.getService(
                context, 1,
                Intent(context, ConnectionService::class.java).setAction(ACTION_DISCONNECT),
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
            return NotificationCompat.Builder(context, CHANNEL_CONNECTION)
                .setSmallIcon(R.drawable.ic_stat_connected)
                .setContentTitle(text)
                .setOngoing(true)
                .setSilent(true)
                .setShowWhen(false)
                .setPriority(NotificationCompat.PRIORITY_MIN)
                .setCategory(NotificationCompat.CATEGORY_SERVICE)
                .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
                .setContentIntent(openApp(context, 0))
                .addAction(0, "Disconnect", disconnect)
                .build()
        }
    }
}
