//! The bit of ASN.1 the server needs: DER out (certificate, TSRequest, MCS
//! Connect-Response), BER/DER in (TSRequest, MCS Connect-Initial).
//!
//! Tags are taken as they appear on the wire (one byte, or `0x7F nn` for the
//! application tags of MCS); constructed/primitive is part of the byte.

use alloc::vec::Vec;

/// Append a length in DER form.
pub fn put_len(out: &mut Vec<u8>, len: usize) {
    if len < 0x80 {
        out.push(len as u8);
    } else if len < 0x100 {
        out.extend_from_slice(&[0x81, len as u8]);
    } else if len < 0x1_0000 {
        out.extend_from_slice(&[0x82, (len >> 8) as u8, len as u8]);
    } else {
        out.extend_from_slice(&[0x83, (len >> 16) as u8, (len >> 8) as u8, len as u8]);
    }
}

/// `tag || len || content`.
#[must_use]
pub fn tlv(tag: &[u8], content: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(content.len() + 6);
    out.extend_from_slice(tag);
    put_len(&mut out, content.len());
    out.extend_from_slice(content);
    out
}

/// SEQUENCE of already encoded parts.
#[must_use]
pub fn seq(parts: &[&[u8]]) -> Vec<u8> {
    tlv(&[0x30], &parts.concat())
}

/// Context tag `[n]` (constructed) around an encoded value.
#[must_use]
pub fn ctx(n: u8, inner: &[u8]) -> Vec<u8> {
    tlv(&[0xA0 | n], inner)
}

/// INTEGER from an unsigned value.
#[must_use]
pub fn int(value: u64) -> Vec<u8> {
    let bytes = value.to_be_bytes();
    let first = bytes.iter().position(|&b| b != 0).unwrap_or(7);
    let mut content = Vec::new();
    if bytes[first] & 0x80 != 0 {
        content.push(0);
    }
    content.extend_from_slice(&bytes[first..]);
    tlv(&[0x02], &content)
}

/// INTEGER from big-endian unsigned bytes (serial numbers, ECDSA halves).
#[must_use]
pub fn int_bytes(bytes: &[u8]) -> Vec<u8> {
    let first = bytes.iter().position(|&b| b != 0).unwrap_or(bytes.len().saturating_sub(1));
    let mut content = Vec::new();
    if bytes.get(first).is_some_and(|b| b & 0x80 != 0) {
        content.push(0);
    }
    content.extend_from_slice(&bytes[first..]);
    tlv(&[0x02], &content)
}

#[must_use]
pub fn octets(bytes: &[u8]) -> Vec<u8> {
    tlv(&[0x04], bytes)
}

/// One element read off the front of a buffer.
#[derive(Clone, Copy, Debug)]
pub struct Element<'a> {
    pub tag: u8,
    /// Second byte of a `0x7F nn` tag (MCS application tags), else 0.
    pub tag2: u8,
    pub content: &'a [u8],
}

/// Read one element; `(element, rest)`.
#[must_use]
pub fn read(data: &[u8]) -> Option<(Element<'_>, &[u8])> {
    let mut at = 0;
    let tag = *data.get(at)?;
    at += 1;
    let mut tag2 = 0;
    if tag & 0x1F == 0x1F {
        tag2 = *data.get(at)?;
        at += 1;
    }
    let first = *data.get(at)?;
    at += 1;
    let len = if first < 0x80 {
        usize::from(first)
    } else {
        let count = usize::from(first & 0x7F);
        if count == 0 || count > 4 {
            return None;
        }
        let mut len = 0usize;
        for _ in 0..count {
            len = (len << 8) | usize::from(*data.get(at)?);
            at += 1;
        }
        len
    };
    let end = at.checked_add(len)?;
    let content = data.get(at..end)?;
    Some((Element { tag, tag2, content }, &data[end..]))
}

/// Unsigned value of an INTEGER/ENUMERATED content.
#[must_use]
pub fn uint(content: &[u8]) -> Option<u64> {
    if content.is_empty() || content.len() > 9 {
        return None;
    }
    let mut value = 0u64;
    for &b in content {
        value = (value << 8) | u64::from(b);
    }
    Some(value)
}

/// Iterate the elements of a constructed content.
pub fn items(mut content: &[u8]) -> impl Iterator<Item = Element<'_>> {
    core::iter::from_fn(move || {
        let (element, rest) = read(content)?;
        content = rest;
        Some(element)
    })
}
