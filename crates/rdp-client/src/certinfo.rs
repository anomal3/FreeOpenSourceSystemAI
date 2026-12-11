//! What the client needs of the server's certificate: its public key (the
//! handshake signature, CredSSP's `pubKeyAuth`) and what the person is shown
//! in «Не удаётся проверить подлинность удалённого компьютера».
//!
//! A walk over the DER of our own, not `x509::Certificate::parse`: that one
//! is strict for the web PKI, and a self-signed certificate Windows made in
//! 2012 must not fail a remote desktop on a field nobody checks here.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use rdp::der;
use x509::ecdsa::Curve;

const RSA: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x01];
const EC: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01];
const P256: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07];
const P384: &[u8] = &[0x2B, 0x81, 0x04, 0x00, 0x22];
const CN: &[u8] = &[0x55, 0x04, 0x03];

/// The public key of a certificate, slices over its DER.
#[derive(Clone, Copy, Debug)]
pub enum Key<'a> {
    Rsa { modulus: &'a [u8], exponent: &'a [u8] },
    Ec { curve: Curve, point: &'a [u8] },
}

struct Parts<'a> {
    issuer: &'a [u8],
    not_before: der::Element<'a>,
    not_after: der::Element<'a>,
    subject: &'a [u8],
    spki: &'a [u8],
}

fn parts(cert: &[u8]) -> Option<Parts<'_>> {
    let (outer, _) = der::read(cert)?;
    let (tbs, _) = der::read(outer.content)?;
    let mut items = der::items(tbs.content).peekable();
    if items.peek()?.tag == 0xA0 {
        items.next();
    }
    let _serial = items.next()?;
    let _algorithm = items.next()?;
    let issuer = items.next()?;
    let validity = items.next()?;
    let subject = items.next()?;
    let spki = items.next()?;
    let mut times = der::items(validity.content);
    let not_before = times.next()?;
    let not_after = times.next()?;
    Some(Parts { issuer: issuer.content, not_before, not_after, subject: subject.content, spki: spki.content })
}

/// `subjectPublicKey` — the bits of the BIT STRING without the unused-bits
/// byte: what CredSSP binds the logon to.
#[must_use]
pub fn subject_public_key(cert: &[u8]) -> Option<&[u8]> {
    let parts = parts(cert)?;
    let mut items = der::items(parts.spki);
    let _algorithm = items.next()?;
    let bits = items.next()?;
    if bits.tag != 0x03 || bits.content.is_empty() {
        return None;
    }
    Some(&bits.content[1..])
}

/// The key, for checking the handshake signature.
#[must_use]
pub fn public_key(cert: &[u8]) -> Option<Key<'_>> {
    let parts = parts(cert)?;
    let mut items = der::items(parts.spki);
    let algorithm = items.next()?;
    let mut alg = der::items(algorithm.content);
    let oid = alg.next()?;
    let params = alg.next();
    let bits = subject_public_key(cert)?;
    if oid.content == RSA {
        let (sequence, _) = der::read(bits)?;
        let mut numbers = der::items(sequence.content);
        let mut modulus = numbers.next()?.content;
        let exponent = numbers.next()?.content;
        while modulus.first() == Some(&0) {
            modulus = &modulus[1..];
        }
        return Some(Key::Rsa { modulus, exponent });
    }
    if oid.content == EC {
        let curve = match params?.content {
            P256 => Curve::P256,
            P384 => Curve::P384,
            _ => return None,
        };
        return Some(Key::Ec { curve, point: bits });
    }
    None
}

/// The common name of a Name (`SEQUENCE OF SET OF AttributeTypeAndValue`).
fn common_name(name: &[u8]) -> Option<String> {
    for set in der::items(name) {
        for attribute in der::items(set.content) {
            let mut fields = der::items(attribute.content);
            let oid = fields.next()?;
            let value = fields.next()?;
            if oid.content != CN {
                continue;
            }
            return Some(match value.tag {
                // BMPString: UTF-16 big-endian.
                0x1E => {
                    let units: Vec<u16> = value.content.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
                    char::decode_utf16(units).map(|c| c.unwrap_or('?')).collect()
                }
                _ => String::from_utf8_lossy(value.content).into_owned(),
            });
        }
    }
    None
}

/// `UTCTime`/`GeneralizedTime` as `ДД.ММ.ГГГГ`.
fn date(time: der::Element<'_>) -> String {
    let text = core::str::from_utf8(time.content).unwrap_or("");
    let (year, rest) = match time.tag {
        0x17 if text.len() >= 6 => {
            let yy: u32 = text[..2].parse().unwrap_or(0);
            (if yy >= 50 { 1900 + yy } else { 2000 + yy }, &text[2..])
        }
        0x18 if text.len() >= 8 => (text[..4].parse().unwrap_or(0), &text[4..]),
        _ => return String::from("?"),
    };
    if rest.len() < 4 {
        return String::from("?");
    }
    format!("{}.{}.{year}", &rest[2..4], &rest[..2])
}

/// Hex of bytes, upper case, without separators.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02X}"));
    }
    out
}

/// What the certificate dialog shows.
#[derive(Clone, Debug, Default)]
pub struct CertInfo {
    pub subject: String,
    pub issuer: String,
    pub valid_from: String,
    pub valid_to: String,
    pub self_signed: bool,
    /// SHA-1 of the DER, as the Windows certificate dialog shows it.
    pub sha1: String,
    /// SHA-256 of the DER: what the client remembers.
    pub sha256: String,
}

/// Read the certificate for the dialog. `None` — not a certificate at all.
#[must_use]
pub fn info(cert: &[u8]) -> Option<CertInfo> {
    use sha1::Digest as _;
    let parts = parts(cert)?;
    let sha1: [u8; 20] = sha1::Sha1::digest(cert).into();
    let sha256: [u8; 32] = sha2::Sha256::digest(cert).into();
    Some(CertInfo {
        subject: common_name(parts.subject).unwrap_or_default(),
        issuer: common_name(parts.issuer).unwrap_or_default(),
        valid_from: date(parts.not_before),
        valid_to: date(parts.not_after),
        self_signed: parts.subject == parts.issuer,
        sha1: hex(&sha1),
        sha256: hex(&sha256),
    })
}
