//! The host key of the RDP service and its self-signed certificate.
//!
//! Same idea as the SSH host key: 32 random bytes kept on the state partition
//! (`/etc/rdp_host_key`, 0600), the certificate is made from them at every
//! start, byte for byte the same, so the thumbprint mstsc remembers does not
//! change between boots or updates. ECDSA P-256 with SHA-256: Schannel does
//! not take Ed25519 certificates.

use alloc::vec::Vec;

use p256::ecdsa::SigningKey;
use p256::ecdsa::signature::Signer;
use sha2::{Digest, Sha256};

use crate::der;

const ECDSA_SHA256: &[u8] = &[0x06, 0x08, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x02];
const EC_PUBLIC_KEY: &[u8] = &[0x06, 0x07, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01];
const PRIME256V1: &[u8] = &[0x06, 0x08, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07];
const COMMON_NAME: &[u8] = &[0x06, 0x03, 0x55, 0x04, 0x03];
const KEY_USAGE: &[u8] = &[0x06, 0x03, 0x55, 0x1D, 0x0F];
const EXT_KEY_USAGE: &[u8] = &[0x06, 0x03, 0x55, 0x1D, 0x25];
const SERVER_AUTH: &[u8] = &[0x06, 0x08, 0x2B, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x01];

#[derive(Clone)]
pub struct HostKey {
    signing: SigningKey,
    /// The certificate, DER.
    pub cert: Vec<u8>,
    /// subjectPublicKey: the uncompressed point, 65 bytes (CredSSP binds to it).
    pub public_key: Vec<u8>,
}

impl HostKey {
    /// `None` — the 32 bytes are not a valid P-256 scalar (zero or above the
    /// group order; a fresh random key practically never is).
    #[must_use]
    pub fn from_secret(secret: &[u8; 32], name: &str) -> Option<Self> {
        let signing = SigningKey::from_bytes(secret.into()).ok()?;
        let point = signing.verifying_key().to_encoded_point(false);
        let public_key = point.as_bytes().to_vec();

        let mut serial = Sha256::digest(&public_key)[..16].to_vec();
        serial[0] &= 0x7F;
        serial[0] |= 0x40;
        let name_der = der::seq(&[&der::tlv(&[0x31], &der::seq(&[COMMON_NAME, &der::tlv(&[0x0C], name.as_bytes())]))]);
        let validity = der::seq(&[&der::tlv(&[0x17], b"260101000000Z"), &der::tlv(&[0x17], b"491231235959Z")]);
        let mut bits = alloc::vec![0u8];
        bits.extend_from_slice(&public_key);
        let spki = der::seq(&[&der::seq(&[EC_PUBLIC_KEY, PRIME256V1]), &der::tlv(&[0x03], &bits)]);
        let key_usage = der::seq(&[KEY_USAGE, &[0x01, 0x01, 0xFF], &der::octets(&[0x03, 0x02, 0x07, 0x80])]);
        let eku = der::seq(&[EXT_KEY_USAGE, &der::octets(&der::seq(&[SERVER_AUTH]))]);
        let extensions = der::tlv(&[0xA3], &der::seq(&[&key_usage, &eku]));
        let algorithm = der::seq(&[ECDSA_SHA256]);
        let tbs = der::seq(&[
            &der::ctx(0, &der::int(2)),
            &der::int_bytes(&serial),
            &algorithm,
            &name_der,
            &validity,
            &name_der,
            &spki,
            &extensions,
        ]);
        let mut host = Self { signing, cert: Vec::new(), public_key };
        let signature = host.sign(&tbs);
        let mut sig_bits = alloc::vec![0u8];
        sig_bits.extend_from_slice(&signature);
        host.cert = der::seq(&[&tbs, &algorithm, &der::tlv(&[0x03], &sig_bits)]);
        Some(host)
    }

    /// ECDSA-SHA256 signature, DER (`SEQUENCE { r, s }`), deterministic (RFC 6979).
    #[must_use]
    pub fn sign(&self, message: &[u8]) -> Vec<u8> {
        let signature: p256::ecdsa::Signature = self.signing.sign(message);
        let bytes = signature.to_bytes();
        der::seq(&[&der::int_bytes(&bytes[..32]), &der::int_bytes(&bytes[32..])])
    }

    /// SHA-1 thumbprint of the certificate, as the certificate dialog of
    /// mstsc shows it («Отпечаток»): the log prints it, to compare.
    #[must_use]
    pub fn thumbprint(&self) -> alloc::string::String {
        use core::fmt::Write;
        let digest = <sha1::Sha1 as sha1::Digest>::digest(&self.cert);
        let mut out = alloc::string::String::new();
        for byte in digest {
            let _ = write!(out, "{byte:02x}");
        }
        out
    }
}
