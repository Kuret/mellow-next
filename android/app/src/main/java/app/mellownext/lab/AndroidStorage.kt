package app.mellownext.lab

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import app.mellownext.core.DeviceStorage
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

private const val PROVIDER = "AndroidKeyStore"
private const val ALIAS = "app.mellownext.device.v1"
private const val NONCE = 12

private fun platformKey(create: Boolean): SecretKey? {
    val store = KeyStore.getInstance(PROVIDER).apply { load(null) }
    if (store.containsAlias(ALIAS)) return store.getKey(ALIAS, null) as? SecretKey
    if (!create) return null
    val parameters =
        KeyGenParameterSpec.Builder(
                ALIAS,
                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
            )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setRandomizedEncryptionRequired(true)
            .build()
    return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, PROVIDER).run {
        init(parameters)
        generateKey()
    }
}

/** Only an independent file key reaches this boundary. The platform generates the GCM IV. */
internal class AndroidStorage(private val secret: (Boolean) -> SecretKey? = ::platformKey) :
    DeviceStorage {
    @Synchronized
    override fun protect(slot: String, key: ByteArray): ByteArray? {
        return try {
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.ENCRYPT_MODE, secret(true) ?: return null)
            cipher.updateAAD(slot.toByteArray())
            val iv = cipher.iv
            if (iv.size != NONCE) return null
            iv + cipher.doFinal(key)
        } catch (_: Exception) {
            null
        } finally {
            key.fill(0)
        }
    }

    @Synchronized
    override fun recover(slot: String, wrapped: ByteArray): ByteArray? {
        if (wrapped.size < NONCE + 16) return null
        return try {
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            val params = GCMParameterSpec(128, wrapped, 0, NONCE)
            cipher.init(Cipher.DECRYPT_MODE, secret(false) ?: return null, params)
            cipher.updateAAD(slot.toByteArray())
            cipher.doFinal(wrapped, NONCE, wrapped.size - NONCE)
        } catch (_: Exception) {
            null
        }
    }
}
