package com.mavi.vpn

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ForcedRefreshBudgetTest {
    @Test
    fun temporaryKeycloakFailureKeepsTheForcedRefreshPending() {
        val budget = ForcedRefreshBudget()

        // Keycloak is unreachable on every forced refresh: the unchanged token
        // is rejected again, which must lead to another refresh, not a stop.
        repeat(3) {
            assertFalse(budget.isExhausted)
            budget.record(TokenAcquireResult.TemporaryFailure("network down"))
        }
        assertFalse(budget.isExhausted)
    }

    @Test
    fun successfulRefreshConsumesTheBudget() {
        val budget = ForcedRefreshBudget()
        budget.record(TokenAcquireResult.TemporaryFailure("network down"))

        budget.record(TokenAcquireResult.Usable("fresh-token", refreshed = true))

        // A rejection of the freshly refreshed token stops the session.
        assertTrue(budget.isExhausted)
    }

    @Test
    fun genericRejectionsAndAuthFailuresShareOneBudget() {
        val budget = ForcedRefreshBudget()

        // Generic rejection while Keycloak is down: the refresh stays pending,
        // so a following AUTH_FAILED still gets its forced refresh.
        budget.record(TokenAcquireResult.TemporaryFailure("network down"))
        assertFalse(budget.isExhausted)

        // Generic rejection with a successful refresh: no second forced refresh
        // for either path until the next successful connection.
        budget.record(TokenAcquireResult.Usable("fresh-token", refreshed = true))
        assertTrue(budget.isExhausted)
    }

    @Test
    fun needsLoginDoesNotCountAsARefreshedToken() {
        val budget = ForcedRefreshBudget()

        budget.record(TokenAcquireResult.NeedsLogin("invalid_grant"))

        assertFalse(budget.isExhausted)
    }

    @Test
    fun successfulConnectionResetsTheBudget() {
        val budget = ForcedRefreshBudget()
        budget.record(TokenAcquireResult.Usable("fresh-token", refreshed = true))

        budget.reset()

        assertFalse(budget.isExhausted)
    }
}
