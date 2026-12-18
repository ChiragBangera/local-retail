package localretail.phone

import android.app.NotificationManager
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.net.Network
import android.os.IBinder
import java.net.URL
import java.util.Base64
import java.util.concurrent.atomic.AtomicReference
import javax.net.ssl.HttpsURLConnection
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject

/** A user-enabled, notification-only connection to the paired PC through the relay. */
class AlertService : Service() {
    companion object {
        private const val STATUS = 4
        fun start(context: Context): Boolean {
            if (PushInbox.record(context) == null) return false
            val manager = context.getSystemService(NotificationManager::class.java)
            if (!manager.areNotificationsEnabled() ||
                manager.getNotificationChannel(REQUESTS)?.importance == NotificationManager.IMPORTANCE_NONE) return false
            return try {
                context.startForegroundService(Intent(context, AlertService::class.java)) != null
            } catch (_: IllegalStateException) {
                false
            } catch (_: SecurityException) {
                false
            }
        }
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val socket = AtomicReference<HttpsURLConnection?>()
    private val reconnect = Channel<Unit>(Channel.CONFLATED)
    private var worker: Job? = null
    private var active: String? = null
    private val networks = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            reconnect.trySend(Unit)
            closeStream()
        }

        override fun onLost(network: Network) = closeStream()
    }

    // disconnect() can wait on TLS. It must never block the main thread.
    private fun closeStream() {
        val old = socket.getAndSet(null) ?: return
        Dispatchers.IO.dispatch(kotlin.coroutines.EmptyCoroutineContext) { old.disconnect() }
    }

    override fun onBind(intent: Intent): IBinder? = null
    override fun onCreate() {
        super.onCreate()
        createChannels(getSystemService(NotificationManager::class.java))
        getSystemService(ConnectivityManager::class.java).registerDefaultNetworkCallback(networks)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        startForeground(STATUS, notification(CONNECTION, "Approval alerts"))
        val id = PushInbox.instance(this)
        val sealed = PushInbox.record(this)
        if (id == null || sealed == null || !PushInbox.enabled(this)) {
            stopSelf(startId)
            return START_NOT_STICKY
        }
        if (active != id || worker?.isActive != true) {
            worker?.cancel()
            closeStream()
            active = id
            worker = scope.launch {
                val keys = try {
                    PairingStore(this@AlertService).readAlerts(sealed)
                } catch (_: Exception) {
                    stopSelf(startId)
                    return@launch
                }
                listen(id, keys)
            }
        }
        return START_STICKY
    }

    private suspend fun listen(id: String, keys: WebPush) {
        var retry = 1_000L
        while (currentCoroutineContext().isActive && PushInbox.instance(this) == id) {
            reconnect.tryReceive()
            val stream = URL("https://ntfy.sh/${keys.topic}/json?since=latest").openConnection() as HttpsURLConnection
            stream.instanceFollowRedirects = false
            stream.connectTimeout = 12_000
            stream.readTimeout = 75_000
            stream.useCaches = false
            socket.set(stream)
            try {
                if (!currentCoroutineContext().isActive) return
                if (stream.responseCode == 200) {
                    stream.inputStream.bufferedReader().use { input ->
                        while (currentCoroutineContext().isActive && socket.get() === stream) {
                            val line = input.readLine() ?: break
                            if (line.length > 4096) continue
                            retry = 1_000L
                            val message = decode(line, keys) ?: continue
                            PushInbox.receive(this, id, message)
                        }
                    }
                }
            } catch (_: java.io.IOException) {
                // A network change or a sleeping phone can interrupt the stream.
            } finally {
                socket.compareAndSet(stream, null)
                stream.disconnect()
            }
            withTimeoutOrNull(retry) { reconnect.receive() }
            retry = (retry * 2).coerceAtMost(60_000)
        }
    }

    private fun decode(line: String, keys: WebPush): ByteArray? {
        return try {
            val json = JSONObject(line)
            if (json.optString("event") != "message" || json.optString("topic") != keys.topic ||
                json.optString("encoding") != "base64") return null
            keys.decrypt(Base64.getDecoder().decode(json.getString("message")))
        } catch (_: org.json.JSONException) {
            null
        } catch (_: IllegalArgumentException) {
            null
        }
    }

    override fun onDestroy() {
        getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(networks)
        scope.cancel()
        closeStream()
        super.onDestroy()
    }
}

class ResumeAlerts : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action == Intent.ACTION_BOOT_COMPLETED || intent.action == Intent.ACTION_MY_PACKAGE_REPLACED) {
            AlertService.start(context)
        }
    }
}
