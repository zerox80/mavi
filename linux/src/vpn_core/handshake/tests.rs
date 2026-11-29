use super::*;
use std::net::Ipv4Addr;

fn config_with_mtu(mtu: u16) -> ControlMessage {
    ControlMessage::Config {
        assigned_ip: Ipv4Addr::new(10, 8, 0, 2),
        netmask: Ipv4Addr::new(255, 255, 255, 0),
        gateway: Ipv4Addr::new(10, 8, 0, 1),
        dns_server: Ipv4Addr::new(1, 1, 1, 1),
        mtu,
        assigned_ipv6: None,
        netmask_v6: None,
        gateway_v6: None,
        dns_server_v6: None,
        whitelist_domains: None,
    }
}

fn encode(msg: &ControlMessage) -> Vec<u8> {
    bincode::serde::encode_to_vec(msg, bincode::config::standard()).unwrap()
}

#[test]
fn endpoint_host_parses_hostname_ipv4_and_ipv6_forms() {
    assert_eq!(endpoint_host("vpn.example.com:443"), "vpn.example.com");
    assert_eq!(endpoint_host("203.0.113.10:443"), "203.0.113.10");
    assert_eq!(endpoint_host("[2001:db8::1]:443"), "2001:db8::1");
    assert_eq!(endpoint_host("2001:db8::1"), "2001:db8::1");
    assert_eq!(endpoint_host("vpn.example.com"), "vpn.example.com");
}

#[test]
fn raw_response_body_decodes_config_and_error() {
    let config = decode_raw_response_body(&encode(&config_with_mtu(1280))).unwrap();
    assert!(matches!(config, ControlMessage::Config { mtu: 1280, .. }));

    let error = decode_raw_response_body(&encode(&ControlMessage::Error {
        message: "denied".to_string(),
    }))
    .unwrap();
    assert!(matches!(error, ControlMessage::Error { message } if message == "denied"));
}

#[test]
fn raw_response_body_rejects_malformed_bytes() {
    assert!(decode_raw_response_body(&[0xde, 0xad, 0xbe, 0xef]).is_err());
}

#[test]
fn server_mtu_must_match_linux_client() {
    // Strict equality regardless of how the local MTU was sourced: a
    // server MTU that differs from the pinned local budget is rejected.
    assert!(validate_server_mtu(&config_with_mtu(1280), 1280).is_ok());
    assert!(validate_server_mtu(&config_with_mtu(1340), 1340).is_ok());
    assert!(validate_server_mtu(&config_with_mtu(1340), 1280).is_err());
    assert!(validate_server_mtu(&config_with_mtu(1280), 1340).is_err());
    assert!(validate_server_mtu(&config_with_mtu(1400), 1280).is_err());
}

#[test]
fn raw_response_body_rejects_empty_buffer() {
    assert!(decode_raw_response_body(&[]).is_err());
}

#[test]
fn server_mtu_ignores_non_config_messages() {
    let auth = ControlMessage::Auth {
        token: "tok".to_string(),
    };
    assert!(validate_server_mtu(&auth, 1280).is_ok());

    let err = ControlMessage::Error {
        message: "bad".to_string(),
    };
    assert!(validate_server_mtu(&err, 1280).is_ok());
}

#[test]
fn server_mtu_boundary_values() {
    assert!(
        validate_server_mtu(&config_with_mtu(shared::MIN_TUN_MTU), shared::MIN_TUN_MTU).is_ok()
    );
    assert!(
        validate_server_mtu(&config_with_mtu(shared::MAX_TUN_MTU), shared::MAX_TUN_MTU).is_ok()
    );
    assert!(validate_server_mtu(&config_with_mtu(shared::MIN_TUN_MTU - 1), 1280).is_err());
    assert!(validate_server_mtu(&config_with_mtu(shared::MAX_TUN_MTU + 1), 1280).is_err());
}

#[test]
fn endpoint_host_handles_empty_and_port_only() {
    assert_eq!(endpoint_host(""), "");
    assert_eq!(endpoint_host(":443"), "");
}

#[test]
fn endpoint_host_bare_ipv6_without_brackets() {
    assert_eq!(endpoint_host("::1"), "::1");
    assert_eq!(endpoint_host("fe80::1"), "fe80::1");
}

#[test]
fn raw_mode_advertises_only_mavivpn_alpn() {
    assert_eq!(alpn_protocols(false), vec![b"mavivpn".to_vec()]);
}

#[test]
fn http3_mode_advertises_only_h3_alpn() {
    assert_eq!(alpn_protocols(true), vec![b"h3".to_vec()]);
}

#[tokio::test]
async fn raw_mode_fails_during_tls_against_h3_only_server() {
    // A censorship-resistant server offers only h3. A raw client must not
    // negotiate it and then wait for a bincode reply until the pre-auth timeout.
    use sha2::Digest;
    let generated = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let cert = rustls::pki_types::CertificateDer::from(generated.cert.der().to_vec());
    let pin = sha2::Sha256::digest(cert.as_ref()).to_vec();
    let signing_key = generated.signing_key.serialize_der();
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(signing_key.into());
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .unwrap();
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let server_config = quinn::ServerConfig::with_crypto(Arc::new(
        quinn::crypto::rustls::QuicServerConfig::try_from(tls).unwrap(),
    ));
    let server = quinn::Endpoint::server(server_config, "127.0.0.1:0".parse().unwrap()).unwrap();
    let endpoint = server.local_addr().unwrap().to_string();
    let peer = tokio::spawn(async move {
        let incoming = server.accept().await.unwrap();
        assert!(incoming.await.is_err(), "server must reject raw-only ALPN");
    });
    let started = std::time::Instant::now();
    let result = connect_and_handshake(
        std::net::UdpSocket::bind("127.0.0.1:0").unwrap(),
        "token".into(),
        endpoint,
        vec![pin],
        false,
        false,
        false,
        None,
        Some(shared::DEFAULT_TUN_MTU),
    )
    .await;
    let error = result.err().expect("raw client must not negotiate h3");
    assert!(started.elapsed() < Duration::from_secs(5), "{error:#}");
    peer.await.unwrap();
}
