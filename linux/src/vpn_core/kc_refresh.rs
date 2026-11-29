//! Keycloak refresh lives for the whole VPN run, including reconnect backoff.

use shared::kc_oauth::{self, RefreshOutcome};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tracing::{info, warn};

/// Persists refreshed credentials for callers that own a credential store.
pub type TokenPersistence = Box<dyn Fn(&kc_oauth::OAuthTokens) -> anyhow::Result<()> + Send + Sync>;

/// Who keeps a Keycloak run's access token fresh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenSource {
    /// The run refreshes the access token itself (direct CLI, daemon `Start`
    /// and `StartWithKeycloak`). Without a refresh token, an expired access
    /// token can only be replaced by a new login.
    SelfRefresh,
    /// A frontend owns the refresh token and pushes new access tokens (GUI
    /// `StartScoped` + `UpdateSessionToken`). An expired token only means the
    /// next push is pending, e.g. until the network returns after a resume.
    Pushed,
}

pub(super) struct TokenRefresher {
    current_token: Arc<StdMutex<String>>,
    refresh_token: Arc<StdMutex<Option<String>>>,
    refresh_lock: tokio::sync::Mutex<()>,
    persist_tokens: Option<TokenPersistence>,
    kc_url: String,
    realm: String,
    client_id: String,
}

#[derive(Debug)]
pub(super) enum RefreshError {
    Temporary(String),
    NeedsLogin(String),
}

impl RefreshError {
    pub(super) fn message(&self) -> String {
        match self {
            Self::Temporary(message) => format!("Keycloak refresh temporarily failed: {message}"),
            Self::NeedsLogin(message) => {
                format!("{} {message}", shared::ipc::KEYCLOAK_LOGIN_REQUIRED_PREFIX)
            }
        }
    }
}

impl TokenRefresher {
    pub(super) fn new(
        config: &shared::ipc::Config,
        current_token: Arc<StdMutex<String>>,
        refresh_token: Arc<StdMutex<Option<String>>>,
        persist_tokens: Option<TokenPersistence>,
        source: TokenSource,
    ) -> Option<Arc<Self>> {
        // A pushed session must neither rotate the frontend's refresh token nor
        // end on expiry while the frontend can still deliver a new access token.
        (config.kc_auth.unwrap_or(false) && source == TokenSource::SelfRefresh).then(|| {
            Arc::new(Self {
                current_token,
                refresh_token,
                refresh_lock: tokio::sync::Mutex::new(()),
                persist_tokens,
                kc_url: config.kc_url.clone().unwrap_or_default(),
                realm: config.kc_realm.clone().unwrap_or_else(|| "mavi-vpn".into()),
                client_id: config
                    .kc_client_id
                    .clone()
                    .unwrap_or_else(|| "mavi-client".into()),
            })
        })
    }

    /// Serialize reconnect and background refreshes so a rotated refresh token
    /// cannot be submitted twice. Recheck the access token after taking the lock.
    pub(super) async fn refresh_if_needed(&self, skew_secs: u64) -> Result<(), RefreshError> {
        self.refresh_with(skew_secs, |refresh| async move {
            kc_oauth::refresh_access_token(&self.kc_url, &self.realm, &self.client_id, &refresh)
                .await
        })
        .await
    }

    async fn refresh_with<F, Fut>(&self, skew_secs: u64, exchange: F) -> Result<(), RefreshError>
    where
        F: FnOnce(String) -> Fut,
        Fut: std::future::Future<Output = RefreshOutcome>,
    {
        let _lock = self.refresh_lock.lock().await;
        let token = self
            .current_token
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if kc_oauth::is_access_token_usable(&token, skew_secs) {
            return Ok(());
        }
        let refresh = self
            .refresh_token
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .filter(|r| !r.is_empty());
        let Some(refresh) = refresh else {
            // A login without a refresh token remains usable until expiry.
            return if kc_oauth::is_access_token_usable(&token, 0) {
                Ok(())
            } else {
                Err(RefreshError::NeedsLogin(
                    "No refresh token available".into(),
                ))
            };
        };
        match exchange(refresh).await {
            RefreshOutcome::Success(tokens) => {
                // Persist while holding refresh_lock so concurrent refreshes
                // cannot overwrite newer credentials with an older rotation.
                if let Some(persist) = &self.persist_tokens {
                    if let Err(error) = persist(&tokens) {
                        warn!(
                            "Could not save refreshed Keycloak credentials to the OS keyring: \
                             {error:#}. You may need to log in again next time."
                        );
                    }
                }
                *self
                    .current_token
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = tokens.access_token;
                if let Some(refresh) = tokens.refresh_token {
                    *self
                        .refresh_token
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(refresh);
                }
                info!("Keycloak access token refreshed");
                Ok(())
            }
            RefreshOutcome::NetworkError(message) => Err(RefreshError::Temporary(message)),
            RefreshOutcome::NeedsLogin(message) => Err(RefreshError::NeedsLogin(message)),
        }
    }

    pub(super) fn spawn(
        self: &Arc<Self>,
        running: Arc<AtomicBool>,
        last_error: Arc<StdMutex<Option<String>>>,
    ) -> tokio::task::JoinHandle<()> {
        let refresher = self.clone();
        tokio::spawn(async move {
            while running.load(Ordering::Relaxed) {
                tokio::time::sleep(Duration::from_secs(30)).await;
                if !running.load(Ordering::Relaxed) {
                    break;
                }
                if let Err(error) = refresher.refresh_if_needed(300).await {
                    warn!("{}", error.message());
                    if matches!(error, RefreshError::NeedsLogin(_)) {
                        *last_error
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) =
                            Some(error.message());
                        running.store(false, Ordering::SeqCst);
                        break;
                    }
                }
            }
        })
    }
}

/// Waits for the frontend of a [`TokenSource::Pushed`] session to deliver an
/// access token that outlives `min_lifetime_secs`. `running` stays set while
/// waiting so the frontend can still push; returns `false` once stopped.
pub(super) async fn wait_for_pushed_token(
    current_token: &StdMutex<String>,
    running: &AtomicBool,
    last_error: &StdMutex<Option<String>>,
    min_lifetime_secs: u64,
) -> bool {
    let read_token = || {
        current_token
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    };
    if kc_oauth::is_access_token_usable(&read_token(), min_lifetime_secs) {
        return true;
    }
    let message = "Waiting for the client to deliver a refreshed Keycloak access token";
    info!("{message}");
    // Non-terminal: Status reports Reconnecting instead of Failed.
    *last_error
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(message.into());
    kc_oauth::wait_for_usable_access_token(
        read_token,
        || running.load(Ordering::Relaxed),
        min_lifetime_secs,
    )
    .await
    .is_some()
}

#[cfg(test)]
mod tests;
