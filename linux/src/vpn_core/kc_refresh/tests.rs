use super::*;
use base64::Engine;
use shared::kc_oauth::OAuthTokens;
use std::sync::atomic::AtomicUsize;

fn token_expiring_in(seconds: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let exp = now + seconds;
    let payload =
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(format!("{{\"exp\":{exp}}}"));
    format!("header.{payload}.signature")
}

fn fresh_token() -> String {
    token_expiring_in(3600)
}

fn refresher() -> TokenRefresher {
    TokenRefresher {
        current_token: Arc::new(StdMutex::new("expired".into())),
        refresh_token: Arc::new(StdMutex::new(Some("refresh-before-outage".into()))),
        refresh_lock: tokio::sync::Mutex::new(()),
        persist_tokens: None,
        kc_url: String::new(),
        realm: String::new(),
        client_id: String::new(),
    }
}

#[tokio::test]
async fn expired_token_recovers_after_network_outage_without_an_active_session() {
    let mut refresher = refresher();
    let saved = Arc::new(AtomicUsize::new(0));
    let writes = saved.clone();
    refresher.persist_tokens = Some(Box::new(move |_| {
        writes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }));
    let failure = refresher
        .refresh_with(30, |_| async {
            RefreshOutcome::NetworkError("offline".into())
        })
        .await;
    assert!(matches!(failure, Err(RefreshError::Temporary(_))));
    assert_eq!(saved.load(Ordering::SeqCst), 0);
    assert_eq!(refresher.current_token.lock().unwrap().as_str(), "expired");
    let access_token = fresh_token();
    let refreshed_token = access_token.clone();
    refresher
        .refresh_with(30, |refresh| async move {
            assert_eq!(refresh, "refresh-before-outage");
            RefreshOutcome::Success(OAuthTokens {
                access_token: refreshed_token,
                refresh_token: Some("rotated".into()),
            })
        })
        .await
        .unwrap();
    assert_eq!(*refresher.current_token.lock().unwrap(), access_token);
    assert_eq!(
        refresher.refresh_token.lock().unwrap().as_deref(),
        Some("rotated")
    );
    assert_eq!(saved.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn reconnect_and_background_refresh_do_not_reuse_a_rotating_token() {
    let mut refresher = refresher();
    let saved = Arc::new(StdMutex::new(Vec::new()));
    let writes = saved.clone();
    refresher.persist_tokens = Some(Box::new(move |tokens| {
        writes
            .lock()
            .unwrap()
            .push((tokens.access_token.clone(), tokens.refresh_token.clone()));
        Ok(())
    }));
    let requests = AtomicUsize::new(0);
    let exchange = |refresh: String| {
        requests.fetch_add(1, Ordering::SeqCst);
        async move {
            assert_eq!(refresh, "refresh-before-outage");
            tokio::task::yield_now().await;
            RefreshOutcome::Success(OAuthTokens {
                access_token: fresh_token(),
                refresh_token: Some("rotated".into()),
            })
        }
    };
    let (first, second) = tokio::join!(
        refresher.refresh_with(30, exchange),
        refresher.refresh_with(300, exchange),
    );
    first.unwrap();
    second.unwrap();
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    assert_eq!(
        *saved.lock().unwrap(),
        vec![(
            refresher.current_token.lock().unwrap().clone(),
            Some("rotated".into())
        )]
    );
}

#[tokio::test]
async fn keyring_failure_keeps_the_rotated_credentials_usable_in_memory() {
    let mut refresher = refresher();
    refresher.persist_tokens = Some(Box::new(|_| anyhow::bail!("no secret service")));
    let access_token = fresh_token();
    refresher
        .refresh_with(30, |_| async {
            RefreshOutcome::Success(OAuthTokens {
                access_token: access_token.clone(),
                refresh_token: Some("rotated".into()),
            })
        })
        .await
        .unwrap();

    assert_eq!(*refresher.current_token.lock().unwrap(), access_token);
    assert_eq!(
        refresher.refresh_token.lock().unwrap().as_deref(),
        Some("rotated")
    );
}

#[tokio::test]
async fn revoked_refresh_requires_login_and_keeps_credentials_for_error_reporting() {
    let refresher = refresher();
    let result = refresher
        .refresh_with(30, |_| async {
            RefreshOutcome::NeedsLogin("invalid_grant".into())
        })
        .await;
    assert!(matches!(result, Err(RefreshError::NeedsLogin(_))));
    assert_eq!(
        refresher.refresh_token.lock().unwrap().as_deref(),
        Some("refresh-before-outage")
    );
}

fn keycloak_config() -> shared::ipc::Config {
    shared::ipc::Config {
        endpoint: "vpn.example.test:443".into(),
        token: String::new(),
        cert_pin: "00".repeat(32),
        censorship_resistant: false,
        http3_framing: false,
        http2_framing: false,
        kc_auth: Some(true),
        kc_url: Some("https://auth.example.test".into()),
        kc_realm: None,
        kc_client_id: None,
        refresh_token: None,
        ech_config: None,
        vpn_mtu: None,
    }
}

#[tokio::test]
async fn self_refresh_session_without_refresh_token_requires_login_once_expired() {
    // e.g. a CLI login against a client that issues no refresh tokens: nobody
    // can renew the token, so waiting would hang the session forever.
    let refresher = TokenRefresher::new(
        &keycloak_config(),
        Arc::new(StdMutex::new(token_expiring_in(-60))),
        Arc::new(StdMutex::new(None)),
        None,
        TokenSource::SelfRefresh,
    )
    .expect("self-refreshing Keycloak sessions keep a refresher");
    let error = refresher.refresh_if_needed(30).await.unwrap_err();
    assert!(matches!(error, RefreshError::NeedsLogin(_)));
    assert!(error
        .message()
        .starts_with(shared::ipc::KEYCLOAK_LOGIN_REQUIRED_PREFIX));
}

#[test]
fn pushed_sessions_get_no_refresher_that_could_rotate_or_expire_them() {
    let refresher = TokenRefresher::new(
        &keycloak_config(),
        Arc::new(StdMutex::new(token_expiring_in(-60))),
        Arc::new(StdMutex::new(Some("frontend-owned".into()))),
        None,
        TokenSource::Pushed,
    );
    assert!(refresher.is_none());
}

#[tokio::test]
async fn pushed_session_waits_through_expiry_until_the_frontend_delivers_a_token() {
    // Expired during suspend; the GUI's ticker first needs the network back.
    let current = Arc::new(StdMutex::new(token_expiring_in(-60)));
    let running = Arc::new(AtomicBool::new(true));
    let last_error = Arc::new(StdMutex::new(None));
    let waiting = tokio::spawn({
        let (current, running, last_error) = (current.clone(), running.clone(), last_error.clone());
        async move { wait_for_pushed_token(&current, &running, &last_error, 15).await }
    });
    tokio::time::sleep(Duration::from_millis(350)).await;
    assert!(!waiting.is_finished());
    assert!(running.load(Ordering::SeqCst));
    let pending = last_error
        .lock()
        .unwrap()
        .clone()
        .expect("reconnect reason");
    assert!(!pending.starts_with(shared::ipc::KEYCLOAK_LOGIN_REQUIRED_PREFIX));

    // Models UpdateSessionToken storing the GUI's refreshed token.
    *current.lock().unwrap() = fresh_token();
    assert!(waiting.await.unwrap());
    assert!(running.load(Ordering::SeqCst));
}

#[tokio::test]
async fn stop_ends_the_wait_and_a_usable_pushed_token_needs_no_wait() {
    let running = Arc::new(AtomicBool::new(true));
    let last_error = StdMutex::new(None);
    let fresh = StdMutex::new(fresh_token());
    assert!(wait_for_pushed_token(&fresh, &running, &last_error, 15).await);
    assert!(last_error.lock().unwrap().is_none());

    let waiting = tokio::spawn({
        let running = running.clone();
        async move {
            let expired = StdMutex::new(token_expiring_in(-60));
            wait_for_pushed_token(&expired, &running, &StdMutex::new(None), 15).await
        }
    });
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(!waiting.is_finished());
    running.store(false, Ordering::SeqCst);
    assert!(!waiting.await.unwrap());
}
