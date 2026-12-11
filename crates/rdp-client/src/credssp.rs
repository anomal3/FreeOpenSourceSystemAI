//! CredSSP v6 client (MS-CSSP) with SPNEGO around NTLMv2 (MS-SPNG).
//!
//! Windows takes the `Negotiate` package: the first token is a GSS-API
//! `NegTokenInit` naming NTLMSSP, the answers are `NegTokenResp`. Our own
//! `rdpd` (and older servers) want raw NTLM in `negoTokens`; the program
//! retries with [`Wrap::Raw`] when the first answer is not CredSSP at all.
//!
//! ```text
//!   → TSRequest { negoTokens: NegTokenInit(NEGOTIATE) }
//!   ← TSRequest { negoTokens: NegTokenResp(CHALLENGE) }
//!   → TSRequest { negoTokens: NegTokenResp(AUTHENTICATE),
//!                 pubKeyAuth: seal(SHA256("…Client-To-Server…" ‖ nonce ‖ key)),
//!                 clientNonce }
//!   ← TSRequest { pubKeyAuth: seal(SHA256("…Server-To-Client…" ‖ nonce ‖ key)) }
//!   → TSRequest { authInfo: seal(TSCredentials(domain, user, password)) }
//! ```

use alloc::vec::Vec;

use rdp::crypto::utf16;
use rdp::der;

use crate::ntlm::{NtlmClient, NtlmError};

const VERSION: u64 = 6;

/// 1.3.6.1.5.5.2 — SPNEGO.
const SPNEGO_OID: &[u8] = &[0x2B, 0x06, 0x01, 0x05, 0x05, 0x02];
/// 1.3.6.1.4.1.311.2.2.10 — NTLMSSP.
const NTLM_OID: &[u8] = &[0x2B, 0x06, 0x01, 0x04, 0x01, 0x82, 0x37, 0x02, 0x02, 0x0A];

/// How NTLM tokens travel in `negoTokens`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrap {
    /// SPNEGO (`Negotiate`), as mstsc sends them — what Windows wants.
    Spnego,
    /// Raw NTLMSSP messages (FreeRDP 2, our `rdpd`).
    Raw,
}

/// Why NLA did not pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CredSspError {
    /// The server answered with an NTSTATUS (`errorCode`, CredSSP 3+).
    Status(u32),
    /// SPNEGO said `reject`.
    Rejected,
    /// The server's answer to `pubKeyAuth` is for another key — someone
    /// sits between us and the server, or the server is not who it says.
    KeyMismatch,
    /// Not CredSSP, or not what CredSSP says comes now.
    Protocol(&'static str),
    Ntlm(NtlmError),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Challenge,
    PubKey,
    Done,
}

pub struct CredSspClient {
    ntlm: NtlmClient,
    wrap: Wrap,
    state: State,
    /// `subjectPublicKey` of the server's TLS certificate.
    public_key: Vec<u8>,
    nonce: [u8; 32],
    server_version: u64,
    user: alloc::string::String,
    domain: alloc::string::String,
    password: alloc::string::String,
}

/// Length of the complete DER element at the start of `data`; `None` —
/// not all of it is here yet.
#[must_use]
pub fn complete(data: &[u8]) -> Option<usize> {
    if data.len() < 2 {
        return None;
    }
    let first = data[1];
    let (len, head) = if first < 0x80 {
        (usize::from(first), 2)
    } else {
        let count = usize::from(first & 0x7F);
        if count == 0 || count > 4 || data.len() < 2 + count {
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

#[derive(Default)]
struct Request<'a> {
    version: u64,
    token: Option<&'a [u8]>,
    pub_key_auth: Option<&'a [u8]>,
    error: Option<u32>,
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
            0xA0 => request.version = der::uint(inner.content).unwrap_or(0),
            0xA1 => {
                let first = der::items(inner.content).next()?;
                let (token_ctx, _) = der::read(first.content)?;
                let (token, _) = der::read(token_ctx.content)?;
                request.token = Some(token.content);
            }
            0xA3 => request.pub_key_auth = Some(inner.content),
            0xA4 => {
                // An NTSTATUS, often encoded as a negative INTEGER.
                let bytes = inner.content;
                let tail = &bytes[bytes.len().saturating_sub(4)..];
                let mut value = 0u32;
                for &b in tail {
                    value = (value << 8) | u32::from(b);
                }
                request.error = Some(value);
            }
            _ => {}
        }
    }
    Some(request)
}

fn build(token: Option<&[u8]>, auth_info: Option<&[u8]>, pub_key_auth: Option<&[u8]>, nonce: Option<&[u8]>) -> Vec<u8> {
    let mut parts: Vec<Vec<u8>> = alloc::vec![der::ctx(0, &der::int(VERSION))];
    if let Some(token) = token {
        parts.push(der::ctx(1, &der::seq(&[&der::seq(&[&der::ctx(0, &der::octets(token))])])));
    }
    if let Some(auth) = auth_info {
        parts.push(der::ctx(2, &der::octets(auth)));
    }
    if let Some(key) = pub_key_auth {
        parts.push(der::ctx(3, &der::octets(key)));
    }
    if let Some(nonce) = nonce {
        parts.push(der::ctx(5, &der::octets(nonce)));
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

/// `MechTypeList` naming NTLMSSP only.
fn mech_types() -> Vec<u8> {
    der::seq(&[&der::tlv(&[0x06], NTLM_OID)])
}

fn neg_token_init(token: &[u8]) -> Vec<u8> {
    let init = der::seq(&[&der::ctx(0, &mech_types()), &der::ctx(2, &der::octets(token))]);
    let body = [der::tlv(&[0x06], SPNEGO_OID), der::ctx(0, &init)].concat();
    der::tlv(&[0x60], &body)
}

fn neg_token_resp(token: &[u8]) -> Vec<u8> {
    der::ctx(1, &der::seq(&[&der::ctx(2, &der::octets(token))]))
}

/// What a `NegTokenResp` carries.
#[derive(Default)]
struct Resp<'a> {
    state: Option<u64>,
    token: Option<&'a [u8]>,
    mic: Option<&'a [u8]>,
}

fn parse_resp(data: &[u8]) -> Option<Resp<'_>> {
    let (outer, _) = der::read(data)?;
    if outer.tag != 0xA1 {
        return None;
    }
    let (sequence, _) = der::read(outer.content)?;
    let mut resp = Resp::default();
    for item in der::items(sequence.content) {
        let (inner, _) = der::read(item.content)?;
        match item.tag {
            0xA0 => resp.state = der::uint(inner.content),
            0xA2 => resp.token = Some(inner.content),
            0xA3 => resp.mic = Some(inner.content),
            _ => {}
        }
    }
    Some(resp)
}

impl CredSspClient {
    /// `public_key` — `subjectPublicKey` of the server's certificate;
    /// `nonce` — 32 fresh random bytes.
    #[must_use]
    pub fn new(ntlm: NtlmClient, wrap: Wrap, public_key: Vec<u8>, nonce: [u8; 32], user: &str, domain: &str, password: &str) -> Self {
        Self {
            ntlm,
            wrap,
            state: State::Challenge,
            public_key,
            nonce,
            server_version: 0,
            user: user.into(),
            domain: domain.into(),
            password: password.into(),
        }
    }

    /// The first TSRequest.
    pub fn start(&mut self) -> Vec<u8> {
        let negotiate = self.ntlm.negotiate();
        let token = match self.wrap {
            Wrap::Spnego => neg_token_init(&negotiate),
            Wrap::Raw => negotiate,
        };
        build(Some(&token), None, None, None)
    }

    #[must_use]
    pub fn is_done(&self) -> bool {
        self.state == State::Done
    }

    /// One whole TSRequest of the server; `Some(bytes)` — send them.
    pub fn feed(&mut self, data: &[u8]) -> Result<Option<Vec<u8>>, CredSspError> {
        let request = parse(data).ok_or(CredSspError::Protocol("not a TSRequest"))?;
        if let Some(code) = request.error {
            return Err(CredSspError::Status(code));
        }
        if request.version != 0 {
            self.server_version = request.version;
        }
        match self.state {
            State::Challenge => {
                let token = request.token.ok_or(CredSspError::Protocol("no CHALLENGE"))?;
                let challenge = if token.starts_with(b"NTLMSSP\0") {
                    self.wrap = Wrap::Raw;
                    token
                } else {
                    let resp = parse_resp(token).ok_or(CredSspError::Protocol("not SPNEGO"))?;
                    if resp.state == Some(2) {
                        return Err(CredSspError::Rejected);
                    }
                    resp.token.ok_or(CredSspError::Protocol("SPNEGO without the NTLM token"))?
                };
                let authenticate = self.ntlm.authenticate(challenge).map_err(CredSspError::Ntlm)?;
                let token = match self.wrap {
                    Wrap::Spnego => neg_token_resp(&authenticate),
                    Wrap::Raw => authenticate,
                };
                let modern = self.server_version >= 5;
                let proof = if modern {
                    binding(b"CredSSP Client-To-Server Binding Hash\0", &self.nonce, &self.public_key).to_vec()
                } else {
                    self.public_key.clone()
                };
                let sealed = self.ntlm.seal(&proof);
                self.state = State::PubKey;
                let nonce = self.nonce;
                Ok(Some(build(Some(&token), None, Some(&sealed), modern.then_some(&nonce[..]))))
            }
            State::PubKey => {
                if let Some(token) = request.token {
                    if let Some(resp) = parse_resp(token) {
                        if resp.state == Some(2) {
                            return Err(CredSspError::Rejected);
                        }
                        if let Some(mic) = resp.mic {
                            // The server signs the mechanism list we offered.
                            if !self.ntlm.verify_mic(&mech_types(), mic) {
                                return Err(CredSspError::Protocol("mechListMIC of the server does not match"));
                            }
                        }
                    }
                }
                let sealed = request.pub_key_auth.ok_or(CredSspError::Protocol("no pubKeyAuth"))?;
                let plain = self.ntlm.unseal(sealed).ok_or(CredSspError::KeyMismatch)?;
                let expected = if self.server_version >= 5 {
                    binding(b"CredSSP Server-To-Client Binding Hash\0", &self.nonce, &self.public_key).to_vec()
                } else {
                    let mut key = self.public_key.clone();
                    if let Some(first) = key.first_mut() {
                        *first = first.wrapping_add(1);
                    }
                    key
                };
                if plain != expected {
                    return Err(CredSspError::KeyMismatch);
                }
                let creds = der::seq(&[
                    &der::ctx(0, &der::octets(&utf16(&self.domain))),
                    &der::ctx(1, &der::octets(&utf16(&self.user))),
                    &der::ctx(2, &der::octets(&utf16(&self.password))),
                ]);
                let ts_credentials = der::seq(&[&der::ctx(0, &der::int(1)), &der::ctx(1, &der::octets(&creds))]);
                let sealed = self.ntlm.seal(&ts_credentials);
                self.state = State::Done;
                Ok(Some(build(None, Some(&sealed), None, None)))
            }
            State::Done => Err(CredSspError::Protocol("TSRequest after the end")),
        }
    }
}

/// NTSTATUS of a refused logon in words.
#[must_use]
pub fn status_text(code: u32) -> &'static str {
    match code {
        0xC000_006D => "Неверное имя пользователя или пароль.",
        0xC000_006A => "Неверный пароль.",
        0xC000_0064 => "Такой учётной записи на удалённом компьютере нет.",
        0xC000_0071 => "Срок действия пароля истёк. Смените пароль на удалённом компьютере.",
        0xC000_0224 => "Пароль нужно сменить при следующем входе. Смените его на удалённом компьютере.",
        0xC000_0072 => "Учётная запись отключена.",
        0xC000_0234 => "Учётная запись заблокирована из-за неудачных попыток входа.",
        0xC000_0193 => "Срок действия учётной записи истёк.",
        0xC000_006E => "Вход этой учётной записи ограничен (например, пустой пароль по сети запрещён).",
        0xC000_015B => "У пользователя нет права входа через удалённый рабочий стол (группа «Пользователи удалённого рабочего стола»).",
        0xC000_006F => "Вход в это время запрещён для учётной записи.",
        0xC000_0070 => "Вход с этого компьютера запрещён для учётной записи.",
        0xC000_0133 => "Часы клиента и сервера расходятся слишком сильно.",
        0xC000_00BB => "Сервер не поддерживает этот способ проверки подлинности.",
        _ => "Сервер отказал во входе.",
    }
}
