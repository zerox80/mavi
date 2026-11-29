package com.mavi.vpn.data

import org.junit.Assert.assertEquals
import org.junit.Test

class PrefsManagerTest {
    @Test
    fun sanitizeVpnMtuKeepsDisabledAndSupportedValues() {
        assertEquals(0, sanitizeVpnMtu(0))
        assertEquals(1280, sanitizeVpnMtu(1280))
        assertEquals(1360, sanitizeVpnMtu(1360))
    }

    @Test
    fun savedPortFallsBackToDefaultWhenUnsetOrBlank() {
        val memory = MemoryPreferences()
        val prefs = PrefsManager(memory.prefs, memory.secrets)
        assertEquals("10443", prefs.savedPort)

        // A cleared Port field is saved as "", which a system restart reads back.
        prefs.savedPort = ""
        assertEquals("10443", prefs.savedPort)

        prefs.savedPort = "443"
        assertEquals("443", prefs.savedPort)
    }

    @Test
    fun sanitizeVpnMtuFallsBackForUnsupportedValues() {
        assertEquals(0, sanitizeVpnMtu(-1))
        assertEquals(0, sanitizeVpnMtu(1))
        assertEquals(0, sanitizeVpnMtu(1279))
        assertEquals(0, sanitizeVpnMtu(1361))
        assertEquals(0, sanitizeVpnMtu(Int.MAX_VALUE))
    }
}
