package localretail.phone

import java.io.File
import java.net.URLDecoder
import java.nio.file.Files
import localretail.core.SharedBill
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ShareTest {
    private val cache: File = Files.createTempDirectory("share").toFile()

    @Test
    fun aChatOpensOnlyForAWholeMobileNumber() {
        assertEquals("919800000000@s.whatsapp.net", chatOf("919800000000"))
        for (wrong in listOf("", "9800000000", "91980000000", "+91980000000", "449800000000")) assertNull(wrong, chatOf(wrong))
    }

    @Test
    fun aReminderOpensTheChatWithItsWordsWhole() {
        val words = "Namaste Asha, ₹2,450.00 is pending & due + soon #1? 100%\nನಮಸ್ಕಾರ नमस्ते"
        val link = requireNotNull(chatLink("919800000000", words, ::newer))
        val (chat, text) = link.split("&text=")
        assertEquals("whatsapp://send?phone=919800000000", chat)
        assertTrue(link, text.all { it.code < 128 && it !in " +&#?\n" })
        assertEquals(words, URLDecoder.decode(text, "UTF-8"))
        assertTrue("a space is not a plus: WhatsApp would show it", chatLink("919800000000", "a b", ::newer)!!.endsWith("a%20b"))
        for (wrong in listOf("", "9800000000", "+919800000000", "449800000000")) assertNull(wrong, chatLink(wrong, words, ::newer))
    }

    /** Android 8 to about 11 log all of a link that is not a web one; later ones only its host. */
    private fun older(link: String) = if (link.startsWith("https:")) newer(link) else link
    private fun newer(link: String) = link.substringBefore("//") + "//" + link.substringAfter("//").substringBefore("/").substringBefore("?") + "/..."

    @Test
    fun noAndroidWritesTheNumberInItsLog() {
        for (log in listOf(::older, ::newer)) {
            val link = requireNotNull(chatLink("919800000000", "Namaste Asha", log))
            assertTrue(link, "9800000000" in link && "9800000000" !in log(link))
        }
        assertEquals("https://wa.me/919800000000?text=a%20%26%20b", chatLink("919800000000", "a & b", ::older))
    }

    @Test
    fun thePdfKeepsAPlainNameInsideTheFolder() {
        assertEquals("INV-2026-27-0001.pdf", BillFile.name("INV-2026-27-0001.pdf"))
        assertEquals("passwd.pdf", BillFile.name("../../passwd"))
        assertEquals("Bill.pdf", BillFile.name(""))
        assertEquals("Bill.pdf", BillFile.name(".."))
    }

    @Test
    fun onlyTheLastBillIsKeptAndNotForLong() {
        fun bill(name: String) = SharedBill(name, "Bill", "", byteArrayOf(1, 2, 3))
        val first = BillFile.save(cache, bill("A.pdf"))
        val second = BillFile.save(cache, bill("B.pdf"))
        assertTrue(!first.exists() && second.readBytes().size == 3)
        BillFile.clear(cache, second.lastModified() + 1_000)
        assertTrue(second.exists())
        BillFile.clear(cache, second.lastModified() + BillFile.KEPT_MS)
        assertTrue(!second.exists())
    }
}
