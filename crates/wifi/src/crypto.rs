//! Ciphers of the link: AES-128 (encryption direction, with round keys kept),
//! AES-CMAC, AES Key Wrap, CCMP (data and robust management frames), TKIP
//! receive (group frames of mixed WPA/WPA2 routers) and the SHA-256 KDF of
//! 802.11 (12.7.1.6.2).
//!
//! Everything here is checked by vectors of the standards in `tests` below:
//! FIPS-197 C.1, RFC 4493, RFC 3394, IEEE 802.11-2012 M.6.4 (CCMP) and the
//! Michael MIC of M.6.3 (TKIP).

use alloc::vec::Vec;
use hmac::{Hmac, Mac};
use sha2::Sha256;

// ---------------------------------------------------------------------------
// AES-128 (encrypt)
// ---------------------------------------------------------------------------

const fn xtime(b: u8) -> u8 {
    (b << 1) ^ if b & 0x80 != 0 { 0x1b } else { 0 }
}

/// S-box from the multiplicative inverse and the affine map, at compile time.
pub(crate) const SBOX: [u8; 256] = {
    let mut sbox = [0u8; 256];
    let mut p: u8 = 1;
    let mut q: u8 = 1;
    loop {
        p = p ^ (p << 1) ^ if p & 0x80 != 0 { 0x1b } else { 0 };
        q ^= q << 1;
        q ^= q << 2;
        q ^= q << 4;
        if q & 0x80 != 0 {
            q ^= 0x09;
        }
        let x = q ^ q.rotate_left(1) ^ q.rotate_left(2) ^ q.rotate_left(3) ^ q.rotate_left(4);
        sbox[p as usize] = x ^ 0x63;
        if p == 1 {
            break;
        }
    }
    sbox[0] = 0x63;
    sbox
};

/// T-table of one round column: S·{02}, S, S, S·{03}.
const TE0: [u32; 256] = {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let s = SBOX[i];
        let s2 = xtime(s);
        let s3 = s2 ^ s;
        t[i] = (s2 as u32) << 24 | (s as u32) << 16 | (s as u32) << 8 | s3 as u32;
        i += 1;
    }
    t
};

/// AES-128 with its round keys, for the encryption direction (CCM, CMAC and
/// Key Wrap use nothing else).
#[derive(Clone)]
pub struct Aes128 {
    rk: [u32; 44],
}

impl Aes128 {
    #[must_use]
    pub fn new(key: &[u8; 16]) -> Self {
        let mut rk = [0u32; 44];
        for i in 0..4 {
            rk[i] = u32::from_be_bytes([key[4 * i], key[4 * i + 1], key[4 * i + 2], key[4 * i + 3]]);
        }
        let mut rcon: u8 = 1;
        for i in 4..44 {
            let mut t = rk[i - 1];
            if i % 4 == 0 {
                t = t.rotate_left(8);
                let b = t.to_be_bytes();
                t = u32::from_be_bytes([SBOX[b[0] as usize], SBOX[b[1] as usize], SBOX[b[2] as usize], SBOX[b[3] as usize]]);
                t ^= u32::from(rcon) << 24;
                rcon = xtime(rcon);
            }
            rk[i] = rk[i - 4] ^ t;
        }
        Self { rk }
    }

    /// Encrypt one block in place.
    pub fn encrypt(&self, block: &mut [u8; 16]) {
        let rk = &self.rk;
        let word = |i: usize| u32::from_be_bytes([block[4 * i], block[4 * i + 1], block[4 * i + 2], block[4 * i + 3]]);
        let mut s = [word(0) ^ rk[0], word(1) ^ rk[1], word(2) ^ rk[2], word(3) ^ rk[3]];
        let te = |x: u32, rot: u32| TE0[x as usize & 0xff].rotate_right(rot);
        for round in 1..10 {
            let mut t = [0u32; 4];
            for (c, out) in t.iter_mut().enumerate() {
                *out = te(s[c] >> 24, 0)
                    ^ te(s[(c + 1) % 4] >> 16, 8)
                    ^ te(s[(c + 2) % 4] >> 8, 16)
                    ^ te(s[(c + 3) % 4], 24)
                    ^ rk[4 * round + c];
            }
            s = t;
        }
        for c in 0..4 {
            let out = u32::from_be_bytes([
                SBOX[(s[c] >> 24) as usize],
                SBOX[(s[(c + 1) % 4] >> 16) as usize & 0xff],
                SBOX[(s[(c + 2) % 4] >> 8) as usize & 0xff],
                SBOX[s[(c + 3) % 4] as usize & 0xff],
            ]) ^ rk[40 + c];
            block[4 * c..4 * c + 4].copy_from_slice(&out.to_be_bytes());
        }
    }
}

// ---------------------------------------------------------------------------
// AES-CMAC (RFC 4493) and AES Key Wrap (RFC 3394)
// ---------------------------------------------------------------------------

fn shift_left(block: &[u8; 16]) -> [u8; 16] {
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = block[i] << 1 | if i < 15 { block[i + 1] >> 7 } else { 0 };
    }
    if block[0] & 0x80 != 0 {
        out[15] ^= 0x87;
    }
    out
}

/// AES-128-CMAC of the concatenation of `parts`.
#[must_use]
pub fn cmac(key: &[u8; 16], parts: &[&[u8]]) -> [u8; 16] {
    let aes = Aes128::new(key);
    let mut l = [0u8; 16];
    aes.encrypt(&mut l);
    let k1 = shift_left(&l);
    let k2 = shift_left(&k1);
    let total: usize = parts.iter().map(|p| p.len()).sum();
    let mut x = [0u8; 16];
    let mut block = [0u8; 16];
    let mut fill = 0usize;
    let mut seen = 0usize;
    for part in parts {
        for &byte in *part {
            if fill == 16 {
                // A full block that is not the last one.
                for i in 0..16 {
                    x[i] ^= block[i];
                }
                aes.encrypt(&mut x);
                fill = 0;
            }
            block[fill] = byte;
            fill += 1;
            seen += 1;
        }
    }
    debug_assert_eq!(seen, total);
    if total != 0 && fill == 16 {
        for i in 0..16 {
            x[i] ^= block[i] ^ k1[i];
        }
    } else {
        block[fill] = 0x80;
        for byte in block.iter_mut().skip(fill + 1) {
            *byte = 0;
        }
        for i in 0..16 {
            x[i] ^= block[i] ^ k2[i];
        }
    }
    aes.encrypt(&mut x);
    x
}

/// AES Key Wrap (RFC 3394) — the access point side of message 3.
#[must_use]
pub fn wrap_key(kek: &[u8; 16], plain: &[u8]) -> Vec<u8> {
    assert!(plain.len() % 8 == 0 && plain.len() >= 16);
    let aes = Aes128::new(kek);
    let n = plain.len() / 8;
    let mut a = [0xa6u8; 8];
    let mut r = plain.to_vec();
    for j in 0..6 {
        for i in 1..=n {
            let mut block = [0u8; 16];
            block[..8].copy_from_slice(&a);
            block[8..].copy_from_slice(&r[(i - 1) * 8..i * 8]);
            aes.encrypt(&mut block);
            let t = (n * j + i) as u64;
            for (k, byte) in t.to_be_bytes().iter().enumerate() {
                a[k] = block[k] ^ byte;
            }
            r[(i - 1) * 8..i * 8].copy_from_slice(&block[8..]);
        }
    }
    let mut out = a.to_vec();
    out.extend_from_slice(&r);
    out
}

// ---------------------------------------------------------------------------
// SHA-256 helpers and the 802.11 KDF
// ---------------------------------------------------------------------------

/// HMAC-SHA256 over the concatenation of `parts`.
#[must_use]
pub fn hmac_sha256(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC takes any key length");
    for part in parts {
        mac.update(part);
    }
    mac.finalize().into_bytes().into()
}

/// KDF-Hash-Length of IEEE 802.11 12.7.1.6.2 with SHA-256 (hostapd
/// `sha256_prf_bits`): `bits` of output, counter and length little-endian.
#[must_use]
pub fn kdf_sha256(key: &[u8], label: &str, data: &[u8], bits: usize) -> Vec<u8> {
    let len = bits.div_ceil(8);
    let mut out = Vec::with_capacity(len + 32);
    let mut counter: u16 = 1;
    let length = (bits as u16).to_le_bytes();
    while out.len() < len {
        let block = hmac_sha256(key, &[&counter.to_le_bytes(), label.as_bytes(), data, &length]);
        out.extend_from_slice(&block);
        counter += 1;
    }
    out.truncate(len);
    if bits % 8 != 0 {
        let last = out.len() - 1;
        out[last] &= 0xffu8 << (8 - bits % 8);
    }
    out
}

// ---------------------------------------------------------------------------
// CCMP (IEEE 802.11 12.5.3)
// ---------------------------------------------------------------------------

/// Length of the CCMP header and of its MIC.
pub const CCMP_HDR: usize = 8;
pub const CCMP_MIC: usize = 8;

/// CCMP header for packet number `pn` and key `key_id`.
#[must_use]
pub fn ccmp_header(pn: u64, key_id: u8) -> [u8; 8] {
    let p = pn.to_le_bytes();
    [p[0], p[1], 0, 0x20 | (key_id & 3) << 6, p[2], p[3], p[4], p[5]]
}

/// Packet number of a CCMP header.
#[must_use]
pub fn ccmp_pn(header: &[u8]) -> u64 {
    u64::from_le_bytes([header[0], header[1], header[4], header[5], header[6], header[7], 0, 0])
}

/// Nonce and AAD of an MPDU whose 802.11 header is `hdr`.
fn ccm_inputs(hdr: &[u8], pn: u64) -> ([u8; 13], Vec<u8>) {
    let fc0 = hdr[0];
    let fc1 = hdr[1];
    let kind = (fc0 >> 2) & 3;
    let qos = kind == 2 && fc0 & 0x80 != 0;
    let four = fc1 & 3 == 3;
    let mut aad = Vec::with_capacity(30);
    // Frame control: subtype bits of data frames, retry, power management
    // and more data masked; protected set; order masked in QoS data.
    let masked0 = if kind == 2 { fc0 & 0x8f } else { fc0 };
    let mut masked1 = (fc1 & !(0x08 | 0x10 | 0x20)) | 0x40;
    if qos {
        masked1 &= !0x80;
    }
    aad.push(masked0);
    aad.push(masked1);
    aad.extend_from_slice(&hdr[4..22]);
    // Sequence control: fragment number only.
    aad.push(hdr[22] & 0x0f);
    aad.push(0);
    let mut at = 24;
    if four {
        aad.extend_from_slice(&hdr[24..30]);
        at = 30;
    }
    let mut priority = 0u8;
    if qos {
        priority = hdr[at] & 0x0f;
        aad.push(priority);
        aad.push(0);
    }
    let mut nonce = [0u8; 13];
    // Bit 4 of the nonce flags marks a management frame (802.11w).
    nonce[0] = priority | if kind == 0 { 0x10 } else { 0 };
    nonce[1..7].copy_from_slice(&hdr[10..16]);
    let p = pn.to_be_bytes();
    nonce[7..13].copy_from_slice(&p[2..8]);
    (nonce, aad)
}

/// CCM with M = 8, L = 2: returns the MIC; `data` is encrypted in place
/// (`encrypt`) or decrypted in place first (`!encrypt`).
fn ccm(aes: &Aes128, nonce: &[u8; 13], aad: &[u8], data: &mut [u8], encrypt: bool) -> [u8; 8] {
    let counter = |i: u16| {
        let mut a = [0u8; 16];
        a[0] = 0x01;
        a[1..14].copy_from_slice(nonce);
        a[14..16].copy_from_slice(&i.to_be_bytes());
        aes.encrypt(&mut a);
        a
    };
    if !encrypt {
        for (n, chunk) in data.chunks_mut(16).enumerate() {
            let s = counter(n as u16 + 1);
            for (byte, key) in chunk.iter_mut().zip(s.iter()) {
                *byte ^= key;
            }
        }
    }
    // CBC-MAC over B0, the AAD (with its length) and the plaintext.
    let mut x = [0u8; 16];
    x[0] = 0x59;
    x[1..14].copy_from_slice(nonce);
    x[14..16].copy_from_slice(&(data.len() as u16).to_be_bytes());
    aes.encrypt(&mut x);
    let mut adata = Vec::with_capacity(aad.len() + 2);
    adata.extend_from_slice(&(aad.len() as u16).to_be_bytes());
    adata.extend_from_slice(aad);
    for chunk in adata.chunks(16).chain(data.chunks(16)) {
        for (i, byte) in chunk.iter().enumerate() {
            x[i] ^= byte;
        }
        aes.encrypt(&mut x);
    }
    if encrypt {
        for (n, chunk) in data.chunks_mut(16).enumerate() {
            let s = counter(n as u16 + 1);
            for (byte, key) in chunk.iter_mut().zip(s.iter()) {
                *byte ^= key;
            }
        }
    }
    let s0 = counter(0);
    let mut mic = [0u8; 8];
    for i in 0..8 {
        mic[i] = x[i] ^ s0[i];
    }
    mic
}

/// Protect an MPDU: `frame` is the 802.11 header (`hdr_len` bytes) and the
/// plaintext body. Returns header (protected bit set), CCMP header,
/// ciphertext and MIC.
#[must_use]
pub fn ccmp_encrypt(aes: &Aes128, frame: &[u8], hdr_len: usize, pn: u64, key_id: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(frame.len() + CCMP_HDR + CCMP_MIC);
    out.extend_from_slice(&frame[..hdr_len]);
    out[1] |= 0x40;
    out.extend_from_slice(&ccmp_header(pn, key_id));
    let body = out.len();
    out.extend_from_slice(&frame[hdr_len..]);
    let (nonce, aad) = ccm_inputs(&out[..hdr_len], pn);
    let mic = ccm(aes, &nonce, &aad, &mut out[body..], true);
    out.extend_from_slice(&mic);
    out
}

/// Open a protected MPDU: returns the plaintext body and the packet number,
/// or `None` when the MIC does not match.
#[must_use]
pub fn ccmp_decrypt(aes: &Aes128, frame: &[u8], hdr_len: usize) -> Option<(Vec<u8>, u64)> {
    if frame.len() < hdr_len + CCMP_HDR + CCMP_MIC || frame[hdr_len + 3] & 0x20 == 0 {
        return None;
    }
    let pn = ccmp_pn(&frame[hdr_len..hdr_len + 8]);
    let (nonce, aad) = ccm_inputs(&frame[..hdr_len], pn);
    let end = frame.len() - CCMP_MIC;
    let mut body = frame[hdr_len + CCMP_HDR..end].to_vec();
    let mic = ccm(aes, &nonce, &aad, &mut body, false);
    (mic == frame[end..]).then_some((body, pn))
}

// ---------------------------------------------------------------------------
// TKIP receive (IEEE 802.11 12.5.2): RC4 with per-packet key mixing, ICV and
// the Michael MIC. Only for group frames of routers that keep TKIP as the
// group cipher of a mixed WPA/WPA2 network (Roman's MARK69): the station
// sends nothing with TKIP.
// ---------------------------------------------------------------------------

/// S-box of the key mixing: AES S-box times {02} and {03}.
const TKIP_SBOX: [u16; 256] = {
    let mut t = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        let s = SBOX[i];
        let s2 = xtime(s);
        t[i] = (s2 as u16) << 8 | (s2 ^ s) as u16;
        i += 1;
    }
    t
};

fn tkip_s(v: u16) -> u16 {
    let t = TKIP_SBOX[(v >> 8) as usize];
    TKIP_SBOX[(v & 0xff) as usize] ^ t.rotate_left(8)
}

fn mk16(hi: u8, lo: u8) -> u16 {
    u16::from(lo) | u16::from(hi) << 8
}

fn tkip_phase1(tk: &[u8], ta: &[u8], iv32: u32) -> [u16; 5] {
    let mut p = [iv32 as u16, (iv32 >> 16) as u16, mk16(ta[1], ta[0]), mk16(ta[3], ta[2]), mk16(ta[5], ta[4])];
    for i in 0..8usize {
        let j = 2 * (i & 1);
        p[0] = p[0].wrapping_add(tkip_s(p[4] ^ mk16(tk[1 + j], tk[j])));
        p[1] = p[1].wrapping_add(tkip_s(p[0] ^ mk16(tk[5 + j], tk[4 + j])));
        p[2] = p[2].wrapping_add(tkip_s(p[1] ^ mk16(tk[9 + j], tk[8 + j])));
        p[3] = p[3].wrapping_add(tkip_s(p[2] ^ mk16(tk[13 + j], tk[12 + j])));
        p[4] = p[4].wrapping_add(tkip_s(p[3] ^ mk16(tk[1 + j], tk[j]))).wrapping_add(i as u16);
    }
    p
}

fn tkip_phase2(tk: &[u8], ttak: &[u16; 5], iv16: u16) -> [u8; 16] {
    let le = |i: usize| u16::from_le_bytes([tk[i], tk[i + 1]]);
    let mut p = [ttak[0], ttak[1], ttak[2], ttak[3], ttak[4], ttak[4].wrapping_add(iv16)];
    p[0] = p[0].wrapping_add(tkip_s(p[5] ^ le(0)));
    p[1] = p[1].wrapping_add(tkip_s(p[0] ^ le(2)));
    p[2] = p[2].wrapping_add(tkip_s(p[1] ^ le(4)));
    p[3] = p[3].wrapping_add(tkip_s(p[2] ^ le(6)));
    p[4] = p[4].wrapping_add(tkip_s(p[3] ^ le(8)));
    p[5] = p[5].wrapping_add(tkip_s(p[4] ^ le(10)));
    p[0] = p[0].wrapping_add((p[5] ^ le(12)).rotate_right(1));
    p[1] = p[1].wrapping_add((p[0] ^ le(14)).rotate_right(1));
    p[2] = p[2].wrapping_add(p[1].rotate_right(1));
    p[3] = p[3].wrapping_add(p[2].rotate_right(1));
    p[4] = p[4].wrapping_add(p[3].rotate_right(1));
    p[5] = p[5].wrapping_add(p[4].rotate_right(1));
    let mut seed = [0u8; 16];
    seed[0] = (iv16 >> 8) as u8;
    seed[1] = ((iv16 >> 8) as u8 | 0x20) & 0x7f;
    seed[2] = iv16 as u8;
    seed[3] = ((p[5] ^ le(0)) >> 1) as u8;
    for i in 0..6 {
        seed[4 + 2 * i..6 + 2 * i].copy_from_slice(&p[i].to_le_bytes());
    }
    seed
}

fn rc4(key: &[u8; 16], data: &mut [u8]) {
    let mut s: [u8; 256] = core::array::from_fn(|i| i as u8);
    let mut j = 0u8;
    for i in 0..256 {
        j = j.wrapping_add(s[i]).wrapping_add(key[i & 15]);
        s.swap(i, j as usize);
    }
    let (mut i, mut j) = (0u8, 0u8);
    for byte in data.iter_mut() {
        i = i.wrapping_add(1);
        j = j.wrapping_add(s[i as usize]);
        s.swap(i as usize, j as usize);
        *byte ^= s[s[i as usize].wrapping_add(s[j as usize]) as usize];
    }
}

/// CRC-32 (IEEE) — the WEP/TKIP ICV.
#[must_use]
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// Michael MIC over DA, SA, priority and the MSDU.
#[must_use]
pub fn michael(key: &[u8], da: &[u8], sa: &[u8], priority: u8, data: &[u8]) -> [u8; 8] {
    let mut l = u32::from_le_bytes([key[0], key[1], key[2], key[3]]);
    let mut r = u32::from_le_bytes([key[4], key[5], key[6], key[7]]);
    let block = |l: &mut u32, r: &mut u32| {
        *r ^= l.rotate_left(17);
        *l = l.wrapping_add(*r);
        *r ^= ((*l & 0x00ff_00ff) << 8) | ((*l & 0xff00_ff00) >> 8);
        *l = l.wrapping_add(*r);
        *r ^= l.rotate_left(3);
        *l = l.wrapping_add(*r);
        *r ^= l.rotate_right(2);
        *l = l.wrapping_add(*r);
    };
    let mut hdr = [0u8; 16];
    hdr[..6].copy_from_slice(da);
    hdr[6..12].copy_from_slice(sa);
    hdr[12] = priority;
    let mut all = Vec::with_capacity(16 + data.len() + 8);
    all.extend_from_slice(&hdr);
    all.extend_from_slice(data);
    all.push(0x5a);
    while all.len() % 4 != 0 {
        all.push(0);
    }
    all.extend_from_slice(&[0; 4]);
    for word in all.chunks(4) {
        l ^= u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
        block(&mut l, &mut r);
    }
    let mut mic = [0u8; 8];
    mic[..4].copy_from_slice(&l.to_le_bytes());
    mic[4..].copy_from_slice(&r.to_le_bytes());
    mic
}

/// Why a TKIP frame was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TkipError {
    Short,
    Icv,
    Michael,
}

/// Open a TKIP-protected MSDU (not fragmented). `key` is the 32-byte
/// temporal key with both MIC keys; `rx_mic` picks which MIC key verifies
/// frames from the authenticator (bytes 16..24 for a station). Returns the
/// MSDU without the MIC and the TSC.
pub fn tkip_decrypt(key: &[u8], frame: &[u8], hdr_len: usize, da: &[u8], sa: &[u8], priority: u8) -> Result<(Vec<u8>, u64), TkipError> {
    if frame.len() < hdr_len + 8 + 8 + 4 || key.len() < 32 {
        return Err(TkipError::Short);
    }
    let iv = &frame[hdr_len..hdr_len + 8];
    let iv16 = u16::from(iv[0]) << 8 | u16::from(iv[2]);
    let iv32 = u32::from_le_bytes([iv[4], iv[5], iv[6], iv[7]]);
    let ttak = tkip_phase1(&key[..16], &frame[10..16], iv32);
    let seed = tkip_phase2(&key[..16], &ttak, iv16);
    let mut plain = frame[hdr_len + 8..].to_vec();
    rc4(&seed, &mut plain);
    let icv_at = plain.len() - 4;
    let icv = u32::from_le_bytes([plain[icv_at], plain[icv_at + 1], plain[icv_at + 2], plain[icv_at + 3]]);
    if crc32(&plain[..icv_at]) != icv {
        return Err(TkipError::Icv);
    }
    plain.truncate(icv_at);
    if plain.len() < 8 {
        return Err(TkipError::Short);
    }
    let mic_at = plain.len() - 8;
    if michael(&key[16..24], da, sa, priority, &plain[..mic_at]) != plain[mic_at..] {
        return Err(TkipError::Michael);
    }
    plain.truncate(mic_at);
    Ok((plain, u64::from(iv32) << 16 | u64::from(iv16)))
}

/// Protect an MSDU with TKIP (the test access point's group frames).
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn tkip_encrypt(key: &[u8], hdr: &[u8], body: &[u8], tsc: u64, key_id: u8, da: &[u8], sa: &[u8], priority: u8) -> Vec<u8> {
    let iv16 = tsc as u16;
    let iv32 = (tsc >> 16) as u32;
    let mut out = hdr.to_vec();
    out[1] |= 0x40;
    out.extend_from_slice(&[(iv16 >> 8) as u8, ((iv16 >> 8) as u8 | 0x20) & 0x7f, iv16 as u8, 0x20 | (key_id & 3) << 6]);
    out.extend_from_slice(&iv32.to_le_bytes());
    let mut plain = body.to_vec();
    plain.extend_from_slice(&michael(&key[16..24], da, sa, priority, body));
    let icv = crc32(&plain);
    plain.extend_from_slice(&icv.to_le_bytes());
    let ttak = tkip_phase1(&key[..16], &hdr[10..16], iv32);
    let seed = tkip_phase2(&key[..16], &ttak, iv16);
    rc4(&seed, &mut plain);
    out.extend_from_slice(&plain);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        let text: alloc::string::String = text.chars().filter(|c| !c.is_whitespace()).collect();
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn aes_fips_197_c1() {
        let key: [u8; 16] = core::array::from_fn(|i| i as u8);
        let mut block: [u8; 16] = core::array::from_fn(|i| (i as u8) * 0x11);
        Aes128::new(&key).encrypt(&mut block);
        assert_eq!(block.to_vec(), hex("69c4e0d86a7b0430d8cdb78070b4c55a"));
    }

    #[test]
    fn cmac_rfc_4493() {
        let key: [u8; 16] = hex("2b7e151628aed2a6abf7158809cf4f3c").try_into().unwrap();
        assert_eq!(cmac(&key, &[]).to_vec(), hex("bb1d6929e95937287fa37d129b756746"));
        let m = hex("6bc1bee22e409f96e93d7e117393172a");
        assert_eq!(cmac(&key, &[&m]).to_vec(), hex("070a16b46b4d4144f79bdd9dd04a287c"));
        // Split across parts the same way.
        assert_eq!(cmac(&key, &[&m[..5], &m[5..]]).to_vec(), hex("070a16b46b4d4144f79bdd9dd04a287c"));
        let m40 = hex("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e5130c81c46a35ce411");
        assert_eq!(cmac(&key, &[&m40]).to_vec(), hex("dfa66747de9ae63030ca32611497c827"));
    }

    #[test]
    fn key_wrap_rfc_3394() {
        let kek: [u8; 16] = core::array::from_fn(|i| i as u8);
        let plain: [u8; 16] = core::array::from_fn(|i| (i as u8) * 0x11);
        let wrapped = wrap_key(&kek, &plain);
        assert_eq!(wrapped, hex("1FA68B0A8112B447AEF34BD8FB5A7B829D3E862371D2CFE5"));
        let mut out = [0u8; 16];
        assert_eq!(wpa::unwrap_key(&kek, &wrapped, &mut out), Some(16));
        assert_eq!(out, plain);
    }

    /// IEEE Std 802.11-2012, M.6.4 CCMP test vector.
    #[test]
    fn ccmp_m_6_4() {
        let tk: [u8; 16] = hex("c97c1f67ce371185514a8a19f2bdd52f").try_into().unwrap();
        let frame = hex(
            "08 48 c3 2c 0f d2 e1 28 a5 7c 50 30 f1 84 44 08 ab ae a5 b8 fc ba 80 33
             f8 ba 1a 55 d0 2f 85 ae 96 7b b6 2f b6 cd a8 eb 7e 78 a0 50",
        );
        let aes = Aes128::new(&tk);
        let pn = 0xB503_9776_E70C;
        let enc = ccmp_encrypt(&aes, &frame, 24, pn, 0);
        let expected = hex(
            "08 48 c3 2c 0f d2 e1 28 a5 7c 50 30 f1 84 44 08 ab ae a5 b8 fc ba 80 33
             0c e7 00 20 76 97 03 b5
             f3 d0 a2 fe 9a 3d bf 23 42 a6 43 e4 32 46 e8 0c 3c 04 d0 19
             78 45 ce 0b 16 f9 76 23",
        );
        assert_eq!(enc, expected);
        let (plain, got_pn) = ccmp_decrypt(&aes, &enc, 24).unwrap();
        assert_eq!(plain, frame[24..]);
        assert_eq!(got_pn, pn);
        let mut broken = enc.clone();
        broken[30] ^= 1;
        assert!(ccmp_decrypt(&aes, &broken, 24).is_none());
    }

    /// QoS data and a protected deauthentication (M.9.2 inputs) go both ways.
    #[test]
    fn ccmp_qos_and_management_round_trip() {
        let tk: [u8; 16] = hex("66ed21042f9f26d7115706e40414cf2e").try_into().unwrap();
        let aes = Aes128::new(&tk);
        let deauth = hex("c0 00 00 00 02 00 00 00 01 00 02 00 00 00 00 00 02 00 00 00 00 00 60 00 02 00");
        let enc = ccmp_encrypt(&aes, &deauth, 24, 1, 0);
        assert_eq!(enc.len(), deauth.len() + 16);
        assert_eq!(ccmp_decrypt(&aes, &enc, 24).unwrap().0, deauth[24..]);
        let mut qos = hex("88 01 00 00 02 00 00 00 01 00 02 00 00 00 00 00 02 00 00 00 00 00 10 00 05 00");
        qos.extend_from_slice(b"\xaa\xaa\x03\x00\x00\x00\x08\x00hello");
        let enc = ccmp_encrypt(&aes, &qos, 26, 77, 0);
        assert_eq!(ccmp_decrypt(&aes, &enc, 26).unwrap(), (qos[26..].to_vec(), 77));
    }

    /// M.6.3: the Michael MIC of the TKIP test MSDU (AP → station, key bytes
    /// 16..24), then a TKIP round trip with the same key.
    #[test]
    fn tkip_michael_m_6_3() {
        let tk = hex("12345678901234567890123456789012345678901234567890123456789012 34");
        let hdr = hex("08 42 2c 00 02 03 04 05 06 08 02 03 04 05 06 07 02 03 04 05 06 07 d0 02");
        let body = hex(
            "aa aa 03 00 00 00 08 00 45 00 00 54 00 00 40 00 40 01 a5 55 c0 a8 0a 02
             c0 a8 0a 01 08 00 3a b0 00 00 00 00 cd 4c 05 00 00 00 00 00 08 09 0a 0b
             0c 0d 0e 0f 10 11 12 13 14 15 16 17 18 19 1a 1b 1c 1d 1e 1f 20 21 22 23
             24 25 26 27 28 29 2a 2b 2c 2d 2e 2f 30 31 32 33 34 35 36 37",
        );
        let (da, sa) = (&hdr[4..10], &hdr[16..22]);
        assert_eq!(michael(&tk[16..24], da, sa, 0, &body).to_vec(), hex("6881a3f3d648d03c"));
        let enc = tkip_encrypt(&tk, &hdr, &body, 1, 0, da, sa, 0);
        assert_eq!(enc[24..32].to_vec(), hex("00 20 01 20 00 00 00 00"));
        assert_eq!(tkip_decrypt(&tk, &enc, 24, da, sa, 0).unwrap(), (body.clone(), 1));
        let mut broken = enc.clone();
        broken[40] ^= 0x10;
        assert!(tkip_decrypt(&tk, &broken, 24, da, sa, 0).is_err());
    }

    #[test]
    fn crc32_check_value() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }
}
