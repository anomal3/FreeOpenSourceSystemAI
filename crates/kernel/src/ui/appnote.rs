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
//! the site's tab) or closed (the cross / «Закрыть» or taken off the list -
//! reason 2, `CloseNotification` - reason 3), which the portal turns into the
//! `ActionInvoked` and `NotificationClosed` signals. 23.12: a card whose time
//! ran out is not closed - its entry stays in the notification centre and its
//! button still works there.
//!
//! Native programs post through `SYS_NOTIFY` ([`post_native`], 23.12): a
//! process may replace or close only its own notifications, and an entry about
//! work in progress goes when its process ends.

// The device that feeds it is in the Linux layer (x86-64 only).
#![cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};

use mini_ui::glyphicon::Icon;
use mini_ui::paint::Tone;

use super::appicon::Art;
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

/// The kernel posts a card with `title` and `body`.
/// `app` is the program's name. Answers the number of the card.
pub fn post_program(app: &str, title: &str, body: &str) -> u32 {
    post_native(0, app, title, body, Change::default()).unwrap_or(0)
}

/// Notifications a process may still change, at most.
const OWNED_MAX: usize = 64;

/// How a native program posts (23.12).
#[derive(Default)]
pub struct Change {
    /// The number this one replaces, 0 - a new one.
    pub over: u32,
    /// Change the entry of the list without a card.
    pub quiet: bool,
    /// Work in progress: the entry goes when the process ends.
    pub ongoing: bool,
    /// The button and what it opens.
    pub action: Option<super::toast::Act>,
}

/// A native program posts (`SYS_NOTIFY`). `owner` is its process (the root of
/// its page tables; 0 - the kernel). `None` - a quiet change of a notification
/// that is not its own.
pub fn post_native(owner: u64, app: &str, title: &str, body: &str, change: Change) -> Option<u32> {
    let Change { over, quiet, ongoing, action } = change;
    let mut state = STATE.lock();
    let own = over != 0 && (owner == 0 || state.owned.iter().any(|(id, who)| *id == over && *who == owner));
    if over != 0 && !own && quiet {
        drop(state);
        crate::kprintln!("  notify      : '{app}' may not change #{over}");
        return None;
    }
    let id = if own { over } else { NEXT.fetch_add(1, Ordering::Relaxed) };
    if owner != 0 && !own {
        if state.owned.len() >= OWNED_MAX {
            state.owned.remove(0);
        }
        state.owned.push((id, owner));
    }
    let post = Post {
        owner: PROGRAM_OWNER,
        id,
        replaces: if own { over } else { 0 },
        app: String::from(app),
        title: String::from(title),
        body: String::from(body),
        action: String::new(),
        act: action,
        icon: None,
        quiet,
        ongoing: if ongoing { owner } else { 0 },
    };
    if state.pending.try_reserve(1).is_ok() {
        state.pending.push(post);
    }
    drop(state);
    crate::kprintln!(
        "  notify      : '{app}' posts #{id}: '{title}' - '{}'{}{}",
        body.chars().take(80).collect::<String>(),
        if own { " (replaces)" } else { "" },
        if quiet { " (quiet)" } else { "" }
    );
    Some(id)
}

/// A process closes its own notification.
pub fn close_own(owner: u64, id: u32) -> bool {
    let own = id != 0 && (owner == 0 || STATE.lock().owned.iter().any(|(known, who)| *known == id && *who == owner));
    if own {
        close(id);
    } else {
        crate::kprintln!("  notify      : #{id} is not this program's to close");
    }
    own
}

/// The process with these page tables is gone: nobody will finish its entries
/// about work in progress, and its numbers are nobody's.
pub fn process_ended(owner: u64) {
    if owner == 0 {
        return;
    }
    let results: Vec<u32> = {
        let mut state = STATE.lock();
        if !state.owned.iter().any(|(_, who)| *who == owner) {
            return;
        }
        state.owned.retain(|(_, who)| *who != owner);
        state.pending.retain(|post| post.ongoing != owner);
        // A result posted just before the end waits for the desktop: it takes
        // the place of the entry, which stays till then.
        state.pending.iter().map(|post| post.id).chain(state.closing.iter().copied()).collect()
    };
    super::toast::owner_ended(owner, &results);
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
    /// What the button of a native program opens (23.12).
    act: Option<super::toast::Act>,
    /// Change the entry of the list, show no card.
    quiet: bool,
    /// The process whose work in progress it tells about, else 0.
    ongoing: u64,
}

struct State {
    pending: Vec<Post>,
    /// Notifications to take away (`CloseNotification`).
    closing: Vec<u32>,
    /// Answers for the programs: (owner, event).
    events: Vec<(usize, CapNoteEvent)>,
    /// Notifications of Linux programs not answered yet: number, owner.
    live: Vec<(u32, usize)>,
    /// Notifications of native processes: number, process.
    owned: Vec<(u32, u64)>,
}

static STATE: SpinLock<State> = SpinLock::new(State { pending: Vec::new(), closing: Vec::new(), events: Vec::new(), live: Vec::new(), owned: Vec::new() });
static NEXT: AtomicU32 = AtomicU32::new(1);

fn text(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// A program posts a notification (`owner` - its open of the device); the
/// picture bytes are read by the caller. Answers its number.
pub fn post(owner: usize, note: &CapNote, icon: Option<&[u8]>) -> u32 {
    // A number of somebody else's notification is not replaced (23.12).
    let foreign = {
        let state = STATE.lock();
        state.live.iter().any(|(id, who)| *id == note.replaces && *who != owner) || state.owned.iter().any(|(id, _)| *id == note.replaces)
    };
    let replaces = if foreign { 0 } else { note.replaces };
    let id = if replaces != 0 { replaces } else { NEXT.fetch_add(1, Ordering::Relaxed) };
    let icon = icon.and_then(mini_ui::image::Image::parse).filter(|image| image.width <= ICON_SIDE && image.height <= ICON_SIDE);
    let post = Post { owner, id, replaces, app: text(&note.app), title: text(&note.title), body: text(&note.body), action: text(&note.action), act: None, icon, quiet: false, ongoing: 0 };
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
    state.pending.retain(|post| post.id != id);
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
    state.live.retain(|(_, who)| *who != owner);
}

/// Does the program of notification `id` still wait for an answer: its button
/// in the notification centre works (23.12).
#[must_use]
pub fn alive(id: u32) -> bool {
    id != 0 && STATE.lock().live.iter().any(|(known, _)| *known == id)
}

/// The entry of notification `id` left the list.
pub fn dismissed(id: u32) {
    let mut state = STATE.lock();
    if let Some(at) = state.live.iter().position(|(known, _)| *known == id) {
        let (_, owner) = state.live.remove(at);
        answer(&mut state, owner, id, EVENT_CLOSED, 2);
    }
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
    let Some(at) = state.live.iter().position(|(known, _)| *known == id) else { return };
    let (_, owner) = state.live.remove(at);
    if activated {
        answer(&mut state, owner, id, EVENT_ACTIVATED, 0);
    }
    answer(&mut state, owner, id, EVENT_CLOSED, 2);
    crate::kprintln!("  notify      : #{id} {}", if activated { "activated" } else { "dismissed" });
}

/// Desktop step: every notification that came goes to the list, the last loud
/// one is shown as a card.
pub fn tick(desktop: &mut Compositor) {
    let (posts, closing) = {
        let mut state = STATE.lock();
        (core::mem::take(&mut state.pending), core::mem::take(&mut state.closing))
    };
    for id in closing {
        if desktop.toast_note() == Some(id) {
            desktop.close_toast();
        }
        super::toast::drop_key(id);
        let mut state = STATE.lock();
        if let Some(at) = state.live.iter().position(|(known, _)| *known == id) {
            let (_, owner) = state.live.remove(at);
            answer(&mut state, owner, id, EVENT_CLOSED, 3);
        }
        crate::kprintln!("  notify      : #{id} closed by the program");
    }
    let last_loud = posts.iter().rposition(|post| !post.quiet);
    for (n, post) in posts.into_iter().enumerate() {
        // The person took the entry away: progress does not bring it back.
        if post.quiet && post.replaces != 0 && !super::toast::has_key(post.id) {
            continue;
        }
        show(desktop, post, Some(n) == last_loud);
    }
}

fn show(desktop: &mut Compositor, post: Post, loud: bool) {
    let head = if post.app.is_empty() { "Уведомление" } else { post.app.as_str() };
    let native = post.owner == PROGRAM_OWNER;
    let title = if post.title.is_empty() { head } else { post.title.as_str() };
    // The body may have simple markup (`<b>`, `<a>`): plain text shown.
    let body = if native { post.body.clone() } else { strip_markup(&post.body) };
    let act = if native {
        post.act.or_else(|| {
            let start = opens(post.owner, &post.app);
            (!start.is_empty()).then(|| super::toast::Act { label: String::from("Открыть"), start: String::from(start), rights: fpk::Rights::ALL })
        })
    } else {
        // The program itself is told of the click.
        let label = if post.action.is_empty() { "Открыть" } else { post.action.as_str() };
        Some(super::toast::Act { label: String::from(label), start: String::new(), rights: fpk::Rights::NONE })
    };
    let art = match post.icon {
        Some(image) => Art::Image(Arc::new(image)),
        None if native => native_art(&post.app, act.as_ref()),
        None => Art::glyph(Icon::Network),
    };
    if !native {
        let mut state = STATE.lock();
        if !state.live.iter().any(|(id, _)| *id == post.id) {
            state.live.push((post.id, post.owner));
        }
    }
    let record = super::toast::record(super::toast::Entry {
        key: post.id,
        ongoing: post.ongoing,
        head,
        title,
        text: &body,
        art: art.clone(),
        action: act.clone(),
        silent: post.quiet,
    });
    // Its own card still hangs - it changes with the entry.
    let hanging = desktop.toast_note() == Some(post.id);
    if !loud && !hanging {
        return;
    }
    let (area, panel_top) = desktop.toast_place();
    let (label, start, rights) = act.map_or_else(|| (String::new(), String::new(), fpk::Rights::NONE), |act| (act.label, act.start, act.rights));
    let Some(toast) = Toast::card(record, head, title, &body, &label, &art, start, rights, area, panel_top, desktop.scale()) else { return };
    if desktop.show_toast(toast.with_note(post.id)) && loud {
        crate::kprintln!("  notify      : #{} shown at the tray", post.id);
    }
}

/// The picture of a native program's notification (23.12): what it is about.
fn native_art(app: &str, act: Option<&super::toast::Act>) -> Art {
    let named = |icon| super::appicon::tool_art(icon).unwrap_or(Art::Tile(Icon::Package, Tone::Accent));
    match app {
        "Загружаемые программы" | "Обновление программ" | "Программы" | "Установка пакета" => named("appwiz"),
        "Диспетчер устройств" => Art::glyph(Icon::Devices),
        _ if act.is_some_and(|act| act.start.starts_with("settings:")) => Art::glyph(Icon::Settings),
        "Обновление системы" | "Система" => Art::glyph(Icon::Settings),
        _ => Art::Tile(Icon::Info, Tone::Accent),
    }
}

/// Text of a notification body without the tags of its markup.
fn strip_markup(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut in_tag = false;
    for ch in body.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            '\r' if !in_tag => out.push(' '),
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'")
}
