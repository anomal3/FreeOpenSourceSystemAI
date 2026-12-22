//! Уведомления о USB (03.12): флешка подключена или вынута, геймпад, устройство,
//! которое система не подняла.
//!
//! Источник — [`crate::usb::events`]: драйверы контроллеров и накопителей
//! записывают туда каждое изменение шины. Стол смотрит на счётчик раз в кадр и
//! показывает карточку только о том, что случилось после его запуска:
//! устройства, найденные при загрузке, — не новость. За экраном блокировки
//! карточки ждут: счётчик не сдвигается, пока стол заперт.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use mini_ui::glyphicon::Icon;
use mini_ui::paint::Tone;

use super::appicon::Art;
use super::compositor::Compositor;
use crate::kprintln;
use crate::sync::SpinLock;
use crate::usb::events::{self, Change, Event};

/// Устройства без драйвера, о которых уже сказано (14.12): `VID:PID` и
/// место. Встроенные камера, сканер отпечатков, Bluetooth (ThinkPad P52)
/// пропадают и появляются на шине сами, и карточка о каждом их появлении —
/// не новость. Об одном и том же — раз за загрузку; в журнале — всегда.
static TOLD_UNSUPPORTED: SpinLock<Vec<(u16, u16, String)>> = SpinLock::new(Vec::new());

/// Сказать ли об устройстве без драйвера: только в первый раз.
fn first_time_unsupported(event: &Event) -> bool {
    let mut told = TOLD_UNSUPPORTED.lock();
    if told.iter().any(|(v, p, place)| *v == event.vendor && *p == event.product && *place == event.place) {
        return false;
    }
    if told.len() < 64 {
        told.push((event.vendor, event.product, event.place.clone()));
    }
    true
}

/// Последнее показанное (или пропущенное) значение счётчика.
static SEEN: AtomicU32 = AtomicU32::new(0);
/// Счётчик уже запомнен при первом взгляде.
static STARTED: AtomicBool = AtomicBool::new(false);

/// Карточка: заголовок над ней, название, текст, кнопка, что она запускает,
/// значок.
struct Card {
    head: &'static str,
    title: String,
    text: String,
    open: &'static str,
    start: String,
    art: Art,
}

/// Раз в кадр: появились ли изменения шины, о которых стоит сказать.
pub fn tick(desktop: &mut Compositor) {
    let now = events::generation();
    if !STARTED.swap(true, Ordering::Relaxed) {
        SEEN.store(now, Ordering::Relaxed);
        return;
    }
    let seen = SEEN.load(Ordering::Relaxed);
    if now == seen || desktop.locked() {
        return;
    }
    SEEN.store(now, Ordering::Relaxed);
    // Несколько событий сразу (флешка: подключена, смонтирована) — карточка
    // одна, о последнем, о котором есть что сказать.
    let Some(card) = events::since(seen).iter().filter_map(card_for).last() else {
        return;
    };
    let (area, panel_top) = desktop.toast_place();
    if let Some(toast) = super::toast::Toast::notice(
        card.head,
        &card.title,
        &card.text,
        card.open,
        &card.art,
        card.start.clone(),
        if card.start.is_empty() { fpk::Rights::NONE } else { fpk::Rights::ALL },
        area,
        panel_top,
        desktop.scale(),
    ) {
        desktop.show_toast(toast);
        kprintln!("  desktop     : notification '{}' ({})", card.title, card.text);
    }
}

/// Что сказать о событии; `None` — не о чем (мышь, клавиатура, хаб: Windows
/// о них тоже молчит).
fn card_for(event: &Event) -> Option<Card> {
    let id = alloc::format!("{:04x}:{:04x}", event.vendor, event.product);
    match (event.change, event.kind) {
        // NTFS, который Windows не закрыла (22.12): открыт, но только на
        // чтение — сказать почему и что сделать (`detail` = «метка\u{1}причина»).
        (Change::Mounted, "NTFS-ro") => {
            let (label, why) = event.detail.split_once('\u{1}').unwrap_or((event.detail.as_str(), ""));
            let label = if label.is_empty() { "без метки" } else { label };
            Some(Card {
                head: "USB-накопитель",
                title: String::from("Открыт только для чтения"),
                text: alloc::format!("«{label}» (NTFS) открыт как {}: {why}", event.place),
                open: "Открыть",
                start: alloc::format!("/bin/files {}", event.place),
                art: Art::Tile(Icon::Removable, Tone::Muted),
            })
        }
        (Change::Mounted, fs) => {
            let label = if event.detail.is_empty() { String::from("без метки") } else { event.detail.clone() };
            Some(Card {
                head: "USB-накопитель",
                title: String::from("Накопитель подключён"),
                text: alloc::format!("«{label}» ({fs}) открыт как {}", event.place),
                open: "Открыть",
                start: alloc::format!("/bin/files {}", event.place),
                art: Art::Tile(Icon::Removable, Tone::Accent),
            })
        }
        (Change::Unmounted, _) => {
            let label = if event.detail.is_empty() { String::from("без метки") } else { event.detail.clone() };
            Some(Card {
                head: "USB-накопитель",
                title: String::from("Накопитель извлечён"),
                text: alloc::format!("«{label}» больше недоступен ({})", event.place),
                open: "Понятно",
                start: String::new(),
                art: Art::Tile(Icon::Removable, Tone::Muted),
            })
        }
        (Change::Failed, "storage") => Some(Card {
            head: "USB-накопитель",
            title: String::from("Накопитель не открыт"),
            text: event.detail.clone(),
            open: "Журнал событий",
            start: String::from("/bin/eventlog"),
            art: Art::Tile(Icon::Removable, Tone::Bad),
        }),
        (Change::Failed, "unsupported") => {
            if !first_time_unsupported(event) {
                kprintln!("  desktop     : {id} ({}) has no driver; said once already, no card", event.place);
                return None;
            }
            Some(Card {
                head: "USB",
                title: String::from("Устройство USB не опознано"),
                text: alloc::format!("{id} ({}): для такого устройства в системе нет драйвера", event.place),
                open: "Журнал событий",
                start: String::from("/bin/eventlog"),
                art: Art::Tile(Icon::Devices, Tone::Bad),
            })
        }
        // Не ответило после всех попыток (14.12): кнопка сохраняет отчёт
        // (`bugreport usb`: журнал USB, подробности отказов, VID:PID) — на
        // сервер, если есть сеть, и всегда файлом .fbr на стол и на флешку.
        (Change::Failed, _) => Some(Card {
            head: "USB",
            title: String::from("Устройство USB не опознано"),
            text: alloc::format!("{id} ({}) не ответило: {}", event.place, event.detail),
            open: "Сохранить отчёт",
            start: String::from("/bin/bugreport usb"),
            art: Art::Tile(Icon::Devices, Tone::Bad),
        }),
        (Change::Arrived, "gamepad") => Some(Card {
            head: "USB",
            title: String::from("Геймпад подключён"),
            text: alloc::format!("{id}, {}", event.place),
            open: "Понятно",
            start: String::new(),
            art: Art::Tile(Icon::Devices, Tone::Accent),
        }),
        (Change::Gone, "gamepad") => Some(Card {
            head: "USB",
            title: String::from("Геймпад отключён"),
            text: alloc::format!("{id}, {}", event.place),
            open: "Понятно",
            start: String::new(),
            art: Art::Tile(Icon::Devices, Tone::Muted),
        }),
        _ => None,
    }
}
