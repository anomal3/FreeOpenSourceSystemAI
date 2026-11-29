//! The clipboard channel `cliprdr` (MS-RDPECLIP), text only: copy on the
//! client, paste on FossAi and the other way round.
//!
//! ```text
//!   server: Capabilities, Monitor Ready
//!   client: Capabilities, Format List        server: Format List Response
//!   (client copied text)  Format List [13]   server: Response, Data Request 13
//!   client: Data Response (UTF-16)           -> FossAi clipboard
//!   (FossAi copied text)  server: Format List [13]
//!   client: Data Request 13                  server: Data Response (UTF-16)
//! ```

use alloc::string::String;
use alloc::vec::Vec;

use crate::crypto::{from_utf16, utf16};
use crate::pdu::{Le, Out};

const MONITOR_READY: u16 = 0x0001;
const FORMAT_LIST: u16 = 0x0002;
const FORMAT_LIST_RESPONSE: u16 = 0x0003;
const DATA_REQUEST: u16 = 0x0004;
const DATA_RESPONSE: u16 = 0x0005;
const CLIP_CAPS: u16 = 0x0007;
const RESPONSE_OK: u16 = 0x0001;
const RESPONSE_FAIL: u16 = 0x0002;
const USE_LONG_FORMAT_NAMES: u32 = 0x0002;
/// CF_UNICODETEXT.
const UNICODE_TEXT: u32 = 13;

fn message(kind: u16, flags: u16, data: &[u8]) -> Vec<u8> {
    let mut out = Out::default();
    out.u16(kind).u16(flags).u32(data.len() as u32).bytes(data);
    out.0
}

/// What the service has to do after a message of the client.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    /// Send these messages on the channel.
    Send(Vec<Vec<u8>>),
    /// The client copied text: put it on the FossAi clipboard.
    RemoteText(String),
    /// The client pastes: answer with [`Clipboard::text_response`].
    WantLocalText,
    Nothing,
}

#[derive(Default)]
pub struct Clipboard {
    long_names: bool,
    /// The client said it has text; asked for once per Format List.
    asked: bool,
}

impl Clipboard {
    /// What the server says first, when the channel is up.
    #[must_use]
    pub fn start(&self) -> Vec<Vec<u8>> {
        let mut caps = Out::default();
        caps.u16(1).u16(0).u16(1).u16(12).u32(2).u32(USE_LONG_FORMAT_NAMES);
        vec![message(CLIP_CAPS, 0, &caps.0), message(MONITOR_READY, 0, &[])]
    }

    /// FossAi has new text on its clipboard: offer it.
    #[must_use]
    pub fn offer_text(&self) -> Vec<u8> {
        let mut list = Out::default();
        list.u32(UNICODE_TEXT);
        if self.long_names {
            list.u16(0);
        } else {
            list.zeros(32);
        }
        message(FORMAT_LIST, 0, &list.0)
    }

    /// Answer to the client's Data Request.
    #[must_use]
    pub fn text_response(&self, text: Option<&str>) -> Vec<u8> {
        match text {
            Some(text) => {
                let mut data = utf16(&text.replace("\r\n", "\n").replace('\n', "\r\n"));
                data.extend_from_slice(&[0, 0]);
                message(DATA_RESPONSE, RESPONSE_OK, &data)
            }
            None => message(DATA_RESPONSE, RESPONSE_FAIL, &[]),
        }
    }

    /// A complete message from the client.
    pub fn on_message(&mut self, data: &[u8]) -> Action {
        let mut r = Le::new(data);
        let (Some(kind), Some(flags), Some(len)) = (r.u16(), r.u16(), r.u32()) else { return Action::Nothing };
        let body = r.data.get(..len as usize).unwrap_or(r.data);
        match kind {
            CLIP_CAPS => {
                // One general capability set: version, flags.
                let mut c = Le::new(body);
                let count = c.u16().unwrap_or(0);
                c.u16();
                for _ in 0..count {
                    let (Some(set), Some(set_len)) = (c.u16(), c.u16()) else { break };
                    let set_body = c.take(usize::from(set_len).saturating_sub(4)).unwrap_or(&[]);
                    if set == 1 {
                        let mut g = Le::new(set_body);
                        g.u32();
                        self.long_names = g.u32().is_some_and(|f| f & USE_LONG_FORMAT_NAMES != 0);
                    }
                }
                Action::Nothing
            }
            FORMAT_LIST => {
                let has_text = self.formats(body).contains(&UNICODE_TEXT);
                let mut replies = vec![message(FORMAT_LIST_RESPONSE, RESPONSE_OK, &[])];
                self.asked = has_text;
                if has_text {
                    replies.push(message(DATA_REQUEST, 0, &UNICODE_TEXT.to_le_bytes()));
                }
                Action::Send(replies)
            }
            DATA_REQUEST => {
                let format = Le::new(body).u32().unwrap_or(0);
                if format == UNICODE_TEXT { Action::WantLocalText } else { Action::Send(vec![self.text_response(None)]) }
            }
            DATA_RESPONSE if self.asked => {
                self.asked = false;
                if flags & RESPONSE_OK == 0 {
                    return Action::Nothing;
                }
                let end = body.chunks_exact(2).position(|p| p == [0, 0]).map_or(body.len() & !1, |i| i * 2);
                Action::RemoteText(from_utf16(&body[..end]).replace("\r\n", "\n"))
            }
            _ => Action::Nothing,
        }
    }

    fn formats(&self, body: &[u8]) -> Vec<u32> {
        let mut ids = Vec::new();
        let mut r = Le::new(body);
        while let Some(id) = r.u32() {
            ids.push(id);
            if self.long_names {
                // Name: UTF-16 up to and with a zero unit.
                loop {
                    match r.u16() {
                        Some(0) | None => break,
                        Some(_) => {}
                    }
                }
            } else if r.skip(32).is_none() {
                break;
            }
        }
        ids
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_copies_text() {
        let mut clip = Clipboard::default();
        let mut caps = Out::default();
        caps.u16(1).u16(0).u16(1).u16(12).u32(2).u32(USE_LONG_FORMAT_NAMES);
        assert_eq!(clip.on_message(&message(CLIP_CAPS, 0, &caps.0)), Action::Nothing);
        let mut list = Out::default();
        list.u32(49_000).bytes(&utf16("HTML Format")).u16(0).u32(UNICODE_TEXT).u16(0);
        let Action::Send(replies) = clip.on_message(&message(FORMAT_LIST, 0, &list.0)) else { panic!() };
        assert_eq!(replies.len(), 2);
        let mut text = utf16("привет\r\nмир");
        text.extend_from_slice(&[0, 0]);
        assert_eq!(clip.on_message(&message(DATA_RESPONSE, RESPONSE_OK, &text)), Action::RemoteText(String::from("привет\nмир")));
        assert_eq!(clip.on_message(&message(DATA_REQUEST, 0, &UNICODE_TEXT.to_le_bytes())), Action::WantLocalText);
    }
}
