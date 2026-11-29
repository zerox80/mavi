package com.mavi.vpn

/**
 * Forced Keycloak refreshes allowed after the server rejected a connection,
 * until the next successful connection resets it. Explicit auth failures and
 * generic rejections share one budget.
 *
 * Only a refresh that produced a new token consumes the budget. A temporary
 * Keycloak outage leaves the forced refresh pending, so the next rejection of
 * the unchanged token retries the refresh (after the caller's backoff) instead
 * of stopping the VPN as if a fresh token had been rejected.
 */
internal class ForcedRefreshBudget(
    private val limit: Int = 1,
) {
    private var used = 0

    val isExhausted: Boolean
        get() = used >= limit

    fun record(result: TokenAcquireResult) {
        if (result is TokenAcquireResult.Usable) {
            used++
        }
    }

    fun reset() {
        used = 0
    }
}
