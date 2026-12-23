// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! The start window of the single release ISO (07.12).
//!
//! One medium, two things to do with it: run the system from the stick without
//! touching the disk (Live), or install it. The firmware always starts this
//! installer (`\EFI\BOOT\BOOTX64.EFI`); when the ESP also carries the live
//! loader (`\EFI\FOSSAI\LIVE.EFI`, only the release ISO does) this window comes
//! first. The Live card loads that loader with `LoadImage` from the same ESP and
//! `StartImage`s it: the loader (the very `boot-uefi` of an installed system)
//! reads the kernel and the initrd from the ISO 9660 tree of the medium and
//! starts the system exactly as it did from the old live stick.
//!
//! Nothing starts by itself while somebody is touching the machine: the Live
//! card is highlighted, Enter takes it. Only a silence of about a minute (no key,
//! no pointer) starts Live - it never writes to a disk, so a wrong guess costs a
//! reboot, and a machine nobody is sitting at boots to a desktop instead of
//! waiting for ever.

use alloc::vec::Vec;
use core::sync::atomic::{AtomicUsize, Ordering};
use core::time::Duration;

use mini_ui::iconset::{self, Fi};
use mini_ui::typeface::Role;
use mini_ui::{Color, Rect, draw};
use uefi::boot::{self, LoadImageSource, OpenProtocolAttributes, OpenProtocolParams};
use uefi::proto::BootPolicy;
use uefi::proto::device_path::DevicePath;
use uefi::proto::loaded_image::LoadedImage;
use uefi::proto::media::file::{File, FileAttribute, FileMode};

use crate::gui::{Btn, Ctl, Hit, P, Ui};
use crate::keys::{self, Key};
use crate::logln;
use crate::pointer::Pointers;
use crate::screen::Display;

/// What the person picked.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Live,
    Install,
}

/// Loop steps (about 8 ms each) of silence before Live starts by itself: a minute.
const IDLE_TICKS: u32 = 7_500;

/// The window was in Russian when the person left it (the wizard starts in the
/// same language; the test bench presses `e` for English).
static START_LANG: AtomicUsize = AtomicUsize::new(0);

/// Start language of the wizard: 1 = Russian, 0 = English.
#[must_use]
pub fn start_lang() -> usize {
    START_LANG.load(Ordering::Relaxed)
}

/// Does this medium carry the live loader (so that the window is shown)?
#[must_use]
pub fn offered() -> bool {
    let Ok(mut fs) = boot::get_image_file_system(boot::image_handle()) else { return false };
    let Ok(mut root) = fs.open_volume() else { return false };
    root.open(uefi::cstr16!("\\EFI\\FOSSAI\\LIVE.EFI"), FileMode::Read, FileAttribute::empty()).is_ok()
}

struct Text {
    heading: &'static str,
    sub: &'static str,
    live_title: &'static str,
    live_text: &'static str,
    live_btn: &'static str,
    inst_title: &'static str,
    inst_text: &'static str,
    inst_btn: &'static str,
    hint: &'static str,
    keys: &'static str,
    switch: &'static str,
    failed: &'static str,
    /// The live loader found no system: the stick was written as files.
    files: &'static str,
    prep_title: &'static str,
    prep_text: &'static str,
}

const RU: Text = Text {
    heading: "Добро пожаловать в FossAi",
    sub: "Выберите, что вы хотите сделать",
    live_title: "Запустить FossAi без установки",
    live_text: "Попробуйте систему прямо с этого носителя. Диск компьютера не изменяется, после перезагрузки всё остаётся как было.",
    live_btn: "Запустить",
    inst_title: "Установить FossAi",
    inst_text: "Установите систему на диск компьютера. Мастер подскажет, куда и что ставить, и ничего не сотрёт без вашего согласия.",
    inst_btn: "Установить",
    hint: "Что выбрать? Если вы не уверены, начните с запуска без установки: ничего не запишется на диск, а потом можно перезагрузиться и выбрать установку.",
    keys: "Стрелки и Enter - выбор. Мышь - нажмите на карточку. F11 - другой масштаб, F12 - сведения об экране",
    switch: "English",
    failed: "Не удалось запустить систему с носителя. Выберите ещё раз или перезагрузите компьютер.",
    files: "Образ записан как файлы (Rufus в режиме ISO?). Запишите ISO в режиме DD (Rufus: «Записать в режиме DD-образ») или используйте Ventoy.",
    prep_title: "Подготовка FossAi к запуску...",
    prep_text: "Система загружается с носителя. Это может занять до минуты, не вынимайте флешку.",
};

const EN: Text = Text {
    heading: "Welcome to FossAi",
    sub: "Choose what you want to do",
    live_title: "Run FossAi without installing",
    live_text: "Try the system right from this medium. The computer's disk is not changed; after a restart everything is as it was.",
    live_btn: "Run",
    inst_title: "Install FossAi",
    inst_text: "Install the system on the computer's disk. The wizard asks where and what to install and erases nothing without your consent.",
    inst_btn: "Install",
    hint: "Not sure what to pick? Start with running without installing: nothing is written to the disk, and you can restart and choose the installation later.",
    keys: "Arrows and Enter pick. Mouse: click a card. F11: other scale, F12: screen report",
    switch: "Русский",
    failed: "The system could not be started from this medium. Pick again or restart the computer.",
    files: "The image seems to be written as files (Rufus in ISO mode?). Write the ISO in DD mode (Rufus: \"Write in DD Image mode\") or use Ventoy.",
    prep_title: "Preparing FossAi to start...",
    prep_text: "The system is loading from the medium. This can take up to a minute; do not remove the stick.",
};

struct State {
    /// 0 = the Live card, 1 = the Install card.
    selected: u8,
    russian: bool,
    failed: bool,
    hover: Option<Ctl>,
    pressed: Option<Ctl>,
    hits: Vec<Hit>,
}

impl State {
    fn text(&self) -> &'static Text {
        if self.russian { &RU } else { &EN }
    }
}

fn pad(ui: &Ui) -> i32 {
    ui.u(32)
}

/// One card: an icon tile, the title and the sentence, a button at the bottom.
#[allow(clippy::too_many_arguments)]
fn card(ui: &mut Ui, rect: Rect, icon: Fi, title: &str, text: &str, button: &str, select: Ctl, go: Ctl, selected: bool) {
    let radius = ui.uu(12);
    ui.hit(rect, select, true);
    let hover = ui.hover == Some(select) || ui.hover == Some(go);
    if selected {
        draw::rounded(ui.s, rect, radius, P.acctint.color, P.acctint.alpha.max(70));
        draw::rounded_stroke(ui.s, rect, radius, P.accline.color, 255);
        draw::rounded_stroke(ui.s, Rect::new(rect.x + 1, rect.y + 1, rect.w - 2, rect.h - 2), radius, P.accline.color, 160);
    } else {
        draw::rounded(ui.s, rect, radius, P.panel.color, 255);
        draw::rounded_stroke(ui.s, rect, radius, P.line3.color, P.line3.alpha.max(70));
    }
    if hover && !selected {
        draw::rounded(ui.s, rect, radius, P.hover2.color, P.hover2.alpha);
    }
    let inner = ui.u(24);
    let tile = ui.uu(52);
    let tx = rect.x + inner;
    let ty = rect.y + ui.u(22);
    let tile_rect = Rect::new(tx, ty, tile, tile);
    draw::horizontal_gradient(ui.s, tile_rect, tile / 4, P.acc2, P.acc, 255);
    let glyph = tile * 58 / 100;
    iconset::draw(ui.s, icon, tx + (tile - glyph) as i32 / 2, ty + (tile - glyph) as i32 / 2, glyph, Color::rgb(0xFF, 0xFF, 0xFF), 255);
    let text_x = tx + tile as i32 + ui.u(16);
    let text_w = (rect.right() - inner - text_x).max(60) as u32;
    let used = ui.wrap(Role::Heading, text_x, ty, text_w, title, P.ink);
    let body_y = (ty + used).max(ty + tile as i32) + ui.u(12);
    ui.wrap(Role::Body, tx, body_y, rect.w - 2 * inner as u32, text, P.ink2);
    let bh = ui.uu(36);
    let button_rect = Rect::new(tx, rect.bottom() - inner - bh as i32, rect.w - 2 * inner as u32, bh);
    ui.button(button_rect, button, go, if selected { Btn::Primary } else { Btn::Normal }, true);
}

fn render(display: &mut Display, st: &mut State) {
    let (sw, sh) = display.size();
    let t = st.text();
    let mut ui = Ui::new(display.surface(), st.hover, None, st.pressed);
    ui.backdrop();
    let ww = ui.uu(1000).min(sw.saturating_sub(32));
    let wh = ui.uu(640).min(sh.saturating_sub(24));
    let frame = Rect::new((sw as i32 - ww as i32) / 2, (sh as i32 - wh as i32) / 2, ww, wh);
    let client = ui.window_ex(frame, "FossAi", false, false);

    // The name and the question.
    let x = client.x + pad(&ui);
    let logo = ui.uu(44);
    let tile = Rect::new(x, client.y + ui.u(26), logo, logo);
    draw::horizontal_gradient(ui.s, tile, logo / 4, P.acc2, P.acc, 255);
    let big = mini_ui::typeface::display_face(logo * 2 / 3);
    mini_ui::typeface::draw_centered(ui.s, big, tile, "F", Color::rgb(0xFF, 0xFF, 0xFF), 255);
    let face = mini_ui::typeface::face(Role::Heading, mini_ui::typeface::Tier::Large);
    let fy = client.y + ui.u(26) + (ui.u(44) - i32::from(face.line)) / 2;
    mini_ui::typeface::draw(ui.s, face, x + ui.u(58), fy, "FossAi", P.ink, 255);
    let mut y = client.y + ui.u(92);
    ui.text(Role::Heading, x, y, t.heading, P.ink);
    y += i32::from(ui.face(Role::Heading).line) + ui.u(6);
    ui.text(Role::Body, x, y, t.sub, P.ink3);

    // The two cards.
    let gap = ui.u(24);
    let cards_top = client.y + ui.u(160);
    let card_w = (client.w as i32 - 2 * pad(&ui) - gap) / 2;
    let card_h = ui.uu(236);
    let left = Rect::new(x, cards_top, card_w as u32, card_h);
    let right = Rect::new(x + card_w + gap, cards_top, card_w as u32, card_h);
    card(&mut ui, left, Fi::Usb, t.live_title, t.live_text, t.live_btn, Ctl::Kind(0), Ctl::ChoiceLive, st.selected == 0);
    card(&mut ui, right, Fi::Drive, t.inst_title, t.inst_text, t.inst_btn, Ctl::Kind(1), Ctl::ChoiceInstall, st.selected == 1);

    // The hint under the cards (and the failure note, when the loader came back).
    let mut note_y = cards_top + card_h as i32 + ui.u(18);
    let note_w = client.w - 2 * pad(&ui) as u32;
    if st.failed {
        let text = if NO_SYSTEM.load(Ordering::Relaxed) { t.files } else { t.failed };
        note_y += ui.note(Rect::new(x, note_y, note_w, ui.uu(40)), text, true) + ui.u(10);
    }
    ui.note(Rect::new(x, note_y, note_w, ui.uu(40)), t.hint, false);

    // The bottom bar: the language switch and the keys.
    let bar = ui.u(64);
    let top = client.bottom() - bar;
    draw::blend_rect(ui.s, Rect::new(client.x + 1, top, client.w - 2, 1), P.line2.color, P.line2.alpha);
    let width = ui.face(Role::Body).width(t.switch) + ui.uu(4);
    ui.button(Rect::new(x, top + (bar - ui.u(30)) / 2, width, ui.uu(30)), t.switch, Ctl::ChoiceLang, Btn::Link, true);
    let ky = top + (bar - i32::from(ui.face(Role::Caption).line)) / 2;
    ui.text_right(Role::Caption, client.right() - pad(&ui), ky, t.keys, P.ink4);

    st.hits = core::mem::take(&mut ui.hits);
    drop(ui);
    display.present();
}

fn hit_at(st: &State, x: i32, y: i32) -> Option<Hit> {
    st.hits.iter().rev().find(|hit| {
        let r = hit.rect;
        x >= r.x && y >= r.y && x < r.x + r.w as i32 && y < r.y + r.h as i32
    }).copied()
}

/// Show the window and wait for the person. `failed` = the live loader was
/// started and came back (it could not start the system).
pub fn run(display: &mut Display, failed: bool) -> Pick {
    let (width, height) = display.size();
    let mut pointers = Pointers::open(width, height);
    let mut st = State { selected: 0, russian: !failed || START_LANG.load(Ordering::Relaxed) == 1, failed, hover: None, pressed: None, hits: Vec::new() };
    let mut dirty = true;
    let mut shown = false;
    let mut silent = 0u32;
    loop {
        if dirty {
            render(display, &mut st);
            if pointers.present() {
                display.set_cursor(Some((pointers.x, pointers.y)));
            }
            dirty = false;
            if !shown {
                shown = true;
                logln!("[choice] shown: live (default) or install, mouse {}", if pointers.present() { "found" } else { "not found" });
                for hit in &st.hits {
                    if matches!(hit.ctl, Ctl::ChoiceLive | Ctl::ChoiceInstall | Ctl::ChoiceLang) {
                        logln!("[choice] spot {} at {},{} {}x{}", hit.ctl.name(), hit.rect.x, hit.rect.y, hit.rect.w, hit.rect.h);
                    }
                }
            }
        }

        let mut idle = true;
        let mut chosen = None;
        if let Some(key) = keys::poll() {
            idle = false;
            match key {
                Key::Left | Key::Up => st.selected = 0,
                Key::Right | Key::Down => st.selected = 1,
                Key::Tab => st.selected = 1 - st.selected,
                Key::Enter => chosen = Some(if st.selected == 0 { Pick::Live } else { Pick::Install }),
                // The language by keys (the test bench presses `e`).
                Key::Char('e' | 'E') => st.russian = false,
                Key::Char('r' | 'R') => st.russian = true,
                // The screen report for a photo (8.12).
                Key::Report => display.show_report(),
                // The next way of filling the screen (8.12, the P52).
                Key::Variant => {
                    let variant = display.cycle_variant();
                    logln!("[choice] screen variant {variant}");
                    let (w, h) = display.size();
                    pointers = Pointers::open(w, h);
                }
                _ => {}
            }
            dirty = true;
        }

        let update = pointers.poll();
        if update.moved || update.pressed || update.released || update.wheel != 0 {
            idle = false;
            if update.moved {
                let hover = hit_at(&st, pointers.x, pointers.y).map(|hit| hit.ctl);
                if hover != st.hover {
                    st.hover = hover;
                    dirty = true;
                }
                display.set_cursor(Some((pointers.x, pointers.y)));
            }
            if update.pressed {
                st.pressed = hit_at(&st, pointers.x, pointers.y).map(|hit| hit.ctl);
                dirty = true;
            }
            if update.released {
                let under = hit_at(&st, pointers.x, pointers.y).map(|hit| hit.ctl);
                if st.pressed.is_some() && st.pressed == under {
                    match under {
                        Some(Ctl::Kind(i)) => st.selected = i.min(1),
                        Some(Ctl::ChoiceLive) => chosen = Some(Pick::Live),
                        Some(Ctl::ChoiceInstall) => chosen = Some(Pick::Install),
                        Some(Ctl::ChoiceLang) => st.russian = !st.russian,
                        _ => {}
                    }
                }
                st.pressed = None;
                dirty = true;
            }
        }

        if let Some(pick) = chosen {
            START_LANG.store(usize::from(st.russian), Ordering::Relaxed);
            display.set_cursor(None);
            logln!("[choice] picked {}", if pick == Pick::Live { "live" } else { "install" });
            return pick;
        }

        if idle {
            silent += 1;
            if silent >= IDLE_TICKS {
                logln!("[choice] no input for about a minute: starting the live system (it never writes to a disk)");
                START_LANG.store(usize::from(st.russian), Ordering::Relaxed);
                display.set_cursor(None);
                return Pick::Live;
            }
            boot::stall(Duration::from_millis(8));
        } else {
            silent = 0;
        }
    }
}

/// The "Preparing FossAi to start" window (8.12): a heading, a sentence and an
/// empty progress bar; returns the bar's rectangle. `full` draws the bar full
/// (the loader copies parts of that picture over the empty one).
fn render_preparing(display: &mut Display, full: bool) -> Rect {
    let (sw, sh) = display.size();
    let t = if START_LANG.load(Ordering::Relaxed) == 1 { &RU } else { &EN };
    let mut ui = Ui::new(display.surface(), None, None, None);
    ui.backdrop();
    let ww = ui.uu(680).min(sw.saturating_sub(32));
    let wh = ui.uu(200).min(sh.saturating_sub(24));
    let frame = Rect::new((sw as i32 - ww as i32) / 2, (sh as i32 - wh as i32) / 2, ww, wh);
    let client = ui.window_ex(frame, "FossAi", false, false);
    let x = client.x + pad(&ui);
    let width = client.w - 2 * pad(&ui) as u32;
    let mut y = client.y + ui.u(28);
    y += ui.wrap(Role::Heading, x, y, width, t.prep_title, P.ink) + ui.u(10);
    ui.wrap(Role::Body, x, y, width, t.prep_text, P.ink3);
    let bar = Rect::new(x, client.bottom() - ui.u(44), width, ui.uu(8));
    ui.progress(bar, if full { 1000 } else { 0 });
    drop(ui);
    bar
}

/// Show the preparation window and build the picture the live loader keeps
/// on the screen while it reads the system (see [`boot_info::LiveSplash`]).
/// The vectors own the pixels the splash points to.
fn preparing(display: &mut Display) -> Option<(boot_info::LiveSplash, Vec<u32>, Vec<u32>)> {
    let bar = render_preparing(display, true);
    let full = display.panel_pixels(bar);
    let bar = render_preparing(display, false);
    display.present();
    let (width, height) = display.size();
    let f = display.factor();
    let picture = display.panel_pixels(Rect::new(0, 0, width, height))?;
    let full = full?;
    let splash = boot_info::LiveSplash {
        magic: boot_info::LiveSplash::MAGIC,
        pixels: picture.as_ptr() as u64,
        width: width * f,
        height: height * f,
        x: 0,
        y: 0,
        bar_x: bar.x as u32 * f,
        bar_y: bar.y as u32 * f,
        bar_w: bar.w * f,
        bar_h: bar.h * f,
        bar_full: full.as_ptr() as u64,
        backdrop: P.wall_bottom.pixel(),
    };
    Some((splash, picture, full))
}

/// Live start with the text log instead of the splash (11.12, see `start_live`).
const LIVE_VERBOSE: bool = true;

/// Start the live loader from the ESP of this medium. Returns only when it did
/// not take over (it could not be loaded, or it came back with an error).
pub fn start_live(display: &mut Display) {
    display.set_cursor(None);
    // 11.12, Roman: on the P52 the splash stood with an empty bar and nothing
    // said what happened. Until the hardware is understood the live start is
    // verbose: no splash, the loader prints its log and the kernel its boot
    // log on the screen (`boot_info::LIVE_VERBOSE_TAG` in the load options).
    let prepared = if LIVE_VERBOSE { None } else { preparing(display) };
    if LIVE_VERBOSE {
        logln!("[choice] verbose live start: the loader and the kernel print their log on the screen");
    } else if prepared.is_none() {
        logln!("[choice] no splash for the live loader (linear path or no memory)");
    }
    let image = boot::image_handle();
    let Some(path) = live_path(image) else {
        logln!("[choice] cannot build the path of the live loader");
        return;
    };
    let Ok(device_path) = <&DevicePath>::try_from(path.as_slice()) else {
        logln!("[choice] the path of the live loader is not a device path");
        return;
    };
    let source = LoadImageSource::FromDevicePath { device_path, boot_policy: BootPolicy::ExactMatch };
    let child = match boot::load_image(image, source) {
        Ok(child) => child,
        Err(err) => {
            logln!("[choice] cannot load \\EFI\\FOSSAI\\LIVE.EFI: {err:?}");
            return;
        }
    };
    // The splash address goes in the load options: tag + little-endian u64.
    let mut options = [0u8; 16];
    if LIVE_VERBOSE {
        options[..8].copy_from_slice(&boot_info::LIVE_VERBOSE_TAG);
        match boot::open_protocol_exclusive::<LoadedImage>(child) {
            // SAFETY: `options` lives on this stack frame until `start_image`.
            Ok(mut loaded) => unsafe { loaded.set_load_options(options.as_ptr(), 8) },
            Err(err) => logln!("[choice] cannot set the loader's options: {err:?}"),
        }
    } else if let Some((splash, _, _)) = &prepared {
        options[..8].copy_from_slice(&boot_info::LIVE_SPLASH_TAG);
        options[8..].copy_from_slice(&(core::ptr::from_ref(splash) as u64).to_le_bytes());
        match boot::open_protocol_exclusive::<LoadedImage>(child) {
            Ok(mut loaded) => {
                // SAFETY: `options` and the splash it points to live on this
                // stack frame until `start_image` below returns.
                unsafe { loaded.set_load_options(options.as_ptr(), options.len() as u32) };
                logln!("[choice] splash {}x{} handed to the live loader", splash.width, splash.height);
            }
            Err(err) => logln!("[choice] cannot set the loader's options: {err:?}"),
        }
    }
    if LIVE_VERBOSE {
        // The loader's log is text (23.12): firmware in graphics mode hides it.
        display.text_console();
    }
    logln!("[choice] starting the live loader (\\EFI\\FOSSAI\\LIVE.EFI)");
    match boot::start_image(child) {
        Ok(()) => logln!("[choice] the live loader returned"),
        Err(err) => {
            logln!("[choice] the live loader returned: {err:?}");
            // `NOT_FOUND`: no kernel on the medium and no ISO 9660 volume
            // (14.12, the Sony VAIO: a stick written by Rufus in ISO mode).
            if err.status() == uefi::Status::NOT_FOUND {
                NO_SYSTEM.store(true, Ordering::Relaxed);
            }
        }
    }
    // The loader may have switched the screen mode (the Sony: 1024x768 while
    // this window was drawn for another mode - Blt out of bounds, a panic).
    display.restore_mode();
}

/// The live loader found no system on the medium (14.12): the failure note
/// says how the stick was most likely written.
static NO_SYSTEM: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Device path of `\EFI\FOSSAI\LIVE.EFI` on the device this installer was
/// loaded from: the device's path without its end node, then a file path node,
/// then the end node.
fn live_path(image: uefi::Handle) -> Option<Vec<u8>> {
    let params = OpenProtocolParams { handle: image, agent: image, controller: None };
    // SAFETY: `GetProtocol` registers nobody as a consumer; the pointer is read
    // while the returned guard lives and not kept.
    let loaded = unsafe { boot::open_protocol::<LoadedImage>(params, OpenProtocolAttributes::GetProtocol) }.ok()?;
    let device = loaded.device()?;
    let mut bytes = crate::disks::device_path_bytes(device)?;
    // The end node (type 0x7F, 4 bytes) goes; a file node and a new end follow.
    if bytes.len() < 4 || bytes[bytes.len() - 4] != 0x7F {
        return None;
    }
    bytes.truncate(bytes.len() - 4);
    let name = "\\EFI\\FOSSAI\\LIVE.EFI";
    let units: Vec<u16> = name.encode_utf16().chain(core::iter::once(0)).collect();
    let length = 4 + 2 * units.len();
    bytes.extend_from_slice(&[0x04, 0x04, length as u8, (length >> 8) as u8]);
    for unit in units {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes.extend_from_slice(&[0x7F, 0xFF, 0x04, 0x00]);
    Some(bytes)
}
