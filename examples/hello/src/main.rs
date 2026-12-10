//! The smallest FossAi program with a window: a text, a button, and a
//! notification when the button is pressed. Build it with `cargo fossai build`.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;

use fossai_sdk::notify::{self, Banner};
use fossai_sdk::prelude::*;
use fossai_sdk::ui::Weight;

struct Hello {
    banner: Banner,
    banner_shown: bool,
    hover: bool,
    presses: u32,
}

/// The button, in the content rectangle `area`.
fn button_rect(ctx: Ctx, area: Rect) -> Rect {
    Rect::new(area.x + ctx.px(16) as i32, area.y + ctx.px(72) as i32, ctx.px(200), ctx.px(40))
}

impl App for Hello {
    fn draw(&self, s: &mut Surface, area: Rect, ctx: Ctx) {
        s.fill(area, ui::window_background());
        let ink = ctx.palette.ink;
        let x = area.x + ctx.px(16) as i32;
        ui::text(ctx, s, Role::Heading, x, area.y + ctx.px(16) as i32, "Hello, FossAi", ink);
        ui::text(ctx, s, Role::Body, x, area.y + ctx.px(48) as i32, "This window is drawn with fossai-sdk.", ctx.palette.ink3);
        ui::button(ctx, s, button_rect(ctx, area), Weight::Primary, "Notify me", self.hover);
        self.banner.draw(ctx, s, area);
    }

    fn click(&mut self, area: Rect, ctx: Ctx, x: i32, y: i32) -> bool {
        if !ui::hit(button_rect(ctx, area), x, y) {
            return false;
        }
        self.presses += 1;
        let text = format!("The button was pressed {} time(s).", self.presses);
        // A system card when the system can post one, else a banner in the window.
        notify::notify(&mut self.banner, "Hello", &text);
        true
    }

    fn hover(&mut self, area: Rect, ctx: Ctx, x: i32, y: i32) -> bool {
        let over = ui::hit(button_rect(ctx, area), x, y);
        core::mem::replace(&mut self.hover, over) != over
    }

    fn leave(&mut self) -> bool {
        core::mem::replace(&mut self.hover, false)
    }

    fn step(&mut self) -> bool {
        // Repaint when the banner appears or expires.
        let visible = self.banner.is_visible();
        core::mem::replace(&mut self.banner_shown, visible) != visible
    }
}

fossai_sdk::entry!(main);

fn main() {
    app::run("fossai-hello", "Hello", (420, 180), |_, _| Hello {
        banner: Banner::new(),
        banner_shown: false,
        hover: false,
        presses: 0,
    });
}
