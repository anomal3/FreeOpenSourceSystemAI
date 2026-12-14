//! The connection: from the X.224 request to an active session, then the
//! session itself — updates in, input out, channels both ways.
//!
//! ```text
//!   X.224 CR/CC  →  TLS  →  [certificate: ask the person]  →  [CredSSP]
//!   →  MCS Connect (GCC)  →  Erect Domain, Attach User, Channel Joins
//!   →  Client Info  →  licensing  →  Demand/Confirm Active
//!   →  Synchronize, Control, Font List  →  active
//! ```
//!
//! No I/O: [`Client::feed`] takes the socket's bytes, [`Client::take_outgoing`]
//! gives what to write, [`Client::take_events`] says what happened.

use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use alloc::format;

use crate::certinfo;
use crate::cliprdr::{self, Clipboard};
use crate::codec;
use crate::dvc::{self, Reassembly, ServerPdu};
use crate::gfx::{self, Gfx};
use crate::licensing;
use crate::credssp::{self, CredSspClient, CredSspError, Wrap};
use crate::ntlm::NtlmClient;
use crate::pdu::{self, ChannelDef, Frame, Input, Mcs, Rd};
use crate::pointer::{self, Shape};
use crate::rdpdr;
use crate::rdpsnd::{self, Sound};
use crate::tls::TlsClient;

/// Which security the client asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Security {
    /// TLS and NLA offered, the server picks (mstsc's default).
    Auto,
    /// TLS only: the logon screen of the remote computer asks.
    Tls,
    /// NLA only.
    Nla,
}

/// How to connect.
#[derive(Clone, Debug)]
pub struct Config {
    /// Host as typed (without the port): SNI and `TERMSRV/host`.
    pub host: String,
    pub user: String,
    pub domain: String,
    pub password: String,
    pub width: u16,
    pub height: u16,
    /// 32, 24, 16 or 15.
    pub bpp: u16,
    /// 0x0419 Russian, 0x0409 US.
    pub keyboard_layout: u32,
    pub client_name: String,
    pub security: Security,
    pub wrap: Wrap,
    /// Play the remote computer's sound here.
    pub sound: bool,
    pub clipboard: bool,
    /// PERF_* flags of Client Info.
    pub performance: u32,
    /// Minutes west of UTC.
    pub bias: i32,
    /// Offer the graphics pipeline (13.12; `false` — bitmap updates only,
    /// as before).
    pub gfx: bool,
    /// Hand the first this many messages of the graphics pipeline (as they
    /// came, before ZGFX) to the program as [`Event::GfxDump`] (14.12, for
    /// turning a real server's traffic into tests).
    pub gfx_dump: u32,
    /// Now as FILETIME (NTLM).
    pub filetime: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            host: String::new(),
            user: String::new(),
            domain: String::new(),
            password: String::new(),
            width: 1024,
            height: 768,
            bpp: 32,
            keyboard_layout: 0x0419,
            client_name: String::from("FOSSAI"),
            security: Security::Auto,
            wrap: Wrap::Spnego,
            sound: true,
            clipboard: true,
            performance: 0x80,
            bias: -180,
            gfx: true,
            gfx_dump: 0,
            filetime: 0,
        }
    }
}

/// Why the connection ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Closed {
    /// The person ended it.
    ByUser,
    /// NLA refused the credentials; the text says why.
    LogonFailed(String),
    /// The server sent no CredSSP at all for SPNEGO: try again with raw NTLM.
    RetryRawNtlm,
    /// The server closed the socket before answering the connection
    /// request (busy, or still starting): worth one more try.
    Unanswered(String),
    /// The certificate was not accepted.
    CertificateRefused,
    /// Anything else, in words for the person.
    Error(String),
    /// The server ended the session (Set Error Info) or closed the socket.
    ByServer(String),
}

/// What happened.
#[derive(Debug)]
pub enum Event {
    /// A line for the log.
    Log(String),
    /// TLS is up: show the certificate, then [`Client::trust_certificate`].
    Certificate(Vec<u8>),
    /// The session is active at this size and depth (again after a
    /// reactivation).
    Connected { width: u16, height: u16, bpp: u16 },
    /// A rectangle of [`Client::frame`] changed.
    Update { x: u16, y: u16, w: u16, h: u16 },
    /// The server's cursor: a shape, `None` — hidden.
    Pointer(Option<Shape>),
    /// The server's default (system) arrow.
    PointerDefault,
    PointerPosition { x: u16, y: u16 },
    /// Text copied on the remote computer.
    ClipboardText(String),
    /// The server asks for our clipboard text: [`Client::clipboard_answer`].
    ClipboardWanted,
    /// Audio to play: 48 kHz stereo S16LE.
    Audio(Vec<u8>),
    /// The remote computer asked for a beep.
    Beep,
    /// The person logged on at the remote computer.
    LoggedOn,
    /// A frame of the graphics pipeline was decoded (its changes came as
    /// [`Event::Update`]s before this); `server_ms` — the server's time of
    /// day at its Start Frame.
    GfxFrame { server_ms: u32 },
    /// A whole message of the graphics pipeline as the server sent it
    /// (`index` from 0, see [`Config::gfx_dump`]).
    GfxDump { index: u32, data: Vec<u8> },
    Closed(Closed),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Negotiate,
    Tls,
    Certificate,
    CredSsp,
    McsConnect,
    Attach,
    Join,
    Licensing,
    Capabilities,
    Active,
    Done,
}

/// A static channel we asked for and the server gave.
#[derive(Clone, Debug)]
struct Channel {
    name: &'static str,
    id: u16,
    /// CHANNEL_DEF options the client declared (14.12: SHOW_PROTOCOL decides
    /// the chunk flag).
    options: u32,
    /// Message being put together from chunks.
    pending: Vec<u8>,
}

/// Entropy for keys and nonces, handed in by the program.
struct Pool {
    bytes: Vec<u8>,
}

impl Pool {
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let mut out = [0u8; N];
        for slot in &mut out {
            *slot = self.bytes.pop().unwrap_or(0x5A);
        }
        out
    }
}

pub struct Client {
    config: Config,
    stage: Stage,
    pool: Pool,
    /// Keys of the licensing exchange (servers that ask for a license).
    license: Option<licensing::Keys>,
    raw: Vec<u8>,
    out: Vec<u8>,
    tls: Option<Box<TlsClient>>,
    plain: Vec<u8>,
    credssp: Option<CredSspClient>,
    selected: u32,
    events: Vec<Event>,
    user_id: u16,
    io_channel: u16,
    msg_channel: u16,
    channels: Vec<Channel>,
    joins: Vec<u16>,
    share_id: u32,
    caps: pdu::ServerCaps,
    width: u16,
    height: u16,
    bpp: u16,
    frame: Vec<u32>,
    palette: [u32; 256],
    fragment: Vec<u8>,
    pointers: Vec<Option<Shape>>,
    clipboard: Clipboard,
    sound: Sound,
    error_info: u32,
    nla_answered: bool,
    /// Mouse position last sent (for wheel events).
    mouse: (u16, u16),
    /// The graphics pipeline: its dynamic channel id and state.
    gfx_channel: Option<u32>,
    gfx_parts: Reassembly,
    gfx: Option<Box<Gfx>>,
    gfx_dumped: u32,
    /// Kinds of server PDUs already logged once (14.12 diagnostics: what a
    /// server sends when the picture stays black).
    seen_kinds: Vec<u32>,
}

/// How the graphics pipeline fares (for the program's fallback).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GfxHealth {
    /// The server confirmed capabilities.
    pub confirmed: bool,
    pub messages: u64,
    pub frames: u64,
    /// Pieces that put pixels onto surfaces.
    pub drawn: u64,
    pub errors: u64,
}

fn channel_defs(config: &Config) -> Vec<ChannelDef> {
    let mut out = Vec::new();
    if config.clipboard {
        out.push(ChannelDef { name: "cliprdr", options: 0xC0A0_0000 });
    }
    if config.gfx {
        out.push(ChannelDef { name: "drdynvc", options: 0xC080_0000 });
    }
    if config.sound {
        out.push(ChannelDef { name: "rdpdr", options: 0x8080_0000 });
        out.push(ChannelDef { name: "rdpsnd", options: 0xC000_0000 });
    }
    out
}

impl Client {
    /// Start connecting: the X.224 Connection Request is waiting in
    /// [`Self::take_outgoing`]. `entropy` — at least 256 fresh random bytes.
    #[must_use]
    pub fn new(config: Config, entropy: &[u8]) -> Self {
        let protocols = match config.security {
            Security::Auto => pdu::PROTOCOL_SSL | pdu::PROTOCOL_HYBRID,
            Security::Tls => pdu::PROTOCOL_SSL,
            Security::Nla => pdu::PROTOCOL_HYBRID | pdu::PROTOCOL_SSL,
        };
        let out = pdu::connection_request(&config.user, protocols);
        let mut palette = [0u32; 256];
        for (i, slot) in palette.iter_mut().enumerate() {
            let v = i as u32;
            *slot = 0xFF00_0000 | (v << 16) | (v << 8) | v;
        }
        Self {
            width: config.width,
            height: config.height,
            bpp: config.bpp,
            config,
            stage: Stage::Negotiate,
            pool: Pool { bytes: entropy.to_vec() },
            license: None,
            raw: Vec::new(),
            out,
            tls: None,
            plain: Vec::new(),
            credssp: None,
            selected: 0,
            events: Vec::new(),
            user_id: 0,
            io_channel: 1003,
            msg_channel: 0,
            channels: Vec::new(),
            joins: Vec::new(),
            share_id: 0,
            caps: pdu::ServerCaps::default(),
            frame: Vec::new(),
            palette,
            fragment: Vec::new(),
            pointers: Vec::new(),
            clipboard: Clipboard::default(),
            sound: Sound::default(),
            error_info: 0,
            nla_answered: false,
            mouse: (0, 0),
            gfx_channel: None,
            gfx_parts: Reassembly::default(),
            gfx: None,
            gfx_dumped: 0,
            seen_kinds: Vec::new(),
        }
    }

    pub fn take_outgoing(&mut self) -> Vec<u8> {
        if let Some(tls) = self.tls.as_mut() {
            self.out.extend_from_slice(&tls.take_outgoing());
        }
        core::mem::take(&mut self.out)
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        core::mem::take(&mut self.events)
    }

    /// The session's picture, `0xAARRGGBB`, `size()` wide. With the
    /// graphics pipeline and one surface over the whole desktop — that
    /// surface itself (no copy).
    #[must_use]
    pub fn frame(&self) -> &[u32] {
        if let Some(pixels) = self.gfx.as_ref().and_then(|g| g.direct()) {
            if pixels.len() == self.frame.len() {
                return pixels;
            }
        }
        &self.frame
    }

    /// Take the picture away (the session ended; the program keeps showing
    /// the last one).
    pub fn take_frame(&mut self) -> Vec<u32> {
        if let Some(pixels) = self.gfx.as_ref().and_then(|g| g.direct()) {
            if pixels.len() == self.frame.len() {
                return pixels.to_vec();
            }
        }
        core::mem::take(&mut self.frame)
    }

    /// Between Start Frame and End Frame of the graphics pipeline.
    #[must_use]
    pub fn gfx_in_frame(&self) -> bool {
        self.gfx.as_ref().is_some_and(|g| g.in_frame())
    }

    /// The graphics pipeline is up (the server confirmed capabilities).
    #[must_use]
    pub fn gfx_active(&self) -> bool {
        self.gfx.as_ref().is_some_and(|g| g.version.is_some())
    }

    /// How the graphics pipeline fares, from the moment its channel opened.
    #[must_use]
    pub fn gfx_health(&self) -> Option<GfxHealth> {
        let g = self.gfx.as_ref()?;
        Some(GfxHealth { confirmed: g.version.is_some(), messages: g.messages, frames: g.stats.frames, drawn: g.stats.drawn, errors: g.stats.errors })
    }

    /// Codec ids the server used so far, and the last decoding error.
    #[must_use]
    pub fn gfx_codecs(&self) -> Option<(String, String)> {
        self.gfx.as_ref().map(|g| (g.codecs_seen(), g.last_error.clone()))
    }

    /// Statistics of the graphics pipeline, if it runs.
    #[must_use]
    pub fn gfx_stats(&self) -> Option<&gfx::Stats> {
        self.gfx.as_ref().filter(|g| g.version.is_some()).map(|g| &g.stats)
    }

    /// «GFX 10.7» or «bitmap updates».
    #[must_use]
    pub fn graphics_summary(&self) -> String {
        match self.gfx.as_ref().and_then(|g| g.version) {
            Some((version, _)) => {
                let name = rdp::gfx::VERSIONS.iter().find(|(v, _)| *v == version).map_or("?", |(_, n)| n);
                format!("GFX {name}")
            }
            None => String::from("bitmap updates"),
        }
    }

    #[must_use]
    pub fn size(&self) -> (u16, u16) {
        (self.width, self.height)
    }

    #[must_use]
    pub fn is_active(&self) -> bool {
        self.stage == Stage::Active
    }

    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.stage == Stage::Done
    }

    /// "TLS 1.2, ECDHE-RSA, AES-128-GCM; NLA (CredSSP/NTLMv2)".
    #[must_use]
    pub fn security_summary(&self) -> String {
        let tls = self.tls.as_ref().map_or("без TLS", |t| t.describe());
        if self.selected & pdu::PROTOCOL_HYBRID != 0 {
            format!("{tls}; NLA (CredSSP/NTLMv2)")
        } else {
            String::from(tls)
        }
    }

    fn log(&mut self, text: impl Into<String>) {
        self.events.push(Event::Log(text.into()));
    }

    fn close(&mut self, why: Closed) {
        if self.stage != Stage::Done {
            self.stage = Stage::Done;
            self.events.push(Event::Closed(why));
        }
    }

    fn fail(&mut self, text: impl Into<String>) {
        self.close(Closed::Error(text.into()));
    }

    /// End the session as the person wants it.
    pub fn disconnect(&mut self) {
        if matches!(self.stage, Stage::Done | Stage::Negotiate) {
            self.close(Closed::ByUser);
            return;
        }
        if matches!(self.stage, Stage::Attach | Stage::Join | Stage::Licensing | Stage::Capabilities | Stage::Active) {
            self.send_tls(&pdu::disconnect_ultimatum());
        }
        if let Some(tls) = self.tls.as_mut() {
            tls.close();
        }
        self.close(Closed::ByUser);
    }

    /// The socket closed under us.
    pub fn eof(&mut self) {
        if self.stage == Stage::Done {
            return;
        }
        if self.stage == Stage::CredSsp && !self.nla_answered && self.config.wrap == Wrap::Spnego {
            self.close(Closed::RetryRawNtlm);
            return;
        }
        let text = pdu::error_info_text(self.error_info).map_or_else(
            || {
                if self.stage == Stage::Active {
                    String::from("Удалённый компьютер закрыл подключение.")
                } else {
                    String::from("Удалённый компьютер разорвал подключение во время установки сеанса.")
                }
            },
            String::from,
        );
        if self.stage == Stage::Negotiate {
            self.close(Closed::Unanswered(text));
            return;
        }
        self.close(Closed::ByServer(text));
    }

    fn send_tls(&mut self, data: &[u8]) {
        if let Some(tls) = self.tls.as_mut() {
            tls.send(data);
            self.out.extend_from_slice(&tls.take_outgoing());
        }
    }

    fn send_io(&mut self, data: &[u8]) {
        let packet = pdu::send_data(self.user_id, self.io_channel, data);
        self.send_tls(&packet);
    }

    fn send_share_data(&mut self, kind: u8, data: &[u8]) {
        let pdu = pdu::share_data(self.share_id, self.user_id, kind, data);
        self.send_io(&pdu);
    }

    /// Bytes from the socket.
    pub fn feed(&mut self, data: &[u8]) {
        if self.stage == Stage::Done {
            return;
        }
        if self.stage == Stage::Negotiate {
            self.raw.extend_from_slice(data);
            let Some(Frame::Tpkt(len)) = pdu::frame(&self.raw) else { return };
            let frame: Vec<u8> = self.raw.drain(..len).collect();
            self.negotiated(&frame);
            let rest = core::mem::take(&mut self.raw);
            if !rest.is_empty() && self.stage == Stage::Tls {
                self.feed(&rest);
            }
            return;
        }
        let Some(tls) = self.tls.as_mut() else { return };
        if let Err(error) = tls.feed(data) {
            let text = format!("Защищённое соединение не установлено: {}.", error.describe());
            self.fail(text);
            return;
        }
        let plain = tls.take_plaintext();
        let closed = tls.is_closed();
        let ready = tls.is_ready();
        self.out.extend_from_slice(&tls.take_outgoing());
        if self.stage == Stage::Tls && ready {
            self.stage = Stage::Certificate;
            let summary = self.tls.as_ref().map_or("", |t| t.describe());
            self.log(format!("TLS up: {summary}"));
            let cert = self.tls.as_ref().and_then(|t| t.peer_certificate()).map(<[u8]>::to_vec).unwrap_or_default();
            self.events.push(Event::Certificate(cert));
        }
        self.plain.extend_from_slice(&plain);
        self.process();
        if closed {
            self.eof();
        }
    }

    fn negotiated(&mut self, frame: &[u8]) {
        match pdu::parse_connection_confirm(frame) {
            Some(pdu::Negotiation::Selected(protocol)) if protocol & (pdu::PROTOCOL_SSL | pdu::PROTOCOL_HYBRID) != 0 => {
                self.selected = protocol;
                let host = self.config.host.clone();
                let sni = (!host.is_empty() && host.parse::<core::net::IpAddr>().is_err()).then_some(host.as_str());
                let entropy: [u8; 128] = self.pool.take();
                let tls = TlsClient::new(&entropy, sni);
                self.tls = Some(Box::new(tls));
                self.stage = Stage::Tls;
                self.log(format!("negotiated protocol {protocol:#x}"));
                if let Some(tls) = self.tls.as_mut() {
                    self.out.extend_from_slice(&tls.take_outgoing());
                }
            }
            Some(pdu::Negotiation::Selected(_)) | Some(pdu::Negotiation::Legacy) => {
                self.fail("Удалённый компьютер предлагает только устаревшую защиту RDP (без TLS). Включите на нём уровень безопасности «Согласование» или «SSL (TLS 1.0)».");
            }
            Some(pdu::Negotiation::Failure(code)) => {
                let text = match code {
                    1 => "Удалённый компьютер требует TLS, которого клиент не предложил.",
                    2 => "Удалённому компьютеру запрещён TLS: он принимает только устаревшую защиту RDP.",
                    3 => "У удалённого компьютера нет сертификата для TLS.",
                    5 => "Удалённый компьютер требует проверку подлинности на уровне сети (NLA). Включите её в параметрах подключения.",
                    6 => "Удалённый компьютер требует TLS с проверкой подлинности пользователя.",
                    _ => "Удалённый компьютер отказал в согласовании безопасности.",
                };
                self.fail(text);
            }
            None => self.fail("Ответ сервера на запрос подключения не похож на RDP."),
        }
    }

    /// The person's answer about the server's certificate.
    pub fn trust_certificate(&mut self, trusted: bool) {
        if self.stage != Stage::Certificate {
            return;
        }
        if !trusted {
            self.close(Closed::CertificateRefused);
            return;
        }
        if self.selected & pdu::PROTOCOL_HYBRID != 0 {
            let cert = self.tls.as_ref().and_then(|t| t.peer_certificate()).map(<[u8]>::to_vec).unwrap_or_default();
            let Some(public_key) = certinfo::subject_public_key(&cert).map(<[u8]>::to_vec) else {
                self.fail("Не удалось прочитать открытый ключ сертификата сервера.");
                return;
            };
            let random: [u8; 24] = self.pool.take();
            let nonce: [u8; 32] = self.pool.take();
            let target = format!("TERMSRV/{}", self.config.host);
            let ntlm = NtlmClient::new(
                &self.config.user,
                &self.config.domain,
                &self.config.password,
                &self.config.client_name,
                &target,
                random,
                self.config.filetime,
            );
            let mut credssp =
                CredSspClient::new(ntlm, self.config.wrap, public_key, nonce, &self.config.user, &self.config.domain, &self.config.password);
            let first = credssp.start();
            self.credssp = Some(credssp);
            self.stage = Stage::CredSsp;
            self.log(format!("NLA: CredSSP v6, {}", if self.config.wrap == Wrap::Spnego { "SPNEGO" } else { "raw NTLM" }));
            self.send_tls(&first);
        } else {
            self.mcs_connect();
        }
        self.process();
    }

    fn mcs_connect(&mut self) {
        let defs = channel_defs(&self.config);
        self.channels = defs.iter().map(|d| Channel { name: d.name, id: 0, options: d.options, pending: Vec::new() }).collect();
        let data = pdu::ClientData {
            width: self.config.width,
            height: self.config.height,
            bpp: self.config.bpp,
            keyboard_layout: self.config.keyboard_layout,
            client_name: &self.config.client_name,
            selected: self.selected,
            channels: &defs,
            gfx: self.config.gfx,
        };
        let packet = pdu::connect_initial(&data);
        self.stage = Stage::McsConnect;
        self.send_tls(&packet);
    }

    fn process(&mut self) {
        loop {
            match self.stage {
                Stage::Done | Stage::Certificate | Stage::Negotiate | Stage::Tls => return,
                Stage::CredSsp => {
                    let Some(len) = credssp::complete(&self.plain) else { return };
                    let message: Vec<u8> = self.plain.drain(..len).collect();
                    self.nla_answered = true;
                    let Some(credssp) = self.credssp.as_mut() else { return };
                    match credssp.feed(&message) {
                        Ok(reply) => {
                            let done = credssp.is_done();
                            if let Some(reply) = reply {
                                self.send_tls(&reply);
                            }
                            if done {
                                self.log("NLA: credentials delegated");
                                self.credssp = None;
                                self.mcs_connect();
                            }
                        }
                        Err(error) => {
                            let why = match error {
                                CredSspError::Status(code) => Closed::LogonFailed(String::from(credssp::status_text(code))),
                                CredSspError::Rejected => Closed::LogonFailed(String::from("Сервер отверг вход (SPNEGO reject).")),
                                CredSspError::KeyMismatch => Closed::Error(String::from(
                                    "Ответ сервера при проверке подлинности не относится к его сертификату: возможно, подключение перехвачено.",
                                )),
                                CredSspError::Protocol(what) => Closed::Error(format!("Ошибка CredSSP: {what}.")),
                                CredSspError::Ntlm(_) => Closed::Error(String::from("Сервер не поддерживает NTLMv2.")),
                            };
                            self.close(why);
                            return;
                        }
                    }
                }
                _ => {
                    let Some(frame) = pdu::frame(&self.plain) else { return };
                    match frame {
                        Frame::Tpkt(len) => {
                            let bytes: Vec<u8> = self.plain.drain(..len).collect();
                            self.slow_path(&bytes);
                        }
                        Frame::FastPath(len) => {
                            let bytes: Vec<u8> = self.plain.drain(..len).collect();
                            self.fast_path(&bytes);
                        }
                    }
                }
            }
        }
    }

    fn slow_path(&mut self, frame: &[u8]) {
        if frame.len() < 7 || frame[5] != 0xF0 {
            return;
        }
        let payload = &frame[7..];
        match self.stage {
            Stage::McsConnect => match pdu::parse_connect_response(payload) {
                Ok(server) => {
                    self.io_channel = server.io_channel;
                    self.msg_channel = server.msg_channel;
                    for (channel, &id) in self.channels.iter_mut().zip(&server.channel_ids) {
                        channel.id = id;
                    }
                    self.log(format!("MCS: server version {:#x}, I/O channel {}, {} static channel(s)", server.version, server.io_channel, server.channel_ids.len()));
                    self.send_tls(&pdu::erect_domain_request());
                    self.send_tls(&pdu::attach_user_request());
                    self.stage = Stage::Attach;
                }
                Err(code) => self.fail(format!("Удалённый компьютер отклонил подключение MCS (код {code}).")),
            },
            _ => match pdu::parse_mcs(payload) {
                Some(Mcs::AttachUserConfirm { result, user }) if self.stage == Stage::Attach => {
                    if result != 0 {
                        self.fail("Удалённый компьютер не принял пользователя MCS.");
                        return;
                    }
                    self.user_id = user;
                    self.log(format!("MCS: user {user}, joining channels"));
                    self.joins = vec![user, self.io_channel];
                    if self.msg_channel != 0 {
                        self.joins.push(self.msg_channel);
                    }
                    let ids: Vec<u16> = self.channels.iter().map(|c| c.id).filter(|&id| id != 0).collect();
                    self.joins.extend(ids);
                    self.joins.reverse();
                    self.stage = Stage::Join;
                    self.next_join();
                }
                Some(Mcs::ChannelJoinConfirm { result, channel }) if self.stage == Stage::Join => {
                    if result != 0 {
                        self.log(format!("MCS: channel {channel} refused ({result})"));
                        for c in &mut self.channels {
                            if c.id == channel {
                                c.id = 0;
                            }
                        }
                    }
                    self.next_join();
                }
                Some(Mcs::SendDataIndication { channel, data }) => {
                    let data = data.to_vec();
                    self.on_channel(channel, &data);
                }
                Some(Mcs::Disconnect(_)) => self.eof(),
                _ => {}
            },
        }
    }

    fn next_join(&mut self) {
        if let Some(channel) = self.joins.pop() {
            let packet = pdu::channel_join_request(self.user_id, channel);
            self.send_tls(&packet);
            return;
        }
        self.log(format!("MCS: channels joined ({}); Client Info sent", self.channel_names()));
        let info = pdu::client_info(&pdu::ClientInfo {
            domain: &self.config.domain,
            user: &self.config.user,
            password: &self.config.password,
            sound: self.config.sound,
            performance: self.config.performance,
            bias: self.config.bias,
        });
        self.stage = Stage::Licensing;
        self.send_io(&info);
    }

    fn on_channel(&mut self, channel: u16, data: &[u8]) {
        if channel == self.io_channel {
            self.on_io(data);
        } else if channel != self.msg_channel {
            self.on_virtual(channel, data);
        }
    }

    fn on_io(&mut self, data: &[u8]) {
        if self.stage == Stage::Licensing && data.len() >= 5 {
            let flags = u16::from_le_bytes([data[0], data[1]]);
            let second = u16::from_le_bytes([data[2], data[3]]);
            // A licensing PDU has a security header; xrdp puts the length into
            // its `flagsHi`. A Demand Active (a server that skips licensing)
            // has `pduType` 0x11 there.
            let demand_active = second & 0x0F == pdu::PDUTYPE_DEMANDACTIVE && second & 0x10 != 0;
            if flags & pdu::SEC_LICENSE_PKT != 0 && !demand_active && matches!(data[4], 0x01..=0x04 | 0xFF) {
                self.licensing(&data[4..]);
                return;
            }
        }
        let Some((kind, body)) = pdu::parse_share_control(data) else { return };
        match kind {
            pdu::PDUTYPE_DEMANDACTIVE => self.demand_active(body),
            pdu::PDUTYPE_DEACTIVATEALL => {
                self.log("server deactivated the session (reactivation follows)");
                self.stage = Stage::Capabilities;
            }
            pdu::PDUTYPE_DATA => {
                if let Some((kind2, body)) = pdu::parse_share_data(body) {
                    let body = body.to_vec();
                    self.share_data(kind2, &body);
                }
            }
            pdu::PDUTYPE_SERVER_REDIR => {
                self.fail("Сервер перенаправляет подключение на другой узел фермы — перенаправление пока не поддерживается.");
            }
            _ => {}
        }
    }

    fn licensing(&mut self, data: &[u8]) {
        let mut r = Rd::new(data);
        let kind = r.u8().unwrap_or(0);
        let _flags = r.u8();
        let _size = r.u16();
        match kind {
            0xFF => {
                let code = r.u32().unwrap_or(0);
                let transition = r.u32().unwrap_or(0);
                if code == 0x07 || transition == 0x02 {
                    self.log("licensing: valid client");
                    self.stage = Stage::Capabilities;
                } else {
                    self.log(format!("licensing: error {code:#x}, transition {transition}"));
                    self.fail(format!("Сервер отказал в лицензии удалённых рабочих столов (код {code:#x})."));
                }
            }
            licensing::LICENSE_REQUEST => {
                let random: [u8; 80] = self.pool.take();
                let user = self.config.user.clone();
                let machine = self.config.client_name.clone();
                match licensing::new_license_request(&data[4..], &random, &user, &machine) {
                    Some(answer) => {
                        self.log(if answer.without_key {
                            "licensing: the server asks for a license; new license request sent (no server key: premaster in the clear)"
                        } else {
                            "licensing: the server asks for a license; new license request sent"
                        });
                        self.license = Some(answer.keys);
                        self.send_license(&answer.message);
                    }
                    None => self.fail("Не удалось разобрать запрос лицензии сервера (License Request)."),
                }
            }
            licensing::PLATFORM_CHALLENGE => {
                let Some(keys) = self.license.clone() else {
                    self.fail("Сервер прислал проверку лицензии без запроса лицензии.");
                    return;
                };
                let hardware = rdp::crypto::md5(&[self.config.client_name.as_bytes(), b"fossai"]);
                match licensing::challenge_response(&data[4..], &keys, &hardware) {
                    Some((message, mac_ok)) => {
                        self.log(format!("licensing: platform challenge answered (server MAC {})", if mac_ok { "matches" } else { "does not match" }));
                        self.send_license(&message);
                    }
                    None => self.fail("Не удалось разобрать проверку лицензии (Platform Challenge)."),
                }
            }
            licensing::NEW_LICENSE | licensing::UPGRADE_LICENSE => {
                self.log("licensing: the server issued a license (not kept)");
                self.stage = Stage::Capabilities;
            }
            other => self.log(format!("licensing: message {other:#x} ignored")),
        }
    }

    fn send_license(&mut self, message: &[u8]) {
        let mut packet = Vec::with_capacity(message.len() + 4);
        packet.extend_from_slice(&pdu::SEC_LICENSE_PKT.to_le_bytes());
        packet.extend_from_slice(&[0, 0]);
        packet.extend_from_slice(message);
        self.send_io(&packet);
    }

    fn demand_active(&mut self, body: &[u8]) {
        let Some((share_id, caps)) = pdu::parse_demand_active(body) else {
            self.fail("Не удалось разобрать возможности сервера (Demand Active).");
            return;
        };
        self.share_id = share_id;
        if caps.width != 0 && caps.height != 0 {
            self.width = caps.width;
            self.height = caps.height;
        }
        if matches!(caps.bpp, 8 | 15 | 16 | 24 | 32) {
            self.bpp = caps.bpp;
        }
        self.caps = caps;
        self.frame = vec![0xFF00_0000; usize::from(self.width) * usize::from(self.height)];
        self.pointers = vec![None; usize::from(self.caps.pointer_cache.max(25))];
        let confirm = pdu::confirm_active(self.share_id, self.user_id, self.width, self.height, self.bpp, self.config.keyboard_layout);
        self.send_io(&confirm);
        self.send_share_data(pdu::PDUTYPE2_SYNCHRONIZE, &pdu::synchronize(1002));
        self.send_share_data(pdu::PDUTYPE2_CONTROL, &pdu::control(4));
        self.send_share_data(pdu::PDUTYPE2_CONTROL, &pdu::control(1));
        self.send_share_data(pdu::PDUTYPE2_FONTLIST, &pdu::font_list());
        self.stage = Stage::Active;
        self.log(format!(
            "active: {}x{} at {} bits, fast-path output {}, input flags {:#x}",
            self.width, self.height, self.bpp, self.caps.fastpath_output, self.caps.input_flags
        ));
        self.events.push(Event::Connected { width: self.width, height: self.height, bpp: self.bpp });
    }

    /// Log a kind of server PDU the first time it comes.
    fn first_seen(&mut self, kind: u32, what: &str) {
        if !self.seen_kinds.contains(&kind) {
            self.seen_kinds.push(kind);
            self.log(format!("first {what} from the server"));
        }
    }

    fn share_data(&mut self, kind: u8, data: &[u8]) {
        self.first_seen(0x100 | u32::from(kind), &format!("share data PDU type {kind:#x} ({} bytes)", data.len()));
        match kind {
            pdu::PDUTYPE2_UPDATE => {
                let mut r = Rd::new(data);
                match r.u16() {
                    Some(1) => self.bitmap_update(data),
                    Some(2) => self.palette(data),
                    _ => {}
                }
            }
            pdu::PDUTYPE2_POINTER => {
                let mut r = Rd::new(data);
                let kind = r.u16().unwrap_or(0);
                let _pad = r.u16();
                let body = r.data;
                match kind {
                    1 => {
                        let system = Rd::new(body).u32().unwrap_or(0);
                        if system == 0 {
                            self.events.push(Event::Pointer(None));
                        } else {
                            self.events.push(Event::PointerDefault);
                        }
                    }
                    3 => {
                        let mut p = Rd::new(body);
                        if let (Some(x), Some(y)) = (p.u16(), p.u16()) {
                            self.events.push(Event::PointerPosition { x, y });
                        }
                    }
                    6 => self.pointer_color(body, 24),
                    7 => self.pointer_cached(body),
                    8 => {
                        let mut p = Rd::new(body);
                        let bpp = p.u16().unwrap_or(24);
                        self.pointer_color(p.data, bpp);
                    }
                    9 => self.pointer_large(body),
                    _ => {}
                }
            }
            pdu::PDUTYPE2_SET_ERROR_INFO => {
                let code = Rd::new(data).u32().unwrap_or(0);
                if code != 0 {
                    self.log(format!("server error info {code:#x}"));
                    self.error_info = code;
                }
            }
            pdu::PDUTYPE2_SAVE_SESSION_INFO => {
                let info = Rd::new(data).u32().unwrap_or(99);
                if info <= 2 {
                    self.events.push(Event::LoggedOn);
                } else if info == 3 {
                    self.events.push(Event::LoggedOn);
                }
            }
            pdu::PDUTYPE2_PLAY_SOUND => self.events.push(Event::Beep),
            pdu::PDUTYPE2_SHUTDOWN_DENIED => {}
            _ => {}
        }
    }

    fn fast_path(&mut self, frame: &[u8]) {
        let header = frame[0];
        if header & 0xC0 != 0 {
            // Encrypted or checksummed fast path: Standard RDP Security only.
            return;
        }
        let at = if frame[1] & 0x80 != 0 { 3 } else { 2 };
        let mut r = Rd::new(&frame[at..]);
        while r.left() > 0 {
            let Some(update) = r.u8() else { return };
            let code = update & 0x0F;
            let fragmentation = (update >> 4) & 0x03;
            let compression = update >> 6;
            if compression == 2 {
                let _flags = r.u8();
            }
            let Some(size) = r.u16() else { return };
            let Some(data) = r.take(usize::from(size)) else { return };
            match fragmentation {
                0 => self.fast_update(code, data),
                2 => {
                    self.fragment.clear();
                    self.fragment.extend_from_slice(data);
                }
                3 => self.fragment.extend_from_slice(data),
                _ => {
                    self.fragment.extend_from_slice(data);
                    let whole = core::mem::take(&mut self.fragment);
                    self.fast_update(code, &whole);
                }
            }
        }
    }

    fn fast_update(&mut self, code: u8, data: &[u8]) {
        self.first_seen(0x200 | u32::from(code), &format!("fast-path update {code:#x} ({} bytes)", data.len()));
        match code {
            0x1 => self.bitmap_update(data),
            0x2 => self.palette(data),
            0x5 => self.events.push(Event::Pointer(None)),
            0x6 => self.events.push(Event::PointerDefault),
            0x8 => {
                let mut r = Rd::new(data);
                if let (Some(x), Some(y)) = (r.u16(), r.u16()) {
                    self.events.push(Event::PointerPosition { x, y });
                }
            }
            0x9 => self.pointer_color(data, 24),
            0xA => self.pointer_cached(data),
            0xB => {
                let mut r = Rd::new(data);
                let bpp = r.u16().unwrap_or(24);
                self.pointer_color(r.data, bpp);
            }
            0xC => self.pointer_large(data),
            _ => {}
        }
    }

    fn palette(&mut self, data: &[u8]) {
        let mut r = Rd::new(data);
        let _kind = r.u16();
        let _pad = r.u16();
        let count = r.u32().unwrap_or(0).min(256) as usize;
        for slot in self.palette.iter_mut().take(count) {
            let (Some(red), Some(green), Some(blue)) = (r.u8(), r.u8(), r.u8()) else { break };
            *slot = 0xFF00_0000 | (u32::from(red) << 16) | (u32::from(green) << 8) | u32::from(blue);
        }
    }

    fn bitmap_update(&mut self, data: &[u8]) {
        let mut r = Rd::new(data);
        let _kind = r.u16();
        let count = r.u16().unwrap_or(0);
        for _ in 0..count {
            let (Some(left), Some(top), Some(right), Some(bottom), Some(width), Some(height), Some(bpp), Some(flags), Some(len)) =
                (r.u16(), r.u16(), r.u16(), r.u16(), r.u16(), r.u16(), r.u16(), r.u16(), r.u16())
            else {
                return;
            };
            let Some(mut bitmap) = r.take(usize::from(len)) else { return };
            let compressed = flags & 0x0001 != 0;
            if compressed && flags & 0x0400 == 0 && bitmap.len() >= 8 {
                // TS_CD_HEADER: the main body size is the second field.
                let body = usize::from(u16::from_le_bytes([bitmap[2], bitmap[3]]));
                bitmap = &bitmap[8..(8 + body).min(bitmap.len())];
            }
            let (w, h) = (usize::from(width), usize::from(height));
            if w == 0 || h == 0 || w * h > 16 * 1024 * 1024 {
                continue;
            }
            let pixels = match codec::decode(bitmap, w, h, bpp, compressed, &self.palette) {
                Ok(pixels) => pixels,
                Err(error) => {
                    self.log(format!("bitmap {w}x{h} at {left},{top} ({bpp} bits, compressed {compressed}): {error:?}"));
                    continue;
                }
            };
            self.blit(left, top, right, bottom, w, &pixels);
        }
    }

    fn blit(&mut self, left: u16, top: u16, right: u16, bottom: u16, stride: usize, pixels: &[u32]) {
        let fw = usize::from(self.width);
        let fh = usize::from(self.height);
        let (x0, y0) = (usize::from(left), usize::from(top));
        if x0 >= fw || y0 >= fh || right < left || bottom < top {
            return;
        }
        let w = (usize::from(right) - x0 + 1).min(stride).min(fw - x0);
        let rows = pixels.len() / stride.max(1);
        let h = (usize::from(bottom) - y0 + 1).min(rows).min(fh - y0);
        for y in 0..h {
            let src = &pixels[y * stride..y * stride + w];
            let dst = &mut self.frame[(y0 + y) * fw + x0..(y0 + y) * fw + x0 + w];
            for (d, &s) in dst.iter_mut().zip(src) {
                *d = s | 0xFF00_0000;
            }
        }
        self.events.push(Event::Update { x: left, y: top, w: w as u16, h: h as u16 });
    }

    fn remember_pointer(&mut self, index: u16, shape: Option<Shape>) {
        let index = usize::from(index);
        if index >= self.pointers.len() {
            self.pointers.resize(index + 1, None);
        }
        self.pointers[index] = shape.clone();
        self.events.push(Event::Pointer(shape.filter(|s| !s.is_empty())));
    }

    fn pointer_color(&mut self, data: &[u8], bpp: u16) {
        if let Some((index, shape)) = pointer::parse_color(data, bpp) {
            self.remember_pointer(index, shape);
        }
    }

    fn pointer_large(&mut self, data: &[u8]) {
        if let Some((index, shape)) = pointer::parse_large(data) {
            self.remember_pointer(index, shape);
        }
    }

    fn pointer_cached(&mut self, data: &[u8]) {
        let index = usize::from(Rd::new(data).u16().unwrap_or(0));
        let shape = self.pointers.get(index).cloned().flatten();
        self.events.push(Event::Pointer(shape.filter(|s| !s.is_empty())));
    }

    // -----------------------------------------------------------------------
    // Virtual channels
    // -----------------------------------------------------------------------

    fn on_virtual(&mut self, id: u16, data: &[u8]) {
        let mut r = Rd::new(data);
        let (Some(_total), Some(flags)) = (r.u32(), r.u32()) else { return };
        let Some(index) = self.channels.iter().position(|c| c.id == id) else { return };
        let channel = &mut self.channels[index];
        if flags & 0x1 != 0 {
            channel.pending.clear();
        }
        channel.pending.extend_from_slice(r.data);
        if flags & 0x2 == 0 {
            return;
        }
        let message = core::mem::take(&mut channel.pending);
        let name = channel.name;
        match name {
            "cliprdr" => {
                let action = self.clipboard.on_message(&message, true);
                match action {
                    cliprdr::Action::Send(list) => {
                        for m in list {
                            self.send_virtual("cliprdr", &m);
                        }
                    }
                    cliprdr::Action::WantText => self.events.push(Event::ClipboardWanted),
                    cliprdr::Action::Text(text) => self.events.push(Event::ClipboardText(text)),
                    cliprdr::Action::None => {}
                }
            }
            "rdpsnd" => {
                let (replies, chunk) = self.sound.on_message(&message);
                for m in replies {
                    self.send_virtual("rdpsnd", &m);
                }
                if let Some(chunk) = chunk {
                    let pcm = rdpsnd::to_system(&chunk);
                    if !pcm.is_empty() {
                        self.events.push(Event::Audio(pcm));
                    }
                }
            }
            "drdynvc" => self.dynvc(&message),
            "rdpdr" => {
                let name = self.config.client_name.clone();
                for m in rdpdr::on_message(&message, &name) {
                    self.send_virtual("rdpdr", &m);
                }
            }
            _ => {}
        }
    }

    /// A whole message of `drdynvc` (13.12): open the graphics pipeline,
    /// refuse the rest.
    fn dynvc(&mut self, message: &[u8]) {
        let Some(pdu) = dvc::parse(message) else { return };
        match pdu {
            ServerPdu::Caps { version } => {
                let answer = version.min(2);
                self.log(format!("drdynvc: server version {version}, answering {answer}"));
                self.send_virtual("drdynvc", &dvc::caps_response(answer));
            }
            ServerPdu::Create { id, name } => {
                if name == gfx::CHANNEL && self.config.gfx {
                    self.log(format!("drdynvc: {name} open (channel {id}); graphics pipeline: capabilities sent"));
                    self.send_virtual("drdynvc", &dvc::create_response(id, 0));
                    self.gfx_channel = Some(id);
                    self.gfx_parts = Reassembly::default();
                    self.gfx = Some(Box::new(Gfx::new()));
                    self.send_dvc(id, &Gfx::caps_advertise());
                } else {
                    self.log(format!("drdynvc: {name} refused"));
                    self.send_virtual("drdynvc", &dvc::create_response(id, dvc::REFUSED));
                }
            }
            ServerPdu::DataFirst { id, total, data } => {
                if Some(id) == self.gfx_channel {
                    if let Some(whole) = self.gfx_parts.first(total, data) {
                        self.gfx_message(&whole);
                    }
                }
            }
            ServerPdu::Data { id, data } => {
                if Some(id) == self.gfx_channel {
                    if let Some(whole) = self.gfx_parts.more(data) {
                        self.gfx_message(&whole);
                    }
                }
            }
            ServerPdu::Close { id } => {
                self.send_virtual("drdynvc", &dvc::close(id));
                if Some(id) == self.gfx_channel {
                    self.log("drdynvc: the server closed the graphics pipeline; bitmap updates from now on");
                    self.gfx_channel = None;
                    if let Some(direct) = self.gfx.as_ref().and_then(|g| g.direct()) {
                        if direct.len() == self.frame.len() {
                            self.frame.copy_from_slice(direct);
                        }
                    }
                    self.gfx = None;
                }
            }
            ServerPdu::Other(cmd) => self.log(format!("drdynvc: command {cmd} ignored")),
        }
    }

    fn send_dvc(&mut self, id: u32, payload: &[u8]) {
        for piece in dvc::data_pdus(id, payload) {
            self.send_virtual("drdynvc", &piece);
        }
    }

    /// A whole message of the graphics pipeline.
    fn gfx_message(&mut self, data: &[u8]) {
        if self.gfx_dumped < self.config.gfx_dump {
            self.events.push(Event::GfxDump { index: self.gfx_dumped, data: data.to_vec() });
            self.gfx_dumped += 1;
        }
        let Some(mut g) = self.gfx.take() else { return };
        g.message(data);
        for line in g.logs.drain(..) {
            self.events.push(Event::Log(line));
        }
        if let Some((w, h)) = g.resized.take() {
            if (w, h) != (self.width, self.height) {
                self.width = w;
                self.height = h;
                self.frame = vec![0xFF00_0000; usize::from(w) * usize::from(h)];
                self.events.push(Event::Connected { width: w, height: h, bpp: self.bpp });
            } else if self.frame.len() != usize::from(w) * usize::from(h) {
                self.frame = vec![0xFF00_0000; usize::from(w) * usize::from(h)];
            }
        }
        let replies = core::mem::take(&mut g.replies);
        if let Some(id) = self.gfx_channel {
            for reply in &replies {
                self.send_dvc(id, reply);
            }
        }
        // Show what changed once a frame is complete (or when the server
        // draws outside frames).
        if !g.done.is_empty() || !g.in_frame() {
            let damage = core::mem::take(&mut g.damage);
            let (fw, fh) = (usize::from(self.width), usize::from(self.height));
            if g.direct().is_none_or(|p| p.len() != self.frame.len()) {
                g.compose(&mut self.frame, fw, fh, &damage);
            }
            for r in damage {
                let (x0, y0, x1, y1) = (r.0.min(fw), r.1.min(fh), r.2.min(fw), r.3.min(fh));
                if x0 < x1 && y0 < y1 {
                    self.events.push(Event::Update { x: x0 as u16, y: y0 as u16, w: (x1 - x0) as u16, h: (y1 - y0) as u16 });
                }
            }
            for done in g.done.drain(..) {
                self.events.push(Event::GfxFrame { server_ms: done.server_ms });
            }
        }
        self.gfx = Some(g);
    }

    fn send_virtual(&mut self, name: &str, data: &[u8]) {
        let Some((id, options)) = self.channels.iter().find(|c| c.name == name && c.id != 0).map(|c| (c.id, c.options)) else { return };
        let chunk = (self.caps.vc_chunk.max(64)) as usize;
        let total = data.len();
        let pieces: Vec<&[u8]> = if data.is_empty() { vec![&[][..]] } else { data.chunks(chunk).collect() };
        let last = pieces.len() - 1;
        for (i, piece) in pieces.iter().enumerate() {
            // 14.12: CHANNEL_FLAG_SHOW_PROTOCOL only on a channel declared
            // with CHANNEL_OPTION_SHOW_PROTOCOL (cliprdr, as mstsc does).
            // Windows hands the chunk header to the channel's endpoint when
            // the flag is set: every message of drdynvc and rdpdr reached it
            // with 8 bytes of garbage in front - the graphics pipeline never
            // got the capabilities (black screen, disconnect after 60 s).
            // xrdp and rdpd ignore the flag.
            let mut flags = if options & 0x0020_0000 != 0 { 0x10u32 } else { 0 };
            if i == 0 {
                flags |= 0x1;
            }
            if i == last {
                flags |= 0x2;
            }
            let mut w = pdu::Wr::default();
            w.u32(total as u32).u32(flags).bytes(piece);
            let packet = pdu::send_data(self.user_id, id, &w.0);
            self.send_tls(&packet);
        }
    }

    // -----------------------------------------------------------------------
    // Input and the rest of what the program asks
    // -----------------------------------------------------------------------

    /// Send input events (fast path when the server takes it).
    pub fn input(&mut self, events: &[Input]) {
        if self.stage != Stage::Active || events.is_empty() {
            return;
        }
        for event in events {
            if let Input::Mouse { x, y, .. } = *event {
                self.mouse = (x, y);
            }
        }
        if self.caps.input_flags & (0x0008 | 0x0020) != 0 {
            for chunk in events.chunks(32) {
                let packet = pdu::fastpath_input(chunk);
                self.send_tls(&packet);
            }
        } else {
            let data = pdu::slowpath_input(events);
            self.send_share_data(pdu::PDUTYPE2_INPUT, &data);
        }
    }

    /// Wheel at the last mouse position: `clicks` > 0 — away from the person.
    pub fn wheel(&mut self, clicks: i32, horizontal: bool) {
        let (x, y) = self.mouse;
        let mut events = Vec::new();
        for _ in 0..clicks.unsigned_abs().min(10) {
            let mut flags = if horizontal { pdu::PTR_HWHEEL } else { pdu::PTR_WHEEL };
            if clicks > 0 {
                flags |= 120;
            } else {
                flags |= pdu::PTR_WHEEL_NEGATIVE | (0x100 - 120);
            }
            events.push(Input::Mouse { flags, x, y });
        }
        self.input(&events);
    }

    /// Our clipboard holds new text: tell the server.
    pub fn clipboard_changed(&mut self, have_text: bool) {
        if self.stage == Stage::Active && self.clipboard.ready() {
            let offer = self.clipboard.offer_text(have_text);
            self.send_virtual("cliprdr", &offer);
        }
    }

    /// Answer [`Event::ClipboardWanted`].
    pub fn clipboard_answer(&mut self, text: Option<&str>) {
        let response = self.clipboard.text_response(text);
        self.send_virtual("cliprdr", &response);
    }

    /// The window was minimized (`false`) or shown again.
    pub fn show(&mut self, visible: bool) {
        if self.stage != Stage::Active {
            return;
        }
        let data = pdu::suppress_output(visible, self.width, self.height);
        self.send_share_data(pdu::PDUTYPE2_SUPPRESS_OUTPUT, &data);
        if visible {
            let data = pdu::refresh_rect(self.width, self.height);
            self.send_share_data(pdu::PDUTYPE2_REFRESH_RECT, &data);
        }
    }

    /// The remote end's channel names actually joined, for the log.
    #[must_use]
    pub fn channel_names(&self) -> String {
        let names: Vec<String> = self.channels.iter().filter(|c| c.id != 0).map(|c| c.name.to_string()).collect();
        names.join(", ")
    }
}
