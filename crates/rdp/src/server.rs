//! One RDP connection, the server side, as a state machine without I/O.
//!
//! The service ([`Host`]) gives it bytes from the socket ([`Server::feed`]),
//! sends what [`Server::take_outgoing`] returns, answers its questions (NT
//! hash of an account, check of a password) and reads [`Event`]s (logon,
//! input, refresh). Once [`Server::is_active`], the service pushes screen
//! changes ([`Server::send_bitmaps`]) and the pointer.

use alloc::string::String;
use alloc::vec::Vec;

use alloc::boxed::Box;

use crate::bitmap::{self, Rect};
use crate::gfx;
use crate::cert::HostKey;
use crate::credssp::{self, CredSsp, Outcome};
use crate::pdu::{self, ClientCaps, ClientData, Frame, Input, Mcs};
use crate::tls13::{TlsError, TlsServer};

/// What the server asks of the service.
pub trait Host {
    /// NT hash (`MD4(UTF-16LE(password))`) of an account for NLA; `None` — no
    /// such account or no hash kept for it.
    fn nt_hash(&mut self, user: &str, domain: &str) -> Option<[u8; 16]>;
    /// Check a password given in clear (Client Info of a TLS-only logon, or
    /// the credentials CredSSP delegated).
    fn check_password(&mut self, user: &str, password: &str) -> bool;
    /// Is there any account NLA could check (any NT hash kept)? If not, the
    /// server offers TLS without NLA and checks the password itself.
    fn nla_possible(&mut self) -> bool;
    /// Fresh random bytes.
    fn random(&mut self, out: &mut [u8]);
    /// Now as FILETIME (100 ns since 1601).
    fn filetime(&mut self) -> u64;
    /// The machine name (NTLM target, certificate name).
    fn machine(&self) -> &str;
}

/// What happened, for the service.
#[derive(Debug)]
pub enum Event {
    /// A line for the log.
    Log(String),
    /// The person is checked: user, domain, password (clear, for the NT hash
    /// cache), `nla` — through CredSSP.
    LoggedOn { user: String, domain: String, password: String, nla: bool },
    /// The session is up: first frame wanted at this size.
    Active { width: u16, height: u16 },
    Input(Input),
    /// Send the whole screen again (Refresh Rect, Suppress Output off).
    Refresh,
    /// The client minimized (`true`) or restored (`false`) its window.
    Suppress(bool),
    /// Data on a static virtual channel (`cliprdr`, `rdpsnd`...).
    Channel { name: String, data: Vec<u8> },
    /// 11.12: the client's Core and Monitor Data are known
    /// ([`Server::client`]); the service may pick the session size now
    /// ([`Server::set_size`]), before the Demand Active.
    Connected,
    /// 11.12: Display Control: the client's window (monitors) changed size;
    /// the service answers with [`Server::resize`] when it takes the size.
    DisplayLayout(Vec<crate::dynvc::Monitor>),
    /// 12.12: the client has shown frame `frame_id` of the graphics pipeline
    /// (Frame Acknowledge).
    FrameAck { frame_id: u32 },
}

/// The codec of the graphics pipeline (12.12).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GfxCodec {
    /// RemoteFX tiles (lossy, a few KB a tile), Wire To Surface 1.
    RemoteFx,
    /// The same tiles as RemoteFX Progressive «simple» tiles, Wire To
    /// Surface 2 — what Windows sends `mstsc` of RDP 10.
    Progressive,
    /// Planar (lossless, the codec of the bitmap updates, top-down).
    Planar,
}

impl GfxCodec {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::RemoteFx => "RemoteFX",
            Self::Progressive => "RemoteFX progressive",
            Self::Planar => "planar",
        }
    }
}

/// Where the graphics pipeline is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GfxState {
    /// Not asked yet (before the dynamic channels).
    Idle,
    /// Channel asked for.
    Creating,
    /// Open; waiting for the client's capabilities.
    Caps,
    /// Frames go through it.
    Ready,
    /// Not used: not wanted, the client has none, refused or closed.
    Off,
}

/// Why the connection ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Closed {
    /// The client left (MCS disconnect, TLS close_notify, TCP closed).
    ByClient,
    /// Wrong name or password.
    LogonFailed(String),
    /// Protocol trouble; the text says what.
    Protocol(String),
    /// The service ended it ([`Server::disconnect`]).
    ByServer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    ConnectionRequest,
    Tls,
    CredSsp,
    ConnectInitial,
    Domain,
    ClientInfo,
    ConfirmActive,
    Finalize,
    Active,
    Done,
}

pub struct Server {
    host_key: HostKey,
    state: State,
    /// Raw bytes before TLS.
    raw_in: Vec<u8>,
    raw_out: Vec<u8>,
    tls: Option<TlsServer>,
    /// Decrypted bytes not yet framed.
    plain: Vec<u8>,
    credssp: Option<CredSsp>,
    requested: u32,
    selected: u32,
    client: ClientData,
    caps: ClientCaps,
    events: Vec<Event>,
    closed: Option<Closed>,
    logged_on: bool,
    user: String,
    width: u16,
    height: u16,
    /// Planar compression for bitmaps (off for tests of the raw path).
    pub planar: bool,
    pointer_cache: u16,
    /// Virtual channel messages being put together from chunks.
    vc_parts: Vec<(u16, Vec<u8>)>,
    /// Log every PDU in and out before the session is active (hex head):
    /// what a real client sent when it stops half way.
    pub trace: bool,
    /// Largest fast-path bitmap update PDU.
    pub max_update: usize,
    /// 11.12: open Display Control over `drdynvc` once the session is up
    /// (the service follows the client's window size).
    pub display_control: bool,
    dyn_state: DynState,
    /// Display Control is open: its channel id.
    disp_channel: Option<u32>,
    /// A dynamic channel message coming in pieces: `(id, total, bytes)`.
    dyn_parts: Option<(u32, usize, Vec<u8>)>,
    /// 12.12: draw through the graphics pipeline when the client has it.
    pub gfx_wanted: bool,
    pub gfx_codec: GfxCodec,
    gfx_state: GfxState,
    gfx_caps: Option<gfx::CapSet>,
    /// The surface shown now.
    gfx_surface: Option<u16>,
    gfx_next_surface: u16,
    /// Last frame sent and the newest the client acknowledged.
    gfx_frame: u32,
    gfx_acked: u32,
    /// The client said it stops acknowledging frames.
    gfx_suspended: bool,
    /// Monitors of the session (left, top, width, height, primary) for
    /// Reset Graphics; empty — one of the session's size.
    monitors: Vec<(i32, i32, u32, u32, bool)>,
    rfx: Option<Box<crate::rfx::Encoder>>,
}

/// Where the dynamic channels are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DynState {
    /// Nothing sent yet.
    Idle,
    /// Capabilities asked.
    Caps,
    /// Display Control asked for.
    Creating,
    Open,
    /// The client has no `drdynvc` or refused.
    Off,
}

/// Id of the Display Control dynamic channel.
const DISP_ID: u32 = 1;
/// Id of the graphics pipeline channel (12.12).
const GFX_ID: u32 = 2;

/// CHANNEL_OPTION_SHOW_PROTOCOL / CHANNEL_FLAG_SHOW_PROTOCOL.
const OPTION_SHOW_PROTOCOL: u32 = 0x0020_0000;
const FLAG_SHOW_PROTOCOL: u32 = 0x10;

/// `len: first bytes in hex` for the trace.
fn hex_head(data: &[u8], limit: usize) -> String {
    use core::fmt::Write;
    let mut line = format!("{}:", data.len());
    for b in data.iter().take(limit) {
        let _ = write!(line, " {b:02x}");
    }
    if data.len() > limit {
        line.push_str(" ..");
    }
    line
}

impl Server {
    /// `width`×`height` — the desktop the session shows.
    #[must_use]
    pub fn new(host_key: HostKey, width: u16, height: u16) -> Self {
        Self {
            host_key,
            state: State::ConnectionRequest,
            raw_in: Vec::new(),
            raw_out: Vec::new(),
            tls: None,
            plain: Vec::new(),
            credssp: None,
            requested: 0,
            selected: 0,
            client: ClientData::default(),
            caps: ClientCaps::default(),
            events: Vec::new(),
            closed: None,
            logged_on: false,
            user: String::new(),
            width,
            height,
            planar: true,
            pointer_cache: 0,
            vc_parts: Vec::new(),
            trace: false,
            max_update: pdu::FP_MAX - 64,
            display_control: false,
            dyn_state: DynState::Idle,
            disp_channel: None,
            dyn_parts: None,
            gfx_wanted: false,
            gfx_codec: GfxCodec::RemoteFx,
            gfx_state: GfxState::Idle,
            gfx_caps: None,
            gfx_surface: None,
            gfx_next_surface: 0,
            gfx_frame: 0,
            gfx_acked: 0,
            gfx_suspended: false,
            monitors: Vec::new(),
            rfx: None,
        }
    }

    /// The session size, chosen by the service at [`Event::Connected`]
    /// (the client's size). Too late once the Demand Active went out (then
    /// [`Self::resize`]).
    pub fn set_size(&mut self, width: u16, height: u16) -> bool {
        if matches!(self.state, State::ConfirmActive | State::Finalize | State::Active | State::Done) || width == 0 || height == 0 {
            return false;
        }
        self.width = width;
        self.height = height;
        true
    }

    /// A new desktop size during the session (11.12, MS-RDPBCGR 1.3.1.3
    /// deactivation-reactivation): Deactivate All and a Demand Active at
    /// the new size; the client confirms, finalizes again, and
    /// [`Event::Active`] comes with the new size. `false` — not active now.
    pub fn resize(&mut self, width: u16, height: u16) -> bool {
        if self.state != State::Active || width == 0 || height == 0 {
            return false;
        }
        self.width = width;
        self.height = height;
        if self.gfx_state == GfxState::Ready {
            // 12.12: as Windows does with the graphics pipeline — Reset
            // Graphics and a new surface, no reactivation.
            self.gfx_new_surface();
            self.log(format!("GFX: the desktop is {width}x{height} now (Reset Graphics, surface {})", self.gfx_surface.unwrap_or(0)));
            self.events.push(Event::Active { width, height });
            return true;
        }
        self.send_io(&pdu::deactivate_all());
        let demand = pdu::demand_active(width, height);
        self.send_io(&demand);
        self.state = State::ConfirmActive;
        self.log(format!("deactivation-reactivation: the desktop is {width}x{height} now"));
        true
    }

    /// The session's monitors for the graphics pipeline (positions on the
    /// session desktop); takes effect with the next surface.
    pub fn set_monitors(&mut self, monitors: &[crate::dynvc::Monitor]) {
        self.monitors = monitors.iter().map(|m| (m.left, m.top, m.width, m.height, m.primary)).collect();
    }

    /// Frames go through the graphics pipeline (12.12).
    #[must_use]
    pub fn gfx_ready(&self) -> bool {
        self.gfx_state == GfxState::Ready
    }

    /// The graphics pipeline is being opened: the service waits with frames
    /// (a bitmap update before it would be drawn and then painted over).
    #[must_use]
    pub fn gfx_pending(&self) -> bool {
        self.state == State::Active && matches!(self.gfx_state, GfxState::Idle | GfxState::Creating | GfxState::Caps) && self.gfx_possible()
    }

    /// Frames sent and not acknowledged yet (0 when the client does not
    /// acknowledge).
    #[must_use]
    pub fn gfx_in_flight(&self) -> u32 {
        if self.gfx_state != GfxState::Ready || self.gfx_suspended { 0 } else { self.gfx_frame.wrapping_sub(self.gfx_acked) }
    }

    /// What the frames travel as now (for the log).
    #[must_use]
    pub fn codec_name(&self) -> &'static str {
        if self.gfx_ready() { self.gfx_codec.name() } else if self.planar { "bitmap/planar" } else { "bitmap/raw" }
    }

    /// The client said it can (early capability flag) and the service wants.
    fn gfx_possible(&self) -> bool {
        self.gfx_wanted && self.client.early_flags & gfx::EARLY_SUPPORT_GFX != 0 && self.gfx_state != GfxState::Off
    }

    /// Server PDUs of the graphics pipeline, one segmented message.
    fn send_gfx(&mut self, pdus: &[u8]) {
        let message = gfx::segmented(pdus);
        for piece in crate::dynvc::data_pdus(GFX_ID, &message) {
            self.send_channel("drdynvc", &piece);
        }
    }

    /// Reset Graphics at the session size and a fresh surface mapped onto it.
    fn gfx_new_surface(&mut self) {
        let mut pdus = Vec::new();
        if let Some(old) = self.gfx_surface.take() {
            pdus.extend_from_slice(&gfx::delete_surface(old));
        }
        let (w, h) = (self.width, self.height);
        let monitors = if self.monitors.is_empty() { vec![(0, 0, u32::from(w), u32::from(h), true)] } else { self.monitors.clone() };
        pdus.extend_from_slice(&gfx::reset_graphics(u32::from(w), u32::from(h), &monitors));
        let id = self.gfx_next_surface;
        self.gfx_next_surface = self.gfx_next_surface.wrapping_add(1);
        pdus.extend_from_slice(&gfx::create_surface(id, w, h));
        pdus.extend_from_slice(&gfx::map_surface_to_output(id, 0, 0));
        self.gfx_surface = Some(id);
        self.send_gfx(&pdus);
    }

    /// The graphics pipeline is not used (any more): bitmaps, the whole screen.
    fn gfx_off(&mut self, why: String) {
        let was = self.gfx_state;
        self.gfx_state = GfxState::Off;
        self.gfx_surface = None;
        self.log(format!("GFX: off ({why}); frames go as bitmap updates"));
        if was == GfxState::Ready || self.state == State::Active {
            self.events.push(Event::Refresh);
        }
    }

    /// A message of the client on the graphics channel.
    fn gfx_message(&mut self, data: &[u8]) {
        for pdu in gfx::parse_client(data) {
            match pdu {
                gfx::ClientPdu::CapsAdvertise(sets) => {
                    let names: Vec<String> = sets.iter().map(|s| format!("{} ({:#x})", s.name(), s.flags())).collect();
                    let Some(best) = gfx::choose(&sets).cloned() else {
                        self.gfx_off(format!("no capability version we know: {}", names.join(", ")));
                        continue;
                    };
                    self.send_gfx(&gfx::caps_confirm(&best));
                    // RemoteFX Progressive came with 8.1; an 8.0 client or a
                    // thin client (16 MB cache, «use RemoteFX») gets RemoteFX.
                    if self.gfx_codec == GfxCodec::Progressive && (best.version == 0x0008_0004 || best.flags() & gfx::CAPS_THINCLIENT != 0) {
                        self.gfx_codec = GfxCodec::RemoteFx;
                    }
                    self.log(format!(
                        "GFX: client capabilities {}; confirmed {}, AVC {}; codec {}",
                        names.join(", "),
                        best.name(),
                        if best.avc() { "possible" } else { "off" },
                        self.gfx_codec.name()
                    ));
                    self.gfx_caps = Some(best);
                    self.gfx_state = GfxState::Ready;
                    self.gfx_frame = 0;
                    self.gfx_acked = 0;
                    self.gfx_new_surface();
                    let (w, h) = (self.width, self.height);
                    self.log(format!("GFX: ready, surface {} of {w}x{h}", self.gfx_surface.unwrap_or(0)));
                    self.events.push(Event::Refresh);
                }
                gfx::ClientPdu::FrameAcknowledge { queue_depth, frame_id, .. } => {
                    self.gfx_suspended = queue_depth == gfx::SUSPEND_FRAME_ACKNOWLEDGEMENT;
                    if frame_id.wrapping_sub(self.gfx_acked) < 0x8000_0000 {
                        self.gfx_acked = frame_id;
                    }
                    self.events.push(Event::FrameAck { frame_id });
                }
                gfx::ClientPdu::CacheImportOffer { entries } => {
                    self.log(format!("GFX: cache import offer of {entries} entries; nothing imported"));
                    self.send_gfx(&gfx::cache_import_reply());
                }
                gfx::ClientPdu::QoeFrameAcknowledge => {}
                gfx::ClientPdu::Other(cmd) => self.log(format!("GFX: client PDU {cmd:#x} ignored")),
            }
        }
    }

    /// Display Control is open (the client sends its window's layout).
    #[must_use]
    pub fn display_control_open(&self) -> bool {
        self.dyn_state == DynState::Open
    }

    #[must_use]
    pub fn is_active(&self) -> bool {
        self.state == State::Active
    }

    /// Where the connection is (for the log when a client stops half way).
    #[must_use]
    pub fn stage(&self) -> String {
        format!("{:?}", self.state)
    }

    #[must_use]
    pub fn closed(&self) -> Option<&Closed> {
        self.closed.as_ref()
    }

    #[must_use]
    pub fn user(&self) -> &str {
        &self.user
    }

    #[must_use]
    pub fn client(&self) -> &ClientData {
        &self.client
    }

    #[must_use]
    pub fn size(&self) -> (u16, u16) {
        (self.width, self.height)
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        core::mem::take(&mut self.events)
    }

    /// Bytes to write to the socket.
    pub fn take_outgoing(&mut self) -> Vec<u8> {
        let mut out = core::mem::take(&mut self.raw_out);
        if let Some(tls) = self.tls.as_mut() {
            out.extend_from_slice(&tls.take_outgoing());
        }
        out
    }

    #[must_use]
    pub fn has_outgoing(&self) -> bool {
        !self.raw_out.is_empty() || self.tls.as_ref().is_some_and(TlsServer::has_outgoing)
    }

    fn log(&mut self, text: String) {
        self.events.push(Event::Log(text));
    }

    fn fail(&mut self, why: Closed) {
        if self.closed.is_none() {
            self.log(format!("connection ends: {why:?}"));
            self.closed = Some(why);
        }
        self.state = State::Done;
    }

    /// Encrypted send of one RDP PDU.
    fn send(&mut self, data: &[u8]) {
        if self.trace && self.state != State::Active {
            let line = format!("-> {:?} {}", self.state, hex_head(data, 96));
            self.log(line);
        }
        if let Some(tls) = self.tls.as_mut() {
            tls.send(data);
        }
    }

    /// Slow-path PDU on the I/O channel.
    fn send_io(&mut self, data: &[u8]) {
        let pdu = pdu::send_data(pdu::IO_CHANNEL, data);
        self.send(&pdu);
    }

    /// The service closes the session (shutdown, RDP turned off).
    pub fn disconnect(&mut self, error_info: u32) {
        if self.state == State::Active && error_info != 0 {
            self.send_io(&pdu::set_error_info(error_info));
        }
        if self.tls.as_ref().is_some_and(TlsServer::is_ready) {
            self.send(&pdu::disconnect_ultimatum());
            if let Some(tls) = self.tls.as_mut() {
                tls.close();
            }
        }
        if self.closed.is_none() {
            self.closed = Some(Closed::ByServer);
        }
        self.state = State::Done;
    }

    /// Bytes from the socket. `data` empty with `eof` — the peer closed.
    pub fn feed(&mut self, data: &[u8], host: &mut dyn Host) {
        if self.state == State::Done {
            return;
        }
        if self.tls.is_none() {
            self.raw_in.extend_from_slice(data);
            if self.state == State::ConnectionRequest {
                let Some((Frame::Tpkt, len)) = pdu::frame(&self.raw_in) else {
                    if self.raw_in.len() > 4 && self.raw_in[0] != 3 {
                        self.fail(Closed::Protocol(String::from("not RDP")));
                    }
                    return;
                };
                let frame: Vec<u8> = self.raw_in.drain(..len).collect();
                self.connection_request(&frame, host);
            }
            if self.state == State::Tls && !self.raw_in.is_empty() {
                let pending = core::mem::take(&mut self.raw_in);
                self.tls_feed(&pending, host);
            }
            return;
        }
        self.tls_feed(data, host);
    }

    fn tls_feed(&mut self, data: &[u8], host: &mut dyn Host) {
        let Some(tls) = self.tls.as_mut() else { return };
        let was_ready = tls.is_ready();
        if let Err(err) = tls.feed(data) {
            let why = match err {
                TlsError::Alert(0) => Closed::ByClient,
                TlsError::NoTls13 => Closed::Protocol(String::from("the client offers neither TLS 1.3 nor TLS 1.2 with ECDHE-ECDSA")),
                other => Closed::Protocol(format!("TLS: {other:?}")),
            };
            self.fail(why);
            return;
        }
        if !was_ready && tls.is_ready() {
            let suite = tls.suite_name();
            self.log(format!("TLS up: {suite}"));
            self.state = if self.selected & (pdu::PROTOCOL_HYBRID | pdu::PROTOCOL_HYBRID_EX) != 0 {
                let mut challenge = [0u8; 8];
                host.random(&mut challenge);
                let filetime = host.filetime();
                self.credssp = Some(CredSsp::new(self.host_key.public_key.clone(), challenge, filetime, host.machine()));
                State::CredSsp
            } else {
                State::ConnectInitial
            };
        }
        let plain = self.tls.as_mut().map(TlsServer::take_plaintext).unwrap_or_default();
        self.plain.extend_from_slice(&plain);
        self.process(host);
    }

    fn connection_request(&mut self, frame: &[u8], host: &mut dyn Host) {
        let Some(request) = pdu::parse_connection_request(frame) else {
            self.fail(Closed::Protocol(String::from("bad X.224 Connection Request")));
            return;
        };
        let requested = request.protocols.unwrap_or(pdu::PROTOCOL_RDP);
        self.requested = requested;
        let nla = host.nla_possible();
        self.selected = if requested & pdu::PROTOCOL_HYBRID_EX != 0 && nla {
            pdu::PROTOCOL_HYBRID_EX
        } else if requested & pdu::PROTOCOL_HYBRID != 0 && nla {
            pdu::PROTOCOL_HYBRID
        } else if requested & pdu::PROTOCOL_SSL != 0 {
            pdu::PROTOCOL_SSL
        } else {
            self.raw_out.extend_from_slice(&pdu::connection_failure(1));
            self.fail(Closed::Protocol(String::from("the client wants old RDP security without TLS")));
            return;
        };
        let cookie = request.cookie;
        let selected = self.selected;
        self.log(format!("X.224: cookie '{cookie}', requested {requested:#x}, selected {selected:#x} (NLA {})", if nla { "possible" } else { "impossible: no NT hash kept" }));
        self.raw_out.extend_from_slice(&pdu::connection_confirm(self.selected));
        let mut entropy = [0u8; 64];
        host.random(&mut entropy);
        self.tls = Some(TlsServer::new(self.host_key.clone(), entropy));
        self.state = State::Tls;
    }

    fn process(&mut self, host: &mut dyn Host) {
        loop {
            if self.state == State::Done {
                return;
            }
            if self.state == State::CredSsp {
                let Some(len) = credssp::complete(&self.plain) else { return };
                let request: Vec<u8> = self.plain.drain(..len).collect();
                self.credssp_step(&request, host);
                continue;
            }
            let Some((kind, len)) = pdu::frame(&self.plain) else { return };
            let frame: Vec<u8> = self.plain.drain(..len).collect();
            if self.trace && self.state != State::Active {
                // Client Info carries the password in clear (TLS logon):
                // only its headers go to the log.
                let limit = if self.state == State::ClientInfo { 20 } else { 96 };
                let line = format!("<- {:?} {}", self.state, hex_head(&frame, limit));
                self.log(line);
            }
            match kind {
                Frame::FastPath => {
                    for event in pdu::parse_fastpath_input(&frame) {
                        if self.state == State::Active {
                            self.events.push(Event::Input(event));
                        }
                    }
                }
                Frame::Tpkt => self.slow_path(&frame, host),
            }
        }
    }

    fn credssp_step(&mut self, request: &[u8], host: &mut dyn Host) {
        let Some(mut nla) = self.credssp.take() else { return };
        let outcome = nla.feed(request, |user, domain| host.nt_hash(user, domain));
        match outcome {
            Outcome::Reply(reply) => {
                self.send(&reply);
                self.credssp = Some(nla);
            }
            Outcome::Done { identity, password } => {
                self.log(format!("NLA: '{}' (domain '{}') authenticated with NTLMv2", identity.user, identity.domain));
                if self.selected == pdu::PROTOCOL_HYBRID_EX {
                    self.send(&0u32.to_le_bytes());
                }
                self.logged_on = true;
                self.user = identity.user.clone();
                self.events.push(Event::LoggedOn { user: identity.user, domain: identity.domain, password, nla: true });
                self.state = State::ConnectInitial;
            }
            Outcome::Refused { reply, reason, identity } => {
                if !reply.is_empty() {
                    self.send(&reply);
                }
                self.fail(Closed::LogonFailed(format!("NLA refused '{}': {reason:?}", identity.user)));
            }
            Outcome::Broken(why) => self.fail(Closed::Protocol(format!("CredSSP: {why}"))),
        }
    }

    fn slow_path(&mut self, frame: &[u8], host: &mut dyn Host) {
        let Some(payload) = pdu::x224_payload(frame) else {
            self.fail(Closed::Protocol(String::from("TPKT without X.224 data")));
            return;
        };
        match self.state {
            State::ConnectInitial => {
                let Some(client) = pdu::parse_connect_initial(payload) else {
                    self.fail(Closed::Protocol(String::from("bad MCS Connect-Initial")));
                    return;
                };
                self.log(format!(
                    "client '{}' build {}, asks {}x{} at {} bpp, channels {:?}, monitors {}",
                    client.client_name,
                    client.client_build,
                    client.width,
                    client.height,
                    client.high_color,
                    client.channels,
                    client.monitors.len()
                ));
                let response = pdu::connect_response(&client, self.requested);
                self.client = client;
                self.send(&pdu::x224_data(&response));
                self.state = State::Domain;
                self.events.push(Event::Connected);
            }
            _ => match pdu::parse_mcs(payload) {
                Some(Mcs::ErectDomain) => {}
                Some(Mcs::AttachUser) => self.send(&pdu::attach_user_confirm(pdu::user_channel(self.client.channels.len()))),
                Some(Mcs::ChannelJoin { channel }) => {
                    self.send(&pdu::channel_join_confirm(pdu::user_channel(self.client.channels.len()), channel));
                    if self.state == State::Domain {
                        self.state = State::ClientInfo;
                    }
                }
                Some(Mcs::SendData { channel, data }) => {
                    let data = data.to_vec();
                    if channel == pdu::IO_CHANNEL {
                        self.io_data(&data, host);
                    } else if let Some(name) = channel.checked_sub(pdu::FIRST_VC).and_then(|i| self.client.channels.get(usize::from(i))) {
                        let name = name.clone();
                        self.channel_chunk(channel, name, &data);
                    }
                }
                Some(Mcs::Disconnect) => self.fail(Closed::ByClient),
                Some(Mcs::Other(kind)) => self.log(format!("MCS PDU {kind} ignored")),
                None => self.fail(Closed::Protocol(String::from("bad MCS PDU"))),
            },
        }
    }

    /// A chunk of a static virtual channel (CHANNEL_PDU_HEADER: total
    /// length, flags FIRST 1 / LAST 2): whole messages become events.
    fn channel_chunk(&mut self, channel: u16, name: String, data: &[u8]) {
        let mut r = pdu::Le::new(data);
        let (Some(total), Some(flags)) = (r.u32(), r.u32()) else { return };
        let at = match self.vc_parts.iter().position(|(c, _)| *c == channel) {
            Some(at) => at,
            None => {
                self.vc_parts.push((channel, Vec::new()));
                self.vc_parts.len() - 1
            }
        };
        let buffer = &mut self.vc_parts[at].1;
        if flags & 1 != 0 {
            buffer.clear();
        }
        if buffer.len() + r.data.len() > 16 * 1024 * 1024 {
            buffer.clear();
            return;
        }
        buffer.extend_from_slice(r.data);
        if flags & 2 != 0 {
            let mut data = core::mem::take(buffer);
            data.truncate(total as usize);
            if name == "drdynvc" {
                self.dynvc_message(&data);
            } else {
                self.events.push(Event::Channel { name, data });
            }
        }
    }

    /// Open the dynamic channels once the session is up (Display Control).
    fn start_dynvc(&mut self) {
        if self.dyn_state != DynState::Idle {
            return;
        }
        if !self.gfx_possible() && self.gfx_state != GfxState::Off {
            self.gfx_state = GfxState::Off;
            let why = if self.gfx_wanted { "the client does not offer the graphics pipeline" } else { "turned off in the service" };
            self.log(format!("GFX: not used ({why}); frames go as bitmap updates"));
        }
        if !self.display_control && !self.gfx_possible() {
            return;
        }
        if !self.client.channels.iter().any(|c| c == "drdynvc") {
            self.dyn_state = DynState::Off;
            self.log(String::from("Display Control: the client has no drdynvc channel; the session keeps its size"));
            if self.gfx_possible() {
                self.gfx_off(String::from("no drdynvc channel"));
            }
            return;
        }
        self.dyn_state = DynState::Caps;
        self.send_channel("drdynvc", &crate::dynvc::caps_request());
    }

    /// A whole message of `drdynvc`.
    fn dynvc_message(&mut self, message: &[u8]) {
        use crate::dynvc::{self, Pdu};
        let Some(pdu) = dynvc::parse(message) else {
            self.log(String::from("drdynvc: a message that does not parse"));
            return;
        };
        match pdu {
            Pdu::Caps { version } => {
                if self.dyn_state == DynState::Caps {
                    self.dyn_state = DynState::Creating;
                    if self.display_control {
                        self.log(format!("drdynvc: client version {version}; opening {}", dynvc::DISPLAY_CONTROL));
                        self.send_channel("drdynvc", &dynvc::create_request(DISP_ID, dynvc::DISPLAY_CONTROL));
                    }
                    if self.gfx_possible() {
                        self.log(format!("drdynvc: client version {version}; opening {}", gfx::CHANNEL));
                        self.gfx_state = GfxState::Creating;
                        self.send_channel("drdynvc", &dynvc::create_request(GFX_ID, gfx::CHANNEL));
                    }
                }
            }
            Pdu::Created { id: GFX_ID, status } => {
                if self.gfx_state != GfxState::Creating {
                    return;
                }
                if status < 0 {
                    self.gfx_off(format!("the client refused the channel, {:#x}", status as u32));
                } else {
                    self.gfx_state = GfxState::Caps;
                    self.log(String::from("GFX: channel open, waiting for the client's capabilities"));
                }
            }
            Pdu::Created { id, status } => {
                if id != DISP_ID {
                    return;
                }
                if status < 0 {
                    self.dyn_state = DynState::Off;
                    self.log(format!("Display Control refused by the client ({:#x})", status as u32));
                    return;
                }
                self.dyn_state = DynState::Open;
                self.disp_channel = Some(id);
                // Up to 16 monitors of up to 8192x8192 points each.
                let caps = dynvc::disp_caps(16, 8192, 8192);
                self.send_channel("drdynvc", &dynvc::data(id, &caps));
                self.log(String::from("Display Control open: the session follows the client's window size"));
            }
            Pdu::DataFirst { id, total, data } => {
                if total as usize > 64 * 1024 {
                    return;
                }
                self.dyn_parts = Some((id, total as usize, data.to_vec()));
                self.dyn_complete();
            }
            Pdu::Data { id, data } => {
                if let Some((part_id, _, bytes)) = self.dyn_parts.as_mut() {
                    if *part_id == id {
                        bytes.extend_from_slice(data);
                        self.dyn_complete();
                        return;
                    }
                }
                let data = data.to_vec();
                self.dyn_data(id, &data);
            }
            Pdu::Close { id: GFX_ID } => {
                if !matches!(self.gfx_state, GfxState::Off | GfxState::Idle) {
                    self.send_channel("drdynvc", &dynvc::close(GFX_ID));
                    self.gfx_off(String::from("the client closed the channel"));
                }
            }
            Pdu::Close { id } => {
                if self.disp_channel == Some(id) {
                    self.disp_channel = None;
                    self.dyn_state = DynState::Off;
                    self.send_channel("drdynvc", &dynvc::close(id));
                    self.log(String::from("Display Control closed by the client"));
                }
            }
            Pdu::Other(cmd) => self.log(format!("drdynvc: command {cmd} ignored")),
        }
    }

    /// A message in pieces is whole: handle it.
    fn dyn_complete(&mut self) {
        let whole = self.dyn_parts.as_ref().is_some_and(|(_, total, bytes)| bytes.len() >= *total);
        if whole {
            if let Some((id, total, mut bytes)) = self.dyn_parts.take() {
                bytes.truncate(total);
                self.dyn_data(id, &bytes);
            }
        }
    }

    fn dyn_data(&mut self, id: u32, data: &[u8]) {
        if id == GFX_ID && matches!(self.gfx_state, GfxState::Caps | GfxState::Ready) {
            self.gfx_message(data);
            return;
        }
        if self.disp_channel != Some(id) {
            return;
        }
        match crate::dynvc::parse_monitor_layout(data) {
            Some(monitors) => {
                let list: Vec<String> = monitors.iter().map(|m| format!("{}x{} at {},{}{}", m.width, m.height, m.left, m.top, if m.primary { " primary" } else { "" })).collect();
                self.log(format!("Display Control: the client asks {}", list.join(", ")));
                self.events.push(Event::DisplayLayout(monitors));
            }
            None => self.log(format!("Display Control: {} bytes that are no monitor layout", data.len())),
        }
    }

    fn io_data(&mut self, data: &[u8], host: &mut dyn Host) {
        if self.state == State::ClientInfo {
            let Some(info) = pdu::parse_client_info(data) else {
                self.fail(Closed::Protocol(String::from("expected Client Info")));
                return;
            };
            if !self.logged_on {
                // TLS without NLA: the password is in Client Info.
                if info.user.is_empty() || info.password.is_empty() || !host.check_password(&info.user, &info.password) {
                    let who = info.user.clone();
                    self.log(format!("logon '{who}' refused (TLS, password from Client Info)"));
                    // License first so the client shows our error, not a protocol one.
                    self.send_io(&pdu::license_valid_client());
                    self.send_io(&pdu::set_error_info(0x0000_0009));
                    self.send(&pdu::disconnect_ultimatum());
                    self.fail(Closed::LogonFailed(format!("password of '{who}' does not match")));
                    return;
                }
                self.logged_on = true;
                self.user = info.user.clone();
                self.log(format!("'{}' authenticated by password (TLS, no NLA)", info.user));
                self.events.push(Event::LoggedOn { user: info.user, domain: info.domain, password: info.password, nla: false });
            }
            self.send_io(&pdu::license_valid_client());
            let demand = pdu::demand_active(self.width, self.height);
            self.send_io(&demand);
            self.state = State::ConfirmActive;
            return;
        }
        let Some((kind, body)) = pdu::parse_share_control(data) else {
            self.log(String::from("unparsed I/O PDU"));
            return;
        };
        match kind {
            0 => {}
            pdu::PDUTYPE_CONFIRMACTIVE => {
                let caps = pdu::parse_confirm_active(body).unwrap_or_default();
                self.log(format!(
                    "Confirm Active: {} bpp, fast-path output {}, multifragment {}, pointer cache {}",
                    caps.bpp, caps.fastpath_output, caps.multifragment, caps.color_pointer_cache
                ));
                self.caps = caps;
                self.pointer_cache = caps.color_pointer_cache.min(25);
                self.state = State::Finalize;
            }
            pdu::PDUTYPE_DATA => {
                let Some((kind2, data)) = pdu::parse_share_data(body) else { return };
                self.data_pdu(kind2, data);
            }
            other => self.log(format!("share PDU {other} ignored")),
        }
    }

    fn data_pdu(&mut self, kind: u8, data: &[u8]) {
        match kind {
            pdu::PDUTYPE2_SYNCHRONIZE | pdu::PDUTYPE2_CONTROL => {}
            43 => {} // persistent key list
            pdu::PDUTYPE2_FONTLIST => {
                self.send_io(&pdu::synchronize());
                let user = pdu::user_channel(self.client.channels.len());
                self.send_io(&pdu::control(4, user));
                self.send_io(&pdu::control(2, user));
                self.send_io(&pdu::font_map());
                if self.state == State::Finalize {
                    self.state = State::Active;
                    let (width, height) = (self.width, self.height);
                    self.log(format!("session active, {width}x{height}"));
                    self.events.push(Event::Active { width, height });
                    self.start_dynvc();
                }
            }
            pdu::PDUTYPE2_INPUT => {
                for event in pdu::parse_slowpath_input(data) {
                    self.events.push(Event::Input(event));
                }
            }
            pdu::PDUTYPE2_REFRESH_RECT => self.events.push(Event::Refresh),
            pdu::PDUTYPE2_SUPPRESS_OUTPUT => {
                let suppress = data.first() == Some(&0);
                self.events.push(Event::Suppress(suppress));
                if !suppress {
                    self.events.push(Event::Refresh);
                }
            }
            pdu::PDUTYPE2_SHUTDOWN_REQUEST => {
                // Windows asks "log off?"; we simply end the connection.
                self.send(&pdu::disconnect_ultimatum());
                self.fail(Closed::ByClient);
            }
            other => self.log(format!("data PDU {other} ignored")),
        }
    }

    // -----------------------------------------------------------------------
    // Output
    // -----------------------------------------------------------------------

    /// Send these rectangles of `frame` (`stride` pixels per row, `0x00RRGGBB`).
    /// Returns bytes queued.
    pub fn send_bitmaps(&mut self, rects: &[Rect], frame: &[u32], stride: usize) -> usize {
        if self.state != State::Active {
            return 0;
        }
        let mut queued = 0;
        let mut batch: Vec<Vec<u8>> = Vec::new();
        let mut batch_bytes = 0;
        let limit = self.max_update.min(pdu::FP_MAX - 64);
        for &rect in rects {
            let encoded = bitmap::encode(rect, frame, stride, self.planar);
            if encoded.len() + 16 > limit {
                // Too big for one PDU even alone: split by rows.
                let half = rect.h / 2;
                if half == 0 {
                    continue;
                }
                let top = Rect { h: half, ..rect };
                let bottom = Rect { y: rect.y + half, h: rect.h - half, ..rect };
                queued += self.send_bitmaps(&[top, bottom], frame, stride);
                continue;
            }
            if batch_bytes + encoded.len() + 4 > limit && !batch.is_empty() {
                queued += self.flush_batch(&batch);
                batch.clear();
                batch_bytes = 0;
            }
            batch_bytes += encoded.len();
            batch.push(encoded);
        }
        if !batch.is_empty() {
            queued += self.flush_batch(&batch);
        }
        queued
    }

    /// 12.12: the changed rectangles (64×64 tiles or smaller at the edges)
    /// of `frame` (`stride` points per row) to the client — one frame of the
    /// graphics pipeline when it is up (its id is the answer; the client
    /// acknowledges it, [`Event::FrameAck`]), else bitmap updates.
    pub fn send_frame(&mut self, rects: &[Rect], frame: &[u32], stride: usize, ms_of_day: u64) -> Option<u32> {
        self.send_frame_as(rects, frame, stride, ms_of_day, None)
    }

    /// 12.12: the second pass over tiles that stopped changing after a lossy
    /// frame: planar (exact) where it is small — text, the interface — and
    /// RemoteFX with every band whole ([`crate::rfx::QUANT_FINE`]) where
    /// planar would be big (photos, gradients). One frame; its id.
    pub fn send_refine(&mut self, rects: &[Rect], frame: &[u32], stride: usize, ms_of_day: u64) -> Option<u32> {
        /// Planar of a 64×64 tile up to this size goes as it is.
        const PLANAR_MAX: usize = 6 * 1024;
        let surface = self.gfx_surface.filter(|_| self.gfx_ready() && self.state == State::Active)?;
        let (w, h) = (stride, frame.len() / stride.max(1));
        self.gfx_frame = self.gfx_frame.wrapping_add(1);
        let id = self.gfx_frame;
        let mut pdus = gfx::start_frame(id, ms_of_day);
        let mut fine = Vec::new();
        for r in rects {
            let data = bitmap::planar_top_down(*r, frame, stride);
            if data.len() <= PLANAR_MAX {
                pdus.extend_from_slice(&gfx::wire_to_surface_1(surface, gfx::CODEC_PLANAR, (r.x, r.y, r.x + r.w, r.y + r.h), &data));
            } else {
                fine.push(*r);
            }
            if pdus.len() > 512 * 1024 {
                self.send_gfx(&pdus);
                pdus.clear();
            }
        }
        if !fine.is_empty() {
            let mut encoder = self.rfx.take().unwrap_or_default();
            let quant = core::mem::replace(&mut encoder.quant, crate::rfx::QUANT_FINE);
            for chunk in fine.chunks(64) {
                if self.gfx_codec == GfxCodec::RemoteFx {
                    let message = encoder.message(chunk, frame, stride, w, h, id);
                    pdus.extend_from_slice(&gfx::wire_to_surface_1(surface, gfx::CODEC_CAVIDEO, message.dest, &message.data));
                } else {
                    let stream = encoder.progressive(chunk, frame, stride, w, h, id);
                    pdus.extend_from_slice(&gfx::wire_to_surface_2(surface, gfx::CODEC_CAPROGRESSIVE, 1, &stream));
                }
                if pdus.len() > 512 * 1024 {
                    self.send_gfx(&pdus);
                    pdus.clear();
                }
            }
            encoder.quant = quant;
            self.rfx = Some(encoder);
        }
        pdus.extend_from_slice(&gfx::end_frame(id));
        self.send_gfx(&pdus);
        Some(id)
    }

    /// [`Self::send_frame`] with another codec of the pipeline than
    /// [`Self::gfx_codec`] (the lossless pass over RemoteFX tiles).
    pub fn send_frame_as(&mut self, rects: &[Rect], frame: &[u32], stride: usize, ms_of_day: u64, codec: Option<GfxCodec>) -> Option<u32> {
        if self.state != State::Active {
            return None;
        }
        let Some(surface) = self.gfx_surface.filter(|_| self.gfx_ready()) else {
            self.send_bitmaps(rects, frame, stride);
            return None;
        };
        let (w, h) = (stride, frame.len() / stride.max(1));
        self.gfx_frame = self.gfx_frame.wrapping_add(1);
        let id = self.gfx_frame;
        let mut pdus = gfx::start_frame(id, ms_of_day);
        // Big frames go in several messages (each still one frame).
        const FLUSH: usize = 512 * 1024;
        match codec.unwrap_or(self.gfx_codec) {
            GfxCodec::RemoteFx => {
                let mut encoder = self.rfx.take().unwrap_or_default();
                for chunk in rects.chunks(64) {
                    let message = encoder.message(chunk, frame, stride, w, h, id);
                    pdus.extend_from_slice(&gfx::wire_to_surface_1(surface, gfx::CODEC_CAVIDEO, message.dest, &message.data));
                    if pdus.len() > FLUSH {
                        self.send_gfx(&pdus);
                        pdus.clear();
                    }
                }
                self.rfx = Some(encoder);
            }
            GfxCodec::Progressive => {
                let mut encoder = self.rfx.take().unwrap_or_default();
                for chunk in rects.chunks(64) {
                    let stream = encoder.progressive(chunk, frame, stride, w, h, id);
                    pdus.extend_from_slice(&gfx::wire_to_surface_2(surface, gfx::CODEC_CAPROGRESSIVE, 1, &stream));
                    if pdus.len() > FLUSH {
                        self.send_gfx(&pdus);
                        pdus.clear();
                    }
                }
                self.rfx = Some(encoder);
            }
            GfxCodec::Planar => {
                for r in rects {
                    let data = bitmap::planar_top_down(*r, frame, stride);
                    pdus.extend_from_slice(&gfx::wire_to_surface_1(surface, gfx::CODEC_PLANAR, (r.x, r.y, r.x + r.w, r.y + r.h), &data));
                    if pdus.len() > FLUSH {
                        self.send_gfx(&pdus);
                        pdus.clear();
                    }
                }
            }
        }
        pdus.extend_from_slice(&gfx::end_frame(id));
        self.send_gfx(&pdus);
        Some(id)
    }

    fn flush_batch(&mut self, batch: &[Vec<u8>]) -> usize {
        let update = bitmap::update(batch);
        let pdu = pdu::fastpath_update(pdu::FP_BITMAP, &update);
        let len = pdu.len();
        self.send(&pdu);
        len
    }

    /// Pointer position (desktop coordinates).
    pub fn send_pointer_position(&mut self, x: u16, y: u16) {
        if self.state == State::Active {
            let mut d = pdu::Out::default();
            d.u16(x).u16(y);
            let pdu = pdu::fastpath_update(pdu::FP_PTR_POSITION, &d.0);
            self.send(&pdu);
        }
    }

    /// Hide the pointer.
    pub fn send_pointer_hidden(&mut self) {
        if self.state == State::Active {
            let pdu = pdu::fastpath_update(pdu::FP_PTR_NULL, &[]);
            self.send(&pdu);
        }
    }

    /// A new pointer picture: `pixels` `0xAARRGGBB` straight alpha, rows top
    /// down, `w`×`h` (up to 96), hotspot `hx, hy`; cached in slot `slot`.
    pub fn send_pointer(&mut self, slot: u16, w: u16, h: u16, hx: u16, hy: u16, pixels: &[u32]) {
        if self.state != State::Active || w == 0 || h == 0 {
            return;
        }
        let (ow, oh) = (w.min(96), h.min(96));
        // A big picture (96x96 at 32 bits is 37 KiB) goes in fragments when
        // the client takes them (multifragment size); otherwise it is scaled
        // down to fit one PDU, nearest point.
        let size = |w: u16, h: u16| usize::from(w) * usize::from(h) * 4 + usize::from(w).div_ceil(16) * 2 * usize::from(h) + 32;
        let fragments = self.caps.multifragment as usize >= size(ow, oh);
        let fits = |w: u16, h: u16| fragments || size(w, h) <= pdu::FP_MAX - 16;
        let (mut w, mut h) = (ow, oh);
        let mut scale = 64u32;
        while !fits(w, h) && scale > 8 {
            scale -= 1;
            w = ((u32::from(ow) * scale / 64) as u16).max(1);
            h = ((u32::from(oh) * scale / 64) as u16).max(1);
        }
        let (hx, hy) = if (w, h) == (ow, oh) {
            (hx, hy)
        } else {
            ((u32::from(hx) * u32::from(w) / u32::from(ow)) as u16, (u32::from(hy) * u32::from(h) / u32::from(oh)) as u16)
        };
        let mut xor = Vec::with_capacity(usize::from(w) * usize::from(h) * 4);
        for row in (0..usize::from(h)).rev() {
            let source_row = row * usize::from(oh) / usize::from(h);
            for col in 0..usize::from(w) {
                let source_col = col * usize::from(ow) / usize::from(w);
                let p = pixels.get(source_row * usize::from(ow) + source_col).copied().unwrap_or(0);
                xor.extend_from_slice(&p.to_le_bytes());
            }
        }
        // AND mask: 1 bpp rows padded to 2 bytes; zero = use the XOR pixel.
        let and_stride = usize::from(w).div_ceil(16) * 2;
        let and = vec![0u8; and_stride * usize::from(h)];
        let mut d = pdu::Out::default();
        let large = w > 32 || h > 32;
        if large && self.caps.large_pointer {
            d.u16(32).u16(slot).u16(hx).u16(hy).u16(w).u16(h).u32(and.len() as u32).u32(xor.len() as u32);
        } else {
            d.u16(32).u16(slot).u16(hx).u16(hy).u16(w).u16(h).u16(and.len() as u16).u16(xor.len() as u16);
        }
        d.bytes(&xor).bytes(&and).u8(0);
        let code = if large && self.caps.large_pointer { pdu::FP_PTR_LARGE } else { pdu::FP_PTR_NEW };
        for piece in pdu::fastpath_fragmented(code, &d.0) {
            self.send(&piece);
        }
    }

    /// Use a pointer picture sent before (slot of [`Server::send_pointer`]).
    pub fn send_pointer_cached(&mut self, slot: u16) {
        if self.state == State::Active {
            let pdu = pdu::fastpath_update(pdu::FP_PTR_CACHED, &slot.to_le_bytes());
            self.send(&pdu);
        }
    }

    /// Cached pointer slots the client has (0 — pointer pictures not sent).
    #[must_use]
    pub fn pointer_slots(&self) -> u16 {
        self.pointer_cache
    }

    /// Data on a static virtual channel by name (with the channel PDU header:
    /// total length, flags FIRST|LAST, then `data`).
    pub fn send_channel(&mut self, name: &str, data: &[u8]) {
        let Some(index) = self.client.channels.iter().position(|c| c == name) else { return };
        let channel = pdu::FIRST_VC + index as u16;
        let show = self.client.channel_options.get(index).is_some_and(|o| o & OPTION_SHOW_PROTOCOL != 0);
        for (i, chunk) in data.chunks(1600).enumerate() {
            let mut flags = if show { FLAG_SHOW_PROTOCOL } else { 0 };
            if i == 0 {
                flags |= 1;
            }
            if (i + 1) * 1600 >= data.len() {
                flags |= 2;
            }
            let mut d = pdu::Out::default();
            d.u32(data.len() as u32).u32(flags).bytes(chunk);
            let pdu = pdu::send_data(channel, &d.0);
            self.send(&pdu);
        }
    }
}
