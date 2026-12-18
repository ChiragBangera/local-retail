package localretail.phone

import android.app.Activity
import android.app.NotificationManager
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.content.pm.PackageManager
import java.util.UUID
import kotlinx.coroutines.flow.MutableStateFlow
import org.unifiedpush.android.connector.FailedReason
import org.unifiedpush.android.connector.PushService
import org.unifiedpush.android.connector.UnifiedPush
import org.unifiedpush.android.connector.data.PushEndpoint
import org.unifiedpush.android.connector.data.PushMessage

internal data class Wake(val issued: Long, val until: Long, val ref: String) {
    companion object {
        private val reference = Regex("[a-f0-9]{1,16}-[a-f0-9]{24}")

        fun parse(message: PushMessage, latest: Long, now: Long): Wake? {
            if (!message.decrypted || message.content.size > 128) return null
            val parts = message.content.decodeToString().split(':')
            if (parts.size != 4 || parts[0] != "LR1" || !reference.matches(parts[3])) return null
            val issued = parts[1].toLongOrNull() ?: return null
            val until = parts[2].toLongOrNull() ?: return null
            if (issued <= latest || issued !in (now - 360_000)..(now + 60_000)) return null
            if (until != 0L && until !in (now / 1000 + 1)..(now / 1000 + 360)) return null
            return Wake(issued, until, parts[3])
        }
    }
}

/** Registration belongs to one saved PC. The connector owns the Web Push keys. */
internal object PushInbox {
    private const val NTFY = "io.heckel.ntfy"
    private const val OPEN = "localretail.phone.OPEN_APPROVAL"
    private const val PUSH_ID = 3
    private fun prefs(context: Context) = context.getSharedPreferences("approval_push", Context.MODE_PRIVATE)

    data class Registration(val instance: String, val endpoint: PushEndpoint?)
    val registration = MutableStateFlow<Registration?>(null)
    fun instance(context: Context) = prefs(context).getString("instance", null)
    fun enabled(context: Context) = prefs(context).getBoolean("confirmed", false)
    fun installed(context: Context) = NTFY in UnifiedPush.getDistributors(context)

    // A newly installed or force-stopped distributor cannot receive registration broadcasts.
    @Suppress("DEPRECATION")
    fun stopped(context: Context) = try {
        context.packageManager.getApplicationInfo(NTFY, 0).flags and ApplicationInfo.FLAG_STOPPED != 0
    } catch (_: PackageManager.NameNotFoundException) {
        false
    }

    // Android can block the distributor's first foreground service start
    // when registration happens in the background. Offer one explicit launch.
    fun needsStart(context: Context) = enabled(context) &&
        (!prefs(context).getBoolean("opened", false) || stopped(context))

    fun openDistributor(activity: Activity): Boolean {
        val intent = activity.packageManager.getLaunchIntentForPackage(NTFY) ?: return false
        try {
            activity.startActivity(intent)
        } catch (_: ActivityNotFoundException) {
            return false
        } catch (_: SecurityException) {
            return false
        }
        if (enabled(activity)) prefs(activity).edit().putBoolean("opened", true).apply()
        return true
    }

    fun register(context: Context): String {
        val id = instance(context) ?: UUID.randomUUID().toString()
        prefs(context).edit().putString("instance", id).apply()
        registration.value = null
        UnifiedPush.saveDistributor(context, NTFY)
        UnifiedPush.register(context, instance = id, messageForDistributor = "Approval alerts")
        return id
    }

    fun confirmed(context: Context, id: String) {
        if (instance(context) == id) prefs(context).edit().putBoolean("confirmed", true).apply()
    }

    fun forget(context: Context) {
        val id = instance(context)
        prefs(context).edit().clear().apply()
        registration.value = null
        context.getSystemService(NotificationManager::class.java).cancel(PUSH_ID)
        if (id != null) {
            try {
                UnifiedPush.unregister(context, instance = id)
            } catch (_: RuntimeException) {
                // A removed distributor cannot acknowledge. Its instance is already invalid.
            }
        }
    }

    // Keep only an opaque reference and delivery times. The UI must read the
    // exact pending request over the authenticated counter after unlocking.
    @Synchronized fun receive(context: Context, id: String, message: PushMessage) {
        if (instance(context) != id || !enabled(context)) return
        val state = prefs(context)
        val now = System.currentTimeMillis()
        val (issued, until, ref) = Wake.parse(message, state.getLong("latest", 0), now) ?: return
        val manager = context.getSystemService(NotificationManager::class.java)
        if (until == 0L) {
            if (state.getString("pending", null) == ref) {
                manager.cancel(PUSH_ID)
                state.edit().remove("pending").apply()
            }
            state.edit().putLong("latest", issued).apply()
            return
        }
        val seconds = until - now / 1000
        state.edit().putLong("latest", issued).apply()
        if (state.getString("seen", null) == ref || state.getString("pending", null) == ref) return
        if (!manager.areNotificationsEnabled()) return
        createChannels(manager)
        state.edit().putString("pending", ref).putLong("until", until).apply()
        try {
            manager.notify(PUSH_ID, context.notification(REQUESTS, "Owner approval required", ref, seconds * 1000))
        } catch (_: SecurityException) {
            state.edit().remove("pending").apply()
        }
    }

    @Synchronized fun seen(context: Context, ref: String) {
        if (instance(context) == null || ref.isEmpty()) return
        val state = prefs(context)
        val editor = state.edit().putString("seen", ref)
        if (state.getString("pending", null) == ref) {
            context.getSystemService(NotificationManager::class.java).cancel(PUSH_ID)
            editor.remove("pending")
        }
        editor.apply()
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

/** Called by the connector even when the counter activity is not running. */
class ApprovalPushService : PushService() {
    override fun onNewEndpoint(endpoint: PushEndpoint, instance: String) {
        if (PushInbox.instance(this) == instance) {
            PushInbox.registration.value = PushInbox.Registration(instance, endpoint)
        }
    }

    override fun onMessage(message: PushMessage, instance: String) = PushInbox.receive(this, instance, message)

    override fun onRegistrationFailed(reason: FailedReason, instance: String) = unavailable(instance)
    override fun onUnregistered(instance: String) = unavailable(instance)
    override fun onTempUnavailable(instance: String) = unavailable(instance)

    private fun unavailable(instance: String) {
        if (PushInbox.instance(this) == instance) PushInbox.registration.value = PushInbox.Registration(instance, null)
    }
}
