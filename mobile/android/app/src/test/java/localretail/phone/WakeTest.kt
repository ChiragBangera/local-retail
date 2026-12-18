package localretail.phone

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.unifiedpush.android.connector.data.PushMessage

class WakeTest {
    private val now = 1_800_000_000_000L
    private val id = "a123-0123456789abcdef01234567"
    private val until = now / 1000 + 300
    private fun parse(text: String, encrypted: Boolean = true, latest: Long = 0) =
        Wake.parse(PushMessage(text.encodeToByteArray(), encrypted), latest, now)

    @Test fun acceptsFreshRequestAndDismissal() {
        assertEquals(Wake(now, until, id), parse("LR1:$now:$until:$id"))
        assertEquals(Wake(now, 0, id), parse("LR1:$now:0:$id"))
    }

    @Test fun rejectsUntrustedOrMalformedMessages() {
        assertNull(parse("LR1:$now:$until:$id", encrypted = false))
        assertNull(parse("LR1:$now:$until:unknown"))
        assertNull(parse("LR1:$now:$until:$id:extra"))
        assertNull(parse("LR2:$now:$until:$id"))
        assertNull(parse("LR1:$now:$until:" + "a".repeat(256)))
    }

    @Test fun ignoresReplaysDelayedRequestsAndInvalidDeadlines() {
        assertNull(parse("LR1:$now:$until:$id", latest = now))
        assertNull(parse("LR1:$now:0:$id", latest = now + 10))
        assertNull(parse("LR1:$now:${now / 1000}:$id"))
        assertNull(parse("LR1:$now:${until + 61}:$id"))
        assertNull(parse("LR1:${now + 60_001}:$until:$id"))
        assertNull(parse("LR1:${now - 360_001}:0:$id"))
    }
}
