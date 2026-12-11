//! Clipboard redirection, client side (MS-RDPECLIP): text both ways.
//!
//! The remote side's text is fetched as soon as it is announced (a Format
//! List with `CF_UNICODETEXT`): copy there, paste here, without the client
//! having to know when the person pastes. Our text is announced when the
//! system clipboard changes and sent when the server asks for it.

use alloc::string::String;
use alloc::vec::Vec;

use rdp::crypto::utf16;

use crate::pdu::{Rd, Wr};

const MONITOR_READY: u16 = 0x0001;
const FORMAT_LIST: u16 = 0x0002;
const FORMAT_LIST_RESPONSE: u16 = 0x0003;
const DATA_REQUEST: u16 = 0x0004;
const DATA_RESPONSE: u16 = 0x0005;
const CLIP_CAPS: u16 = 0x0007;
const RESPONSE_OK: u16 = 0x0001;
const RESPONSE_FAIL: u16 = 0x0002;
const USE_LONG_FORMAT_NAMES: u32 = 0x0002;

const CF_TEXT: u32 = 1;
const CF_UNICODETEXT: u32 = 13;

/// What the program should do after a message of the server.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    None,
    /// Send these channel messages.
    Send(Vec<Vec<u8>>),
    /// The server asks for our text: answer with [`Clipboard::text_response`].
    WantText,
    /// The remote clipboard holds this text now.
    Text(String),
}

#[derive(Default)]
pub struct Clipboard {
    long_names: bool,
    ready: bool,
    /// The format we asked the server for.
    asked: u32,
}

fn message(kind: u16, flags: u16, body: &[u8]) -> Vec<u8> {
    let mut w = Wr::default();
    w.u16(kind).u16(flags).u32(body.len() as u32).bytes(body);
    w.0
}

impl Clipboard {
    /// The channel is up (Monitor Ready came).
    #[must_use]
    pub fn ready(&self) -> bool {
        self.ready
    }

    /// Format List announcing that we have text (or nothing).
    #[must_use]
    pub fn offer_text(&self, have_text: bool) -> Vec<u8> {
        let mut body = Wr::default();
        if have_text {
            if self.long_names {
                body.u32(CF_UNICODETEXT).u16(0);
            } else {
                body.u32(CF_UNICODETEXT).zeros(32);
            }
        }
        message(FORMAT_LIST, 0, &body.0)
    }

    /// Format Data Response with our text (`None` — we have none).
    #[must_use]
    pub fn text_response(&self, text: Option<&str>) -> Vec<u8> {
        match text {
            Some(text) => {
                let mut body = utf16(&text.replace('\n', "\r\n").replace("\r\r\n", "\r\n"));
                body.extend_from_slice(&[0, 0]);
                message(DATA_RESPONSE, RESPONSE_OK, &body)
            }
            None => message(DATA_RESPONSE, RESPONSE_FAIL, &[]),
        }
    }

    /// One whole message of the server; `have_text` — does our clipboard
    /// hold text now (for the first Format List).
    pub fn on_message(&mut self, data: &[u8], have_text: bool) -> Action {
        let mut r = Rd::new(data);
        let (Some(kind), Some(flags), Some(len)) = (r.u16(), r.u16(), r.u32()) else { return Action::None };
        let body = r.take(len as usize).unwrap_or(r.data);
        match kind {
            CLIP_CAPS => {
                // cCapabilitiesSets, pad, then general: type, len, version, flags.
                let mut c = Rd::new(body);
                let _count = c.u16();
                let _pad = c.u16();
                let _kind = c.u16();
                let _len = c.u16();
                let _version = c.u32();
                self.long_names = c.u32().is_some_and(|f| f & USE_LONG_FORMAT_NAMES != 0);
                Action::None
            }
            MONITOR_READY => {
                self.ready = true;
                let mut caps = Wr::default();
                caps.u16(1).u16(0).u16(1).u16(12).u32(2).u32(if self.long_names { USE_LONG_FORMAT_NAMES } else { 0 });
                Action::Send(alloc::vec![message(CLIP_CAPS, 0, &caps.0), self.offer_text(have_text)])
            }
            FORMAT_LIST => {
                let formats = self.formats(body);
                let mut out = alloc::vec![message(FORMAT_LIST_RESPONSE, RESPONSE_OK, &[])];
                let wanted = if formats.contains(&CF_UNICODETEXT) {
                    Some(CF_UNICODETEXT)
                } else if formats.contains(&CF_TEXT) {
                    Some(CF_TEXT)
                } else {
                    None
                };
                if let Some(format) = wanted {
                    self.asked = format;
                    out.push(message(DATA_REQUEST, 0, &format.to_le_bytes()));
                }
                Action::Send(out)
            }
            DATA_REQUEST => {
                let format = Rd::new(body).u32().unwrap_or(0);
                if format == CF_UNICODETEXT || format == CF_TEXT {
                    Action::WantText
                } else {
                    Action::Send(alloc::vec![self.text_response(None)])
                }
            }
            DATA_RESPONSE if flags & RESPONSE_OK != 0 => {
                let text = if self.asked == CF_TEXT {
                    String::from_utf8_lossy(body).into_owned()
                } else {
                    let units: Vec<u16> = body.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                    char::decode_utf16(units).map(|c| c.unwrap_or('\u{FFFD}')).collect()
                };
                let text = text.trim_end_matches('\0').replace("\r\n", "\n");
                Action::Text(text)
            }
            _ => Action::None,
        }
    }

    /// Format IDs of a Format List.
    fn formats(&self, body: &[u8]) -> Vec<u32> {
        let mut out = Vec::new();
        let mut r = Rd::new(body);
        if self.long_names {
            while let Some(id) = r.u32() {
                out.push(id);
                // Skip the zero-terminated UTF-16 name.
                while let Some(unit) = r.u16() {
                    if unit == 0 {
                        break;
                    }
                }
            }
        } else {
            while let Some(id) = r.u32() {
                out.push(id);
                if r.skip(32).is_none() {
                    break;
                }
            }
        }
        out
    }
}
