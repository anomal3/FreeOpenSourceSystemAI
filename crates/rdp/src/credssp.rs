//! CredSSP (MS-CSSP), the server: Network Level Authentication of RDP.
//!
//! ```text
//!   client                                   server
//!   TSRequest{negoTokens: NEGOTIATE}   ->
//!                                      <-    TSRequest{negoTokens: CHALLENGE}
//!   TSRequest{AUTHENTICATE, pubKeyAuth,
//!             clientNonce}             ->    check NTLMv2 and the binding to
//!                                            our TLS key
//!                                      <-    TSRequest{pubKeyAuth}
//!   TSRequest{authInfo: TSCredentials} ->    user, domain, password
//! ```
//!
//! The binding (pubKeyAuth) proves the client talks NTLM to the same machine
//! whose TLS certificate it accepted: SHA-256 of a fixed label, the client's
//! nonce and our public key (versions 5+), or the sealed key itself (2-4).

use alloc::string::String;
use alloc::vec::Vec;

use crate::crypto::from_utf16;
use crate::der;
use crate::ntlm::{Identity, NtlmError, NtlmServer};

/// Our TSRequest version.
const VERSION: u64 = 6;

/// STATUS_LOGON_FAILURE.
const LOGON_FAILURE: u64 = 0xC000_006D;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Negotiate,
    Authenticate,
    Credentials,
    Done,
}

/// What came out of one TSRequest.
#[derive(Debug)]
pub enum Outcome {
    /// Send these bytes and wait for the next TSRequest.
    Reply(Vec<u8>),
    /// NLA passed: the user, domain and password the client delegated.
    Done { identity: Identity, password: String },
    /// Logon refused: send `reply` (an errorCode TSRequest, may be empty)
    /// and close.
    Refused { reply: Vec<u8>, reason: NtlmError, identity: Identity },
    /// The client sent something that is not CredSSP.
    Broken(&'static str),
}

pub struct CredSsp {
    ntlm: NtlmServer,
    state: State,
    client_version: u64,
    public_key: Vec<u8>,
    identity: Identity,
}

/// Length of a complete DER element at the start of `data` (a TSRequest),
/// `None` — not all here yet.
#[must_use]
pub fn complete(data: &[u8]) -> Option<usize> {
    if data.first() != Some(&0x30) || data.len() < 2 {
        return None;
    }
    let first = data[1];
    let (len, head) = if first < 0x80 {
        (usize::from(first), 2)
    } else {
        let count = usize::from(first & 0x7F);
        if data.len() < 2 + count || count > 4 {
            return None;
        }
        let mut len = 0usize;
        for &b in &data[2..2 + count] {
            len = (len << 8) | usize::from(b);
        }
        (len, 2 + count)
    };
    (data.len() >= head + len).then_some(head + len)
}

/// Fields of a TSRequest we read.
#[derive(Default)]
struct Request<'a> {
    version: u64,
    nego_token: Option<&'a [u8]>,
    auth_info: Option<&'a [u8]>,
    pub_key_auth: Option<&'a [u8]>,
    client_nonce: Option<&'a [u8]>,
}

fn parse(data: &[u8]) -> Option<Request<'_>> {
    let (outer, _) = der::read(data)?;
    if outer.tag != 0x30 {
        return None;
    }
    let mut request = Request::default();
    for item in der::items(outer.content) {
        let (inner, _) = der::read(item.content)?;
        match item.tag {
            0xA0 => request.version = der::uint(inner.content)?,
            0xA1 => {
                // NegoData: SEQUENCE OF SEQUENCE { [0] OCTET STRING }
                let first = der::items(inner.content).next()?;
                let (token_ctx, _) = der::read(first.content)?;
                let (token, _) = der::read(token_ctx.content)?;
                request.nego_token = Some(token.content);
            }
            0xA2 => request.auth_info = Some(inner.content),
            0xA3 => request.pub_key_auth = Some(inner.content),
            0xA5 => request.client_nonce = Some(inner.content),
            _ => {}
        }
    }
    Some(request)
}

fn build(nego_token: Option<&[u8]>, pub_key_auth: Option<&[u8]>, error: Option<u64>) -> Vec<u8> {
    let mut parts: Vec<Vec<u8>> = alloc::vec![der::ctx(0, &der::int(VERSION))];
    if let Some(token) = nego_token {
        let nego = der::seq(&[&der::seq(&[&der::ctx(0, &der::octets(token))])]);
        parts.push(der::ctx(1, &nego));
    }
    if let Some(auth) = pub_key_auth {
        parts.push(der::ctx(3, &der::octets(auth)));
    }
    if let Some(code) = error {
        parts.push(der::ctx(4, &der::int(code)));
    }
    let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    der::seq(&refs)
}

fn binding(label: &[u8], nonce: &[u8], key: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(label);
    hash.update(nonce);
    hash.update(key);
    hash.finalize().into()
}

impl CredSsp {
    /// `public_key` — the subjectPublicKey of our TLS certificate (the bits
    /// of the BIT STRING, without the unused-bits byte).
    #[must_use]
    pub fn new(public_key: Vec<u8>, server_challenge: [u8; 8], filetime: u64, target: &str) -> Self {
        Self {
            ntlm: NtlmServer::new(server_challenge, filetime, target),
            state: State::Negotiate,
            client_version: 0,
            public_key,
            identity: Identity::default(),
        }
    }

    /// The user the client named in AUTHENTICATE (for the log).
    #[must_use]
    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    /// Take one complete TSRequest.
    pub fn feed(&mut self, data: &[u8], nt_hash: impl FnMut(&str, &str) -> Option<[u8; 16]>) -> Outcome {
        let Some(request) = parse(data) else {
            return Outcome::Broken("not a TSRequest");
        };
        self.client_version = request.version;
        match self.state {
            State::Negotiate => {
                let Some(token) = request.nego_token else {
                    return Outcome::Broken("first TSRequest without a token");
                };
                if !NtlmServer::is_message(token, 1) {
                    return Outcome::Broken("the client offers no raw NTLM (SPNEGO/Kerberos?)");
                }
                match self.ntlm.challenge(token) {
                    Ok(challenge) => {
                        self.state = State::Authenticate;
                        Outcome::Reply(build(Some(&challenge), None, None))
                    }
                    Err(_) => Outcome::Broken("NTLM NEGOTIATE without extended session security"),
                }
            }
            State::Authenticate => {
                let Some(token) = request.nego_token else {
                    return Outcome::Broken("no AUTHENTICATE");
                };
                if let Ok(claimed) = NtlmServer::claimed(token) {
                    self.identity = claimed;
                }
                if let Err(reason) = self.ntlm.authenticate(token, nt_hash) {
                    return self.refuse(reason);
                }
                let Some(sealed) = request.pub_key_auth else {
                    return Outcome::Broken("no pubKeyAuth");
                };
                let Some(plain) = self.ntlm.unseal(sealed) else {
                    return Outcome::Broken("pubKeyAuth does not open");
                };
                let answer = if request.version >= 5 {
                    let Some(nonce) = request.client_nonce else {
                        return Outcome::Broken("version 5+ without clientNonce");
                    };
                    let expected = binding(b"CredSSP Client-To-Server Binding Hash\0", nonce, &self.public_key);
                    if plain != expected {
                        return Outcome::Broken("pubKeyAuth is for another key (TLS interception?)");
                    }
                    binding(b"CredSSP Server-To-Client Binding Hash\0", nonce, &self.public_key).to_vec()
                } else {
                    if plain != self.public_key {
                        return Outcome::Broken("pubKeyAuth is for another key (TLS interception?)");
                    }
                    let mut key = self.public_key.clone();
                    key[0] = key[0].wrapping_add(1);
                    key
                };
                let Some(sealed) = self.ntlm.seal(&answer) else {
                    return Outcome::Broken("no session key");
                };
                self.state = State::Credentials;
                Outcome::Reply(build(None, Some(&sealed), None))
            }
            State::Credentials => {
                let Some(sealed) = request.auth_info else {
                    return Outcome::Broken("no authInfo");
                };
                let Some(plain) = self.ntlm.unseal(sealed) else {
                    return Outcome::Broken("authInfo does not open");
                };
                let Some((user, domain, password)) = credentials(&plain) else {
                    return Outcome::Broken("authInfo is not password credentials (smart card?)");
                };
                self.state = State::Done;
                let identity = Identity {
                    user: if user.is_empty() { self.identity.user.clone() } else { user },
                    domain,
                };
                Outcome::Done { identity, password }
            }
            State::Done => Outcome::Broken("TSRequest after the end"),
        }
    }

    fn refuse(&mut self, reason: NtlmError) -> Outcome {
        self.state = State::Done;
        let reply = if self.client_version >= 3 { build(None, None, Some(LOGON_FAILURE)) } else { Vec::new() };
        Outcome::Refused { reply, reason, identity: self.identity.clone() }
    }
}

/// TSCredentials { credType [0] 1, credentials [1] TSPasswordCreds }.
fn credentials(data: &[u8]) -> Option<(String, String, String)> {
    let (outer, _) = der::read(data)?;
    let mut kind = 0;
    let mut creds = None;
    for item in der::items(outer.content) {
        let (inner, _) = der::read(item.content)?;
        match item.tag {
            0xA0 => kind = der::uint(inner.content)?,
            0xA1 => creds = Some(inner.content),
            _ => {}
        }
    }
    if kind != 1 {
        return None;
    }
    let (password_creds, _) = der::read(creds?)?;
    let mut fields = [String::new(), String::new(), String::new()];
    for item in der::items(password_creds.content) {
        let (inner, _) = der::read(item.content)?;
        let index = usize::from(item.tag.wrapping_sub(0xA0));
        if index < 3 {
            fields[index] = from_utf16(inner.content);
        }
    }
    let [domain, user, password] = fields;
    Some((user, domain, password))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::utf16;
    use crate::ntlm::test_client::Client;

    fn request(version: u64, token: Option<&[u8]>, pub_key_auth: Option<&[u8]>, auth_info: Option<&[u8]>, nonce: Option<&[u8]>) -> Vec<u8> {
        let mut parts: Vec<Vec<u8>> = alloc::vec![der::ctx(0, &der::int(version))];
        if let Some(token) = token {
            parts.push(der::ctx(1, &der::seq(&[&der::seq(&[&der::ctx(0, &der::octets(token))])])));
        }
        if let Some(auth) = auth_info {
            parts.push(der::ctx(2, &der::octets(auth)));
        }
        if let Some(p) = pub_key_auth {
            parts.push(der::ctx(3, &der::octets(p)));
        }
        if let Some(n) = nonce {
            parts.push(der::ctx(5, &der::octets(n)));
        }
        let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        der::seq(&refs)
    }

    fn token_of(reply: &[u8]) -> Vec<u8> {
        parse(reply).unwrap().nego_token.unwrap().to_vec()
    }

    #[test]
    fn nla_version_6() {
        let key = alloc::vec![4u8; 65];
        let mut server = CredSsp::new(key.clone(), [3; 8], 77, "FOSSAI");
        let lookup = |user: &str, _: &str| (user == "roman").then(|| crate::crypto::nt_hash("secret"));
        let mut client = Client::new();
        let Outcome::Reply(reply) = server.feed(&request(6, Some(&client.negotiate.clone()), None, None, None), lookup) else {
            panic!("no challenge")
        };
        assert!(complete(&reply) == Some(reply.len()));
        let challenge = token_of(&reply);
        let auth = client.authenticate(&challenge, "roman", "", "secret");
        let nonce = [9u8; 32];
        let hash = binding(b"CredSSP Client-To-Server Binding Hash\0", &nonce, &key);
        let sealed = client.seal(&hash);
        let Outcome::Reply(reply) = server.feed(&request(6, Some(&auth), Some(&sealed), None, Some(&nonce)), lookup) else {
            panic!("no pubKeyAuth")
        };
        let answer = client.unseal(parse(&reply).unwrap().pub_key_auth.unwrap());
        assert_eq!(answer, binding(b"CredSSP Server-To-Client Binding Hash\0", &nonce, &key));
        let creds = der::seq(&[
            &der::ctx(0, &der::octets(&utf16(""))),
            &der::ctx(1, &der::octets(&utf16("roman"))),
            &der::ctx(2, &der::octets(&utf16("secret"))),
        ]);
        let ts = der::seq(&[&der::ctx(0, &der::int(1)), &der::ctx(1, &der::octets(&creds))]);
        let sealed = client.seal(&ts);
        match server.feed(&request(6, None, None, Some(&sealed), None), lookup) {
            Outcome::Done { identity, password } => {
                assert_eq!(identity.user, "roman");
                assert_eq!(password, "secret");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn wrong_password_gets_logon_failure() {
        let mut server = CredSsp::new(alloc::vec![4u8; 65], [3; 8], 77, "FOSSAI");
        let lookup = |_: &str, _: &str| Some(crate::crypto::nt_hash("secret"));
        let mut client = Client::new();
        let Outcome::Reply(reply) = server.feed(&request(6, Some(&client.negotiate.clone()), None, None, None), lookup) else {
            panic!()
        };
        let auth = client.authenticate(&token_of(&reply), "roman", "", "nope");
        match server.feed(&request(6, Some(&auth), Some(&[0; 48]), None, Some(&[1; 32])), lookup) {
            Outcome::Refused { reply, reason, .. } => {
                assert_eq!(reason, NtlmError::WrongPassword);
                assert!(!reply.is_empty());
            }
            other => panic!("{other:?}"),
        }
    }
}
