package localretail.phone

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.os.IBinder

private const val CONNECTION = "counter_connection"
private const val REQUESTS = "approval_requests"
private const val CONNECTION_ID = 1
private const val REQUEST_ID = 2

private fun Context.notification(channel: String, title: String): Notification {
    val open = Intent(this, MainActivity::class.java)
        .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
    return Notification.Builder(this, channel)
        .setSmallIcon(R.drawable.ic_receipt)
        .setContentTitle(title)
        .setVisibility(Notification.VISIBILITY_PRIVATE)
        .setOnlyAlertOnce(true)
        .setContentIntent(PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE))
        .setOngoing(channel == CONNECTION)
        .setAutoCancel(channel == REQUESTS)
        // An abandoned notification cannot outlive the approval window indefinitely.
        .setTimeoutAfter(if (channel == REQUESTS) 5 * 60_000L else 0L)
        .build()
}

// The service keeps the user-started connection alive while the activity is
// backgrounded. It never holds credentials or opens a counter on its own.
class CounterService : Service() {
    override fun onBind(intent: Intent): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        startForeground(CONNECTION_ID, notification(CONNECTION, "Connected to shop"))
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        getSystemService(NotificationManager::class.java).cancel(REQUEST_ID)
        super.onDestroy()
    }
}

/** Main thread only. Neither notification receives any bill or owner fields. */
internal class ApprovalAlerts(private val app: Context) {
    private val manager = app.getSystemService(NotificationManager::class.java)
    private val service = Intent(app, CounterService::class.java)
    private var active = false
    private var posted = false

    init {
        // A prior process may have been killed before it could clean up.
        manager.cancel(REQUEST_ID)
    }

    fun available(): Boolean = manager.areNotificationsEnabled() &&
        manager.getNotificationChannel(REQUESTS)?.importance != NotificationManager.IMPORTANCE_NONE

    fun start(): Boolean {
        manager.createNotificationChannels(listOf(
            NotificationChannel(CONNECTION, "Shop connection", NotificationManager.IMPORTANCE_LOW),
            NotificationChannel(REQUESTS, "Approval requests", NotificationManager.IMPORTANCE_HIGH),
        ))
        if (!available()) return false
        return try {
            active = app.startForegroundService(service) != null
            active
        } catch (_: IllegalStateException) {
            false
        } catch (_: SecurityException) {
            false
        }
    }

    fun pending(show: Boolean) {
        if (!active || posted == show) return
        if (show) {
            if (!available()) return
            try {
                manager.notify(REQUEST_ID, app.notification(REQUESTS, "Owner approval required"))
            } catch (_: SecurityException) {
                return
            }
        } else {
            manager.cancel(REQUEST_ID)
        }
        posted = show
    }

    fun stop() {
        if (!active) return
        pending(false)
        active = false
        app.stopService(service)
    }
}
