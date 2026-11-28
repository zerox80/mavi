//! Keycloak access-token handling of the actual runner before a handshake.

use super::rejection::loopback_server;
use super::*;
use crate::vpn_core::{session::run_vpn, TokenSource};
use base64::Engine;
use shared::ipc::{Config, KEYCLOAK_LOGIN_REQUIRED_PREFIX};
use shared::{control, ControlMessage};
use std::sync::Mutex;

const WAITING: &str = "Waiting for the client to deliver a refreshed Keycloak access token";

fn token_expiring_in(seconds: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(format!("{{\"exp\":{}}}", now + seconds));
    format!("header.{payload}.signature")
}

fn keycloak_config(endpoint: String, cert_pin: String) -> Config {
    Config {
        endpoint,
        token: String::new(),
        cert_pin,
        censorship_resistant: false,
        http3_framing: false,
        http2_framing: false,
        kc_auth: Some(true),
        kc_url: Some("https://auth.example.test".into()),
        kc_realm: None,
        kc_client_id: None,
        refresh_token: None,
        ech_config: None,
        vpn_mtu: Some(shared::DEFAULT_TUN_MTU),
    }
}

struct Run {
    running: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
    current_token: Arc<Mutex<String>>,
}

impl Run {
    fn new() -> Self {
        Self {
            running: Arc::new(AtomicBool::new(true)),
            last_error: Arc::new(Mutex::new(None)),
            // Expired while the laptop was suspended.
            current_token: Arc::new(Mutex::new(token_expiring_in(-60))),
        }
    }

    async fn run(&self, config: Config, source: TokenSource) -> anyhow::Result<()> {
        run_vpn(
            config,
            self.running.clone(),
            Arc::new(AtomicBool::new(false)),
            self.last_error.clone(),
            Arc::new(Mutex::new(None)),
            self.current_token.clone(),
            // Neither the GUI nor a refresh-token-less CLI login hands one over.
            Arc::new(Mutex::new(None)),
            None,
            source,
        )
        .await
    }

    fn last_error(&self) -> Option<String> {
        self.last_error.lock().unwrap().clone()
    }
}

#[tokio::test]
async fn self_refreshed_session_without_refresh_token_stops_for_login_once_expired() {
    let run = Run::new();
    // Port 9 is never contacted: the pre-handshake token check ends the run.
    let config = keycloak_config("127.0.0.1:9".into(), "00".repeat(32));
    tokio::time::timeout(
        Duration::from_secs(5),
        run.run(config, TokenSource::SelfRefresh),
    )
    .await
    .expect("nobody can renew this token, so the run must not wait for one")
    .unwrap();
    assert!(!run.running.load(Ordering::SeqCst));
    assert!(run
        .last_error()
        .unwrap()
        .starts_with(KEYCLOAK_LOGIN_REQUIRED_PREFIX));
}

#[tokio::test]
async fn pushed_session_waiting_for_a_token_still_stops_on_request() {
    let run = Run::new();
    let config = keycloak_config("127.0.0.1:9".into(), "00".repeat(32));
    let stopper = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(run.running.load(Ordering::SeqCst));
        assert_eq!(run.last_error().as_deref(), Some(WAITING));
        run.running.store(false, Ordering::SeqCst);
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(run.run(config, TokenSource::Pushed), stopper)
    })
    .await
    .expect("Stop must interrupt the wait for a pushed token");
    result.unwrap();
}

#[tokio::test]
async fn pushed_session_waits_for_a_fresh_token_then_authenticates_with_it() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let (server, pin) = loopback_server(false);
        let run = Run::new();
        let config = keycloak_config(server.local_addr().unwrap().to_string(), pin);
        let gui = async {
            // The expired token is never sent and the session stays pending.
            let early = tokio::time::timeout(Duration::from_millis(500), server.accept()).await;
            assert!(early.is_err(), "no handshake before a usable token");
            assert!(run.running.load(Ordering::SeqCst));
            assert_eq!(run.last_error().as_deref(), Some(WAITING));

            // Models UpdateSessionToken after the GUI's ticker refreshed.
            let fresh = token_expiring_in(600);
            *run.current_token.lock().unwrap() = fresh.clone();
            let connection = server.accept().await.unwrap().await.unwrap();
            let (mut send, mut recv) = connection.accept_bi().await.unwrap();
            let body = control::read_control_frame(&mut recv, control::MAX_CONTROL_FRAME_BYTES)
                .await
                .unwrap();
            assert!(matches!(
                control::decode_control_message(&body).unwrap(),
                ControlMessage::Auth { token } if token == fresh
            ));
            control::write_control_frame(
                &mut send,
                &ControlMessage::Error {
                    message: "Unauthorized".into(),
                },
            )
            .await
            .unwrap();
            send.finish().unwrap();
            connection.closed().await;
            assert!(run.running.load(Ordering::SeqCst));
            run.running.store(false, Ordering::SeqCst);
        };
        let (result, ()) = tokio::join!(run.run(config, TokenSource::Pushed), gui);
        result.unwrap();
    })
    .await
    .expect("a pushed token must resume the pending reconnect");
}
