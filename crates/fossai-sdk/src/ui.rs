//! Drawing: the same surfaces, fonts and elements the desktop draws with.
//!
//! [`App::draw`](crate::app::App::draw) receives a [`Surface`] (the pixels of
//! the window), the content [`Rect`] and a [`Ctx`] (palette, scale, font size).
//! Draw with the functions below so that the program follows the theme of the
//! system (light/dark, accent colour) and its scale for free; never hardcode
//! pixel sizes - pass them through [`Ctx::px`].

pub use mini_ui::paint::{Ctx, Weight};
pub use mini_ui::typeface::Role;
pub use mini_ui::{Color, Rect, Surface};

/// Background colour of a window in the current theme: fill the area with it
/// first (`s.fill(area, ui::window_background())`).
#[must_use]
pub fn window_background() -> Color {
    mini_ui::theme::window_bg()
}

/// Write one line of text with its top-left corner at (`x`, `y`) in the content
/// rectangle. Returns the width of the text in pixels.
pub fn text(ctx: Ctx, s: &mut Surface, role: Role, x: i32, y: i32, text: &str, color: Color) -> u32 {
    mini_ui::paint::text(ctx, s, role, x, y, text, color)
}

/// Write text centred in `area`.
pub fn text_centered(ctx: Ctx, s: &mut Surface, role: Role, area: Rect, text: &str, color: Color) {
    mini_ui::paint::text_centered(ctx, s, role, area, text, color);
}

/// Draw a button with a label. `hover` - the pointer is over it (the program
/// tracks it in [`App::hover`](crate::app::App::hover)). The button reacts to
/// nothing by itself: test the click yourself with [`hit`].
pub fn button(ctx: Ctx, s: &mut Surface, area: Rect, weight: Weight, label: &str, hover: bool) {
    mini_ui::paint::button(ctx, s, area, weight, label, hover);
}

/// Draw a card: a lightly filled rounded panel with an outline.
pub fn card(ctx: Ctx, s: &mut Surface, area: Rect) {
    mini_ui::paint::card(ctx, s, area);
}

/// Draw a progress bar (`done` of `total`).
pub fn progress(ctx: Ctx, s: &mut Surface, area: Rect, done: u32, total: u32) {
    mini_ui::paint::progress(ctx, s, area, done, total, mini_ui::paint::Tone::Accent);
}

/// Is the point (`x`, `y`) inside `area`? For clicks and hovers.
#[must_use]
pub fn hit(area: Rect, x: i32, y: i32) -> bool {
    area.contains(x, y)
}

/// The size in pixels of `n` layout points at the current scale.
#[must_use]
pub fn px(ctx: Ctx, n: u32) -> u32 {
    ctx.px(n)
}
