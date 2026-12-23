//! The offer on FossAi (FreeOS).
//!
//! The system clipboard (`SYS_CLIPBOARD`) holds text; HTML and pictures stay with our arboard
//! stand-in inside the program. So a copy is what arboard writes, and nothing goes beside it.

use super::{Plan, arboard_write};
use crate::clipboard::types::{ClipboardError, TEXT};

pub(super) struct State;

impl State {
    pub(super) fn new() -> Self {
        Self
    }

    pub(super) fn forget(&mut self) {}
}

pub(super) fn write(handle: &mut arboard::Clipboard, _state: &mut State, plan: &Plan<'_>, _owner: &[u8]) -> Result<usize, ClipboardError> {
    // The formats arboard can't hold are dropped: the text or the bitmap still carries the copy.
    let _ = (&plan.rtf, &plan.mathml);
    let _ = plan.picture.as_ref().and_then(|picture| picture.png);
    arboard_write(handle, plan).map(|(index, _)| index)
}

pub(super) fn rtf(_state: &mut State, _limit: u64) -> Result<Option<Vec<u8>>, ClipboardError> {
    Ok(None)
}

pub(super) fn encoded(_state: &mut State, _mime: &str, _limit: u64) -> Result<Option<Vec<u8>>, ClipboardError> {
    Ok(None)
}

pub(super) fn formats(_state: &mut State) -> Vec<String> {
    let text = arboard::Clipboard::new().and_then(|mut board| board.get_text()).is_ok_and(|text| !text.is_empty());
    if text { vec![TEXT.to_owned()] } else { Vec::new() }
}

pub(super) fn holds_encoded(_state: &mut State, mime: &str) -> Option<bool> {
    (mime != TEXT).then_some(false)
}

/// The system does not say who wrote the clipboard.
pub(super) fn owns(_state: &mut State, _owner: &[u8]) -> Option<bool> {
    None
}
