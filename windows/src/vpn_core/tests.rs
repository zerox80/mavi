use super::*;
use std::net::{Ipv4Addr, Ipv6Addr};

#[test]
fn extract_endpoint_ip_ipv4_returns_direct_string() {
    let ip = std::net::IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1));
    assert_eq!(extract_endpoint_ip(ip), "192.168.1.1");
}

#[test]
fn extract_endpoint_ip_ipv6_no_mapping_returns_full() {
    let ip = std::net::IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1));
    assert_eq!(extract_endpoint_ip(ip), "2001:db8::1");
}

#[test]
fn extract_endpoint_ip_ipv6_mapped_converts_to_ipv4() {
    let ip = std::net::IpAddr::V6(Ipv6Addr::new(0, 0, 0, 0, 0, 0xffff, 0xc0a8, 0x0101));
    assert_eq!(extract_endpoint_ip(ip), "192.168.1.1");
}

#[test]
fn extract_endpoint_ip_ipv6_loopback() {
    let ip = std::net::IpAddr::V6(Ipv6Addr::LOCALHOST);
    assert_eq!(extract_endpoint_ip(ip), "::1");
}

#[test]
fn extract_endpoint_ip_ipv4_loopback() {
    let ip = std::net::IpAddr::V4(Ipv4Addr::LOCALHOST);
    assert_eq!(extract_endpoint_ip(ip), "127.0.0.1");
}

#[test]
fn determine_session_result_running_means_connection_lost() {
    assert!(matches!(
        determine_session_result(true),
        SessionEnd::ConnectionLost
    ));
}

#[test]
fn determine_session_result_not_running_means_user_stopped() {
    assert!(matches!(
        determine_session_result(false),
        SessionEnd::UserStopped
    ));
}

fn jwt_expiring_in(seconds: i64) -> String {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let exp = i64::try_from(now).unwrap() + seconds;
    let payload = URL_SAFE_NO_PAD.encode(format!("{{\"exp\":{exp}}}"));
    format!("e30.{payload}.signature")
}

fn runtime_with_token(token: &Arc<StdMutex<String>>, refresher: bool) -> VpnRuntimeState {
    VpnRuntimeState::new(
        Arc::new(AtomicBool::new(true)),
        Arc::new(AtomicBool::new(false)),
        Arc::new(StdMutex::new(None)),
        Arc::new(StdMutex::new(None)),
        token.clone(),
        Arc::new(Notify::new()),
        refresher,
    )
}

#[tokio::test]
async fn keycloak_without_refresher_requires_login_once_token_expired() {
    // A plain Start (login without refresh token) has no service refresh task,
    // so waiting for a pushed token would hang in "Starting" forever.
    let token = Arc::new(StdMutex::new(jwt_expiring_in(-60)));
    let runtime = runtime_with_token(&token, false);
    let error = keycloak_access_token(&runtime, "seed")
        .await
        .expect_err("an expired token without a refresher must not wait");
    let message = error.to_string();
    assert!(
        message.starts_with(crate::ipc::KEYCLOAK_LOGIN_REQUIRED_PREFIX),
        "{message}"
    );
    assert!(matches!(
        compute_reconnect_delay(Err(error), Duration::from_secs(1)),
        ReconnectDecision::PermanentFailure { .. }
    ));
}

#[tokio::test]
async fn keycloak_without_refresher_uses_unexpired_token() {
    let fresh = jwt_expiring_in(600);
    let token = Arc::new(StdMutex::new(fresh.clone()));
    let runtime = runtime_with_token(&token, false);
    let result = keycloak_access_token(&runtime, "seed").await.unwrap();
    assert_eq!(result, Some(fresh));
}

#[tokio::test]
async fn keycloak_with_refresher_waits_for_pushed_token() {
    let token = Arc::new(StdMutex::new(jwt_expiring_in(-60)));
    let runtime = runtime_with_token(&token, true);
    let waiting = tokio::spawn(async move { keycloak_access_token(&runtime, "seed").await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!waiting.is_finished());
    let fresh = jwt_expiring_in(600);
    *token.lock().unwrap() = fresh.clone();
    let result = tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(result, Some(fresh));
}
