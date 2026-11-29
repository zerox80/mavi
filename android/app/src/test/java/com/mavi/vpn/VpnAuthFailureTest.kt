package com.mavi.vpn

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class VpnAuthFailureTest {
    // Wording produced by the Rust core for the server's generic rejection.
    private val genericRejections =
        listOf(
            "Server rejected connection: Unauthorized",
            "Server rejected connection: HTTP 401 Unauthorized",
            "Server rejected connection: HTTP 503 Service Unavailable",
        )

    @Test
    fun genericServerRejectionIsRetryableNotAnAuthFailure() {
        // The server sends the same reply for bad credentials and for a full
        // session limit or IP pool, so it must never count as an auth failure.
        for (message in genericRejections) {
            assertTrue(message, isGenericServerRejection(message))
            assertFalse(message, isAuthFailure(message))
        }
    }

    @Test
    fun explicitAuthFailuresStayAuthFailures() {
        val explicitFailures =
            listOf(
                "AUTH_FAILED: Server returned HTML (camouflage response).",
                "auth_failed: server returned HTML instead of CONNECT-IP capsules",
                "Access Denied: Invalid Token",
                "Invalid Keycloak Token",
            )
        for (message in explicitFailures) {
            assertTrue(message, isAuthFailure(message))
            assertFalse(message, isGenericServerRejection(message))
        }
    }

    @Test
    fun transportErrorsAreNeitherRejectionNorAuthFailure() {
        for (message in listOf("", "connection timed out", "No reachable address for vpn.example.com:443")) {
            assertFalse(message, isGenericServerRejection(message))
            assertFalse(message, isAuthFailure(message))
        }
    }
}
