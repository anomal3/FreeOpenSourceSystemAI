//! TLS client of the remote desktop: 1.3 and 1.2 in one ClientHello.
//!
//! # Why not the `tls` crate
//!
//! The system's client (`tls::Session`) is TLS 1.3 with ChaCha20 only — the
//! right choice for GitHub and our update server, and a dead end here:
//! Schannel of Windows 10 (and Windows Server up to 2019) serves RDP over
//! TLS 1.2 only, with AES-GCM and an RSA certificate. Windows 11 and Server
//! 2022 answer TLS 1.3 with AES-GCM and sign `CertificateVerify` with RSA-PSS.
//! xrdp (OpenSSL) and our own `rdpd` take either.
//!
//! So this client offers both versions in one hello: TLS 1.3
//! (`TLS_AES_128_GCM_SHA256`, `TLS_CHACHA20_POLY1305_SHA256`) and TLS 1.2
//! with ECDHE (`ECDHE_{RSA,ECDSA}_WITH_{AES_128_GCM,CHACHA20_POLY1305}`),
//! key shares for X25519 and P-256 at once (no HelloRetryRequest round),
//! extended master secret for 1.2. Every suite hashes with SHA-256, so one
//! transcript serves the whole handshake. The key schedule of 1.3 is the
//! `tls` crate's (`tls::hkdf`); signatures are checked with `x509`.
//!
//! # What it does not check
//!
//! The certificate chain. An RDP server's certificate is self-signed in the
//! overwhelming majority of cases (Windows makes one at first start), and
//! mstsc asks the person instead of a trust store: that decision is the
//! program's ([`TlsClient::peer_certificate`], thumbprint remembered). What
//! *is* checked here is that the server holds the key of the certificate it
//! showed — the handshake signature — so a remembered thumbprint means
//! something.

use alloc::vec::Vec;

use aes_gcm::Aes128Gcm;
use aes_gcm::aead::{AeadInPlace, KeyInit};
use chacha20poly1305::ChaCha20Poly1305;
use sha2::{Digest, Sha256};
use tls::hkdf::{self, HASH_LEN};
use x509::cert::{Algorithm, PublicKey};
use x509::hash::Hash;

use crate::certinfo;

const V12: u16 = 0x0303;
const V13: u16 = 0x0304;

const TLS13_AES128: u16 = 0x1301;
const TLS13_CHACHA: u16 = 0x1303;
const ECDHE_RSA_AES128: u16 = 0xC02F;
const ECDHE_ECDSA_AES128: u16 = 0xC02B;
const ECDHE_RSA_CHACHA: u16 = 0xCCA8;
const ECDHE_ECDSA_CHACHA: u16 = 0xCCA9;
/// `TLS_EMPTY_RENEGOTIATION_INFO_SCSV`: we never renegotiate.
const SCSV: u16 = 0x00FF;

const SUITES: [u16; 7] = [TLS13_AES128, TLS13_CHACHA, ECDHE_RSA_AES128, ECDHE_ECDSA_AES128, ECDHE_RSA_CHACHA, ECDHE_ECDSA_CHACHA, SCSV];

const X25519: u16 = 0x001D;
const P256: u16 = 0x0017;

/// Signature schemes we can check. PKCS#1 first: Schannel of older Windows
/// signs TLS 1.2 with it; TLS 1.3 servers skip it (PSS only there).
const SCHEMES: [u16; 8] = [0x0401, 0x0804, 0x0501, 0x0805, 0x0601, 0x0806, 0x0403, 0x0503];

const CCS: u8 = 20;
const ALERT: u8 = 21;
const HANDSHAKE: u8 = 22;
const APP: u8 = 23;

const CLIENT_HELLO: u8 = 1;
const SERVER_HELLO: u8 = 2;
const NEW_SESSION_TICKET: u8 = 4;
const ENCRYPTED_EXTENSIONS: u8 = 8;
const CERTIFICATE: u8 = 11;
const SERVER_KEY_EXCHANGE: u8 = 12;
const CERTIFICATE_REQUEST: u8 = 13;
const SERVER_HELLO_DONE: u8 = 14;
const CERTIFICATE_VERIFY: u8 = 15;
const CLIENT_KEY_EXCHANGE: u8 = 16;
const FINISHED: u8 = 20;
const KEY_UPDATE: u8 = 24;

const HRR_RANDOM: [u8; 32] = [
    0xCF, 0x21, 0xAD, 0x74, 0xE5, 0x9A, 0x61, 0x11, 0xBE, 0x1D, 0x8C, 0x02, 0x1E, 0x65, 0xB8, 0x91, 0xC2, 0xA2, 0x11, 0x16, 0x7A,
    0xBB, 0x8C, 0x5E, 0x07, 0x9E, 0x09, 0xE2, 0xC8, 0xA8, 0x33, 0x9C,
];

const MAX_PLAIN: usize = 16_384;

/// Why the TLS layer stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TlsError {
    /// The server sent a fatal alert (its description code).
    Alert(u8),
    /// The server's bytes break the protocol; the text says where.
    Protocol(&'static str),
    /// The server chose what we do not do.
    Unsupported(&'static str),
    /// The handshake signature or `Finished` does not match the key.
    BadSignature,
    /// A record did not decrypt.
    BadRecord,
}

impl TlsError {
    /// For the person (Russian, as the program shows it).
    #[must_use]
    pub fn describe(&self) -> alloc::string::String {
        use alloc::format;
        match self {
            Self::Alert(40) => "сервер прервал согласование TLS (handshake_failure): нет общих наборов шифров".into(),
            Self::Alert(70) => "сервер не принимает эту версию TLS (protocol_version)".into(),
            Self::Alert(code) => format!("сервер прервал TLS (alert {code})"),
            Self::Protocol(what) => format!("ошибка протокола TLS: {what}"),
            Self::Unsupported(what) => format!("сервер выбрал то, что клиент не поддерживает: {what}"),
            Self::BadSignature => "подпись сервера в рукопожатии TLS не сходится с его сертификатом".into(),
            Self::BadRecord => "запись TLS не расшифровывается (данные повреждены или подменены)".into(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    ServerHello,
    /// TLS 1.3: EncryptedExtensions .. Finished.
    Flight13,
    /// TLS 1.2: Certificate .. ServerHelloDone.
    Flight12,
    /// TLS 1.2: our Finished went out, waiting for the server's CCS + Finished.
    Finish12,
    Ready,
    Closed,
}

enum Aead {
    Aes(Aes128Gcm),
    Chacha(ChaCha20Poly1305),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Tls13,
    /// TLS 1.2 AES-GCM: 4-byte salt, 8-byte explicit nonce in the record.
    Gcm12,
    /// TLS 1.2 ChaCha20-Poly1305 (RFC 7905): 12-byte IV XOR sequence.
    Chacha12,
}

struct Cipher {
    aead: Aead,
    iv: [u8; 12],
    seq: u64,
    mode: Mode,
}

impl Cipher {
    fn new(chacha: bool, key: &[u8], iv: &[u8], mode: Mode) -> Option<Self> {
        let aead = if chacha {
            Aead::Chacha(ChaCha20Poly1305::new_from_slice(key).ok()?)
        } else {
            Aead::Aes(Aes128Gcm::new_from_slice(key).ok()?)
        };
        let mut fixed = [0u8; 12];
        fixed[..iv.len()].copy_from_slice(iv);
        Some(Self { aead, iv: fixed, seq: 0, mode })
    }

    /// TLS 1.3 traffic keys from a traffic secret.
    fn tls13(suite: u16, secret: &[u8; HASH_LEN]) -> Option<Self> {
        let chacha = suite == TLS13_CHACHA;
        let mut key = [0u8; 32];
        let key = &mut key[..if chacha { 32 } else { 16 }];
        hkdf::expand_label(secret, "key", &[], key);
        let mut iv = [0u8; 12];
        hkdf::expand_label(secret, "iv", &[], &mut iv);
        Self::new(chacha, key, &iv, Mode::Tls13)
    }

    fn nonce(&self) -> [u8; 12] {
        let mut nonce = self.iv;
        if self.mode == Mode::Gcm12 {
            nonce[4..].copy_from_slice(&self.seq.to_be_bytes());
        } else {
            for (byte, seq) in nonce[4..].iter_mut().zip(self.seq.to_be_bytes()) {
                *byte ^= seq;
            }
        }
        nonce
    }

    fn encrypt(&self, nonce: &[u8; 12], ad: &[u8], data: &mut [u8]) -> [u8; 16] {
        let tag = match &self.aead {
            Aead::Aes(c) => c.encrypt_in_place_detached(aes_gcm::Nonce::from_slice(nonce), ad, data).map(|t| t.into()),
            Aead::Chacha(c) => c.encrypt_in_place_detached(chacha20poly1305::Nonce::from_slice(nonce), ad, data).map(|t| t.into()),
        };
        tag.unwrap_or([0; 16])
    }

    fn decrypt(&self, nonce: &[u8; 12], ad: &[u8], data: &mut [u8], tag: &[u8]) -> bool {
        match &self.aead {
            Aead::Aes(c) => c.decrypt_in_place_detached(aes_gcm::Nonce::from_slice(nonce), ad, data, aes_gcm::Tag::from_slice(tag)).is_ok(),
            Aead::Chacha(c) => c
                .decrypt_in_place_detached(chacha20poly1305::Nonce::from_slice(nonce), ad, data, chacha20poly1305::Tag::from_slice(tag))
                .is_ok(),
        }
    }

    /// A whole protected record of `kind` around `data` (≤ 16 KiB).
    fn seal(&mut self, kind: u8, data: &[u8], out: &mut Vec<u8>) {
        let nonce = self.nonce();
        match self.mode {
            Mode::Tls13 => {
                let len = data.len() + 1 + 16;
                let header = [APP, 3, 3, (len >> 8) as u8, len as u8];
                let mut body = Vec::with_capacity(len);
                body.extend_from_slice(data);
                body.push(kind);
                let tag = self.encrypt(&nonce, &header, &mut body);
                out.extend_from_slice(&header);
                out.extend_from_slice(&body);
                out.extend_from_slice(&tag);
            }
            Mode::Gcm12 | Mode::Chacha12 => {
                let explicit = if self.mode == Mode::Gcm12 { 8 } else { 0 };
                let len = explicit + data.len() + 16;
                let mut ad = [0u8; 13];
                ad[..8].copy_from_slice(&self.seq.to_be_bytes());
                ad[8] = kind;
                ad[9] = 3;
                ad[10] = 3;
                ad[11..].copy_from_slice(&(data.len() as u16).to_be_bytes());
                let mut body = data.to_vec();
                let tag = self.encrypt(&nonce, &ad, &mut body);
                out.extend_from_slice(&[kind, 3, 3, (len >> 8) as u8, len as u8]);
                if explicit != 0 {
                    out.extend_from_slice(&self.seq.to_be_bytes());
                }
                out.extend_from_slice(&body);
                out.extend_from_slice(&tag);
            }
        }
        self.seq += 1;
    }

    /// Open a record: `(content type, plaintext)`.
    fn open(&mut self, header: [u8; 5], mut body: Vec<u8>) -> Result<(u8, Vec<u8>), TlsError> {
        let result = match self.mode {
            Mode::Tls13 => {
                if body.len() < 17 {
                    return Err(TlsError::BadRecord);
                }
                let nonce = self.nonce();
                let tag_at = body.len() - 16;
                let (data, tag) = body.split_at_mut(tag_at);
                let tag: [u8; 16] = tag.try_into().map_err(|_| TlsError::BadRecord)?;
                if !self.decrypt(&nonce, &header, data, &tag) {
                    return Err(TlsError::BadRecord);
                }
                body.truncate(tag_at);
                // Strip the padding: the last non-zero byte is the real type.
                while body.last() == Some(&0) {
                    body.pop();
                }
                let kind = body.pop().ok_or(TlsError::Protocol("empty inner record"))?;
                (kind, body)
            }
            Mode::Gcm12 | Mode::Chacha12 => {
                let explicit = if self.mode == Mode::Gcm12 { 8 } else { 0 };
                if body.len() < explicit + 16 {
                    return Err(TlsError::BadRecord);
                }
                let mut nonce = self.nonce();
                if explicit != 0 {
                    nonce[4..].copy_from_slice(&body[..8]);
                }
                let plain_len = body.len() - explicit - 16;
                let mut ad = [0u8; 13];
                ad[..8].copy_from_slice(&self.seq.to_be_bytes());
                ad[8] = header[0];
                ad[9] = header[1];
                ad[10] = header[2];
                ad[11..].copy_from_slice(&(plain_len as u16).to_be_bytes());
                let tag: [u8; 16] = body[explicit + plain_len..].try_into().map_err(|_| TlsError::BadRecord)?;
                let mut data = body[explicit..explicit + plain_len].to_vec();
                if !self.decrypt(&nonce, &ad, &mut data, &tag) {
                    return Err(TlsError::BadRecord);
                }
                (header[0], data)
            }
        };
        self.seq += 1;
        Ok(result)
    }
}

/// TLS 1.2 PRF with SHA-256 (RFC 5246, §5).
fn prf(secret: &[u8], label: &[u8], seed: &[&[u8]], out: &mut [u8]) {
    let mut parts: Vec<&[u8]> = Vec::with_capacity(seed.len() + 1);
    parts.push(label);
    parts.extend_from_slice(seed);
    let mut a = hkdf::hmac(secret, &parts);
    let mut written = 0;
    while written < out.len() {
        let mut with_a: Vec<&[u8]> = Vec::with_capacity(parts.len() + 1);
        with_a.push(&a);
        with_a.extend_from_slice(&parts);
        let block = hkdf::hmac(secret, &with_a);
        let take = (out.len() - written).min(HASH_LEN);
        out[written..written + take].copy_from_slice(&block[..take]);
        written += take;
        a = hkdf::hmac(secret, &[&a]);
    }
}

fn be16(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?]))
}

fn be24(data: &[u8], at: usize) -> Option<usize> {
    Some((usize::from(*data.get(at)?) << 16) | (usize::from(*data.get(at + 1)?) << 8) | usize::from(*data.get(at + 2)?))
}

/// A forward reader over handshake bytes.
struct Rd<'a> {
    data: &'a [u8],
}

impl<'a> Rd<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], TlsError> {
        if self.data.len() < n {
            return Err(TlsError::Protocol("short handshake message"));
        }
        let (head, rest) = self.data.split_at(n);
        self.data = rest;
        Ok(head)
    }
    fn u8(&mut self) -> Result<u8, TlsError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, TlsError> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
    fn u24(&mut self) -> Result<usize, TlsError> {
        let b = self.take(3)?;
        Ok((usize::from(b[0]) << 16) | (usize::from(b[1]) << 8) | usize::from(b[2]))
    }
    fn vec8(&mut self) -> Result<&'a [u8], TlsError> {
        let n = usize::from(self.u8()?);
        self.take(n)
    }
    fn vec16(&mut self) -> Result<&'a [u8], TlsError> {
        let n = usize::from(self.u16()?);
        self.take(n)
    }
    fn vec24(&mut self) -> Result<&'a [u8], TlsError> {
        let n = self.u24()?;
        self.take(n)
    }
}

fn push16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_be_bytes());
}

/// Patch a big-endian length of `width` bytes at `at`: everything after it.
fn close_len(out: &mut [u8], at: usize, width: usize) {
    let len = out.len() - at - width;
    for i in 0..width {
        out[at + i] = (len >> (8 * (width - 1 - i))) as u8;
    }
}

fn handshake_message(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 4);
    out.push(kind);
    out.extend_from_slice(&[(body.len() >> 16) as u8, (body.len() >> 8) as u8, body.len() as u8]);
    out.extend_from_slice(body);
    out
}

/// The handshake signature scheme as an `x509` algorithm.
fn scheme_algorithm(scheme: u16, tls13: bool) -> Option<Algorithm> {
    Some(match scheme {
        0x0804 => Algorithm::RsaPss(Hash::Sha256),
        0x0805 => Algorithm::RsaPss(Hash::Sha384),
        0x0806 => Algorithm::RsaPss(Hash::Sha512),
        0x0401 if !tls13 => Algorithm::RsaPkcs1(Hash::Sha256),
        0x0501 if !tls13 => Algorithm::RsaPkcs1(Hash::Sha384),
        0x0601 if !tls13 => Algorithm::RsaPkcs1(Hash::Sha512),
        0x0403 => Algorithm::Ecdsa(Hash::Sha256),
        0x0503 => Algorithm::Ecdsa(Hash::Sha384),
        _ => return None,
    })
}

/// The TLS client. No I/O: bytes in through [`TlsClient::feed`], out through
/// [`TlsClient::take_outgoing`].
pub struct TlsClient {
    phase: Phase,
    version: u16,
    suite: u16,
    random: [u8; 32],
    server_random: [u8; 32],
    x25519: [u8; 32],
    p256: [u8; 32],
    transcript: Sha256,
    out: Vec<u8>,
    inbuf: Vec<u8>,
    plain: Vec<u8>,
    hs: Vec<u8>,
    read: Option<Cipher>,
    write: Option<Cipher>,
    pending_read: Option<Cipher>,
    certs: Vec<Vec<u8>>,
    // TLS 1.3
    c_hs: [u8; HASH_LEN],
    s_hs: [u8; HASH_LEN],
    master13: [u8; HASH_LEN],
    s_ap: [u8; HASH_LEN],
    cert_context: Option<Vec<u8>>,
    verified13: bool,
    // TLS 1.2
    ems: bool,
    kx: Option<(u16, Vec<u8>)>,
    cert_requested12: bool,
    master12: [u8; 48],
}

impl TlsClient {
    /// Start: the ClientHello is waiting in [`Self::take_outgoing`].
    /// `entropy` — fresh random bytes (client random, session id, the two
    /// key shares); `sni` — the host name when it is a name, not an address.
    #[must_use]
    pub fn new(entropy: &[u8; 128], sni: Option<&str>) -> Self {
        let mut random = [0u8; 32];
        random.copy_from_slice(&entropy[..32]);
        let mut session_id = [0u8; 32];
        session_id.copy_from_slice(&entropy[32..64]);
        let mut x25519 = [0u8; 32];
        x25519.copy_from_slice(&entropy[64..96]);
        let mut p256 = [0u8; 32];
        p256.copy_from_slice(&entropy[96..128]);
        // A P-256 scalar must be below the group order: the top byte below
        // 0xFF keeps it there whatever the rest is.
        p256[0] &= 0x7F;
        p256[31] |= 1;
        let mut client = Self {
            phase: Phase::ServerHello,
            version: 0,
            suite: 0,
            random,
            server_random: [0; 32],
            x25519,
            p256,
            transcript: Sha256::new(),
            out: Vec::new(),
            inbuf: Vec::new(),
            plain: Vec::new(),
            hs: Vec::new(),
            read: None,
            write: None,
            pending_read: None,
            certs: Vec::new(),
            c_hs: [0; HASH_LEN],
            s_hs: [0; HASH_LEN],
            master13: [0; HASH_LEN],
            s_ap: [0; HASH_LEN],
            cert_context: None,
            verified13: false,
            ems: false,
            kx: None,
            cert_requested12: false,
            master12: [0; 48],
        };
        let hello = client.client_hello(&session_id, sni);
        client.transcript.update(&hello);
        client.out.extend_from_slice(&[HANDSHAKE, 3, 1, (hello.len() >> 8) as u8, hello.len() as u8]);
        client.out.extend_from_slice(&hello);
        client
    }

    fn x25519_public(&self) -> [u8; 32] {
        let secret = x25519_dalek::StaticSecret::from(self.x25519);
        x25519_dalek::PublicKey::from(&secret).to_bytes()
    }

    fn p256_public(&self) -> Vec<u8> {
        use p256::elliptic_curve::sec1::ToEncodedPoint;
        match p256::SecretKey::from_slice(&self.p256) {
            Ok(secret) => secret.public_key().to_encoded_point(false).as_bytes().to_vec(),
            Err(_) => Vec::new(),
        }
    }

    fn shared(&self, group: u16, peer: &[u8]) -> Result<Vec<u8>, TlsError> {
        match group {
            X25519 => {
                let peer: [u8; 32] = peer.try_into().map_err(|_| TlsError::Protocol("bad X25519 share"))?;
                let secret = x25519_dalek::StaticSecret::from(self.x25519);
                let shared = secret.diffie_hellman(&x25519_dalek::PublicKey::from(peer)).to_bytes();
                if shared == [0; 32] {
                    return Err(TlsError::Protocol("X25519 share of low order"));
                }
                Ok(shared.to_vec())
            }
            P256 => {
                let secret = p256::SecretKey::from_slice(&self.p256).map_err(|_| TlsError::Protocol("P-256 key"))?;
                let public = p256::PublicKey::from_sec1_bytes(peer).map_err(|_| TlsError::Protocol("bad P-256 share"))?;
                let shared = p256::ecdh::diffie_hellman(secret.to_nonzero_scalar(), public.as_affine());
                Ok(shared.raw_secret_bytes().to_vec())
            }
            _ => Err(TlsError::Unsupported("key exchange group")),
        }
    }

    fn client_hello(&self, session_id: &[u8; 32], sni: Option<&str>) -> Vec<u8> {
        let mut body = Vec::with_capacity(400);
        push16(&mut body, V12);
        body.extend_from_slice(&self.random);
        body.push(32);
        body.extend_from_slice(session_id);
        push16(&mut body, (SUITES.len() * 2) as u16);
        for suite in SUITES {
            push16(&mut body, suite);
        }
        body.extend_from_slice(&[1, 0]);
        let ext_at = body.len();
        push16(&mut body, 0);
        if let Some(name) = sni.filter(|n| !n.is_empty() && n.len() < 250) {
            push16(&mut body, 0);
            push16(&mut body, (name.len() + 5) as u16);
            push16(&mut body, (name.len() + 3) as u16);
            body.push(0);
            push16(&mut body, name.len() as u16);
            body.extend_from_slice(name.as_bytes());
        }
        // supported_groups
        push16(&mut body, 10);
        push16(&mut body, 6);
        push16(&mut body, 4);
        push16(&mut body, X25519);
        push16(&mut body, P256);
        // ec_point_formats: uncompressed
        push16(&mut body, 11);
        push16(&mut body, 2);
        body.extend_from_slice(&[1, 0]);
        // signature_algorithms
        push16(&mut body, 13);
        push16(&mut body, (SCHEMES.len() * 2 + 2) as u16);
        push16(&mut body, (SCHEMES.len() * 2) as u16);
        for scheme in SCHEMES {
            push16(&mut body, scheme);
        }
        // extended_master_secret
        push16(&mut body, 23);
        push16(&mut body, 0);
        // supported_versions: 1.3, 1.2
        push16(&mut body, 43);
        push16(&mut body, 5);
        body.push(4);
        push16(&mut body, V13);
        push16(&mut body, V12);
        // psk_key_exchange_modes: psk_dhe_ke (some servers want it with 1.3)
        push16(&mut body, 45);
        push16(&mut body, 2);
        body.extend_from_slice(&[1, 1]);
        // key_share: X25519 and P-256
        let p256 = self.p256_public();
        push16(&mut body, 51);
        let ks_at = body.len();
        push16(&mut body, 0);
        push16(&mut body, 0);
        push16(&mut body, X25519);
        push16(&mut body, 32);
        body.extend_from_slice(&self.x25519_public());
        if !p256.is_empty() {
            push16(&mut body, P256);
            push16(&mut body, p256.len() as u16);
            body.extend_from_slice(&p256);
        }
        let len = body.len();
        close_len(&mut body, ks_at + 2, 2);
        let list = len - ks_at - 4;
        body[ks_at..ks_at + 2].copy_from_slice(&((list + 2) as u16).to_be_bytes());
        close_len(&mut body, ext_at, 2);
        handshake_message(CLIENT_HELLO, &body)
    }

    /// Handshake done: application data flows.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.phase == Phase::Ready
    }

    /// The server closed the TLS session (close_notify).
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.phase == Phase::Closed
    }

    /// The server's certificate (DER), once it came.
    #[must_use]
    pub fn peer_certificate(&self) -> Option<&[u8]> {
        self.certs.first().map(Vec::as_slice)
    }

    /// "TLS 1.3, AES-128-GCM" — for the log and the connection info.
    #[must_use]
    pub fn describe(&self) -> &'static str {
        match self.suite {
            TLS13_AES128 => "TLS 1.3, AES-128-GCM",
            TLS13_CHACHA => "TLS 1.3, ChaCha20-Poly1305",
            ECDHE_RSA_AES128 => "TLS 1.2, ECDHE-RSA, AES-128-GCM",
            ECDHE_ECDSA_AES128 => "TLS 1.2, ECDHE-ECDSA, AES-128-GCM",
            ECDHE_RSA_CHACHA => "TLS 1.2, ECDHE-RSA, ChaCha20-Poly1305",
            ECDHE_ECDSA_CHACHA => "TLS 1.2, ECDHE-ECDSA, ChaCha20-Poly1305",
            _ => "TLS",
        }
    }

    pub fn take_outgoing(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.out)
    }

    #[must_use]
    pub fn has_outgoing(&self) -> bool {
        !self.out.is_empty()
    }

    pub fn take_plaintext(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.plain)
    }

    /// Application data out (after the handshake).
    pub fn send(&mut self, data: &[u8]) {
        if self.phase != Phase::Ready {
            return;
        }
        if let Some(write) = self.write.as_mut() {
            for piece in data.chunks(MAX_PLAIN) {
                write.seal(APP, piece, &mut self.out);
            }
        }
    }

    /// Say goodbye (close_notify).
    pub fn close(&mut self) {
        if let Some(write) = self.write.as_mut() {
            write.seal(ALERT, &[1, 0], &mut self.out);
        }
        self.phase = Phase::Closed;
    }

    /// Bytes from the socket.
    pub fn feed(&mut self, data: &[u8]) -> Result<(), TlsError> {
        self.inbuf.extend_from_slice(data);
        loop {
            if self.phase == Phase::Closed || self.inbuf.len() < 5 {
                return Ok(());
            }
            let len = usize::from(u16::from_be_bytes([self.inbuf[3], self.inbuf[4]]));
            if len > MAX_PLAIN + 2048 {
                return Err(TlsError::Protocol("record too long"));
            }
            if self.inbuf.len() < 5 + len {
                return Ok(());
            }
            let header: [u8; 5] = [self.inbuf[0], self.inbuf[1], self.inbuf[2], self.inbuf[3], self.inbuf[4]];
            let body: Vec<u8> = self.inbuf[5..5 + len].to_vec();
            self.inbuf.drain(..5 + len);
            if header[0] == CCS {
                // TLS 1.3 middlebox compatibility: one CCS, ignored. TLS 1.2:
                // the server's keys start with the next record.
                if self.version == V12 && self.phase == Phase::Finish12 {
                    self.read = self.pending_read.take();
                    if self.read.is_none() {
                        return Err(TlsError::Protocol("ChangeCipherSpec too early"));
                    }
                }
                continue;
            }
            let (kind, data) = match self.read.as_mut() {
                Some(read) => read.open(header, body)?,
                None => (header[0], body),
            };
            match kind {
                ALERT => {
                    let description = data.get(1).copied().unwrap_or(0);
                    if description == 0 {
                        self.phase = Phase::Closed;
                        return Ok(());
                    }
                    if data.first() == Some(&1) && description != 0 {
                        // Warning-level alerts other than close_notify: carry on.
                        continue;
                    }
                    return Err(TlsError::Alert(description));
                }
                HANDSHAKE => {
                    self.hs.extend_from_slice(&data);
                    self.handshake()?;
                }
                APP => {
                    if self.phase != Phase::Ready {
                        return Err(TlsError::Protocol("application data before the handshake ended"));
                    }
                    self.plain.extend_from_slice(&data);
                }
                _ => return Err(TlsError::Protocol("unknown record type")),
            }
        }
    }

    fn handshake(&mut self) -> Result<(), TlsError> {
        loop {
            if self.hs.len() < 4 {
                return Ok(());
            }
            let len = be24(&self.hs, 1).unwrap_or(0);
            if len > 1 << 20 {
                return Err(TlsError::Protocol("handshake message too long"));
            }
            if self.hs.len() < 4 + len {
                return Ok(());
            }
            let message: Vec<u8> = self.hs.drain(..4 + len).collect();
            let kind = message[0];
            let body = &message[4..];
            match (self.phase, kind) {
                (Phase::ServerHello, SERVER_HELLO) => {
                    self.transcript.update(&message);
                    self.server_hello(body)?;
                    if self.version == V13 && !self.hs.is_empty() {
                        return Err(TlsError::Protocol("data after ServerHello under the old keys"));
                    }
                }
                (Phase::Flight13, _) => self.flight13(kind, &message)?,
                (Phase::Flight12, _) => self.flight12(kind, &message)?,
                (Phase::Finish12, FINISHED) => {
                    let hash = self.hash();
                    let mut expected = [0u8; 12];
                    prf(&self.master12, b"server finished", &[&hash], &mut expected);
                    if body != expected {
                        return Err(TlsError::BadSignature);
                    }
                    self.transcript.update(&message);
                    self.phase = Phase::Ready;
                }
                (Phase::Ready, NEW_SESSION_TICKET) => {}
                (Phase::Ready, KEY_UPDATE) if self.version == V13 => {
                    // The server's keys move on; we do not ask ours to.
                    let next = {
                        let mut out = [0u8; HASH_LEN];
                        hkdf::expand_label(&self.s_ap, "traffic upd", &[], &mut out);
                        out
                    };
                    self.s_ap = next;
                    self.read = Cipher::tls13(self.suite, &next);
                    if body.first() == Some(&1) {
                        return Err(TlsError::Unsupported("KeyUpdate asked of the client"));
                    }
                }
                (Phase::Ready, CERTIFICATE_REQUEST) => return Err(TlsError::Unsupported("post-handshake authentication")),
                _ => return Err(TlsError::Protocol("unexpected handshake message")),
            }
        }
    }

    fn hash(&self) -> [u8; HASH_LEN] {
        self.transcript.clone().finalize().into()
    }

    fn server_hello(&mut self, body: &[u8]) -> Result<(), TlsError> {
        let mut r = Rd { data: body };
        let legacy = r.u16()?;
        let random = r.take(32)?;
        if random == HRR_RANDOM {
            return Err(TlsError::Unsupported("HelloRetryRequest"));
        }
        self.server_random.copy_from_slice(random);
        let _session = r.vec8()?;
        let suite = r.u16()?;
        let _compression = r.u8()?;
        let mut version = legacy;
        let mut share: Option<(u16, Vec<u8>)> = None;
        if !r.data.is_empty() {
            let mut ext = Rd { data: r.vec16()? };
            while !ext.data.is_empty() {
                let kind = ext.u16()?;
                let data = ext.vec16()?;
                match kind {
                    43 => version = be16(data, 0).ok_or(TlsError::Protocol("supported_versions"))?,
                    51 => {
                        let mut s = Rd { data };
                        let group = s.u16()?;
                        share = Some((group, s.vec16()?.to_vec()));
                    }
                    23 => self.ems = true,
                    _ => {}
                }
            }
        }
        self.suite = suite;
        self.version = version;
        match version {
            V13 => {
                if suite != TLS13_AES128 && suite != TLS13_CHACHA {
                    return Err(TlsError::Unsupported("cipher suite for TLS 1.3"));
                }
                let (group, key) = share.ok_or(TlsError::Protocol("TLS 1.3 without key_share"))?;
                let shared = self.shared(group, &key)?;
                let zeros = [0u8; HASH_LEN];
                let early = hkdf::extract(&zeros, &zeros);
                let derived = hkdf::derive_empty(&early, "derived");
                let handshake = hkdf::extract(&derived, &shared);
                let hash = self.hash();
                self.c_hs = hkdf::derive_secret(&handshake, "c hs traffic", &hash);
                self.s_hs = hkdf::derive_secret(&handshake, "s hs traffic", &hash);
                let derived = hkdf::derive_empty(&handshake, "derived");
                self.master13 = hkdf::extract(&derived, &zeros);
                self.read = Some(Cipher::tls13(suite, &self.s_hs).ok_or(TlsError::Protocol("keys"))?);
                self.phase = Phase::Flight13;
            }
            V12 => {
                if !matches!(suite, ECDHE_RSA_AES128 | ECDHE_ECDSA_AES128 | ECDHE_RSA_CHACHA | ECDHE_ECDSA_CHACHA) {
                    return Err(TlsError::Unsupported("cipher suite for TLS 1.2"));
                }
                // We offered 1.3: a 1.3 server falling back says so here.
                if &self.server_random[24..] == b"DOWNGRD\x01" {
                    return Err(TlsError::Protocol("downgrade to TLS 1.2 detected"));
                }
                self.phase = Phase::Flight12;
            }
            _ => return Err(TlsError::Unsupported("TLS version older than 1.2")),
        }
        Ok(())
    }

    fn certificate_list(&mut self, body: &[u8], tls13: bool) -> Result<(), TlsError> {
        let mut r = Rd { data: body };
        if tls13 {
            let _context = r.vec8()?;
        }
        let mut list = Rd { data: r.vec24()? };
        self.certs.clear();
        while !list.data.is_empty() {
            self.certs.push(list.vec24()?.to_vec());
            if tls13 {
                let _ext = list.vec16()?;
            }
        }
        if self.certs.is_empty() {
            return Err(TlsError::Protocol("the server sent no certificate"));
        }
        Ok(())
    }

    /// Check a handshake signature with the leaf certificate's key.
    fn check_signature(&self, scheme: u16, message: &[&[u8]], signature: &[u8], tls13: bool) -> Result<(), TlsError> {
        let leaf = self.certs.first().ok_or(TlsError::Protocol("signature before the certificate"))?;
        let algorithm = scheme_algorithm(scheme, tls13).ok_or(TlsError::Unsupported("signature scheme"))?;
        let key = certinfo::public_key(leaf).ok_or(TlsError::Unsupported("certificate key"))?;
        let ok = match (&key, algorithm) {
            (certinfo::Key::Rsa { modulus, exponent }, _) => {
                let key = PublicKey::Rsa(x509::rsa::PublicKey { modulus, exponent });
                algorithm.verify(&key, message, signature)
            }
            (certinfo::Key::Ec { curve, point }, _) => {
                let key = PublicKey::Ec { curve: *curve, point };
                algorithm.verify(&key, message, signature)
            }
        };
        if ok { Ok(()) } else { Err(TlsError::BadSignature) }
    }

    fn flight13(&mut self, kind: u8, message: &[u8]) -> Result<(), TlsError> {
        let body = &message[4..];
        match kind {
            ENCRYPTED_EXTENSIONS => self.transcript.update(message),
            CERTIFICATE_REQUEST => {
                let mut r = Rd { data: body };
                self.cert_context = Some(r.vec8()?.to_vec());
                self.transcript.update(message);
            }
            CERTIFICATE => {
                self.certificate_list(body, true)?;
                self.transcript.update(message);
            }
            CERTIFICATE_VERIFY => {
                let mut r = Rd { data: body };
                let scheme = r.u16()?;
                let signature = r.vec16()?;
                let hash = self.hash();
                let spaces = [0x20u8; 64];
                self.check_signature(scheme, &[&spaces, b"TLS 1.3, server CertificateVerify\0", &hash], signature, true)?;
                self.verified13 = true;
                self.transcript.update(message);
            }
            FINISHED => {
                if !self.verified13 {
                    return Err(TlsError::Protocol("Finished without CertificateVerify"));
                }
                let mut key = [0u8; HASH_LEN];
                hkdf::expand_label(&self.s_hs, "finished", &[], &mut key);
                let expected = hkdf::hmac(&key, &[&self.hash()]);
                if body != expected {
                    return Err(TlsError::BadSignature);
                }
                self.transcript.update(message);
                let hash = self.hash();
                let c_ap = hkdf::derive_secret(&self.master13, "c ap traffic", &hash);
                self.s_ap = hkdf::derive_secret(&self.master13, "s ap traffic", &hash);
                // Our flight: CCS (middlebox compatibility), [Certificate], Finished.
                self.out.extend_from_slice(&[CCS, 3, 3, 0, 1, 1]);
                let mut write = Cipher::tls13(self.suite, &self.c_hs).ok_or(TlsError::Protocol("keys"))?;
                if let Some(context) = self.cert_context.take() {
                    let mut body = Vec::new();
                    body.push(context.len() as u8);
                    body.extend_from_slice(&context);
                    body.extend_from_slice(&[0, 0, 0]);
                    let cert = handshake_message(CERTIFICATE, &body);
                    self.transcript.update(&cert);
                    write.seal(HANDSHAKE, &cert, &mut self.out);
                }
                let mut key = [0u8; HASH_LEN];
                hkdf::expand_label(&self.c_hs, "finished", &[], &mut key);
                let verify = hkdf::hmac(&key, &[&self.hash()]);
                let finished = handshake_message(FINISHED, &verify);
                self.transcript.update(&finished);
                write.seal(HANDSHAKE, &finished, &mut self.out);
                self.write = Cipher::tls13(self.suite, &c_ap);
                self.read = Cipher::tls13(self.suite, &self.s_ap);
                self.phase = Phase::Ready;
            }
            _ => return Err(TlsError::Protocol("unexpected TLS 1.3 handshake message")),
        }
        Ok(())
    }

    fn flight12(&mut self, kind: u8, message: &[u8]) -> Result<(), TlsError> {
        let body = &message[4..];
        match kind {
            CERTIFICATE => {
                self.certificate_list(body, false)?;
                self.transcript.update(message);
            }
            SERVER_KEY_EXCHANGE => {
                let mut r = Rd { data: body };
                if r.u8()? != 3 {
                    return Err(TlsError::Unsupported("ServerKeyExchange without a named curve"));
                }
                let group = r.u16()?;
                let public = r.vec8()?.to_vec();
                let params_len = body.len() - r.data.len();
                let params = &body[..params_len];
                let scheme = r.u16()?;
                let signature = r.vec16()?;
                self.check_signature(scheme, &[&self.random, &self.server_random, params], signature, false)?;
                self.kx = Some((group, public));
                self.transcript.update(message);
            }
            CERTIFICATE_REQUEST => {
                self.cert_requested12 = true;
                self.transcript.update(message);
            }
            SERVER_HELLO_DONE => {
                self.transcript.update(message);
                self.finish12()?;
            }
            _ => return Err(TlsError::Protocol("unexpected TLS 1.2 handshake message")),
        }
        Ok(())
    }

    fn finish12(&mut self) -> Result<(), TlsError> {
        let (group, peer) = self.kx.take().ok_or(TlsError::Unsupported("TLS 1.2 without ECDHE"))?;
        let shared = self.shared(group, &peer)?;
        let mut flight = Vec::new();
        if self.cert_requested12 {
            let cert = handshake_message(CERTIFICATE, &[0, 0, 0]);
            self.transcript.update(&cert);
            flight.extend_from_slice(&cert);
        }
        let public = if group == X25519 { self.x25519_public().to_vec() } else { self.p256_public() };
        let mut body = Vec::with_capacity(public.len() + 1);
        body.push(public.len() as u8);
        body.extend_from_slice(&public);
        let kx = handshake_message(CLIENT_KEY_EXCHANGE, &body);
        self.transcript.update(&kx);
        flight.extend_from_slice(&kx);
        if self.ems {
            let session_hash = self.hash();
            prf(&shared, b"extended master secret", &[&session_hash], &mut self.master12);
        } else {
            let (client, server) = (self.random, self.server_random);
            prf(&shared, b"master secret", &[&client, &server], &mut self.master12);
        }
        let chacha = matches!(self.suite, ECDHE_RSA_CHACHA | ECDHE_ECDSA_CHACHA);
        let (key_len, iv_len) = if chacha { (32, 12) } else { (16, 4) };
        let mut block = [0u8; 2 * 32 + 2 * 12];
        let block = &mut block[..2 * key_len + 2 * iv_len];
        let (client, server) = (self.random, self.server_random);
        prf(&self.master12, b"key expansion", &[&server, &client], block);
        let mode = if chacha { Mode::Chacha12 } else { Mode::Gcm12 };
        let client_key = &block[..key_len];
        let server_key = &block[key_len..2 * key_len];
        let client_iv = &block[2 * key_len..2 * key_len + iv_len];
        let server_iv = &block[2 * key_len + iv_len..];
        let mut write = Cipher::new(chacha, client_key, client_iv, mode).ok_or(TlsError::Protocol("keys"))?;
        self.pending_read = Cipher::new(chacha, server_key, server_iv, mode);
        self.out.extend_from_slice(&[HANDSHAKE, 3, 3, (flight.len() >> 8) as u8, flight.len() as u8]);
        self.out.extend_from_slice(&flight);
        self.out.extend_from_slice(&[CCS, 3, 3, 0, 1, 1]);
        let mut verify = [0u8; 12];
        let hash = self.hash();
        prf(&self.master12, b"client finished", &[&hash], &mut verify);
        let finished = handshake_message(FINISHED, &verify);
        self.transcript.update(&finished);
        write.seal(HANDSHAKE, &finished, &mut self.out);
        self.write = Some(write);
        self.phase = Phase::Finish12;
        Ok(())
    }
}
