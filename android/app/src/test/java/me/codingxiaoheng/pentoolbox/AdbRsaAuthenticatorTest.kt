package me.codingxiaoheng.pentoolbox

import me.codingxiaoheng.pentoolbox.core.AdbRsaAuthenticator
import org.junit.Assert.assertEquals
import org.junit.Test
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.KeyPairGenerator
import java.security.interfaces.RSAPublicKey

class AdbRsaAuthenticatorTest {
    @Test
    fun androidRsaPublicKeyStructIs524BytesAndValidHeader() {
        val kpg = KeyPairGenerator.getInstance("RSA")
        kpg.initialize(2048)
        val pub = kpg.generateKeyPair().public as RSAPublicKey
        val encoded = AdbRsaAuthenticator.encodeAndroidRsaPublicKey(pub)
        assertEquals(524, encoded.size)
        val bb = ByteBuffer.wrap(encoded).order(ByteOrder.LITTLE_ENDIAN)
        assertEquals(64, bb.int) // words = 2048 / 32
        bb.position(520)
        assertEquals(pub.publicExponent.toInt(), bb.int)
    }
}
