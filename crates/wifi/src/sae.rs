//! SAE (WPA3-Personal, IEEE 802.11 12.4): group 19 (NIST P-256), password
//! element by hunting and pecking.
//!
//! What is not here: hash-to-element (H2E; an access point that insists on
//! it answers status 126 and we say so), other groups, password
//! identifiers, SAE-PK. The loop is not constant-time: the station runs it
//! once per connection on its own password.
//!
//! Checked by the vector of IEEE 802.11-2020 J.10 (hostapd `sae_tests`):
//! the commit with the given rand and mask, then KCK, PMK and PMKID after the
//! peer's commit.

use alloc::vec::Vec;
use p256::elliptic_curve::group::Group;
use p256::elliptic_curve::ops::Reduce;
use p256::elliptic_curve::point::DecompressPoint;
use p256::elliptic_curve::sec1::{FromEncodedPoint, ToEncodedPoint};
use p256::elliptic_curve::subtle::Choice;
use p256::elliptic_curve::PrimeField;
use p256::{AffinePoint, EncodedPoint, FieldBytes, ProjectivePoint, Scalar, U256};

use crate::crypto::{hmac_sha256, kdf_sha256};

/// The only group we speak.
pub const GROUP: u16 = 19;

const PRIME: [u8; 32] = [
    0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xff,
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
];

/// Why SAE failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaeError {
    NoPasswordElement,
    BadCommit,
    Reflection,
    BadConfirm,
    Group,
}

/// The password element for two addresses.
#[must_use]
pub fn password_element(password: &[u8], a: &[u8; 6], b: &[u8; 6]) -> Option<ProjectivePoint> {
    let mut key = [0u8; 12];
    let (hi, lo) = if a > b { (a, b) } else { (b, a) };
    key[..6].copy_from_slice(hi);
    key[6..].copy_from_slice(lo);
    for counter in 1..=200u8 {
        let seed = hmac_sha256(&key, &[password, &[counter]]);
        let value = kdf_sha256(&seed, "SAE Hunting and Pecking", &PRIME, 256);
        if value.as_slice() >= &PRIME[..] {
            continue;
        }
        let x = FieldBytes::clone_from_slice(&value);
        let odd = Choice::from(seed[31] & 1);
        let point: Option<AffinePoint> = AffinePoint::decompress(&x, odd).into();
        if let Some(point) = point {
            return Some(ProjectivePoint::from(point));
        }
    }
    None
}

fn element_bytes(point: &ProjectivePoint) -> [u8; 64] {
    let encoded = point.to_affine().to_encoded_point(false);
    let mut out = [0u8; 64];
    out[..32].copy_from_slice(encoded.x().map_or(&[0u8; 32][..], |x| x.as_slice()));
    out[32..].copy_from_slice(encoded.y().map_or(&[0u8; 32][..], |y| y.as_slice()));
    out
}

fn element_from(bytes: &[u8]) -> Option<ProjectivePoint> {
    if bytes.len() != 64 {
        return None;
    }
    let encoded = EncodedPoint::from_affine_coordinates(FieldBytes::from_slice(&bytes[..32]), FieldBytes::from_slice(&bytes[32..]), false);
    let point: Option<AffinePoint> = AffinePoint::from_encoded_point(&encoded).into();
    point.map(ProjectivePoint::from)
}

fn scalar_from(bytes: &[u8]) -> Option<Scalar> {
    if bytes.len() != 32 {
        return None;
    }
    Option::from(Scalar::from_repr(FieldBytes::clone_from_slice(bytes)))
}

/// A random scalar in [2, r − 1].
fn random_scalar(random: &mut dyn FnMut(&mut [u8])) -> Scalar {
    loop {
        let mut bytes = [0u8; 32];
        random(&mut bytes);
        let s = <Scalar as Reduce<U256>>::reduce_bytes(FieldBytes::from_slice(&bytes));
        if s != Scalar::ZERO && s != Scalar::ONE {
            return s;
        }
    }
}

/// One side of an SAE exchange.
pub struct Sae {
    pwe: ProjectivePoint,
    rand: Scalar,
    scalar: Scalar,
    element: ProjectivePoint,
    /// After the peer's commit.
    peer_scalar: Option<Scalar>,
    peer_element: [u8; 64],
    kck: [u8; 32],
    pub pmk: [u8; 32],
    pub pmkid: [u8; 16],
    /// `send-confirm` counter.
    pub send_confirm: u16,
}

impl Sae {
    /// Start: password element for our and the peer's address, commit values.
    pub fn new(password: &[u8], own: &[u8; 6], peer: &[u8; 6], random: &mut dyn FnMut(&mut [u8])) -> Result<Self, SaeError> {
        let rand = random_scalar(random);
        let mask = random_scalar(random);
        Self::with(password, own, peer, rand, mask)
    }

    fn with(password: &[u8], own: &[u8; 6], peer: &[u8; 6], rand: Scalar, mask: Scalar) -> Result<Self, SaeError> {
        let pwe = password_element(password, own, peer).ok_or(SaeError::NoPasswordElement)?;
        let scalar = rand + mask;
        let element = -(pwe * mask);
        Ok(Self { pwe, rand, scalar, element, peer_scalar: None, peer_element: [0; 64], kck: [0; 32], pmk: [0; 32], pmkid: [0; 16], send_confirm: 1 })
    }

    /// Body of our commit (authentication transaction 1): group, optional
    /// anti-clogging token, scalar, element.
    #[must_use]
    pub fn commit(&self, token: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(98 + token.len());
        out.extend_from_slice(&GROUP.to_le_bytes());
        out.extend_from_slice(token);
        out.extend_from_slice(&self.scalar.to_repr());
        out.extend_from_slice(&element_bytes(&self.element));
        out
    }

    /// Take the peer's commit body and derive KCK, PMK and PMKID.
    pub fn process_commit(&mut self, body: &[u8]) -> Result<(), SaeError> {
        if body.len() < 2 + 32 + 64 {
            return Err(SaeError::BadCommit);
        }
        if u16::from_le_bytes([body[0], body[1]]) != GROUP {
            return Err(SaeError::Group);
        }
        // A token would sit between the group and the scalar; the access
        // point does not echo one, so the last 96 bytes are the values.
        let at = body.len() - 96;
        let peer_scalar = scalar_from(&body[at..at + 32]).ok_or(SaeError::BadCommit)?;
        if peer_scalar == Scalar::ZERO || peer_scalar == Scalar::ONE {
            return Err(SaeError::BadCommit);
        }
        let peer_element = element_from(&body[at + 32..]).ok_or(SaeError::BadCommit)?;
        if peer_scalar == self.scalar && element_bytes(&peer_element) == element_bytes(&self.element) {
            return Err(SaeError::Reflection);
        }
        let k = (self.pwe * peer_scalar + peer_element) * self.rand;
        if bool::from(k.is_identity()) {
            return Err(SaeError::BadCommit);
        }
        let k_x = element_bytes(&k);
        let keyseed = hmac_sha256(&[0u8; 32], &[&k_x[..32]]);
        let sum = (self.scalar + peer_scalar).to_repr();
        let keys = kdf_sha256(&keyseed, "SAE KCK and PMK", &sum, 512);
        self.kck.copy_from_slice(&keys[..32]);
        self.pmk.copy_from_slice(&keys[32..64]);
        self.pmkid.copy_from_slice(&sum[..16]);
        self.peer_scalar = Some(peer_scalar);
        self.peer_element.copy_from_slice(&body[at + 32..]);
        Ok(())
    }

    /// Body of our confirm (transaction 2): send-confirm and the MAC.
    #[must_use]
    pub fn confirm(&self) -> Vec<u8> {
        let Some(peer_scalar) = self.peer_scalar else { return Vec::new() };
        let sc = self.send_confirm.to_le_bytes();
        let own_element = element_bytes(&self.element);
        let mac = hmac_sha256(&self.kck, &[&sc, &self.scalar.to_repr(), &own_element, &peer_scalar.to_repr(), &self.peer_element]);
        let mut out = sc.to_vec();
        out.extend_from_slice(&mac);
        out
    }

    /// Check the peer's confirm body.
    pub fn check_confirm(&self, body: &[u8]) -> Result<(), SaeError> {
        let Some(peer_scalar) = self.peer_scalar else { return Err(SaeError::BadConfirm) };
        if body.len() != 34 {
            return Err(SaeError::BadConfirm);
        }
        let own_element = element_bytes(&self.element);
        let mac = hmac_sha256(&self.kck, &[&body[..2], &peer_scalar.to_repr(), &self.peer_element, &self.scalar.to_repr(), &own_element]);
        if mac[..] == body[2..] { Ok(()) } else { Err(SaeError::BadConfirm) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        let text: alloc::string::String = text.chars().filter(|c| !c.is_whitespace() && *c != ',').collect::<alloc::string::String>().replace("0x", "");
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
    }

    /// IEEE 802.11-2020 J.10 (hostapd `sae_tests`).
    #[test]
    fn sae_annex_j10() {
        let addr1 = [0x4d, 0x3f, 0x2f, 0xff, 0xe3, 0x87];
        let addr2 = [0xa5, 0xd8, 0xaa, 0x95, 0x8e, 0x3c];
        let rand = scalar_from(&hex("992465fd3daa3c60aa6565b7f62a2a7f2e12dd12f198faf4fbed89d7ff1ace94")).unwrap();
        let mask = scalar_from(&hex("9507a90f777a044d6a0830b91ea3d5dd70bece44e1acffb86983b5e1bf9fb322")).unwrap();
        let mut sae = Sae::with(b"mekmitasdigoat", &addr1, &addr2, rand, mask).unwrap();
        let local_commit = hex(
            "13002e2c0f0db52440ad146d967114ce005ce1eab0aa2c2e5c2871b774f6c2575c65d5ad9e00829707aa36ba8b859738fc961d08243505f47c035376d7ac4bc8
             d7b95083bf43827d0fc31ed778dd3671fd21a46d1091d64b6f9a1e1272621325dbe1",
        );
        assert_eq!(sae.commit(&[]), local_commit);
        let peer_commit = hex(
            "1300591b96f3397fb945100848e7b550543b6720d88337ee93fc49fd6df7e08b5223e71b9bb048d3873f20556953a96c91536fd8ee6ca9b4a68a148b056a909b
             e03e83ae208f60f8ef5537858074db0668703239986299 9b511e0a1552a5fea317c2",
        );
        sae.process_commit(&peer_commit).unwrap();
        assert_eq!(sae.kck.to_vec(), hex("1e733f6d9bd532562873043388 31b09a39406d121017073a5c30db36f36cb81a"));
        assert_eq!(sae.pmk.to_vec(), hex("4e4dfab1a2dd8ac1a91790f953faaa452ae5c6873ab75b63605ba663f8a7fe59"));
        assert_eq!(sae.pmkid.to_vec(), hex("8747a600eea3f9f22475df58ca1e5498"));
    }

    /// Two sides agree on PMK and accept each other's confirm.
    #[test]
    fn sae_two_sides() {
        let (a, b) = ([2u8, 0, 0, 0, 0, 1], [2u8, 0, 0, 0, 0, 2]);
        let mut seed = 7u8;
        let mut random = |buf: &mut [u8]| {
            for byte in buf.iter_mut() {
                seed = seed.wrapping_mul(97).wrapping_add(13);
                *byte = seed;
            }
        };
        let mut sta = Sae::new(b"secret pass", &a, &b, &mut random).unwrap();
        let mut ap = Sae::new(b"secret pass", &b, &a, &mut random).unwrap();
        sta.process_commit(&ap.commit(&[])).unwrap();
        ap.process_commit(&sta.commit(&[])).unwrap();
        assert_eq!(sta.pmk, ap.pmk);
        ap.check_confirm(&sta.confirm()).unwrap();
        sta.check_confirm(&ap.confirm()).unwrap();
        let mut wrong = Sae::new(b"other", &b, &a, &mut random).unwrap();
        wrong.process_commit(&sta.commit(&[])).unwrap();
        assert!(wrong.check_confirm(&sta.confirm()).is_err());
    }
}
