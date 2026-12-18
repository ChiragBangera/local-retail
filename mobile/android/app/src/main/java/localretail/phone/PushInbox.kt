package localretail.phone

import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import androidx.core.content.edit
import java.util.UUID

internal data class Wake(val issued: Long, val until: Long, val ref: String) {
    companion object {
        private val reference = Regex("[a-f0-9]{1,16}-[a-f0-9]{24}")

        fun parse(message: ByteArray, latest: Long, now: Long): Wake? {
            if (message.size > 128) return null
            val parts = message.decodeToString().split(':')
            if (parts.size != 4 || parts[0] != "LR1" || !reference.matches(parts[3])) return null
            val issued = parts[1].toLongOrNull() ?: return null
            val until = parts[2].toLongOrNull() ?: return null
            if (issued <= latest || issued !in (now - 360_000)..(now + 60_000)) return null
            if (until != 0L && until !in (now / 1000 + 1)..(now / 1000 + 360)) return null
            return Wake(issued, until, parts[3])
        }
    }
}

/** One subscription per saved PC. Background delivery never reads a bill. */
internal object PushInbox {
    private const val OPEN = "localretail.phone.OPEN_APPROVAL"
    private const val PUSH_ID = 3
    private fun prefs(context: Context) = context.getSharedPreferences("approval_push", Context.MODE_PRIVATE)
    fun enabled(context: Context) = prefs(context).getBoolean("confirmed", false)
    fun record(context: Context) = prefs(context).getString("sealed", null)
    fun instance(context: Context) = prefs(context).getString("instance", null)

    @Synchronized fun confirm(context: Context, sealed: String) {
        val state = prefs(context)
        if (record(context) == sealed) return
        state.edit {
            clear()
            putString("instance", UUID.randomUUID().toString())
            putString("sealed", sealed)
            putBoolean("confirmed", true)
        }
    }

    @Synchronized fun forget(context: Context) {
        prefs(context).edit { clear() }
        context.stopService(Intent(context, AlertService::class.java))
        context.getSystemService(NotificationManager::class.java).cancel(PUSH_ID)
    }

    // Keep only an opaque reference and delivery times. The UI must read the
    // exact pending request over the authenticated counter after unlocking.
    @Synchronized fun receive(context: Context, id: String, message: ByteArray) {
        if (instance(context) != id || !enabled(context)) return
        val state = prefs(context)
        val now = System.currentTimeMillis()
        val (issued, until, ref) = Wake.parse(message, state.getLong("latest", 0), now) ?: return
        val manager = context.getSystemService(NotificationManager::class.java)
        if (until == 0L) {
            state.edit {
                putLong("latest", issued)
                if (state.getString("pending", null) == ref) {
                    manager.cancel(PUSH_ID)
                    remove("pending")
                }
            }
            return
        }
        val remaining = until * 1000 - now
        if (!manager.areNotificationsEnabled() ||
            manager.getNotificationChannel(REQUESTS)?.importance == NotificationManager.IMPORTANCE_NONE) return
        if (state.getString("seen", null) == ref || state.getString("pending", null) == ref) {
            state.edit { putLong("latest", issued) }
            return
        }
        createChannels(manager)
        state.edit {
            putLong("latest", issued)
            putString("pending", ref)
            putLong("until", until)
        }
        try {
            manager.notify(PUSH_ID, context.notification(REQUESTS, "Owner approval required", ref, remaining))
        } catch (_: SecurityException) {
            state.edit { remove("pending") }
        }
    }

    @Synchronized fun seen(context: Context, ref: String) {
        if (!enabled(context) || ref.isEmpty()) return
        val state = prefs(context)
        state.edit {
            putString("seen", ref)
            if (state.getString("pending", null) == ref) {
                context.getSystemService(NotificationManager::class.java).cancel(PUSH_ID)
                remove("pending")
            }
        }
    }

    fun intent(intent: Intent, ref: String) = intent.setAction(OPEN).putExtra("request", ref)

    @Synchronized fun tapped(context: Context, intent: Intent): String? {
        if (intent.action != OPEN) return null
        val ref = intent.getStringExtra("request") ?: return null
        val state = prefs(context)
        if (!enabled(context) || state.getString("pending", null) != ref ||
            state.getLong("until", 0) <= System.currentTimeMillis() / 1000) return null
        seen(context, ref)
        return ref
    }
}
