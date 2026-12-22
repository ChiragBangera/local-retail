package localretail.phone

import java.io.ByteArrayInputStream
import java.io.File
import java.nio.file.Files
import java.security.MessageDigest
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class UpdateTest {
    private val cache: File = Files.createTempDirectory("update").toFile()
    private val app = ByteArray(200_000) { (it % 251).toByte() }
    private val sha = MessageDigest.getInstance("SHA-256").digest(app).joinToString("") { "%02x".format(it) }
    private fun release(bytes: Int = app.size, sum: String = sha) = AppRelease(5, "1.1.3", bytes.toLong(), sum)

    @Test
    fun theFeedNamesTheVersionAndWhereItIs() {
        val found = AppRelease.parse("LRA1 5 1.1.3 200000 $sha\n")!!
        assertEquals(release(), found)
        assertEquals("https://github.com/ChiragBangera/local-retail/releases/download/android-v1.1.3/local-retail-owner.apk", found.url)
    }

    @Test
    fun aLaterFeedMayAddFieldsThatThisAppSkips() {
        assertNotNull(AppRelease.parse("LRA1 5 1.1.3 200000 $sha more later"))
    }

    @Test
    fun anythingElseIsNoUpdate() {
        for (wrong in listOf(
            "", "<html>", "LRA2 5 1.1.3 200000 $sha", "LRA1 x 1.1.3 200000 $sha", "LRA1 0 1.1.3 200000 $sha",
            "LRA1 5 ../../other 200000 $sha", "LRA1 5 1.1.3 0 $sha", "LRA1 5 1.1.3 999999999999 $sha",
            "LRA1 5 1.1.3 200000 abc", "LRA1 5 1.1.3 200000",
        )) assertNull(wrong, AppRelease.parse(wrong))
    }

    @Test
    fun theWholeAppIsKeptAndItsProgressCounted() {
        val seen = mutableListOf<Int>()
        val file = UpdateFile.receive(cache, release(), ByteArrayInputStream(app)) { seen += it }!!
        assertArrayEquals(app, file.readBytes())
        assertEquals(100, seen.last())
        assertEquals(seen.sorted().distinct(), seen)
        assertEquals(file, UpdateFile.ready(cache, release()))
    }

    @Test
    fun aDownloadThatStoppedEarlyIsThrownAway() {
        assertNull(UpdateFile.receive(cache, release(), ByteArrayInputStream(app.copyOf(150_000))) {})
        assertNull(UpdateFile.ready(cache, release()))
    }

    @Test
    fun aDifferentOrLongerFileIsThrownAway() {
        assertNull(UpdateFile.receive(cache, release(sum = "0".repeat(64)), ByteArrayInputStream(app)) {})
        assertNull(UpdateFile.receive(cache, release(), ByteArrayInputStream(app + 1)) {})
        assertNull(UpdateFile.ready(cache, release()))
    }

    @Test
    fun aFileChangedLaterIsNotInstalled() {
        val file = UpdateFile.receive(cache, release(), ByteArrayInputStream(app)) {}!!
        file.appendBytes(byteArrayOf(1))
        assertNull(UpdateFile.ready(cache, release()))
    }

    @Test
    fun clearingLeavesNothingBehind() {
        val file = UpdateFile.receive(cache, release(), ByteArrayInputStream(app)) {}!!
        UpdateFile.clear(cache)
        assertFalse(file.exists())
        assertTrue(cache.exists())
    }
}
