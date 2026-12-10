//! An icon in the tray.
//!
//! **State of v1: not available.** The tray belongs to the desktop and has no
//! system call for programs yet; [`TrayIcon::create`] answers
//! [`Error::Unsupported`]. The type is here so that a program can be written
//! once (`if let Ok(icon) = TrayIcon::create(..)`) and starts showing its icon
//! when the system learns it. The programs of the system that sit in the tray
//! (recorder, clock) are part of the desktop.

use crate::{Error, Result};

/// A tray icon.
#[derive(Debug)]
pub struct TrayIcon {
    _private: (),
}

impl TrayIcon {
    /// Put an icon with a tooltip into the tray. `icon` is a picture in FIMG
    /// format (up to 128x128). v1: always [`Error::Unsupported`].
    pub fn create(tooltip: &str, icon: &[u8]) -> Result<Self> {
        let _ = (tooltip, icon);
        Err(Error::Unsupported)
    }

    /// Change the tooltip.
    pub fn set_tooltip(&mut self, tooltip: &str) -> Result<()> {
        let _ = tooltip;
        Err(Error::Unsupported)
    }

    /// Take the next click on the icon, if any (`true` - left click).
    pub fn poll_click(&mut self) -> Option<bool> {
        None
    }
}
