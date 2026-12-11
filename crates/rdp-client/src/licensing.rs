//! Licensing (MS-RDPELE) for servers that ask for a license: Windows Server
//! with the Remote Desktop Session Host role and xrdp send a License Request
//! instead of «valid client». The client answers with a New License Request
//! (a premaster secret under the server's RSA key), proves the keys on the
//! Platform Challenge, and the server issues a license (temporary in the
//! grace period) or says «valid client». The license itself is not kept: the
//! next connection asks again, as a client without a license store does.

use alloc::vec::Vec;

use rdp::crypto::{Rc4, md5};
use sha1::{Digest, Sha1};

use crate::certinfo::{self, Key};
use crate::pdu::{Rd, Wr};

pub const LICENSE_REQUEST: u8 = 0x01;
pub const PLATFORM_CHALLENGE: u8 = 0x02;
pub const NEW_LICENSE: u8 = 0x03;
pub const UPGRADE_LICENSE: u8 = 0x04;
pub const NEW_LICENSE_REQUEST: u8 = 0x13;
pub const PLATFORM_CHALLENGE_RESPONSE: u8 = 0x15;
pub const ERROR_ALERT: u8 = 0xFF;

/// PREAMBLE_VERSION_3_0 | EXTENDED_ERROR_MSG_SUPPORTED.
const PREAMBLE_FLAGS: u8 = 0x83;
const KEY_EXCHANGE_RSA: u32 = 1;
/// CLIENT_OS_ID_WINNT_POST_52 | CLIENT_IMAGE_ID_MICROSOFT, as mstsc.
const PLATFORM_ID: u32 = 0x0401_0000;
const BB_RANDOM_BLOB: u16 = 0x0002;
const BB_ENCRYPTED_DATA_BLOB: u16 = 0x0009;
const BB_CLIENT_USER_NAME_BLOB: u16 = 0x000F;
const BB_CLIENT_MACHINE_NAME_BLOB: u16 = 0x0010;

/// The keys of one licensing exchange.
#[derive(Clone, Debug)]
pub struct Keys {
    pub mac_salt: [u8; 16],
    pub encryption: [u8; 16],
}

/// What [`new_license_request`] read and made.
#[derive(Debug)]
pub struct Answer {
    pub message: Vec<u8>,
    pub keys: Keys,
    /// The premaster secret went out in the clear: the server gave no key.
    pub without_key: bool,
}

fn salted_hash(secret: &[u8], salt: &[u8], first: &[u8], second: &[u8]) -> [u8; 16] {
    let mut sha = Sha1::new();
    sha.update(salt);
    sha.update(secret);
    sha.update(first);
    sha.update(second);
    let inner = sha.finalize();
    md5(&[secret, &inner])
}

/// MS-RDPELE 5.1.3: master secret, session key blob, MAC salt and the
/// licensing encryption key.
#[must_use]
pub fn derive(premaster: &[u8; 48], client_random: &[u8; 32], server_random: &[u8; 32]) -> Keys {
    let mut master = [0u8; 48];
    for (i, salt) in [&b"A"[..], b"BB", b"CCC"].iter().enumerate() {
        master[i * 16..i * 16 + 16].copy_from_slice(&salted_hash(premaster, salt, client_random, server_random));
    }
    let mut blob = [0u8; 48];
    for (i, salt) in [&b"A"[..], b"BB", b"CCC"].iter().enumerate() {
        blob[i * 16..i * 16 + 16].copy_from_slice(&salted_hash(&master, salt, server_random, client_random));
    }
    let mut mac_salt = [0u8; 16];
    mac_salt.copy_from_slice(&blob[..16]);
    let encryption = md5(&[&blob[16..32], client_random, server_random]);
    Keys { mac_salt, encryption }
}

/// MAC of MS-RDPBCGR 5.3.6.1 with the MAC salt key.
#[must_use]
pub fn mac(key: &[u8; 16], data: &[u8]) -> [u8; 16] {
    let mut sha = Sha1::new();
    sha.update(key);
    sha.update([0x36u8; 40]);
    sha.update((data.len() as u32).to_le_bytes());
    sha.update(data);
    let inner = sha.finalize();
    md5(&[key, &[0x5Cu8; 48], &inner])
}

fn rc4(key: &[u8; 16], data: &[u8]) -> Vec<u8> {
    let mut out = data.to_vec();
    Rc4::new(key).apply(&mut out);
    out
}

fn blob<'a>(r: &mut Rd<'a>) -> Option<(u16, &'a [u8])> {
    let kind = r.u16()?;
    let len = usize::from(r.u16()?);
    Some((kind, r.take(len)?))
}

fn put_blob(w: &mut Wr, kind: u16, data: &[u8]) {
    w.u16(kind).u16(data.len() as u16).bytes(data);
}

fn message(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut w = Wr::default();
    w.u8(kind).u8(PREAMBLE_FLAGS).u16((body.len() + 4) as u16).bytes(body);
    w.0
}

/// The RSA public key in a server certificate (MS-RDPBCGR 2.2.1.4.3.1):
/// proprietary (`RSA1` blob, little-endian) or an X.509 chain (the last one
/// is the server's). Returns the modulus and exponent big-endian.
#[must_use]
pub fn server_key(cert: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut r = Rd::new(cert);
    let version = r.u32()? & 0x7FFF_FFFF;
    match version {
        1 => {
            let _sig_alg = r.u32()?;
            let _key_alg = r.u32()?;
            let (_, key) = blob(&mut r)?;
            let mut k = Rd::new(key);
            if k.u32()? != 0x3141_5352 {
                return None;
            }
            let keylen = k.u32()? as usize;
            let bitlen = k.u32()? as usize;
            let _datalen = k.u32()?;
            let exponent = k.u32()?;
            let modulus = k.take(keylen)?;
            let mut modulus: Vec<u8> = modulus[..(bitlen / 8).min(keylen)].iter().rev().copied().collect();
            while modulus.first() == Some(&0) {
                modulus.remove(0);
            }
            let mut exponent = exponent.to_be_bytes().to_vec();
            while exponent.first() == Some(&0) {
                exponent.remove(0);
            }
            Some((modulus, exponent))
        }
        2 => {
            let count = r.u32()?;
            let mut last = None;
            for _ in 0..count.min(16) {
                let len = r.u32()? as usize;
                last = Some(r.take(len)?);
            }
            match certinfo::public_key(last?)? {
                Key::Rsa { modulus, exponent } => Some((modulus.to_vec(), exponent.to_vec())),
                Key::Ec { .. } => None,
            }
        }
        _ => None,
    }
}

/// Raw RSA as Standard RDP Security does it: the number little-endian, the
/// result little-endian and as long as the modulus.
#[must_use]
pub fn rsa_encrypt_le(modulus_be: &[u8], exponent_be: &[u8], data_le: &[u8]) -> Option<Vec<u8>> {
    let modulus = x509::bigint::Modulus::new(modulus_be)?;
    let size = modulus_be.len();
    if data_le.len() > size {
        return None;
    }
    let mut base = alloc::vec![0u8; size];
    for (i, b) in data_le.iter().enumerate() {
        base[size - 1 - i] = *b;
    }
    let mut out = alloc::vec![0u8; size];
    if !modulus.modexp(&base, exponent_be, &mut out) {
        return None;
    }
    out.reverse();
    Some(out)
}

fn ansi(text: &str) -> Vec<u8> {
    let mut out: Vec<u8> = text.chars().map(|c| if c.is_ascii() && c != '\0' { c as u8 } else { b'?' }).collect();
    out.push(0);
    out
}

/// Answer a License Request (`body` — after the preamble) with a New License
/// Request. `random` — 80 fresh bytes (client random and premaster secret).
#[must_use]
pub fn new_license_request(body: &[u8], random: &[u8; 80], user: &str, machine: &str) -> Option<Answer> {
    let mut r = Rd::new(body);
    let mut server_random = [0u8; 32];
    server_random.copy_from_slice(r.take(32)?);
    // ProductInfo: version, company name, product id.
    let _version = r.u32()?;
    let company = r.u32()? as usize;
    r.skip(company)?;
    let product = r.u32()? as usize;
    r.skip(product)?;
    let _key_exchange = blob(&mut r)?;
    let (_, certificate) = blob(&mut r).unwrap_or((0, &[]));
    let mut client_random = [0u8; 32];
    client_random.copy_from_slice(&random[..32]);
    let mut premaster = [0u8; 48];
    premaster.copy_from_slice(&random[32..]);
    let key = if certificate.is_empty() { None } else { server_key(certificate) };
    let (mut secret, without_key) = match key.and_then(|(n, e)| rsa_encrypt_le(&n, &e, &premaster)) {
        Some(encrypted) => (encrypted, false),
        None => (premaster.to_vec(), true),
    };
    secret.extend_from_slice(&[0u8; 8]);
    let mut w = Wr::default();
    w.u32(KEY_EXCHANGE_RSA).u32(PLATFORM_ID).bytes(&client_random);
    put_blob(&mut w, BB_RANDOM_BLOB, &secret);
    put_blob(&mut w, BB_CLIENT_USER_NAME_BLOB, &ansi(user));
    put_blob(&mut w, BB_CLIENT_MACHINE_NAME_BLOB, &ansi(machine));
    Some(Answer {
        message: message(NEW_LICENSE_REQUEST, &w.0),
        keys: derive(&premaster, &client_random, &server_random),
        without_key,
    })
}

/// Answer a Platform Challenge (`body` — after the preamble). `hardware` —
/// 16 bytes that identify this computer. The flag tells whether the
/// server's MAC matched our keys (an answer goes out either way: the server
/// decides).
#[must_use]
pub fn challenge_response(body: &[u8], keys: &Keys, hardware: &[u8; 16]) -> Option<(Vec<u8>, bool)> {
    let mut r = Rd::new(body);
    let _connect_flags = r.u32()?;
    let (_, encrypted) = blob(&mut r)?;
    let mac_in = r.take(16)?;
    let challenge = rc4(&keys.encryption, encrypted);
    let mac_ok = mac(&keys.mac_salt, &challenge)[..] == mac_in[..];
    let mut data = Wr::default();
    data.u16(0x0100).u16(0x0100).u16(0x0003).u16(challenge.len() as u16).bytes(&challenge);
    let data = data.0;
    let mut hwid = Wr::default();
    hwid.u32(PLATFORM_ID).bytes(hardware);
    let hwid = hwid.0;
    let mut both = data.clone();
    both.extend_from_slice(&hwid);
    let mut w = Wr::default();
    put_blob(&mut w, BB_ENCRYPTED_DATA_BLOB, &rc4(&keys.encryption, &data));
    put_blob(&mut w, BB_ENCRYPTED_DATA_BLOB, &rc4(&keys.encryption, &hwid));
    w.bytes(&mac(&keys.mac_salt, &both));
    Some((message(PLATFORM_CHALLENGE_RESPONSE, &w.0), mac_ok))
}
