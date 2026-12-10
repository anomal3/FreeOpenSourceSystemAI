//! Notifications.
//!
//! **State of v1.** The desktop has cards in the lower right corner, but the
//! system call that lets a native program post one is not in the contract yet
//! (only Linux programs reach them, through `org.freedesktop.Notifications`).
//! Until it is, the SDK gives two things:
//!
//! * [`Banner`] - a notification drawn **inside the window of the program**,
//!   fully working today: `show`, call `draw` last in `App::draw`, and ask
//!   [`Banner::is_visible`] in `App::step` to know when to repaint;
//! * [`post`] - the system card. It answers [`Error::Unsupported`] now and starts
//!   working without changes of the program when the kernel call arrives
//!   (`API_VERSION` stays 1: the signature is already final).
//!
//! A program that must tell something to the person should call [`post`] and,
//! if it fails, fall back to [`Banner`]: see [`notify`].

use alloc::string::{String, ToString};

use crate::ui::{self, Ctx, Rect, Role, Surface};
use crate::{Error, Result};

/// Post a card on the desktop (title and text). Returns the number of the card.
///
/// v1: always [`Error::Unsupported`], see the module description.
pub fn post(title: &str, body: &str) -> Result<u32> {
    let _ = (title, body);
    Err(Error::Unsupported)
}

/// Tell the person something: the system card if the system can, else the
/// banner `fallback` inside the window. Returns `true` if it was a system card.
pub fn notify(fallback: &mut Banner, title: &str, body: &str) -> bool {
    if post(title, body).is_ok() {
        true
    } else {
        fallback.show(title, body);
        false
    }
}

/// How long a banner stays, milliseconds.
pub const BANNER_MS: u64 = 5_000;

/// A notification card drawn inside the program's own window.
#[derive(Default)]
pub struct Banner {
    title: String,
    body: String,
    until_ms: u64,
}

impl Banner {
    /// An empty banner (nothing shown).
    #[must_use]
    pub const fn new() -> Self {
        Self { title: String::new(), body: String::new(), until_ms: 0 }
    }

    /// Show `title` and `body` for [`BANNER_MS`]; replaces the current one.
    pub fn show(&mut self, title: &str, body: &str) {
        self.title = title.to_string();
        self.body = body.to_string();
        self.until_ms = user_progs::monotonic_ms() + BANNER_MS;
    }

    /// Hide it now.
    pub fn dismiss(&mut self) {
        self.until_ms = 0;
    }

    /// Is it on the screen right now? Return `true` from `App::step` while
    /// this changes so the window repaints when the banner appears and goes.
    #[must_use]
    pub fn is_visible(&self) -> bool {
        user_progs::monotonic_ms() < self.until_ms
    }

    /// Draw it in the lower right corner of `area` (call it last in
    /// `App::draw`). Draws nothing when hidden.
    pub fn draw(&self, ctx: Ctx, s: &mut Surface, area: Rect) {
        if !self.is_visible() {
            return;
        }
        let margin = ctx.px(12) as i32;
        let w = ctx.px(300).min(area.w.saturating_sub(2 * margin as u32));
        let h = ctx.px(72);
        let card = Rect::new(area.right() - margin - w as i32, area.bottom() - margin - h as i32, w, h);
        ui::card(ctx, s, card);
        let pad = ctx.px(12) as i32;
        let ink = ctx.palette.ink;
        ui::text(ctx, s, Role::Strong, card.x + pad, card.y + pad, &self.title, ink);
        ui::text(ctx, s, Role::Body, card.x + pad, card.y + pad + ctx.px(24) as i32, &self.body, ctx.palette.ink3);
    }
}
