// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! Собственные значки программ Windows на рабочем столе (23.12).
//!
//! `.exe` (и пакет `.fpk` со значком в манифесте) на столе сначала рисуется общим значком файла, а свой - из ресурсов
//! PE, тем же разбором, что в «Файлах» и «Открыть с помощью»
//! ([`sysconf::peicon`], см. `launch::icon_image`) - появляется следом: файл
//! читает отдельная служебная задача, кадр стола её не ждёт. Когда очередь
//! пуста, задача завершается (в простое ничего не висит, правило 8
//! AGENTS.md); готовое запоминается, не больше [`KEPT`] значков.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

use mini_ui::image::Image;
use mini_ui::paint::{self, Ctx};
use mini_ui::typeface::Role;
use mini_ui::{Rect, Surface, draw};

use crate::sync::SpinLock;

/// Сколько готовых значков помнится.
const KEPT: usize = 64;

/// Готовые: путь и значок (`None` - в файле его нет, общий остаётся).
static DONE: SpinLock<Vec<(String, Option<Image>)>> = SpinLock::new(Vec::new());
/// Ждущие чтения.
static QUEUE: SpinLock<Vec<String>> = SpinLock::new(Vec::new());
/// Что-то дочиталось с прошлого вопроса стола.
static READY: AtomicBool = AtomicBool::new(false);
/// Служебная задача идёт.
static WORKER: AtomicBool = AtomicBool::new(false);

/// Программа Windows по имени.
#[must_use]
pub fn is_exe(path: &str) -> bool {
    path.len() > 4 && path[path.len() - 4..].eq_ignore_ascii_case(".exe")
}

/// Пакет `.fpk` по имени.
#[must_use]
pub fn is_package(path: &str) -> bool {
    path.len() > 4 && path[path.len() - 4..].eq_ignore_ascii_case(".fpk")
}

/// Файл, чей значок берётся из него самого (программа Windows, пакет).
#[must_use]
pub fn has_own_icon(path: &str) -> bool {
    is_exe(path) || is_package(path)
}

/// Нарисовать свой значок `.exe` в `tile`. `false` - его (пока) нет: рисуется
/// общий, а файл поставлен в очередь.
pub fn draw(path: &str, back: &mut Surface, tile: Rect, ctx: Ctx) -> bool {
    {
        let done = DONE.lock();
        if let Some((_, icon)) = done.iter().find(|(known, _)| known == path) {
            return match icon {
                Some(image) => {
                    image.draw(back, tile);
                    if is_exe(path) {
                        proton_badge(back, ctx, tile);
                    } else {
                        package_badge(back, tile);
                    }
                    true
                }
                None => false,
            };
        }
    }
    enqueue(path);
    false
}

/// Плашка Proton (как в «Файлах»): круг с белой «P» в правом нижнем углу.
fn proton_badge(back: &mut Surface, ctx: Ctx, rect: Rect) {
    let side = (rect.w * 2 / 5).max(ctx.px(8));
    let badge = Rect::new(rect.right() - side as i32, rect.bottom() - side as i32, side, side);
    draw::rounded(back, Rect::new(badge.x - 1, badge.y - 1, side + 2, side + 2), side / 2 + 1, mini_ui::Color::rgb(255, 255, 255), 255);
    draw::rounded(back, badge, side / 2, mini_ui::Color::rgb(0x6A, 0x3D, 0xE8), 255);
    if side >= ctx.px(12) {
        let face = ctx.face(Role::Caption);
        let w = face.width("P");
        let y = badge.y + (side as i32 - i32::from(face.line)) / 2;
        paint::text_clipped(ctx, back, Role::Caption, badge.x + (side as i32 - w as i32) / 2, y, side, "P", mini_ui::Color::rgb(255, 255, 255));
    }
}

/// Плашка «пакет»: общий значок пакета в углу значка из манифеста.
fn package_badge(back: &mut Surface, rect: Rect) {
    let side = (rect.w * 2 / 5).max(8);
    let badge = Rect::new(rect.right() - side as i32, rect.bottom() - side as i32, side, side);
    draw::rounded(back, Rect::new(badge.x - 1, badge.y - 1, side + 2, side + 2), side / 4 + 1, mini_ui::Color::rgb(255, 255, 255), 255);
    if let Some(image) = super::appicon::file_icon("x.fpk", false) {
        image.draw(back, badge);
    }
}

/// Значок пакета из его манифеста: картинка `icon=/opt/<имя>/<файл>` из самого `.fpk`.
fn package_picture(path: &str) -> Option<Image> {
    struct At<'a>(&'a dyn crate::vfs::Node);
    impl At<'_> {
        fn bytes(&self, at: u64, len: usize) -> Option<Vec<u8>> {
            let mut buf = Vec::new();
            buf.try_reserve_exact(len).ok()?;
            buf.resize(len, 0);
            (self.0.read_at(at, &mut buf).ok()? == len).then_some(buf)
        }
    }
    crate::fs::with_fs(path, |fs, inner| {
        let node = fs.resolve(inner).ok()?;
        let at = At(&*node);
        let size = node.metadata().size;
        let head = fpk::Header::parse(&at.bytes(0, fpk::HEADER_SIZE)?).ok()?;
        let len = head.manifest_len as usize;
        if len == 0 || len > 256 * 1024 || (fpk::HEADER_SIZE + len) as u64 > size {
            return None;
        }
        let bytes = at.bytes(fpk::HEADER_SIZE as u64, len)?;
        let manifest = fpk::Manifest::parse(&head, &bytes).ok()?;
        let icon = manifest.field("icon")?.trim();
        let name = manifest.field("name").unwrap_or("").trim();
        let rel = icon.strip_prefix(alloc::format!("/opt/{name}/").as_str())?;
        let entry = manifest.files().filter_map(Result::ok).find(|entry| entry.path == rel)?;
        if entry.size == 0 || entry.size > 256 * 1024 {
            return None;
        }
        Image::parse(&at.bytes(head.payload_offset().checked_add(entry.offset)?, entry.size as usize)?)
    })
    .flatten()
}

fn enqueue(path: &str) {
    {
        let mut queue = QUEUE.lock();
        if queue.iter().any(|known| known == path) {
            return;
        }
        queue.push(String::from(path));
    }
    if !WORKER.swap(true, Ordering::AcqRel) && crate::sched::spawn_daemon("exe-icons", worker).is_err() {
        WORKER.store(false, Ordering::Release);
    }
}

/// Читает очередь по одному файлу, пока она не опустеет.
fn worker() {
    loop {
        let next = QUEUE.lock().pop();
        let Some(path) = next else {
            WORKER.store(false, Ordering::Release);
            // Кто-то встал в очередь между проверкой и флагом - не терять его.
            if QUEUE.lock().is_empty() || WORKER.swap(true, Ordering::AcqRel) {
                return;
            }
            continue;
        };
        let package = is_package(&path);
        let icon = if package { package_picture(&path) } else { super::launch::icon_image(&path, 0) };
        let kind = if package { "fpk picture" } else { "pe" };
        match &icon {
            Some(image) => crate::kprintln!("  desktop     : exe icon '{path}': {kind} {}x{}", image.width, image.height),
            None => crate::kprintln!("  desktop     : exe icon '{path}': generic"),
        }
        {
            let mut done = DONE.lock();
            if done.len() >= KEPT {
                done.remove(0);
            }
            done.push((path, icon));
        }
        READY.store(true, Ordering::Release);
        crate::sched::sleep_ms(20);
    }
}

/// Дочиталось ли что-то (стол перерисует значки). Спрашивает такт стола.
pub fn take_ready() -> bool {
    // Не чаще раза в четверть секунды: двадцать пакетов дочитываются подряд, и
    // стол не должен перечитываться после каждого (кадр держится дольше).
    let now = crate::time::uptime_ms();
    if !READY.load(Ordering::Acquire) || now.saturating_sub(LAST_SHOWN.load(Ordering::Relaxed)) < 250 {
        return false;
    }
    LAST_SHOWN.store(now, Ordering::Relaxed);
    READY.swap(false, Ordering::AcqRel)
}

/// Когда стол последний раз перечитал значки (мс).
static LAST_SHOWN: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
