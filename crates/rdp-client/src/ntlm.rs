//! NTLMv2, client side (MS-NLMP), for CredSSP.
//!
//! The arithmetic (MD4, HMAC-MD5, RC4) is the server's (`rdp::crypto`): one
//! copy for both directions of the system.
//!
//! # Without the MIC, on purpose
//!
//! A Windows client puts a MIC into AUTHENTICATE (`MsvAvFlags` bit 2) and
//! then owes SPNEGO a `mechListMIC`, which in its turn takes sequence number
//! 0 of the signing key — and from then on the server and the client must
//! agree how many signatures each side has made before `pubKeyAuth`.
//! NTLMv2 without the MIC is what every client before Windows 7 sent and
//! what servers accept to this day; the AV pairs are still covered by the
//! NTLMv2 proof, so nothing can be removed from them in transit. The server's
//! own `mechListMIC`, if it sends one, is checked with the sequence number
//! it carries ([`NtlmClient::verify_mic`]).

use alloc::string::String;
use alloc::vec::Vec;

use rdp::crypto::{Rc4, hmac_md5, md5, utf16};

pub const NEGOTIATE_UNICODE: u32 = 0x0000_0001;
pub const REQUEST_TARGET: u32 = 0x0000_0004;
pub const NEGOTIATE_SIGN: u32 = 0x0000_0010;
pub const NEGOTIATE_SEAL: u32 = 0x0000_0020;
pub const NEGOTIATE_NTLM: u32 = 0x0000_0200;
pub const ALWAYS_SIGN: u32 = 0x0000_8000;
pub const EXTENDED_SESSIONSECURITY: u32 = 0x0008_0000;
pub const NEGOTIATE_VERSION: u32 = 0x0200_0000;
pub const NEGOTIATE_128: u32 = 0x2000_0000;
pub const KEY_EXCH: u32 = 0x4000_0000;
pub const NEGOTIATE_56: u32 = 0x8000_0000;

const SIGNATURE: &[u8; 8] = b"NTLMSSP\0";
/// Windows 10.0 build 19041, NTLM revision 15.
const VERSION: [u8; 8] = [10, 0, 0x61, 0x4A, 0, 0, 0, 15];

const FLAGS: u32 = NEGOTIATE_UNICODE
    | REQUEST_TARGET
    | NEGOTIATE_SIGN
    | NEGOTIATE_SEAL
    | NEGOTIATE_NTLM
    | ALWAYS_SIGN
    | EXTENDED_SESSIONSECURITY
    | NEGOTIATE_VERSION
    | NEGOTIATE_128
    | KEY_EXCH
    | NEGOTIATE_56;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NtlmError {
    /// Not a CHALLENGE, or a field points outside it.
    Malformed,
    /// The server does not do NTLMv2 with extended session security.
    Unsupported,
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*data.get(at)?, *data.get(at + 1)?]))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes([*data.get(at)?, *data.get(at + 1)?, *data.get(at + 2)?, *data.get(at + 3)?]))
}

fn field(data: &[u8], at: usize) -> Option<&[u8]> {
    let len = usize::from(u16_at(data, at)?);
    let offset = u32_at(data, at + 4)? as usize;
    if len == 0 {
        return Some(&[]);
    }
    data.get(offset..offset.checked_add(len)?)
}

fn av_pair(out: &mut Vec<u8>, id: u16, value: &[u8]) {
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&(value.len() as u16).to_le_bytes());
    out.extend_from_slice(value);
}

fn put_field(msg: &mut [u8], payload: &mut Vec<u8>, at: usize, base: usize, data: &[u8]) {
    let offset = (base + payload.len()) as u32;
    msg[at..at + 2].copy_from_slice(&(data.len() as u16).to_le_bytes());
    msg[at + 2..at + 4].copy_from_slice(&(data.len() as u16).to_le_bytes());
    msg[at + 4..at + 8].copy_from_slice(&offset.to_le_bytes());
    payload.extend_from_slice(data);
}

/// `NTOWFv2(password, user, domain)` from the NT hash.
#[must_use]
pub fn ntowf_v2(nt_hash: &[u8; 16], user: &str, domain: &str) -> [u8; 16] {
    let mut who = utf16(&user.to_uppercase());
    who.extend_from_slice(&utf16(domain));
    hmac_md5(nt_hash, &[&who])
}

struct Keys {
    sign_out: [u8; 16],
    sign_in: [u8; 16],
    seal_out: Rc4,
    seal_in: Rc4,
    seq_out: u32,
}

/// What the client says about itself and who logs on.
pub struct NtlmClient {
    user: String,
    domain: String,
    nt_hash: [u8; 16],
    workstation: String,
    /// `TERMSRV/host` — MsvAvTargetName.
    target: String,
    client_challenge: [u8; 8],
    exported: [u8; 16],
    /// Now (FILETIME) for the blob when the server sends no timestamp.
    filetime: u64,
    negotiate: Vec<u8>,
    keys: Option<Keys>,
}

impl NtlmClient {
    /// `random` — 24 fresh bytes (client challenge, exported session key).
    #[must_use]
    pub fn new(user: &str, domain: &str, password: &str, workstation: &str, target: &str, random: [u8; 24], filetime: u64) -> Self {
        let mut client_challenge = [0u8; 8];
        client_challenge.copy_from_slice(&random[..8]);
        let mut exported = [0u8; 16];
        exported.copy_from_slice(&random[8..]);
        Self {
            user: String::from(user),
            domain: String::from(domain),
            nt_hash: rdp::crypto::nt_hash(password),
            workstation: String::from(workstation),
            target: String::from(target),
            client_challenge,
            exported,
            filetime,
            negotiate: Vec::new(),
            keys: None,
        }
    }

    /// NEGOTIATE_MESSAGE.
    pub fn negotiate(&mut self) -> Vec<u8> {
        let mut msg = Vec::with_capacity(40);
        msg.extend_from_slice(SIGNATURE);
        msg.extend_from_slice(&1u32.to_le_bytes());
        msg.extend_from_slice(&FLAGS.to_le_bytes());
        // Domain and workstation fields empty (offsets at the end).
        msg.extend_from_slice(&[0, 0, 0, 0, 40, 0, 0, 0]);
        msg.extend_from_slice(&[0, 0, 0, 0, 40, 0, 0, 0]);
        msg.extend_from_slice(&VERSION);
        self.negotiate = msg.clone();
        msg
    }

    /// AUTHENTICATE_MESSAGE for a CHALLENGE_MESSAGE.
    pub fn authenticate(&mut self, challenge: &[u8]) -> Result<Vec<u8>, NtlmError> {
        if challenge.len() < 48 || &challenge[..8] != SIGNATURE || u32_at(challenge, 8) != Some(2) {
            return Err(NtlmError::Malformed);
        }
        let flags = u32_at(challenge, 20).ok_or(NtlmError::Malformed)?;
        if flags & EXTENDED_SESSIONSECURITY == 0 {
            return Err(NtlmError::Unsupported);
        }
        let server_challenge = &challenge[24..32];
        let info = field(challenge, 40).ok_or(NtlmError::Malformed)?;

        // The server's AV pairs without EOL, our target name and (empty)
        // channel bindings, EOL. The timestamp is the server's when it sent one.
        let mut pairs = Vec::with_capacity(info.len() + 64);
        let mut timestamp = None;
        let mut at = 0;
        while let (Some(id), Some(len)) = (u16_at(info, at), u16_at(info, at + 2)) {
            let len = usize::from(len);
            if id == 0 {
                break;
            }
            let value = info.get(at + 4..at + 4 + len).ok_or(NtlmError::Malformed)?;
            if id == 7 && len == 8 {
                timestamp = Some(u64::from_le_bytes(value.try_into().map_err(|_| NtlmError::Malformed)?));
            }
            // Our own target name and channel bindings go in below.
            if id != 9 && id != 10 && id != 6 {
                pairs.extend_from_slice(&info[at..at + 4 + len]);
            }
            at += 4 + len;
        }
        av_pair(&mut pairs, 9, &utf16(&self.target));
        av_pair(&mut pairs, 10, &[0; 16]);
        av_pair(&mut pairs, 0, &[]);

        let ntowf = ntowf_v2(&self.nt_hash, &self.user, &self.domain);
        let time = timestamp.unwrap_or(self.filetime);
        let mut blob = Vec::with_capacity(32 + pairs.len());
        blob.extend_from_slice(&[1, 1, 0, 0, 0, 0, 0, 0]);
        blob.extend_from_slice(&time.to_le_bytes());
        blob.extend_from_slice(&self.client_challenge);
        blob.extend_from_slice(&[0; 4]);
        blob.extend_from_slice(&pairs);
        blob.extend_from_slice(&[0; 4]);
        let proof = hmac_md5(&ntowf, &[server_challenge, &blob]);
        let session_base = hmac_md5(&ntowf, &[&proof]);
        let mut nt = proof.to_vec();
        nt.extend_from_slice(&blob);
        // LMv2: zeros when the server gave a timestamp (MS-NLMP 3.1.5.1.2).
        let lm = if timestamp.is_some() {
            [0u8; 24].to_vec()
        } else {
            let mut lm = hmac_md5(&ntowf, &[server_challenge, &self.client_challenge]).to_vec();
            lm.extend_from_slice(&self.client_challenge);
            lm
        };

        let negotiated = flags & FLAGS;
        let mut exported = session_base;
        let mut encrypted = Vec::new();
        if negotiated & KEY_EXCH != 0 {
            exported = self.exported;
            let mut key = self.exported;
            Rc4::new(&session_base).apply(&mut key);
            encrypted = key.to_vec();
        }

        let base = 72;
        let mut msg = alloc::vec![0u8; base];
        msg[..8].copy_from_slice(SIGNATURE);
        msg[8..12].copy_from_slice(&3u32.to_le_bytes());
        let mut payload = Vec::new();
        put_field(&mut msg, &mut payload, 12, base, &lm);
        put_field(&mut msg, &mut payload, 20, base, &nt);
        put_field(&mut msg, &mut payload, 28, base, &utf16(&self.domain));
        put_field(&mut msg, &mut payload, 36, base, &utf16(&self.user));
        put_field(&mut msg, &mut payload, 44, base, &utf16(&self.workstation));
        put_field(&mut msg, &mut payload, 52, base, &encrypted);
        msg[60..64].copy_from_slice(&negotiated.to_le_bytes());
        msg[64..72].copy_from_slice(&VERSION);
        msg.extend_from_slice(&payload);

        let derive = |magic: &[u8]| md5(&[&exported, magic]);
        self.keys = Some(Keys {
            sign_out: derive(b"session key to client-to-server signing key magic constant\0"),
            sign_in: derive(b"session key to server-to-client signing key magic constant\0"),
            seal_out: Rc4::new(&derive(b"session key to client-to-server sealing key magic constant\0")),
            seal_in: Rc4::new(&derive(b"session key to server-to-client sealing key magic constant\0")),
            seq_out: 0,
        });
        Ok(msg)
    }

    /// `signature(16) || RC4(data)` (GSS_WrapEx), for the server.
    pub fn seal(&mut self, data: &[u8]) -> Vec<u8> {
        let Some(keys) = self.keys.as_mut() else { return Vec::new() };
        let seq = keys.seq_out;
        keys.seq_out += 1;
        let mut body = data.to_vec();
        keys.seal_out.apply(&mut body);
        let mac = hmac_md5(&keys.sign_out, &[&seq.to_le_bytes(), data]);
        let mut checksum = [0u8; 8];
        checksum.copy_from_slice(&mac[..8]);
        keys.seal_out.apply(&mut checksum);
        let mut out = Vec::with_capacity(16 + body.len());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&checksum);
        out.extend_from_slice(&seq.to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    /// Open what the server sealed; `None` — the signature does not match.
    /// The sequence number is the one the signature carries.
    pub fn unseal(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        let keys = self.keys.as_mut()?;
        if data.len() < 16 {
            return None;
        }
        let (signature, body) = data.split_at(16);
        let mut plain = body.to_vec();
        keys.seal_in.apply(&mut plain);
        let mac = hmac_md5(&keys.sign_in, &[&signature[12..16], &plain]);
        let mut checksum = [0u8; 8];
        checksum.copy_from_slice(&mac[..8]);
        keys.seal_in.apply(&mut checksum);
        (checksum == signature[4..12]).then_some(plain)
    }

    /// Check the server's signature over `data` (SPNEGO `mechListMIC`); the
    /// RC4 stream moves on either way, as it does at the server.
    pub fn verify_mic(&mut self, data: &[u8], mic: &[u8]) -> bool {
        let Some(keys) = self.keys.as_mut() else { return false };
        if mic.len() != 16 {
            return false;
        }
        let mac = hmac_md5(&keys.sign_in, &[&mic[12..16], data]);
        let mut checksum = [0u8; 8];
        checksum.copy_from_slice(&mac[..8]);
        keys.seal_in.apply(&mut checksum);
        checksum == mic[4..12]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// MS-NLMP 4.2.4.1.1: NTOWFv2 of "User" in "Domain" with "Password".
    #[test]
    fn ntowf_v2_vector() {
        let hash = rdp::crypto::nt_hash("Password");
        assert_eq!(ntowf_v2(&hash, "User", "Domain"), [
            0x0c, 0x86, 0x8a, 0x40, 0x3b, 0xfd, 0x7a, 0x93, 0xa3, 0x00, 0x1e, 0xf2, 0x2e, 0xf0, 0x2e, 0x3f
        ]);
    }

    /// The server half of the system accepts our AUTHENTICATE, and both
    /// sides seal and open each other's messages.
    #[test]
    fn logon_against_our_server() {
        let mut server = rdp::ntlm::NtlmServer::new([1, 2, 3, 4, 5, 6, 7, 8], 0x01d9_1234_5678_9abc, "FOSSAI");
        let mut client = NtlmClient::new("roman", "", "Пароль1", "TESTPC", "TERMSRV/fossai", [9; 24], 0x01d9_0000_0000_0000);
        let challenge = server.challenge(&client.negotiate()).unwrap();
        let auth = client.authenticate(&challenge).unwrap();
        let lookup = |user: &str, _: &str| (user == "roman").then(|| rdp::crypto::nt_hash("Пароль1"));
        let who = server.authenticate(&auth, lookup).unwrap();
        assert_eq!(who.user, "roman");
        assert_eq!(server.unseal(&client.seal(b"public key")).unwrap(), b"public key");
        assert_eq!(client.unseal(&server.seal(b"answer").unwrap()).unwrap(), b"answer");
        assert_eq!(server.unseal(&client.seal(b"credentials")).unwrap(), b"credentials");
    }

    #[test]
    fn wrong_password_is_refused_by_our_server() {
        let mut server = rdp::ntlm::NtlmServer::new([3; 8], 1, "FOSSAI");
        let mut client = NtlmClient::new("roman", "", "wrong", "TESTPC", "TERMSRV/fossai", [5; 24], 1);
        let challenge = server.challenge(&client.negotiate()).unwrap();
        let auth = client.authenticate(&challenge).unwrap();
        let lookup = |_: &str, _: &str| Some(rdp::crypto::nt_hash("right"));
        assert!(server.authenticate(&auth, lookup).is_err());
    }
}
