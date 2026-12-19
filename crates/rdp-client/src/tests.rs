//! End to end: the whole client against our own server (`rdp::server`) in
//! one process, the TLS client against rustls, the codecs against vectors
//! worked out by hand from the specifications.

use std::string::String;
use std::sync::Arc;
use std::vec::Vec;

use rdp::cert::HostKey;
use rdp::server::{Event as ServerEvent, Host, Server};

use crate::client::{Client, Closed, Config, Event, Security};
use crate::codec;
use crate::credssp::Wrap;
use crate::pdu::{Input, PTR_MOVE};
use crate::tls::TlsClient;

/// RSA-2048 key (PKCS#8) and its self-signed certificate (CN=WIN-TEST, SHA-256)
/// — the kind Windows makes for Remote Desktop.
const RSA_KEY: &str = concat!(
    "308204bc020100300d06092a864886f70d0101010500048204a6308204a20201000282010100b6c81ee5d52bafa390072e13",
    "513b0bb2c8280be60b548ec7b146b3f9641c300f3fca6279edb73aaeb981607052e659832fc38016c9380e04effaaab009db",
    "8b29778d27296f357faea2119b0bb5cb84f06bbf28c1d8d17c68a013664fbfc4ba0b6958d62edf28d8c4d611da510194ddcf",
    "d60338cd7566fb84a6494a8da31f2e34b55a29eb7a638ae846ff6a0fd20c0aaed8245a02adce8744adbc9e87070f1c8c94bb",
    "13ca6c160a2bb63cbc9e6a561ba4470b1e1b6f1a0ba0e56291adfc67a295581c962d34b2b77e7e7e985494480f2e3535ef7c",
    "d295245a5bf7ee12117b93cdc49d44f7a7964e429016e89d8a59e659211974fd39240a746990784838cb2efb020301000102",
    "81ff63f50cf0a3a3406a3259bad8d59374d250a395de385405c12f317b3ae78482c3d41ed9bbd4445fd32d9f931dda381ebb",
    "9f634aa92b617c4936f3de6466ffa91b04462d247bacc626ba7ae64f811bcb97af54daf5279d686bcf1eccd4d00ac5b377e9",
    "1d3884d1d1b9d357f00c5cd10c7c9c8d268335b11bdb6f14a5b0cf843dbfa804b30c7fa8d98c99d10a487116359ec647b1a5",
    "dd41db3ea72d127a896818d83f8eac38a7368868e2905aedbf6ce504cba8f8112007780a5a9ceaab93e76a751b92a4805f2e",
    "71c33804bb864d79522217429f0146a792c6aa74d3abb2ebeb327146ac31abdce9069dd7a4ebff3f0de3c8f8e6c495533370",
    "e751ea9668b6a102818100eb0984b548187f693ccfa54b1aeed88b2094c28a09293d0a138a91de634be4f01870143a2fb5b6",
    "54a69f7454541051bfc1c7c0a895e5a02d75d465d227e8945c9ae31f1801ec2ac519e6b2559c4d8789dbcd65ec059bfcd046",
    "f4bf49af71e75bc6431cbe881a6c33ea754b9a0941cf6099cdd0be7db9c294d591931e6fd9662502818100c7157b081eb64b",
    "1d4d2cc4961eaaa237dc509049e879ea39abb63584c88b337e98d0a0e1ecf41a0402dcd7d886ff20da1d9f39606400222e46",
    "21ca6d3630704db983108c077841daec4ed833eed6a59e1c589b5dc9f0497eac5be1c01b7816491abe849ee4dd8ff991c20c",
    "fcd88eda610d088ec6fd12e7630b4a3221e02a669f02818100e09280ada1cc5e791434a7100314f1ecc55dbe1f9c2f3df651",
    "c3962ab21fc308b1a0ed82c7314d9cc67416f7b836bb9588372f5b2596791cd6b7f1ee0259d4e042d1fe54b7098bb8364e5a",
    "5938764faa264db433f70c1b5c7a5fc2224ab37fc70dc1f4460ccf8a5174954c7e4a9809e8982cb26640c4ec29bf824fdac6",
    "2e27cd0281805e8fc46d99f0ea82d37a7531fd04fda25ce26376c796c8fb75a5498c759930ef6bf484c66b3f92efded03932",
    "1f0525fc945f61e877f75c44f088f256a78ba07c3aa697807bb7d24803407c0f46ddebb2cb320732284e1b0ab121bf7bf950",
    "33fdab575d34ffee818980835499f0df01b961707428ee624147d93ff7ca0169026f02818100c725ce3b55cab2abea78d7c2",
    "a33b52b35264a8f31bc2d3678b4b18ecef4526586eb761c39644f8c5ae984a0ecedabf31833090a05c5ddbb2b783cdfc1539",
    "fdd4503d3fbd7be5a8dc86b01208a5efcca3ab7819e8a325993faecb896c56fb1b027e831fb1f2bf970503e04b49f101607d",
    "4edf6e1b30e8db85b6bce436ae148f52",
);
const RSA_CERT: &str = concat!(
    "30820307308201efa0030201020214065010fcfe41c6d6818c9f21bb462692ca369982300d06092a864886f70d01010b0500",
    "30133111300f06035504030c0857494e2d54455354301e170d3236313230333131353433325a170d33363131333031313534",
    "33325a30133111300f06035504030c0857494e2d5445535430820122300d06092a864886f70d01010105000382010f003082",
    "010a0282010100b6c81ee5d52bafa390072e13513b0bb2c8280be60b548ec7b146b3f9641c300f3fca6279edb73aaeb98160",
    "7052e659832fc38016c9380e04effaaab009db8b29778d27296f357faea2119b0bb5cb84f06bbf28c1d8d17c68a013664fbf",
    "c4ba0b6958d62edf28d8c4d611da510194ddcfd60338cd7566fb84a6494a8da31f2e34b55a29eb7a638ae846ff6a0fd20c0a",
    "aed8245a02adce8744adbc9e87070f1c8c94bb13ca6c160a2bb63cbc9e6a561ba4470b1e1b6f1a0ba0e56291adfc67a29558",
    "1c962d34b2b77e7e7e985494480f2e3535ef7cd295245a5bf7ee12117b93cdc49d44f7a7964e429016e89d8a59e659211974",
    "fd39240a746990784838cb2efb0203010001a3533051301d0603551d0e041604145e6fe30957772541a3d4f0f1f73d6a743d",
    "e7d0c1301f0603551d230418301680145e6fe30957772541a3d4f0f1f73d6a743de7d0c1300f0603551d130101ff04053003",
    "0101ff300d06092a864886f70d01010b050003820101000dbe6ac02dbcfabfcd6e513a3a0ce6fc420d96050ee152a34d66d4",
    "b9c7fe382b716f1819db601fa630a723e166eac9ebe850fee9e1754e499bf595a73cb0722b296756ba56b7b58c7f2ef63170",
    "d297977f0af0d38a389c7eeebda3643665dcbda8017529edbb9e4a24da3d5ee148d57f193a8960646113181c421e354a7206",
    "c81b3cabb3022a900148435e2bd32758c1be2cc0276f0aa7b5d338282f1954b0e1a7bf70751b8c180cea59ab8ffa482f17be",
    "433f15e3c66219edec8464f0a59b4e06c23be200e43004b444f0815470438b4bd31d046214bea4344359d46886e562976d28",
    "c8e138b7cb676f2233c52d67d9f703a0c06b7c46b382d2ff117c217875",
);


fn unhex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
}

struct TestHost {
    nla: bool,
    counter: u8,
}

impl Host for TestHost {
    fn nt_hash(&mut self, user: &str, _domain: &str) -> Option<[u8; 16]> {
        (self.nla && user == "test").then(|| rdp::crypto::nt_hash("Passw0rd"))
    }
    fn check_password(&mut self, user: &str, password: &str) -> bool {
        user == "test" && password == "Passw0rd"
    }
    fn nla_possible(&mut self) -> bool {
        self.nla
    }
    fn random(&mut self, out: &mut [u8]) {
        for b in out {
            self.counter = self.counter.wrapping_mul(31).wrapping_add(7);
            *b = self.counter;
        }
    }
    fn filetime(&mut self) -> u64 {
        0x01d9_0000_0000_0000
    }
    fn machine(&self) -> &str {
        "fossai-test"
    }
}

fn entropy(seed: u8) -> Vec<u8> {
    (0..512u32).map(|i| (i as u8).wrapping_mul(13).wrapping_add(seed)).collect()
}

fn config(wrap: Wrap, security: Security) -> Config {
    Config {
        host: "fossai-test".into(),
        user: "test".into(),
        password: "Passw0rd".into(),
        width: 800,
        height: 600,
        wrap,
        security,
        filetime: 0x01d9_0000_0000_0000,
        ..Config::default()
    }
}

/// Move bytes both ways until nobody has anything to say.
fn pump(client: &mut Client, server: &mut Server, host: &mut TestHost) -> (Vec<Event>, Vec<ServerEvent>) {
    let mut events = Vec::new();
    let mut server_events = Vec::new();
    for _ in 0..200 {
        let mut moved = false;
        let c = client.take_outgoing();
        if !c.is_empty() {
            server.feed(&c, host);
            moved = true;
        }
        let s = server.take_outgoing();
        if !s.is_empty() {
            client.feed(&s);
            moved = true;
        }
        for event in client.take_events() {
            if let Event::Certificate(_) = event {
                client.trust_certificate(true);
                moved = true;
            }
            events.push(event);
        }
        for event in server.take_events() {
            // As `rdpd` (11.12): the session takes the client's size.
            if matches!(event, ServerEvent::Connected) {
                let (w, h) = (server.client().width, server.client().height);
                server.set_size(w, h);
            }
            server_events.push(event);
        }
        if !moved {
            if server.closed().is_some() && !client.is_closed() {
                client.eof();
                events.extend(client.take_events());
            }
            break;
        }
    }
    (events, server_events)
}

/// Connect as mstsc would: SPNEGO first, raw NTLM when the server takes
/// only that (our `rdpd`).
fn connect(nla: bool, security: Security) -> (Client, Server, TestHost, Vec<Event>, Vec<ServerEvent>) {
    let mut wrap = Wrap::Spnego;
    loop {
        let mut host = TestHost { nla, counter: 1 };
        let mut server = Server::new(HostKey::from_secret(&[0x42; 32], "fossai-test").unwrap(), 800, 600);
        let mut client = Client::new(config(wrap, security), &entropy(9));
        let (events, server_events) = pump(&mut client, &mut server, &mut host);
        if wrap == Wrap::Spnego && events.iter().any(|e| matches!(e, Event::Closed(Closed::RetryRawNtlm))) {
            wrap = Wrap::Raw;
            continue;
        }
        return (client, server, host, events, server_events);
    }
}

fn logged(events: &[Event]) -> String {
    events.iter().map(|e| std::format!("{e:?}\n")).collect()
}

#[test]
fn nla_session_against_our_server() {
    let (mut client, mut server, mut host, events, server_events) = connect(true, Security::Auto);
    assert!(client.is_active(), "{}", logged(&events));
    assert!(server.is_active());
    assert!(events.iter().any(|e| matches!(e, Event::Connected { width: 800, height: 600, bpp: 32 })), "{}", logged(&events));
    assert!(
        server_events.iter().any(|e| matches!(e, ServerEvent::LoggedOn { user, nla: true, .. } if user == "test")),
        "{server_events:?}"
    );
    assert!(client.security_summary().contains("NLA"));

    // A picture from the server lands in the client's frame, pixel for pixel.
    let frame: Vec<u32> = (0..800 * 600).map(|i: u32| (i.wrapping_mul(2_654_435_761) >> 8) & 0x00FF_FFFF).collect();
    let mut flat = frame.clone();
    for y in 100..200 {
        for x in 0..800 {
            flat[y * 800 + x] = 0x0033_6699;
        }
    }
    server.send_bitmaps(&[rdp::bitmap::Rect { x: 10, y: 20, w: 64, h: 48 }, rdp::bitmap::Rect { x: 0, y: 100, w: 800, h: 100 }], &flat, 800);
    let (events, _) = pump(&mut client, &mut server, &mut host);
    assert!(events.iter().any(|e| matches!(e, Event::Update { x: 10, y: 20, w: 64, h: 48 })), "{}", logged(&events));
    for y in 20..68 {
        for x in 10..74 {
            assert_eq!(client.frame()[y * 800 + x] & 0x00FF_FFFF, flat[y * 800 + x], "pixel {x},{y}");
        }
    }
    assert_eq!(client.frame()[150 * 800 + 400] & 0x00FF_FFFF, 0x0033_6699);

    // The server's pointer.
    let pixels: Vec<u32> = (0..32 * 32).map(|i| if i % 3 == 0 { 0xFF11_2233 } else { 0 }).collect();
    server.send_pointer(0, 32, 32, 1, 2, &pixels);
    let (events, _) = pump(&mut client, &mut server, &mut host);
    let shape = events.iter().find_map(|e| if let Event::Pointer(Some(shape)) = e { Some(shape.clone()) } else { None });
    let shape = shape.unwrap_or_else(|| panic!("{}", logged(&events)));
    assert_eq!((shape.width, shape.height, shape.hot_x, shape.hot_y), (32, 32, 1, 2));
    assert_eq!(shape.pixels[0], 0xFF11_2233);
    assert_eq!(shape.pixels[1], 0);

    // Input reaches the server.
    client.input(&[Input::Key { code: 0x1E, extended: false, down: true }, Input::Mouse { flags: PTR_MOVE, x: 5, y: 6 }]);
    let (_, server_events) = pump(&mut client, &mut server, &mut host);
    assert!(
        server_events.iter().any(|e| matches!(e, ServerEvent::Input(rdp::pdu::Input::Key { code: 0x1E, extended: false, released: false }))),
        "{server_events:?}"
    );
    assert!(server_events.iter().any(|e| matches!(e, ServerEvent::Input(rdp::pdu::Input::Mouse { x: 5, y: 6, .. }))), "{server_events:?}");

    client.disconnect();
    let (events, _) = pump(&mut client, &mut server, &mut host);
    assert!(events.iter().any(|e| matches!(e, Event::Closed(Closed::ByUser))), "{}", logged(&events));
}

/// 11.12: the server's desktop is 1280x720, the client asks 800x600 — the
/// session takes the client's size; then a deactivation-reactivation (what
/// Display Control asks for) brings it to 1024x768 without a reconnect.
#[test]
fn session_takes_the_client_size_and_changes_it() {
    let mut host = TestHost { nla: false, counter: 1 };
    let mut server = Server::new(HostKey::from_secret(&[0x42; 32], "fossai-test").unwrap(), 1280, 720);
    let mut client = Client::new(config(Wrap::Spnego, Security::Auto), &entropy(9));
    let (events, server_events) = pump(&mut client, &mut server, &mut host);
    assert!(events.iter().any(|e| matches!(e, Event::Connected { width: 800, height: 600, .. })), "{}", logged(&events));
    assert!(server_events.iter().any(|e| matches!(e, ServerEvent::Active { width: 800, height: 600 })), "{server_events:?}");
    assert!(server.resize(1024, 768));
    assert!(!server.is_active());
    let (events, server_events) = pump(&mut client, &mut server, &mut host);
    assert!(events.iter().any(|e| matches!(e, Event::Connected { width: 1024, height: 768, .. })), "{}", logged(&events));
    assert!(server_events.iter().any(|e| matches!(e, ServerEvent::Active { width: 1024, height: 768 })), "{server_events:?}");
    assert!(server.is_active() && client.is_active());
    // Pictures go at the new size.
    let frame = std::vec![0x0012_3456u32; 1024 * 768];
    server.send_bitmaps(&[rdp::bitmap::Rect { x: 960, y: 700, w: 64, h: 68 }], &frame, 1024);
    let (events, _) = pump(&mut client, &mut server, &mut host);
    assert!(events.iter().any(|e| matches!(e, Event::Update { x: 960, y: 700, .. })), "{}", logged(&events));
    assert_eq!(client.frame()[767 * 1024 + 1023] & 0x00FF_FFFF, 0x0012_3456);
}

#[test]
fn tls_session_with_password_in_client_info() {
    let (client, server, _host, events, server_events) = connect(false, Security::Auto);
    assert!(client.is_active(), "{}", logged(&events));
    assert!(server.is_active());
    assert!(
        server_events.iter().any(|e| matches!(e, ServerEvent::LoggedOn { nla: false, .. })),
        "{server_events:?}"
    );
}

#[test]
fn wrong_password_over_nla_is_a_logon_failure() {
    let mut wrap = Wrap::Spnego;
    loop {
        let mut host = TestHost { nla: true, counter: 3 };
        let mut server = Server::new(HostKey::from_secret(&[0x42; 32], "fossai-test").unwrap(), 800, 600);
        let mut cfg = config(wrap, Security::Auto);
        cfg.password = "nope".into();
        let mut client = Client::new(cfg, &entropy(5));
        let (events, _) = pump(&mut client, &mut server, &mut host);
        if wrap == Wrap::Spnego && events.iter().any(|e| matches!(e, Event::Closed(Closed::RetryRawNtlm))) {
            wrap = Wrap::Raw;
            continue;
        }
        assert!(!client.is_active());
        assert!(
            events.iter().any(|e| matches!(e, Event::Closed(Closed::LogonFailed(_) | Closed::ByServer(_)))),
            "{}",
            logged(&events)
        );
        break;
    }
}

// ---------------------------------------------------------------------------
// TLS against rustls
// ---------------------------------------------------------------------------

fn tls_against_rustls(version: &'static rustls::SupportedProtocolVersion, suite: Option<rustls::SupportedCipherSuite>) -> TlsClient {
    let mut provider = rustls::crypto::ring::default_provider();
    if let Some(suite) = suite {
        provider.cipher_suites = std::vec![suite];
    }
    let cert = rustls::pki_types::CertificateDer::from(unhex(RSA_CERT));
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(unhex(RSA_KEY).into());
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[version])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(std::vec![cert], key)
        .unwrap();
    let mut server = rustls::ServerConnection::new(Arc::new(config)).unwrap();
    let mut client = TlsClient::new(&[0x33; 128], Some("win-test"));
    for _ in 0..10 {
        let out = client.take_outgoing();
        if !out.is_empty() {
            server.read_tls(&mut &out[..]).unwrap();
            server.process_new_packets().unwrap();
        }
        let mut back = Vec::new();
        while server.wants_write() {
            server.write_tls(&mut back).unwrap();
        }
        if !back.is_empty() {
            client.feed(&back).unwrap();
        }
        if client.is_ready() && !server.is_handshaking() {
            break;
        }
    }
    assert!(client.is_ready(), "handshake did not finish");
    assert_eq!(client.peer_certificate().unwrap(), &unhex(RSA_CERT)[..]);
    // Data both ways, bigger than one record.
    let big: Vec<u8> = (0..40_000u32).map(|i| i as u8).collect();
    client.send(&big);
    let out = client.take_outgoing();
    let mut slice = &out[..];
    let mut got = Vec::new();
    while !slice.is_empty() {
        server.read_tls(&mut slice).unwrap();
        server.process_new_packets().unwrap();
        let mut chunk = [0u8; 65536];
        while let Ok(n) = std::io::Read::read(&mut server.reader(), &mut chunk) {
            if n == 0 {
                break;
            }
            got.extend_from_slice(&chunk[..n]);
        }
    }
    assert_eq!(got, big);
    std::io::Write::write_all(&mut server.writer(), b"answer from the server").unwrap();
    let mut back = Vec::new();
    while server.wants_write() {
        server.write_tls(&mut back).unwrap();
    }
    client.feed(&back).unwrap();
    assert_eq!(client.take_plaintext(), b"answer from the server");
    client
}

#[test]
fn tls12_ecdhe_rsa_aes_gcm_like_windows_10() {
    let client = tls_against_rustls(&rustls::version::TLS12, Some(rustls::crypto::ring::cipher_suite::TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256));
    assert_eq!(client.describe(), "TLS 1.2, ECDHE-RSA, AES-128-GCM");
}

#[test]
fn tls12_ecdhe_rsa_chacha() {
    let client = tls_against_rustls(&rustls::version::TLS12, Some(rustls::crypto::ring::cipher_suite::TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256));
    assert_eq!(client.describe(), "TLS 1.2, ECDHE-RSA, ChaCha20-Poly1305");
}

#[test]
fn tls13_rsa_pss_like_windows_11() {
    let client = tls_against_rustls(&rustls::version::TLS13, Some(rustls::crypto::ring::cipher_suite::TLS13_AES_128_GCM_SHA256));
    assert_eq!(client.describe(), "TLS 1.3, AES-128-GCM");
}

#[test]
fn tls13_chacha() {
    let client = tls_against_rustls(&rustls::version::TLS13, Some(rustls::crypto::ring::cipher_suite::TLS13_CHACHA20_POLY1305_SHA256));
    assert_eq!(client.describe(), "TLS 1.3, ChaCha20-Poly1305");
}

#[test]
fn certificate_details() {
    let info = crate::certinfo::info(&unhex(RSA_CERT)).unwrap();
    assert_eq!(info.subject, "WIN-TEST");
    assert!(info.self_signed);
    assert_eq!(info.sha1.len(), 40);
    let cert = unhex(RSA_CERT);
    let key = crate::certinfo::subject_public_key(&cert).unwrap();
    assert_eq!(key[0], 0x30, "RSAPublicKey SEQUENCE");
}

// ---------------------------------------------------------------------------
// Codecs: interleaved RLE, vectors worked out from MS-RDPBCGR 2.2.9.1.1.3.1.2.4
// ---------------------------------------------------------------------------

const GREY: [u32; 256] = {
    let mut p = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        p[i] = 0xFF00_0000 | ((i as u32) << 16) | ((i as u32) << 8) | i as u32;
        i += 1;
    }
    p
};

fn rgb16(p: u32) -> u32 {
    codec::to_argb(p, 16, &GREY)
}

#[test]
fn rle_color_run_then_fg_run_on_the_next_line() {
    // Line 1 (bottom): REGULAR_COLOR_RUN of 4 × 0x1234. Line 2 (top):
    // REGULAR_FG_RUN of 4 with the default foreground (white): above XOR white.
    let data = [0x64, 0x34, 0x12, 0x24];
    let out = codec::interleaved(&data, 4, 2, 16, &GREY).unwrap();
    assert_eq!(&out[..4], &[rgb16(0xEDCB); 4]);
    assert_eq!(&out[4..], &[rgb16(0x1234); 4]);
}

#[test]
fn rle_fgbg_image_on_the_first_line() {
    // REGULAR_FGBG_IMAGE of one 8-pixel unit, mask 0xA5 (LSB first):
    // foreground white where set, black where clear.
    let data = [0x41, 0xA5];
    let out = codec::interleaved_raw(&data, 8, 1, 16).unwrap();
    assert_eq!(out, [0xFFFF, 0, 0xFFFF, 0, 0, 0xFFFF, 0, 0xFFFF]);
}

#[test]
fn rle_lite_set_fg_black_white_dithered_24bpp() {
    // LITE_SET_FG_FG_RUN 4 (fg = 0x332211), BLACK, WHITE, LITE_DITHERED_RUN 1.
    let data = [0xC4, 0x11, 0x22, 0x33, 0xFE, 0xFD, 0xE1, 0x03, 0x02, 0x01, 0x06, 0x05, 0x04];
    let out = codec::interleaved(&data, 8, 1, 24, &GREY).unwrap();
    assert_eq!(out, [0xFF33_2211, 0xFF33_2211, 0xFF33_2211, 0xFF33_2211, 0xFF00_0000, 0xFFFF_FFFF, 0xFF01_0203, 0xFF04_0506]);
}

#[test]
fn rle_two_background_runs_insert_a_foreground_pixel() {
    // Line 1: REGULAR_COLOR_IMAGE 1, 2, 3, 4. Line 2: BG_RUN 2, BG_RUN 2 —
    // the second run starts with above XOR foreground.
    let data = [0x84, 1, 0, 2, 0, 3, 0, 4, 0, 0x02, 0x02];
    let raw = codec::interleaved_raw(&data, 4, 2, 16).unwrap();
    assert_eq!(raw, [1, 2, 3, 4, 1, 2, 3 ^ 0xFFFF, 4]);
}

#[test]
fn rle_mega_mega_color_run_and_special_fgbg() {
    // MEGA_MEGA_COLOR_RUN of 40 × 0x1234 fills line 1 of a 40-wide bitmap;
    // SPECIAL_FGBG_1 (mask 0x03) on line 2 then a BG run of 32.
    let mut data = std::vec![0xF3, 40, 0, 0x34, 0x12, 0xF9];
    data.extend_from_slice(&[0x00, 0]);
    let raw = codec::interleaved_raw(&data, 40, 2, 16).unwrap();
    assert!(raw[..40].iter().all(|&p| p == 0x1234));
    assert_eq!(&raw[40..44], &[0x1234 ^ 0xFFFF, 0x1234 ^ 0xFFFF, 0x1234, 0x1234]);
    assert!(raw[48..].iter().all(|&p| p == 0x1234));
}

#[test]
fn rle_truncated_stream_is_an_error() {
    assert_eq!(codec::interleaved_raw(&[0x64, 0x34], 4, 1, 16), Err(codec::CodecError::Truncated));
    assert_eq!(codec::interleaved_raw(&[0x7F, 0, 0], 4, 1, 16), Err(codec::CodecError::Overrun));
}

// ---------------------------------------------------------------------------
// Planar: a vector from MS-RDPEGDI 2.2.2.5.1, and round trips through the
// encoder of our server
// ---------------------------------------------------------------------------

#[test]
fn planar_rle_2x2_by_hand() {
    // RLE, no alpha. R: line 1 raw 10 20, line 2 deltas +1 −2 (encoded 2, 3).
    // G: zeros. B: 5 6, then deltas 0.
    let data = [0x30, 0x20, 10, 20, 0x20, 2, 3, 0x20, 0, 0, 0x20, 0, 0, 0x20, 5, 6, 0x20, 0, 0];
    let out = codec::planar(&data, 2, 2).unwrap();
    assert_eq!(out, [0xFF0B_0005, 0xFF12_0006, 0xFF0A_0005, 0xFF14_0006]);
}

#[test]
fn planar_raw_with_alpha() {
    // No RLE, alpha present: A, R, G, B planes of 1×2, then a pad byte.
    let data = [0x00, 0x80, 0xFF, 1, 2, 3, 4, 5, 6, 0];
    let out = codec::planar(&data, 1, 2).unwrap();
    // Bottom-up: the first row of each plane is the bottom row.
    assert_eq!(out, [0xFF02_0406, 0x8001_0305]);
}

#[test]
fn planar_round_trip_through_our_server_encoder() {
    let (w, h) = (100usize, 37usize);
    let frame: Vec<u32> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            if (x / 10 + y / 5) % 3 == 0 { 0x0010_2030 } else { (((x * 7) & 0xFF) as u32) << 16 | (((y * 5) & 0xFF) as u32) << 8 | ((x ^ y) as u32 & 0xFF) }
        })
        .collect();
    let rect = rdp::bitmap::Rect { x: 0, y: 0, w: w as u16, h: h as u16 };
    for planar in [true, false] {
        let encoded = rdp::bitmap::encode(rect, &frame, w, planar);
        let data = &encoded[18..];
        let out = codec::decode(data, w, h, 32, planar, &GREY).unwrap();
        for (i, (&a, &b)) in out.iter().zip(&frame).enumerate() {
            assert_eq!(a & 0x00FF_FFFF, b, "pixel {i}, planar {planar}");
        }
    }
}

#[test]
fn uncompressed_16bpp_rows_are_padded_and_bottom_up() {
    // 1×2 at 16 bits: each row 2 bytes + 2 of padding.
    let data = [0x00, 0xF8, 0, 0, 0x1F, 0x00, 0, 0];
    let out = codec::uncompressed(&data, 1, 2, 16, &GREY).unwrap();
    assert_eq!(out, [0xFF00_00FF, 0xFFFF_0000]);
}

// ---------------------------------------------------------------------------
// Pointer, clipboard and sound messages
// ---------------------------------------------------------------------------

#[test]
fn monochrome_style_pointer_with_and_mask() {
    // 2×1, 24-bit XOR: black and white; AND: first pixel transparent.
    let xor = [0, 0, 0, 0xFF, 0xFF, 0xFF, 0, 0];
    let and = [0x80, 0];
    let shape = crate::pointer::decode(24, 2, 1, (0, 0), &xor, &and).unwrap();
    assert_eq!(shape.pixels, [0, 0xFFFF_FFFF]);
}

#[test]
fn clipboard_exchange() {
    use crate::cliprdr::{Action, Clipboard};
    let mut clip = Clipboard::default();
    // Monitor Ready → our capabilities and format list.
    let Action::Send(list) = clip.on_message(&[1, 0, 0, 0, 0, 0, 0, 0], true) else { panic!() };
    assert_eq!(list.len(), 2);
    assert_eq!(&list[1][..2], &[2, 0]);
    // The server has CF_UNICODETEXT (short names): we confirm and ask.
    let mut format_list = std::vec![2, 0, 0, 0, 36, 0, 0, 0, 13, 0, 0, 0];
    format_list.extend_from_slice(&[0; 32]);
    let Action::Send(replies) = clip.on_message(&format_list, true) else { panic!() };
    assert_eq!(&replies[0][..4], &[3, 0, 1, 0]);
    assert_eq!(&replies[1][..2], &[4, 0]);
    // Its text comes.
    let mut response = std::vec![5, 0, 1, 0, 12, 0, 0, 0];
    for unit in "Да\r\n".encode_utf16().chain([0]) {
        response.extend_from_slice(&unit.to_le_bytes());
    }
    response[4] = (response.len() - 8) as u8;
    assert_eq!(clip.on_message(&response, true), Action::Text("Да\n".into()));
    // It asks for ours.
    assert_eq!(clip.on_message(&[4, 0, 0, 0, 4, 0, 0, 0, 13, 0, 0, 0], true), Action::WantText);
}

#[test]
fn sound_formats_training_and_wave2() {
    use crate::rdpsnd::Sound;
    let mut sound = Sound::default();
    // Formats: ADPCM (skipped) and PCM 44.1 kHz stereo 16-bit.
    let mut body = std::vec![];
    body.extend_from_slice(&[0; 4]);
    body.extend_from_slice(&[0; 4]);
    body.extend_from_slice(&[0; 4]);
    body.extend_from_slice(&[0, 0, 2, 0, 0]);
    body.extend_from_slice(&[8, 0, 0]);
    body.extend_from_slice(&[2, 0, 2, 0, 0x44, 0xAC, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0]);
    body.extend_from_slice(&[1, 0, 2, 0, 0x44, 0xAC, 0, 0, 0x10, 0xB1, 2, 0, 4, 0, 16, 0, 0, 0]);
    let mut message = std::vec![7, 0, body.len() as u8, 0];
    message.extend_from_slice(&body);
    let (replies, _) = sound.on_message(&message);
    assert_eq!(replies[0][0], 7);
    // One format listed back.
    assert_eq!(u16::from_le_bytes([replies[0][18], replies[0][19]]), 1);
    let (replies, _) = sound.on_message(&[6, 0, 4, 0, 0x34, 0x12, 0, 4]);
    assert_eq!(replies[0], [6, 0, 4, 0, 0x34, 0x12, 0, 4]);
    // Wave2 of 441 frames → about 480 frames at 48 kHz, and a confirmation.
    let mut wave = std::vec![0x0D, 0, 0, 0, 0x10, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0];
    wave.extend_from_slice(&[0u8; 441 * 4]);
    let (replies, chunk) = sound.on_message(&wave);
    assert_eq!(replies[0], [5, 0, 4, 0, 0x10, 0, 3, 0]);
    let pcm = crate::rdpsnd::to_system(&chunk.unwrap());
    assert_eq!(pcm.len(), 480 * 4);
}

/// RSA-2048 numbers of [`RSA_KEY`]: modulus, public and private exponent
/// (big-endian, without leading zeros).
fn rsa_numbers() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    use rdp::der;
    let key = unhex(RSA_KEY);
    let (pkcs8, _) = der::read(&key).unwrap();
    let octets = der::items(pkcs8.content).nth(2).unwrap().content;
    let (rsa, _) = der::read(octets).unwrap();
    let ints: Vec<&[u8]> = der::items(rsa.content).map(|e| e.content).collect();
    let strip = |mut v: &[u8]| {
        while v.first() == Some(&0) {
            v = &v[1..];
        }
        v.to_vec()
    };
    (strip(ints[1]), strip(ints[2]), strip(ints[3]))
}

fn license_blob(out: &mut Vec<u8>, kind: u16, data: &[u8]) {
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
}

fn license_request(certificate: &[u8], server_random: &[u8; 32]) -> Vec<u8> {
    let mut req = server_random.to_vec();
    req.extend_from_slice(&0x0006_0000u32.to_le_bytes());
    for text in ["Microsoft Corporation", "A02"] {
        let utf16: Vec<u8> = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        req.extend_from_slice(&(utf16.len() as u32).to_le_bytes());
        req.extend_from_slice(&utf16);
    }
    license_blob(&mut req, 0x000D, &1u32.to_le_bytes());
    license_blob(&mut req, 0x0003, certificate);
    req.extend_from_slice(&1u32.to_le_bytes());
    license_blob(&mut req, 0x000E, b"microsoft.com\0");
    req
}

#[test]
fn licensing_premaster_under_the_server_key_and_platform_challenge() {
    use crate::licensing;
    let (n, _, d) = rsa_numbers();
    let cert = unhex(RSA_CERT);
    let mut chain = Vec::new();
    chain.extend_from_slice(&0x8000_0002u32.to_le_bytes());
    chain.extend_from_slice(&1u32.to_le_bytes());
    chain.extend_from_slice(&(cert.len() as u32).to_le_bytes());
    chain.extend_from_slice(&cert);
    let server_random = [0x42u8; 32];
    let random: [u8; 80] = core::array::from_fn(|i| (i as u8).wrapping_mul(7).wrapping_add(1));
    let answer = licensing::new_license_request(&license_request(&chain, &server_random), &random, "roman", "FOSSAI").unwrap();
    assert!(!answer.without_key);
    let m = &answer.message;
    assert_eq!((m[0], m[1]), (licensing::NEW_LICENSE_REQUEST, 0x83));
    assert_eq!(usize::from(u16::from_le_bytes([m[2], m[3]])), m.len());
    assert_eq!(&m[4..8], &1u32.to_le_bytes());
    assert_eq!(&m[12..44], &random[..32]);
    assert_eq!(&m[44..48], &[0x02, 0x00, 0x08, 0x01]);
    // The server decrypts the premaster secret with its private key.
    let encrypted: Vec<u8> = m[48..48 + 256].iter().rev().copied().collect();
    let mut plain = std::vec![0u8; 256];
    assert!(x509::bigint::Modulus::new(&n).unwrap().modexp(&encrypted, &d, &mut plain));
    plain.reverse();
    assert_eq!(&plain[..48], &random[32..]);
    assert!(plain[48..].iter().all(|b| *b == 0));
    assert!(m[48 + 256..48 + 264].iter().all(|b| *b == 0));
    assert_eq!(&m[312..322], &[0x0F, 0x00, 0x06, 0x00, b'r', b'o', b'm', b'a', b'n', 0]);
    assert_eq!(&m[322..333], &[0x10, 0x00, 0x07, 0x00, b'F', b'O', b'S', b'S', b'A', b'I', 0]);

    // The same keys on the server side: the challenge, its MAC, the answer.
    let mut client_random = [0u8; 32];
    client_random.copy_from_slice(&random[..32]);
    let mut premaster = [0u8; 48];
    premaster.copy_from_slice(&plain[..48]);
    let keys = licensing::derive(&premaster, &client_random, &server_random);
    assert_eq!(keys.encryption, answer.keys.encryption);
    assert_ne!(keys.encryption, keys.mac_salt);
    let challenge = b"TEST\0\0\0\0\0\0\0\0\0\0\0\0";
    let mut encrypted = challenge.to_vec();
    rdp::crypto::Rc4::new(&keys.encryption).apply(&mut encrypted);
    let mut body = 0u32.to_le_bytes().to_vec();
    license_blob(&mut body, 0x0009, &encrypted);
    body.extend_from_slice(&licensing::mac(&keys.mac_salt, challenge));
    let (reply, mac_ok) = licensing::challenge_response(&body, &answer.keys, &[7; 16]).unwrap();
    assert!(mac_ok);
    assert_eq!(reply[0], licensing::PLATFORM_CHALLENGE_RESPONSE);
    let len = usize::from(u16::from_le_bytes([reply[6], reply[7]]));
    let mut data = reply[8..8 + len].to_vec();
    rdp::crypto::Rc4::new(&keys.encryption).apply(&mut data);
    assert_eq!(&data[..8], &[0x00, 0x01, 0x00, 0x01, 0x03, 0x00, 16, 0]);
    assert_eq!(&data[8..], challenge);
    let at = 8 + len;
    let len2 = usize::from(u16::from_le_bytes([reply[at + 2], reply[at + 3]]));
    let mut hwid = reply[at + 4..at + 4 + len2].to_vec();
    rdp::crypto::Rc4::new(&keys.encryption).apply(&mut hwid);
    assert_eq!(&hwid[4..], &[7; 16]);
    let mut both = data.clone();
    both.extend_from_slice(&hwid);
    assert_eq!(&reply[at + 4 + len2..], &licensing::mac(&keys.mac_salt, &both));
}

#[test]
fn licensing_proprietary_certificate_key() {
    let (n, e, _) = rsa_numbers();
    let mut key = Vec::new();
    key.extend_from_slice(b"RSA1");
    key.extend_from_slice(&((n.len() + 8) as u32).to_le_bytes());
    key.extend_from_slice(&((n.len() * 8) as u32).to_le_bytes());
    key.extend_from_slice(&((n.len() - 1) as u32).to_le_bytes());
    let mut exponent = [0u8; 4];
    exponent[4 - e.len()..].copy_from_slice(&e);
    key.extend_from_slice(&u32::from_be_bytes(exponent).to_le_bytes());
    key.extend(n.iter().rev());
    key.extend_from_slice(&[0; 8]);
    let mut cert = Vec::new();
    cert.extend_from_slice(&1u32.to_le_bytes());
    cert.extend_from_slice(&1u32.to_le_bytes());
    cert.extend_from_slice(&1u32.to_le_bytes());
    license_blob(&mut cert, 0x0006, &key);
    license_blob(&mut cert, 0x0008, &[0; 72]);
    assert_eq!(crate::licensing::server_key(&cert), Some((n, e)));
}

/// 13.12: the graphics pipeline end to end against our server — the client
/// offers GFX, the server opens the channel, confirms 10.7 and draws with
/// each of its codecs; the client's picture follows.
#[test]
fn graphics_pipeline_against_our_server() {
    for codec in [rdp::server::GfxCodec::Progressive, rdp::server::GfxCodec::RemoteFx, rdp::server::GfxCodec::Planar] {
        let mut host = TestHost { nla: false, counter: 1 };
        let mut server = Server::new(HostKey::from_secret(&[0x42; 32], "fossai-test").unwrap(), 800, 600);
        server.gfx_wanted = true;
        server.gfx_codec = codec;
        let mut client = Client::new(config(Wrap::Spnego, Security::Auto), &entropy(9));
        let (events, server_events) = pump(&mut client, &mut server, &mut host);
        assert!(client.is_active(), "{}", logged(&events));
        assert!(server.gfx_ready(), "{server_events:?}\n{}", logged(&events));
        assert!(client.gfx_active(), "{}", logged(&events));
        assert_eq!(client.graphics_summary(), "GFX 10.7");
        let frame = crate::rfx::tests_support::picture(800, 600);
        let rects = crate::rfx::tests_support::tiles_of(800, 600);
        let id = server.send_frame(&rects, &frame, 800, 1000).expect("a frame");
        let (events, server_events) = pump(&mut client, &mut server, &mut host);
        assert!(events.iter().any(|e| matches!(e, Event::GfxFrame { server_ms: 1000 })), "{}", logged(&events));
        assert!(events.iter().any(|e| matches!(e, Event::Update { .. })), "{}", logged(&events));
        assert!(server_events.iter().any(|e| matches!(e, ServerEvent::FrameAck { frame_id } if *frame_id == id)), "{server_events:?}");
        let got: Vec<u32> = client.frame().iter().map(|p| p & 0x00FF_FFFF).collect();
        let mut same = 0usize;
        for (a, b) in got.iter().zip(&frame) {
            let close = [0, 8, 16].iter().all(|s| (((a >> s) & 0xFF) as i32 - ((b >> s) & 0xFF) as i32).abs() <= 24);
            same += usize::from(close);
        }
        std::println!("{codec:?}: {same} of {} points close", frame.len());
        if codec == rdp::server::GfxCodec::Planar {
            assert_eq!(got, frame);
        } else {
            assert!(same > frame.len() * 97 / 100, "{codec:?}: {same}");
        }
        assert!(client.gfx_stats().unwrap().frames >= 1);
    }
}

/// Without GFX in the config the client asks for no `drdynvc` and the
/// server stays with bitmap updates (the old path still works).
#[test]
fn bitmap_updates_when_gfx_is_off() {
    let mut host = TestHost { nla: false, counter: 1 };
    let mut server = Server::new(HostKey::from_secret(&[0x42; 32], "fossai-test").unwrap(), 800, 600);
    server.gfx_wanted = true;
    let mut client = Client::new(Config { gfx: false, ..config(Wrap::Spnego, Security::Auto) }, &entropy(9));
    let (events, _) = pump(&mut client, &mut server, &mut host);
    assert!(client.is_active(), "{}", logged(&events));
    assert!(!server.gfx_ready());
    assert_eq!(client.graphics_summary(), "bitmap updates");
}

/// 14.12: the first seven messages of the graphics pipeline a real Windows 11
/// sent for its logon screen (1024x768; ZGFX, Caps Confirm, Reset Graphics,
/// Create Surface, RemoteFX Progressive, ClearCodec, cache), captured with
/// `mstsc /gfxdump` (scenario `rdpc-windows`). They decode without errors
/// into a mostly dark picture with the light text of the logon screen;
/// message 5 deletes its codec context and message 6 sends the password box
/// as tile differences to the surface's tiles.
/// `FOSSAI_GFX_PPM=path` writes the picture for a look.
#[test]
fn windows_logon_gfx_capture() {
    use crate::gfx::Gfx;
    // The capture shows a real machine's logon screen (its account name), so
    // it is NOT in the repository (Roman, 14.12): it lives only on the machine
    // that captured it, and the test is skipped where it is absent.
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/testdata/winlogon");
    let mut messages = Vec::new();
    for i in 0..7 {
        match std::fs::read(dir.join(alloc::format!("gfx-{i:02}.bin"))) {
            Ok(m) => messages.push(m),
            Err(_) => {
                std::eprintln!("windows_logon_gfx_capture: no capture in {}, skipped", dir.display());
                return;
            }
        }
    }
    let mut g = Gfx::new();
    for m in &messages {
        g.message(m);
    }
    let logs: Vec<String> = g.logs.drain(..).collect();
    assert_eq!(g.stats.errors, 0, "{}", logs.join("\n"));
    assert!(g.stats.drawn > 600, "{}", logs.join("\n"));
    let (w, h) = (1024usize, 768usize);
    let mut frame = std::vec![0u32; w * h];
    match g.direct() {
        Some(direct) if direct.len() == frame.len() => frame.copy_from_slice(direct),
        _ => g.compose(&mut frame, w, h, &[(0, 0, w, h)]),
    }
    if let Ok(path) = std::env::var("FOSSAI_GFX_PPM") {
        let mut ppm = std::format!("P6 {w} {h} 255\n").into_bytes();
        for p in &frame {
            ppm.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
        }
        std::fs::write(path, ppm).unwrap();
    }
    let luma = |p: u32| ((p >> 16) & 0xFF) * 3 + ((p >> 8) & 0xFF) * 6 + (p & 0xFF);
    let dark = frame.iter().filter(|&&p| luma(p) < 10 * 64).count();
    let light = frame.iter().filter(|&&p| luma(p) > 10 * 200).count();
    assert!(dark * 10 > w * h * 8, "dark {dark} of {}", w * h);
    assert!(light > 500, "light {light}");
    // The password box (Wire To Surface 2 «tile difference» right after a
    // Delete Encoding Context): dark like its frame, not grey.
    for x in [440, 500, 600] {
        let p = frame[445 * w + x];
        assert!(luma(p) < 10 * 64, "password box at {x},445: {p:08x}");
    }
}
