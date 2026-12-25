package localretail.phone

import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import androidx.core.content.FileProvider
import java.io.File
import java.net.URLEncoder
import localretail.core.DuesReminder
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

/**
 * The link that opens a customer's chat with the words typed in it; none without a whole number.
 * Android writes the links an app opens into the phone's system log, and `logged` is how it
 * writes one. Android 16 keeps a web link whole there, so WhatsApp's own address is used; older
 * ones keep that one whole and shorten a web link to its host, so there it is wa.me.
 */
internal fun chatLink(phone: String, words: String, logged: (String) -> String): String? {
    if (chatOf(phone) == null) return null
    // A form's plus sign for a space would show in the message.
    val text = URLEncoder.encode(words, "UTF-8").replace("+", "%20")
    val own = "whatsapp://send?phone=$phone&text=$text"
    return if (phone in logged(own)) "https://wa.me/$phone?text=$text" else own
}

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

/**
 * Opens the customer's chat with the reminder typed in, saved in the phone's contacts or not;
 * the owner presses send there. Only ever in WhatsApp itself: a browser would keep the number
 * and the words.
 */
internal fun openChat(context: Context, reminder: DuesReminder, app: WhatsApp): Boolean {
    fun view(link: String) = Intent(Intent.ACTION_VIEW, Uri.parse(link)).setPackage(app.id)
    // An intent's own words are the ones Android logs.
    val link = chatLink(reminder.phone, reminder.words) { view(it).toString() } ?: return false
    return try {
        context.startActivity(view(link))
        true
    } catch (_: ActivityNotFoundException) {
        false
    }
}
