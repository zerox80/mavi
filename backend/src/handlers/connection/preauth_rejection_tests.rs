//! Rejection responses must reach the peer before the server closes the
//! connection, with normal flow-control windows (no stall forcing a yield).
use super::*;
use crate::handlers::utils::{flush_before_close, REJECTION_FLUSH_TIMEOUT};
use bytes::Buf;

const DELIVERY_BUDGET: Duration = Duration::from_secs(2);

async fn read_h3_body<S>(stream: &mut h3::client::RequestStream<S, Bytes>) -> Vec<u8>
where
    S: h3::quic::RecvStream,
{
    let mut body = Vec::new();
    while let Some(mut chunk) = stream.recv_data().await.unwrap() {
        while chunk.has_remaining() {
            let part = chunk.chunk().to_vec();
            chunk.advance(part.len());
            body.extend_from_slice(&part);
        }
    }
    body
}

/// Call right after the client received the rejection.
async fn assert_rejection_releases_slot(test: &mut TestConnection) -> anyhow::Error {
    let received = tokio::time::Instant::now();
    let result = tokio::time::timeout(DELIVERY_BUDGET, &mut test.handler)
        .await
        .expect("rejected handler must finish well before the setup deadline")
        .unwrap();
    // The peer's acknowledgement ends the wait; the bound is only a fallback.
    assert!(received.elapsed() < REJECTION_FLUSH_TIMEOUT);
    assert_eq!(test.slots.available_permits(), 1);
    assert_eq!(test.pending.available_permits(), 1);
    assert!(test.state.peers.is_empty());
    tokio::time::timeout(DELIVERY_BUDGET, test.connection.closed())
        .await
        .expect("server must close the rejected connection");
    match result {
        Ok(()) => anyhow::anyhow!("handler returned Ok"),
        Err(e) => e,
    }
}

async fn h3_rejection(
    censorship_resistant: bool,
    request: http::Request<()>,
) -> (TestConnection, http::Response<()>, Vec<u8>) {
    let mut test = connect(b"h3", censorship_resistant, false).await;
    let mut sender = h3_client(&mut test).await;
    let mut stream = sender.send_request(request).await.unwrap();
    stream.finish().await.unwrap();
    let response = tokio::time::timeout(DELIVERY_BUDGET, stream.recv_response())
        .await
        .expect("response must arrive before the connection closes")
        .expect("server closed the connection instead of answering");
    let body = tokio::time::timeout(DELIVERY_BUDGET, read_h3_body(&mut stream))
        .await
        .unwrap();
    (test, response, body)
}

fn get_request() -> http::Request<()> {
    http::Request::builder()
        .uri("https://localhost/")
        .body(())
        .unwrap()
}

#[tokio::test]
async fn h3_camouflage_page_reaches_probe_with_normal_window() {
    let (mut test, response, body) = h3_rejection(true, get_request()).await;
    assert_eq!(response.status(), http::StatusCode::OK);
    assert_eq!(response.headers()["server"], "nginx");
    assert!(String::from_utf8_lossy(&body).contains("Welcome to nginx!"));
    // A camouflaged probe is not an error for the handler.
    assert_eq!(
        assert_rejection_releases_slot(&mut test).await.to_string(),
        "handler returned Ok"
    );
}

#[tokio::test]
async fn h3_not_found_reaches_client_with_normal_window() {
    let (mut test, response, body) = h3_rejection(false, get_request()).await;
    assert_eq!(response.status(), http::StatusCode::NOT_FOUND);
    assert!(String::from_utf8_lossy(&body).contains("404 Not Found"));
    assert_rejection_releases_slot(&mut test).await;
}

#[tokio::test]
async fn h3_unauthorized_reaches_client_with_normal_window() {
    let request = http::Request::builder()
        .method(http::Method::CONNECT)
        .uri("https://localhost/.well-known/masque/ip/*/*/")
        .extension(h3::ext::Protocol::CONNECT_IP)
        .header("authorization", "Bearer wrong")
        .header("capsule-protocol", "?1")
        .body(())
        .unwrap();
    let (mut test, response, body) = h3_rejection(false, request).await;
    assert_eq!(response.status(), http::StatusCode::UNAUTHORIZED);
    assert_eq!(body, b"Unauthorized");
    let error = assert_rejection_releases_slot(&mut test).await;
    assert!(error.to_string().contains("Unauthorized"));
}

async fn send_raw_auth(test: &TestConnection, token: &str) -> quinn::RecvStream {
    let (mut send, recv) = test.connection.open_bi().await.unwrap();
    send.write_all(
        &encode_control_message_frame(&ControlMessage::Auth {
            token: token.to_owned(),
        })
        .unwrap(),
    )
    .await
    .unwrap();
    send.finish().unwrap();
    recv
}

#[tokio::test]
async fn raw_unauthorized_error_reaches_client_before_close() {
    let mut test = connect(b"mavivpn", false, false).await;
    let mut recv = send_raw_auth(&test, "wrong").await;
    let frame = tokio::time::timeout(DELIVERY_BUDGET, recv.read_to_end(1024))
        .await
        .unwrap()
        .expect("server closed the connection before delivering the error");
    let len = u32::from_le_bytes(frame[..4].try_into().unwrap()) as usize;
    assert_eq!(frame.len(), 4 + len);
    let (message, _): (ControlMessage, _) =
        bincode::serde::decode_from_slice(&frame[4..], bincode::config::standard()).unwrap();
    assert!(
        matches!(message, ControlMessage::Error { ref message } if message == "Unauthorized"),
        "unexpected control message {message:?}"
    );
    let error = assert_rejection_releases_slot(&mut test).await;
    assert!(error.to_string().contains("Unauthorized"));
}

#[tokio::test]
async fn raw_camouflage_response_reaches_probe_before_close() {
    // Quinn's TLS requires ALPN and censorship-resistant servers only offer
    // h3, so drive the raw camouflage writer on a second connection directly.
    let test = connect(b"mavivpn", false, false).await;
    let addr = test.server.local_addr().unwrap();
    let accept = async {
        loop {
            let incoming = test.server.accept().await.unwrap();
            if let Some(incoming) = crate::server::quic::validate_incoming_source(incoming) {
                break incoming.await.unwrap();
            }
        }
    };
    let (client, server) = tokio::join!(test.client.connect(addr, "localhost").unwrap(), accept);
    let client = client.unwrap();
    let (mut probe, mut recv) = client.open_bi().await.unwrap();
    probe.write_all(b"probe").await.unwrap();
    let (mut send, server_recv) = server.accept_bi().await.unwrap();
    let start = tokio::time::Instant::now();
    emulate_http3(&server, &mut send).await.unwrap();
    // Like the handler, drop the last server handle right after returning.
    drop((send, server_recv, server));
    assert!(start.elapsed() < REJECTION_FLUSH_TIMEOUT);
    let response = tokio::time::timeout(DELIVERY_BUDGET, recv.read_to_end(1024))
        .await
        .unwrap()
        .expect("server closed the connection before delivering the response");
    assert_eq!(&response[..2], &[0x01, 0x19]);
    assert!(response.ends_with(b"<html><body><h1>Welcome</h1></body></html>"));
    tokio::time::timeout(DELIVERY_BUDGET, client.closed())
        .await
        .unwrap();
}

#[tokio::test]
async fn rejection_flush_wait_is_bounded_without_acknowledgement() {
    let test = connect(b"mavivpn", false, false).await;
    let start = tokio::time::Instant::now();
    flush_before_close(&test.connection, std::future::pending()).await;
    let elapsed = start.elapsed();
    assert!(elapsed >= REJECTION_FLUSH_TIMEOUT);
    assert!(elapsed < REJECTION_FLUSH_TIMEOUT + Duration::from_millis(500));
}
