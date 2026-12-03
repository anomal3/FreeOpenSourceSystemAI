//! Уведомления о USB (03.12): флешка подключена или вынута, геймпад, устройство,
//! которое система не подняла.
//!
//! Источник — [`crate::usb::events`]: драйверы контроллеров и накопителей
//! записывают туда каждое изменение шины. Стол смотрит на счётчик раз в кадр и
//! показывает карточку только о том, что случилось после его запуска:
//! устройства, найденные при загрузке, — не новость. За экраном блокировки
//! карточки ждут: счётчик не сдвигается, пока стол заперт.

use alloc::string::String;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use mini_ui::glyphicon::Icon;
use mini_ui::paint::Tone;

use super::appicon::Art;
use super::compositor::Compositor;
use crate::kprintln;
use crate::usb::events::{self, Change, Event};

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
        (Change::Failed, kind) => Some(Card {
            head: "USB",
            title: String::from("Устройство USB не опознано"),
            text: if kind == "unsupported" {
                alloc::format!("{id} ({}): для такого устройства в системе нет драйвера", event.place)
            } else {
                alloc::format!("{id} ({}) не ответило: {}", event.place, event.detail)
            },
            open: "Журнал событий",
            start: String::from("/bin/eventlog"),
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
