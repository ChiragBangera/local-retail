package localretail.phone

import java.io.File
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
