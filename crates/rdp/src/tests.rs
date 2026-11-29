//! The TLS server against rustls: a foreign client checks our handshake,
//! certificate signature and records.

use std::io::{Read, Write};
use std::sync::Arc;
use std::vec::Vec;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};

use crate::cert::HostKey;
use crate::tls13::TlsServer;

#[derive(Debug)]
struct Accept(Arc<CryptoProvider>);

impl ServerCertVerifier for Accept {
    fn verify_server_cert(
        &self,
        _end: &CertificateDer<'_>,
        _inter: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

fn host() -> HostKey {
    HostKey::from_secret(&[0x42; 32], "fossai-test").unwrap()
}

fn talk(suite: rustls::SupportedCipherSuite, groups: Vec<&'static dyn rustls::crypto::SupportedKxGroup>) {
    talk_version(suite, groups, &rustls::version::TLS13);
}

fn talk_version(
    suite: rustls::SupportedCipherSuite,
    groups: Vec<&'static dyn rustls::crypto::SupportedKxGroup>,
    version: &'static rustls::SupportedProtocolVersion,
) {
    let mut provider = rustls::crypto::ring::default_provider();
    provider.cipher_suites = vec![suite];
    provider.kx_groups = groups;
    let provider = Arc::new(provider);
    let config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[version])
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Accept(provider)))
        .with_no_client_auth();
    let mut client = rustls::ClientConnection::new(Arc::new(config), "fossai".try_into().unwrap()).unwrap();
    let mut server = TlsServer::new(host(), [7; 64]);
    client.writer().write_all(b"hello from the client").unwrap();
    for _ in 0..10 {
        let mut wire = Vec::new();
        while client.wants_write() {
            client.write_tls(&mut wire).unwrap();
        }
        server.feed(&wire).unwrap();
        let back = server.take_outgoing();
        if !back.is_empty() {
            client.read_tls(&mut &back[..]).unwrap();
            client.process_new_packets().unwrap();
        }
        if server.is_ready() && !client.is_handshaking() {
            break;
        }
    }
    assert!(server.is_ready());
    let mut wire = Vec::new();
    while client.wants_write() {
        client.write_tls(&mut wire).unwrap();
    }
    server.feed(&wire).unwrap();
    assert_eq!(server.take_plaintext(), b"hello from the client");
    let big = vec![0x5Au8; 40_000];
    server.send(&big);
    let back = server.take_outgoing();
    let mut slice = &back[..];
    let mut got = Vec::new();
    while !slice.is_empty() {
        client.read_tls(&mut slice).unwrap();
        client.process_new_packets().unwrap();
        let mut chunk = [0u8; 65536];
        while let Ok(n) = client.reader().read(&mut chunk) {
            if n == 0 {
                break;
            }
            got.extend_from_slice(&chunk[..n]);
        }
    }
    assert_eq!(got, big);
}

#[test]
fn tls13_aes_x25519() {
    talk(rustls::crypto::ring::cipher_suite::TLS13_AES_128_GCM_SHA256, vec![rustls::crypto::ring::kx_group::X25519]);
}

#[test]
fn tls13_chacha_p256() {
    talk(rustls::crypto::ring::cipher_suite::TLS13_CHACHA20_POLY1305_SHA256, vec![rustls::crypto::ring::kx_group::SECP256R1]);
}

#[test]
fn tls13_hello_retry() {
    // The client guesses P-384 first (no share we take): HelloRetryRequest
    // for X25519, which it also supports.
    talk(
        rustls::crypto::ring::cipher_suite::TLS13_AES_128_GCM_SHA256,
        vec![rustls::crypto::ring::kx_group::SECP384R1, rustls::crypto::ring::kx_group::X25519],
    );
}

#[test]
fn certificate_parses_with_our_x509() {
    let host = host();
    assert_eq!(host.public_key.len(), 65);
    assert_eq!(host.cert[0], 0x30);
}

#[test]
fn tls12_aes_x25519() {
    talk_version(
        rustls::crypto::ring::cipher_suite::TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256,
        vec![rustls::crypto::ring::kx_group::X25519],
        &rustls::version::TLS12,
    );
}

#[test]
fn tls12_chacha_p256() {
    talk_version(
        rustls::crypto::ring::cipher_suite::TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256,
        vec![rustls::crypto::ring::kx_group::SECP256R1],
        &rustls::version::TLS12,
    );
}
