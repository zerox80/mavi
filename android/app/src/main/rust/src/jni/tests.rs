//! Unit tests for the JNI layer (init-error classification, etc.).

use super::*;

#[test]
fn classify_cert_pin_mismatch() {
    assert_eq!(
        classify_init_error("invalid certificate pin"),
        INIT_FATAL_CERT
    );
    assert_eq!(classify_init_error("pin mismatch"), INIT_FATAL_CERT);
    assert_eq!(
        classify_init_error("certificate pin mismatch"),
        INIT_FATAL_CERT
    );
}

#[test]
fn classify_auth_errors() {
    assert_eq!(
        classify_init_error(
            "AUTH_FAILED: Server returned HTML (camouflage response). \
             Check token validity or Keycloak configuration."
        ),
        INIT_FATAL_AUTH
    );
    assert_eq!(
        classify_init_error("AUTH_FAILED: Server returned camouflage HTML instead of MAVI_CONFIG"),
        INIT_FATAL_AUTH
    );
    assert_eq!(classify_init_error("Access Denied"), INIT_FATAL_AUTH);
    assert_eq!(
        classify_init_error("Invalid Keycloak Token"),
        INIT_FATAL_AUTH
    );
    assert_eq!(classify_init_error("Invalid Token"), INIT_FATAL_AUTH);
}

#[test]
fn classify_generic_server_rejection_as_retryable() {
    // The server answers bad credentials and temporary capacity problems
    // (per-principal session limit, IP pool exhausted, JWKS errors, rate
    // limits) identically, so none of these may stop the VPN permanently.
    for message in [
        "Server rejected connection: Unauthorized",
        "Server rejected connection: HTTP 401 Unauthorized",
        "Server rejected connection: HTTP 403 Forbidden",
        "Server rejected connection: HTTP 503 Service Unavailable",
        // Former raw-QUIC wording, which used to be mapped to INIT_FATAL_AUTH.
        "Server Error: Unauthorized",
    ] {
        assert_eq!(
            classify_init_error(message),
            INIT_RETRYABLE_FAILURE,
            "{message}"
        );
    }
}

#[test]
fn classify_config_errors() {
    assert_eq!(
        classify_init_error("endpoint host missing"),
        INIT_FATAL_CONFIG
    );
    assert_eq!(classify_init_error("invalid address"), INIT_FATAL_CONFIG);
}

#[tokio::test]
async fn invalid_endpoint_port_is_permanent_config_error() {
    // Resolve exactly like the handshake does; the port is parsed before any
    // DNS lookup, so this needs no network. Retrying would loop forever.
    for endpoint in [
        "vpn.example.com:",
        "vpn.example.com:abc",
        "vpn.example.com:70000",
    ] {
        let Err(error) = tokio::net::lookup_host(endpoint).await else {
            panic!("{endpoint} must not resolve");
        };
        let message = anyhow::Error::from(error).to_string();
        assert!(message.contains("invalid port value"), "{endpoint}: {message}");
        assert_eq!(
            classify_init_error(&message),
            INIT_FATAL_CONFIG,
            "{endpoint}"
        );
    }
}

#[test]
fn classify_mtu_errors_as_permanent_config() {
    // A server/client MTU mismatch cannot be fixed by retrying.
    assert_eq!(
        classify_init_error("MTU mismatch: local/client VPN MTU is 1280, but server pushed 1360"),
        INIT_FATAL_CONFIG
    );
    assert_eq!(
        classify_init_error(
            "Server pushed unsupported VPN MTU 1500. Supported range is 1280-1360."
        ),
        INIT_FATAL_CONFIG
    );
}

#[test]
fn classify_unknown_returns_retryable() {
    assert_eq!(
        classify_init_error("connection timed out"),
        INIT_RETRYABLE_FAILURE
    );
    assert_eq!(
        classify_init_error("network unreachable"),
        INIT_RETRYABLE_FAILURE
    );
}

#[test]
fn validate_vpn_mtu_accepts_disabled_and_supported_range() {
    assert_eq!(validated_vpn_mtu(0).unwrap(), None);
    assert_eq!(validated_vpn_mtu(-1).unwrap(), None);
    assert_eq!(
        validated_vpn_mtu(i32::from(shared::MIN_TUN_MTU)).unwrap(),
        Some(shared::MIN_TUN_MTU)
    );
    assert_eq!(
        validated_vpn_mtu(i32::from(shared::MAX_TUN_MTU)).unwrap(),
        Some(shared::MAX_TUN_MTU)
    );
}

#[test]
fn validate_vpn_mtu_rejects_out_of_range_without_wraparound() {
    assert!(validated_vpn_mtu(i32::from(shared::MIN_TUN_MTU) - 1).is_err());
    assert!(validated_vpn_mtu(i32::from(shared::MAX_TUN_MTU) + 1).is_err());
    assert!(validated_vpn_mtu(i32::MAX).is_err());
}

#[test]
fn classify_case_insensitive() {
    assert_eq!(
        classify_init_error("INVALID CERTIFICATE PIN"),
        INIT_FATAL_CERT
    );
    assert_eq!(classify_init_error("ACCESS DENIED"), INIT_FATAL_AUTH);
}

#[test]
fn retryable_failure_is_zero() {
    assert_eq!(INIT_RETRYABLE_FAILURE, 0);
}

#[test]
#[allow(clippy::assertions_on_constants)]
fn fatal_errors_are_negative() {
    assert!(INIT_FATAL_AUTH < 0);
    assert!(INIT_FATAL_CERT < 0);
    assert!(INIT_FATAL_CONFIG < 0);
}

#[test]
fn live_session_supports_shared_access_from_control_threads() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<VpnSession>();
}
