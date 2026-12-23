//! Всплывающие окна трея (фаза 72h-1, макет 05): раскладка, звук, сеть,
//! календарь, быстрые настройки с уведомлениями (колокол, 02.11).
//!
//! Чего у машины нет (Wi-Fi, Bluetooth, ночной свет, «В самолёте», яркость,
//! батарея), стоит серым: правило дома — нереализованное показывать, а не
//! прятать. Громкость — настоящая: отсчёты масштабирует `sound::feed`.
//!
//! Размеры из таблицы макета: скругление 8, поле 16, до панели 12; ячейка
//! календаря 34, сегодня — круг акцента.

use alloc::string::String;
use alloc::vec::Vec;

use mini_ui::glyphicon::{self, Icon};
use mini_ui::iconset::{self, Fi};
use mini_ui::paint::{self, Ctx, Weight};
use mini_ui::typeface::Role;
use mini_ui::{Color, Rect, Surface, draw, theme};

use crate::input::keymap::Layout;

/// Какое окно.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Layout,
    Network,
    Calendar,
    Volume,
    Quick,
    /// The chevron's popup (24.11): a grid of the tray icons kept off the
    /// taskbar, as in Windows.
    Overflow,
}

/// Что делает строка окна.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Layout(Layout),
    LanguageSettings,
    NetworkSettings,
    ClockSettings,
    /// Громкость (0..=100) — щелчком по ползунку.
    Volume(u8),
    /// Выключить звук или вернуть прежний.
    Mute,
    /// «Параметры» (шестерня быстрых настроек).
    Settings,
    /// «Очистить» историю уведомлений.
    ClearNotes,
    /// An icon in the chevron's popup — what a click on it on the taskbar
    /// does.
    Item(super::panel::TrayItem),
    /// Wi-Fi (03.12): the switch of «Доступные сети» and of the quick tile.
    WifiSwitch,
    /// A network of the list (number in the drawn list): open or fold it.
    WifiNet(u8),
    /// «Подключиться», and «Далее» under the password.
    WifiConnect,
    /// «Отмена» under the password.
    WifiCancel,
    /// «Отключиться».
    WifiDisconnect,
    /// «Подключаться автоматически».
    WifiAuto,
    /// The password field.
    WifiField,
    /// «Забыть» of a saved network.
    WifiForget,
    /// «Свойства» of the connection — «Параметры», Wi-Fi properties.
    WifiProps,
    /// «Обновить»: look for networks again.
    WifiRescan,
}

impl Action {
    /// Done inside the popup, which stays open (03.12).
    #[must_use]
    pub const fn stays(self) -> bool {
        matches!(
            self,
            Action::WifiSwitch
                | Action::WifiNet(_)
                | Action::WifiConnect
                | Action::WifiCancel
                | Action::WifiDisconnect
                | Action::WifiAuto
                | Action::WifiField
                | Action::WifiForget
                | Action::WifiRescan
        )
    }
}

/// Cell of the chevron's popup (points at scale 1) and columns at most.
const CELL_SIDE: u32 = 40;
const CELL_COLUMNS: u32 = 4;

/// Открытое окно трея.
pub struct TrayPop {
    pub kind: Kind,
    pub rect: Rect,
    surface: Surface,
    /// Строки и кнопки в координатах экрана.
    rows: Vec<(Rect, Action)>,
    /// Дорожка ползунка громкости в координатах экрана: щелчок — значение по x.
    slider: Option<Rect>,
    /// «Доступные сети» (03.12): what is open and typed there.
    wifi: WifiPart,
    /// The main monitor's place: the Wi-Fi popup grows and shrinks inside it.
    area: Rect,
}

/// The Wi-Fi part of «Доступные сети» (03.12): the list as drawn, the open
/// network, the password being typed. Lives as long as the popup.
#[derive(Default)]
struct WifiPart {
    /// Networks as drawn: actions name them by number.
    nets: Vec<crate::wifi::NetworkView>,
    /// The open (expanded) network.
    open: Option<String>,
    /// The password field is shown under the open network and takes keys.
    asking: bool,
    password: String,
    /// «Подключаться автоматически» of the open network.
    auto: bool,
    /// The network joined from here, until it connects or fails; when it was
    /// asked and whether the snapshot has shown it joining since.
    asked: Option<String>,
    asked_at: u64,
    seen_joining: bool,
    /// Why joining a network failed: its name and the words.
    error: Option<(String, String)>,
    /// First network shown (the wheel scrolls the list) and how many fit.
    first: usize,
    room: usize,
}

/// Height of a network row of «Доступные сети», points.
const NET_ROW: u32 = 52;
/// Width of «Доступные сети».
const NET_W: u32 = 360;
/// A WPA password: up to 63 characters.
const KEY_LIMIT: usize = 63;

impl WifiPart {
    /// Take the list again; settle a join asked from here.
    fn reload(&mut self) {
        self.nets = crate::wifi::available();
        if let Some(ssid) = self.asked.clone() {
            let connected = self.nets.iter().any(|n| n.connected && n.ssid == ssid);
            let joining = crate::wifi::joining_ssid().as_deref() == Some(ssid.as_str());
            // The join is a command to the Wi-Fi task: the snapshot shows it
            // a few ms later. Failed — once it was seen joining and is not
            // any more, or when nothing came of it for seconds.
            let waited = crate::time::uptime_ms().saturating_sub(self.asked_at);
            let gave_up = waited > 90_000 || (waited > 4_000 && crate::wifi::last_error().is_some());
            if joining {
                self.seen_joining = true;
            }
            if connected {
                self.asked = None;
                self.error = None;
            } else if !joining && (self.seen_joining || gave_up) {
                // It failed: the words under the network, and a secured one
                // asks for the key again (as Windows after a wrong one).
                let text = crate::wifi::last_error().unwrap_or_else(|| String::from("Не удалось подключиться к этой сети"));
                crate::kprintln!("  desktop     : wi-fi flyout: '{ssid}' failed: {text}");
                let secured = self.nets.iter().find(|n| n.ssid == ssid).is_none_or(|n| n.secured);
                self.asked = None;
                self.open = Some(ssid.clone());
                self.asking = secured;
                self.password.clear();
                self.error = Some((ssid, text));
            }
        }
        // The open network went out of range: fold it.
        if self.open.as_ref().is_some_and(|open| !self.nets.iter().any(|n| n.ssid == *open)) {
            self.open = None;
            self.asking = false;
        }
    }

    fn open_index(&self) -> Option<usize> {
        let open = self.open.as_ref()?;
        self.nets.iter().position(|n| n.ssid == *open)
    }

    /// Being joined: asked from here, or joining by itself.
    fn busy(&self, ssid: &str) -> bool {
        self.asked.as_deref() == Some(ssid) || crate::wifi::joining_ssid().as_deref() == Some(ssid)
    }

    fn error_of(&self, ssid: &str) -> Option<&str> {
        self.error.as_ref().filter(|(name, _)| name == ssid).map(|(_, text)| text.as_str())
    }

    /// Extra height under the open network, points.
    fn extra(&self) -> u32 {
        let Some(index) = self.open_index() else { return 0 };
        let net = &self.nets[index];
        if self.busy(&net.ssid) {
            return 0;
        }
        let error = if self.error_of(&net.ssid).is_some() { 22 } else { 0 };
        if net.connected {
            44
        } else if self.asking {
            18 + 4 + 34 + error + 10 + 32 + 10
        } else if !net.supported {
            26
        } else {
            30 + error + 6 + 32 + 10
        }
    }

    /// Height of the whole popup at scale 1, fitting into `max_h`; sets how
    /// many networks fit and keeps the open one in view.
    fn height(&mut self, max_h: u32, wired: bool) -> u32 {
        let fixed = PAD + 32 + 8 + if wired { 52 + 8 } else { 0 } + 8 + 1 + 44 + 4;
        let body = if !crate::wifi::enabled() || self.nets.is_empty() {
            self.room = 0;
            52
        } else {
            let extra = self.extra();
            let free = max_h.saturating_sub(fixed + extra);
            self.room = ((free / NET_ROW) as usize).clamp(1, self.nets.len());
            let most = self.nets.len() - self.room;
            if let Some(open) = self.open_index() {
                if open < self.first {
                    self.first = open;
                } else if open >= self.first + self.room {
                    self.first = open + 1 - self.room;
                }
            }
            self.first = self.first.min(most);
            self.room as u32 * NET_ROW + extra
        };
        fixed + body
    }
}

/// A wired card carries the network beside the Wi-Fi adapter (its card in
/// «Доступные сети» above the list).
fn wired_carries() -> bool {
    crate::net::has_address() && !crate::net::on_wifi()
}

/// Tallest «Доступные сети» on this monitor, scale-1 points.
fn wifi_max_h(area: Rect, scale: mini_ui::Scale) -> u32 {
    (area.h * 100 / scale.pct().max(1)).saturating_sub(140).clamp(240, 640)
}

const PAD: u32 = 16;
/// Ячейка календаря (ширина 340 по макету).
const CELL: u32 = 44;
const CELL_H: u32 = 34;

const MONTHS: [&str; 12] = [
    "января", "февраля", "марта", "апреля", "мая", "июня", "июля", "августа", "сентября", "октября", "ноября", "декабря",
];
const WEEKDAYS: [&str; 7] = ["понедельник", "вторник", "среда", "четверг", "пятница", "суббота", "воскресенье"];
const SHORT: [&str; 7] = ["Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс"];

/// День недели, 0 — понедельник (1970-01-01 — четверг).
fn weekday(year: i32, month: u8, day: u8) -> usize {
    let days = calendar::days_from_civil(i64::from(year), month, day);
    (days + 3).rem_euclid(7) as usize
}

/// Дней в месяце.
fn month_days(year: i32, month: u8) -> u8 {
    let (next_year, next_month) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    (calendar::days_from_civil(i64::from(next_year), next_month, 1) - calendar::days_from_civil(i64::from(year), month, 1))
        as u8
}

impl TrayPop {
    /// Открыть окно `kind` над значком трея `anchor` (экран); `area` — место
    /// основного монитора на столе, `panel_top` — верх панели задач.
    #[must_use]
    pub fn new(kind: Kind, anchor: Rect, area: Rect, panel_top: i32, scale: mini_ui::Scale) -> Option<Self> {
        let ctx = Ctx::scaled(scale);
        let px = |value: u32| value * scale;
        let mut wifi = WifiPart::default();
        let (w, h) = match kind {
            // «Доступные сети» (03.12): the height follows the list.
            Kind::Network if crate::wifi::has_adapter() => {
                wifi.reload();
                (px(NET_W), px(wifi.height(wifi_max_h(area, scale), wired_carries())))
            }
            Kind::Layout => (px(180), px(PAD + 24 + 32 * 2 + 9 + 32 + 12)),
            Kind::Volume => (px(300), px(PAD + 28 + 8 + 36 + 22 + PAD)),
            Kind::Quick => {
                // Уведомлений — до трёх строк по 44, иначе одна «нет новых».
                let notes = super::toast::notes().len().clamp(1, 3) as u32;
                (px(360), px(PAD + 28 + notes * 44 + 12 + 28 + 64 * 2 + 8 + 12 + 36 * 2 + 12 + 40 + 8))
            }
            Kind::Network => (px(320), px(PAD + 28 + 8 + 52 + 16 + 32 + PAD)),
            Kind::Calendar => (px(CELL * 7 + PAD * 2), px(PAD + 28 + 18 + 12 + 24 + CELL_H * 6 + 8 + 32 + 12)),
            Kind::Overflow => {
                let count = super::panel::hidden_tray().len().max(1) as u32;
                let columns = count.min(CELL_COLUMNS);
                let rows = count.div_ceil(CELL_COLUMNS);
                (px(CELL_SIDE * columns + 8 * 2), px(CELL_SIDE * rows + 8 * 2))
            }
        };
        // Нижний предел не выше верхнего: на узком экране `clamp` иначе паникует.
        let low = area.x + px(12) as i32;
        let high = (area.right() - w as i32 - px(12) as i32).max(low);
        let x = (anchor.x + anchor.w as i32 / 2 - w as i32 / 2).clamp(low, high);
        let y = panel_top - px(12) as i32 - h as i32;
        let p = ctx.palette;
        let fill = p.tb1.over(p.tb2.color);
        let surface = Surface::new(w, h, fill)?;
        let mut pop = Self { kind, rect: Rect::new(x, y, w, h), surface, rows: Vec::new(), slider: None, wifi, area };
        pop.redraw(scale);
        Some(pop)
    }

    /// Is this «Доступные сети» with the Wi-Fi list.
    fn wifi_list(&self) -> bool {
        self.kind == Kind::Network && crate::wifi::has_adapter()
    }

    /// A join asked from here is not settled yet: the desktop redraws the
    /// popup every tick until it connects or fails (03.12).
    #[must_use]
    pub fn waiting(&self) -> bool {
        self.wifi_list() && self.wifi.asked.is_some()
    }

    /// The password field has the keys (03.12).
    #[must_use]
    pub fn typing(&self) -> bool {
        self.wifi_list() && self.wifi.asking
    }

    /// A key while [`Self::typing`]: the password, Enter — «Далее», Esc —
    /// «Отмена». `true` — the popup changed.
    pub fn key(&mut self, code: crate::input::KeyCode, ch: Option<char>) -> bool {
        use crate::input::KeyCode;
        match code {
            KeyCode::Enter => self.act(Action::WifiConnect),
            KeyCode::Escape => self.act(Action::WifiCancel),
            KeyCode::Backspace => {
                self.wifi.password.pop();
                true
            }
            _ => match ch {
                Some(ch) if !ch.is_control() && self.wifi.password.chars().count() < KEY_LIMIT => {
                    self.wifi.password.push(ch);
                    true
                }
                _ => false,
            },
        }
    }

    /// The wheel over the popup: the network list scrolls. `true` — moved.
    pub fn wheel(&mut self, clicks: i32) -> bool {
        if !self.wifi_list() || self.wifi.room == 0 {
            return false;
        }
        let most = self.wifi.nets.len().saturating_sub(self.wifi.room);
        let before = self.wifi.first;
        // Positive — away from you: the list goes up, to its start.
        self.wifi.first = if clicks > 0 { before.saturating_sub(clicks as usize) } else { (before + clicks.unsigned_abs() as usize).min(most) };
        // A scrolled-away open network folds (its place is gone).
        if self.wifi.first != before {
            if let Some(open) = self.wifi.open_index() {
                if open < self.wifi.first || open >= self.wifi.first + self.wifi.room {
                    self.wifi.open = None;
                    self.wifi.asking = false;
                }
            }
        }
        self.wifi.first != before
    }

    /// Do a Wi-Fi action of the popup (03.12). `true` — done here, the popup
    /// stays open and is redrawn by the caller.
    pub fn act(&mut self, action: Action) -> bool {
        let part = &mut self.wifi;
        let net = part.open_index().map(|index| part.nets[index].clone());
        match action {
            Action::WifiSwitch => {
                let on = !crate::wifi::enabled();
                crate::wifi::set_enabled(on);
                crate::kprintln!("  desktop     : wi-fi switched {} from the tray", if on { "on" } else { "off" });
            }
            Action::WifiNet(index) => {
                let Some(net) = part.nets.get(usize::from(index)) else { return true };
                if part.open.as_deref() == Some(net.ssid.as_str()) {
                    part.open = None;
                } else {
                    part.open = Some(net.ssid.clone());
                    // Windows ticks «Подключаться автоматически» for a new
                    // network; a saved one shows its own choice.
                    part.auto = if net.known { net.auto } else { true };
                    crate::kprintln!("  desktop     : wi-fi flyout: '{}' opened", net.ssid);
                }
                part.asking = false;
                part.password.clear();
                part.error = None;
            }
            Action::WifiAuto => part.auto = !part.auto,
            Action::WifiField => {}
            Action::WifiCancel => {
                part.asking = false;
                part.password.clear();
                part.error = None;
            }
            Action::WifiConnect => {
                let Some(net) = net else { return true };
                if net.secured && !net.known && !part.asking {
                    // A new secured network: ask for its key first.
                    part.asking = true;
                    part.password.clear();
                    part.error = None;
                    crate::kprintln!("  desktop     : wi-fi flyout: key asked for '{}'", net.ssid);
                    return true;
                }
                if part.asking && part.password.chars().count() < 8 {
                    part.error = Some((net.ssid.clone(), String::from("Ключ безопасности — не короче 8 знаков")));
                    return true;
                }
                let password = part.asking.then(|| core::mem::take(&mut part.password));
                match crate::wifi::connect_with(&net.ssid, password.as_deref(), part.auto) {
                    Ok(()) => {
                        crate::kprintln!("  desktop     : wi-fi flyout: joining '{}' (auto {})", net.ssid, u8::from(part.auto));
                        part.asked = Some(net.ssid.clone());
                        part.asked_at = crate::time::uptime_ms();
                        part.seen_joining = false;
                        part.asking = false;
                        part.error = None;
                    }
                    Err(err) => part.error = Some((net.ssid.clone(), String::from(err))),
                }
            }
            Action::WifiDisconnect => {
                crate::wifi::disconnect();
                crate::wifi::bump();
                crate::kprintln!("  desktop     : wi-fi flyout: disconnect");
            }
            Action::WifiForget => {
                if let Some(net) = net {
                    crate::wifi::forget(&net.ssid);
                    part.open = None;
                    part.asking = false;
                }
            }
            Action::WifiRescan => {
                crate::wifi::rescan();
                crate::kprintln!("  desktop     : wi-fi flyout: rescan");
            }
            _ => return false,
        }
        true
    }

    /// The Wi-Fi spots with names (`wifi:net:<ssid>`, `wifi:connect`, …) —
    /// the bench aims at them by name, not by number.
    fn spot_name(&self, action: Action) -> Option<String> {
        let name = match action {
            Action::WifiSwitch => "switch",
            Action::WifiNet(index) => return self.wifi.nets.get(usize::from(index)).map(|n| alloc::format!("wifi:net:{}", n.ssid)),
            Action::WifiConnect => "connect",
            Action::WifiCancel => "cancel",
            Action::WifiDisconnect => "disconnect",
            Action::WifiAuto => "auto",
            Action::WifiField => "field",
            Action::WifiForget => "forget",
            Action::WifiProps => "props",
            Action::WifiRescan => "rescan",
            Action::NetworkSettings if self.wifi_list() => "settings",
            _ => return None,
        };
        Some(alloc::format!("wifi:{name}"))
    }

    #[must_use]
    pub const fn surface(&self) -> &Surface {
        &self.surface
    }

    /// Строка под точкой экрана.
    #[must_use]
    pub fn hit(&self, x: i32, y: i32) -> Option<Action> {
        if let Some(track) = self.slider {
            // Ползунок ловит щелчок с запасом по высоте: дорожка в 4 точки.
            let zone = Rect::new(track.x - 8, track.y - 12, track.w + 16, track.h + 24);
            if zone.contains(x, y) {
                let value = ((x - track.x).clamp(0, track.w as i32) * 100 / track.w.max(1) as i32) as u8;
                return Some(Action::Volume(value));
            }
        }
        self.rows.iter().find(|(rect, _)| rect.contains(x, y)).map(|(_, action)| *action)
    }

    /// Rows and cells as `traypop:<n> at X,Y WxH` (24.11, for the bench).
    #[must_use]
    pub fn spots(&self) -> Vec<String> {
        let mut out: Vec<String> =
            self.rows.iter().enumerate().map(|(n, (rect, _))| alloc::format!("traypop:{n} at {},{} {}x{}", rect.x, rect.y, rect.w, rect.h)).collect();
        for (rect, action) in &self.rows {
            if let Some(name) = self.spot_name(*action) {
                out.push(alloc::format!("{name} at {},{} {}x{}", rect.x, rect.y, rect.w, rect.h));
            }
        }
        out
    }

    /// Громкость под точкой `x` экрана — для ползунка, который тянут.
    #[must_use]
    pub fn volume_at(&self, x: i32) -> Option<u8> {
        let track = self.slider?;
        Some(((x - track.x).clamp(0, track.w as i32) * 100 / track.w.max(1) as i32) as u8)
    }

    /// Перерисовать с текущими значениями (громкость сменилась).
    pub fn refresh(&mut self, scale: mini_ui::Scale) {
        self.redraw(scale);
    }

    fn redraw(&mut self, scale: mini_ui::Scale) {
        let ctx = Ctx::scaled(scale);
        let p = ctx.palette;
        let px = |value: u32| value * scale;
        let fill = p.tb1.over(p.tb2.color);
        let ctx = ctx.on(fill);
        // «Доступные сети» (03.12) grows and shrinks with the list: the edge
        // at the taskbar stays where it is.
        if self.wifi_list() {
            self.wifi.reload();
            let h = px(self.wifi.height(wifi_max_h(self.area, scale), wired_carries()));
            if h != self.surface.height() {
                if let Some(surface) = Surface::new(self.rect.w, h, fill) {
                    let keep_bottom = self.rect.y + self.rect.h as i32 / 2 > self.area.y + self.area.h as i32 / 2;
                    if keep_bottom {
                        self.rect.y = self.rect.bottom() - h as i32;
                    }
                    self.rect.h = h;
                    self.surface = surface;
                }
            }
        }
        let bounds = self.surface.bounds();
        self.surface.fill(bounds, fill);
        draw::rounded_stroke(&mut self.surface, bounds, px(theme::R_WINDOW), p.line3.color, p.line3.alpha);
        let (ox, oy) = (self.rect.x, self.rect.y);
        let mut rows = Vec::new();
        let mut slider = None;
        let s = &mut self.surface;
        let left = px(PAD) as i32;
        let inner_w = bounds.w - px(PAD * 2);
        match self.kind {
            Kind::Overflow => {
                // Each icon as on the taskbar, in a cell that lights up
                // under the pointer like the panel's buttons (clip of 24.11).
                let items = super::panel::hidden_tray();
                let cell = px(CELL_SIDE);
                let glyph = px(18);
                for (n, item) in items.iter().enumerate() {
                    let (col, row) = (n as u32 % CELL_COLUMNS, n as u32 / CELL_COLUMNS);
                    let rect = Rect::new(px(8) as i32 + (col * cell) as i32, px(8) as i32 + (row * cell) as i32, cell, cell);
                    let (gx, gy) = (rect.x + (cell as i32 - glyph as i32) / 2, rect.y + (cell as i32 - glyph as i32) / 2);
                    match item {
                        super::panel::TrayItem::Network => {
                            let ink = if crate::net::has_address() { p.ink } else { p.ink3 };
                            glyphicon::draw(s, Icon::Network, gx, gy, glyph, ink, 255);
                        }
                        super::panel::TrayItem::Volume => {
                            let quiet = !crate::sound::present() || crate::sound::volume() == 0;
                            let ink = if crate::sound::present() { p.ink } else { p.ink3 };
                            iconset::draw(s, if quiet { Fi::VolumeOff } else { Fi::Volume }, gx, gy, glyph, ink, 255);
                        }
                        super::panel::TrayItem::Layout => {
                            let tag = match crate::input::keymap::layout() {
                                Layout::Ru => "РУС",
                                Layout::Us => "ENG",
                            };
                            paint::text_centered(ctx, s, Role::Caption, rect, tag, p.ink);
                        }
                        super::panel::TrayItem::Recording => {
                            let dot = px(12);
                            let spot = Rect::new(rect.x + (cell as i32 - dot as i32) / 2, rect.y + (cell as i32 - dot as i32) / 2, dot, dot);
                            draw::rounded(s, spot, dot / 2, p.bad, 255);
                        }
                        _ => {}
                    }
                    rows.push((rect.translate(ox, oy), Action::Item(*item)));
                }
            }
            Kind::Volume => {
                let mut y = px(PAD) as i32;
                let head = Rect::new(left, y, inner_w, px(28));
                paint::text(ctx, s, Role::Title, left, paint::baseline(ctx, Role::Title, head), "Звук", p.ink);
                y += px(28 + 8) as i32;
                let row = Rect::new(left, y, inner_w, px(36));
                let present = crate::sound::present();
                let track = volume_row(ctx, s, row, crate::sound::volume(), present, Fi::Volume);
                if present {
                    slider = Some(track.translate(ox, oy));
                    rows.push((Rect::new(row.x, row.y, px(24), row.h).translate(ox, oy), Action::Mute));
                }
                let note = if present { "Динамики (встроенные)" } else { "Звуковой карты нет" };
                paint::text(ctx, s, Role::Caption, left + px(32) as i32, row.bottom() + px(2) as i32, note, p.ink4);
            }
            Kind::Quick => {
                let mut y = px(PAD) as i32;
                // Уведомления — сверху: колокол открывает их вместе с
                // быстрыми настройками.
                let head = Rect::new(left, y, inner_w, px(28));
                paint::text(ctx, s, Role::Title, left, paint::baseline(ctx, Role::Title, head), "Уведомления", p.ink);
                y += px(28) as i32;
                let notes = super::toast::notes();
                if notes.is_empty() {
                    let empty = Rect::new(left, y, inner_w, px(44));
                    paint::text(ctx, s, Role::Body, left, paint::baseline(ctx, Role::Body, empty), "Нет новых уведомлений", p.ink4);
                    y += px(44) as i32;
                } else {
                    // «Очистить» — справа от заголовка.
                    let label = "Очистить";
                    let cw = ctx.face(Role::Caption).width(label) + px(12);
                    let clear = Rect::new(bounds.right() - px(PAD) as i32 - cw as i32, px(PAD) as i32, cw, px(28));
                    paint::text_right(ctx, s, Role::Caption, clear.right(), paint::baseline(ctx, Role::Caption, clear), label, p.acc_ink);
                    rows.push((clear.translate(ox, oy), Action::ClearNotes));
                    for note in notes.iter().take(3) {
                        let row = Rect::new(left, y, inner_w, px(44));
                        iconset::draw(s, Fi::Bell, left, row.y + px(4) as i32, px(16), p.ink3, 255);
                        let tx = left + px(26) as i32;
                        let room = (row.right() - tx).max(0) as u32;
                        paint::text_clipped(ctx, s, Role::Body, tx, row.y + px(2) as i32, room.saturating_sub(px(80)), &note.title, p.ink);
                        paint::text_right(ctx, s, Role::Caption, row.right(), row.y + px(4) as i32, &super::toast::ago(note.at_ms), p.ink4);
                        paint::text_clipped(ctx, s, Role::Caption, tx, row.y + px(22) as i32, room, &note.text, p.ink3);
                        y += px(44) as i32;
                    }
                }
                y += px(12) as i32;
                draw::hline(s, left, y - px(6) as i32, inner_w, p.line2.color, p.line2.alpha);
                let head = Rect::new(left, y, inner_w, px(28));
                paint::text(ctx, s, Role::Strong, left, paint::baseline(ctx, Role::Strong, head), "Быстрые настройки", p.ink2);
                y += px(28) as i32;
                // Плитки 3×2 по 64: у машины нет ни одной из этих служб —
                // все серые (правило дома).
                let tiles = [
                    (Fi::Wifi, "Wi-Fi"),
                    (Fi::Bluetooth, "Bluetooth"),
                    (Fi::DoNotDisturb, "Не беспокоить"),
                    (Fi::NightLight, "Ночной свет"),
                    (Fi::Airplane, "В самолёте"),
                    (Fi::BatterySaver, "Экономия"),
                ];
                let gap = px(8);
                let tile_w = (inner_w - gap * 2) / 3;
                for (index, (icon, label)) in tiles.iter().enumerate() {
                    let tile = Rect::new(left + ((index as u32 % 3) * (tile_w + gap)) as i32, y + ((index as u32 / 3) * (px(64) + gap)) as i32, tile_w, px(64));
                    // Wi-Fi is real when there is an adapter (03.12): the
                    // accent tile switches it, the network's name under it.
                    if index == 0 && crate::wifi::has_adapter() {
                        let on = crate::wifi::enabled();
                        let (back, ink) = if on { (p.acc, Color::rgb(0xFF, 0xFF, 0xFF)) } else { (p.btn.over(fill), p.ink2) };
                        draw::rounded(s, tile, px(6), back, 255);
                        if !on {
                            draw::rounded_stroke(s, tile, px(6), p.btnline.color, p.btnline.alpha);
                        }
                        let look = super::wifiart::Look::of(crate::wifi::tray());
                        super::wifiart::draw(s, tile.x + px(8) as i32, tile.y + px(8) as i32, px(22), look, ink);
                        let name = crate::wifi::connected().unwrap_or_else(|| String::from(*label));
                        paint::text_clipped(ctx.on(back), s, Role::Label, tile.x + px(10) as i32, tile.bottom() - px(24) as i32, tile.w - px(14), &name, ink);
                        rows.push((tile.translate(ox, oy), Action::WifiSwitch));
                        continue;
                    }
                    draw::rounded(s, tile, px(6), p.btn.over(fill), 255);
                    draw::rounded_stroke(s, tile, px(6), p.btnline.color, p.btnline.alpha);
                    let g = px(18);
                    iconset::draw(s, *icon, tile.x + px(10) as i32, tile.y + px(10) as i32, g, p.ink5, 255);
                    paint::text_clipped(ctx, s, Role::Label, tile.x + px(10) as i32, tile.bottom() - px(24) as i32, tile.w - px(14), label, p.ink5);
                }
                y += (px(64) * 2 + gap + px(12)) as i32;
                // Яркость — серой (нет драйвера подсветки), звук — настоящий.
                let row = Rect::new(left, y, inner_w, px(36));
                volume_row(ctx, s, row, 70, false, Fi::Brightness);
                y += px(36) as i32;
                let row = Rect::new(left, y, inner_w, px(36));
                let present = crate::sound::present();
                let track = volume_row(ctx, s, row, crate::sound::volume(), present, Fi::Volume);
                if present {
                    slider = Some(track.translate(ox, oy));
                }
                y += px(36 + 12) as i32;
                draw::hline(s, left, y - px(6) as i32, inner_w, p.line2.color, p.line2.alpha);
                // Нижняя строка: питание и шестерня «Параметров».
                let bottom = Rect::new(left, y, inner_w, px(40));
                let g = px(18);
                iconset::draw(s, Fi::Battery, left, bottom.y + (bottom.h as i32 - g as i32) / 2, g, p.ink5, 255);
                // Показания — от драйвера платформы (`crate::battery`, 03.11);
                // их нет — честное «батареи нет».
                let power = match crate::battery::get() {
                    Some(state) => {
                        let how = if state.charging {
                            " · заряжается"
                        } else if state.charger {
                            " · от сети"
                        } else {
                            ""
                        };
                        let heat = state
                            .tenth_celsius
                            .map_or_else(alloc::string::String::new, |t| alloc::format!(" · {} °C", (t + 5).div_euclid(10)));
                        alloc::format!("Батарея {} %{how}{heat}", state.percent)
                    }
                    None => alloc::string::String::from("Питание от сети · батареи нет"),
                };
                paint::text(ctx, s, Role::Caption, left + px(28) as i32, paint::baseline(ctx, Role::Caption, bottom), &power, p.ink4);
                let gear = Rect::new(bottom.right() - px(32) as i32, bottom.y + px(4) as i32, px(32), px(32));
                glyphicon::draw(s, Icon::Settings, gear.x + px(7) as i32, gear.y + px(7) as i32, px(18), p.ink2, 255);
                rows.push((gear.translate(ox, oy), Action::Settings));
            }
            Kind::Layout => {
                let mut y = px(PAD) as i32 - px(4) as i32;
                paint::text(ctx, s, Role::Caption, left, y + px(4) as i32, "Раскладка", p.ink4);
                y += px(24) as i32;
                let current = crate::input::keymap::layout();
                for (layout, name, tag) in [(Layout::Ru, "Русский", "РУС"), (Layout::Us, "Английский", "ENG")] {
                    let row = Rect::new(px(8) as i32, y, bounds.w - px(16), px(32));
                    if layout == current {
                        draw::rounded(s, row, px(theme::R_ROW), p.btnhov.over(fill), 255);
                    }
                    paint::text(ctx, s, Role::Body, left + px(8) as i32, paint::baseline(ctx, Role::Body, row), name, p.ink);
                    paint::text_right(ctx, s, Role::Caption, row.right() - px(10) as i32, paint::baseline(ctx, Role::Caption, row), tag, p.ink4);
                    rows.push((row.translate(ox, oy), Action::Layout(layout)));
                    y += px(32) as i32;
                }
                draw::hline(s, left, y + px(4) as i32, inner_w, p.line2.color, p.line2.alpha);
                y += px(9) as i32;
                let row = Rect::new(px(8) as i32, y, bounds.w - px(16), px(32));
                paint::text(ctx, s, Role::Body, left, paint::baseline(ctx, Role::Body, row), "Параметры языка", p.ink3);
                rows.push((row.translate(ox, oy), Action::LanguageSettings));
            }
            Kind::Network if crate::wifi::has_adapter() => {
                wifi_list(ctx, s, &self.wifi, (ox, oy), &mut rows);
            }
            Kind::Network => {
                let mut y = px(PAD) as i32;
                let head = Rect::new(left, y, inner_w, px(28));
                paint::text(ctx, s, Role::Title, left, paint::baseline(ctx, Role::Title, head), "Сеть", p.ink);
                y += px(28 + 8) as i32;
                let status = crate::net::status();
                let (title, note, up) = match &status {
                    None => ("Сетевой карты нет", String::from("Подключиться нечем"), false),
                    Some(status) if status.address.is_unspecified() => {
                        ("Проводное подключение", String::from("Адрес не получен — кабель или DHCP"), false)
                    }
                    Some(status) => ("Проводное подключение", alloc::format!("Подключено, адрес {}", status.address), true),
                };
                let card = Rect::new(px(8) as i32, y, bounds.w - px(16), px(52));
                if up {
                    draw::rounded(s, card, px(theme::R_ROW), p.sel1.over(fill), 255);
                }
                let glyph = px(18);
                glyphicon::draw(s, Icon::Display, left, card.y + (card.h as i32 - glyph as i32) / 2, glyph, if up { p.ink } else { p.ink4 }, 255);
                let tx = left + px(30) as i32;
                let room = (card.right() - tx - px(8) as i32).max(0) as u32;
                paint::text_clipped(ctx, s, Role::Body, tx, card.y + px(8) as i32, room, title, p.ink);
                paint::text_clipped(ctx, s, Role::Caption, tx, card.y + px(28) as i32, room, &note, p.ink3);
                y += px(52 + 16) as i32;
                let label = "Параметры сети";
                let bw = ctx.face(Role::Body).width(label) + px(28);
                let button = Rect::new(bounds.right() - px(PAD) as i32 - bw as i32, y, bw, px(32));
                draw::rounded(s, button, px(theme::R_ROW), p.btn.over(fill), 255);
                draw::rounded_stroke(s, button, px(theme::R_ROW), p.btnline.color, p.btnline.alpha);
                paint::text_centered(ctx.on(p.btn.over(fill)), s, Role::Body, button, label, p.ink);
                rows.push((button.translate(ox, oy), Action::NetworkSettings));
            }
            Kind::Calendar => {
                let mut y = px(PAD) as i32;
                let Some(now) = crate::time::now_local() else {
                    paint::text(ctx, s, Role::Body, left, y, "Дата неизвестна: прошивка не дала часов", p.ink3);
                    self.rows = rows;
                    return;
                };
                let head = Rect::new(left, y, inner_w, px(28));
                let title = alloc::format!("{} {} {} г.", now.day, MONTHS[usize::from(now.month.max(1) - 1) % 12], now.year);
                paint::text(ctx, s, Role::Title, left, paint::baseline(ctx, Role::Title, head), &title, p.ink);
                y += px(28) as i32;
                let today = weekday(now.year, now.month, now.day);
                paint::text(ctx, s, Role::Caption, left, y, WEEKDAYS[today], p.ink4);
                y += px(18 + 12) as i32;
                for (index, name) in SHORT.iter().enumerate() {
                    let cell = Rect::new(left + (index as u32 * px(CELL)) as i32, y, px(CELL), px(24));
                    paint::text_centered(ctx, s, Role::Caption, cell, name, p.ink4);
                }
                y += px(24) as i32;
                // Сетка с понедельника недели, где первое число.
                let first = weekday(now.year, now.month, 1);
                let days = month_days(now.year, now.month);
                let (prev_year, prev_month) = if now.month == 1 { (now.year - 1, 12) } else { (now.year, now.month - 1) };
                let prev_days = month_days(prev_year, prev_month);
                for slot in 0..42u32 {
                    let (col, row) = (slot % 7, slot / 7);
                    let cell = Rect::new(left + (col * px(CELL)) as i32, y + (row * px(CELL_H)) as i32, px(CELL), px(CELL_H));
                    let number = slot as i32 - first as i32 + 1;
                    let (label, ink, is_today) = if number < 1 {
                        (i32::from(prev_days) + number, p.ink6, false)
                    } else if number > i32::from(days) {
                        (number - i32::from(days), p.ink6, false)
                    } else {
                        (number, p.ink2, number == i32::from(now.day))
                    };
                    let text = alloc::format!("{label}");
                    if is_today {
                        let side = px(30);
                        let circle = Rect::new(cell.x + (cell.w as i32 - side as i32) / 2, cell.y + (cell.h as i32 - side as i32) / 2, side, side);
                        draw::rounded(s, circle, side / 2, p.acc, 255);
                        paint::text_centered(ctx.on(p.acc), s, Role::Label, cell, &text, Color::rgb(0xFF, 0xFF, 0xFF));
                    } else {
                        paint::text_centered(ctx, s, Role::Body, cell, &text, ink);
                    }
                }
                y += px(CELL_H * 6 + 8) as i32;
                let row = Rect::new(px(8) as i32, y, bounds.w - px(16), px(32));
                paint::text(ctx, s, Role::Body, left, paint::baseline(ctx, Role::Body, row), "Дата и время", p.ink3);
                rows.push((row.translate(ox, oy), Action::ClockSettings));
            }
        }
        self.rows = rows;
        self.slider = slider;
    }
}

/// «Доступные сети» with a Wi-Fi adapter (03.12, the flyout of Windows 11 in
/// our style): «Wi-Fi» and its switch; the wired card when a cable carries
/// the network; the networks, the connected one first, with bars and a lock;
/// the open one with «Подключаться автоматически» and «Подключиться», the
/// key field with «Далее»/«Отмена», or «Свойства»/«Отключиться»; at the
/// bottom «Параметры сети и Интернета» and «Обновить».
#[allow(clippy::too_many_lines)]
fn wifi_list(ctx: Ctx, s: &mut Surface, part: &WifiPart, (ox, oy): (i32, i32), rows: &mut Vec<(Rect, Action)>) {
    let p = ctx.palette;
    let px = |value: u32| ctx.px(value);
    let fill = p.tb1.over(p.tb2.color);
    let bounds = s.bounds();
    let left = px(PAD) as i32;
    let inner_w = bounds.w - px(PAD * 2);
    let mut push = |rect: Rect, action: Action| rows.push((rect.translate(ox, oy), action));
    let body = ctx.face(Role::Body);

    // ── «Wi-Fi» and its switch ───────────────────────────────────────────
    let mut y = px(PAD) as i32;
    let head = Rect::new(left, y, inner_w, px(32));
    paint::text(ctx, s, Role::Title, left, paint::baseline(ctx, Role::Title, head), "Wi-Fi", p.ink);
    let on = crate::wifi::enabled();
    let scanning = crate::wifi::state() == crate::wifi::State::Scanning;
    let switch = Rect::new(head.right() - px(40) as i32, head.y + px(6) as i32, px(40), px(20));
    toggle(ctx, s, switch, on);
    let note = if !on {
        "Откл."
    } else if scanning {
        "Поиск сетей…"
    } else {
        "Вкл."
    };
    paint::text_right(ctx, s, Role::Caption, switch.x - px(10) as i32, paint::baseline(ctx, Role::Caption, head), note, p.ink4);
    push(Rect::new(switch.x - px(8) as i32, head.y, switch.w + px(16), head.h), Action::WifiSwitch);
    y += px(32 + 8) as i32;

    // ── The cable carries the network ─────────────────────────────────────
    if wired_carries() {
        let card = Rect::new(px(8) as i32, y, bounds.w - px(16), px(52));
        draw::rounded(s, card, px(theme::R_ROW), p.sel1.over(fill), 255);
        let glyph = px(18);
        glyphicon::draw(s, Icon::Display, left, card.y + (card.h as i32 - glyph as i32) / 2, glyph, p.ink, 255);
        let tx = left + px(30) as i32;
        let room = (card.right() - tx - px(8) as i32).max(0) as u32;
        let note = crate::net::status().map_or_else(|| String::from("Подключено"), |status| alloc::format!("Подключено, адрес {}", status.address));
        let cctx = ctx.on(p.sel1.over(fill));
        paint::text_clipped(cctx, s, Role::Body, tx, card.y + px(8) as i32, room, "Проводное подключение", p.ink);
        paint::text_clipped(cctx, s, Role::Caption, tx, card.y + px(28) as i32, room, &note, p.ink3);
        push(card, Action::NetworkSettings);
        y += px(52 + 8) as i32;
    }

    // ── The networks ──────────────────────────────────────────────────────
    let message = |s: &mut Surface, y: i32, title: &str, note: &str| {
        paint::text_clipped(ctx, s, Role::Body, left, y + px(6) as i32, inner_w, title, p.ink2);
        paint::text_clipped(ctx, s, Role::Caption, left, y + px(28) as i32, inner_w, note, p.ink4);
    };
    if let Some(card) = crate::wifi::pc::pending_card() {
        // 13.12: a card that is there and does not run says so here, not an
        // empty list (the owner's P52 had no Wi-Fi anywhere on the desktop).
        let title = if card.stage.busy() { "Адаптер Wi-Fi запускается" } else { "Wi-Fi не работает" };
        let note = if card.reason.is_empty() { alloc::format!("{}: {}", card.product, card.stage.words()) } else { card.reason.clone() };
        message(s, y, title, note.as_str());
    } else if !on {
        message(s, y, "Wi-Fi выключен", "Включите его, чтобы увидеть сети поблизости");
    } else if part.nets.is_empty() {
        if scanning {
            message(s, y, "Поиск сетей…", "Список появится через несколько секунд");
        } else {
            message(s, y, "Сетей не найдено", "Нажмите «Обновить», чтобы поискать ещё раз");
        }
    } else {
        let has_ip = crate::net::has_address() && crate::net::on_wifi();
        let list_top = y;
        let end = (part.first + part.room).min(part.nets.len());
        for index in part.first..end {
            let net = &part.nets[index];
            let open = part.open.as_deref() == Some(net.ssid.as_str());
            let busy = !net.connected && part.busy(&net.ssid);
            let extra = if open { part.extra() } else { 0 };
            let row = Rect::new(px(8) as i32, y, bounds.w - px(16), px(NET_ROW + extra));
            y = row.bottom();
            let back = if net.connected {
                Some(p.sel1.over(fill))
            } else if open {
                Some(p.btnhov.over(fill))
            } else {
                None
            };
            let row_fill = back.unwrap_or(fill);
            if let Some(back) = back {
                draw::rounded(s, row, px(theme::R_ROW), back, 255);
            }
            let rctx = ctx.on(row_fill);
            let head = Rect::new(row.x, row.y, row.w, px(NET_ROW));
            push(head, Action::WifiNet(index.min(255) as u8));

            // Bars and the lock of a secured network.
            let icon = px(22);
            let (ix, iy) = (row.x + px(12) as i32, head.y + (head.h as i32 - icon as i32) / 2);
            let bars = if net.bars == 0 { 4 } else { net.bars };
            super::wifiart::draw(s, ix, iy, icon, super::wifiart::Look::Bars(bars), p.ink);
            if net.secured {
                let lock = px(11);
                let (lx, ly) = (ix + icon as i32 - lock as i32 + px(3) as i32, iy + icon as i32 - lock as i32 + px(1) as i32);
                draw::circle(s, lx + lock as i32 / 2, ly + lock as i32 / 2, lock / 2 + px(2), row_fill, 255);
                iconset::draw(s, Fi::Lock, lx, ly, lock, p.ink, 255);
            }

            // Name and what it is.
            let tx = row.x + px(48) as i32;
            let right = row.right() - px(12) as i32;
            let room = (right - tx).max(0) as u32;
            paint::text_clipped(rctx, s, Role::Body, tx, head.y + px(8) as i32, room, &net.ssid, p.ink);
            let mut caption = if busy {
                String::from("Подключение…")
            } else if net.connected {
                String::from(if !has_ip {
                    "Подключено, получение адреса…"
                } else if net.secured {
                    "Подключено, защищено"
                } else {
                    "Подключено, открытая сеть"
                })
            } else if !net.supported {
                alloc::format!("Не поддерживается: {}", net.security)
            } else if net.known {
                alloc::format!("Сохранена · {}", net.security)
            } else {
                String::from(net.security)
            };
            if net.five_ghz {
                caption.push_str(" · ");
                caption.push_str(net.band);
            }
            paint::text_clipped(rctx, s, Role::Caption, tx, head.y + px(28) as i32, room, &caption, p.ink3);
            if !open || busy {
                continue;
            }

            // ── The open network ──────────────────────────────────────────
            let width = room;
            let mut cy = head.bottom();
            let error = part.error_of(&net.ssid);
            if net.connected {
                let label = "Отключиться";
                let bw = body.width(label) + px(32);
                let button = Rect::new(right - bw as i32, cy + px(4) as i32, bw, px(32));
                paint::button(rctx, s, button, Weight::Normal, label, false);
                push(button, Action::WifiDisconnect);
                let link = "Свойства";
                let link_rect = Rect::new(tx, button.y, body.width(link) + px(4), px(32));
                paint::text(rctx, s, Role::Body, tx, paint::baseline(rctx, Role::Body, link_rect), link, p.acc_ink);
                push(link_rect, Action::WifiProps);
            } else if part.asking {
                paint::text_clipped(rctx, s, Role::Caption, tx, cy, width, "Введите ключ безопасности сети", p.ink2);
                cy += px(18 + 4) as i32;
                let field = Rect::new(tx, cy, width, px(34));
                let field_fill = rctx.flat(p.btn);
                draw::rounded(s, field, px(theme::R_ROW), field_fill, 255);
                draw::rounded_stroke(s, field, px(theme::R_ROW), p.btnline.color, p.btnline.alpha);
                s.fill(Rect::new(field.x + px(2) as i32, field.bottom() - px(2) as i32, field.w - px(4), px(2)), p.acc);
                // Stars, one a character (no «•» in the font, as in
                // «Параметры»); the tail when they do not fit.
                let star = body.width("*").max(1);
                let fit = (field.w.saturating_sub(px(24)) / star) as usize;
                let shown = "*".repeat(part.password.chars().count().min(fit));
                let fctx = ctx.on(field_fill);
                let text_x = field.x + px(10) as i32;
                paint::text(fctx, s, Role::Body, text_x, paint::baseline(fctx, Role::Body, field), &shown, p.ink);
                let caret_x = text_x + body.width(&shown) as i32 + px(1) as i32;
                mini_ui::caret::draw(s, Rect::new(caret_x, field.y + px(8) as i32, px(1).max(2), field.h - px(16)), p.acc);
                push(field, Action::WifiField);
                cy += px(34) as i32;
                if let Some(error) = error {
                    paint::text_clipped(rctx, s, Role::Caption, tx, cy + px(4) as i32, width, error, p.bad_ink);
                    cy += px(22) as i32;
                }
                cy += px(10) as i32;
                let bw = (width - px(8)) / 2;
                let next = Rect::new(tx, cy, bw, px(32));
                let cancel = Rect::new(tx + (bw + px(8)) as i32, cy, bw, px(32));
                paint::button(rctx, s, next, Weight::Primary, "Далее", false);
                paint::button(rctx, s, cancel, Weight::Normal, "Отмена", false);
                push(next, Action::WifiConnect);
                push(cancel, Action::WifiCancel);
            } else if !net.supported {
                paint::text_clipped(rctx, s, Role::Caption, tx, cy + px(2) as i32, width, "Этот тип защиты пока не поддерживается", p.ink4);
            } else {
                let line = Rect::new(tx, cy, width, px(30));
                check(rctx, s, Rect::new(tx, cy + px(6) as i32, px(18), px(18)), part.auto);
                let label_x = tx + px(26) as i32;
                paint::text_clipped(rctx, s, Role::Body, label_x, paint::baseline(rctx, Role::Body, line), (right - label_x).max(0) as u32, "Подключаться автоматически", p.ink);
                push(line, Action::WifiAuto);
                cy += px(30) as i32;
                if let Some(error) = error {
                    paint::text_clipped(rctx, s, Role::Caption, tx, cy + px(4) as i32, width, error, p.bad_ink);
                    cy += px(22) as i32;
                }
                cy += px(6) as i32;
                let label = "Подключиться";
                let bw = (body.width(label) + px(48)).max(width / 2).min(width);
                let connect = Rect::new(right - bw as i32, cy, bw, px(32));
                paint::button(rctx, s, connect, Weight::Primary, label, false);
                push(connect, Action::WifiConnect);
                if net.known {
                    let label = "Забыть";
                    let fw = body.width(label) + px(32);
                    if tx + fw as i32 + px(8) as i32 <= connect.x {
                        let forget = Rect::new(tx, cy, fw, px(32));
                        paint::button(rctx, s, forget, Weight::Normal, label, false);
                        push(forget, Action::WifiForget);
                    }
                }
            }
        }
        // A thin scroll bar when not every network fits.
        if part.nets.len() > part.room && part.room > 0 {
            let track = (y - list_top).max(0) as u32;
            let thumb = (track * part.room as u32 / part.nets.len() as u32).max(px(16)).min(track);
            let most = (part.nets.len() - part.room) as u32;
            let at = list_top + ((track - thumb) * part.first as u32 / most.max(1)) as i32;
            draw::rounded(s, Rect::new(bounds.right() - px(5) as i32, at, px(3), thumb), px(1), p.line3.color, p.line3.alpha);
        }
    }

    // ── «Параметры сети и Интернета», «Обновить» ──────────────────────────
    let foot = Rect::new(left, bounds.bottom() - px(4 + 44) as i32, inner_w, px(44));
    draw::hline(s, px(1) as i32, foot.y - px(1) as i32, bounds.w - px(2), p.line2.color, p.line2.alpha);
    let label = "Параметры сети и Интернета";
    let link = Rect::new(left - px(4) as i32, foot.y + px(6) as i32, body.width(label) + px(8), px(32));
    paint::text(ctx, s, Role::Body, left, paint::baseline(ctx, Role::Body, link), label, p.acc_ink);
    push(link, Action::NetworkSettings);
    let button = Rect::new(foot.right() - px(32) as i32, foot.y + px(6) as i32, px(32), px(32));
    draw::rounded(s, button, px(theme::R_ROW), p.btn.over(fill), 255);
    draw::rounded_stroke(s, button, px(theme::R_ROW), p.btnline.color, p.btnline.alpha);
    iconset::draw(s, Fi::Refresh, button.x + px(8) as i32, button.y + px(8) as i32, px(16), p.ink2, 255);
    push(button, Action::WifiRescan);
}

/// The switch of the flyout: a pill 40×20, accent when on (as «Параметры»).
fn toggle(ctx: Ctx, s: &mut Surface, area: Rect, on: bool) {
    let p = ctx.palette;
    let r = area.h / 2;
    let knob = area.h.saturating_sub(ctx.px(10)) / 2;
    let cy = area.y + area.h as i32 / 2;
    if on {
        draw::rounded(s, area, r, p.acc, 255);
        draw::circle(s, area.right() - r as i32, cy, knob, Color::rgb(0x0F, 0x12, 0x18), 255);
    } else {
        draw::rounded_stroke(s, area, r, p.ink4, 255);
        draw::circle(s, area.x + r as i32, cy, knob, p.ink3, 255);
    }
}

/// A check box 18×18 (as «Параметры»).
fn check(ctx: Ctx, s: &mut Surface, area: Rect, on: bool) {
    let p = ctx.palette;
    if on {
        draw::rounded(s, area, ctx.px(4), p.acc, 255);
        let glyph = area.w * 3 / 4;
        iconset::draw(s, Fi::Check, area.x + (area.w - glyph) as i32 / 2, area.y + (area.h - glyph) as i32 / 2, glyph, Color::rgb(0x0F, 0x12, 0x18), 255);
    } else {
        draw::rounded_stroke(s, area, ctx.px(4), p.ink4, 255);
    }
}

/// Строка с ползунком (макет 05): значок, дорожка 4, ручка 20, число справа.
/// `enabled: false` — серая, без ручки. Ответ — дорожка (координаты окна).
fn volume_row(ctx: Ctx, s: &mut Surface, row: Rect, value: u8, enabled: bool, icon: Fi) -> Rect {
    let p = ctx.palette;
    let px = |v: u32| ctx.px(v);
    let g = px(18);
    let ink = if enabled { p.ink2 } else { p.ink5 };
    let icon = if enabled && value == 0 && icon == Fi::Volume { Fi::VolumeOff } else { icon };
    iconset::draw(s, icon, row.x, row.y + (row.h as i32 - g as i32) / 2, g, ink, 255);
    let track = Rect::new(row.x + px(32) as i32, row.y + (row.h as i32 - px(4) as i32) / 2, row.w.saturating_sub(px(32 + 44)), px(4));
    draw::rounded(s, track, px(2), p.line.color, p.line.alpha);
    let fill = track.w * u32::from(value.min(100)) / 100;
    if enabled {
        if fill > 0 {
            draw::rounded(s, Rect::new(track.x, track.y, fill, track.h), px(2), p.acc, 255);
        }
        let knob = px(20);
        let kx = track.x + fill as i32 - knob as i32 / 2;
        draw::rounded(s, Rect::new(kx, row.y + (row.h as i32 - knob as i32) / 2, knob, knob), knob / 2, Color::rgb(0xFF, 0xFF, 0xFF), 255);
        draw::rounded(s, Rect::new(kx + px(6) as i32, row.y + (row.h as i32 - px(8) as i32) / 2, px(8), px(8)), px(4), p.acc, 255);
    }
    let text = alloc::format!("{value}");
    paint::text_right(ctx, s, Role::Body, row.right(), paint::baseline(ctx, Role::Body, row), &text, ink);
    track
}
