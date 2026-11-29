package com.mavi.vpn

/** Mirrors `shared::session_errors::MARKER_SERVER_REJECTED` in the Rust core. */
private const val SERVER_REJECTED_MARKER = "server rejected connection"

/**
 * Explicit authentication failures (`AUTH_FAILED` from a camouflage/HTML reply,
 * or a server that names the invalid token). A bare "Unauthorized" is not one:
 * the server sends it for temporary capacity problems as well.
 */
internal fun isAuthFailure(message: String): Boolean {
    val normalized = message.lowercase()
    return normalized.contains("auth_failed") ||
        normalized.contains("access denied") ||
        normalized.contains("invalid token") ||
        normalized.contains("invalid keycloak token")
}

/**
 * Generic server rejection. The server answers bad credentials and temporary
 * capacity or infrastructure failures (session limit, IP pool, JWKS, rate
 * limit) identically, so it must be retried and never stop the VPN by itself.
 */
internal fun isGenericServerRejection(message: String): Boolean = message.contains(SERVER_REJECTED_MARKER, ignoreCase = true)
