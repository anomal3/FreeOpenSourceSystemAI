//! «Параметры» → «Сеть» → «Wi-Fi» of the PC (03.12), as in Windows 11: the
//! switch, «Показать доступные сети» (a network opens under its row with
//! «Подключаться автоматически», the security key, «Подключиться» or
//! «Отключиться»), «Управление известными сетями» and «Свойства
//! оборудования». Everything goes through `crate::wifi` — the same functions
//! the phone's page and the tray use; passwords are kept by the kernel in
//! the root-only `/etc/wifi.cfg`, never here.

use alloc::format;
use alloc::string::String;

use mini_ui::draw;
use mini_ui::iconset::Fi;
use mini_ui::paint::{self, Tone, Weight};
use mini_ui::theme;
use mini_ui::typeface::Role;
use mini_ui::Rect;

use crate::kprintln;
use crate::wifi::NetworkView;

use super::kit::{Ctl, Pass, line_h, row};
use super::{Deed, Field, Report, Section, SettingsView};

/// `aa:bb:cc:dd:ee:ff`.
fn mac_text(mac: [u8; 6]) -> String {
    format!("{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}", mac[0], mac[1], mac[2], mac[3], mac[4], mac[5])
}

/// The address the Wi-Fi connection got: `None` — Wi-Fi does not carry the
/// network or has no address yet.
fn wifi_address() -> Option<crate::net::Status> {
    if !crate::net::on_wifi() {
        return None;
    }
    crate::net::status().filter(|status| !status.address.is_unspecified())
}

impl SettingsView {
    /// The «Wi-Fi» row of «Сеть»: state and the way to its page.
    pub(super) fn wifi_entry(&self, pass: &mut Pass, x: i32, y: i32, w: u32) -> i32 {
        let desc = if let Some(card) = crate::wifi::pc::pending_card() {
            crate::wifi::pending_words(&card)
        } else if !crate::wifi::enabled() {
            String::from("Выключен")
        } else if let Some(ssid) = crate::wifi::connected() {
            format!("Подключено к «{ssid}»")
        } else if let Some(ssid) = crate::wifi::joining_ssid() {
            format!("Подключение к «{ssid}»…")
        } else {
            String::from("Не подключено")
        };
        let value = if crate::wifi::enabled() { "Вкл." } else { "Откл." };
        row(pass, x, y, w, Some(Fi::Wifi), "Wi-Fi", &desc, Ctl::NavValue(value), Some(Deed::Open(Section::Wifi)))
    }

    /// The «Wi-Fi» page. The order of its items is fixed (the keyboard and
    /// the bench count on it): the switch, «Показать доступные сети» with
    /// its networks, «Управление известными сетями», «Свойства оборудования».
    pub(super) fn wifi_page(&self, pass: &mut Pass, x: i32, y: i32, w: u32) {
        let ctx = pass.ctx;
        if !crate::wifi::has_adapter() {
            let y = row(pass, x, y, w, Some(Fi::Wifi), "Адаптер Wi-Fi", "Драйвера для беспроводной карты этой машины пока нет", Ctl::Value("не найден"), None);
            pass.note(x, y + ctx.px(4) as i32, w, "Подключиться можно кабелем: раздел «Сеть».");
            return;
        }
        let on = crate::wifi::enabled();
        let state = crate::wifi::state();
        let desc = match state {
            crate::wifi::State::Off => "Включите, чтобы видеть сети поблизости",
            crate::wifi::State::Scanning => "Ищет сети поблизости…",
            crate::wifi::State::Failed => "Включить не вышло",
            crate::wifi::State::Starting => "Адаптер запускается…",
            _ => "Сети поблизости и подключение",
        };
        let deed = if on { Deed::WifiOff } else { Deed::WifiOn };
        let mut y = row(pass, x, y, w, Some(Fi::Wifi), "Wi-Fi", desc, Ctl::Toggle(on), Some(deed));
        // A card that is there and does not run (13.12): what and why.
        let pending = crate::wifi::pc::pending_card();
        if let Some(card) = &pending {
            y = self.wifi_pending(pass, x, y, w, card);
        }
        if on && pending.is_none() {
            let nets = crate::wifi::available();
            let count = match nets.len() {
                0 => String::from("Сетей пока не найдено"),
                n => format!("Найдено сетей: {n}"),
            };
            let value = if self.net.wifi_list { "Скрыть" } else { "Показать" };
            y = row(pass, x, y, w, Some(Fi::List), "Показать доступные сети", &count, Ctl::Fold(value, self.net.wifi_list), Some(Deed::WifiList));
            if self.net.wifi_list {
                y = self.wifi_networks(pass, x, y, w, &nets);
            }
        }
        let known = crate::wifi::known().len();
        let known = format!("Сохранённых сетей: {known}");
        y = row(pass, x, y, w, Some(Fi::Lock), "Управление известными сетями", &known, Ctl::Nav, Some(Deed::Open(Section::WifiKnown)));
        let props = match crate::wifi::connected() {
            Some(ssid) => format!("«{ssid}»: протокол, защита, канал, IP и MAC-адрес"),
            None => String::from("Адаптер, драйвер и физический адрес"),
        };
        row(pass, x, y, w, Some(Fi::Info), "Свойства оборудования", &props, Ctl::Nav, Some(Deed::Open(Section::WifiProps)));
    }

    /// A Wi-Fi card that is there and does not run (13.12, the owner's P52):
    /// what it is, how far it got and why, «Повторить», where the details are.
    fn wifi_pending(&self, pass: &mut Pass, x: i32, y: i32, w: u32, card: &crate::wifi::pc::Pending) -> i32 {
        let ctx = pass.ctx;
        let desc = if card.reason.is_empty() { format!("Драйвер {}", card.driver) } else { card.reason.clone() };
        let icon = if card.stage.busy() { Fi::Wifi } else { Fi::Warning };
        let mut y = row(pass, x, y, w, Some(icon), &card.product, &desc, Ctl::Value(card.stage.words()), None);
        if card.stage == crate::wifi::pc::CardStage::Failed {
            y = row(pass, x, y, w, None, "Запустить адаптер ещё раз", "Прошивка загрузится заново", Ctl::Button("Повторить", Weight::Normal), Some(Deed::WifiOn));
        }
        pass.note(
            x,
            y + ctx.px(4) as i32,
            w,
            "Подробности: команда wifi в терминале - что с адаптером и последние строки драйвера (все - wifi log). Сфотографируйте её вывод для отчёта.",
        )
    }

    /// The networks of «Показать доступные сети», the chosen one opened.
    fn wifi_networks(&self, pass: &mut Pass, x: i32, y: i32, w: u32, nets: &[NetworkView]) -> i32 {
        let ctx = pass.ctx;
        let indent = ctx.px(24);
        let (x, w) = (x + indent as i32, w.saturating_sub(indent));
        let mut y = y;
        if nets.is_empty() {
            return pass.note(x, y + ctx.px(2) as i32, w, "Сети появятся, как только найдутся. «Обновить» на панели сети ищет ещё раз.");
        }
        let joining = crate::wifi::joining_ssid();
        for net in nets.iter().take(24) {
            let chosen = self.net.wifi_ssid.as_deref() == Some(net.ssid.as_str());
            let busy = joining.as_deref() == Some(net.ssid.as_str());
            y = net_row(pass, x, y, w, net, busy);
            if !chosen || busy {
                continue;
            }
            if net.connected {
                y = row(pass, x, y, w, None, "Отключиться от этой сети", "Сеть останется сохранённой", Ctl::Button("Отключиться", Weight::Normal), Some(Deed::WifiDisconnect));
                continue;
            }
            if !net.supported {
                y = pass.note(x, y, w, "Этот тип защиты пока не поддерживается.");
                continue;
            }
            y = row(pass, x, y, w, None, "Подключаться автоматически", "", Ctl::Check(self.net.wifi_auto), Some(Deed::WifiAutoDraft));
            if net.secured && !net.known {
                y = self.field_row(pass, x, y, w, Field::WifiPassword, "Ключ безопасности сети", "Не короче 8 знаков");
            }
            let failed = self.net.wifi_asked.as_deref() == Some(net.ssid.as_str()) && !busy;
            let error = failed.then(crate::wifi::last_error).flatten();
            let desc = error.as_deref().unwrap_or("");
            y = row(pass, x, y, w, None, "Подключиться", desc, Ctl::Button("Подключиться", Weight::Primary), Some(Deed::WifiConnect));
        }
        y
    }

    /// «Управление известными сетями»: each saved network with «Забыть» and
    /// «Подключаться автоматически».
    pub(super) fn wifi_known(&self, pass: &mut Pass, x: i32, y: i32, w: u32) {
        let ctx = pass.ctx;
        let known = crate::wifi::known();
        let mut y = pass.group(x, y, w, &format!("Известные сети · {}", known.len()));
        if known.is_empty() {
            pass.note(x, y, w, "Сохранённых сетей нет: сеть запоминается после первого подключения.");
            return;
        }
        let around = crate::wifi::available();
        let connected = crate::wifi::connected();
        let indent = ctx.px(24);
        for net in &known {
            let seen = around.iter().find(|n| n.ssid == net.ssid);
            let mut desc = String::from(seen.map_or("Не в зоне действия", |n| n.security));
            if connected.as_deref() == Some(net.ssid.as_str()) {
                desc = format!("Подключено · {desc}");
            }
            y = row(pass, x, y, w, Some(Fi::Wifi), &net.ssid, &desc, Ctl::Button("Забыть", Weight::Normal), Some(Deed::WifiForget(net.ssid.clone())));
            y = row(
                pass,
                x + indent as i32,
                y,
                w.saturating_sub(indent),
                None,
                "Подключаться автоматически, когда сеть рядом",
                "",
                Ctl::Toggle(net.auto),
                Some(Deed::WifiAuto(net.ssid.clone(), !net.auto)),
            );
        }
        pass.note(x, y + ctx.px(4) as i32, w, "Пароли хранит система (/etc/wifi.cfg, только для root).");
    }

    /// «Свойства оборудования»: the connection, then the adapter.
    pub(super) fn wifi_props(&self, pass: &mut Pass, x: i32, y: i32, w: u32) {
        let mut y = y;
        match crate::wifi::link_view() {
            Some(link) => {
                y = pass.group(x, y, w, "Подключение");
                let quality = if link.quality > 0 { format!("{} % ({} дБм)", link.quality, link.signal_dbm) } else { String::from("—") };
                let cipher = if link.group_cipher.is_empty() || link.group_cipher == link.cipher {
                    String::from(link.cipher)
                } else {
                    format!("{} · групповое {}", link.cipher, link.group_cipher)
                };
                // One card of «name: value» lines, as the properties of a
                // Windows network — compact enough for 1280×720.
                let mut lines: alloc::vec::Vec<(&str, String)> = alloc::vec![
                    ("SSID", link.ssid.clone()),
                    ("Протокол", String::from(link.protocol)),
                    ("Тип безопасности", String::from(link.security)),
                    ("Шифрование", cipher),
                    ("Диапазон сети", String::from(link.band)),
                    ("Канал сети", format!("{}", link.channel)),
                    ("Качество сигнала", quality),
                    ("Точка доступа (BSSID)", mac_text(link.bssid)),
                ];
                match wifi_address() {
                    Some(status) => {
                        lines.push(("IPv4-адрес", format!("{}/{}", status.address, status.netmask.prefix().unwrap_or(0))));
                        lines.push(("Шлюз IPv4", if status.gateway.is_unspecified() { String::from("нет") } else { format!("{}", status.gateway) }));
                        lines.push(("DNS-серверы IPv4", if status.dns.is_unspecified() { String::from("нет") } else { format!("{}", status.dns) }));
                    }
                    None => lines.push(("IPv4-адрес", String::from("ещё не получен (DHCP)"))),
                }
                y = info_card(pass, x, y, w, &lines);
                if let Some(saved) = crate::wifi::known().into_iter().find(|k| k.ssid == link.ssid) {
                    y = row(
                        pass,
                        x,
                        y,
                        w,
                        None,
                        "Подключаться автоматически, когда сеть рядом",
                        "",
                        Ctl::Toggle(saved.auto),
                        Some(Deed::WifiAuto(saved.ssid.clone(), !saved.auto)),
                    );
                }
                y = row(pass, x, y, w, None, "Отключиться от сети", "", Ctl::Button("Отключиться", Weight::Normal), Some(Deed::WifiDisconnect));
            }
            None => {
                y = pass.group(x, y, w, "Подключение");
                y = row(pass, x, y, w, Some(Fi::Wifi), "Не подключено к сети Wi-Fi", "Выберите сеть на странице «Wi-Fi» или на панели сети", Ctl::None, None);
            }
        }
        y = pass.group(x, y, w, "Адаптер");
        let lines = match crate::wifi::adapter() {
            Some((driver, product, mac)) => alloc::vec![
                ("Описание", String::from(product)),
                ("Драйвер", String::from(driver)),
                ("Физический адрес (MAC)", mac_text(mac)),
            ],
            None => match crate::wifi::pc::pending_card() {
                Some(card) => alloc::vec![
                    ("Описание", card.product.clone()),
                    ("Драйвер", String::from(card.driver)),
                    ("Состояние", String::from(card.stage.words())),
                    ("Причина", if card.reason.is_empty() { String::from("-") } else { card.reason.clone() }),
                ],
                None => alloc::vec![("Описание", String::from("Встроенный модуль Wi-Fi"))],
            },
        };
        info_card(pass, x, y, w, &lines);
    }

    /// A network chosen in the list: open it (the second click folds it).
    pub(super) fn wifi_pick(&mut self, ssid: &str) {
        self.report = None;
        if self.net.wifi_ssid.as_deref() == Some(ssid) {
            self.net.wifi_ssid = None;
            self.net.editing = None;
            return;
        }
        let net = crate::wifi::available().into_iter().find(|n| n.ssid == ssid);
        self.net.wifi_ssid = Some(String::from(ssid));
        self.net.wifi_password.clear();
        self.net.wifi_asked = None;
        self.net.wifi_auto = net.as_ref().is_none_or(|n| !n.known || n.auto);
        // A new secured network: the key field takes the keys at once.
        let ask = net.as_ref().is_some_and(|n| n.secured && !n.known && !n.connected);
        self.net.editing = ask.then_some(Field::WifiPassword);
        kprintln!("  settings    : wi-fi '{ssid}' opened");
    }

    /// «Подключиться» of the chosen network: with the typed key for a new
    /// secured one, otherwise with the saved key (or none — an open network).
    pub(super) fn wifi_join(&mut self) {
        let Some(ssid) = self.net.wifi_ssid.clone() else { return };
        let net = crate::wifi::available().into_iter().find(|n| n.ssid == ssid);
        let ask = net.as_ref().is_some_and(|n| n.secured && !n.known);
        let password = ask.then(|| core::mem::take(&mut self.net.wifi_password));
        if let Some(password) = password.as_deref() {
            if password.chars().count() < 8 {
                self.report = Some(Report::bad(String::from("ключ безопасности Wi-Fi — не короче 8 знаков")));
                self.net.wifi_password = String::from(password);
                self.net.editing = Some(Field::WifiPassword);
                return;
            }
        }
        self.net.editing = None;
        kprintln!("  settings    : wi-fi connect to '{ssid}' asked (auto {})", u8::from(self.net.wifi_auto));
        self.report = Some(match crate::wifi::connect_with(&ssid, password.as_deref(), self.net.wifi_auto) {
            Ok(()) => {
                self.net.wifi_asked = Some(ssid.clone());
                Report::ok(format!("подключаюсь к «{ssid}»…"))
            }
            Err(err) => Report::bad(format!("к «{ssid}» не подключиться: {err}")),
        });
    }
}

/// A card of «name — value» lines (the properties of a connection): names in
/// a column on the left, values beside them. Returns `y` of the next item.
fn info_card(pass: &mut Pass, x: i32, y: i32, w: u32, lines: &[(&str, String)]) -> i32 {
    let ctx = pass.ctx;
    let p = ctx.palette;
    let step = line_h(ctx, Role::Body) + ctx.px(10) as i32;
    let pad = ctx.px(14) as i32;
    let h = (pad * 2 + step * lines.len() as i32 - ctx.px(10) as i32).max(0) as u32;
    let rect = Rect::new(x, y, w, h);
    if super::kit::hero_card(pass, rect) {
        let label_x = x + ctx.px(18) as i32;
        let value_x = x + (w * 2 / 5).max(ctx.px(200)).min(w / 2) as i32;
        let label_room = (value_x - label_x - ctx.px(12) as i32).max(0) as u32;
        let value_room = (rect.right() - ctx.px(18) as i32 - value_x).max(0) as u32;
        let mut ty = y + pad;
        for (label, value) in lines {
            pass.text(Role::Body, label_x, ty, label_room, label, p.ink3);
            pass.text(Role::Body, value_x, ty, value_room, value, p.ink);
            ty += step;
        }
    }
    y + (h + ctx.px(4)) as i32
}

/// A network row: the fan with its bars and the lock, the name, what it is
/// and where it stands; the whole row opens it.
fn net_row(pass: &mut Pass, x: i32, y: i32, w: u32, net: &NetworkView, busy: bool) -> i32 {
    let ctx = pass.ctx;
    let p = ctx.palette;
    let h = ctx.px(60);
    let rect = Rect::new(x, y, w, h);
    let next = y + (h + ctx.px(4)) as i32;
    let focused = pass.deed(rect, Deed::WifiPick(net.ssid.clone()));
    if !pass.visible(rect) {
        return next;
    }
    let card = ctx.flat(p.card);
    let radius = ctx.px(8);
    let classic = theme::is_classic();
    pass.on(|s| {
        if classic {
            let t = mini_ui::classic::unit(ctx.scale);
            mini_ui::classic::groove_h(s, rect.x, rect.bottom() - 2 * t as i32, rect.w, t);
            if focused {
                mini_ui::classic::focus_dots(s, rect.shrink(ctx.px(2)));
            }
            return;
        }
        draw::rounded(s, rect, radius, card, 255);
        draw::rounded_stroke(s, rect, radius, p.line2.color, p.line2.alpha);
        if focused {
            draw::rounded_stroke(s, rect, radius, p.acc, 255);
        }
    });
    let pad = ctx.px(18) as i32;
    let size = ctx.px(24);
    let (ix, iy) = (rect.x + pad, rect.y + (h as i32 - size as i32) / 2);
    let bars = if net.bars == 0 { 4 } else { net.bars };
    let ink = p.ink2;
    pass.on(|s| {
        crate::ui::wifiart::draw(s, ix, iy, size, crate::ui::wifiart::Look::Bars(bars), ink);
        if net.secured {
            let lock = ctx.px(12);
            let (lx, ly) = (ix + size as i32 - lock as i32 + ctx.px(3) as i32, iy + size as i32 - lock as i32 + ctx.px(1) as i32);
            draw::circle(s, lx + lock as i32 / 2, ly + lock as i32 / 2, lock / 2 + ctx.px(2), card, 255);
            mini_ui::iconset::draw(s, Fi::Lock, lx, ly, lock, ink, 255);
        }
    });
    // Right: the state chip of the connected network, else the band.
    let mut right = rect.right() - pad;
    let chip = if net.connected {
        Some(("ПОДКЛЮЧЕНО", Tone::Ok))
    } else if busy {
        Some(("ПОДКЛЮЧЕНИЕ…", Tone::Accent))
    } else {
        None
    };
    if let Some((label, tone)) = chip {
        let cw = paint::chip_width(ctx, label);
        let at = Rect::new(right - cw as i32, rect.y + (h as i32 - ctx.px(22) as i32) / 2, cw, ctx.px(22));
        let inner = ctx.on(card);
        pass.on(|s| paint::chip(inner, s, at, label, tone));
        right = at.x - ctx.px(14) as i32;
    } else {
        let band = net.band;
        let bw = ctx.face(Role::Body).width(band);
        pass.text(Role::Body, right - bw as i32, paint::baseline(ctx, Role::Body, rect), bw, band, p.ink4);
        right -= (bw + ctx.px(16)) as i32;
    }
    let tx = ix + (size + ctx.px(16)) as i32;
    let room = (right - tx).max(0) as u32;
    let desc = if !net.supported {
        format!("Не поддерживается: {}", net.security)
    } else if net.known {
        format!("{} · сохранена · канал {}", net.security, net.channel)
    } else {
        format!("{} · канал {}", net.security, net.channel)
    };
    let both = line_h(ctx, Role::Body) + ctx.px(3) as i32 + line_h(ctx, Role::Caption);
    let top = rect.y + (h as i32 - both) / 2;
    pass.text(Role::Body, tx, top, room, &net.ssid, p.ink);
    pass.text(Role::Caption, tx, top + line_h(ctx, Role::Body) + ctx.px(3) as i32, room, &desc, p.ink4);
    next
}
