package localretail.phone

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import java.math.BigInteger
import java.security.AlgorithmParameters
import java.security.KeyFactory
import java.security.spec.ECGenParameterSpec
import java.security.spec.ECParameterSpec
import java.security.spec.ECPrivateKeySpec
import java.util.Base64

class WakeTest {
    private val now = 1_800_000_000_000L
    private val id = "a123-0123456789abcdef01234567"
    private val until = now / 1000 + 300
    private fun parse(text: String, latest: Long = 0) =
        Wake.parse(text.encodeToByteArray(), latest, now)

    @Test fun acceptsFreshRequestAndDismissal() {
        assertEquals(Wake(now, until, id), parse("LR1:$now:$until:$id"))
        assertEquals(Wake(now, 0, id), parse("LR1:$now:0:$id"))
    }

    @Test fun rejectsUntrustedOrMalformedMessages() {
        assertNull(WebPush.create().decrypt("LR1:$now:$until:$id".encodeToByteArray()))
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

    @Test fun builtInSubscriptionRoundTrip() {
        val keys = WebPush.create()
        val restored = WebPush.restore(keys.export())
        check(restored.endpoint.matches(Regex("https://ntfy[.]sh/up[A-Za-z0-9]{12}[?]up=1")))
        assertEquals(keys.endpoint, restored.endpoint)
        assertEquals(keys.public, restored.public)
        assertEquals(keys.auth, restored.auth)
        check(WebPush.create().endpoint != keys.endpoint)
    }

    @Test fun decryptsOnlyAuthenticRecordsForThisPhone() {
        // RFC 8291 Appendix A. All key material is the published example.
        fun bytes(value: String) = Base64.getUrlDecoder().decode(value)
        val params = AlgorithmParameters.getInstance("EC").apply {
            init(ECGenParameterSpec("secp256r1"))
        }.getParameterSpec(ECParameterSpec::class.java)
        val scalar = BigInteger(1, bytes("q1dXpw3UpT5VOmu_cf_v6ih07Aems3njxI-JWgLcM94"))
        val pk = KeyFactory.getInstance("EC").generatePrivate(ECPrivateKeySpec(scalar, params))
        val privateKey = Base64.getUrlEncoder().withoutPadding().encodeToString(pk.encoded)
        val publicKey = "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4"
        val keys = WebPush.restore("upTEST1234abcd:$publicKey:BTBZMqHH6r4Tts7J_aSIgg:$privateKey".encodeToByteArray())
        val body = bytes("DGv6ra1nlYgDCS1FRnbzlw") + byteArrayOf(0,0,16,0,65) +
            bytes("BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8") +
            bytes("8pfeW0KbunFT06SuDKoJH9Ql87S1QUrdirN6GcG7sFz1y1sqLgVi1VhjVkHsUoEsbI_0LpXMuGvnzQ")
        assertEquals("When I grow up, I want to be a watermelon", keys.decrypt(body)?.decodeToString())
        assertNull(WebPush.create().decrypt(body))
        assertNull(keys.decrypt(body.copyOf(90)))
        body[body.lastIndex] = 0
        assertNull(keys.decrypt(body))
    }
}
