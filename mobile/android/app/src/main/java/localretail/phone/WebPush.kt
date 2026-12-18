package localretail.phone

import java.math.BigInteger
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.PrivateKey
import java.security.SecureRandom
import java.security.interfaces.ECPrivateKey
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec
import java.security.spec.ECPoint
import java.security.spec.ECPublicKeySpec
import java.security.spec.PKCS8EncodedKeySpec
import java.util.Base64
import javax.crypto.Cipher
import javax.crypto.KeyAgreement
import javax.crypto.Mac
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

/** Only the pairing's public subscription goes to the PC. Never log an endpoint or key. */
internal class WebPush private constructor(
    val topic: String,
    private val publicKey: ByteArray,
    private val privateKey: PrivateKey,
    private val secret: ByteArray,
) {
    val endpoint get() = "https://ntfy.sh/$topic?up=1"
    val public get() = encode(publicKey)
    val auth get() = encode(secret)

    // Stored inside the pairing's authenticated, Keystore-encrypted envelope.
    fun export() = "$topic:$public:$auth:${encode(privateKey.encoded)}".encodeToByteArray()

    companion object {
        private val random = SecureRandom()
        private val alphabet = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ"
        private fun encode(bytes: ByteArray) = Base64.getUrlEncoder().withoutPadding().encodeToString(bytes)
        private fun decode(text: String) = Base64.getUrlDecoder().decode(text)
        private fun coordinate(value: BigInteger): ByteArray {
            val bytes = value.toByteArray()
            return (ByteArray(32) + bytes).copyOfRange(bytes.size, bytes.size + 32)
        }

        fun create(): WebPush {
            val pair = KeyPairGenerator.getInstance("EC").apply {
                initialize(ECGenParameterSpec("secp256r1"), random)
            }.generateKeyPair()
            val point = (pair.public as ECPublicKey).w
            val topic = buildString {
                append("up")
                repeat(12) { append(alphabet[random.nextInt(alphabet.length)]) }
            }
            return WebPush(topic, byteArrayOf(4) + coordinate(point.affineX) + coordinate(point.affineY),
                pair.private, ByteArray(16).also(random::nextBytes))
        }

        fun restore(record: ByteArray): WebPush {
            val parts = record.decodeToString().split(':')
            require(parts.size == 4 && parts[0].matches(Regex("up[a-zA-Z0-9]{12}")))
            val key = KeyFactory.getInstance("EC").generatePrivate(PKCS8EncodedKeySpec(decode(parts[3])))
            return WebPush(parts[0], decode(parts[1]), key, decode(parts[2]))
        }

        // RFC 5869, all three expansions fit in one SHA-256 block.
        private fun derive(salt: ByteArray, input: ByteArray, info: ByteArray, size: Int): ByteArray {
            val mac = Mac.getInstance("HmacSHA256")
            mac.init(SecretKeySpec(salt, "HmacSHA256"))
            mac.init(SecretKeySpec(mac.doFinal(input), "HmacSHA256"))
            return mac.doFinal(info + 1.toByte()).copyOf(size)
        }
    }

    // RFC 8291, the single final aes128gcm record sent by retail_link.
    fun decrypt(body: ByteArray): ByteArray? = try {
        require(body.size in 104..231 && body[20] == 65.toByte() && body[21] == 4.toByte())
        require(body.copyOfRange(16, 20).contentEquals(byteArrayOf(0, 0, 16, 0)))
        val salt = body.copyOfRange(0, 16)
        val server = body.copyOfRange(21, 86)
        val point = ECPoint(BigInteger(1, server.copyOfRange(1, 33)), BigInteger(1, server.copyOfRange(33, 65)))
        val spec = ECPublicKeySpec(point, (privateKey as ECPrivateKey).params)
        val peer = KeyFactory.getInstance("EC").generatePublic(spec)
        val shared = KeyAgreement.getInstance("ECDH").run {
            init(privateKey)
            doPhase(peer, true)
            generateSecret()
        }
        val ikm = derive(secret, shared, "WebPush: info\u0000".encodeToByteArray() + publicKey + server, 32)
        val key = derive(salt, ikm, "Content-Encoding: aes128gcm\u0000".encodeToByteArray(), 16)
        val nonce = derive(salt, ikm, "Content-Encoding: nonce\u0000".encodeToByteArray(), 12)
        val clear = Cipher.getInstance("AES/GCM/NoPadding").run {
            init(Cipher.DECRYPT_MODE, SecretKeySpec(key, "AES"), GCMParameterSpec(128, nonce))
            doFinal(body, 86, body.size - 86)
        }
        require(clear.last() == 2.toByte())
        clear.copyOf(clear.size - 1)
    } catch (_: Exception) {
        null
    }
}
