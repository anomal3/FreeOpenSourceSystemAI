//! Desktop notifications for Linux programs (29.11.2026): `/dev/fossai-notify`.
//!
//! `fossai-portal` owns `org.freedesktop.Notifications` on the session bus
//! (Chromium, any GLib/libnotify program) and posts every notification here;
//! the desktop shows it as its own card over the tray (`ui::appnote`).
//!
//! | request                       | argument                          | answer        |
//! |-------------------------------|-----------------------------------|---------------|
//! | `FOSSAI_NOTE_POST` (`N`, 1)   | `CapNote` in/out (`id` out)       | 0             |
//! | `FOSSAI_NOTE_POLL` (`N`, 2)   | `CapNoteEvent` out                | 0 / `ENODATA` |
//! | `FOSSAI_NOTE_CLOSE` (`N`, 3)  | the argument itself: the number   | 0             |
//!
//! The picture of `CapNote` is FIMG bytes at `icon` (`icon_len`, up to
//! 256 KiB). Answers belong to the open that posted: closing it forgets them.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::any::Any;

use super::e;
use super::ipc::get;
use crate::ui::appnote::{self, CapNote};
use crate::user::files::Object;

const ENODATA: i64 = 61;

/// The node.
pub const PATH: &str = "/dev/fossai-notify";

const POST: usize = 1;
const POLL: usize = 2;
const CLOSE: usize = 3;

/// The biggest picture read.
const ICON_MAX: usize = 256 * 1024;

struct Device;

impl Object for Device {
    fn read(&self, _buf: &mut [u8]) -> Result<usize, i64> {
        Ok(0)
    }
    fn write(&self, _data: &[u8]) -> Result<usize, i64> {
        Err(-e::EINVAL)
    }
    fn readiness(&self) -> (bool, bool, bool) {
        (true, false, false)
    }
    fn mode(&self) -> u32 {
        0o020_000 // S_IFCHR
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        appnote::forget(key_of(self));
    }
}

fn key_of(device: &Device) -> usize {
    core::ptr::from_ref(device) as usize
}

/// Is `linux` the node (for `stat`/`access`).
#[must_use]
pub fn exists(linux: &str) -> bool {
    linux == PATH
}

/// Open the node; `None` — not this path.
pub fn open(linux: &str, flags: usize) -> Option<i64> {
    const O_CLOEXEC: usize = 0o2_000_000;
    if linux != PATH {
        return None;
    }
    let object: Arc<dyn Object> = Arc::new(Device);
    Some(match crate::user::with_current(|program| {
        let fd = program.files.install_object(object, false)?;
        program.files.set_cloexec(fd, flags & O_CLOEXEC != 0);
        Ok(fd)
    }) {
        Some(Ok(fd)) => fd as i64,
        Some(Err(err)) => super::file_errno(err),
        None => -e::ESRCH,
    })
}

/// ioctl on a descriptor; `None` — not ours.
pub fn ioctl(fd: usize, request: usize, arg: usize) -> Option<i64> {
    let (object, _) = crate::user::with_current(|program| program.files.object(fd)).flatten()?;
    let device = object.as_any().downcast_ref::<Device>()?;
    if (request >> 8) & 0xff != usize::from(b'N') {
        return Some(-e::ENOTTY);
    }
    Some(match request & 0xff {
        POST => {
            let Ok(mut note) = get::<CapNote>(arg) else { return Some(-e::EFAULT) };
            let len = note.icon_len as usize;
            let icon: Option<Vec<u8>> = if note.icon != 0 && len > 8 && len <= ICON_MAX {
                match super::ipc::read_user(note.icon as usize, len) {
                    Ok(bytes) => Some(bytes),
                    Err(err) => return Some(err),
                }
            } else {
                None
            };
            note.id = appnote::post(key_of(device), &note, icon.as_deref());
            if super::ipc::put(arg, note).is_err() { -e::EFAULT } else { 0 }
        }
        POLL => match appnote::poll(key_of(device)) {
            Some(event) => {
                if super::ipc::put(arg, event).is_err() {
                    -e::EFAULT
                } else {
                    0
                }
            }
            None => -ENODATA,
        },
        CLOSE => {
            appnote::close(arg as u32);
            0
        }
        _ => -e::ENOTTY,
    })
}
