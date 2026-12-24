package me.codingxiaoheng.pentoolbox.core

import android.content.Context
import android.util.Base64
import java.io.File
import java.math.BigInteger
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.KeyFactory
import java.security.KeyPair
import java.security.KeyPairGenerator
import java.security.Signature
import java.security.interfaces.RSAPublicKey
import java.security.spec.PKCS8EncodedKeySpec
import java.security.spec.X509EncodedKeySpec

class AdbRsaAuthenticator(context: Context) : AdbAuthBridge {
    private val privFile = File(context.filesDir, "adb_key.pkcs8")
    private val pubFile = File(context.filesDir, "adb_key.pub")

    private val keyPair: KeyPair by lazy { loadOrGenerate() }

    private fun loadOrGenerate(): KeyPair {
        if (privFile.exists() && pubFile.exists()) {
            try {
                val kf = KeyFactory.getInstance("RSA")
                val priv = kf.generatePrivate(PKCS8EncodedKeySpec(privFile.readBytes()))
                val pub = kf.generatePublic(X509EncodedKeySpec(pubFile.readBytes()))
                return KeyPair(pub, priv)
            } catch (_: Exception) {
                // Regenerate if corrupted
            }
        }
        val kpg = KeyPairGenerator.getInstance("RSA")
        kpg.initialize(2048)
        val pair = kpg.generateKeyPair()
        privFile.writeBytes(pair.private.encoded)
        pubFile.writeBytes(pair.public.encoded)
        return pair
    }

    override fun signToken(token: ByteArray): ByteArray {
        // Android adbd sends a 20-byte pre-hashed SHA-1 token; prepend the 15-byte ASN.1 DigestInfo
        // header and sign with NONEwithRSA (avoid SHA1withRSA which would double-hash).
        val digestInfo = byteArrayOf(
            0x30, 0x21, 0x30, 0x09, 0x06, 0x05, 0x2b, 0x0e,
            0x03, 0x02, 0x1a, 0x05, 0x00, 0x04, 0x14,
        )
        val payload = ByteArray(digestInfo.size + token.size)
        System.arraycopy(digestInfo, 0, payload, 0, digestInfo.size)
        System.arraycopy(token, 0, payload, digestInfo.size, token.size)

        val sig = Signature.getInstance("NONEwithRSA")
        sig.initSign(keyPair.private)
        sig.update(payload)
        return sig.sign()
    }

    override fun getAdbPublicKeyBytes(): ByteArray {
        val rsaPub = keyPair.public as RSAPublicKey
        val struct = encodeAndroidRsaPublicKey(rsaPub)
        val b64 = Base64.encodeToString(struct, Base64.NO_WRAP)
        return "$b64 rkrescue@android\u0000".toByteArray(Charsets.US_ASCII)
    }

    companion object {
        internal fun encodeAndroidRsaPublicKey(pub: RSAPublicKey): ByteArray {
            val n = pub.modulus
            val e = pub.publicExponent.toInt()
            val words = 64 // 2048 / 32
            val r32 = BigInteger.ONE.shiftLeft(32)
            val r = BigInteger.ONE.shiftLeft(words * 32)
            val rr = r.multiply(r).mod(n)
            val n0inv = r32.subtract(n.mod(r32).modInverse(r32)).mod(r32).toLong()

            val buf = ByteBuffer.allocate(4 + 4 + words * 4 + words * 4 + 4)
                .order(ByteOrder.LITTLE_ENDIAN)
            buf.putInt(words)
            buf.putInt(n0inv.toInt())
            putBigIntLe(buf, n, words * 4)
            putBigIntLe(buf, rr, words * 4)
            buf.putInt(e)
            return buf.array()
        }

        private fun putBigIntLe(buf: ByteBuffer, value: BigInteger, sizeBytes: Int) {
            val be = value.toByteArray()
            val out = ByteArray(sizeBytes)
            var outIdx = 0
            for (i in be.size - 1 downTo 0) {
                if (outIdx >= sizeBytes) break
                out[outIdx++] = be[i]
            }
            buf.put(out)
        }
    }
}
