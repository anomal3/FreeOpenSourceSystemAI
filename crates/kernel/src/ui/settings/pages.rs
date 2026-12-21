//! Страницы «Параметров» — что на каждой написано (фаза 69b).
//!
//! Правило одно на все страницы: строка стоит здесь, только если за ней есть
//! то, что она называет. Переключатель, который ничего не переключает, и
//! сведение, которого система о себе не знает, хуже пустого места — поэтому
//! страницы короче, чем в макете, и это не недоделка, а честность.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use mini_ui::draw;
use mini_ui::iconset::Fi;
use mini_ui::paint::{self, Tone, Weight};
use mini_ui::theme;
use mini_ui::typeface::Role;
use mini_ui::{Color, Rect};

use crate::input::keymap::Layout as KeyLayout;
use crate::{arch, config, fs};

use super::kit::{self, Ctl, Pass, line_h, row};
use super::{Deed, Field, LookDeed, MODES, PanelPref, Programs, Section, SettingsView, TouchDeed};

impl SettingsView {
    /// Тело страницы: от `y` (уже с учётом прокрутки) вниз.
    pub(super) fn page_body(&self, pass: &mut Pass, x: i32, y: i32, w: u32) {
        match self.page {
            Section::Home => self.home(pass, x, y, w),
            Section::System => {
                let mut y = y;
                for section in [Section::Display, Section::Sound, Section::Power, Section::Storage, Section::Remote, Section::Developers, Section::About] {
                    y = nav_row(pass, x, y, w, section);
                }
            }
            Section::Display => self.display(pass, x, y, w),
            Section::Sound => sound_page(pass, x, y, w),
            Section::Power => power(pass, x, y, w),
            Section::Storage => self.storage(pass, x, y, w),
            Section::About => self.about(pass, x, y, w),
            Section::Remote => super::remote::page(pass, x, y, w),
            Section::Developers => self.developers(pass, x, y, w),
            Section::Devices => {
                let mut y = y;
                for section in [Section::Keyboard, Section::Usb, Section::Network] {
                    y = nav_row(pass, x, y, w, section);
                }
            }
            Section::Keyboard => keyboard(pass, x, y, w),
            Section::Usb => self.usb(pass, x, y, w),
            Section::Network => self.network(pass, x, y, w),
            Section::Sharing => sharing(pass, x, y, w),
            Section::Wifi => self.wifi_page(pass, x, y, w),
            Section::WifiKnown => self.wifi_known(pass, x, y, w),
            Section::WifiProps => self.wifi_props(pass, x, y, w),
            Section::Personal => personal(pass, x, y, w),
            Section::Wallpaper => super::background::page(pass, x, y, w),
            Section::LockScreen => {
                let y = super::background::lock_page(pass, x, y, w);
                saver_rows(pass, x, y, w);
            }
            Section::Colors => colors(pass, x, y, w),
            Section::Appearance => appearance(pass, x, y, w),
            Section::Dock => dock(pass, x, y, w),
            Section::Start => start_page(pass, x, y, w),
            Section::Explorer => explorer(pass, x, y, w),
            Section::Apps => self.apps(pass, x, y, w),
            Section::Packages => self.packages_page(pass, x, y, w),
            Section::Components => self.components_page(pass, x, y, w),
            Section::Services => services(pass, x, y, w),
            Section::DefaultApps => default_apps(pass, x, y, w),
            Section::Accounts => self.accounts(pass, x, y, w),
            Section::Time => time(pass, x, y, w),
            Section::Privacy => self.privacy(pass, x, y, w),
            Section::Update => self.update(pass, x, y, w),
            Section::Recovery => self.recovery(pass, x, y, w),
        }
    }

    // ── Главная ──────────────────────────────────────────────────────────────

    fn home(&self, pass: &mut Pass, x: i32, y: i32, w: u32) {
        let ctx = pass.ctx;
        let p = ctx.palette;
        let gap = ctx.px(12);
        let wide = w >= ctx.px(600);
        let left_w = if wide { (w - gap) / 2 } else { w };
        let hero_h = ctx.px(176);

        // ── Карточка машины ─────────────────────────────────────────────────
        let card = Rect::new(x, y, left_w, hero_h);
        if kit::hero_card(pass, card) {
            let shot = Rect::new(card.x + ctx.px(16) as i32, card.y + ctx.px(36) as i32, ctx.px(150).min(left_w / 2), ctx.px(96));
            mini_desktop(pass, shot);
            let tx = shot.right() + ctx.px(16) as i32;
            let room = (card.right() - ctx.px(14) as i32 - tx).max(0) as u32;
            let mut ty = card.y + ctx.px(26) as i32;
            pass.text(Role::Title, tx, ty, room, "FossAi", p.ink);
            ty += line_h(ctx, Role::Title) + ctx.px(4) as i32;
            let version = format!("{} · {}", crate::version_text(), arch::ARCH_NAME);
            pass.text(Role::Caption, tx, ty, room, &version, p.ink3);
            ty += line_h(ctx, Role::Caption) + ctx.px(2) as i32;
            pass.text(Role::Caption, tx, ty, room, "UEFI", p.ink3);
            ty += line_h(ctx, Role::Caption) + ctx.px(2) as i32;
            let slot = match crate::slot::booted() {
                Some(slot) => format!("Активный слот {}", slot.name()),
                None => String::from("Живая система с носителя"),
            };
            pass.text(Role::Caption, tx, ty, room, &slot, p.ink3);
            ty += line_h(ctx, Role::Caption) + ctx.px(10) as i32;
            let link = "Сведения о системе";
            let lw = ctx.face(Role::Body).width(link).min(room);
            let rect = Rect::new(tx, ty, lw, line_h(ctx, Role::Body) as u32);
            let focused = pass.deed(rect, Deed::Open(Section::About));
            let ink = p.acc_ink;
            pass.text(Role::Body, tx, ty, room, link, ink);
            if focused {
                pass.on(|s| draw::hline(s, rect.x, rect.bottom(), rect.w, ink, 255));
            }
        }

        // ── Состояние и место ───────────────────────────────────────────────
        let (rx, ry, rw) = if wide { (x + (left_w + gap) as i32, y, w - left_w - gap) } else { (x, card.bottom() + gap as i32, w) };
        let half = (hero_h - gap) / 2;
        let state = Rect::new(rx, ry, rw, half);
        let installed = crate::slot::booted().is_some();
        let state_focused = pass.deed(state, Deed::Open(Section::Update));
        if kit::hero_card(pass, state) {
            if state_focused {
                pass.on(|s| draw::rounded_stroke(s, state, ctx.px(10), p.acc, 255));
            }
            let d = ctx.px(32);
            let cx = state.x + ctx.px(16) as i32 + d as i32 / 2;
            let cy = state.y + state.h as i32 / 2;
            kit::ok_badge(pass, cx, cy, d, Tone::Ok);
            let tx = cx + d as i32 / 2 + ctx.px(14) as i32;
            let room = (state.right() - ctx.px(14) as i32 - tx).max(0) as u32;
            let both = line_h(ctx, Role::Body) + ctx.px(3) as i32 + line_h(ctx, Role::Caption);
            let ty = state.y + (state.h as i32 - both) / 2;
            let (title, sub) = if installed {
                ("Система установлена", "Обновления ставятся во второй слот")
            } else {
                ("Работает с носителя", "На диски машины ничего не пишется")
            };
            pass.text(Role::Body, tx, ty, room, title, p.ink);
            pass.text(Role::Caption, tx, ty + line_h(ctx, Role::Body) + ctx.px(3) as i32, room, sub, p.ink4);
        }
        let space = Rect::new(rx, state.bottom() + gap as i32, rw, hero_h - half - gap);
        if kit::hero_card(pass, space) {
            let pad = ctx.px(16);
            let inner_w = rw.saturating_sub(pad * 2);
            let by = space.y + (space.h as i32 - (line_h(ctx, Role::Body) + ctx.px(14) as i32)) / 2;
            match self.cache.space.first() {
                Some((_, total, free)) => {
                    kit::usage_bar(pass, space.x + pad as i32, by, inner_w, "Хранилище", total - free, *total);
                }
                None => {
                    let (free, total) = super::super::memory_mib();
                    kit::usage_bar(pass, space.x + pad as i32, by, inner_w, "Память", (total - free) << 20, total << 20);
                }
            }
        }
        let mut y = if wide { card.bottom() } else { space.bottom() };

        // ── Рекомендуемые ───────────────────────────────────────────────────
        y = pass.group(x, y + ctx.px(8) as i32, w, "Рекомендуемые");
        let slot_desc = match crate::slot::booted() {
            Some(slot) => format!("Слот {} активен · откат на прежний слот включён", slot.name()),
            None => String::from("Обновлять можно установленную систему"),
        };
        y = row(pass, x, y, w, Some(Fi::Refresh), "Обновление системы", &slot_desc, Ctl::Nav, Some(Deed::Open(Section::Update)));
        let mounts = format!("Точек монтирования: {}", fs::mounted().len());
        y = row(pass, x, y, w, Some(Fi::Drive), "Хранилище", &mounts, Ctl::Nav, Some(Deed::Open(Section::Storage)));
        let packages = match &self.cache.packages {
            Some(Ok(list)) if list.is_empty() => String::from("Пока не установлено ни одного"),
            Some(Ok(list)) => format!("Установлено: {}", list.len()),
            _ => String::from("Реестр пакетов не прочитан"),
        };
        y = row(pass, x, y, w, Some(Fi::Package), "Пакеты", &packages, Ctl::Nav, Some(Deed::Open(Section::Packages)));

        // ── Быстрые настройки ───────────────────────────────────────────────
        y = pass.group(x, y + ctx.px(8) as i32, w, "Быстрые настройки");
        let dark = theme::chosen_dark();
        y = row(pass, x, y, w, Some(Fi::Moon), "Тёмная тема", "", Ctl::Toggle(dark), Some(Deed::Theme(!dark)));
        let uptime = super::super::panel::shows(PanelPref::Uptime);
        y = row(pass, x, y, w, Some(Fi::Clock), "Показывать аптайм на панели", "Время работы рядом с часами", Ctl::Toggle(uptime), Some(Deed::Panel(PanelPref::Uptime, !uptime)));
        // Как «Эффекты анимации» в Windows. На медленной машине анимация и
        // включённая не играется — стол сам видит, что кадры не успевают.
        let animations = super::super::panel::shows(PanelPref::Animations);
        y = row(pass, x, y, w, Some(Fi::Monitor), "Анимация окон", "Открытие, сворачивание и разворот окон", Ctl::Toggle(animations), Some(Deed::Panel(PanelPref::Animations, !animations)));
        row(pass, x, y, w, Some(Fi::Palette), "Акцентный цвет", "", Ctl::NavValue(theme::accent().title()), Some(Deed::Open(Section::Colors)));
    }

    // ── Система ──────────────────────────────────────────────────────────────

    fn display(&self, pass: &mut Pass, x: i32, y: i32, w: u32) {
        let ctx = pass.ctx;
        let switchable = crate::display::can_switch();
        // Мониторов несколько — раскладка, как в Windows (см. `displays`); с
        // одним — прежний список разрешений.
        if self.displays.multi() {
            let y = self.displays.page(pass, x, y, w);
            if !self.displays.confirming() {
                self.scale_rows(pass, x, y, w);
            }
            return;
        }
        let mut y = pass.group(x, y, w, "Разрешение экрана");
        if switchable {
            for (width, height) in crate::display::modes(&MODES) {
                let label = format!("{width} × {height}");
                let current = (width, height) == self.screen;
                y = row(pass, x, y, w, None, &label, "", Ctl::Radio(current), Some(Deed::Mode(width, height)));
            }
            y = pass.note(x, y + ctx.px(4) as i32, w, "Меняется сразу и запоминается на следующий запуск.");
        } else {
            let label = format!("{} × {}", self.screen.0, self.screen.1);
            y = row(pass, x, y, w, Some(Fi::Monitor), "Разрешение", "Задаёт прошивка (UEFI GOP) до загрузки ядра", Ctl::Mono(&label), None);
            y = pass.note(x, y + ctx.px(4) as i32, w, "Сменить режим может только драйвер видеокарты — для этой его в системе пока нет.");
        }
        self.scale_rows(pass, x, y, w);
    }

    /// «Масштаб и макет» — общая часть обеих страниц «Дисплея».
    fn scale_rows(&self, pass: &mut Pass, x: i32, y: i32, w: u32) {
        let ctx = pass.ctx;
        let mut y = pass.group(x, y, w, "Масштаб и макет");
        let scale = match ctx.scale.pct() {
            125 => "125 %",
            150 => "150 %",
            175 => "175 %",
            200 => "200 %",
            _ => "100 %",
        };
        y = row(pass, x, y, w, Some(Fi::Sliders), "Масштаб сейчас", "", Ctl::Value(scale), None);
        // Выбор действует сразу (20.11): стол перестраивается целиком.
        let chosen = theme::scale_choice();
        for (choice, label, hint) in [
            (0, "Авто", "200 % на экранах от 3840 точек (4K), иначе 100 %"),
            (100, "100 %", ""),
            (125, "125 %", ""),
            (150, "150 %", "для 2560×1440 — крупнее и чётко"),
            (175, "175 %", ""),
            (200, "200 %", "для 4K и мелких точек"),
        ] {
            y = row(pass, x, y, w, None, label, hint, Ctl::Radio(chosen == choice), Some(Deed::Scale(choice)));
        }
        y = pass.note(x, y + ctx.px(4) as i32, w, "Масштаб применяется сразу ко всему: панели, окнам и программам.");
        y = row(pass, x, y, w, Some(Fi::Monitor), "Ориентация", "", Ctl::Value("Альбомная"), None);
        depth_rows(pass, x, y, w);
    }

    fn storage(&self, pass: &mut Pass, x: i32, y: i32, w: u32) {
        let ctx = pass.ctx;
        let mut y = y;
        for (point, total, free) in &self.cache.space {
            let card = Rect::new(x, y, w, ctx.px(64));
            if kit::hero_card(pass, card) {
                let label = format!("Том {point}");
                kit::usage_bar(pass, card.x + ctx.px(16) as i32, card.y + ctx.px(16) as i32, w.saturating_sub(ctx.px(32)), &label, total - free, *total);
            }
            y = card.bottom() + ctx.px(8) as i32;
        }
        let disks: Vec<Vec<&str>> = self
            .cache
            .devices
            .lines()
            .filter(|line| line.starts_with("disk\t"))
            .map(|line| line.split('\t').collect())
            .collect();
        if !disks.is_empty() {
            y = pass.group(x, y, w, "Диски");
            for fields in &disks {
                let name = fields.get(1).copied().unwrap_or("?");
                let size = fields.get(2).copied().unwrap_or("");
                let mib = size.trim_end_matches(" MiB").parse::<u64>().ok();
                let size = mib.map_or_else(|| size.to_string(), |mib| kit::size_text(mib << 20));
                y = row(pass, x, y, w, Some(Fi::Drive), name, "Носитель найден при загрузке", Ctl::Mono(&size), None);
            }
        }
        y = pass.group(x, y, w, "Смонтировано");
        for (point, kind) in fs::mounted() {
            let point = if point.is_empty() { "/" } else { point };
            y = row(pass, x, y, w, Some(Fi::FolderOpen), point, "", Ctl::Mono(kind), None);
        }
        y = pass.group(x, y, w, "Проверка тома");
        y = row(pass, x, y, w, Some(Fi::ShieldCheck), "Проверить сейчас", "Только чтение; исправления — при следующей загрузке", Ctl::Button("Проверить", Weight::Normal), Some(Deed::CheckDisks));
        pass.note(x, y + ctx.px(4) as i32, w, "Чинить том под работающей системой нельзя: его держит редактор.");
    }

    fn about(&self, pass: &mut Pass, x: i32, y: i32, w: u32) {
        // Имя компьютера, редакция и компоненты установщика (29.11, `signin`).
        let y = self.identity(pass, x, y, w);
        let mut y = pass.group(x, y, w, "Устройство");
        let cpus = crate::smp::online();
        let cpu = format!("{} · ядер: {cpus}", arch::ARCH_NAME);
        y = row(pass, x, y, w, Some(Fi::Cpu), "Процессор", "", Ctl::Value(&cpu), None);
        let (free, total) = super::super::memory_mib();
        let memory = format!("{} МиБ · свободно {} МиБ", total, free);
        y = row(pass, x, y, w, Some(Fi::Memory), "Память", "", Ctl::Value(&memory), None);
        // Where the memory went (29.11, Roman on the live stick: «всё закрыл —
        // занято 11652 МБ»): the packages unpacked into the RAM `/opt` and
        // `/var`, given back only by a reboot.
        let volumes = fs::ramvol::usage();
        if fs::ramvol::live() {
            let packages: u64 = volumes.iter().filter(|(path, _)| matches!(*path, "/opt" | "/var")).map(|(_, bytes)| bytes).sum();
            let text = format!("{} МиБ", packages >> 20);
            y = row(pass, x, y, w, Some(Fi::Memory), "Пакеты живой флешки в памяти", "Распакованы в память, освобождаются перезагрузкой", Ctl::Value(&text), None);
        }
        let all: u64 = volumes.iter().map(|(_, bytes)| bytes).sum();
        if all > 0 {
            let text = format!("{} МиБ", all >> 20);
            y = row(pass, x, y, w, Some(Fi::Memory), "Тома в памяти", "/opt, /var, /root, /tmp без диска под ними", Ctl::Value(&text), None);
        }
        let screen = format!("{} × {}", self.screen.0, self.screen.1);
        y = row(pass, x, y, w, Some(Fi::Monitor), "Экран", "", Ctl::Mono(&screen), None);
        let pci = self.cache.devices.lines().filter(|line| line.starts_with("pci\t")).count();
        let missing = self.cache.devices.lines().filter(|line| line.starts_with("pci\t") && line.split('\t').nth(5) == Some("none")).count();
        let bus = format!("{pci} · без драйвера {missing}");
        y = row(pass, x, y, w, Some(Fi::Layers), "Устройства PCI", "Подробно — в «Диспетчере устройств»", Ctl::Value(&bus), None);
        y = row(pass, x, y, w, Some(Fi::Info), "Загрузка", "", Ctl::Value("UEFI"), None);

        y = pass.group(x, y, w, "Система");
        y = row(pass, x, y, w, Some(Fi::Info), "Версия", "", Ctl::Mono(&crate::version_text()), None);
        y = row(pass, x, y, w, Some(Fi::FileCode), "Ядро", "Написано с нуля на Rust, без std", Ctl::Value("FossAi"), None);
        let uptime = crate::time::uptime_ms() / 1000;
        let up = format!("{} ч {:02} мин", uptime / 3600, (uptime / 60) % 60);
        y = row(pass, x, y, w, Some(Fi::Clock), "Время работы", "", Ctl::Value(&up), None);
        let root = fs::mounted().into_iter().find(|(point, _)| point.is_empty()).map_or("—", |(_, kind)| kind);
        row(pass, x, y, w, Some(Fi::Drive), "Корень", "", Ctl::Mono(root), None);
    }

    // ── Устройства ───────────────────────────────────────────────────────────

    fn usb(&self, pass: &mut Pass, x: i32, y: i32, w: u32) {
        let mut y = pass.group(x, y, w, "Подключено");
        let mut any = false;
        for line in self.cache.devices.lines().filter(|line| line.starts_with("usb\t")) {
            let fields: Vec<&str> = line.split('\t').collect();
            let port = fields.get(1).copied().unwrap_or("");
            let id = fields.get(2).copied().unwrap_or("");
            let kind = fields.get(3).copied().unwrap_or("usb device");
            let driver = fields.get(4).copied().unwrap_or("");
            let title = usb_kind_ru(kind);
            let desc = format!("{driver} · {port} · {id}");
            y = row(pass, x, y, w, Some(Fi::Usb), &title, &desc, Ctl::Chip("РАБОТАЕТ", Tone::Ok), None);
            any = true;
        }
        if !any {
            y = pass.note(x, y, w, "Ни одного устройства USB не подключено.");
        }
        // Геймпады (24.11.2026): что ядро видит сейчас - кнопки, стики,
        // курки; игры Windows получают их как геймпад Xbox 360 (XInput).
        let pads = crate::usb::gamepad::pads();
        if !pads.is_empty() {
            y = pass.group(x, y, w, "Игровые контроллеры");
            for pad in pads {
                let state = pad.state;
                let desc = format!(
                    "Кнопки: {} · левый стик {}, {} · правый {}, {} · курки {}, {} · для игр: /dev/input/event{}",
                    state.pressed(),
                    state.lx,
                    state.ly,
                    state.rx,
                    state.ry,
                    state.lt,
                    state.rt,
                    pad.index
                );
                let title = format!("{} ({:04x}:{:04x})", pad.name, pad.vendor, pad.product);
                y = row(pass, x, y, w, Some(Fi::Usb), &title, &desc, Ctl::Chip("РАБОТАЕТ", Tone::Ok), None);
            }
        }
        y = pass.group(x, y, w, "Контроллеры");
        for line in self.cache.devices.lines().filter(|line| line.starts_with("pci\t") && line.contains("usb controller")) {
            let fields: Vec<&str> = line.split('\t').collect();
            let address = fields.get(1).copied().unwrap_or("");
            let id = fields.get(2).copied().unwrap_or("");
            let class = fields.get(3).copied().unwrap_or("");
            let driver = fields.get(4).copied().unwrap_or("-");
            let state = fields.get(5).copied().unwrap_or("");
            let title = class.trim_start_matches("usb controller").trim().trim_matches(|c| c == '(' || c == ')').to_uppercase();
            let title = if title.is_empty() { String::from("USB") } else { title };
            let desc = format!("{address} · {id}");
            let (chip, tone) = match state {
                "active" => (driver, Tone::Ok),
                "idle" => ("НЕ ЗАНЯТ", Tone::Muted),
                // 14.12: драйвер взял устройство и не смог запустить.
                "failed" => ("СБОЙ ЗАПУСКА", Tone::Warn),
                _ => ("НЕТ ДРАЙВЕРА", Tone::Warn),
            };
            let chip = chip.to_uppercase();
            y = row(pass, x, y, w, Some(Fi::Server), &title, &desc, Ctl::Chip(&chip, tone), None);
        }
    }

    fn network(&self, pass: &mut Pass, x: i32, y: i32, w: u32) {
        let ctx = pass.ctx;
        // Wi-Fi (03.11) — первым, если у машины есть что включать: на
        // телефоне это единственная связь, и искать её ниже карты Ethernet,
        // которой нет, человек не станет.
        let wifi = crate::wifi::state();
        // «Параметры общего доступа» (24.11) — первой строкой, как ссылка
        // «Дополнительные параметры общего доступа» в Windows.
        let mut y = y;
        // The PC (03.12): «Wi-Fi» first, as in Windows 11, its own page.
        if wifi != crate::wifi::State::Absent && !theme::is_mobile() {
            y = self.wifi_entry(pass, x, y, w);
        }
        y = nav_row(pass, x, y, w, Section::Sharing);
        if wifi != crate::wifi::State::Absent && theme::is_mobile() {
            y = pass.group(x, y, w, "Wi-Fi");
            // Тумблер — как у телефонов: включён, пока блок не выключен.
            let (desc, on, deed) = match wifi {
                crate::wifi::State::Off => ("Выключен", false, Some(Deed::WifiOn)),
                crate::wifi::State::Failed => ("Включить не вышло — подробности ниже; нажмите ещё раз", false, Some(Deed::WifiOn)),
                crate::wifi::State::Starting | crate::wifi::State::FirmwareUp => ("Включается: питание, прошивки, процессоры блока…", true, None),
                crate::wifi::State::Scanning => ("Ищет сети поблизости…", true, None),
                _ => ("Включён", true, Some(Deed::WifiOff)),
            };
            y = row(pass, x, y, w, Some(Fi::Globe), "Wi-Fi", desc, Ctl::Toggle(on), deed);
            if wifi == crate::wifi::State::Ready && !crate::wifi::joining() {
                y = row(pass, x, y, w, Some(Fi::Search), "Искать сети", "Обновить список поблизости", Ctl::Button("Обновить", Weight::Normal), Some(Deed::WifiScan));
            }
            if wifi == crate::wifi::State::Ready {
                if crate::wifi::joining() {
                    y = row(pass, x, y, w, Some(Fi::Wifi), "Подключается…", "Аутентификация, ассоциация, обмен ключами WPA2", Ctl::Value(""), None);
                } else if let Some(ssid) = crate::wifi::connected() {
                    // Как у смартфона: что за подключение и адрес — сразу под именем.
                    let address = crate::net::status()
                        .filter(|status| !status.address.is_unspecified())
                        .map_or_else(|| String::from("адрес ещё не получен (DHCP)"), |status| format!("IP {}", status.address));
                    y = row(pass, x, y, w, Some(Fi::Wifi), &ssid, &address, Ctl::Value("подключено"), None);
                    if let Some((channel, security, bssid)) = crate::wifi::link() {
                        let point = format!(
                            "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                            bssid[0], bssid[1], bssid[2], bssid[3], bssid[4], bssid[5]
                        );
                        let band = format!("{channel} (2,4 ГГц)");
                        y = row(pass, x, y, w, None, "Защита", "", Ctl::Value(security), None);
                        y = row(pass, x, y, w, None, "Канал", "", Ctl::Value(&band), None);
                        y = row(pass, x, y, w, None, "Точка доступа", "", Ctl::Mono(&point), None);
                    }
                    y = row(pass, x, y, w, None, "Забыть сеть", "Пароль сотрётся, подключение разорвётся", Ctl::Button("Забыть", Weight::Normal), Some(Deed::WifiForget(ssid.clone())));
                } else {
                    for line in crate::wifi::report() {
                        y = row(pass, x, y, w, None, &line, "", Ctl::Value(""), None);
                    }
                }
                let networks = crate::wifi::networks();
                y = pass.group(x, y, w, "Сети поблизости");
                if networks.is_empty() {
                    y = row(pass, x, y, w, Some(Fi::Search), "Сетей не найдено", "Нажмите «Обновить», чтобы искать ещё раз", Ctl::Value(""), None);
                }
                for (ssid, channel) in networks.iter().take(24) {
                    let name = if ssid.is_empty() { "(скрытая сеть)" } else { ssid.as_str() };
                    let chosen = self.net.wifi_ssid.as_deref() == Some(ssid.as_str()) && !ssid.is_empty();
                    let known = !ssid.is_empty() && crate::wifi::saved_password(ssid).is_some();
                    let note = if chosen {
                        format!("канал {channel} · введите пароль")
                    } else if crate::wifi::connected().as_deref() == Some(ssid.as_str()) {
                        format!("канал {channel} · подключено")
                    } else if known {
                        format!("канал {channel} · сохранена")
                    } else {
                        format!("канал {channel}")
                    };
                    // Скрытую сеть по имени не выбрать — имени у неё нет.
                    let deed = (!ssid.is_empty()).then(|| Deed::WifiPick(ssid.clone()));
                    let control = if ssid.is_empty() { Ctl::Value("") } else { Ctl::Nav };
                    y = row(pass, x, y, w, Some(Fi::Wifi), name, &note, control, deed);
                    if chosen {
                        y = self.field_row(pass, x, y, w, Field::WifiPassword, "Пароль", "Пусто — открытая сеть без пароля");
                        y = row(pass, x, y, w, None, "Подключиться", "", Ctl::Button("Подключиться", Weight::Primary), Some(Deed::WifiConnect));
                    }
                }
            } else {
                for line in crate::wifi::report() {
                    y = row(pass, x, y, w, None, &line, "", Ctl::Value(""), None);
                }
            }
        }
        if crate::net::status().is_none() {
            if wifi != crate::wifi::State::Absent {
                return;
            }
            let y = row(pass, x, y, w, Some(Fi::Globe), "Сетевая карта", "Драйверы: Intel, Realtek, Atheros/Killer, virtio-net", Ctl::Value("не найдена"), None);
            pass.note(x, y + ctx.px(4) as i32, w, "Адрес задавать нечему: раздел оживёт вместе с драйвером для вашей карты.");
            return;
        }
        let Some(now) = crate::net::adapter::snapshot() else {
            return;
        };
        // «Назначение IP» (13.12, Роман: IP правят не в «Параметрах», а в
        // «Сетевых подключениях», как в Windows): что действует сейчас, а
        // «Изменить» открывает «Свойства: IP версии 4 (TCP/IPv4)» адаптера.
        y = pass.group(x, y, w, "Параметры IP");
        let ip_how = if now.dhcp { "Автоматически (DHCP)" } else { "Вручную" };
        let dns_how = if now.dns_manual { "вручную" } else { "автоматически" };
        let ip_desc = format!("{ip_how} · DNS-серверы {dns_how} · меняется в «Сетевых подключениях»");
        y = row(pass, x, y, w, Some(Fi::NetworkWired), "Назначение IP", &ip_desc, Ctl::Button("Изменить", Weight::Normal), Some(Deed::Launch("/bin/ncpa --ipv4")));

        // «Состояние» (11.12), как окно состояния адаптера Windows: связь,
        // адрес и откуда он, счётчики, и словами — что не так.
        y = pass.group(x, y, w, "Состояние");
        let link = match (now.enabled, now.link) {
            (false, _) => String::from("отключён"),
            (true, Some((true, mbps))) if mbps >= 1000 => format!("есть · {} Гбит/с", mbps / 1000),
            (true, Some((true, mbps))) if mbps > 0 => format!("есть · {mbps} Мбит/с"),
            (true, Some((true, _))) => String::from("есть"),
            (true, Some((false, _))) => String::from(if now.kind == "wireless" { "нет подключения" } else { "кабель не подключён" }),
            (true, None) => String::from("нет данных у драйвера"),
        };
        y = row(pass, x, y, w, Some(Fi::NetworkWired), "Подключение", now.device, Ctl::Value(&link), None);
        let mac = format!("{}", crate::net::eth::Display(now.mac));
        y = row(pass, x, y, w, Some(Fi::Globe), "Аппаратный адрес", "", Ctl::Mono(&mac), None);
        let shown = |value: crate::net::ipv4::Ipv4| if value.is_unspecified() || !now.enabled { String::from("нет") } else { format!("{value}") };
        let address = if now.address.is_unspecified() || !now.enabled {
            String::from(if now.dhcp { "ещё не получен" } else { "нет" })
        } else {
            format!("{}/{}", now.address, now.netmask.prefix().unwrap_or(0))
        };
        let origin = if !now.dhcp {
            String::from("Задан вручную")
        } else {
            now.dhcp_server.map_or_else(|| String::from("По DHCP: ждёт ответа сервера"), |server| format!("Получен по DHCP от {server}"))
        };
        y = row(pass, x, y, w, Some(Fi::Info), "Адрес IPv4", &origin, Ctl::Mono(&address), None);
        let gateway = shown(now.gateway);
        y = row(pass, x, y, w, Some(Fi::ArrowRight), "Основной шлюз", "", Ctl::Mono(&gateway), None);
        let dns = match (shown(now.dns1), now.dns2.is_unspecified()) {
            (first, true) => first,
            (first, false) => format!("{first}, {}", now.dns2),
        };
        let dns_from = if now.dns_manual { "Заданы вручную" } else { "Автоматически" };
        y = row(pass, x, y, w, Some(Fi::Search), "DNS-серверы", dns_from, Ctl::Mono(&dns), None);
        let sent = format!("{} пакетов · {}", now.tx_frames, bytes_text(now.tx_bytes));
        y = row(pass, x, y, w, Some(Fi::ArrowUp), "Отправлено", "", Ctl::Value(&sent), None);
        let received = format!("{} пакетов · {}", now.rx_frames, bytes_text(now.rx_bytes));
        y = row(pass, x, y, w, Some(Fi::Download), "Принято", "", Ctl::Value(&received), None);
        let (fine, why) = crate::net::adapter::diagnose();
        let title = if fine { "Сеть работает" } else { "Что не так" };
        y = row(pass, x, y, w, Some(if fine { Fi::Check } else { Fi::Warning }), title, &why, Ctl::Button("Диагностика", Weight::Normal), Some(Deed::NetDiag));

        // «Дополнительные сетевые параметры» Windows 11 (13.12): окно
        // адаптеров - включение, отключение, свойства, IP и DNS вручную.
        // Последними на странице: порядок клавиатуры выше не меняется.
        y = pass.group(x, y, w, "Дополнительные сетевые параметры");
        y = row(pass, x, y, w, Some(Fi::NetworkWired), "Дополнительные параметры сетевого адаптера", "Сетевые подключения: адаптеры, состояние, отключение, IP и DNS", Ctl::Button("Открыть", Weight::Normal), Some(Deed::Launch("/bin/ncpa")));
        row(pass, x, y, w, Some(Fi::Info), "Свойства адаптера", "Компоненты и IP версии 4 (TCP/IPv4)", Ctl::Button("Свойства", Weight::Normal), Some(Deed::Launch("/bin/ncpa --props")));
    }

    /// Строка с полем ввода справа.
    pub(super) fn field_row(&self, pass: &mut Pass, x: i32, y: i32, w: u32, field: Field, label: &str, note: &str) -> i32 {
        let ctx = pass.ctx;
        let p = ctx.palette;
        let h = ctx.px(60);
        let rect = Rect::new(x, y, w, h);
        let fw = ctx.px(220).min(w / 2);
        let slot = Rect::new(rect.right() - ctx.px(18) as i32 - fw as i32, rect.y + (h as i32 - ctx.px(32) as i32) / 2, fw, ctx.px(32));
        let focused = pass.deed_in(slot, rect, Deed::NetEdit(field));
        let next = y + (h + ctx.px(4)) as i32;
        if !kit::hero_card(pass, rect) {
            return next;
        }
        let tx = rect.x + ctx.px(18) as i32;
        let room = (slot.x - tx - ctx.px(12) as i32).max(0) as u32;
        let both = line_h(ctx, Role::Body) + ctx.px(3) as i32 + line_h(ctx, Role::Caption);
        let ty = rect.y + (h as i32 - both) / 2;
        pass.text(Role::Body, tx, ty, room, label, p.ink);
        pass.text(Role::Caption, tx, ty + line_h(ctx, Role::Body) + ctx.px(3) as i32, room, note, p.ink4);
        // Пароль — звёздочками, по одной на знак (знака «•» в шрифте нет).
        let dots;
        let shown = if field.secret() {
            dots = "*".repeat(self.net.text(field).chars().count());
            dots.as_str()
        } else {
            self.net.text(field)
        };
        text_field(pass, slot, shown, self.net.editing == Some(field), focused);
        next
    }

    // ── Программы Windows (P12, 18.11) ──────────────────────────────────────

    /// Программы, поставленные в префиксы Proton: ярлыки удаления, которые
    /// записал их установщик («Uninstall …»), и для каждого префикса —
    /// «Установка и удаление программ» Wine (`uninstaller`: всё, что есть в
    /// реестре префикса, в том числе MSI без ярлыков). Без пакета `proton` и
    /// префиксов — раздела нет.
    fn windows_programs(&self, pass: &mut Pass, x: i32, y: i32, w: u32) -> i32 {
        use super::super::panel::{proton_line, windows_prefixes, windows_shortcuts};
        let prefixes = windows_prefixes();
        if prefixes.is_empty() {
            return y;
        }
        let mut y = pass.group(x, y, w, "Программы Windows");
        for shortcut in windows_shortcuts().into_iter().filter(|shortcut| shortcut.uninstall) {
            let line = proton_line(&shortcut.args());
            y = row(pass, x, y, w, Some(Fi::Package), &shortcut.caption, &shortcut.prefix, Ctl::Button("Удалить", Weight::Normal), Some(Deed::Run(line)));
        }
        for prefix in prefixes {
            let line = proton_line(&format!("--env=WINEPREFIX={prefix} uninstaller"));
            y = row(pass, x, y, w, Some(Fi::Folder), "Установка и удаление программ", &prefix, Ctl::Button("Открыть", Weight::Normal), Some(Deed::Run(line)));
        }
        y
    }

    // ── Приложения ───────────────────────────────────────────────────────────

    fn apps(&self, pass: &mut Pass, x: i32, y: i32, w: u32) {
        let count = match &self.cache.packages {
            Some(Ok(list)) => format!("Установлено: {}", list.len()),
            _ => String::from(Section::Packages.blurb()),
        };
        let mut y = row(pass, x, y, w, Some(Fi::Package), "Пакеты", &count, Ctl::Nav, Some(Deed::Open(Section::Packages)));
        // 21.12: the list of everything installed and its removal with traces.
        y = row(pass, x, y, w, Some(Fi::Trash), "Программы и компоненты", "Пакеты, компоненты и программы Windows: удаление со следами, поиск остатков", Ctl::Button("Открыть", Weight::Normal), Some(Deed::Launch("/bin/appwiz")));
        y = nav_row(pass, x, y, w, Section::Components);
        y = nav_row(pass, x, y, w, Section::Services);
        y = nav_row(pass, x, y, w, Section::DefaultApps);
        y = pass.group(x, y, w, "Установка");
        row(pass, x, y, w, Some(Fi::Download), "Установить пакет из файла", ".fpk раскладывается в /opt/<имя>, запись — в /var/lib/pkg", Ctl::Button("Обзор…", Weight::Primary), Some(Deed::ChooseFile));
    }

    /// «Сетевые компоненты» (21.12): что из тяжёлых пакетов стоит, что
    /// качается и сколько, что ждёт сеть; «Скачать», «Повторить», «Удалить».
    fn components_page(&self, pass: &mut Pass, x: i32, y: i32, w: u32) {
        use super::super::netcomp;
        let wanted = netcomp::wanted();
        let states = netcomp::states();
        let running = netcomp::running();
        let mut y = pass.group(x, y, w, "Скачиваются из интернета");
        // Known first, then whatever else `want=` names (DDK and others).
        let mut ids: Vec<(String, String, String)> = netcomp::KNOWN
            .iter()
            .map(|k| (k.id.to_string(), k.title.to_string(), format!("{} · загрузка ~{} МБ", k.about, k.mib)))
            .collect();
        for id in wanted.iter().chain(states.iter().map(|s| &s.id)) {
            if !ids.iter().any(|(have, ..)| have == id) {
                ids.push((id.clone(), id.clone(), String::new()));
            }
        }
        for (id, title, about) in ids {
            let state = states.iter().find(|s| s.id == id);
            let package = state.map_or(id.as_str(), |s| if s.package.is_empty() { id.as_str() } else { s.package.as_str() });
            let installed = netcomp::installed(package);
            let want = wanted.iter().any(|have| *have == id);
            let title = state.map_or(title.clone(), |s| if s.title.is_empty() || s.title == s.id { title.clone() } else { s.title.clone() });
            let (desc, ctl, deed) = if installed {
                let version = state.map(|s| s.version.clone()).unwrap_or_default();
                let desc = if version.is_empty() { String::from("Установлен") } else { format!("Установлен · версия {version}") };
                (desc, Ctl::Button("Удалить", Weight::Normal), Some(Deed::CompRemove(id.clone())))
            } else if want {
                let desc = match state {
                    Some(s) if s.state != "installed" => netcomp::describe(s),
                    _ if running => String::from("В очереди"),
                    _ => String::from("Ещё не скачан"),
                };
                let busy = running && state.is_some_and(|s| !matches!(s.state.as_str(), "failed" | "retry" | "installed"));
                if busy {
                    (desc, Ctl::Chip("ИДЁТ", Tone::Accent), None)
                } else {
                    (desc, Ctl::Button("Повторить", Weight::Primary), Some(Deed::CompGet(id.clone())))
                }
            } else {
                let desc = if about.is_empty() { String::from("Не установлен") } else { about };
                (desc, Ctl::Button("Скачать", Weight::Primary), Some(Deed::CompGet(id.clone())))
            };
            y = row(pass, x, y, w, Some(Fi::Download), &title, &desc, ctl, deed);
        }
        y = pass.group(x, y, w, "Как это работает");
        y = pass.note(
            x,
            y,
            w,
            "Компоненты качаются фоном с GitHub и зеркала обновлений, с докачкой после обрыва и перезагрузки; без сети ждут подключения. Подпись каталога и SHA-256 файла проверяются, пакет ставит pkg install.",
        );
        let _ = y;
    }

    fn packages_page(&self, pass: &mut Pass, x: i32, y: i32, w: u32) {
        let ctx = pass.ctx;
        match &self.programs {
            Programs::List => {
                // Живьём, а не из запаса: `pkg` ставит и удаляет в фоне, и
                // список обязан показать результат при первой же перерисовке.
                let list = packages();
                let mut y = y;
                match list {
                    Ok(names) => {
                        y = pass.group(x, y, w, &format!("Установлено · {}", names.len()));
                        if names.is_empty() {
                            y = pass.note(x, y, w, "Пока ничего не установлено.");
                        }
                        for name in names {
                            let desc = format!("/opt/{name}");
                            y = row(pass, x, y, w, Some(Fi::Package), &name, &desc, Ctl::Button("Удалить", Weight::Normal), Some(Deed::AskRemove(name.clone())));
                        }
                    }
                    Err(err) => {
                        y = row(pass, x, y, w, Some(Fi::Warning), "Реестр пакетов", &err, Ctl::Chip("ОШИБКА", Tone::Bad), None);
                    }
                }
                y = self.windows_programs(pass, x, y, w);
                y = row(pass, x, y, w, Some(Fi::Trash), "Удаление со следами", "«Программы и компоненты»: следы в реестре и на диске, поиск остатков", Ctl::Button("Открыть", Weight::Normal), Some(Deed::Launch("/bin/appwiz")));
                y = pass.group(x, y, w, "Установка");
                y = row(pass, x, y, w, Some(Fi::Download), "Установить пакет из файла", "Файлы .fpk с носителя, из домашнего каталога и со стола", Ctl::Button("Обзор…", Weight::Primary), Some(Deed::ChooseFile));
                y = pass.group(x, y, w, "Источник");
                y = row(pass, x, y, w, Some(Fi::ShieldCheck), "Подпись пакетов", "Проверяет pkg install", Ctl::Value("Проверяется"), None);
                let _ = y;
            }
            Programs::Choose(found) => {
                let mut y = pass.group(x, y, w, "Найденные файлы");
                if found.is_empty() {
                    pass.note(x, y, w, "В /media, в домашнем каталоге и на столе ничего не нашлось.");
                    return;
                }
                for path in found {
                    y = row(pass, x, y, w, Some(Fi::Package), &short_name(path), path, Ctl::Button("Установить", Weight::Primary), Some(Deed::Install(path.clone())));
                }
                pass.note(x, y + ctx.px(4) as i32, w, "Пакет ставит pkg install; ответ — в терминале.");
            }
            Programs::Confirm(name) => {
                let mut y = pass.group(x, y, w, "Что исчезнет");
                let dir = format!("/opt/{name}");
                let entry = format!("/var/lib/pkg/{name}.pkg");
                y = row(pass, x, y, w, Some(Fi::Folder), "Каталог", "", Ctl::Mono(&dir), None);
                y = row(pass, x, y, w, Some(Fi::FileText), "Запись в реестре", "", Ctl::Mono(&entry), None);
                pass.note(x, y + ctx.px(4) as i32, w, "Вернуть удалённое можно только установкой заново.");
            }
        }
    }

    // ── Обновление и восстановление ──────────────────────────────────────────

    fn update(&self, pass: &mut Pass, x: i32, y: i32, w: u32) {
        let ctx = pass.ctx;
        let p = ctx.palette;
        // Windows Update (03.12): the card says where the update is - checked,
        // found, downloading, written, waiting for the restart, failed - with
        // the bar and the one button that makes sense now.
        let look = update_look(&crate::slot::progress());
        let card = Rect::new(x, y, w, ctx.px(if look.bar.is_some() { 118 } else { 96 }));
        let brect = look.button.as_ref().map(|(label, _)| {
            let bw = kit::button_width(ctx, label);
            Rect::new(card.right() - ctx.px(20) as i32 - bw as i32, card.y + (card.h as i32 - ctx.px(34) as i32) / 2, bw, ctx.px(34))
        });
        let focused = match (look.button.clone(), brect) {
            (Some((_, deed)), Some(rect)) => pass.deed_in(rect, card, deed),
            _ => false,
        };
        if kit::hero_card(pass, card) {
            let d = ctx.px(52);
            let cx = card.x + ctx.px(22) as i32 + d as i32 / 2;
            let cy = card.y + card.h as i32 / 2;
            kit::ok_badge(pass, cx, cy, d, look.tone);
            let tx = cx + d as i32 / 2 + ctx.px(18) as i32;
            let right = brect.map_or(card.right() - ctx.px(20) as i32, |rect| rect.x - ctx.px(12) as i32);
            let room = (right - tx).max(0) as u32;
            let bar_h = if look.bar.is_some() { ctx.px(6) as i32 + ctx.px(10) as i32 } else { 0 };
            let both = line_h(ctx, Role::Title) + ctx.px(4) as i32 + line_h(ctx, Role::Caption) + bar_h;
            let ty = card.y + (card.h as i32 - both) / 2;
            pass.text(Role::Title, tx, ty, room, &look.title, p.ink);
            let sy = ty + line_h(ctx, Role::Title) + ctx.px(4) as i32;
            pass.text(Role::Caption, tx, sy, room, &look.sub, if matches!(look.tone, Tone::Bad) { p.bad_ink } else { p.ink4 });
            if let Some(permille) = look.bar {
                let bar = Rect::new(tx, sy + line_h(ctx, Role::Caption) + ctx.px(10) as i32, room, ctx.px(6));
                pass.on(|s| paint::progress(ctx, s, bar, permille, 1000, Tone::Accent));
            }
            if let (Some((label, _)), Some(rect)) = (look.button, brect) {
                pass.on(|s| paint::button(ctx.on(ctx.flat(p.card)), s, rect, Weight::Primary, label, focused));
            }
        }
        let mut y = card.bottom() + ctx.px(6) as i32;
        // The running version with its build (Roman: «0.9» alone said nothing).
        let current = format!("FossAi {}", crate::version_text());
        let booted = match crate::slot::booted() {
            Some(slot) => format!("Загружена со слота {}", slot.name()),
            None => String::from("Живая система: обновляется установленная"),
        };
        y = row(pass, x, y, w, Some(Fi::Info), "Текущая версия", &booted, Ctl::Mono(&current), None);
        // Необязательные обновления драйверов (03.12, как у Windows Update):
        // что каталог драйверов в сети предлагает устройствам этой машины —
        // по файлу службы `drvd`. Ставит служба от root, страница её просит.
        y = pass.group(x, y, w, "Необязательные обновления драйверов");
        let drivers = &self.cache.drivers;
        if drivers.offers.is_empty() {
            let desc = if drivers.checked == 0 {
                "Каталог драйверов ещё не проверялся"
            } else {
                "Для устройств этого компьютера новых драйверов нет"
            };
            y = row(pass, x, y, w, Some(Fi::Cpu), "Драйверы устройств", desc, Ctl::Button("Проверить", Weight::Normal), Some(Deed::DriversCheck));
        }
        for (index, offer) in drivers.offers.iter().enumerate() {
            let update = offer.kind == "update";
            let title = format!("{} {}", offer.package, offer.version);
            let desc = format!("{} для устройства {}", if update { "Новая версия драйвера" } else { "Драйвер" }, offer.id);
            let button = if update { "Обновить" } else { "Установить" };
            y = row(pass, x, y, w, Some(Fi::Package), &title, &desc, Ctl::Button(button, Weight::Primary), Some(Deed::DriverOffer(index)));
        }
        y = pass.group(x, y, w, "Параметры");
        if let Some(state) = &self.cache.slots {
            let active = format!("{}", state.active.name());
            y = row(pass, x, y, w, Some(Fi::Layers), "Активный слот", "Новая система пишется в другой, этот продолжает работать", Ctl::Mono(&active), None);
            let tries = format!("После {} неудачных загрузок", slots::DEFAULT_TRIES);
            y = row(pass, x, y, w, Some(Fi::Undo), "Автоматический откат", "Загрузчик возвращается к прежнему слоту сам", Ctl::Value(&tries), None);
            let confirmed = if state.confirmed { "Подтверждена" } else { "Не подтверждена" };
            y = row(pass, x, y, w, Some(Fi::Check), "Эта загрузка", "Подтверждается после запуска рабочего стола", Ctl::Value(confirmed), None);
        } else {
            y = row(pass, x, y, w, Some(Fi::Layers), "Слоты A/B", "Есть у установленной системы", Ctl::Value("Нет"), None);
        }
        y = row(pass, x, y, w, Some(Fi::ShieldCheck), "Подпись обновлений", "Ставится только образ с доверенной подписью", Ctl::Value("Обязательна"), None);
        y = row(pass, x, y, w, Some(Fi::Folder), "Что сохраняется", "/etc, /home, /var, /opt живут на разделе состояния", Ctl::Mono("state"), None);
        // 21.12 (Роман: «для чего в параметрах ссылки? в GitHub всё есть»):
        // names and the state of the last poll; the addresses stay in
        // /etc/update.cfg.
        y = pass.group(x, y, w, "Источники обновлений");
        let servers = &self.cache.update_servers;
        if servers.is_empty() {
            y = pass.note(x, y, w, "Источники обновлений не заданы.");
        }
        for server in servers {
            let ctl = match server.chip {
                Some((label, tone)) => Ctl::Chip(label, tone),
                None => Ctl::Value("Не проверялся"),
            };
            y = row(pass, x, y, w, Some(Fi::Globe), &server.name, &server.desc, ctl, None);
        }
        pass.note(x, y + ctx.px(4) as i32, w, "Состояние — по последней проверке. То же из терминала: sysupdate check, sysupdate install.");
    }

    // ── Для разработчиков (21.12) ────────────────────────────────────────────

    /// «Для разработчиков», как в Windows 11: режим разработчика драйверов
    /// (переключатель запускает тот же `ddk devmode on|off`, что терминал, -
    /// с окном подтверждения), DDK как сетевой компонент, свои драйверы.
    fn developers(&self, pass: &mut Pass, x: i32, y: i32, w: u32) {
        let ctx = pass.ctx;
        let dev = &self.cache.dev;
        let mut y = pass.group(x, y, w, "Режим разработчика драйверов");
        y = row(
            pass,
            x,
            y,
            w,
            Some(Fi::ShieldCheck),
            "Режим разработчика драйверов",
            "Ставить и запускать свои драйверы: пакеты ddk-*, подписанные ключом этой машины; журнал ядра (dmesg) и ping без root",
            Ctl::Toggle(dev.mode.on),
            Some(Deed::DevMode(!dev.mode.on)),
        );
        if dev.mode.on {
            let key = format!("{}…", &dev.mode.key[..dev.mode.key.len().min(16)]);
            let mut desc = String::from("Открытый ключ разработчика (закрытый — ~/.config/ddk/devkey)");
            if dev.mode.since != 0 {
                desc = format!("{desc} · включён {}", when(dev.mode.since));
            }
            y = row(pass, x, y, w, Some(Fi::Lock), "Доверенный ключ", &desc, Ctl::Mono(&key), None);
        }
        y = pass.note(x, y, w, "Включение и выключение подтверждаются в окне контроля учётных записей. Ключ доверяется только пакетам ddk-* и только на этой машине. То же из терминала: ddk devmode on|off|status.");
        y = pass.group(x, y + ctx.px(4) as i32, w, "Набор для драйверов (DDK)");
        let (ctl, deed) = if dev.ddk_installed {
            (Ctl::Chip("УСТАНОВЛЕН", Tone::Ok), None)
        } else if dev.ddk_busy {
            (Ctl::Chip("ИДЁТ", Tone::Accent), None)
        } else {
            (Ctl::Button("Установить DDK", Weight::Primary), Some(Deed::CompGet(String::from("ddk"))))
        };
        y = row(pass, x, y, w, Some(Fi::Package), "DDK", &dev.ddk_state, ctl, deed);
        // 21.12, DDK stage 2: rustc and cargo for drivers in Rust.
        let (ctl, deed) = if dev.rust.installed {
            (Ctl::Chip("УСТАНОВЛЕН", Tone::Ok), None)
        } else if dev.rust.busy {
            (Ctl::Chip("ИДЁТ", Tone::Accent), None)
        } else {
            (Ctl::Button("Установить Rust", Weight::Primary), Some(Deed::CompGet(String::from("ddk-rust"))))
        };
        y = row(pass, x, y, w, Some(Fi::Package), "Rust для драйверов", &dev.rust.state, ctl, deed);
        y = pass.group(x, y, w, "Мои драйверы");
        if dev.projects.is_empty() {
            y = pass.note(x, y, w, "В ~/ddk проектов нет. Новый: ddk new <имя> --pci vvvv:dddd [--lang rust], затем ddk build и ddk run.");
        }
        for project in &dev.projects {
            let desc = format!("PCI {} · {}{}", project.pci, if project.rust { "Rust · " } else { "" }, if project.built { "собран" } else { "не собран" });
            let ctl = if project.running { Ctl::Chip("ЗАПУЩЕН", Tone::Ok) } else { Ctl::Value("Не запущен") };
            y = row(pass, x, y, w, Some(Fi::Cpu), &project.name, &desc, ctl, None);
        }
        let _ = y;
    }

    fn recovery(&self, pass: &mut Pass, x: i32, y: i32, w: u32) {
        let ctx = pass.ctx;
        let mut y = pass.group(x, y, w, "Варианты восстановления");
        y = row(pass, x, y, w, Some(Fi::ShieldCheck), "Проверить файловые системы", "Порядок как в e2fsck: inode, каталоги, ссылки, битовые карты", Ctl::Button("Проверить", Weight::Normal), Some(Deed::CheckDisks));
        if let Some(state) = &self.cache.slots {
            let previous = format!("Слот {}", state.previous.name());
            y = row(pass, x, y, w, Some(Fi::Undo), "Предыдущая версия", "Загрузчик вернётся к ней сам, если новая не поднимется", Ctl::Value(&previous), None);
        }
        // Экран загрузки (24.11): логотип с полосой или журнал.
        y = pass.group(x, y, w, "Экран загрузки");
        let verbose = super::super::prefs::boot_verbose();
        y = row(pass, x, y, w, Some(Fi::Terminal), "Подробная загрузка", "Журнал загрузки на экране вместо логотипа и полосы — со следующей загрузки", Ctl::Toggle(verbose), Some(Deed::BootLog(!verbose)));
        y = pass.group(x, y, w, "Меню загрузки");
        y = pass.note(x, y, w, "Нажмите любую клавишу, пока машина загружается, — откроется меню:");
        for (title, desc, key) in [
            ("Безопасный режим", "Без рабочего стола, корень только для чтения", "2"),
            ("Проверить том, затем загрузить", "Найденное чинится до монтирования", "3"),
            ("Безопасный режим с проверкой", "Оба пункта сразу", "4"),
            ("Режим экрана прошивки", "Если экран остаётся чёрным", "5"),
            ("Один процессор", "Если загрузка встаёт на «processors»", "6"),
            ("Подробная загрузка", "Журнал вместо логотипа — только эту загрузку", "7"),
        ] {
            y = row(pass, x, y, w, Some(Fi::History), title, desc, Ctl::Mono(key), None);
        }
        pass.note(x, y + ctx.px(4) as i32, w, "Консоль восстановления и fsck работают даже без корневого тома.");
    }
}

// ── Страницы без состояния окна ─────────────────────────────────────────────

/// Расширения на странице «Программы по умолчанию» — те, что встречаются
/// чаще всего; строка показывается, если файл открывает хоть одна программа.
const DEFAULT_EXTENSIONS: [&str; 14] = ["txt", "md", "log", "json", "html", "png", "jpg", "pdf", "mp3", "mp4", "zip", "rs", "py", "sh"];

// ── Программы по умолчанию ──────────────────────────────────────────────────

fn default_apps(pass: &mut Pass, x: i32, y: i32, w: u32) {
    let mut y = pass.group(x, y, w, "Какой программой открывать файлы");
    let mut shown = 0;
    for ext in DEFAULT_EXTENSIONS {
        let choices = super::super::file_handlers(&format!("file.{ext}"));
        let Some((name, _)) = choices.first() else {
            continue;
        };
        let kind = sysconf::filetypes::kind_of(&format!("file.{ext}"), false);
        let title = format!("{} (.{ext})", kind.name);
        let note = if super::super::prefs::chosen_by_person(ext) { "выбрано вами" } else { "по умолчанию" };
        // Одна программа — менять не на что; несколько — кнопка по кругу.
        y = if choices.len() > 1 {
            row(pass, x, y, w, Some(Fi::Apps), &title, note, Ctl::Button(name, Weight::Normal), Some(Deed::OpenWith(ext)))
        } else {
            row(pass, x, y, w, Some(Fi::Apps), &title, note, Ctl::Value(name), None)
        };
        shown += 1;
    }
    if shown == 0 {
        row(pass, x, y, w, Some(Fi::Info), "Нет программ для файлов", "Поставьте пакет, который открывает файлы (opens= в манифесте)", Ctl::None, None);
    }
}

fn nav_row(pass: &mut Pass, x: i32, y: i32, w: u32, section: Section) -> i32 {
    row(pass, x, y, w, Some(section.icon()), section.title(), section.blurb(), Ctl::Nav, Some(Deed::Open(section)))
}

// ── Персонализация (24.11, одной страницей, как в Windows 11) ───────────────

/// Темы «Выберите тему для применения»: обои темы, тёмная ли, акцент, имя.
/// Каждая — только сочетание того, что и так настраивается по отдельности.
pub(super) const THEMES: [(theme::Wallpaper, bool, theme::Accent, &str); 6] = [
    (theme::Wallpaper::Fossai, true, theme::Accent::Blue, "FossAi"),
    (theme::Wallpaper::Fossai, false, theme::Accent::Blue, "FossAi светлая"),
    (theme::Wallpaper::Night, true, theme::Accent::Violet, "Ночь"),
    (theme::Wallpaper::Ocean, false, theme::Accent::Green, "Океан"),
    (theme::Wallpaper::Sunset, true, theme::Accent::Orange, "Закат"),
    (theme::Wallpaper::Graphite, false, theme::Accent::Rose, "Графит"),
];

/// Окно-образец поверх фона: светлое или тёмное, с кнопкой цвета акцента.
fn sample_window(s: &mut mini_ui::Surface, ctx: mini_ui::paint::Ctx, area: Rect, dark: bool, accent: Color, big: bool) {
    let (fill, line) = if dark { (Color::rgb(0x22, 0x25, 0x2E), Color::rgb(0x5A, 0x60, 0x70)) } else { (Color::rgb(0xF4, 0xF5, 0xF7), Color::rgb(0xB8, 0xBE, 0xC8)) };
    let (ww, wh) = if big { (area.w * 2 / 5, area.h * 3 / 5) } else { (area.w * 2 / 5, area.h * 2 / 5) };
    let win = Rect::new(area.right() - ww as i32 - (area.w / 10) as i32, area.bottom() - wh as i32 - (area.h / 8) as i32, ww, wh);
    draw::rounded(s, win, ctx.px(3), fill, 240);
    if big {
        for i in 0..4 {
            let ly = win.y + ctx.px(10) as i32 + i * ctx.px(7) as i32;
            draw::hline(s, win.x + ctx.px(10) as i32, ly, win.w.saturating_sub(ctx.px(20)) * if i == 3 { 1 } else { 2 } / 2, line, 255);
        }
    }
    let bw = (win.w / 4).max(ctx.px(8));
    let bh = (win.h / 7).max(ctx.px(4));
    let button = Rect::new(win.right() - bw as i32 - ctx.px(6) as i32, win.bottom() - bh as i32 - ctx.px(5) as i32, bw, bh);
    draw::rounded(s, button, ctx.px(2), accent, 255);
}

/// «Персонализация»: образец текущей темы и плитки тем, под ними — строки
/// разделов (Фон, Цвета, Темы, Экран блокировки, Пуск, Панель задач,
/// Значки рабочего стола). Шрифтов система выбирать не умеет — их строки нет.
fn personal(pass: &mut Pass, x: i32, y: i32, w: u32) {
    use super::super::wallpaper;
    let ctx = pass.ctx;
    let p = ctx.palette;
    let gap = ctx.px(10);
    let wide = w >= ctx.px(620);
    let tile_w = ctx.px(112);
    let tile_h = ctx.px(84);
    let tiles_w = tile_w * 3 + gap * 2;
    let label_h = line_h(ctx, Role::Strong) as u32 + ctx.px(10);
    let grid_h = label_h + tile_h * 2 + gap;
    let preview_w = if wide { w.saturating_sub(tiles_w + ctx.px(32)).min(ctx.px(300)) } else { w.min(ctx.px(300)) };
    let preview_h = (preview_w * 10 / 16).min(grid_h);
    let top = y + ctx.px(8) as i32;

    // ── Образец текущей темы ────────────────────────────────────────────
    let preview = Rect::new(x, top + if wide { (grid_h as i32 - preview_h as i32) / 2 } else { 0 }, preview_w, preview_h);
    if pass.visible(preview) {
        let choice = wallpaper::choice();
        let color = wallpaper::color();
        let preset = theme::wallpaper();
        let dark = theme::chosen_dark();
        let accent = theme::accent_color(theme::accent());
        pass.on(|s| {
            let frame = ctx.px(8);
            draw::rounded(s, preview, ctx.px(10), Color::rgb(0x0B, 0x0D, 0x12), 255);
            let inner = Rect::new(preview.x + frame as i32, preview.y + frame as i32, preview.w.saturating_sub(frame * 2), preview.h.saturating_sub(frame * 2));
            super::background::thumb(s, inner, ctx.px(4), &choice, color, preset);
            sample_window(s, ctx, inner, dark, accent, true);
        });
    }

    // ── Плитки тем ───────────────────────────────────────────────────────
    let (gx, gy) = if wide { (x + w as i32 - tiles_w as i32, top) } else { (x, preview.bottom() + ctx.px(16) as i32) };
    let caption = Rect::new(gx, gy, tiles_w, label_h);
    if pass.visible(caption) {
        pass.text(Role::Strong, gx, gy, tiles_w, "Выберите тему для применения", p.ink);
    }
    let current_choice = wallpaper::choice();
    for (index, &(wall, dark, accent, _)) in THEMES.iter().enumerate() {
        let (col, line) = (index as u32 % 3, index as u32 / 3);
        let rect = Rect::new(gx + (col * (tile_w + gap)) as i32, gy + label_h as i32 + (line * (tile_h + gap)) as i32, tile_w, tile_h);
        let focused = pass.deed(rect, Deed::ThemeSet(index as u8));
        if !pass.visible(rect) {
            continue;
        }
        let current = current_choice == super::super::wallpaper::Choice::Preset && theme::wallpaper() == wall && theme::chosen_dark() == dark && theme::accent() == accent;
        let accent_color = theme::accent_color(accent);
        pass.on(|s| {
            let radius = ctx.px(6);
            super::background::thumb(s, rect, radius, &super::super::wallpaper::Choice::Preset, 0, wall);
            sample_window(s, ctx, rect, dark, accent_color, false);
            draw::rounded_stroke(s, rect, radius, p.line3.color, p.line3.alpha);
            if current {
                for i in 1..4 {
                    let ring = Rect::new(rect.x - i, rect.y - i, rect.w + 2 * i as u32, rect.h + 2 * i as u32);
                    draw::rounded_stroke(s, ring, radius + i as u32, p.acc, 255);
                }
            }
            if focused {
                let ring = Rect::new(rect.x - 5, rect.y - 5, rect.w + 10, rect.h + 10);
                draw::rounded_stroke(s, ring, radius + 5, p.ink, 255);
            }
        });
    }
    let grid_bottom = gy + grid_h as i32;
    let mut y = if wide { grid_bottom.max(preview.bottom()) } else { grid_bottom } + ctx.px(12) as i32;

    // ── Разделы ─────────────────────────────────────────────────────────
    let saver = if super::super::saver::settings().enabled { "заставка включена" } else { "заставка выключена" };
    let lock_desc = format!("{}, {saver}", if wallpaper::lock_same() { "Фон как у рабочего стола" } else { "Свой фон" });
    y = row(pass, x, y, w, Some(Fi::Image), "Фон", "Картинка, цвет, расположение; также для экрана блокировки", Ctl::Nav, Some(Deed::Open(Section::Wallpaper)));
    y = row(pass, x, y, w, Some(Fi::Palette), "Цвета", "Тёмная или светлая тема, акцентный цвет, заголовок окна", Ctl::Nav, Some(Deed::Open(Section::Colors)));
    y = row(pass, x, y, w, Some(Fi::Sliders), "Темы", "Современный, простой или классический вид, стиль значков, эффекты", Ctl::Nav, Some(Deed::Open(Section::Appearance)));
    y = row(pass, x, y, w, Some(Fi::Lock), "Экран блокировки", &lock_desc, Ctl::Nav, Some(Deed::Open(Section::LockScreen)));
    y = row(pass, x, y, w, Some(Fi::Apps), "Пуск", "Ширина, разделы и закреплённые программы", Ctl::Nav, Some(Deed::Open(Section::Start)));
    y = row(pass, x, y, w, Some(Fi::Dock), "Панель задач", "Панель или Dock, сторона экрана, автоскрытие, значки", Ctl::Nav, Some(Deed::Open(Section::Dock)));
    row(pass, x, y, w, Some(Fi::Monitor), "Значки рабочего стола", "Какие значки показывать на рабочем столе", Ctl::Nav, Some(Deed::DesktopIcons));
}

fn power(pass: &mut Pass, x: i32, y: i32, w: u32) {
    let ctx = pass.ctx;
    let limit = crate::power::screen_off_after();
    let mut y = pass.group(x, y, w, "Гасить экран без дела");
    for seconds in screen_off_options() {
        let label = if seconds == 0 { String::from("Никогда") } else { format!("Через {}", screen_off_text(seconds)) };
        y = row(pass, x, y, w, None, &label, "", Ctl::Radio(limit == seconds), Some(Deed::ScreenOff(seconds)));
    }
    y = pass.note(x, y + ctx.px(4) as i32, w, "Мониторы уходят в режим ожидания; любая клавиша, мышь или касание зажигают их обратно.");
    // Заставка переехала в «Персонализация → Экран блокировки» (24.11).
    let saver = if super::super::saver::settings().enabled { "Вкл." } else { "Откл." };
    y = row(pass, x, y, w, Some(Fi::Image), "Заставка", "Персонализация → Экран блокировки", Ctl::NavValue(saver), Some(Deed::Open(Section::LockScreen)));
    let due = super::super::saver::after();
    if due != 0 && limit != 0 && limit <= due {
        y = pass.note(x, y + ctx.px(4) as i32, w, &format!("Экран гаснет раньше, чем появится заставка (через {}): выберите срок больше.", super::super::saver::after_text(due)));
    }
    y = pass.group(x, y, w, "Действия");
    if crate::power::can_power_off() {
        y = row(pass, x, y, w, Some(Fi::Power), "Завершение работы", "Счётчики сбрасываются на диск, том помечается чистым", Ctl::Button("Выключить", Weight::Primary), Some(Deed::Shutdown));
    } else {
        y = row(pass, x, y, w, Some(Fi::Power), "Завершение работы", "Эта машина не умеет снять с себя питание", Ctl::Value("Недоступно"), None);
    }
    y = row(pass, x, y, w, Some(Fi::Restart), "Перезагрузка", "Загрузчик снова выберет активный слот", Ctl::Button("Перезагрузить", Weight::Normal), Some(Deed::Restart));
    pass.note(x, y + ctx.px(4) as i32, w, "Настоящего сна (ACPI S3) здесь нет — машина не засыпает, а гасит мониторы и перестаёт рисовать.");
}

/// «Система → Звук» (29.11): громкость и звуки системы (`ui::sounds`).
fn sound_page(pass: &mut Pass, x: i32, y: i32, w: u32) {
    use super::super::sounds::{self, Cue};
    let ctx = pass.ctx;
    let present = crate::sound::present();
    let mut y = pass.group(x, y, w, "Вывод");
    let volume = if present { format!("{} %", crate::sound::volume()) } else { String::from("Нет звуковой карты") };
    y = row(pass, x, y, w, Some(Fi::Volume), "Громкость", "Меняется значком динамика на панели задач", Ctl::Value(&volume), None);
    y = pass.group(x, y, w, "Звуки системы");
    let on = sounds::enabled();
    y = row(pass, x, y, w, Some(Fi::Volume), "Звуки системы", "Загрузка, открытие папки, выключение, изменение громкости", Ctl::Toggle(on), Some(Deed::SystemSounds(!on)));
    for (cue, title, blurb) in [
        (Cue::Boot, "Загрузка системы", "Рабочий стол готов"),
        (Cue::Folder, "Открытие папки", "Окно «Файлов», переход в папку"),
        (Cue::Volume, "Громкость", "Короткий звук на новой громкости"),
        (Cue::Shutdown, "Завершение работы", "Выключение и перезагрузка"),
    ] {
        let deed = (on && present).then_some(Deed::HearSound(cue));
        y = row(pass, x, y, w, None, title, blurb, Ctl::Button("Прослушать", Weight::Normal), deed);
    }
    pass.note(x, y + ctx.px(4) as i32, w, "Звуки свои, синтезированные системой. Пока звук играет программа, звуки системы молчат — смесителя нет.");
}

/// «Заставка» на странице «Питание» (22.11, `saver`).
fn saver_rows(pass: &mut Pass, x: i32, y: i32, w: u32) -> i32 {
    use super::super::saver::{self, Deed as Sd, Fit, Kind};
    let ctx = pass.ctx;
    let s = saver::settings();
    let mut y = pass.group(x, y, w, "Заставка");
    y = row(pass, x, y, w, Some(Fi::Image), "Заставка", "Фото или цвет с часами, пока за машиной никого нет", Ctl::Toggle(s.enabled), Some(Deed::Saver(Sd::Enable(!s.enabled))));
    if s.enabled {
        let labels: Vec<String> = saver::AFTER_OPTIONS.iter().map(|&sec| saver::after_text(sec)).collect();
        let opts: Vec<(&str, Deed, bool)> = saver::AFTER_OPTIONS.iter().zip(&labels).map(|(&sec, label)| (label.as_str(), Deed::Saver(Sd::After(sec)), s.after == sec)).collect();
        let desc = format!("Без ввода {}; экран гаснет по сроку выше", saver::after_text(s.after));
        y = seg_row(pass, x, y, w, Fi::Clock, "Появляется через", &desc, &opts);
        let kinds = [("Фото", Deed::Saver(Sd::Kind(Kind::Photo)), s.kind == Kind::Photo), ("Цвет", Deed::Saver(Sd::Kind(Kind::Color)), s.kind == Kind::Color)];
        y = seg_row(pass, x, y, w, Fi::Palette, "Фон", "Фото по очереди или ровный цвет", &kinds);
        if s.kind == Kind::Photo {
            let from = match &s.preparing {
                Some(note) => format!("{} — {note}", s.source),
                None => s.source.clone(),
            };
            let sources = [
                ("Галерея обоев", Deed::Saver(Sd::Gallery), s.gallery),
                ("Папка…", Deed::Saver(Sd::PickFolder), !s.gallery && s.folder),
                ("Картинка…", Deed::Saver(Sd::PickPicture), !s.gallery && !s.folder),
            ];
            y = seg_row(pass, x, y, w, Fi::Folder, "Фото", &from, &sources);
            let fits: Vec<(&str, Deed, bool)> = Fit::ALL.iter().map(|&fit| (fit.title(), Deed::Saver(Sd::Fit(fit)), s.fit == fit)).collect();
            y = seg_row(pass, x, y, w, Fi::Monitor, "Размещение", "Как фото ложится на экран", &fits);
            let every_labels: Vec<String> = saver::EVERY_OPTIONS.iter().map(|&sec| saver::after_text(sec)).collect();
            let every: Vec<(&str, Deed, bool)> = saver::EVERY_OPTIONS.iter().zip(&every_labels).map(|(&sec, label)| (label.as_str(), Deed::Saver(Sd::Every(sec)), s.every == sec)).collect();
            y = seg_row(pass, x, y, w, Fi::Refresh, "Сменять фото", "Если в папке их несколько", &every);
        } else {
            let colors: Vec<(&str, Deed, bool)> = saver::COLORS.iter().map(|&(name, rgb)| (name, Deed::Saver(Sd::Color(rgb)), s.color == rgb)).collect();
            y = seg_row(pass, x, y, w, Fi::Palette, "Цвет", "", &colors);
        }
        y = row(pass, x, y, w, Some(Fi::Clock), "Часы и дата", "Крупно, медленно плывут по экрану, чтобы ничего не выжигалось", Ctl::Toggle(s.clock), Some(Deed::Saver(Sd::Clock(!s.clock))));
        y = row(pass, x, y, w, Some(Fi::Activity), "Сведения о системе", "Загрузка процессора и память", Ctl::Toggle(s.info), Some(Deed::Saver(Sd::Info(!s.info))));
        y = row(pass, x, y, w, Some(Fi::Lock), "Показывать экран блокировки при выходе", "Первое нажатие убирает заставку, дальше — вход", Ctl::Toggle(s.lock), Some(Deed::Saver(Sd::Lock(!s.lock))));
    }
    y = row(pass, x, y, w, Some(Fi::Eye), "Просмотр", "Показать заставку сейчас; любое движение её уберёт", Ctl::Button("Просмотр", Weight::Normal), Some(Deed::Saver(Sd::Preview)));
    // hw-log18: screen off after 60 s, saver after 180 s - the saver never
    // showed and nothing said why. The conflict is a row with the fix.
    let off = crate::power::screen_off_after();
    if s.enabled && off != 0 && off <= s.after {
        let later = screen_off_options().into_iter().find(|&sec| sec == 0 || sec > s.after).unwrap_or(0);
        let desc = format!("Экран гаснет через {}, а заставка — через {}", screen_off_text(off), saver::after_text(s.after));
        let label = if later == 0 { String::from("Не гасить") } else { format!("Гасить через {}", screen_off_text(later)) };
        y = row(pass, x, y, w, Some(Fi::Info), "Заставка не успеет появиться", &desc, Ctl::Button(&label, Weight::Primary), Some(Deed::ScreenOff(later)));
        y = pass.note(x, y + ctx.px(4) as i32, w, "Срок гашения экрана — в «Система → Питание».");
    }
    y
}

fn keyboard(pass: &mut Pass, x: i32, y: i32, w: u32) {
    let current = crate::input::keymap::layout();
    let mut y = pass.group(x, y, w, "Раскладка");
    for layout in [KeyLayout::Us, KeyLayout::Ru] {
        let desc = if layout == KeyLayout::Us { "QWERTY" } else { "ЙЦУКЕН" };
        y = row(pass, x, y, w, None, layout.name(), desc, Ctl::Radio(current == layout), Some(Deed::Layout(layout)));
    }
    // Тачпад Synaptics в абсолютном режиме (11.12): жесты настраиваются здесь.
    if arch::touchpad_present() {
        let touch = arch::touch_settings();
        y = pass.group(x, y, w, "Тачпад");
        y = row(pass, x, y, w, Some(Fi::Keyboard), "Прокрутка двумя пальцами", "Ведите двумя пальцами по тачпаду вверх и вниз (вбок - в стороны)", Ctl::Toggle(touch.scroll), Some(Deed::Touch(TouchDeed::Scroll(!touch.scroll))));
        y = row(pass, x, y, w, Some(Fi::Keyboard), "Обратное направление прокрутки", "Страница идёт за пальцами, как на телефоне", Ctl::Toggle(touch.natural), Some(Deed::Touch(TouchDeed::Natural(!touch.natural))));
        y = row(pass, x, y, w, Some(Fi::Keyboard), "Касание как щелчок", "Одно касание - левая кнопка, касание двумя пальцами - правая", Ctl::Toggle(touch.tap), Some(Deed::Touch(TouchDeed::Tap(!touch.tap))));
    }
    y = pass.group(x, y, w, "Горячие клавиши");
    for (title, desc, keys) in [
        ("Переключить раскладку", "", "Alt+Shift"),
        ("Меню FossAi", "", "F1"),
        ("Закрыть окно", "", "Alt+F4"),
        ("Переключить окно", "", "Alt+Tab"),
        ("Сдвинуть окно", "", "Win+стрелки"),
        ("Прервать программу", "В терминале", "Ctrl+C"),
    ] {
        y = row(pass, x, y, w, Some(Fi::Keyboard), title, desc, Ctl::Mono(keys), None);
    }
}

fn colors(pass: &mut Pass, x: i32, y: i32, w: u32) {
    let ctx = pass.ctx;
    let mut y = pass.group(x, y, w, "Тема");
    let swatch_w = ctx.px(110);
    let swatch_h = ctx.px(6) * 3 + ctx.px(34) + line_h(ctx, Role::MonoCaps) as u32;
    let gap = ctx.px(12);
    for (index, dark) in [true, false].into_iter().enumerate() {
        let rect = Rect::new(x + (index as u32 * (swatch_w + gap)) as i32, y, swatch_w, swatch_h);
        let focused = pass.deed(rect, Deed::Theme(dark));
        if pass.visible(rect) {
            swatch(pass, rect, dark, theme::chosen_dark() == dark, focused);
        }
    }
    y += (swatch_h + ctx.px(6)) as i32;

    y = pass.group(x, y, w, "Акцентный цвет");
    let dot = ctx.px(40);
    let dot_gap = ctx.px(12);
    y += ctx.px(4) as i32;
    for (index, accent) in theme::Accent::ALL.into_iter().enumerate() {
        let rect = Rect::new(x + ctx.px(4) as i32 + (index as u32 * (dot + dot_gap)) as i32, y, dot, dot);
        let focused = pass.deed(rect, Deed::Accent(accent));
        if pass.visible(Rect::new(rect.x - 4, rect.y - 4, rect.w + 8, rect.h + 8)) {
            color_swatch(pass, rect, theme::accent_color(accent), None, theme::accent() == accent, focused);
        }
    }
    y += (dot + ctx.px(10)) as i32;
    y = pass.note(x, y, w, &format!("Сейчас: {}. Фокус, выделение и главное действие.", theme::accent().title()));

    y = pass.group(x, y, w, "Заголовок окна");
    for (index, height) in theme::TITLE_HEIGHTS.into_iter().enumerate() {
        let label = match index {
            0 => "Компактный",
            1 => "Обычный",
            _ => "Крупный",
        };
        let size = format!("{height} точек");
        y = row(pass, x, y, w, None, label, &size, Ctl::Radio(theme::title_h() == height), Some(Deed::TitleBar(height)));
    }
}

fn dock(pass: &mut Pass, x: i32, y: i32, w: u32) {
    use super::super::deskcfg::{self, Edge, Mode, TaskbarDeed};
    let ctx = pass.ctx;
    let p = ctx.palette;
    let cfg = deskcfg::taskbar();

    // Вид: две карточки с картинкой, как выбор темы (макет, 20.11).
    let gap = ctx.px(12);
    let card_w = (w.saturating_sub(gap)) / 2;
    let card_h = ctx.px(196).min(card_w * 3 / 4 + ctx.px(60));
    for (index, (mode, title, desc)) in [
        (Mode::Panel, "Панель", "Во всю сторону экрана: «Пуск», окна, трей"),
        (Mode::Dock, "Dock", "Значки по центру, полоска под открытыми"),
    ]
    .into_iter()
    .enumerate()
    {
        let rect = Rect::new(x + (index as u32 * (card_w + gap)) as i32, y, card_w, card_h);
        let focused = pass.deed(rect, Deed::Taskbar(TaskbarDeed::Mode(mode)));
        if pass.visible(rect) {
            mode_card(pass, rect, mode, cfg.edge, title, desc, cfg.mode == mode, focused);
        }
    }
    let mut y = y + (card_h + ctx.px(6)) as i32;

    y = pass.group(x, y, w, "Поведение");
    let edges: Vec<(&str, Deed, bool)> = Edge::ALL.iter().map(|edge| (edge.title(), Deed::Taskbar(TaskbarDeed::Edge(*edge)), cfg.edge == *edge)).collect();
    y = seg_row(pass, x, y, w, Fi::Layers, "Расположение", "Сторона экрана, у которой стоит панель", &edges);
    y = row(pass, x, y, w, Some(Fi::Eye), "Автоматически скрывать", "Панель выезжает при наведении на край экрана, окна занимают весь экран", Ctl::Toggle(cfg.autohide), Some(Deed::Taskbar(TaskbarDeed::Autohide(!cfg.autohide))));
    // Размер значков — ползунком и только у Dock; у панели во всю сторону
    // вместо него «Маленькие значки», как в Windows (Роман, 20.11).
    if cfg.mode == Mode::Dock {
        let value = format!("{} точек", cfg.icon);
        y = slider_row(pass, x, y, w, Fi::Sliders, "Размер значков Dock", &value, cfg.icon, deskcfg::ICON_MIN, deskcfg::ICON_MAX, Deed::Taskbar(TaskbarDeed::Icon(cfg.icon)));
    } else {
        y = row(pass, x, y, w, Some(Fi::Sliders), "Маленькие значки", "Панель ниже, значки мельче, часы в одну строку", Ctl::Toggle(cfg.small), Some(Deed::Taskbar(TaskbarDeed::Small(!cfg.small))));
    }

    // Несколько мониторов (21.11, как в Windows: «Показывать панель задач на
    // всех дисплеях» и «Показывать кнопки панели задач на»).
    y = pass.group(x, y, w, "Несколько мониторов");
    y = row(pass, x, y, w, Some(Fi::Monitor), "Панель задач на всех мониторах", "На каждом мониторе — своя панель и свой «Пуск»", Ctl::Toggle(cfg.all), Some(Deed::Taskbar(TaskbarDeed::AllMonitors(!cfg.all))));
    if cfg.all {
        y = row(pass, x, y, w, Some(Fi::Dock), "Кнопки окон на всех панелях", "Каждая панель показывает все окна; активная кнопка горит на мониторе, где окно открыто", Ctl::Radio(!cfg.own), Some(Deed::Taskbar(TaskbarDeed::OwnButtons(false))));
        y = row(pass, x, y, w, Some(Fi::Dock), "Только на панели, где открыто окно", "Кнопка окна — на панели того монитора, где оно открыто", Ctl::Radio(cfg.own), Some(Deed::Taskbar(TaskbarDeed::OwnButtons(true))));
    }

    // Как «Объединять кнопки панели задач» в Windows 11: значок на программу
    // (окна стопкой) или кнопка с подписью на каждое окно.
    y = pass.group(x, y, w, "Кнопки окон");
    let labels = super::super::panel::shows(PanelPref::Labels);
    y = row(pass, x, y, w, Some(Fi::Dock), "Только значки", "Окна одной программы — в одной кнопке, как в Windows 11", Ctl::Radio(!labels), Some(Deed::Panel(PanelPref::Labels, false)));
    y = row(pass, x, y, w, Some(Fi::Dock), "Значки и подписи", "Кнопка с названием на каждое окно; у панели снизу и сверху", Ctl::Radio(labels), Some(Deed::Panel(PanelPref::Labels, true)));
    let pins = deskcfg::task_pins_for(cfg.mode).len();
    let pins_text = format!("{pins}");
    y = row(pass, x, y, w, Some(Fi::Pin), "Закреплённые программы", "Закрепляются правой кнопкой в «Пуске»", Ctl::Value(&pins_text), None);
    if pins > 0 {
        y = row(pass, x, y, w, None, "Открепить все", "Останутся только кнопки открытых окон", Ctl::Button("Открепить", Weight::Normal), Some(Deed::Taskbar(TaskbarDeed::ClearPins)));
    }

    // Tray icons (24.11, like Windows «Другие значки в области
    // уведомлений»): on the taskbar or under the chevron ˄.
    y = pass.group(x, y, w, "Значки в области уведомлений");
    let dock = cfg.mode == Mode::Dock;
    for icon in deskcfg::TrayIcon::ALL {
        let on_bar = cfg.tray_hidden & icon.bit() == 0;
        let (glyph, desc) = match icon {
            deskcfg::TrayIcon::Recording => (Fi::Monitor, "Красная точка и время, пока идёт запись"),
            deskcfg::TrayIcon::Network => (Fi::NetworkWired, "Подключение и параметры сети"),
            deskcfg::TrayIcon::Volume => (Fi::Volume, "Громкость и звуковое устройство"),
            deskcfg::TrayIcon::Layout => (Fi::Keyboard, "«РУС» или «ENG»; щелчок — выбор раскладки"),
        };
        let desc = if dock { "В Dock — всегда под стрелкой ˄" } else { desc };
        y = row(pass, x, y, w, Some(glyph), icon.title(), desc, Ctl::Toggle(on_bar && !dock), (!dock).then_some(Deed::Taskbar(TaskbarDeed::TrayHidden(icon, on_bar))));
    }
    y = pass.note(x, y, w, "Выключенные значки — под стрелкой ˄ слева от часов: щелчок по ней показывает их.");

    y = pass.group(x, y, w, "Часы");
    let uptime = super::super::panel::shows(PanelPref::Uptime);
    y = row(pass, x, y, w, Some(Fi::Clock), "Показывать аптайм", "Время и время работы отвечают на разные вопросы", Ctl::Toggle(uptime), Some(Deed::Panel(PanelPref::Uptime, !uptime)));
    let date = super::super::panel::shows(PanelPref::Date);
    y = row(pass, x, y, w, Some(Fi::Calendar), "Показывать дату", "", Ctl::Toggle(date), Some(Deed::Panel(PanelPref::Date, !date)));
    y = pass.group(x, y, w, "Меню «Пуск»");
    nav_row(pass, x, y, w, Section::Start);
    let _ = p;
}

/// «Пуск»: ширина, что показывать, закреплённые (20.11).
fn start_page(pass: &mut Pass, x: i32, y: i32, w: u32) {
    use super::super::deskcfg::{self, StartDeed};
    let cfg = deskcfg::start();
    let mut y = pass.group(x, y, w, "Размер");
    let widths = [("Обычный", Deed::Start(StartDeed::Wide(false)), !cfg.wide), ("Широкий", Deed::Start(StartDeed::Wide(true)), cfg.wide)];
    y = seg_row(pass, x, y, w, Fi::Apps, "Ширина меню", "Широкое — больше столбцов закреплённых и шире список", &widths);
    y = pass.group(x, y, w, "Что показывать");
    y = row(pass, x, y, w, Some(Fi::Pin), "Закреплённые", "Плитки программ и папок, порядок задаёте вы", Ctl::Toggle(cfg.pinned), Some(Deed::Start(StartDeed::Pinned(!cfg.pinned))));
    y = row(pass, x, y, w, Some(Fi::List), "Все программы", "Список по алфавиту с папками", Ctl::Toggle(cfg.all), Some(Deed::Start(StartDeed::All(!cfg.all))));
    y = row(pass, x, y, w, Some(Fi::History), "Недавние файлы", "Файлы, открытые со стола и из «Пуска»", Ctl::Toggle(cfg.recent), Some(Deed::Start(StartDeed::Recent(!cfg.recent))));
    y = pass.group(x, y, w, "Закреплённые");
    let count = format!("{}", deskcfg::start_pins().len());
    y = row(pass, x, y, w, Some(Fi::Apps), "Закреплено", "Правая кнопка на программе в «Пуске» — закрепить, открепить, в начало", Ctl::Value(&count), None);
    y = row(pass, x, y, w, Some(Fi::Undo), "Вернуть как было", "Терминал, Параметры, Файлы, папки «Системные утилиты» и «SDK C#»", Ctl::Button("Вернуть", Weight::Normal), Some(Deed::Start(StartDeed::ResetPins)));
    pass.note(x, y, w, "Win или F1 — открыть «Пуск»; набор текста сразу ищет; Ctrl+Shift+Esc — диспетчер задач.");
}

/// Ширина дорожки ползунка (точки при масштабе 1).
const SLIDER_W: u32 = 280;

/// Строка-карточка с ползунком справа (20.11, размер значков Dock): щелчок
/// по дорожке ставит значение, дальше его тянут (`SettingsView::drag_to`).
/// Пункт `deed` заводится на всю дорожку.
#[allow(clippy::too_many_arguments)]
fn slider_row(pass: &mut Pass, x: i32, y: i32, w: u32, icon: Fi, title: &str, value_text: &str, value: u32, min: u32, max: u32, deed: Deed) -> i32 {
    let ctx = pass.ctx;
    let p = ctx.palette;
    let h = ctx.px(60);
    let rect = Rect::new(x, y, w, h);
    let next = y + (h + ctx.px(4)) as i32;
    let pad = ctx.px(18) as i32;
    let knob = ctx.px(18);
    let track_w = ctx.px(SLIDER_W).min(w / 2);
    // Дорожка нажимается во всю высоту строки: попасть в 4 точки трудно.
    let hit = Rect::new(rect.right() - pad - track_w as i32 - knob as i32 / 2, rect.y, track_w + knob, h);
    let track = Rect::new(rect.right() - pad - track_w as i32, rect.y + h as i32 / 2 - ctx.px(2) as i32, track_w, ctx.px(4));
    let focused = pass.deed_in(hit, rect, deed);
    if !pass.visible(rect) {
        return next;
    }
    let span = max.saturating_sub(min).max(1);
    let at = track.x + (u64::from(track_w) * u64::from(value.clamp(min, max) - min) / u64::from(span)) as i32;
    let card = ctx.flat(p.card);
    let radius = ctx.px(8);
    pass.on(|s| {
        draw::rounded(s, rect, radius, card, 255);
        draw::rounded_stroke(s, rect, radius, if focused { p.acc } else { p.line2.color }, if focused { 255 } else { p.line2.alpha });
        draw::rounded(s, track, track.h / 2, p.sunk.over(card), 255);
        let done = Rect::new(track.x, track.y, (at - track.x).max(1) as u32, track.h);
        draw::rounded(s, done, track.h / 2, p.acc, 255);
        let k = Rect::new(at - knob as i32 / 2, rect.y + (h as i32 - knob as i32) / 2, knob, knob);
        draw::rounded(s, k, knob / 2, p.acc, 255);
        draw::rounded(s, k.shrink(ctx.px(5)), (knob - ctx.px(10)) / 2, Color::rgb(0xFF, 0xFF, 0xFF), 255);
    });
    let size = ctx.px(22);
    pass.icon(icon, rect.x + pad, rect.y + (h as i32 - size as i32) / 2, size, p.ink2);
    let text_x = rect.x + pad + (size + ctx.px(16)) as i32;
    let room = (hit.x - ctx.px(14) as i32 - text_x).max(0) as u32;
    let both = line_h(ctx, Role::Body) + ctx.px(3) as i32 + line_h(ctx, Role::Caption);
    let top = rect.y + (h as i32 - both) / 2;
    pass.text(Role::Body, text_x, top, room, title, p.ink);
    pass.text(Role::Caption, text_x, top + line_h(ctx, Role::Body) + ctx.px(3) as i32, room, value_text, p.ink4);
    next
}

/// Значение ползунка по точке `px` на его месте `hit` (как его завёл
/// [`slider_row`]).
pub(super) fn slider_value(ctx_scale: mini_ui::Scale, hit: Rect, px: i32, min: u32, max: u32) -> u32 {
    let knob = (18 * ctx_scale) as i32;
    let left = hit.x + knob / 2;
    let width = (hit.w as i32 - knob).max(1);
    let t = (px - left).clamp(0, width);
    let raw = min + ((max - min) as i64 * i64::from(t) / i64::from(width)) as u32;
    // Шаг 4 точки: ровные размеры и меньше пересборок Dock.
    (raw + 2) / 4 * 4
}

/// Строка-карточка с переключателем из нескольких кнопок справа.
fn seg_row(pass: &mut Pass, x: i32, y: i32, w: u32, icon: Fi, title: &str, desc: &str, options: &[(&str, Deed, bool)]) -> i32 {
    let ctx = pass.ctx;
    let p = ctx.palette;
    let h = ctx.px(60);
    let rect = Rect::new(x, y, w, h);
    let next = y + (h + ctx.px(4)) as i32;
    let pad = ctx.px(18) as i32;
    let face = ctx.face(Role::Body);
    let seg_h = ctx.px(32);
    let widths: Vec<u32> = options.iter().map(|(label, _, _)| face.width(label) + ctx.px(24)).collect();
    let total: u32 = widths.iter().sum::<u32>() + ctx.px(4);
    let seg = Rect::new(rect.right() - pad - total as i32, rect.y + (h as i32 - seg_h as i32) / 2, total, seg_h);
    let mut buttons = Vec::new();
    let mut bx = seg.x + ctx.px(2) as i32;
    for ((_, deed, _), bw) in options.iter().zip(&widths) {
        let button = Rect::new(bx, seg.y + ctx.px(2) as i32, *bw, seg_h - ctx.px(4));
        let focused = pass.deed_in(button, rect, deed.clone());
        buttons.push((button, focused));
        bx += *bw as i32;
    }
    if !pass.visible(rect) {
        return next;
    }
    let card = ctx.flat(p.card);
    let inner = ctx.on(card);
    let radius = ctx.px(8);
    pass.on(|s| {
        draw::rounded(s, rect, radius, card, 255);
        draw::rounded_stroke(s, rect, radius, p.line2.color, p.line2.alpha);
        draw::rounded(s, seg, ctx.px(6), p.sunk.over(card), 255);
        draw::rounded_stroke(s, seg, ctx.px(6), p.line2.color, p.line2.alpha);
    });
    for ((label, _, on), (button, focused)) in options.iter().zip(&buttons) {
        let (button, focused, on) = (*button, *focused, *on);
        pass.on(|s| {
            if on {
                draw::rounded_gradient(s, button, ctx.px(5), p.acc, p.acc2, 255);
            }
            if focused {
                draw::rounded_stroke(s, button, ctx.px(5), p.acc, 255);
            }
            let ink = if on { Color::rgb(0xFF, 0xFF, 0xFF) } else { p.ink2 };
            paint::text_centered(inner.on(if on { p.acc } else { p.sunk.over(card) }), s, Role::Body, button, label, ink);
        });
    }
    let size = ctx.px(22);
    pass.icon(icon, rect.x + pad, rect.y + (h as i32 - size as i32) / 2, size, p.ink2);
    let text_x = rect.x + pad + (size + ctx.px(16)) as i32;
    let room = (seg.x - ctx.px(14) as i32 - text_x).max(0) as u32;
    let both = line_h(ctx, Role::Body) + ctx.px(3) as i32 + line_h(ctx, Role::Caption);
    let top = rect.y + (h as i32 - both) / 2;
    pass.text(Role::Body, text_x, top, room, title, p.ink);
    pass.text(Role::Caption, text_x, top + line_h(ctx, Role::Body) + ctx.px(3) as i32, room, desc, p.ink4);
    next
}

/// Карточка вида панели с картинкой стола.
fn mode_card(pass: &mut Pass, rect: Rect, mode: super::super::deskcfg::Mode, edge: super::super::deskcfg::Edge, title: &str, desc: &str, current: bool, focused: bool) {
    use super::super::deskcfg::{Edge, Mode};
    let ctx = pass.ctx;
    let p = ctx.palette;
    let radius = ctx.px(8);
    let pad = ctx.px(14);
    let shot = Rect::new(rect.x + pad as i32, rect.y + pad as i32, rect.w - pad * 2, (rect.h - pad * 2).saturating_sub(ctx.px(52)));
    pass.on(|s| {
        let card = ctx.flat(p.card);
        draw::rounded(s, rect, radius, card, 255);
        let (line, alpha) = if current { (p.acc, 255) } else { (p.line2.color, p.line2.alpha) };
        draw::rounded_stroke(s, rect, radius, line, alpha);
        if current {
            let ring = Rect::new(rect.x - 1, rect.y - 1, rect.w + 2, rect.h + 2);
            draw::rounded_stroke(s, ring, radius + 1, p.acctint.color, p.acctint.alpha);
        }
        if focused {
            draw::rounded_stroke(s, rect.shrink(2), radius, p.acc, 255);
        }
        let (top, bottom) = theme::wallpaper_colors(theme::wallpaper());
        draw::rounded_gradient(s, shot, ctx.px(4), top, bottom, 255);
        let bar = Color::rgb(0x12, 0x15, 0x1B);
        let unit = ctx.px(8);
        let vertical = matches!(edge, Edge::Left | Edge::Right);
        let tiles = [p.acc, Color::rgb(0xE0, 0x9A, 0x2B), Color::rgb(0x1F, 0x9E, 0x8F), Color::rgb(0x3C, 0xA0, 0x55)];
        match mode {
            Mode::Panel => {
                let strip = match edge {
                    Edge::Bottom => Rect::new(shot.x, shot.bottom() - unit as i32 - 4, shot.w, unit + 4),
                    Edge::Top => Rect::new(shot.x, shot.y, shot.w, unit + 4),
                    Edge::Left => Rect::new(shot.x, shot.y, unit + 4, shot.h),
                    Edge::Right => Rect::new(shot.right() - unit as i32 - 4, shot.y, unit + 4, shot.h),
                };
                s.fill(strip, bar);
                for n in 0..3u32 {
                    let at = if vertical {
                        Rect::new(strip.x + 2, strip.y + 4 + (n * (unit + 4)) as i32, unit, unit)
                    } else {
                        Rect::new(strip.x + 4 + (n * (unit * 3 + 4)) as i32, strip.y + 2, if n == 0 { unit } else { unit * 3 }, unit)
                    };
                    draw::rounded(s, at, 2, if n == 0 { p.acc } else { p.ink5 }, 255);
                }
            }
            Mode::Dock => {
                let count = 5u32;
                let len = count * (unit + 3) + 6;
                let plate = match edge {
                    Edge::Bottom => Rect::new(shot.x + (shot.w as i32 - len as i32) / 2, shot.bottom() - unit as i32 - 10, len, unit + 6),
                    Edge::Top => Rect::new(shot.x + (shot.w as i32 - len as i32) / 2, shot.y + 4, len, unit + 6),
                    Edge::Left => Rect::new(shot.x + 4, shot.y + (shot.h as i32 - len as i32) / 2, unit + 6, len),
                    Edge::Right => Rect::new(shot.right() - unit as i32 - 10, shot.y + (shot.h as i32 - len as i32) / 2, unit + 6, len),
                };
                draw::rounded(s, plate, 4, bar, 255);
                for n in 0..count {
                    let at = if vertical {
                        Rect::new(plate.x + 3, plate.y + 3 + (n * (unit + 3)) as i32, unit, unit)
                    } else {
                        Rect::new(plate.x + 3 + (n * (unit + 3)) as i32, plate.y + 3, unit, unit)
                    };
                    let color = if n == 0 { p.ink5 } else { tiles[(n as usize - 1) % tiles.len()] };
                    draw::rounded(s, at, 2, color, 255);
                }
            }
        }
    });
    let ty = shot.bottom() + ctx.px(10) as i32;
    pass.text(Role::Strong, rect.x + pad as i32, ty, rect.w - pad * 2, title, p.ink);
    pass.text(Role::Caption, rect.x + pad as i32, ty + line_h(ctx, Role::Strong) + ctx.px(2) as i32, rect.w - pad * 2, desc, p.ink3);
}

/// «Параметры общего доступа» (Roman 24.11, like Windows' advanced sharing
/// settings) — only switches that do something here.
fn sharing(pass: &mut Pass, x: i32, y: i32, w: u32) {
    use crate::net::lan;
    let ctx = pass.ctx;
    let discovery = lan::discovery_enabled();
    let mut y = pass.group(x, y, w, "Эта сеть");
    y = row(
        pass,
        x,
        y,
        w,
        Some(Fi::Search),
        "Сетевое обнаружение",
        "Находить компьютеры сети и отвечать на имя FOSSAI",
        Ctl::Toggle(discovery),
        Some(Deed::Share(lan::KEY_DISCOVERY, !discovery)),
    );
    y = row(
        pass,
        x,
        y,
        w,
        Some(Fi::FolderOpen),
        "Общий доступ к файлам и принтерам",
        "Свои папки для других — сервер SMB будет позже",
        Ctl::Value("Недоступно"),
        None,
    );
    y = pass.group(x, y, w, "Все сети");
    let protected = lan::password_protected();
    y = row(
        pass,
        x,
        y,
        w,
        Some(Fi::Lock),
        "Общий доступ с парольной защитой",
        "Свои общие папки — только по учётной записи и паролю",
        Ctl::Toggle(protected),
        Some(Deed::Share(lan::KEY_PASSWORD_PROTECTED, !protected)),
    );
    y = row(
        pass,
        x,
        y,
        w,
        Some(Fi::ShieldCheck),
        "Подключения общего доступа к файлам",
        "SMB 2–3.1.1, NTLMv2, подпись; шифрования SMB 3 пока нет",
        Ctl::Value("С подписью"),
        None,
    );
    y = pass.group(x, y, w, "Компьютеры в сети");
    if !discovery {
        y = pass.note(x, y, w, "Сетевое обнаружение выключено. Открыть компьютер по имени или адресу можно и так: Win+R → \\\\имя.");
    } else {
        let hosts = lan::hosts();
        if hosts.is_empty() {
            y = pass.note(x, y, w, "Пока никого не найдено — поиск идёт раз в минуту. Компьютер по адресу: Win+R → \\\\192.168.1.10.");
        }
        for host in hosts.iter().take(32) {
            let address = format!("{}", host.address);
            let title = if host.name.is_empty() { address.clone() } else { host.name.clone() };
            let desc = if host.files { format!("{address} · общие папки") } else { address.clone() };
            let target = if host.name.is_empty() { address.clone() } else { host.name.clone() };
            y = row(pass, x, y, w, Some(Fi::Monitor), &title, &desc, Ctl::Button("Открыть", Weight::Normal), Some(Deed::NetOpen(format!("/net/{target}"))));
        }
    }
    let saved = crate::config::exists("netcreds").is_some();
    pass.note(
        x,
        y + ctx.px(4) as i32,
        w,
        if saved {
            "Запомненные учётные данные лежат в /etc/netcreds (только root, без паролей — хеш NT)."
        } else {
            "Учётные данные спрашиваются при первом входе; «Запомнить» сохраняет их без пароля (хеш NT, только root)."
        },
    );
}

fn explorer(pass: &mut Pass, x: i32, y: i32, w: u32) {
    let mut y = row(pass, x, y, w, Some(Fi::FolderOpen), "Файловый менеджер", "Программа /bin/files", Ctl::Button("Открыть", Weight::Primary), Some(Deed::Launch("/bin/files")));
    y = pass.group(x, y, w, "Папки");
    let home = super::super::context::home_dir();
    y = row(pass, x, y, w, Some(Fi::Home), "Домашняя папка", "", Ctl::Mono(&home), None);
    let desktop = super::super::context::desktop_dir();
    y = row(pass, x, y, w, Some(Fi::Monitor), "Рабочий стол", "Файлы отсюда — значки на столе", Ctl::Mono(&desktop), None);
    row(pass, x, y, w, Some(Fi::Usb), "Носители USB", "Только чтение: FAT32 и ext2", Ctl::Mono("/usb"), None);
}

fn services(pass: &mut Pass, x: i32, y: i32, w: u32) {
    let ctx = pass.ctx;
    let mut y = pass.group(x, y, w, "/etc/services");
    let text = config::read("services", 8 * 1024)
        .map(|(bytes, _)| String::from_utf8_lossy(&bytes).to_string())
        .unwrap_or_default();
    let mut any = false;
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
        let mut fields = line.split_whitespace();
        let (Some(name), Some(exec)) = (fields.next(), fields.next()) else { continue };
        let uid = fields.next().map_or_else(|| String::from("uid супервизора"), |uid| format!("uid {uid}"));
        let desc = format!("{exec} · {uid}");
        y = row(pass, x, y, w, Some(Fi::Server), name, &desc, Ctl::None, None);
        any = true;
    }
    if !any {
        y = pass.note(x, y, w, "Файл служб пуст или не найден.");
    }
    y = pass.group(x, y, w, "Супервизор");
    y = row(pass, x, y, w, Some(Fi::Restart), "Перезапуск после сбоя", "", Ctl::Value("Сразу"), None);
    y = row(pass, x, y, w, Some(Fi::X), "Остановка", "", Ctl::Value("После нескольких сбоев подряд"), None);
    pass.note(x, y + ctx.px(4) as i32, w, "Что работает сейчас — в «Диспетчере задач», вкладка «Службы».");
}

/// Шапка «Учётных записей» и список пользователей. Возвращает `y` под ними
/// («Параметры входа» — в `signin`, 29.11).
pub(super) fn accounts_head(pass: &mut Pass, x: i32, y: i32, w: u32) -> i32 {
    let ctx = pass.ctx;
    let p = ctx.palette;
    let card = Rect::new(x, y, w, ctx.px(92));
    let name = session_name();
    let full = crate::user::signin::full_name();
    let cred = crate::user::session::credentials();
    if kit::hero_card(pass, card) {
        let d = ctx.px(60);
        let avatar = Rect::new(card.x + ctx.px(18) as i32, card.y + (card.h - d) as i32 / 2, d, d);
        self::avatar(pass, avatar, if full.is_empty() { &name } else { &full });
        let tx = avatar.right() + ctx.px(18) as i32;
        let room = (card.right() - tx - ctx.px(14) as i32).max(0) as u32;
        let both = line_h(ctx, Role::Title) + ctx.px(4) as i32 + line_h(ctx, Role::Caption);
        let ty = card.y + (card.h as i32 - both) / 2;
        pass.text(Role::Title, tx, ty, room, if full.is_empty() { &name } else { &full }, p.ink);
        let kind = if cred.uid == 0 { "администратор" } else { "локальная учётная запись" };
        let sub = if full.is_empty() { format!("uid {} · gid {} · {kind}", cred.uid, cred.gid) } else { format!("{name} · uid {} · {kind}", cred.uid) };
        pass.text(Role::Caption, tx, ty + line_h(ctx, Role::Title) + ctx.px(4) as i32, room, &sub, p.ink4);
    }
    let mut y = card.bottom() + ctx.px(6) as i32;
    y = pass.group(x, y, w, "Пользователи этой машины");
    let rows = accounts();
    if rows.is_empty() {
        y = pass.note(x, y, w, "Учётных записей нет: система загружена с носителя.");
    }
    for (user, uid, gid) in rows {
        let desc = format!("uid {uid} · gid {gid}");
        let ctl = if user == name {
            Ctl::Chip("ВЫ", Tone::Accent)
        } else if uid == 0 {
            Ctl::Value("Системная")
        } else {
            Ctl::None
        };
        y = row(pass, x, y, w, Some(Fi::User), &user, &desc, ctl, None);
    }
    y
}

fn time(pass: &mut Pass, x: i32, y: i32, w: u32) {
    let ctx = pass.ctx;
    let mut y = pass.group(x, y, w, "Дата и время");
    let now = crate::time::now_local().map_or_else(|| String::from("часов нет"), |t| format!("{t}"));
    y = row(pass, x, y, w, Some(Fi::Clock), "Текущее время", "", Ctl::Mono(&now), None);
    y = row(pass, x, y, w, Some(Fi::Calendar), "Источник времени", "Прошивка при загрузке и монотонный счётчик", Ctl::Value("UEFI GetTime"), None);
    y = row(pass, x, y, w, Some(Fi::Clock), "Установить время вручную", "Перевести часы прошивки эта система не умеет", Ctl::Value("Недоступно"), None);
    // 24.11: what the battery clock keeps — Windows keeps local time there.
    y = pass.group(x, y, w, "Аппаратные часы");
    let local = crate::time::rtc_local();
    y = row(pass, x, y, w, None, "Местное время", "Как в Windows: так часы ведёт компьютер, где есть Windows", Ctl::Radio(local), Some(Deed::RtcLocal(true)));
    y = row(pass, x, y, w, None, "UTC", "Как в Linux и macOS", Ctl::Radio(!local), Some(Deed::RtcLocal(false)));
    y = pass.note(x, y + ctx.px(4) as i32, w, "Если время из сети разойдётся с часами ровно на часовой пояс, настройка переключится сама.");
    y = pass.group(x, y, w, "Часовой пояс");
    let current = crate::time::offset_minutes();
    for minutes in crate::time::TIMEZONES {
        let label = format!("UTC{}", crate::time::zone_text(minutes).trim_start_matches("UTC"));
        y = row(pass, x, y, w, None, &label, "", Ctl::Radio(minutes == current), Some(Deed::Timezone(minutes)));
    }
    y = pass.note(x, y + ctx.px(4) as i32, w, "Хранится в /etc/system.cfg; внутри системы всё — в UTC.");
    y = pass.group(x, y, w, "Язык и регион");
    y = row(pass, x, y, w, Some(Fi::Globe), "Язык интерфейса", "", Ctl::Value("Русский"), None);
    row(pass, x, y, w, Some(Fi::Keyboard), "Раскладка", "", Ctl::NavValue(crate::input::keymap::layout().name()), Some(Deed::Open(Section::Keyboard)));
}

/// «Отчёты об ошибках» в «Конфиденциальности» (29.11, `/bin/bugreport`):
/// what went, send one now, the last crash of the system. Returns the y
/// under the group.
pub(super) fn bug_reports(pass: &mut Pass, x: i32, y: i32, w: u32) -> i32 {
    let ctx = pass.ctx;
    let mut y = pass.group(x, y, w, "Отчёты об ошибках");
    y = row(pass, x, y, w, Some(Fi::FileText), "Что уже отправлено", "Каждый отчёт целиком, как он ушёл: /var/log/bugreport.log", Ctl::Button("Открыть", Weight::Normal), Some(Deed::ShowSent));
    // The button greys out while sending and for the hour after (06.12); the
    // line under the title is the answer of the last try.
    let ui = crate::panicdump::bug_ui();
    let blurb = "Оборудование, версия и недавние сбои программ — даже при выключенной отправке";
    let desc = if ui.sending && !ui.file {
        "Отправляется…"
    } else if ui.text.is_empty() || ui.file {
        blurb
    } else {
        ui.text.as_str()
    };
    let ctl = if ui.sending && !ui.file {
        Ctl::Disabled("Отправляется…")
    } else if ui.wait_minutes > 0 {
        Ctl::Disabled(if !ui.file && matches!(ui.kind.as_str(), "ok" | "dup") { "Отправлено" } else { "Отправить" })
    } else {
        Ctl::Button("Отправить", Weight::Primary)
    };
    y = row(pass, x, y, w, Some(Fi::Globe), "Отправить отчёт сейчас", desc, ctl, Some(Deed::SendReport));
    // Without a network (07.12): the same report as a signed file for the Desktop.
    let file_desc = if ui.sending && ui.file {
        "Сохраняется…"
    } else if ui.file && ui.kind == "saved" {
        "Сохранено на рабочем столе"
    } else if ui.file && !ui.text.is_empty() {
        ui.text.as_str()
    } else {
        "Без сети: файл .fbr на рабочем столе, его можно отправить с другого компьютера"
    };
    let file_ctl = if ui.sending && ui.file {
        Ctl::Disabled("Сохраняется…")
    } else if ui.file_wait_minutes > 0 {
        Ctl::Disabled(if ui.file && ui.kind == "saved" { "Сохранено" } else { "Сохранить" })
    } else {
        Ctl::Button("Сохранить", Weight::Normal)
    };
    y = row(pass, x, y, w, Some(Fi::FileText), "Сохранить отчёт в файл", file_desc, file_ctl, Some(Deed::SaveReport));
    if ui.file && ui.kind == "saved" && !ui.text.is_empty() {
        // Three short lines: a note does not wrap.
        let (first, rest) = ui.text.split_once(". ").unwrap_or((ui.text.as_str(), ""));
        let (second, third) = rest.split_once(" на https").unwrap_or((rest, ""));
        let mut y2 = y + ctx.px(2) as i32;
        y2 = pass.note(x, y2, w, &format!("{first}."));
        if !second.is_empty() {
            y2 = pass.note(x, y2 - ctx.px(6) as i32, w, second);
        }
        if !third.is_empty() {
            y2 = pass.note(x, y2 - ctx.px(6) as i32, w, &format!("на https{third}"));
        }
        y = y2;
    }
    if crate::panicdump::file_exists(crate::panicdump::TEXT_PATH) {
        let code = crate::panicdump::last_code().unwrap_or_default();
        let desc = format!("Система перезапускалась после ошибки ядра · {code}");
        y = row(pass, x, y, w, Some(Fi::Warning), "Последний сбой системы", &desc, Ctl::Button("Подробнее", Weight::Normal), Some(Deed::ShowDump));
    }
    pass.note(x, y + ctx.px(4) as i32, w, "Отчёты открыты всем: game.blueboxproduction.ru/bugs/. Серийных номеров, имён и файлов в них нет.")
}

/// Нижняя часть «Конфиденциальности»: права доступа (выбор диагностики —
/// в `signin::privacy`).
pub(super) fn privacy_rights(pass: &mut Pass, x: i32, y: i32, w: u32) {
    let y = bug_reports(pass, x, y, w);
    let mut y = pass.group(x, y, w, "Права доступа");
    y = row(pass, x, y, w, Some(Fi::Lock), "Проверка прав на системных вызовах", "mode, uid и gid на диске решают, что может прочитать программа", Ctl::Value("Включена"), None);
    y = row(pass, x, y, w, Some(Fi::ShieldCheck), "Проверка каждого каталога пути", "Нельзя прочитать файл 0644 внутри каталога 0700", Ctl::Value("Включена"), None);
    y = row(pass, x, y, w, Some(Fi::Shield), "W^X для программ", "Страница не бывает одновременно записываемой и исполняемой", Ctl::Value("Всегда"), None);
    row(pass, x, y, w, Some(Fi::Lock), "Вход по SSH", "Только по ключу; ключ живой системы лежит на носителе", Ctl::Value("По ключу"), None);
}

// ── Кирпичи ──────────────────────────────────────────────────────────────────

/// Круглая плитка с первой буквой имени.
pub(super) fn avatar(pass: &mut Pass, rect: Rect, name: &str) {
    let ctx = pass.ctx;
    let p = ctx.palette;
    let letter: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
    pass.on(|s| draw::rounded_gradient(s, rect, rect.w / 2, p.acc, p.acc2, 255));
    let role = if rect.w >= ctx.px(44) { Role::Heading } else { Role::Title };
    let lw = ctx.face(role).width(&letter) as i32;
    pass.text(role, rect.x + (rect.w as i32 - lw) / 2, paint::baseline(ctx, role, rect), rect.w, &letter, Color::rgb(0xFF, 0xFF, 0xFF));
}

/// Кто вошёл. Пустое имя — сеанс без файла учётных записей (живой
/// носитель): это root, и «Пуск» называет его так же.
pub(super) fn session_name() -> String {
    crate::user::session::with_name(|name| if name.is_empty() { String::from("root") } else { name.to_string() })
}

/// Миниатюра стола: обои, окно, панель.
fn mini_desktop(pass: &mut Pass, picture: Rect) {
    let ctx = pass.ctx;
    let p = ctx.palette;
    let wall = theme::wall_average(p);
    let window = p.win.over(wall);
    pass.on(|s| {
        let r = ctx.px(6);
        draw::rounded_gradient(s, picture, r, p.wall_top, p.wall_bottom, 255);
        draw::rounded_stroke(s, picture, r, p.line3.color, p.line3.alpha);
        let frame = Rect::new(picture.x + picture.w as i32 / 7, picture.y + picture.h as i32 / 6, picture.w * 2 / 5, picture.h * 2 / 5);
        draw::rounded(s, frame, ctx.px(3), window, 255);
        draw::rounded_stroke(s, frame, ctx.px(3), p.line3.color, p.line3.alpha);
        draw::hline(s, frame.x, frame.y + ctx.px(6) as i32, frame.w, p.tbline.color, p.tbline.alpha);
        let bar = Rect::new(picture.x + ctx.px(4) as i32, picture.bottom() - ctx.px(12) as i32, picture.w.saturating_sub(ctx.px(8)), ctx.px(8));
        draw::rounded(s, bar, ctx.px(3), p.glass.over(wall), 255);
        let dot = Rect::new(bar.x + ctx.px(3) as i32, bar.y + ctx.px(2) as i32, ctx.px(10), ctx.px(4));
        draw::rounded(s, dot, ctx.px(2), p.acc, 255);
    });
}

/// Поле ввода с кареткой.
fn text_field(pass: &mut Pass, rect: Rect, text: &str, active: bool, focused: bool) {
    let ctx = pass.ctx;
    let p = ctx.palette;
    pass.on(|s| paint::sunk(ctx, s, rect, ctx.px(theme::R_TAB)));
    if active || focused {
        let ink = if active { p.acc } else { p.ink4 };
        pass.on(|s| draw::rounded_stroke(s, rect, ctx.px(theme::R_TAB), ink, 255));
    }
    let baseline = paint::baseline(ctx, Role::Mono, rect);
    let x = rect.x + ctx.px(10) as i32;
    let room = rect.w.saturating_sub(ctx.px(24));
    let width = ctx.face(Role::Mono).width(text).min(room);
    pass.text(Role::Mono, x, baseline, room, text, p.ink);
    if active {
        let caret = Rect::new(x + width as i32 + ctx.px(1) as i32, rect.y + ctx.px(6) as i32, ctx.px(2), rect.h.saturating_sub(ctx.px(12)));
        pass.on(|s| s.fill(caret, p.acc));
    }
}

/// Образец темы. Цвета заданы числами: образец показывает и ту тему, что
/// сейчас **не** включена.
fn swatch(pass: &mut Pass, rect: Rect, dark: bool, current: bool, focused: bool) {
    let ctx = pass.ctx;
    let p = ctx.palette;
    let radius = ctx.px(theme::R_ROW);
    let pad = ctx.px(6);
    let caps_h = line_h(ctx, Role::MonoCaps);
    pass.on(|s| {
        paint::card(ctx, s, rect);
        let inner = Rect::new(rect.x + pad as i32, rect.y + pad as i32, rect.w.saturating_sub(pad * 2), ctx.px(34));
        let (fill, edge, bar) = if dark {
            (Color::rgb(0x1B, 0x1E, 0x24), Color::rgb(0x2E, 0x33, 0x3C), Color::rgb(0x2A, 0x2E, 0x36))
        } else {
            (Color::rgb(0xFF, 0xFF, 0xFF), Color::rgb(0xC7, 0xD1, 0xE0), Color::rgb(0xE6, 0xEA, 0xF0))
        };
        draw::rounded(s, inner, ctx.px(theme::R_TAB), fill, 255);
        draw::rounded_stroke(s, inner, ctx.px(theme::R_TAB), edge, 255);
        let strip = Rect::new(inner.x + ctx.px(6) as i32, inner.y + ctx.px(8) as i32, inner.w / 3, ctx.px(18));
        draw::rounded(s, strip, ctx.px(3), bar, 255);
        let label = if dark { "ТЁМНАЯ" } else { "СВЕТЛАЯ" };
        let caption = Rect::new(rect.x, inner.bottom() + pad as i32, rect.w, caps_h as u32);
        paint::text_centered(ctx, s, Role::MonoCaps, caption, label, p.ink2);
        if current {
            draw::rounded_stroke(s, rect, radius, p.accedge, 255);
            let ring = Rect::new(rect.x - 1, rect.y - 1, rect.w + 2, rect.h + 2);
            draw::rounded_stroke(s, ring, radius + 1, p.acctint.color, p.acctint.alpha);
        }
        if focused {
            draw::rounded_stroke(s, rect, radius, p.acc, 255);
        }
    });
}

/// Образец цвета: заливка или градиент, кольцо у выбранного, рамка у фокуса.
fn color_swatch(pass: &mut Pass, rect: Rect, top: Color, bottom: Option<Color>, current: bool, focused: bool) {
    let ctx = pass.ctx;
    let p = ctx.palette;
    let radius = if bottom.is_none() { rect.w / 2 } else { ctx.px(theme::R_ROW) };
    pass.on(|s| {
        match bottom {
            Some(bottom) => draw::rounded_gradient(s, rect, radius, top, bottom, 255),
            None => draw::rounded(s, rect, radius, top, 255),
        }
        draw::rounded_stroke(s, rect, radius, p.line3.color, p.line3.alpha);
        if current {
            let ring = Rect::new(rect.x - 2, rect.y - 2, rect.w + 4, rect.h + 4);
            draw::rounded_stroke(s, ring, radius + 2, p.ink, 255);
        }
        if focused {
            let ring = Rect::new(rect.x - 4, rect.y - 4, rect.w + 8, rect.h + 8);
            draw::rounded_stroke(s, ring, radius + 4, p.acc, 255);
        }
    });
}

/// Вид устройства USB по-русски.
fn usb_kind_ru(kind: &str) -> String {
    let lower = kind.to_lowercase();
    let word = if lower.contains("keyboard") {
        "Клавиатура USB"
    } else if lower.contains("mouse") {
        "Мышь USB"
    } else if lower.contains("tablet") || lower.contains("pointer") {
        "Планшет USB"
    } else if lower.contains("storage") || lower.contains("mass") {
        "Накопитель USB"
    } else if lower.contains("gamepad") {
        "Игровой контроллер USB"
    } else if lower.contains("hub") {
        "Концентратор USB"
    } else if lower.contains("net") || lower.contains("rndis") || lower.contains("ecm") {
        "Сетевой адаптер USB"
    } else {
        return format!("USB: {kind}");
    };
    String::from(word)
}

// ── Что окно рассказывает о машине ───────────────────────────────────────────

/// Сроки гашения экрана — вместе с тем, что стоит сейчас (его могла задать
/// команда `power` любым числом секунд).
pub(super) fn screen_off_options() -> Vec<u32> {
    let mut out: Vec<u32> = alloc::vec![60, 300, 600, 1800];
    let now = crate::power::screen_off_after();
    if now != 0 && !out.contains(&now) {
        out.push(now);
        out.sort_unstable();
    }
    out.push(0);
    out
}

/// Срок гашения словами.
pub(super) fn screen_off_text(seconds: u32) -> String {
    match seconds {
        0 => String::from("никогда"),
        s if s < 60 => format!("{s} с"),
        s if s % 60 == 0 => minutes_text(s / 60),
        s => format!("{} мин {} с", s / 60, s % 60),
    }
}

/// «1 минута», «5 минут», «22 минуты».
fn minutes_text(count: u32) -> String {
    let word = match (count % 10, count % 100) {
        (1, 11) => "минут",
        (1, _) => "минуту",
        (2..=4, 12..=14) => "минут",
        (2..=4, _) => "минуты",
        _ => "минут",
    };
    format!("{count} {word}")
}

/// Учётные записи из `/etc/passwd`: имя, uid, gid. Хеш пароля не читается.
pub(super) fn accounts() -> Vec<(String, u32, u32)> {
    let Some((bytes, _)) = config::read("passwd", 8 * 1024) else {
        return Vec::new();
    };
    let Ok(text) = core::str::from_utf8(&bytes) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split(':');
        let (Some(name), Some(uid), Some(gid)) = (fields.next(), fields.next(), fields.next()) else {
            continue;
        };
        let (Ok(uid), Ok(gid)) = (uid.parse::<u32>(), gid.parse::<u32>()) else {
            continue;
        };
        if !name.is_empty() {
            out.push((name.to_string(), uid, gid));
        }
    }
    out
}

/// Имена установленных пакетов из реестра `/var/lib/pkg` — того же места,
/// куда пишет `pkg`.
pub(super) fn packages() -> Result<Vec<String>, String> {
    const REGISTRY: &str = "/var/lib/pkg";
    let listing = fs::list(REGISTRY).ok_or_else(|| "файловой системы нет".to_string())?;
    let entries = match listing {
        Ok(entries) => entries,
        // Каталога реестра нет — значит, ничего ещё не ставили (живая система,
        // свежая установка). Это пустой список, а не отказ.
        Err(crate::vfs::VfsError::NotFound) => return Ok(Vec::new()),
        Err(err) => return Err(format!("{err:?}")),
    };
    let mut names: Vec<String> = entries
        .into_iter()
        .filter(|entry| entry.name.ends_with(".pkg"))
        .map(|entry| entry.name.trim_end_matches(".pkg").to_string())
        .collect();
    names.sort();
    Ok(names)
}

/// Запустить программу и сказать, что она **начала** работу: ждать её
/// внутри разбора события ввода нельзя.
pub(super) fn run(line: &str, what: &str) -> super::Report {
    match crate::user::spawn(line, crate::user::session::credentials()) {
        Ok(id) => {
            crate::kprintln!("  settings    : started '{line}' as {id}");
            super::Report::ok(format!("{what} запущен как {id}; ответ — в терминале"))
        }
        Err(err) => {
            crate::kprintln!("  settings    : cannot start '{line}': {err}");
            super::Report::bad(format!("{what} не запустился: {err}"))
        }
    }
}

/// Сколько файлов показывается в списке установки. Было 8: на носителе с
/// craftupd, debian-12 и gridcraft девятый `hello` не попадал в список вовсе
/// (11.12); страница прокручивается, так что предел только от зависания на
/// огромном каталоге.
const MAX_FILES: usize = 64;

/// Файлы пакетов в носителе, домашнем каталоге и на столе.
pub(super) fn available() -> Vec<String> {
    const MEDIA: &str = "/media";
    let home = super::super::context::home_dir();
    let desktop = super::super::context::desktop_dir();
    let mut found = Vec::new();
    for place in [MEDIA, home.as_str(), desktop.as_str()] {
        let Some(Ok(entries)) = fs::list(place) else {
            continue;
        };
        let mut names: Vec<String> =
            entries.into_iter().filter(|entry| entry.name.ends_with(".fpk")).map(|entry| entry.name).collect();
        names.sort();
        for name in names {
            if found.len() == MAX_FILES {
                return found;
            }
            let path = format!("{place}/{name}");
            if is_package(&path) {
                found.push(path);
            }
        }
    }
    found
}

/// Пакет ли это — или образ системы под тем же расширением.
fn is_package(path: &str) -> bool {
    let Some(Ok((bytes, _))) = fs::read(path, fpk::HEADER_SIZE) else {
        return false;
    };
    matches!(fpk::Header::parse(&bytes), Ok(header) if header.kind == fpk::Kind::Package)
}

fn short_name(path: &str) -> String {
    match path.rfind('/') {
        Some(index) => path[index + 1..].to_string(),
        None => path.to_string(),
    }
}

/// Предложение каталога драйверов — строка `offer` файла службы `drvd`
/// (03.12).
#[derive(Clone, Default)]
pub(super) struct DriverOffer {
    pub(super) id: String,
    pub(super) package: String,
    pub(super) version: String,
    pub(super) kind: String,
}

/// Предложения и когда каталог проверялся (Unix, ноль — не проверялся).
#[derive(Default)]
pub(super) struct DriverOffers {
    pub(super) offers: Vec<DriverOffer>,
    pub(super) checked: u64,
}

/// Прочитать предложения из `/var/lib/drvd/status`.
pub(super) fn driver_offers() -> DriverOffers {
    let mut out = DriverOffers::default();
    let Some(Ok((bytes, _))) = fs::read("/var/lib/drvd/status", 64 * 1024) else {
        return out;
    };
    let text = String::from_utf8_lossy(&bytes).to_string();
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields.first().copied() {
            Some("offer") if fields.len() >= 5 => out.offers.push(DriverOffer {
                id: fields[1].to_string(),
                package: fields[2].to_string(),
                version: fields[3].to_string(),
                kind: fields[4].to_string(),
            }),
            Some("catalogue") if fields.len() >= 2 => out.checked = fields[1].parse().unwrap_or(0),
            _ => {}
        }
    }
    out
}

/// Просьба службе `drvd` от имени человека (`/bin/drvd <просьба>`): ставит
/// служба от root, программа только оставляет просьбу.
pub(super) fn ask_drvd(verb: &str, argument: &str, said: &str) -> super::Report {
    let line = if argument.is_empty() { format!("/bin/drvd {verb}") } else { format!("/bin/drvd {verb} {argument}") };
    match crate::user::spawn(&line, crate::user::session::credentials()) {
        Ok(id) => {
            crate::kprintln!("  settings    : asked drvd '{line}' as {id}");
            super::Report::ok(said.to_string())
        }
        Err(err) => {
            crate::kprintln!("  settings    : cannot start '{line}': {err}");
            super::Report::bad(format!("drvd не запустился: {err}"))
        }
    }
}

/// What the update card shows (03.12): badge, two lines, the bar (per
/// mille) and the button with its deed.
struct UpdateLook {
    tone: Tone,
    title: String,
    sub: String,
    bar: Option<u32>,
    button: Option<(&'static str, Deed)>,
}

/// Megabytes for a person: whole, never zero for something non-empty.
fn mib_text(bytes: u64) -> String {
    format!("{} МБ", if bytes == 0 { 0 } else { (bytes / (1024 * 1024)).max(1) })
}

fn update_look(now: &crate::slot::Progress) -> UpdateLook {
    use user_abi::{
        UPDATE_PHASE_CHECKING, UPDATE_PHASE_DOWNLOADING, UPDATE_PHASE_FAILED, UPDATE_PHASE_FOUND, UPDATE_PHASE_PENDING,
        UPDATE_PHASE_UPTODATE, UPDATE_PHASE_VERIFYING, UPDATE_PHASE_WRITING,
    };
    let version = if now.version.is_empty() { String::from("новой версии") } else { format!("FossAi {}", now.version) };
    let check = Some(("Проверить наличие обновлений", Deed::CheckUpdates));
    let percent = now.permille() / 10;
    match now.phase {
        UPDATE_PHASE_CHECKING => UpdateLook {
            tone: Tone::Accent,
            title: String::from("Проверка наличия обновлений…"),
            sub: String::from("Связь с сервером обновлений"),
            bar: None,
            button: None,
        },
        UPDATE_PHASE_UPTODATE => UpdateLook {
            tone: Tone::Ok,
            title: String::from("У вас установлены все последние обновления"),
            sub: format!("FossAi {} — новее на сервере нет", crate::version_text()),
            bar: None,
            button: check,
        },
        UPDATE_PHASE_FOUND => UpdateLook {
            tone: Tone::Accent,
            title: format!("Доступно обновление: {version}"),
            sub: format!("Размер {} · устанавливается при перезагрузке", mib_text(now.size)),
            bar: None,
            button: Some(("Скачать и установить", Deed::InstallUpdate)),
        },
        UPDATE_PHASE_DOWNLOADING => UpdateLook {
            tone: Tone::Accent,
            title: format!("Скачивание: {version} — {percent}%"),
            sub: format!("{} из {}", now.done / (1024 * 1024), mib_text(if now.total > 0 { now.total } else { now.size })),
            bar: Some(now.permille()),
            button: None,
        },
        UPDATE_PHASE_VERIFYING => UpdateLook {
            tone: Tone::Accent,
            title: format!("Проверка подписи: {version}"),
            sub: String::from("Ставится только образ с доверенной подписью"),
            bar: Some(0),
            button: None,
        },
        UPDATE_PHASE_WRITING => UpdateLook {
            tone: Tone::Accent,
            title: format!("Установка: {version} — {percent}%"),
            sub: format!(
                "Запись в слот {}: {}. Не выключайте компьютер",
                now.target.map_or("?", |slot| slot.name()),
                match now.part {
                    0 => "образ системы",
                    1 => "ядро",
                    _ => "образ RAM-диска",
                }
            ),
            bar: Some(now.permille()),
            button: None,
        },
        UPDATE_PHASE_PENDING => UpdateLook {
            tone: Tone::Warn,
            // Like Windows (Roman, 03.12): downloaded and checked while the
            // system runs; the kernel and the slot are written on the black
            // restart screen, where there is no desktop to freeze.
            title: String::from("Обновление будет установлено при перезагрузке"),
            sub: format!("{version} скачано и проверено"),
            bar: None,
            button: Some(("Перезагрузить сейчас", Deed::Restart)),
        },
        UPDATE_PHASE_FAILED => UpdateLook {
            tone: Tone::Bad,
            title: String::from(if now.version.is_empty() { "Не удалось проверить обновления" } else { "Не удалось установить обновление" }),
            sub: if now.error.is_empty() { String::from("Причина — в журнале системы") } else { now.error.clone() },
            bar: None,
            button: Some(("Повторить", Deed::CheckUpdates)),
        },
        _ => UpdateLook {
            tone: Tone::Ok,
            title: format!("FossAi {}", crate::version_text()),
            sub: if crate::slot::update_boot() {
                String::from("Обновление установлено при этой загрузке")
            } else {
                String::from("Обновления ещё не проверялись")
            },
            bar: None,
            button: check,
        },
    }
}

/// Start `/bin/sysupdate <verb>` as root for the update page (03.12):
/// without a terminal - the program tells the kernel what it does and the
/// card shows it. `None` - started (the card is the answer).
pub(super) fn update_run(verb: &str, phase: u8) -> Option<super::Report> {
    let line = format!("/bin/sysupdate {verb}");
    match crate::user::spawn(&line, crate::vfs::perm::Credentials::ROOT) {
        Ok(id) => {
            crate::slot::set_phase(phase, if phase == user_abi::UPDATE_PHASE_CHECKING { Some("") } else { None }, None, "");
            crate::kprintln!("  settings    : update {verb} started as {id}");
            None
        }
        Err(err) => {
            crate::kprintln!("  settings    : cannot start '{line}': {err}");
            Some(super::Report::bad(format!("программа обновления не запустилась: {err}")))
        }
    }
}

/// The update moved since the page was last told (phase or per mille).
pub(super) fn update_moved() -> bool {
    use core::sync::atomic::{AtomicU64, Ordering};
    static SEEN: AtomicU64 = AtomicU64::new(0);
    let now = crate::slot::progress();
    let key = (u64::from(now.phase) << 32) | u64::from(now.permille());
    SEEN.swap(key, Ordering::Relaxed) != key
}

/// Строка «Источников обновлений» (21.12): имя и состояние последнего
/// опроса, без адреса.
#[derive(Clone)]
pub(super) struct ServerView {
    pub name: String,
    pub desc: String,
    /// `None` — не проверялся.
    pub chip: Option<(&'static str, Tone)>,
}

/// Время для человека: сегодня — «14:05», иначе «21.12 14:05».
fn when(unix: u64) -> String {
    let offset = i64::from(crate::time::offset_minutes()) * 60;
    let at = calendar::DateTime::from_unix(unix as i64 + offset);
    let today = crate::time::now_local().is_some_and(|now| now.year == at.year && now.month == at.month && now.day == at.day);
    if today {
        format!("{:02}:{:02}", at.hour, at.minute)
    } else {
        format!("{:02}.{:02} {:02}:{:02}", at.day, at.month, at.hour, at.minute)
    }
}

/// Серверы обновлений из `update.cfg` — в том порядке, в каком их пробует
/// `sysupdate`, — с итогами последнего опроса (`osupdate::servers::STATUS_FILE`).
pub(super) fn update_servers() -> Vec<ServerView> {
    use osupdate::servers::{self, Label};
    let status = match fs::read(servers::STATUS_FILE, 8192) {
        Some(Ok((bytes, _))) => String::from_utf8_lossy(&bytes).into_owned(),
        _ => String::new(),
    };
    let field = |line: &str, key: &str| -> String {
        line.split('\t').find_map(|f| f.strip_prefix(key).and_then(|r| r.strip_prefix('='))).unwrap_or("").to_string()
    };
    let mut spare = 0;
    let list: Vec<ServerView> = update_server_lines()
        .into_iter()
        .map(|value| {
            let name = match servers::label(&value) {
                Label::GitHub => String::from("GitHub"),
                Label::Mirror => String::from("Зеркало FossAi"),
                Label::MirrorPlain => String::from("Зеркало FossAi (HTTP)"),
                Label::Old => String::from("Прежний сервер FossAi"),
                Label::Other(host) if !host.is_empty() => host.to_string(),
                Label::Other(_) => {
                    spare += 1;
                    format!("Запасной сервер {spare}")
                }
            };
            let Some(line) = status.lines().find(|line| servers::same(&value, &field(line, "server"))) else {
                return ServerView { name, desc: String::from("Ещё не проверялся"), chip: None };
            };
            let at = field(line, "at").parse::<u64>().unwrap_or(0);
            let at = if at == 0 { String::new() } else { format!(" · {}", when(at)) };
            if field(line, "state") == "ok" {
                let mut desc = format!("Ответ за {} мс{at}", field(line, "ms"));
                let version = field(line, "version");
                if !version.is_empty() {
                    desc = format!("{desc} · предлагает {version}");
                }
                if field(line, "chosen") == "1" {
                    desc.push_str(" · обновление берётся отсюда");
                }
                ServerView { name, desc, chip: Some(("ДОСТУПЕН", Tone::Ok)) }
            } else {
                let note = field(line, "note");
                let desc = if note.is_empty() { format!("Не ответил{at}") } else { format!("Не ответил: {note}{at}") };
                ServerView { name, desc, chip: Some(("НЕТ ОТВЕТА", Tone::Bad)) }
            }
        })
        .collect();
    for server in &list {
        crate::kprintln!("  settings    : update source {}: {}", server.name, server.chip.map_or("не проверялся", |(label, _)| label));
    }
    list
}

/// Строки `server=` действующего `update.cfg`.
fn update_server_lines() -> Vec<String> {
    let Some((bytes, _)) = config::read("update.cfg", 8192) else {
        return Vec::new();
    };
    let mut text = String::from_utf8_lossy(&bytes).to_string();
    // 14.12: an /etc copy of older defaults gives way to the image's order,
    // as in `sysupdate` (`osupdate::servers::is_stock`).
    if osupdate::servers::is_stock(&text) {
        if let Some(Ok((stock, _))) = fs::read("/usr/share/defaults/etc/update.cfg", 8192) {
            text = String::from_utf8_lossy(&stock).to_string();
        }
    }
    let mut list: Vec<String> = text
        .lines()
        .filter_map(|line| line.trim().strip_prefix("server="))
        .map(|value| value.trim().to_string())
        .take(4)
        .collect();
    // The old entry without a scheme is asked first (`sysupdate`).
    if let Some(index) = list.iter().position(|value| !value.starts_with("http://") && !value.starts_with("https://")) {
        let bare = list.remove(index);
        list.insert(0, bare);
    }
    list
}

// ── Для разработчиков (21.12) ───────────────────────────────────────────────

/// Свой драйвер из `~/ddk/<имя>/driver.cfg` (как `ddk list`).
#[derive(Clone, PartialEq, Eq)]
pub(super) struct DevProject {
    pub name: String,
    pub pci: String,
    pub built: bool,
    /// Пакет `ddk-<имя>` стоит — `ddk run` отдал ему устройство.
    pub running: bool,
    /// Драйвер на Rust (`lang=rust`, этап 2).
    pub rust: bool,
}

/// Состояние сетевого компонента для строки страницы.
#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct CompRow {
    pub installed: bool,
    pub busy: bool,
    pub state: String,
}

/// Что показывает «Для разработчиков»: собирается раз в секунду, пока
/// страница открыта (режим меняется в окне подтверждения, DDK качается фоном).
#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct DevInfo {
    pub mode: crate::devmode::Mode,
    pub ddk_installed: bool,
    pub ddk_busy: bool,
    pub ddk_state: String,
    /// `ddk-rust` (21.12, этап 2).
    pub rust: CompRow,
    pub projects: Vec<DevProject>,
}

/// Состояние компонента `id` словами (как у DDK).
fn comp_row(id: &str, installed_text: &str, missing_text: &str) -> CompRow {
    use super::super::netcomp;
    let state = netcomp::state(id);
    let package = state.as_ref().map_or_else(|| String::from(id), |s| if s.package.is_empty() { String::from(id) } else { s.package.clone() });
    let installed = netcomp::installed(&package);
    let wanted = netcomp::wanted().iter().any(|w| w == id);
    let running = netcomp::running();
    let (busy, text) = if installed {
        let version = state.as_ref().map(|s| s.version.clone()).unwrap_or_default();
        (false, if version.is_empty() { String::from(installed_text) } else { format!("Установлен · версия {version}") })
    } else {
        match &state {
            Some(s) if wanted && s.state != "installed" => (running && !matches!(s.state.as_str(), "failed" | "retry"), netcomp::describe(s)),
            _ if wanted && running => (true, String::from("В очереди")),
            _ => (false, String::from(missing_text)),
        }
    };
    CompRow { installed, busy, state: text }
}

/// Где лежит `ddk` из сетевого компонента.
const DDK_BIN: &str = "/opt/ddk/bin/ddk";

pub(super) fn dev_info() -> DevInfo {
    use super::super::netcomp;
    let state = netcomp::state("ddk");
    let package = state.as_ref().map_or_else(|| String::from("ddk"), |s| if s.package.is_empty() { String::from("ddk") } else { s.package.clone() });
    let installed = netcomp::installed(&package);
    let wanted = netcomp::wanted().iter().any(|id| id == "ddk");
    let running = netcomp::running();
    let (busy, text) = if installed {
        let version = state.as_ref().map(|s| s.version.clone()).unwrap_or_default();
        (false, if version.is_empty() { String::from("Установлен: clang, ld.lld, слой Linux для драйверов") } else { format!("Установлен · версия {version}") })
    } else {
        match &state {
            Some(s) if wanted && s.state != "installed" => (running && !matches!(s.state.as_str(), "failed" | "retry"), netcomp::describe(s)),
            _ if wanted && running => (true, String::from("В очереди")),
            _ => (false, String::from("Не установлен · сетевой компонент, загрузка ~86 МБ")),
        }
    };
    let home = super::super::context::home_dir();
    let root = format!("{}/ddk", home.trim_end_matches('/'));
    let mut projects = Vec::new();
    if let Some(Ok(entries)) = fs::list(&root) {
        for entry in entries.into_iter().filter(|e| matches!(e.kind, crate::vfs::NodeKind::Directory) && !e.name.starts_with('.')) {
            let Some(Ok((bytes, _))) = fs::read(&format!("{root}/{}/driver.cfg", entry.name), 4096) else {
                continue;
            };
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let value = |key: &str| text.lines().map(str::trim).find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix('='))).unwrap_or("").trim().to_string();
            let name = value("name");
            let name = if name.is_empty() { entry.name.clone() } else { name };
            let rust = value("lang") == "rust";
            let binary = if rust { format!("{root}/{}/build/target/x86_64-unknown-none/release/{name}", entry.name) } else { format!("{root}/{}/build/ldhost-{name}", entry.name) };
            let built = matches!(fs::read(&binary, 1), Some(Ok(_)));
            let running = netcomp::installed(&format!("ddk-{}", name.replace('_', "-")));
            projects.push(DevProject { name, pci: value("pci"), built, running, rust });
            if projects.len() == 16 {
                break;
            }
        }
    }
    projects.sort_by(|a, b| a.name.cmp(&b.name));
    let rust = comp_row("ddk-rust", "Установлен: rustc, cargo, fossai-driver", "Не установлен · сетевой компонент, загрузка ~170 МБ (нужен DDK)");
    DevInfo { mode: crate::devmode::mode(), ddk_installed: installed, ddk_busy: busy, ddk_state: text, rust, projects }
}

/// Переключатель «Режим разработчика драйверов»: тот же `ddk devmode on|off`,
/// что набрал бы человек (ключ машины в `~/.config/ddk/devkey`, окно
/// подтверждения ядра, `/etc/ddk.cfg`), — от имени сеанса, без терминала.
pub(super) fn dev_mode(on: bool) -> super::Report {
    if !matches!(fs::read(DDK_BIN, 1), Some(Ok(_))) {
        if on {
            crate::kprintln!("  settings    : driver developer mode: the DDK is not installed");
            return super::Report::bad(String::from("сначала установите DDK — кнопка «Установить DDK» ниже"));
        }
        // DDK removed while the mode is on: nothing of it is left to trust
        // with, the kernel turns the mode off by itself.
        let uid = crate::user::session::credentials().uid;
        let said = crate::devmode::command("devmode off", uid).join("; ");
        return super::Report::ok(format!("режим выключен ({said})"));
    }
    let verb = if on { "on" } else { "off" };
    let line = format!("{DDK_BIN} devmode {verb}");
    match crate::user::spawn(&line, crate::user::session::credentials()) {
        Ok(id) => {
            crate::kprintln!("  settings    : started '{line}' as {id}");
            super::Report::ok(String::from("Подтвердите в окне контроля учётных записей"))
        }
        Err(err) => {
            crate::kprintln!("  settings    : cannot start '{line}': {err}");
            super::Report::bad(format!("ddk не запустился: {err}"))
        }
    }
}

// ── Оформление (20.11, `ui::look`) ──────────────────────────────────────────

/// Имя набора на странице и в отчёте.
pub(super) const fn preset_title(preset: crate::ui::look::Preset) -> &'static str {
    match preset {
        crate::ui::look::Preset::Modern => "Современный",
        crate::ui::look::Preset::Simple => "Простой",
        crate::ui::look::Preset::Custom => "Своё",
    }
}

/// «Оформление»: два набора и переключатель на каждый эффект. Всё действует
/// сразу и запоминается в `desktop.cfg` (`look=`).
fn appearance(pass: &mut Pass, x: i32, y: i32, w: u32) {
    use crate::ui::look::{self, Flag, Preset};
    let ctx = pass.ctx;
    let current = look::preset();
    let mut y = pass.group(x, y, w, "Вид");
    y = row(pass, x, y, w, Some(Fi::Palette), "Современный", "Тени, анимация, размытие, скруглённые окна", Ctl::Radio(current == Preset::Modern), Some(Deed::Look(LookDeed::Preset(Preset::Modern))));
    y = row(pass, x, y, w, Some(Fi::Monitor), "Простой", "Классические рамки, без теней и анимации, контур при перетаскивании — дешевле всего рисовать", Ctl::Radio(current == Preset::Simple), Some(Deed::Look(LookDeed::Preset(Preset::Simple))));
    if current == Preset::Custom {
        y = row(pass, x, y, w, Some(Fi::Sliders), "Своё", "Переключатели ниже отличаются от обоих наборов", Ctl::Radio(true), None);
    }
    // Классика (22.11): бирюзовый стол Windows 98 — предложением, не
    // принудительно; выключение возвращает прежние обои.
    if look::on(Flag::Classic) {
        let teal = crate::ui::wallpaper::classic_teal_on();
        y = row(pass, x, y, w, Some(Fi::Image), "Классический бирюзовый фон", "Сплошной #008080, как у Windows 98; выключите — вернутся прежние обои", Ctl::Toggle(teal), Some(Deed::Background(crate::ui::wallpaper::WallDeed::ClassicTeal(!teal))));
    }
    y = icon_themes(pass, x, y, w);
    y = pass.group(x, y + ctx.px(8) as i32, w, "Эффекты");
    for (flag, icon, title, hint) in [
        (Flag::MinMax, Fi::Monitor, "Анимация сворачивания и разворачивания", "Окно летит в кнопку панели и обратно, плавный разворот"),
        (Flag::OpenClose, Fi::Layers, "Анимация открытия и закрытия окон", "Окно вырастает из значка и уходит в него"),
        (Flag::Shadows, Fi::Layers, "Тени окон", "Мягкая тень под окнами, меню и панелью"),
        (Flag::Effects, Fi::Image, "Прозрачность и размытие", "Размытый стол под подсмотром окна из панели задач"),
        (Flag::Outline, Fi::Sliders, "Показывать контур при перетаскивании", "Окно переносится и меняет размер при отпускании — меньше перерисовки"),
        (Flag::Classic, Fi::Palette, "Классические рамки окон", "Прямые углы, объёмная кромка, заголовок с градиентом"),
    ] {
        let on = look::on(flag);
        y = row(pass, x, y, w, Some(icon), title, hint, Ctl::Toggle(on), Some(Deed::Look(LookDeed::Flag(flag, !on))));
    }
    y = pass.note(x, y + ctx.px(4) as i32, w, "Плавной прокрутки в системе нет — прокрутка и так идёт строками, без анимации.");
    row(pass, x, y, w, Some(Fi::Monitor), "Глубина цвета", "", Ctl::NavValue(look::depth_title(look::depth())), Some(Deed::Open(Section::Display)));
}

/// «Стиль значков» (22.11): темы значков с образцами — стол, «Пуск», панель,
/// «Файлы» и окна выбора файла меняются сразу (`appicon::set_theme`).
fn icon_themes(pass: &mut Pass, x: i32, y: i32, w: u32) -> i32 {
    let ctx = pass.ctx;
    let mut y = pass.group(x, y + ctx.px(8) as i32, w, "Стиль значков");
    let current = mini_ui::image::icon_theme();
    for (index, (_, title, hint)) in mini_ui::image::ICON_THEMES.iter().enumerate() {
        let theme = index as u8;
        let top = y;
        y = row(pass, x, y, w, Some(Fi::Image), title, hint, Ctl::Radio(current == theme), Some(Deed::IconTheme(theme)));
        // Образцы — справа, перед кружком выбора.
        let h = (y - top) as u32 - ctx.px(4);
        let side = ctx.px(32);
        let gap = ctx.px(6) as i32;
        let names = crate::ui::appicon::PREVIEW;
        let mut sx = x + w as i32 - ctx.px(70) as i32 - names.len() as i32 * (side as i32 + gap);
        let sy = top + (h as i32 - side as i32) / 2;
        if !pass.visible(Rect::new(sx, top, side, h)) || sx < x + w as i32 / 2 {
            continue;
        }
        for name in names {
            if let Some(image) = crate::ui::appicon::theme_design(theme, name) {
                pass.on(|s| image.draw(s, Rect::new(sx, sy, side, side)));
            }
            sx += side as i32 + gap;
        }
    }
    y
}

/// «Глубина цвета» на странице «Дисплей».
fn depth_rows(pass: &mut Pass, x: i32, y: i32, w: u32) {
    use crate::ui::look;
    let ctx = pass.ctx;
    let mut y = pass.group(x, y + ctx.px(8) as i32, w, "Глубина цвета");
    let current = look::depth();
    for bits in [32, 16, 8, 4] {
        y = row(pass, x, y, w, None, look::depth_title(bits), "", Ctl::Radio(current == bits), Some(Deed::Look(LookDeed::Depth(bits))));
    }
    pass.note(x, y + ctx.px(4) as i32, w, "Меняется сразу. Кадр собирается в 32 битах и сводится к выбранной палитре при выводе на экран.");
}

/// «12,3 МБ» — байты счётчиков «Сети».
fn bytes_text(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["КБ", "МБ", "ГБ", "ТБ"];
    if bytes < 1024 {
        return format!("{bytes} байт");
    }
    // Десятые без плавающей точки: ядро её не трогает.
    let mut unit = 0;
    let mut scale: u64 = 1024;
    while bytes / scale >= 1024 && unit + 1 < UNITS.len() {
        scale *= 1024;
        unit += 1;
    }
    let tenths = bytes.saturating_mul(10) / scale;
    format!("{},{} {}", tenths / 10, tenths % 10, UNITS[unit])
}
