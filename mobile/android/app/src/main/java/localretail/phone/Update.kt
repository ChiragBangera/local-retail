package localretail.phone

import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.os.SystemClock
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.core.content.FileProvider
import androidx.core.content.pm.PackageInfoCompat
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.net.URL
import java.security.DigestInputStream
import java.security.MessageDigest
import javax.net.ssl.HttpsURLConnection
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import localretail.phone.ui.ActionButton
import localretail.phone.ui.colours

private const val RELEASES = "https://github.com/ChiragBangera/local-retail/releases/download"

/** One line that scripts/publish-phone.sh replaces with each version; its address never changes. */
private const val FEED = "$RELEASES/android/phone-latest.txt"

/** Looked for when the app is opened, but not again within this long. */
private const val CHECK_AGAIN_MS = 60 * 60_000L

/** The newest phone app, as the feed names it: `LRA1 <versionCode> <version> <bytes> <sha256>`. */
internal data class AppRelease(val code: Long, val version: String, val bytes: Long, val sha256: String) {
    val url get() = "$RELEASES/android-v$version/local-retail-owner.apk"

    companion object {
        private val versions = Regex("[0-9]{1,4}(\\.[0-9]{1,4}){1,3}")
        private val sums = Regex("[0-9a-f]{64}")

        fun parse(text: String): AppRelease? {
            val parts = text.trim().split(' ')
            if (parts.size < 5 || parts[0] != "LRA1") return null
            val code = parts[1].toLongOrNull()?.takeIf { it > 0 } ?: return null
            val bytes = parts[3].toLongOrNull()?.takeIf { it in 1..300_000_000 } ?: return null
            if (!versions.matches(parts[2]) || !sums.matches(parts[4])) return null
            return AppRelease(code, parts[2], bytes, parts[4])
        }
    }
}

/** The downloaded app, in the app's own cache until it is installed. */
internal object UpdateFile {
    private fun folder(cache: File) = File(cache, "update")
    private fun file(cache: File, release: AppRelease) = File(folder(cache), "local-retail-${release.version}.apk")

    /** Keeps what arrives only when it is exactly the file the feed names. */
    fun receive(cache: File, release: AppRelease, input: InputStream, percent: (Int) -> Unit): File? {
        clear(cache)
        if (!folder(cache).mkdirs()) return null
        val part = File(folder(cache), "part")
        var total = 0L
        var shown = -1
        part.outputStream().use { out ->
            val buffer = ByteArray(64 * 1024)
            while (true) {
                val n = input.read(buffer)
                if (n < 0) break
                total += n
                if (total > release.bytes) break
                out.write(buffer, 0, n)
                val now = (total * 100 / release.bytes).toInt()
                if (now != shown) percent(now)
                shown = now
            }
        }
        part.renameTo(file(cache, release))
        return ready(cache, release) ?: null.also { clear(cache) }
    }

    fun ready(cache: File, release: AppRelease): File? {
        val file = file(cache, release)
        if (file.length() != release.bytes) return null
        val digest = MessageDigest.getInstance("SHA-256")
        DigestInputStream(file.inputStream(), digest).use { input ->
            val buffer = ByteArray(64 * 1024)
            while (input.read(buffer) >= 0) Unit
        }
        return file.takeIf { digest.digest().joinToString("") { "%02x".format(it) } == release.sha256 }
    }

    fun clear(cache: File) {
        folder(cache).deleteRecursively()
    }
}

internal sealed interface AppUpdate {
    data object None : AppUpdate
    data object Here : AppUpdate
    data class Loading(val percent: Int) : AppUpdate
    data object Failed : AppUpdate
}

/** Finds a newer phone app on GitHub, downloads it when asked, and hands it to Android to install. */
internal class Updates(private val context: Context, private val scope: CoroutineScope) {
    private val _state = MutableStateFlow<AppUpdate>(AppUpdate.None)
    val state: StateFlow<AppUpdate> = _state
    private var release: AppRelease? = null
    private var checked = 0L
    private var looking: Job? = null
    private var installing: Job? = null

    private fun mine(): Long = PackageInfoCompat.getLongVersionCode(context.packageManager.getPackageInfo(context.packageName, 0))

    /** Without internet nothing is said: it is looked for again the next time the app is opened. */
    fun look() {
        val now = SystemClock.elapsedRealtime()
        if (looking?.isActive == true || installing?.isActive == true || (checked > 0 && now - checked < CHECK_AGAIN_MS)) return
        looking = scope.launch(Dispatchers.IO) { read() }
    }

    private fun read() {
        val found = try {
            open(FEED) { AppRelease.parse(it.start(1024).decodeToString()) }
        } catch (_: IOException) {
            null
        } ?: return
        checked = SystemClock.elapsedRealtime()
        release = found.takeIf { it.code > mine() }
        if (release == null) UpdateFile.clear(context.cacheDir)
        _state.value = if (release == null) AppUpdate.None else AppUpdate.Here
    }

    fun install(visible: () -> Boolean) {
        if (installing?.isActive == true) return
        installing = scope.launch(Dispatchers.IO) {
            looking?.join()
            if (checked == 0L) read()
            val wanted = release ?: return@launch
            val file = UpdateFile.ready(context.cacheDir, wanted) ?: try {
                _state.value = AppUpdate.Loading(0)
                open(wanted.url) { input -> UpdateFile.receive(context.cacheDir, wanted, input) { _state.value = AppUpdate.Loading(it) } }
            } catch (_: IOException) {
                null
            }
            if (file == null || !ours(file)) {
                UpdateFile.clear(context.cacheDir)
                checked = 0
                _state.value = AppUpdate.Failed
                return@launch
            }
            _state.value = if (!visible() || openInstaller(file)) AppUpdate.Here else AppUpdate.Failed
        }
    }

    /** This app and newer. Android itself refuses one signed with another key. */
    private fun ours(file: File): Boolean {
        val about = context.packageManager.getPackageArchiveInfo(file.path, 0) ?: return false
        return about.packageName == context.packageName && PackageInfoCompat.getLongVersionCode(about) > mine()
    }

    /** Android asks once to allow installs from this app, then asks to update it. */
    private fun openInstaller(file: File): Boolean {
        val uri = FileProvider.getUriForFile(context, "${context.packageName}.files", file)
        val view = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(uri, "application/vnd.android.package-archive")
            clipData = ClipData.newRawUri(null, uri)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        return try {
            context.startActivity(view)
            true
        } catch (_: ActivityNotFoundException) {
            false
        }
    }

    private fun <T> open(address: String, read: (InputStream) -> T): T {
        val connection = URL(address).openConnection() as HttpsURLConnection
        connection.connectTimeout = 12_000
        connection.readTimeout = 30_000
        connection.useCaches = false
        try {
            if (connection.responseCode != 200) throw IOException("${connection.responseCode}")
            return connection.inputStream.use(read)
        } finally {
            connection.disconnect()
        }
    }
}

private fun InputStream.start(most: Int): ByteArray {
    val all = ByteArray(most)
    var size = 0
    while (size < most) {
        val n = read(all, size, most - size)
        if (n < 0) break
        size += n
    }
    return all.copyOf(size)
}

/** Nothing until there is a newer version. */
@Composable
internal fun UpdateButton(update: AppUpdate, modifier: Modifier = Modifier, onUpdate: () -> Unit) {
    if (update == AppUpdate.None) return
    val c = colours
    val failed = update == AppUpdate.Failed
    ActionButton(
        onUpdate, if (failed) c.surface else c.accentSoft, if (failed) c.danger else c.accent, modifier.fillMaxWidth(),
        icon = if (failed) R.drawable.ic_refresh_cw else R.drawable.ic_download, enabled = update !is AppUpdate.Loading,
    ) {
        Text(when (update) {
            is AppUpdate.Loading -> "Downloading · ${update.percent}%"
            AppUpdate.Failed -> "Update failed · Try again"
            else -> "Update app"
        }, modifier = if (failed) Modifier.semantics { liveRegion = LiveRegionMode.Polite } else Modifier)
    }
}
