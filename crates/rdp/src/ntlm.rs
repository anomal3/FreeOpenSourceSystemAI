//! NTLMv2, the acceptor side (MS-NLMP): CHALLENGE for a NEGOTIATE, check of
//! the AUTHENTICATE against the NT hash of the account, then sealing for
//! CredSSP (signature + RC4 with extended session security).
//!
//! The server never sees the password here, only proof that the client knows
//! it; the proof is checked against `MD4(UTF-16LE(password))` the system keeps
//! for remote logons (rdpd: `/etc/rdp-ntlm`, like the SAM of Windows).

use alloc::string::String;
use alloc::vec::Vec;

use crate::crypto::{Rc4, from_utf16, hmac_md5, md5, utf16};

pub const NEGOTIATE_UNICODE: u32 = 0x0000_0001;
pub const REQUEST_TARGET: u32 = 0x0000_0004;
pub const NEGOTIATE_SIGN: u32 = 0x0000_0010;
pub const NEGOTIATE_SEAL: u32 = 0x0000_0020;
pub const NEGOTIATE_NTLM: u32 = 0x0000_0200;
pub const ALWAYS_SIGN: u32 = 0x0000_8000;
pub const TARGET_TYPE_SERVER: u32 = 0x0002_0000;
pub const EXTENDED_SESSIONSECURITY: u32 = 0x0008_0000;
pub const NEGOTIATE_TARGET_INFO: u32 = 0x0080_0000;
pub const NEGOTIATE_VERSION: u32 = 0x0200_0000;
pub const NEGOTIATE_128: u32 = 0x2000_0000;
pub const KEY_EXCH: u32 = 0x4000_0000;
pub const NEGOTIATE_56: u32 = 0x8000_0000;

const SIGNATURE: &[u8; 8] = b"NTLMSSP\0";

/// Why a logon did not pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NtlmError {
    /// Not an NTLM message, or a field points outside it.
    Malformed,
    /// The client wants something we do not do (no extended session security).
    Unsupported,
    /// No such account (or no NT hash kept for it).
    UnknownUser,
    /// The proof does not match: wrong password.
    WrongPassword,
    /// The MIC over the three messages does not match.
    BadMic,
}

/// Who logged on.
#[derive(Clone, Debug, Default)]
pub struct Identity {
    pub user: String,
    pub domain: String,
}

struct Keys {
    client_signing: [u8; 16],
    server_signing: [u8; 16],
    client_seal: Rc4,
    server_seal: Rc4,
    client_seq: u32,
    server_seq: u32,
}

pub struct NtlmServer {
    server_challenge: [u8; 8],
    filetime: u64,
    target: String,
    negotiate: Vec<u8>,
    challenge: Vec<u8>,
    flags: u32,
    keys: Option<Keys>,
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*data.get(at)?, *data.get(at + 1)?]))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes([*data.get(at)?, *data.get(at + 1)?, *data.get(at + 2)?, *data.get(at + 3)?]))
}

/// A `len, maxlen, offset` field of a message.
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

impl NtlmServer {
    /// `server_challenge` — eight random bytes; `filetime` — now, in 100 ns
    /// since 1601 (goes into MsvAvTimestamp); `target` — the machine name.
    #[must_use]
    pub fn new(server_challenge: [u8; 8], filetime: u64, target: &str) -> Self {
        Self {
            server_challenge,
            filetime,
            target: String::from(target),
            negotiate: Vec::new(),
            challenge: Vec::new(),
            flags: 0,
            keys: None,
        }
    }

    /// Is this an NTLM message of type `kind`?
    #[must_use]
    pub fn is_message(data: &[u8], kind: u32) -> bool {
        data.len() >= 12 && &data[..8] == SIGNATURE && u32_at(data, 8) == Some(kind)
    }

    /// Answer a NEGOTIATE with a CHALLENGE.
    pub fn challenge(&mut self, negotiate: &[u8]) -> Result<Vec<u8>, NtlmError> {
        if !Self::is_message(negotiate, 1) {
            return Err(NtlmError::Malformed);
        }
        let client = u32_at(negotiate, 12).ok_or(NtlmError::Malformed)?;
        let wanted = NEGOTIATE_UNICODE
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
        self.flags = (client & wanted) | NEGOTIATE_TARGET_INFO | TARGET_TYPE_SERVER | NEGOTIATE_UNICODE;
        if self.flags & EXTENDED_SESSIONSECURITY == 0 {
            return Err(NtlmError::Unsupported);
        }
        self.negotiate = negotiate.to_vec();

        let name = utf16(&self.target);
        let mut info = Vec::new();
        av_pair(&mut info, 2, &name); // MsvAvNbDomainName
        av_pair(&mut info, 1, &name); // MsvAvNbComputerName
        av_pair(&mut info, 4, &name); // MsvAvDnsDomainName
        av_pair(&mut info, 3, &name); // MsvAvDnsComputerName
        av_pair(&mut info, 7, &self.filetime.to_le_bytes()); // MsvAvTimestamp
        av_pair(&mut info, 0, &[]); // MsvAvEOL

        let payload_at = 56u32;
        let mut msg = Vec::with_capacity(56 + name.len() + info.len());
        msg.extend_from_slice(SIGNATURE);
        msg.extend_from_slice(&2u32.to_le_bytes());
        msg.extend_from_slice(&(name.len() as u16).to_le_bytes());
        msg.extend_from_slice(&(name.len() as u16).to_le_bytes());
        msg.extend_from_slice(&payload_at.to_le_bytes());
        msg.extend_from_slice(&self.flags.to_le_bytes());
        msg.extend_from_slice(&self.server_challenge);
        msg.extend_from_slice(&[0; 8]);
        msg.extend_from_slice(&(info.len() as u16).to_le_bytes());
        msg.extend_from_slice(&(info.len() as u16).to_le_bytes());
        msg.extend_from_slice(&(payload_at + name.len() as u32).to_le_bytes());
        // Version: 10.0 build 19041, NTLM revision 15.
        msg.extend_from_slice(&[10, 0, 0x61, 0x4A, 0, 0, 0, 15]);
        msg.extend_from_slice(&name);
        msg.extend_from_slice(&info);
        self.challenge = msg.clone();
        Ok(msg)
    }

    /// The user and domain an AUTHENTICATE names (before checking it).
    pub fn claimed(authenticate: &[u8]) -> Result<Identity, NtlmError> {
        if !Self::is_message(authenticate, 3) {
            return Err(NtlmError::Malformed);
        }
        let domain = field(authenticate, 28).ok_or(NtlmError::Malformed)?;
        let user = field(authenticate, 36).ok_or(NtlmError::Malformed)?;
        Ok(Identity { user: from_utf16(user), domain: from_utf16(domain) })
    }

    /// Check an AUTHENTICATE. `nt_hash(user, domain)` gives the NT hash of
    /// the account (None — no such account).
    pub fn authenticate(
        &mut self,
        msg: &[u8],
        mut nt_hash: impl FnMut(&str, &str) -> Option<[u8; 16]>,
    ) -> Result<Identity, NtlmError> {
        let identity = Self::claimed(msg)?;
        if identity.user.is_empty() {
            return Err(NtlmError::UnknownUser);
        }
        let nt = field(msg, 20).ok_or(NtlmError::Malformed)?;
        if nt.len() < 16 + 28 {
            // NTLMv1 (24 bytes) is not accepted.
            return Err(NtlmError::Unsupported);
        }
        let hash = nt_hash(&identity.user, &identity.domain).ok_or(NtlmError::UnknownUser)?;
        let mut who = utf16(&identity.user.to_uppercase());
        who.extend_from_slice(&utf16(&identity.domain));
        let ntowf = hmac_md5(&hash, &[&who]);
        let (proof, blob) = nt.split_at(16);
        let expected = hmac_md5(&ntowf, &[&self.server_challenge, blob]);
        if !constant_eq(&expected, proof) {
            return Err(NtlmError::WrongPassword);
        }
        let session_base = hmac_md5(&ntowf, &[proof]);
        let flags = u32_at(msg, 60).ok_or(NtlmError::Malformed)?;
        let mut exported = session_base;
        if flags & KEY_EXCH != 0 {
            let encrypted = field(msg, 52).ok_or(NtlmError::Malformed)?;
            if encrypted.len() != 16 {
                return Err(NtlmError::Malformed);
            }
            exported.copy_from_slice(encrypted);
            Rc4::new(&session_base).apply(&mut exported);
        }

        // MIC: present when the blob's MsvAvFlags has bit 2.
        if blob_has_mic(blob) && msg.len() >= 88 {
            let mut copy = msg.to_vec();
            let mic: [u8; 16] = msg[72..88].try_into().map_err(|_| NtlmError::Malformed)?;
            copy[72..88].fill(0);
            let computed = hmac_md5(&exported, &[&self.negotiate, &self.challenge, &copy]);
            if !constant_eq(&computed, &mic) {
                return Err(NtlmError::BadMic);
            }
        }

        let derive = |magic: &[u8]| md5(&[&exported, magic]);
        self.keys = Some(Keys {
            client_signing: derive(b"session key to client-to-server signing key magic constant\0"),
            server_signing: derive(b"session key to server-to-client signing key magic constant\0"),
            client_seal: Rc4::new(&derive(b"session key to client-to-server sealing key magic constant\0")),
            server_seal: Rc4::new(&derive(b"session key to server-to-client sealing key magic constant\0")),
            client_seq: 0,
            server_seq: 0,
        });
        Ok(identity)
    }

    /// Seal for the client: `signature(16) || RC4(data)`.
    pub fn seal(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        let keys = self.keys.as_mut()?;
        let seq = keys.server_seq;
        keys.server_seq += 1;
        let mut body = data.to_vec();
        keys.server_seal.apply(&mut body);
        let mac = hmac_md5(&keys.server_signing, &[&seq.to_le_bytes(), data]);
        let mut checksum = [0u8; 8];
        checksum.copy_from_slice(&mac[..8]);
        keys.server_seal.apply(&mut checksum);
        let mut out = Vec::with_capacity(16 + body.len());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&checksum);
        out.extend_from_slice(&seq.to_le_bytes());
        out.extend_from_slice(&body);
        Some(out)
    }

    /// Open what the client sealed; `None` — bad signature.
    pub fn unseal(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        let keys = self.keys.as_mut()?;
        if data.len() < 16 {
            return None;
        }
        let (signature, body) = data.split_at(16);
        let seq = keys.client_seq;
        keys.client_seq += 1;
        let mut plain = body.to_vec();
        keys.client_seal.apply(&mut plain);
        let mac = hmac_md5(&keys.client_signing, &[&seq.to_le_bytes(), &plain]);
        let mut checksum = [0u8; 8];
        checksum.copy_from_slice(&mac[..8]);
        keys.client_seal.apply(&mut checksum);
        if !constant_eq(&checksum, &signature[4..12]) || signature[12..16] != seq.to_le_bytes() {
            return None;
        }
        Some(plain)
    }
}

/// Does the NTLMv2 blob's AV list carry MsvAvFlags with the MIC bit?
fn blob_has_mic(blob: &[u8]) -> bool {
    // blob: RespType, HiRespType, 6 reserved, timestamp 8, challenge 8, 4 reserved, AV pairs.
    let mut at = 28;
    while let (Some(id), Some(len)) = (u16_at(blob, at), u16_at(blob, at + 2)) {
        let len = usize::from(len);
        if id == 0 {
            break;
        }
        if id == 6 && len == 4 {
            return u32_at(blob, at + 4).is_some_and(|flags| flags & 2 != 0);
        }
        at += 4 + len;
    }
    false
}

fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Client side, for tests only: build NEGOTIATE / AUTHENTICATE the way
/// Windows does (NTLMv2, key exchange, MIC), and seal/unseal as a client.
#[cfg(test)]
pub mod test_client {
    use super::*;

    pub struct Client {
        pub negotiate: Vec<u8>,
        pub exported: [u8; 16],
        seal_out: Option<Rc4>,
        seal_in: Option<Rc4>,
        sign_out: [u8; 16],
        sign_in: [u8; 16],
        seq_out: u32,
        seq_in: u32,
    }

    fn put_field(msg: &mut Vec<u8>, payload: &mut Vec<u8>, at: usize, base: usize, data: &[u8]) {
        let offset = (base + payload.len()) as u32;
        msg[at..at + 2].copy_from_slice(&(data.len() as u16).to_le_bytes());
        msg[at + 2..at + 4].copy_from_slice(&(data.len() as u16).to_le_bytes());
        msg[at + 4..at + 8].copy_from_slice(&offset.to_le_bytes());
        payload.extend_from_slice(data);
    }

    impl Client {
        pub fn new() -> Self {
            let flags = NEGOTIATE_UNICODE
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
            let mut negotiate = Vec::new();
            negotiate.extend_from_slice(SIGNATURE);
            negotiate.extend_from_slice(&1u32.to_le_bytes());
            negotiate.extend_from_slice(&flags.to_le_bytes());
            negotiate.extend_from_slice(&[0; 16]);
            negotiate.extend_from_slice(&[10, 0, 0x61, 0x4A, 0, 0, 0, 15]);
            Self {
                negotiate,
                exported: [0x55; 16],
                seal_out: None,
                seal_in: None,
                sign_out: [0; 16],
                sign_in: [0; 16],
                seq_out: 0,
                seq_in: 0,
            }
        }

        pub fn authenticate(&mut self, challenge: &[u8], user: &str, domain: &str, password: &str) -> Vec<u8> {
            let server_challenge = &challenge[24..32];
            let info = field(challenge, 40).unwrap();
            let flags = u32_at(challenge, 20).unwrap();
            let hash = crate::crypto::nt_hash(password);
            let mut who = utf16(&user.to_uppercase());
            who.extend_from_slice(&utf16(domain));
            let ntowf = hmac_md5(&hash, &[&who]);
            let mut blob = vec![1u8, 1, 0, 0, 0, 0, 0, 0];
            blob.extend_from_slice(&0x01d9_0000_0000_0000u64.to_le_bytes());
            blob.extend_from_slice(&[7; 8]);
            blob.extend_from_slice(&[0; 4]);
            // AV pairs of the server without EOL, plus MsvAvFlags = MIC, plus EOL.
            let mut at = 0;
            while u16_at(info, at).unwrap() != 0 {
                let len = usize::from(u16_at(info, at + 2).unwrap());
                blob.extend_from_slice(&info[at..at + 4 + len]);
                at += 4 + len;
            }
            av_pair(&mut blob, 6, &2u32.to_le_bytes());
            av_pair(&mut blob, 0, &[]);
            blob.extend_from_slice(&[0; 4]);
            let proof = hmac_md5(&ntowf, &[server_challenge, &blob]);
            let session_base = hmac_md5(&ntowf, &[&proof]);
            let mut encrypted = self.exported;
            Rc4::new(&session_base).apply(&mut encrypted);
            let mut nt = proof.to_vec();
            nt.extend_from_slice(&blob);

            let mut msg = vec![0u8; 88];
            msg[..8].copy_from_slice(SIGNATURE);
            msg[8..12].copy_from_slice(&3u32.to_le_bytes());
            let mut payload = Vec::new();
            put_field(&mut msg, &mut payload, 12, 88, &[0; 24]);
            put_field(&mut msg, &mut payload, 20, 88, &nt);
            put_field(&mut msg, &mut payload, 28, 88, &utf16(domain));
            put_field(&mut msg, &mut payload, 36, 88, &utf16(user));
            put_field(&mut msg, &mut payload, 44, 88, &utf16("TESTPC"));
            put_field(&mut msg, &mut payload, 52, 88, &encrypted);
            msg[60..64].copy_from_slice(&flags.to_le_bytes());
            msg[64..72].copy_from_slice(&[10, 0, 0x61, 0x4A, 0, 0, 0, 15]);
            msg.extend_from_slice(&payload);
            let mic = hmac_md5(&self.exported, &[&self.negotiate, challenge, &msg]);
            msg[72..88].copy_from_slice(&mic);

            let derive = |magic: &[u8]| md5(&[&self.exported, magic]);
            self.sign_out = derive(b"session key to client-to-server signing key magic constant\0");
            self.sign_in = derive(b"session key to server-to-client signing key magic constant\0");
            self.seal_out = Some(Rc4::new(&derive(b"session key to client-to-server sealing key magic constant\0")));
            self.seal_in = Some(Rc4::new(&derive(b"session key to server-to-client sealing key magic constant\0")));
            msg
        }

        pub fn seal(&mut self, data: &[u8]) -> Vec<u8> {
            let seq = self.seq_out;
            self.seq_out += 1;
            let rc4 = self.seal_out.as_mut().unwrap();
            let mut body = data.to_vec();
            rc4.apply(&mut body);
            let mac = hmac_md5(&self.sign_out, &[&seq.to_le_bytes(), data]);
            let mut checksum = [0u8; 8];
            checksum.copy_from_slice(&mac[..8]);
            rc4.apply(&mut checksum);
            let mut out = 1u32.to_le_bytes().to_vec();
            out.extend_from_slice(&checksum);
            out.extend_from_slice(&seq.to_le_bytes());
            out.extend_from_slice(&body);
            out
        }

        pub fn unseal(&mut self, data: &[u8]) -> Vec<u8> {
            let seq = self.seq_in;
            self.seq_in += 1;
            let rc4 = self.seal_in.as_mut().unwrap();
            let mut plain = data[16..].to_vec();
            rc4.apply(&mut plain);
            let mac = hmac_md5(&self.sign_in, &[&seq.to_le_bytes(), &plain]);
            let mut checksum = [0u8; 8];
            checksum.copy_from_slice(&mac[..8]);
            rc4.apply(&mut checksum);
            assert_eq!(&checksum, &data[4..12], "server signature");
            plain
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_client::Client;
    use super::*;

    #[test]
    fn logon_and_seal_round_trip() {
        let mut server = NtlmServer::new([1, 2, 3, 4, 5, 6, 7, 8], 0x01d9_1234_5678_9abc, "FOSSAI");
        let mut client = Client::new();
        let challenge = server.challenge(&client.negotiate).unwrap();
        let auth = client.authenticate(&challenge, "roman", "FOSSAI", "Пароль1");
        let lookup = |user: &str, _: &str| (user == "roman").then(|| crate::crypto::nt_hash("Пароль1"));
        let who = server.authenticate(&auth, lookup).unwrap();
        assert_eq!(who.user, "roman");
        let sealed = client.seal(b"public key");
        assert_eq!(server.unseal(&sealed).unwrap(), b"public key");
        let back = server.seal(b"answer").unwrap();
        assert_eq!(client.unseal(&back), b"answer");
        let sealed = client.seal(b"second");
        assert_eq!(server.unseal(&sealed).unwrap(), b"second");
    }

    #[test]
    fn wrong_password_is_refused() {
        let mut server = NtlmServer::new([9; 8], 1, "FOSSAI");
        let mut client = Client::new();
        let challenge = server.challenge(&client.negotiate).unwrap();
        let auth = client.authenticate(&challenge, "roman", "", "wrong");
        let lookup = |_: &str, _: &str| Some(crate::crypto::nt_hash("right"));
        assert_eq!(server.authenticate(&auth, lookup).unwrap_err(), NtlmError::WrongPassword);
    }
}
