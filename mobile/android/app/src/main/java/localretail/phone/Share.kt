package localretail.phone

import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import androidx.core.content.FileProvider
import java.io.File
import localretail.core.SharedBill

/** WhatsApp and WhatsApp Business, by package. Also in the manifest's `queries`. */
internal enum class WhatsApp(val id: String, val label: String) {
    Personal("com.whatsapp", "WhatsApp"),
    Business("com.whatsapp.w4b", "WhatsApp Business"),
}

/** The bill's PDF on its way to WhatsApp: a copy in the app's own cache, removed soon after. */
internal object BillFile {
    /** Long enough to pick a chat and press send. */
    const val KEPT_MS = 10 * 60_000L

    private fun folder(cache: File) = File(cache, "share")

    /** Only a plain file name reaches the disk, whatever the shop PC called it. */
    fun name(asked: String): String {
        val plain = asked.substringAfterLast('/').map { if (it.isLetterOrDigit() || it in "-_ .") it else '-' }.joinToString("").trim(' ', '.')
        return plain.removeSuffix(".pdf").take(60).ifBlank { "Bill" } + ".pdf"
    }

    fun save(cache: File, bill: SharedBill): File {
        val dir = folder(cache)
        dir.deleteRecursively()
        check(dir.mkdirs())
        return File(dir, name(bill.file)).apply { writeBytes(bill.pdf) }
    }

    fun clear(cache: File, now: Long = System.currentTimeMillis()) {
        folder(cache).listFiles()?.filter { now - it.lastModified() !in 0 until KEPT_MS }?.forEach { it.delete() }
    }
}

/** The chat WhatsApp opens for a number; none when it is not an Indian mobile number with 91. */
internal fun chatOf(phone: String): String? =
    phone.takeIf { it.length == 12 && it.startsWith("91") && it.all(Char::isDigit) }?.plus("@s.whatsapp.net")

internal fun installed(context: Context): List<WhatsApp> = WhatsApp.entries.filter {
    try {
        context.packageManager.getPackageInfo(it.id, 0)
        true
    } catch (_: PackageManager.NameNotFoundException) {
        false
    }
}

/**
 * Opens WhatsApp with the PDF attached, on the customer's chat when the bill has a number;
 * the owner presses send there. Without WhatsApp, Android's own share sheet opens.
 */
internal fun openBill(context: Context, bill: SharedBill, file: File, app: WhatsApp?): Boolean {
    val uri = FileProvider.getUriForFile(context, "${context.packageName}.files", file)
    val send = Intent(Intent.ACTION_SEND).apply {
        type = "application/pdf"
        putExtra(Intent.EXTRA_STREAM, uri)
        putExtra(Intent.EXTRA_TEXT, bill.words)
        clipData = ClipData.newRawUri(null, uri)
        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        if (app != null) {
            setPackage(app.id)
            chatOf(bill.phone)?.let { putExtra("jid", it) }
        }
    }
    return try {
        context.startActivity(if (app == null) Intent.createChooser(send, null) else send)
        true
    } catch (_: ActivityNotFoundException) {
        false
    }
}
