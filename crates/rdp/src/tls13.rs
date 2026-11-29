//! TLS 1.3 server (RFC 8446): what the "Enhanced RDP Security" of RDP needs.
//!
//! * TLS 1.3 only; suites `TLS_AES_128_GCM_SHA256` and
//!   `TLS_CHACHA20_POLY1305_SHA256` (both on SHA-256, the key schedule of our
//!   client crate), groups X25519 and secp256r1 with HelloRetryRequest when
//!   the client guessed another key share;
//! * certificate ECDSA P-256 ([`crate::cert::HostKey`]), signature scheme
//!   `ecdsa_secp256r1_sha256`;
//! * no client certificates, no tickets, no 0-RTT; KeyUpdate from the client
//!   is followed.
//!
//! No I/O: [`TlsServer::feed`] takes bytes from the socket,
//! [`TlsServer::take_outgoing`] gives bytes for it, [`TlsServer::take_plaintext`]
//! the decrypted stream, [`TlsServer::send`] encrypts.

use alloc::vec::Vec;

use aes_gcm::Aes128Gcm;
use aes_gcm::aead::{AeadInPlace, KeyInit};
use chacha20poly1305::ChaCha20Poly1305;
use sha2::{Digest, Sha256};
use tls::hkdf::{HASH_LEN, derive_empty, derive_secret, expand_label, extract, hmac};

use crate::cert::HostKey;
use p256::elliptic_curve::sec1::ToEncodedPoint;

const AES_128_GCM: u16 = 0x1301;
const CHACHA20: u16 = 0x1303;
const X25519: u16 = 0x001D;
const SECP256R1: u16 = 0x0017;
const ECDSA_P256_SHA256: u16 = 0x0403;

const HELLO_RETRY_RANDOM: [u8; 32] = [
    0xCF, 0x21, 0xAD, 0x74, 0xE5, 0x9A, 0x61, 0x11, 0xBE, 0x1D, 0x8C, 0x02, 0x1E, 0x65, 0xB8, 0x91, 0xC2, 0xA2, 0x11,
    0x16, 0x7A, 0xBB, 0x8C, 0x5E, 0x07, 0x9E, 0x09, 0xE2, 0xC8, 0xA8, 0x33, 0x9C,
];

const MAX_RECORD: usize = 16_384;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TlsError {
    /// Bytes that are not TLS (or a broken record).
    Garbage,
    /// The client does not speak TLS 1.3 (Windows 10 mstsc without 1.3, say).
    NoTls13,
    /// Nothing in common: suites, groups or signature schemes.
    NoCommonParameters,
    /// A record does not decrypt.
    BadRecord,
    /// The client's Finished does not match.
    BadFinished,
    /// The client sent an alert (close_notify included).
    Alert(u8),
}

enum Aead {
    Aes(Aes128Gcm),
    ChaCha(ChaCha20Poly1305),
}

struct RecordKeys {
    aead: Aead,
    iv: [u8; 12],
    seq: u64,
}

impl RecordKeys {
    fn new(suite: u16, secret: &[u8; HASH_LEN]) -> Self {
        let mut iv = [0u8; 12];
        expand_label(secret, "iv", &[], &mut iv);
        let aead = if suite == AES_128_GCM {
            let mut key = [0u8; 16];
            expand_label(secret, "key", &[], &mut key);
            Aead::Aes(Aes128Gcm::new((&key).into()))
        } else {
            let mut key = [0u8; 32];
            expand_label(secret, "key", &[], &mut key);
            Aead::ChaCha(ChaCha20Poly1305::new((&key).into()))
        };
        Self { aead, iv, seq: 0 }
    }

    fn nonce(&mut self) -> [u8; 12] {
        let mut nonce = self.iv;
        for (i, b) in self.seq.to_be_bytes().iter().enumerate() {
            nonce[4 + i] ^= b;
        }
        self.seq += 1;
        nonce
    }

    fn seal(&mut self, kind: u8, data: &[u8], out: &mut Vec<u8>) {
        let mut body = Vec::with_capacity(data.len() + 17);
        body.extend_from_slice(data);
        body.push(kind);
        let len = body.len() + 16;
        let header = [23, 3, 3, (len >> 8) as u8, len as u8];
        let nonce = self.nonce();
        let tag = match &self.aead {
            Aead::Aes(c) => c.encrypt_in_place_detached((&nonce).into(), &header, &mut body),
            Aead::ChaCha(c) => c.encrypt_in_place_detached((&nonce).into(), &header, &mut body),
        };
        let Ok(tag) = tag else { return };
        out.extend_from_slice(&header);
        out.extend_from_slice(&body);
        out.extend_from_slice(&tag);
    }

    /// Decrypt a record body in place; `(content type, length)`.
    fn open(&mut self, header: &[u8], body: &mut [u8]) -> Option<(u8, usize)> {
        if body.len() < 17 {
            return None;
        }
        let (data, tag) = body.split_at_mut(body.len() - 16);
        let nonce = self.nonce();
        let ok = match &self.aead {
            Aead::Aes(c) => c.decrypt_in_place_detached((&nonce).into(), header, data, (&*tag).into()),
            Aead::ChaCha(c) => c.decrypt_in_place_detached((&nonce).into(), header, data, (&*tag).into()),
        };
        ok.ok()?;
        let end = data.iter().rposition(|&b| b != 0)?;
        Some((data[end], end))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    ClientHello,
    /// After a HelloRetryRequest: the second ClientHello.
    ClientHelloAgain,
    ClientFinished,
    Ready,
    Closed,
}

pub struct TlsServer {
    host: HostKey,
    entropy: [u8; 64],
    state: State,
    transcript: Sha256,
    inbox: Vec<u8>,
    handshake: Vec<u8>,
    outbox: Vec<u8>,
    plain: Vec<u8>,
    suite: u16,
    read: Option<RecordKeys>,
    write: Option<RecordKeys>,
    client_hs: [u8; HASH_LEN],
    client_ap: [u8; HASH_LEN],
    server_ap: [u8; HASH_LEN],
    /// The group asked for in a HelloRetryRequest.
    retry_group: u16,
}

struct Hello<'a> {
    session_id: &'a [u8],
    suites: Vec<u16>,
    tls13: bool,
    shares: Vec<(u16, &'a [u8])>,
    groups: Vec<u16>,
    schemes: Vec<u16>,
}

fn u16_list(data: &[u8]) -> Vec<u16> {
    data.chunks_exact(2).map(|p| u16::from_be_bytes([p[0], p[1]])).collect()
}

struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Some(head)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u16(&mut self) -> Option<u16> {
        let b = self.take(2)?;
        Some(u16::from_be_bytes([b[0], b[1]]))
    }
    fn vec8(&mut self) -> Option<&'a [u8]> {
        let n = usize::from(self.u8()?);
        self.take(n)
    }
    fn vec16(&mut self) -> Option<&'a [u8]> {
        let n = usize::from(self.u16()?);
        self.take(n)
    }
}

fn parse_hello(body: &[u8]) -> Option<Hello<'_>> {
    let mut c = Cursor(body);
    c.take(2 + 32)?;
    let session_id = c.vec8()?;
    let suites = u16_list(c.vec16()?);
    c.vec8()?;
    let mut hello = Hello { session_id, suites, tls13: false, shares: Vec::new(), groups: Vec::new(), schemes: Vec::new() };
    if c.0.is_empty() {
        return Some(hello);
    }
    let mut ext = Cursor(c.vec16()?);
    while !ext.0.is_empty() {
        let kind = ext.u16()?;
        let data = ext.vec16()?;
        let mut d = Cursor(data);
        match kind {
            43 => hello.tls13 = u16_list(d.vec8()?).contains(&0x0304),
            51 => {
                let mut list = Cursor(d.vec16()?);
                while !list.0.is_empty() {
                    let group = list.u16()?;
                    let key = list.vec16()?;
                    hello.shares.push((group, key));
                }
            }
            10 => hello.groups = u16_list(d.vec16()?),
            13 => hello.schemes = u16_list(d.vec16()?),
            _ => {}
        }
    }
    Some(hello)
}

fn handshake_message(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 4);
    out.push(kind);
    out.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
    out.extend_from_slice(body);
    out
}

fn put_vec16(out: &mut Vec<u8>, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u16).to_be_bytes());
    out.extend_from_slice(data);
}

fn plain_record(kind: u8, data: &[u8], out: &mut Vec<u8>) {
    for chunk in data.chunks(MAX_RECORD) {
        out.extend_from_slice(&[kind, 3, 3]);
        out.extend_from_slice(&(chunk.len() as u16).to_be_bytes());
        out.extend_from_slice(chunk);
    }
}

impl TlsServer {
    /// `entropy` — 64 fresh random bytes: server random and the key share.
    #[must_use]
    pub fn new(host: HostKey, entropy: [u8; 64]) -> Self {
        Self {
            host,
            entropy,
            state: State::ClientHello,
            transcript: Sha256::new(),
            inbox: Vec::new(),
            handshake: Vec::new(),
            outbox: Vec::new(),
            plain: Vec::new(),
            suite: 0,
            read: None,
            write: None,
            client_hs: [0; HASH_LEN],
            client_ap: [0; HASH_LEN],
            server_ap: [0; HASH_LEN],
            retry_group: 0,
        }
    }

    /// Handshake done, application data flows.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.state == State::Ready
    }

    /// The negotiated suite (for the log).
    #[must_use]
    pub fn suite_name(&self) -> &'static str {
        match self.suite {
            AES_128_GCM => "TLS_AES_128_GCM_SHA256",
            CHACHA20 => "TLS_CHACHA20_POLY1305_SHA256",
            _ => "-",
        }
    }

    pub fn take_outgoing(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.outbox)
    }

    #[must_use]
    pub fn has_outgoing(&self) -> bool {
        !self.outbox.is_empty()
    }

    pub fn take_plaintext(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.plain)
    }

    /// Encrypt application data (any length).
    pub fn send(&mut self, data: &[u8]) {
        if let Some(keys) = self.write.as_mut().filter(|_| self.state == State::Ready) {
            for chunk in data.chunks(MAX_RECORD) {
                keys.seal(23, chunk, &mut self.outbox);
            }
        }
    }

    /// Send close_notify.
    pub fn close(&mut self) {
        if let Some(keys) = self.write.as_mut() {
            keys.seal(21, &[1, 0], &mut self.outbox);
        }
        self.state = State::Closed;
    }

    /// Bytes from the socket.
    pub fn feed(&mut self, data: &[u8]) -> Result<(), TlsError> {
        self.inbox.extend_from_slice(data);
        loop {
            if self.inbox.len() < 5 {
                return Ok(());
            }
            let kind = self.inbox[0];
            let len = usize::from(u16::from_be_bytes([self.inbox[3], self.inbox[4]]));
            if !(20..=23).contains(&kind) || self.inbox[1] != 3 || len > MAX_RECORD + 256 {
                return Err(TlsError::Garbage);
            }
            if self.inbox.len() < 5 + len {
                return Ok(());
            }
            let mut record: Vec<u8> = self.inbox.drain(..5 + len).collect();
            let (header, body) = record.split_at_mut(5);
            match kind {
                20 => {} // ChangeCipherSpec of middlebox compatibility.
                21 if self.read.is_none() => return Err(TlsError::Alert(body.get(1).copied().unwrap_or(0))),
                22 if self.read.is_none() => {
                    self.handshake.extend_from_slice(body);
                    self.handshakes()?;
                }
                23 => {
                    let keys = self.read.as_mut().ok_or(TlsError::Garbage)?;
                    let (inner, n) = keys.open(header, body).ok_or(TlsError::BadRecord)?;
                    match inner {
                        23 if self.state == State::Ready => self.plain.extend_from_slice(&body[..n]),
                        22 => {
                            self.handshake.extend_from_slice(&body[..n]);
                            self.handshakes()?;
                        }
                        21 => {
                            self.state = State::Closed;
                            return Err(TlsError::Alert(body.get(1).copied().unwrap_or(0)));
                        }
                        _ => return Err(TlsError::Garbage),
                    }
                }
                _ => return Err(TlsError::Garbage),
            }
        }
    }

    /// Take whole handshake messages from the buffer.
    fn handshakes(&mut self) -> Result<(), TlsError> {
        while self.handshake.len() >= 4 {
            let len = (usize::from(self.handshake[1]) << 16) | (usize::from(self.handshake[2]) << 8) | usize::from(self.handshake[3]);
            if self.handshake.len() < 4 + len {
                return Ok(());
            }
            let message: Vec<u8> = self.handshake.drain(..4 + len).collect();
            self.handshake_message(&message)?;
        }
        Ok(())
    }

    fn handshake_message(&mut self, message: &[u8]) -> Result<(), TlsError> {
        let kind = message[0];
        let body = &message[4..];
        match (self.state, kind) {
            (State::ClientHello | State::ClientHelloAgain, 1) => self.client_hello(message, body),
            (State::ClientFinished, 20) => {
                let finished_key = finished_key(&self.client_hs);
                let expected = hmac(&finished_key, &[&self.transcript.clone().finalize()]);
                if body != expected {
                    return Err(TlsError::BadFinished);
                }
                self.transcript.update(message);
                self.read = Some(RecordKeys::new(self.suite, &self.client_ap));
                self.write = Some(RecordKeys::new(self.suite, &self.server_ap));
                self.state = State::Ready;
                Ok(())
            }
            (State::Ready, 24) => {
                // KeyUpdate: new read key; answer with ours when asked.
                let mut next = [0u8; HASH_LEN];
                expand_label(&self.client_ap, "traffic upd", &[], &mut next);
                self.client_ap = next;
                self.read = Some(RecordKeys::new(self.suite, &self.client_ap));
                if body.first() == Some(&1) {
                    if let Some(keys) = self.write.as_mut() {
                        keys.seal(22, &handshake_message(24, &[0]), &mut self.outbox);
                    }
                    let mut next = [0u8; HASH_LEN];
                    expand_label(&self.server_ap, "traffic upd", &[], &mut next);
                    self.server_ap = next;
                    self.write = Some(RecordKeys::new(self.suite, &self.server_ap));
                }
                Ok(())
            }
            (State::Ready, 4) => Ok(()), // NewSessionTicket from a client? ignore
            _ => Err(TlsError::Garbage),
        }
    }

    fn client_hello(&mut self, message: &[u8], body: &[u8]) -> Result<(), TlsError> {
        let hello = parse_hello(body).ok_or(TlsError::Garbage)?;
        if !hello.tls13 {
            return Err(TlsError::NoTls13);
        }
        let suite = [AES_128_GCM, CHACHA20].into_iter().find(|s| hello.suites.contains(s)).ok_or(TlsError::NoCommonParameters)?;
        if !hello.schemes.contains(&ECDSA_P256_SHA256) {
            return Err(TlsError::NoCommonParameters);
        }
        let share = [X25519, SECP256R1].into_iter().find_map(|g| hello.shares.iter().find(|(group, _)| *group == g).copied());
        let Some((group, client_key)) = share else {
            // HelloRetryRequest for a group the client supports.
            if self.state == State::ClientHelloAgain {
                return Err(TlsError::NoCommonParameters);
            }
            let group = [X25519, SECP256R1].into_iter().find(|g| hello.groups.contains(g)).ok_or(TlsError::NoCommonParameters)?;
            let first = Sha256::digest(message);
            self.transcript = Sha256::new();
            self.transcript.update([0xFE, 0, 0, 32]);
            self.transcript.update(first);
            let mut ext = Vec::new();
            ext.extend_from_slice(&[0, 43, 0, 2, 3, 4]);
            ext.extend_from_slice(&[0, 51, 0, 2]);
            ext.extend_from_slice(&group.to_be_bytes());
            let retry = server_hello(&HELLO_RETRY_RANDOM, hello.session_id, suite, &ext);
            self.transcript.update(&retry);
            plain_record(22, &retry, &mut self.outbox);
            if !hello.session_id.is_empty() {
                plain_record(20, &[1], &mut self.outbox);
            }
            self.retry_group = group;
            self.state = State::ClientHelloAgain;
            return Ok(());
        };
        self.suite = suite;
        self.transcript.update(message);

        let mut secret = [0u8; 32];
        secret.copy_from_slice(&self.entropy[32..]);
        let (our_key, shared) = if group == X25519 {
            let key: [u8; 32] = client_key.try_into().map_err(|_| TlsError::Garbage)?;
            let ours = x25519_dalek::StaticSecret::from(secret);
            let public = x25519_dalek::PublicKey::from(&ours);
            let shared = ours.diffie_hellman(&x25519_dalek::PublicKey::from(key));
            (public.as_bytes().to_vec(), *shared.as_bytes())
        } else {
            let theirs = p256::PublicKey::from_sec1_bytes(client_key).map_err(|_| TlsError::Garbage)?;
            let ours = p256::SecretKey::from_bytes((&secret).into()).map_err(|_| TlsError::Garbage)?;
            let shared = p256::ecdh::diffie_hellman(ours.to_nonzero_scalar(), theirs.as_affine());
            let mut bytes = [0u8; 32];
            bytes.copy_from_slice(shared.raw_secret_bytes());
            (ours.public_key().to_encoded_point(false).as_bytes().to_vec(), bytes)
        };

        let mut ext = Vec::new();
        ext.extend_from_slice(&[0, 43, 0, 2, 3, 4]);
        ext.extend_from_slice(&[0, 51]);
        ext.extend_from_slice(&((our_key.len() + 4) as u16).to_be_bytes());
        ext.extend_from_slice(&group.to_be_bytes());
        put_vec16(&mut ext, &our_key);
        let mut random = [0u8; 32];
        random.copy_from_slice(&self.entropy[..32]);
        let hello_msg = server_hello(&random, hello.session_id, suite, &ext);
        self.transcript.update(&hello_msg);
        plain_record(22, &hello_msg, &mut self.outbox);
        if !hello.session_id.is_empty() && self.state == State::ClientHello {
            plain_record(20, &[1], &mut self.outbox);
        }

        // Key schedule.
        let early = extract(&[0; HASH_LEN], &[0; HASH_LEN]);
        let derived = derive_empty(&early, "derived");
        let handshake_secret = extract(&derived, &shared);
        let hello_hash: [u8; 32] = self.transcript.clone().finalize().into();
        self.client_hs = derive_secret(&handshake_secret, "c hs traffic", &hello_hash);
        let server_hs = derive_secret(&handshake_secret, "s hs traffic", &hello_hash);
        let mut write = RecordKeys::new(suite, &server_hs);
        self.read = Some(RecordKeys::new(suite, &self.client_hs));

        let mut flight = Vec::new();
        let ee = handshake_message(8, &[0, 0]);
        self.transcript.update(&ee);
        flight.extend_from_slice(&ee);

        let mut cert_body = alloc::vec![0u8];
        let entry_len = 3 + self.host.cert.len() + 2;
        cert_body.extend_from_slice(&(entry_len as u32).to_be_bytes()[1..]);
        cert_body.extend_from_slice(&(self.host.cert.len() as u32).to_be_bytes()[1..]);
        cert_body.extend_from_slice(&self.host.cert);
        cert_body.extend_from_slice(&[0, 0]);
        let cert = handshake_message(11, &cert_body);
        self.transcript.update(&cert);
        flight.extend_from_slice(&cert);

        let mut content = alloc::vec![0x20u8; 64];
        content.extend_from_slice(b"TLS 1.3, server CertificateVerify\0");
        content.extend_from_slice(&self.transcript.clone().finalize());
        let signature = self.host.sign(&content);
        let mut verify_body = ECDSA_P256_SHA256.to_be_bytes().to_vec();
        put_vec16(&mut verify_body, &signature);
        let verify = handshake_message(15, &verify_body);
        self.transcript.update(&verify);
        flight.extend_from_slice(&verify);

        let verify_data = hmac(&finished_key(&server_hs), &[&self.transcript.clone().finalize()]);
        let finished = handshake_message(20, &verify_data);
        self.transcript.update(&finished);
        flight.extend_from_slice(&finished);
        for chunk in flight.chunks(MAX_RECORD) {
            write.seal(22, chunk, &mut self.outbox);
        }

        let derived = derive_empty(&handshake_secret, "derived");
        let master = extract(&derived, &[0; HASH_LEN]);
        let finished_hash: [u8; 32] = self.transcript.clone().finalize().into();
        self.client_ap = derive_secret(&master, "c ap traffic", &finished_hash);
        self.server_ap = derive_secret(&master, "s ap traffic", &finished_hash);
        self.state = State::ClientFinished;
        Ok(())
    }
}

fn finished_key(secret: &[u8; HASH_LEN]) -> [u8; HASH_LEN] {
    let mut key = [0u8; HASH_LEN];
    expand_label(secret, "finished", &[], &mut key);
    key
}

fn server_hello(random: &[u8; 32], session_id: &[u8], suite: u16, ext: &[u8]) -> Vec<u8> {
    let mut body = alloc::vec![3u8, 3];
    body.extend_from_slice(random);
    body.push(session_id.len() as u8);
    body.extend_from_slice(session_id);
    body.extend_from_slice(&suite.to_be_bytes());
    body.push(0);
    put_vec16(&mut body, ext);
    handshake_message(2, &body)
}
