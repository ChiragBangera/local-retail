package localretail.phone

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import java.io.File
import java.security.KeyStore
import java.util.Base64
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** One PC per phone. Only the opaque reconnect record goes to disk, never a QR or bill. */
internal class PairingStore(context: Context) {
    private val file = AtomicFile(File(context.noBackupFilesDir, "counter.bin"))
    private val alias = "localretail.counter.v1"

    @Volatile var saved = file.baseFile.exists()
        private set

    private fun store() = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    private fun createKey(): SecretKey {
        val spec = KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").run {
            init(spec)
            generateKey()
        }
    }

    @Synchronized fun save(record: ByteArray) {
        try {
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.ENCRYPT_MODE, createKey())
            val sealed = cipher.doFinal(record)
            val out = file.startWrite()
            try {
                out.write(cipher.iv.size)
                out.write(cipher.iv)
                out.write(sealed)
                file.finishWrite(out)
                saved = true
            } catch (e: Exception) {
                file.failWrite(out)
                throw e
            }
        } finally {
            record.fill(0)
        }
    }

    @Synchronized fun read(): ByteArray {
        val data = file.readFully()
        val size = data.first().toInt()
        require(size in 12..16 && data.size > size + 17)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, store().getKey(alias, null), GCMParameterSpec(128, data, 1, size))
        return cipher.doFinal(data, size + 1, data.size - size - 1)
    }

    // Separate authenticated data prevents an alert record being used as PC credentials.
    fun protectAlerts(keys: WebPush): String {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, store().getKey(alias, null))
        cipher.updateAAD("approval-alerts-v1".encodeToByteArray())
        require(cipher.iv.size == 12)
        val record = keys.export()
        return try {
            Base64.getEncoder().encodeToString(cipher.iv + cipher.doFinal(record))
        } finally {
            record.fill(0)
        }
    }

    fun readAlerts(value: String): WebPush {
        val data = Base64.getDecoder().decode(value)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, store().getKey(alias, null), GCMParameterSpec(128, data, 0, 12))
        cipher.updateAAD("approval-alerts-v1".encodeToByteArray())
        val record = cipher.doFinal(data, 12, data.size - 12)
        return try { WebPush.restore(record) } finally { record.fill(0) }
    }

    @Synchronized fun forget() {
        store().deleteEntry(alias)
        file.delete()
        saved = false
    }
}
