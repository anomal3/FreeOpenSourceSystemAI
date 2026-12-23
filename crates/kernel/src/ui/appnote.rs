//! Notifications of Linux programs (29.11.2026): `org.freedesktop.Notifications`
//! of the session bus as the desktop's own cards over the tray.
//!
//! Roman (hw-log21): Chromium's notifications came up in the middle of the
//! screen - with no notification service on the bus Chromium draws its own
//! popups as Wayland windows, which the desktop places like any window. Now
//! `fossai-portal` owns `org.freedesktop.Notifications` and hands every
//! `Notify` to the kernel through `/dev/fossai-capture` (`FOSSAI_CAP_NOTIFY`,
//! [`CapNote`]): the program's name, title, text, the picture of the
//! notification (the `image-data` hint or a PNG icon the portal decoded -
//! FIMG bytes, up to 128x128) and the label of its action. The desktop shows
//! it as a [`Toast`] in the lower right corner (picture, title, text, the
//! action button and «Закрыть») and answers through `FOSSAI_CAP_NOTIFY_POLL`
//! ([`CapNoteEvent`]): activated (the button or the card - Chromium focuses
//! the site's tab) or closed (the cross / «Закрыть» - reason 2, its time
//! ran out or another card took its place - reason 1, `CloseNotification` -
//! reason 3), which the portal turns into the `ActionInvoked` and
//! `NotificationClosed` signals.

// The device that feeds it is in the Linux layer (x86-64 only).
#![cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};

use super::compositor::Compositor;
use super::toast::Toast;
use crate::sync::SpinLock;

/// `FOSSAI_CAP_NOTIFY` (`struct cap_note` of fossai-portal.c).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct CapNote {
    /// In: the notification this one replaces (0 - a new one).
    pub replaces: u32,
    /// Out: its number.
    pub id: u32,
    /// In: FIMG bytes of the picture at `icon` (0 - none).
    pub icon_len: u32,
    pub flags: u32,
    pub icon: u64,
    pub app: [u8; 64],
    pub title: [u8; 128],
    pub body: [u8; 512],
    /// The action button's label (empty - «Открыть»).
    pub action: [u8; 64],
}

/// `FOSSAI_CAP_NOTIFY_POLL` answer (`struct cap_note_event`).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct CapNoteEvent {
    pub id: u32,
    /// [`EVENT_ACTIVATED`] or [`EVENT_CLOSED`].
    pub kind: u32,
    /// Closed: 1 expired, 2 dismissed by the person, 3 closed by the program.
    pub reason: u32,
    pub pad: u32,
}

pub const EVENT_ACTIVATED: u32 = 1;
pub const EVENT_CLOSED: u32 = 2;

/// `owner` of the notifications of native programs (`SYS_NOTIFY`, 10.12.2026):
/// they have no open of the device, so no answers are kept for them.
pub const PROGRAM_OWNER: usize = usize::MAX;

/// A native program posts a card with `title` and `body` (`SYS_NOTIFY`).
/// `app` is the program's name. Answers the number of the card.
pub fn post_program(app: &str, title: &str, body: &str) -> u32 {
    fn fill(dst: &mut [u8], src: &str) {
        // Cut on a character edge, keep a zero at the end.
        let mut n = src.len().min(dst.len() - 1);
        while !src.is_char_boundary(n) {
            n -= 1;
        }
        dst[..n].copy_from_slice(&src.as_bytes()[..n]);
    }
    let mut note = CapNote { replaces: 0, id: 0, icon_len: 0, flags: 0, icon: 0, app: [0; 64], title: [0; 128], body: [0; 512], action: [0; 64] };
    fill(&mut note.app, app);
    fill(&mut note.title, title);
    fill(&mut note.body, body);
    post(PROGRAM_OWNER, &note, None)
}

/// The window a card of a system service opens (23.12): the service itself is
/// gone by the time the person clicks, and «Открыть» did nothing.
fn opens(owner: usize, app: &str) -> &'static str {
    match app {
        "Диспетчер устройств" if owner == PROGRAM_OWNER => "/bin/devmgr",
        _ => "",
    }
}

/// The biggest picture side taken.
const ICON_SIDE: u32 = 128;

struct Post {
    owner: usize,
    id: u32,
    replaces: u32,
    app: String,
    title: String,
    body: String,
    action: String,
    icon: Option<mini_ui::image::Image>,
}

struct State {
    pending: Vec<Post>,
    /// Notifications to take away (`CloseNotification`).
    closing: Vec<u32>,
    /// Answers for the programs: (owner, event).
    events: Vec<(usize, CapNoteEvent)>,
    /// The card on the screen now: its number, owner, already answered.
    shown: Option<(u32, usize)>,
}

static STATE: SpinLock<State> = SpinLock::new(State { pending: Vec::new(), closing: Vec::new(), events: Vec::new(), shown: None });
static NEXT: AtomicU32 = AtomicU32::new(1);

fn text(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// A program posts a notification (`owner` - its open of the device); the
/// picture bytes are read by the caller. Answers its number.
pub fn post(owner: usize, note: &CapNote, icon: Option<&[u8]>) -> u32 {
    let id = if note.replaces != 0 { note.replaces } else { NEXT.fetch_add(1, Ordering::Relaxed) };
    let icon = icon.and_then(mini_ui::image::Image::parse).filter(|image| image.width <= ICON_SIDE && image.height <= ICON_SIDE);
    let post = Post { owner, id, replaces: note.replaces, app: text(&note.app), title: text(&note.title), body: text(&note.body), action: text(&note.action), icon };
    crate::kprintln!(
        "  notify      : '{}' posts #{id}: '{}' - '{}'{}{}",
        post.app,
        post.title,
        post.body.chars().take(80).collect::<String>(),
        if post.icon.is_some() { ", with a picture" } else { "" },
        if post.replaces != 0 { " (replaces)" } else { "" }
    );
    let mut state = STATE.lock();
    if state.pending.try_reserve(1).is_ok() {
        state.pending.push(post);
    }
    id
}

/// `CloseNotification`.
pub fn close(id: u32) {
    let mut state = STATE.lock();
    state.pending.retain(|post| post.id != id || post.replaces != 0);
    let _ = state.closing.try_reserve(1);
    state.closing.push(id);
}

/// The next answer for `owner`.
pub fn poll(owner: usize) -> Option<CapNoteEvent> {
    let mut state = STATE.lock();
    let at = state.events.iter().position(|(who, _)| *who == owner)?;
    Some(state.events.remove(at).1)
}

/// The open went away: its answers and its card go too.
pub fn forget(owner: usize) {
    let mut state = STATE.lock();
    state.events.retain(|(who, _)| *who != owner);
    state.pending.retain(|post| post.owner != owner);
}

fn answer(state: &mut State, owner: usize, id: u32, kind: u32, reason: u32) {
    // Native programs (`SYS_NOTIFY`) do not poll the answers: nobody would
    // ever take them out of the queue.
    if owner == PROGRAM_OWNER {
        return;
    }
    if state.events.try_reserve(1).is_ok() {
        state.events.push((owner, CapNoteEvent { id, kind, reason, pad: 0 }));
    }
}

/// The person clicked the card of notification `id` (`activated` - the
/// button or the card, else the cross / «Закрыть»). The caller closes it.
pub fn clicked(id: u32, activated: bool) {
    let mut state = STATE.lock();
    let Some((shown, owner)) = state.shown.filter(|(shown, _)| *shown == id) else { return };
    state.shown = None;
    if activated {
        answer(&mut state, owner, shown, EVENT_ACTIVATED, 0);
    }
    answer(&mut state, owner, shown, EVENT_CLOSED, 2);
    crate::kprintln!("  notify      : #{id} {}", if activated { "activated" } else { "dismissed" });
}

/// Desktop step: show what came, notice a card that went away by itself.
pub fn tick(desktop: &mut Compositor) {
    let (posts, closing) = {
        let mut state = STATE.lock();
        // The card left the screen without a click: expired or replaced.
        if let Some((id, owner)) = state.shown {
            if desktop.toast_note() != Some(id) {
                state.shown = None;
                answer(&mut state, owner, id, EVENT_CLOSED, 1);
                crate::kprintln!("  notify      : #{id} gone (expired or covered)");
            }
        }
        (core::mem::take(&mut state.pending), core::mem::take(&mut state.closing))
    };
    for id in closing {
        if desktop.toast_note() == Some(id) {
            desktop.close_toast();
            let mut state = STATE.lock();
            if let Some((_, owner)) = state.shown.take() {
                answer(&mut state, owner, id, EVENT_CLOSED, 3);
            }
            crate::kprintln!("  notify      : #{id} closed by the program");
        }
    }
    let Some(post) = posts.into_iter().last() else { return };
    let art = match post.icon {
        Some(image) => super::appicon::Art::Image(Arc::new(image)),
        None => super::appicon::Art::glyph(mini_ui::glyphicon::Icon::Network),
    };
    let (area, panel_top) = desktop.toast_place();
    let head = if post.app.is_empty() { "Уведомление" } else { post.app.as_str() };
    let start = opens(post.owner, &post.app);
    let action = match post.action.as_str() {
        // Nothing to open: the button must not promise it.
        "" if post.owner == PROGRAM_OWNER && start.is_empty() => "Понятно",
        "" => "Открыть",
        named => named,
    };
    let title = if post.title.is_empty() { head } else { post.title.as_str() };
    // The body may have simple markup (`<b>`, `<a>`): plain text shown.
    let body = strip_markup(&post.body);
    let Some(toast) = Toast::notice(head, title, &body, action, &art, String::from(start), if start.is_empty() { fpk::Rights::NONE } else { fpk::Rights::ALL }, area, panel_top, desktop.scale()) else { return };
    let replacing = {
        let state = STATE.lock();
        state.shown
    };
    desktop.show_toast(toast.with_note(post.id));
    let mut state = STATE.lock();
    // The card it covered (another notification) counts as expired.
    if let Some((old, owner)) = replacing.filter(|(old, _)| *old != post.id) {
        answer(&mut state, owner, old, EVENT_CLOSED, 1);
    }
    state.shown = Some((post.id, post.owner));
    crate::kprintln!("  notify      : #{} shown at the tray", post.id);
}

/// Text of a notification body without the tags of its markup.
fn strip_markup(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut in_tag = false;
    for ch in body.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            '\n' | '\r' if !in_tag => out.push(' '),
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'")
}
