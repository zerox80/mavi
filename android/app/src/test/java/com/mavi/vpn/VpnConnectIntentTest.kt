package com.mavi.vpn

import android.content.Intent
import com.mavi.vpn.data.MemoryPreferences
import com.mavi.vpn.data.PrefsManager
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [31], manifest = Config.NONE)
class VpnConnectIntentTest {
    private val memory = MemoryPreferences()
    private val prefs = PrefsManager(memory.prefs, memory.secrets)

    private fun connect(port: String?): VpnStartRequest? {
        val intent =
            Intent("CONNECT")
                .putExtra("IP", "vpn.example.com")
                .putExtra("TOKEN", "test-credential")
        if (port != null) intent.putExtra("PORT", port)
        return resolveVpnStartRequest(intent, prefs)
    }

    @Test
    fun clearedPortFieldConnectsToDefaultPort() {
        // MainActivity always sends the extra, so a cleared field arrives as "".
        val request = connect(port = "")

        assertEquals(DEFAULT_SERVER_PORT, request?.port)
        assertEquals(DEFAULT_SERVER_PORT, prefs.savedPort)
    }

    @Test
    fun missingPortExtraConnectsToDefaultPort() {
        assertEquals(DEFAULT_SERVER_PORT, connect(port = null)?.port)
    }

    @Test
    fun enteredPortIsUsedAndSaved() {
        assertEquals("443", connect(port = "443")?.port)
        assertEquals("443", prefs.savedPort)
    }
}
