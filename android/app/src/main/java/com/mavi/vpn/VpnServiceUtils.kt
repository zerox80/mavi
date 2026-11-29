package com.mavi.vpn

internal const val DEFAULT_SERVER_PORT = "10443"

/**
 * A missing or blank port (e.g. a cleared Port field) means the default port.
 * Passing it through would build a "host:" endpoint that can never resolve.
 */
internal fun portOrDefault(port: String?): String = port?.trim()?.takeIf { it.isNotEmpty() } ?: DEFAULT_SERVER_PORT

internal fun buildEndpoint(host: String, port: String): String {
    val trimmedHost = host.trim()
    val effectivePort = portOrDefault(port)
    if (trimmedHost.startsWith("[") && trimmedHost.contains("]")) {
        val suffix = trimmedHost.substringAfter("]", "")
        return if (suffix.startsWith(":")) trimmedHost else "$trimmedHost:$effectivePort"
    }

    val colonCount = trimmedHost.count { it == ':' }
    return when {
        colonCount == 0 -> "$trimmedHost:$effectivePort"
        colonCount == 1 -> trimmedHost
        else -> "[$trimmedHost]:$effectivePort"
    }
}
