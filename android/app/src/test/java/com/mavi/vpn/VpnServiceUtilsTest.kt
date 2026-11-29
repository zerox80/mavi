package com.mavi.vpn

import org.junit.Assert.assertEquals
import org.junit.Test

class VpnServiceUtilsTest {
    @Test
    fun missingOrBlankPortFallsBackToDefault() {
        for (port in listOf(null, "", "   ")) {
            assertEquals(DEFAULT_SERVER_PORT, portOrDefault(port))
        }
    }

    @Test
    fun enteredPortIsKeptWithoutSurroundingWhitespace() {
        assertEquals("443", portOrDefault("443"))
        assertEquals("443", portOrDefault(" 443 "))
    }

    @Test
    fun blankPortNeverProducesAnEmptyEndpointPort() {
        assertEquals("vpn.example.com:10443", buildEndpoint("vpn.example.com", ""))
        assertEquals("[2001:db8::1]:10443", buildEndpoint("2001:db8::1", " "))
        assertEquals("[2001:db8::1]:10443", buildEndpoint("[2001:db8::1]", ""))
    }

    @Test
    fun explicitPortsAreUnchanged() {
        assertEquals("vpn.example.com:443", buildEndpoint("vpn.example.com", "443"))
        assertEquals("vpn.example.com:8443", buildEndpoint("vpn.example.com:8443", ""))
        assertEquals("[2001:db8::1]:8443", buildEndpoint("[2001:db8::1]:8443", "443"))
    }
}
