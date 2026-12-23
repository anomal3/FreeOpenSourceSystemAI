//! «Управление дисками» (21.12) — узел «Диски и тома» в «Управлении
//! компьютером», как `diskmgmt.msc`: каждый диск полосой, разделы и
//! нераспределённое место отрезками, действия — контекстным меню.
//!
//! Вся логика — в ядре (`diskpart map|limits|create|…`, та же, что у команды
//! оболочки); окно только показывает карту, спрашивает параметры и
//! подтверждение «было → станет». Каждое изменение ядро ещё раз спрашивает
//! окном UAC.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use mini_ui::draw;
use mini_ui::filedlg::Line;
use mini_ui::iconset::{self, Fi};
use mini_ui::kit::{self, Entry};
use mini_ui::paint::{self, Ctx, Tone, Weight};
use mini_ui::typeface::Role;
use mini_ui::{Color, Rect, Surface};
use user_abi::{WIN_KEY_DOWN, WIN_KEY_F1, WIN_KEY_LEFT, WIN_KEY_MENU, WIN_KEY_RIGHT, WIN_KEY_UP, WIN_MOD_SHIFT};
use user_progs::{kernel_command, monotonic_ms, println};

const ENTER: u32 = '\n' as u32;
const ESCAPE: u32 = 0x1B;
const TAB: u32 = '\t' as u32;
const MIB: u64 = 1024 * 1024;

/// Отрезок полосы диска.
#[derive(Clone, Default)]
struct Seg {
    /// Номер раздела (с 1); 0 — нераспределённое место.
    part: u32,
    first_lba: u64,
    sectors: u64,
    sector: u64,
    role: String,
    fs: String,
    label: String,
    fs_bytes: u64,
    used: Option<u64>,
    mount: String,
    room: u64,
    own: bool,
}

impl Seg {
    fn bytes(&self) -> u64 {
        self.sectors * self.sector.max(1)
    }

    fn is_free(&self) -> bool {
        self.part == 0
    }

    fn system(&self) -> bool {
        matches!(self.role.as_str(), "esp" | "slot-a" | "slot-b" | "state" | "windows")
    }

    fn title(&self) -> String {
        if self.is_free() {
            return String::from("Нераспределено");
        }
        let role = match self.role.as_str() {
            "esp" => Some("Системный раздел EFI"),
            "slot-a" => Some("Слот A системы"),
            "slot-b" => Some("Слот B системы"),
            "state" => Some("Ваши файлы и программы"),
            "data" => Some("Данные (/data)"),
            "windows" => Some("Служебный Windows"),
            _ => None,
        };
        match (role, self.label.is_empty()) {
            (Some(role), true) => String::from(role),
            // Метку служебного тома придумал установщик (FREEOS-STATE): человеку
            // говорит роль.
            (Some(role), false) if self.system() => String::from(role),
            (Some(role), false) => format!("{} — {role}", self.label),
            (None, false) => self.label.clone(),
            (None, true) => format!("Раздел {}", self.part),
        }
    }
}

#[derive(Clone, Default)]
struct DiskView {
    number: usize,
    kind: String,
    unit: String,
    bytes: u64,
    scheme: String,
    removable: bool,
    guard: String,
    segs: Vec<Seg>,
    /// `(раздел или "-" или "@lba", действие, почему нельзя)`.
    can: Vec<(String, String, String)>,
    /// «Освободить место, занятое системой» (23.12): было и станет.
    reclaim: Option<Reclaim>,
    /// Работа, ждущая перезагрузки: `reclaim` или `shrink`.
    job: Option<String>,
}

#[derive(Clone, Copy, Default)]
struct Reclaim {
    slot_was: u64,
    slot_now: u64,
    state_was: u64,
    state_now: u64,
    freed: u64,
}

impl DiskView {
    /// Главное действие диска кнопкой: `(действие, надпись)`.
    fn button(&self) -> Option<(&'static str, &'static str)> {
        if self.job.is_some() {
            Some(("cancel", "Отменить"))
        } else if self.reclaim.is_some() {
            Some(("reclaim", "Освободить место, занятое системой"))
        } else {
            None
        }
    }

    fn why(&self, key: &str, action: &str) -> Option<&str> {
        self.can.iter().find(|(k, a, _)| k == key && a == action).map(|(_, _, why)| why.as_str())
    }
}

/// Пункт контекстного меню.
#[derive(Clone)]
struct Item {
    action: &'static str,
    title: &'static str,
    why: String,
    danger: bool,
    group: u8,
}

struct Menu {
    at: (i32, i32),
    items: Vec<Item>,
    selected: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Create,
    Format,
    Resize { extend: bool },
    Label,
    Init,
}

const FS: [&str; 4] = ["btrfs", "ext2", "fat32", "exfat"];
const FS_TITLES: [&str; 4] = ["Btrfs", "ext2", "FAT32", "exFAT"];

/// Окно с полями: размер, файловая система, метка.
struct Dialog {
    kind: Kind,
    disk: usize,
    part: u32,
    at: u64,
    size: Line,
    label: Line,
    fs: usize,
    /// (наименьший, сейчас, наибольший) МиБ — у изменения размера и создания.
    limits: (u64, u64, u64),
    focus: usize,
    error: Option<String>,
}

impl Dialog {
    fn fields(&self) -> usize {
        match self.kind {
            Kind::Create => 3,
            Kind::Format => 2,
            Kind::Resize { .. } | Kind::Label | Kind::Init => 1,
        }
    }

    fn title(&self) -> &'static str {
        match self.kind {
            Kind::Create => "Создать простой том",
            Kind::Format => "Форматировать",
            Kind::Resize { extend: true } => "Расширить том",
            Kind::Resize { extend: false } => "Сжать том",
            Kind::Label => "Изменить метку",
            Kind::Init => "Новая таблица разделов",
        }
    }

    /// Команда ядра, или почему её нет.
    fn command(&self) -> Result<String, String> {
        let label = self.label.text.trim();
        let quoted = if label.is_empty() { String::new() } else { format!(" \"{label}\"") };
        let size = || -> Result<u64, String> {
            let text = self.size.text.trim();
            let value: u64 = text.parse().map_err(|_| format!("Размер «{text}» — число мегабайт"))?;
            let (min, _, max) = self.limits;
            if value < min || value > max {
                return Err(format!("Размер — от {min} до {max} МБ"));
            }
            Ok(value)
        };
        match self.kind {
            Kind::Create => {
                let value = size()?;
                let size = if value >= self.limits.2 { String::from("max") } else { value.to_string() };
                Ok(format!("diskpart create {} {size} {}{} at={}", self.disk, FS[self.fs], if quoted.is_empty() { String::from(" \"\"") } else { quoted }, self.at))
            }
            Kind::Format => Ok(format!("diskpart format {} {} {}{quoted}", self.disk, self.part, FS[self.fs])),
            Kind::Resize { .. } => Ok(format!("diskpart resize {} {} {}", self.disk, self.part, size()?)),
            Kind::Label => Ok(format!("diskpart label {} {} \"{label}\"", self.disk, self.part)),
            Kind::Init => Ok(format!("diskpart init {} {}", self.disk, if self.fs == 1 { "mbr" } else { "gpt" })),
        }
    }
}

/// Подтверждение перед командой.
struct Confirm {
    command: String,
    title: String,
    detail: String,
    text: String,
    action: &'static str,
    danger: bool,
    focus: usize,
}

/// Узел «Диски и тома».
pub struct Panel {
    disks: Vec<DiskView>,
    /// Выбранный диск и отрезок.
    disk: usize,
    seg: usize,
    menu: Option<Menu>,
    dialog: Option<Dialog>,
    confirm: Option<Confirm>,
    pub note: Option<String>,
    error: Option<String>,
}

fn run(line: &str) -> Result<String, String> {
    let mut buffer = vec![0u8; user_abi::KERNEL_COMMAND_OUT];
    let mut got = kernel_command(line, &mut buffer);
    // Изменение ждёт ответа в окне UAC — до двух минут.
    let until = monotonic_ms() + 120_000;
    while got == user_abi::ERR_AGAIN && monotonic_ms() < until {
        user_progs::sleep_ms(100);
        got = kernel_command(line, &mut buffer);
    }
    if got < 0 {
        return Err(match got {
            user_abi::ERR_PERMISSION => String::from("Действие отменено (нужно подтверждение администратора)"),
            user_abi::ERR_AGAIN => String::from("Подтверждение не получено"),
            code => format!("Команда не выполнена: код {code}"),
        });
    }
    let text = String::from_utf8_lossy(&buffer[..got as usize]).to_string();
    if let Some(why) = text.lines().find_map(|line| line.trim().strip_prefix("diskpart: refused: ")) {
        return Err(String::from(why));
    }
    Ok(text)
}

fn size_text(bytes: u64) -> String {
    kit::size_text(bytes)
}

fn fs_title(fs: &str) -> &str {
    match fs {
        "btrfs" => "Btrfs",
        "ext2" => "ext2",
        "fat32" => "FAT32",
        "exfat" => "exFAT",
        "fat16" => "FAT16",
        "fat12" => "FAT12",
        "ntfs" => "NTFS",
        "raw" | "" => "без файловой системы",
        other => other,
    }
}

fn parse(text: &str) -> Vec<DiskView> {
    let mut disks: Vec<DiskView> = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        let field = |i: usize| f.get(i).copied().unwrap_or("");
        let number = |i: usize| field(i).parse::<u64>().unwrap_or(0);
        match field(0) {
            "disk" => disks.push(DiskView {
                number: number(1) as usize,
                kind: field(2).to_string(),
                unit: field(3).to_string(),
                bytes: number(4),
                scheme: field(5).to_string(),
                removable: field(6) == "1",
                guard: field(7).to_string(),
                ..DiskView::default()
            }),
            "free" => {
                if let Some(disk) = disks.last_mut() {
                    let sector = disk.segs.iter().map(|s| s.sector).find(|s| *s > 0).unwrap_or(512);
                    disk.segs.push(Seg { first_lba: number(2), sectors: number(3), sector, ..Seg::default() });
                }
            }
            "part" => {
                if let Some(disk) = disks.last_mut() {
                    disk.segs.push(Seg {
                        part: number(2) as u32,
                        first_lba: number(3),
                        sectors: number(4),
                        sector: number(5),
                        role: field(6).to_string(),
                        fs: field(7).to_string(),
                        label: field(8).to_string(),
                        fs_bytes: number(9),
                        used: field(10).parse().ok(),
                        mount: field(11).to_string(),
                        room: number(12),
                        own: field(13) == "1",
                    });
                }
            }
            "reclaim" => {
                if let Some(disk) = disks.last_mut() {
                    disk.reclaim = Some(Reclaim { slot_was: number(2), slot_now: number(3), state_was: number(4), state_now: number(5), freed: number(6) });
                }
            }
            "job" => {
                if let Some(disk) = disks.last_mut() {
                    disk.job = Some(field(2).to_string());
                }
            }
            "can" => {
                if let Some(disk) = disks.last_mut() {
                    disk.can.push((field(2).to_string(), field(3).to_string(), field(4).to_string()));
                }
            }
            _ => {}
        }
    }
    // Сектор свободных отрезков — как у разделов того же диска.
    for disk in &mut disks {
        let sector = disk.segs.iter().map(|s| s.sector).find(|s| *s > 0).unwrap_or(512);
        for seg in &mut disk.segs {
            if seg.sector == 0 {
                seg.sector = sector;
            }
        }
    }
    disks
}

/// Раскладка узла.
struct Plan {
    rows: Vec<(Rect, Rect, Vec<Rect>)>,
    details: Rect,
    /// Кнопка в подробностях: «Освободить место…» или «Отменить».
    button: Option<(Rect, &'static str)>,
}

impl Panel {
    pub fn new() -> Self {
        Self { disks: Vec::new(), disk: 0, seg: 0, menu: None, dialog: None, confirm: None, note: None, error: None }
    }

    /// Карта заново (по «Обновить», по таймеру, после изменения).
    pub fn load(&mut self, announce: bool) {
        if self.dialog.is_some() || self.confirm.is_some() || self.menu.is_some() {
            return;
        }
        match run("diskpart map") {
            Ok(text) => {
                self.disks = parse(&text);
                self.error = None;
            }
            Err(why) => self.error = Some(why),
        }
        self.disk = self.disk.min(self.disks.len().saturating_sub(1));
        let count = self.disks.get(self.disk).map_or(0, |d| d.segs.len());
        self.seg = self.seg.min(count.saturating_sub(1));
        if announce {
            for disk in &self.disks {
                let parts = disk.segs.iter().filter(|s| !s.is_free()).count();
                println(&format!(
                    "compmgmt: disk {} {} {} MiB {} parts {} free {}{}",
                    disk.number,
                    disk.kind,
                    disk.bytes / MIB,
                    disk.scheme,
                    parts,
                    disk.segs.iter().filter(|s| s.is_free()).map(|s| s.bytes() / MIB).sum::<u64>(),
                    if disk.guard.is_empty() { String::new() } else { format!(" protected: {}", disk.guard) }
                ));
            }
        }
    }

    /// Итог под заголовком: диски и разделы, а не точки подключения — раздел с
    /// файлами подключён в семи местах и раньше считался семь раз.
    pub fn summary(&self) -> String {
        let parts = self.disks.iter().flat_map(|disk| &disk.segs);
        let count = parts.clone().filter(|seg| !seg.is_free()).count();
        let total: u64 = self.disks.iter().map(|disk| disk.bytes).sum();
        let free: u64 = parts.clone().filter(|seg| !seg.system() || seg.role == "state").filter_map(|seg| Some(seg.fs_bytes.saturating_sub(seg.used?))).sum();
        let empty: u64 = parts.filter(|seg| seg.is_free()).map(Seg::bytes).sum();
        let tail = if empty >= MIB { format!(" · не распределено {}", size_text(empty)) } else { String::new() };
        format!("Дисков: {} · разделов: {count} · объём {} · свободно для файлов {}{tail}", self.disks.len(), size_text(total), size_text(free))
    }

    /// Меню у выбранного отрезка (кнопка «Действия»).
    pub fn open_menu_here(&mut self) {
        self.open_menu((i32::MIN, i32::MIN));
    }

    /// Точка подключения выбранного тома, если он подключён.
    pub fn selected_mount(&self) -> Option<String> {
        let (_, seg) = self.current()?;
        let seg = seg?;
        (!seg.is_free() && seg.mount.starts_with('/')).then(|| seg.mount.clone())
    }

    pub fn modal(&self) -> bool {
        self.menu.is_some() || self.dialog.is_some() || self.confirm.is_some()
    }

    fn current(&self) -> Option<(&DiskView, Option<&Seg>)> {
        let disk = self.disks.get(self.disk)?;
        Some((disk, disk.segs.get(self.seg)))
    }

    fn announce_selection(&self) {
        if let Some((disk, seg)) = self.current() {
            let what = match seg {
                Some(seg) if seg.is_free() => format!("unallocated {} MiB", seg.bytes() / MIB),
                Some(seg) => format!("part {} {} '{}' {} MiB", seg.part, seg.fs, seg.label, seg.bytes() / MIB),
                None => String::from("no partitions"),
            };
            println(&format!("compmgmt: disks: selected disk {} {what}", disk.number));
        }
    }

    fn plan(&self, ctx: Ctx, area: Rect) -> Plan {
        let pad = ctx.px(16) as i32;
        let row_h = ctx.px(86);
        let label_w = ctx.px(150);
        let gap = ctx.px(10);
        // С кнопкой подробностям нужна ещё одна строка — под текстом.
        let wide = self.disks.get(self.disk).is_some_and(|disk| disk.button().is_some());
        let details_h = ctx.px(if wide { 150 } else { 120 }).min(area.h * 2 / 5);
        let mut rows = Vec::new();
        let mut y = area.y + ctx.px(8) as i32;
        let limit = area.bottom() - details_h as i32 - ctx.px(8) as i32;
        for disk in &self.disks {
            if y + row_h as i32 > limit {
                break;
            }
            let label = Rect::new(area.x + pad, y, label_w, row_h);
            let bar = Rect::new(label.right() + gap as i32, y, area.w.saturating_sub(label_w + gap + pad as u32 * 2), row_h);
            // Отрезки: доля по размеру, но не уже 96 точек.
            let mut rects = Vec::new();
            let n = disk.segs.len().max(1) as u32;
            let min_w = ctx.px(96).min(bar.w / n);
            let spare = bar.w.saturating_sub(min_w * n);
            let total: u64 = disk.segs.iter().map(Seg::bytes).sum::<u64>().max(1);
            let mut x = bar.x;
            for (index, seg) in disk.segs.iter().enumerate() {
                let w = if index + 1 == disk.segs.len() {
                    (bar.right() - x).max(0) as u32
                } else {
                    min_w + (u128::from(spare) * u128::from(seg.bytes()) / u128::from(total)) as u32
                };
                rects.push(Rect::new(x, bar.y, w.saturating_sub(ctx.px(3)), bar.h));
                x += w as i32;
            }
            rows.push((label, bar, rects));
            y += (row_h + gap) as i32;
        }
        let details = Rect::new(area.x + pad, area.bottom() - details_h as i32, area.w.saturating_sub(pad as u32 * 2), details_h);
        let button = self.disks.get(self.disk).and_then(DiskView::button).map(|(action, title)| {
            let w = (ctx.face(Role::Body).width(title) + ctx.px(32)).min(details.w / 2);
            let h = ctx.px(34);
            (Rect::new(details.right() - (w + ctx.px(14)) as i32, details.bottom() - (h + ctx.px(12)) as i32, w, h), action)
        });
        Plan { rows, details, button }
    }

    pub fn draw(&self, ctx: Ctx, s: &mut Surface, area: Rect) {
        let p = ctx.palette;
        let plan = self.plan(ctx, area);
        if let Some(error) = &self.error {
            paint::text(ctx, s, Role::Body, area.x + ctx.px(16) as i32, area.y + ctx.px(12) as i32, error, p.warn);
        }
        for (index, ((label, _bar, rects), disk)) in plan.rows.iter().zip(&self.disks).enumerate() {
            // Подпись диска.
            draw::rounded(s, *label, ctx.px(6), ctx.flat(p.panel), 255);
            let icon = if disk.removable { Fi::Usb } else { Fi::Disc };
            let g = ctx.px(18);
            let lx = label.x + ctx.px(10) as i32;
            let mut ly = label.y + ctx.px(8) as i32;
            iconset::draw(s, icon, lx, ly, g, if disk.guard.is_empty() { p.ink3 } else { p.acc }, 255);
            let lw = label.w.saturating_sub(ctx.px(20));
            paint::text_clipped(ctx, s, Role::Strong, lx + (g + ctx.px(6)) as i32, ly, lw.saturating_sub(g + ctx.px(6)), &format!("Диск {}", disk.number), p.ink);
            ly += i32::from(ctx.face(Role::Strong).line) + ctx.px(2) as i32;
            paint::text_clipped(ctx, s, Role::Caption, lx, ly, lw, &format!("{} · {}", if disk.removable { "Съёмный" } else { "Основной" }, size_text(disk.bytes)), p.ink3);
            ly += i32::from(ctx.face(Role::Caption).line);
            let table = match disk.scheme.as_str() {
                "gpt" => "GPT",
                "mbr" => "MBR",
                "none" => "Не размечен",
                other => other,
            };
            paint::text_clipped(ctx, s, Role::Caption, lx, ly, lw, &format!("{} #{} · {table}", disk.kind, disk.unit), p.ink4);
            ly += i32::from(ctx.face(Role::Caption).line);
            if !disk.guard.is_empty() {
                paint::text_clipped(ctx, s, Role::Caption, lx, ly, lw, "Защищён", p.acc);
            }
            // Отрезки.
            if disk.segs.is_empty() {
                let r = Rect::new(label.right() + ctx.px(10) as i32, label.y, area.w.saturating_sub(label.w + ctx.px(42)), label.h);
                let on = index == self.disk;
                draw::rounded(s, r, ctx.px(6), ctx.flat(p.sunk), 255);
                if on {
                    draw::rounded_stroke(s, r, ctx.px(6), p.acc, 255);
                }
                let text = if disk.scheme == "none" { "Не размечен — «Новая таблица разделов» в меню (ПКМ, Shift+F10)" } else { "Пусто" };
                paint::text_clipped(ctx, s, Role::Body, r.x + ctx.px(12) as i32, paint::baseline(ctx, Role::Body, r), r.w.saturating_sub(ctx.px(24)), text, p.ink3);
            }
            for (at, (rect, seg)) in rects.iter().zip(&disk.segs).enumerate() {
                let selected = index == self.disk && at == self.seg;
                self.draw_seg(ctx, s, *rect, seg, selected);
            }
        }
        self.draw_details(ctx, s, plan.details, plan.button.map(|(rect, _)| rect));
        if let (Some(menu), Some(rect)) = (&self.menu, self.menu_rect(ctx, area)) {
            let entries = Self::entries(menu);
            kit::draw_menu(ctx, s, rect, &entries, menu.selected);
        }
        if let Some(dialog) = &self.dialog {
            self.draw_dialog(ctx, s, area, dialog);
        }
        if let Some(confirm) = &self.confirm {
            let ask = kit::Ask {
                icon: mini_ui::glyphicon::Icon::Partition,
                tone: if confirm.danger { Tone::Bad } else { Tone::Warn },
                title: &confirm.title,
                detail: &confirm.detail,
                text: &confirm.text,
                action: confirm.action,
                weight: if confirm.danger { Weight::Danger } else { Weight::Primary },
            };
            kit::draw_ask(ctx, s, area, &ask, confirm.focus);
        }
    }

    fn draw_seg(&self, ctx: Ctx, s: &mut Surface, rect: Rect, seg: &Seg, selected: bool) {
        let p = ctx.palette;
        let radius = ctx.px(6);
        if seg.is_free() {
            draw::rounded(s, rect, radius, ctx.flat(p.sunk), 255);
            // Штриховка нераспределённого — как у Windows.
            let step = ctx.px(10) as i32;
            let mut x = rect.x - rect.h as i32;
            while x < rect.right() {
                let (x0, x1) = (x.max(rect.x), (x + rect.h as i32).min(rect.right() - 1));
                let y0 = rect.bottom() - 1 - (x0 - x);
                let y1 = rect.bottom() - 1 - (x1 - x);
                if x1 > x0 {
                    draw::line(s, (x0, y0), (x1, y1), 1, p.ink5, 60);
                }
                x += step;
            }
        } else {
            draw::rounded(s, rect, radius, ctx.flat(p.card), 255);
            let stripe = Rect::new(rect.x, rect.y, rect.w, ctx.px(6));
            let color = if seg.system() {
                p.ink3
            } else if seg.fs == "fat32" || seg.fs == "exfat" {
                p.ok
            } else {
                p.acc
            };
            draw::rounded(s, stripe, ctx.px(3), color, 255);
            draw::rounded_stroke(s, rect, radius, p.line.color, p.line.alpha);
        }
        if selected {
            let ring = ctx.px(2);
            let around = Rect::new(rect.x - ring as i32, rect.y - ring as i32, rect.w + ring * 2, rect.h + ring * 2);
            draw::rounded_stroke(s, around, radius + ring, p.acc, 255);
            draw::rounded_stroke(s, rect, radius, p.acc, 255);
        }
        let inner = rect.w.saturating_sub(ctx.px(16));
        let x = rect.x + ctx.px(8) as i32;
        let mut y = rect.y + ctx.px(12) as i32;
        let mut title_x = x;
        if seg.system() {
            let g = ctx.px(14);
            iconset::draw(s, Fi::Shield, x, y + 2, g, p.ink3, 255);
            title_x += (g + ctx.px(4)) as i32;
        }
        paint::text_clipped(ctx, s, Role::Strong, title_x, y, inner.saturating_sub((title_x - x) as u32), &seg.title(), p.ink);
        y += i32::from(ctx.face(Role::Strong).line);
        paint::text_clipped(ctx, s, Role::Caption, x, y, inner, &size_text(seg.bytes()), p.ink2);
        y += i32::from(ctx.face(Role::Caption).line);
        let state = if seg.is_free() {
            String::new()
        } else {
            let mount = if seg.mount.starts_with('/') { format!(" · {}", seg.mount) } else { String::new() };
            format!("{}{mount}", fs_title(&seg.fs))
        };
        paint::text_clipped(ctx, s, Role::Caption, x, y, inner, &state, p.ink3);
        // Занятость полосой у тома с известным местом.
        if let Some(used) = seg.used {
            let total = if seg.fs_bytes > 0 { seg.fs_bytes } else { seg.bytes() };
            let bar = Rect::new(x, rect.bottom() - ctx.px(10) as i32, inner, ctx.px(4));
            paint::progress(ctx, s, bar, (used / MIB).min(u64::from(u32::MAX)) as u32, (total / MIB).max(1).min(u64::from(u32::MAX)) as u32, Tone::Accent);
        }
    }

    fn draw_details(&self, ctx: Ctx, s: &mut Surface, rect: Rect, button: Option<Rect>) {
        let p = ctx.palette;
        draw::rounded(s, rect, ctx.px(6), ctx.flat(p.panel), 255);
        let x = rect.x + ctx.px(14) as i32;
        let w = rect.w.saturating_sub(ctx.px(28));
        let mut y = rect.y + ctx.px(10) as i32;
        let Some((disk, seg)) = self.current() else {
            paint::text(ctx, s, Role::Body, x, y, "Дисков нет", p.ink4);
            return;
        };
        let line_h = i32::from(ctx.face(Role::Body).line);
        let mut put = |s: &mut Surface, role: Role, text: &str, ink: Color| {
            paint::text_clipped(ctx, s, role, x, y, w, text, ink);
            y += i32::from(ctx.face(role).line).max(line_h);
        };
        match seg {
            Some(seg) if seg.is_free() => {
                put(s, Role::Strong, &format!("Диск {} — нераспределено {}", disk.number, size_text(seg.bytes())), p.ink);
                put(s, Role::Body, &format!("С сектора {} · {} секторов", seg.first_lba, seg.sectors), p.ink3);
                put(s, Role::Body, "ПКМ или Shift+F10 — «Создать простой том…»", p.ink3);
            }
            Some(seg) => {
                put(s, Role::Strong, &format!("Диск {} — раздел {}: {}", disk.number, seg.part, seg.title()), p.ink);
                let fs_size = if seg.fs_bytes > 0 && seg.fs_bytes + MIB < seg.bytes() { format!(" (файловая система — {})", size_text(seg.fs_bytes)) } else { String::new() };
                put(s, Role::Body, &format!("{} · {}{fs_size} · с сектора {}", fs_title(&seg.fs), size_text(seg.bytes()), seg.first_lba), p.ink2);
                let used = seg.used.map(|u| format!("занято {} · ", size_text(u))).unwrap_or_default();
                let mount = match seg.mount.as_str() {
                    "-" => String::from("не подключён"),
                    point if point.starts_with('/') => format!("подключён: {point}"),
                    _ => String::from("нужен системе"),
                };
                let room = if seg.room >= MIB { format!(" · за ним свободно {}", size_text(seg.room)) } else { String::new() };
                let own = if seg.own { " · подключается при загрузке" } else { "" };
                put(s, Role::Body, &format!("{used}{mount}{room}{own}"), p.ink3);
                let key = seg.part.to_string();
                if let Some(why) = disk.why(&key, "delete").filter(|why| !why.is_empty()) {
                    put(s, Role::Body, &format!("Удалить и форматировать нельзя: {why}"), p.acc);
                }
            }
            None => {
                put(s, Role::Strong, &format!("Диск {} — {}", disk.number, size_text(disk.bytes)), p.ink);
                put(s, Role::Body, if disk.scheme == "none" { "Таблицы разделов нет: «Новая таблица разделов (GPT/MBR)» в меню" } else { "Разделов нет" }, p.ink3);
            }
        }
        if let (Some(at), Some((_, title))) = (button, disk.button()) {
            // Слева от кнопки — что она даст.
            let hint = match (&disk.job, disk.reclaim) {
                (Some(job), _) => String::from(if job == "shrink" { "Раздел сожмётся при перезагрузке компьютера" } else { "Место освободится при перезагрузке компьютера" }),
                (None, Some(plan)) => format!("Система держит лишнее место: вам вернётся {}", size_text(plan.freed)),
                (None, None) => String::new(),
            };
            let room = (at.x - x - ctx.px(12) as i32).max(0) as u32;
            paint::text_clipped(ctx, s, Role::Body, x, paint::baseline(ctx, Role::Body, at), room, &hint, p.ink);
            paint::button(ctx, s, at, Weight::Normal, title, false);
        } else if !disk.guard.is_empty() {
            put(s, Role::Caption, &format!("Это {}: служебные разделы менять нельзя, свои тома — можно", disk.guard), p.ink4);
        }
    }

    fn draw_dialog(&self, ctx: Ctx, s: &mut Surface, area: Rect, dialog: &Dialog) {
        let lay = dialog_layout(ctx, area, dialog);
        draw::blend_rect(s, area, Color::rgb(0, 0, 0), 70);
        let inner = kit::card(ctx, s, lay.card);
        let p = inner.palette;
        let pad = ctx.px(22) as i32;
        let x = lay.card.x + pad;
        let w = lay.card.w.saturating_sub(pad as u32 * 2);
        paint::text_clipped(inner, s, Role::Heading, x, lay.card.y + pad, w, dialog.title(), p.ink);
        let hint = match dialog.kind {
            Kind::Create => format!("Размер в МБ — от {} до {} (всё место — {}).", dialog.limits.0, dialog.limits.2, dialog.limits.2),
            Kind::Resize { extend: true } => format!("Сейчас {} МБ; можно до {} МБ — за счёт свободного места сразу за разделом.", dialog.limits.1, dialog.limits.2),
            Kind::Resize { extend: false } => format!("Сейчас {} МБ; сжать можно до {} МБ — данные должны поместиться.", dialog.limits.1, dialog.limits.0),
            Kind::Format => String::from("Все файлы на томе будут удалены."),
            Kind::Label => String::from("Метка видна в «Файлах»; том подключается в /mnt/<метка>."),
            Kind::Init => String::from("Таблица на пустом диске: GPT — для дисков больше 2 ТБ и UEFI, MBR — для старых компьютеров."),
        };
        paint::text_clipped(inner, s, Role::Body, x, lay.card.y + pad + i32::from(ctx.face(Role::Heading).line) + ctx.px(4) as i32, w, &hint, p.ink3);
        for (index, (label_rect, field)) in lay.fields.iter().enumerate() {
            let what = Self::field_kind(dialog, index);
            paint::text(inner, s, Role::Body, label_rect.x, paint::baseline(inner, Role::Body, *label_rect), what.0, p.ink2);
            let focused = dialog.focus == index;
            let fill = p.sunk.over(inner.under);
            draw::rounded(s, *field, ctx.px(4), fill, 255);
            draw::rounded_stroke(s, *field, ctx.px(4), if focused { p.acc } else { p.line3.color }, if focused { 255 } else { 200 });
            let text_rect = Rect::new(field.x + ctx.px(8) as i32, field.y, field.w.saturating_sub(ctx.px(16)), field.h);
            match what.1 {
                FieldKind::Size => dialog.size.draw(inner.on(fill), s, text_rect, focused, p.ink),
                FieldKind::Label => dialog.label.draw(inner.on(fill), s, text_rect, focused, p.ink),
                FieldKind::Fs => {
                    let text = format!("<  {}  >   (← → — другая)", FS_TITLES[dialog.fs]);
                    paint::text_clipped(inner.on(fill), s, Role::Body, text_rect.x, paint::baseline(inner, Role::Body, text_rect), text_rect.w, &text, p.ink);
                }
                FieldKind::Scheme => {
                    let text = format!("<  {}  >   (← → — другая)", if dialog.fs == 1 { "MBR" } else { "GPT" });
                    paint::text_clipped(inner.on(fill), s, Role::Body, text_rect.x, paint::baseline(inner, Role::Body, text_rect), text_rect.w, &text, p.ink);
                }
            }
        }
        if let Some(error) = &dialog.error {
            paint::text_clipped(inner, s, Role::Body, x, lay.buttons[0].y - ctx.px(30) as i32, w, error, p.bad_ink);
        }
        let action = match dialog.kind {
            Kind::Create => "Создать",
            Kind::Format => "Форматировать",
            Kind::Resize { extend: true } => "Расширить",
            Kind::Resize { extend: false } => "Сжать",
            Kind::Label => "Изменить",
            Kind::Init => "Создать таблицу",
        };
        paint::button(inner, s, lay.buttons[0], Weight::Primary, action, false);
        paint::button(inner, s, lay.buttons[1], Weight::Normal, "Отмена", false);
    }

    fn field_kind(dialog: &Dialog, index: usize) -> (&'static str, FieldKind) {
        match (dialog.kind, index) {
            (Kind::Create, 0) => ("Размер, МБ", FieldKind::Size),
            (Kind::Create, 1) | (Kind::Format, 0) => ("Файловая система", FieldKind::Fs),
            (Kind::Create | Kind::Format, _) | (Kind::Label, _) => ("Метка тома", FieldKind::Label),
            (Kind::Resize { .. }, _) => ("Новый размер, МБ", FieldKind::Size),
            (Kind::Init, _) => ("Таблица", FieldKind::Scheme),
        }
    }

    // --- меню ------------------------------------------------------------------------

    fn entries(menu: &Menu) -> Vec<Entry<'_>> {
        menu.items
            .iter()
            .map(|item| {
                let mut entry = Entry::new(item.title).group(item.group).disabled(!item.why.is_empty());
                if item.danger {
                    entry = entry.danger();
                }
                entry
            })
            .collect()
    }

    fn open_menu(&mut self, at: (i32, i32)) {
        let Some((disk, seg)) = self.current() else { return };
        let item = |action: &'static str, title: &'static str, key: &str, group: u8, danger: bool| Item {
            action,
            title,
            why: disk.why(key, action).unwrap_or("нет такого действия").to_string(),
            danger,
            group,
        };
        let mut items = Vec::new();
        match seg {
            Some(seg) if seg.is_free() => {
                items.push(item("create", "Создать простой том…", &format!("@{}", seg.first_lba), 0, false));
            }
            Some(seg) => {
                let key = seg.part.to_string();
                items.push(item("extend", "Расширить том…", &key, 0, false));
                items.push(item("shrink", "Сжать том…", &key, 0, false));
                items.push(item("format", "Форматировать…", &key, 1, true));
                items.push(item("label", "Изменить метку…", &key, 1, false));
                items.push(item("delete", "Удалить том…", &key, 1, true));
                items.push(item("mount", "Подключить", &key, 2, false));
                items.push(item("unmount", "Отключить", &key, 2, false));
            }
            None => {}
        }
        // Только у диска, с которого работает система: у других вопроса нет.
        if disk.segs.iter().any(|seg| seg.role == "slot-a") {
            if disk.job.is_some() {
                items.push(item("cancel", "Отменить работу, ждущую перезагрузки", "-", 3, false));
            } else {
                items.push(item("reclaim", "Освободить место, занятое системой…", "-", 3, false));
            }
        }
        items.push(item("init", "Новая таблица разделов (GPT/MBR)…", "-", 3, true));
        items.push(item("eject", "Извлечь", "-", 3, false));
        println(&format!(
            "compmgmt: disks: menu {}",
            items.iter().map(|i| format!("{}{}", i.action, if i.why.is_empty() { "" } else { "(grey)" })).collect::<Vec<_>>().join(" ")
        ));
        self.menu = Some(Menu { at, items, selected: 0 });
    }

    fn menu_rect(&self, ctx: Ctx, area: Rect) -> Option<Rect> {
        let menu = self.menu.as_ref()?;
        let entries = Self::entries(menu);
        // Открытое с клавиатуры — у выбранного отрезка.
        let at = if menu.at.0 == i32::MIN { keyboard_anchor(self, ctx, area) } else { menu.at };
        Some(kit::place(at, kit::menu_size(ctx, &entries), area))
    }

    fn pick(&mut self, index: usize) {
        let Some(menu) = self.menu.take() else { return };
        let Some(item) = menu.items.get(index).cloned() else { return };
        if !item.why.is_empty() {
            println(&format!("compmgmt: disks: '{}' is grey: {}", item.action, item.why));
            self.note = Some(format!("«{}» недоступно: {}", item.title.trim_end_matches('…'), item.why));
            return;
        }
        println(&format!("compmgmt: disks: action {}", item.action));
        self.start(item.action);
    }

    /// Начать действие: окно с полями или сразу подтверждение.
    fn start(&mut self, action: &str) {
        let Some((disk, seg)) = self.current() else { return };
        let number = disk.number;
        let seg = seg.cloned().unwrap_or_default();
        let new = |kind: Kind| Dialog {
            kind,
            disk: number,
            part: seg.part,
            at: seg.first_lba,
            size: Line::new(""),
            label: Line::new(""),
            fs: 0,
            limits: (0, 0, 0),
            focus: 0,
            error: None,
        };
        match action {
            "create" => {
                let mut dialog = new(Kind::Create);
                let max = seg.bytes() / MIB;
                dialog.limits = (8, max, max);
                dialog.size = Line::selected(&max.to_string());
                dialog.label = Line::new("DATA");
                self.dialog = Some(dialog);
            }
            "format" => {
                let mut dialog = new(Kind::Format);
                dialog.fs = FS.iter().position(|fs| *fs == seg.fs).unwrap_or(0);
                dialog.label = Line::new(&seg.label);
                self.dialog = Some(dialog);
            }
            "label" => {
                let mut dialog = new(Kind::Label);
                dialog.label = Line::selected(&seg.label);
                self.dialog = Some(dialog);
            }
            "init" => self.dialog = Some(new(Kind::Init)),
            "extend" | "shrink" => {
                let extend = action == "extend";
                let limits = run(&format!("diskpart limits {number} {}", seg.part)).ok().and_then(|text| {
                    let line = text.lines().find(|l| l.starts_with("limits\t"))?.to_string();
                    let f: Vec<u64> = line.split('\t').skip(3).filter_map(|v| v.parse().ok()).collect();
                    (f.len() == 3).then(|| (f[0], f[1], f[2]))
                });
                let Some((min, now, max)) = limits else {
                    self.note = Some(String::from("Пределы размера не узнать: том не читается"));
                    return;
                };
                let mut dialog = new(Kind::Resize { extend });
                dialog.limits = if extend { (now, now, max) } else { (min, now, now) };
                dialog.size = Line::selected(&if extend { max } else { min.max(now / 2) }.to_string());
                println(&format!("compmgmt: disks: {action} limits {min}..{now}..{max} MiB"));
                self.dialog = Some(dialog);
            }
            "delete" => {
                self.confirm = Some(Confirm {
                    command: format!("diskpart delete {number} {}", seg.part),
                    title: String::from("Удалить простой том?"),
                    detail: format!("Было: «{}» — {}, {}", seg.title(), fs_title(&seg.fs), size_text(seg.bytes())),
                    text: format!("Станет: нераспределено {}. Все данные на томе будут удалены.", size_text(seg.bytes())),
                    action: "Удалить",
                    danger: true,
                    focus: 1,
                });
            }
            "reclaim" => {
                let Some(plan) = disk.reclaim else { return };
                let after = if plan.state_now > plan.state_was {
                    format!("разделу с вашими файлами — {}", size_text(plan.state_now))
                } else {
                    format!("{} свободно для нового тома", size_text(plan.freed))
                };
                self.confirm = Some(Confirm {
                    command: format!("diskpart reclaim {number} now"),
                    title: String::from("Освободить место, занятое системой?"),
                    detail: format!("Было: системе — 2 × {}, вашим файлам — {}", size_text(plan.slot_was), size_text(plan.state_was)),
                    text: format!(
                        "Станет: системе — 2 × {}, {after}. Компьютер перезагрузится, сделает это и включится снова; обычно это несколько минут. Файлы, программы и настройки остаются на месте. Сохраните открытые документы.",
                        size_text(plan.slot_now)
                    ),
                    action: "Перезагрузить",
                    danger: false,
                    focus: 0,
                });
            }
            "cancel" => {
                self.confirm = Some(Confirm {
                    command: String::from("diskpart cancel"),
                    title: String::from("Отменить работу с диском?"),
                    detail: String::from("Было: диск изменится при перезагрузке"),
                    text: String::from("Станет: всё останется как сейчас."),
                    action: "Отменить работу",
                    danger: false,
                    focus: 0,
                });
            }
            "mount" | "unmount" | "eject" => {
                let (title, text, label) = match action {
                    "mount" => ("Подключить том?", format!("Станет: том доступен в /mnt/{}", if seg.label.is_empty() { "…" } else { &seg.label }), "Подключить"),
                    "unmount" => ("Отключить том?", format!("Станет: «{}» не подключён (файлы на нём остаются)", seg.title()), "Отключить"),
                    _ => ("Извлечь диск?", String::from("Станет: тома диска отключены, кэш записан — диск можно вынуть"), "Извлечь"),
                };
                let command = if action == "eject" { format!("diskpart eject {number}") } else { format!("diskpart {action} {number} {}", seg.part) };
                self.confirm = Some(Confirm {
                    command,
                    title: String::from(title),
                    detail: if action == "eject" { format!("Было: диск {number}, {}", size_text(disk.bytes)) } else { format!("Было: «{}» — {}", seg.title(), if seg.mount == "-" { "не подключён" } else { &seg.mount }) },
                    text,
                    action: label,
                    danger: false,
                    focus: 0,
                });
            }
            _ => {}
        }
        if let Some(dialog) = &self.dialog {
            println(&format!("compmgmt: disks: dialog '{}'", dialog.title()));
        }
        if let Some(confirm) = &self.confirm {
            println(&format!("compmgmt: disks: confirm '{}'", confirm.command));
        }
    }

    /// Поля окна приняты: подтверждение «было → станет».
    fn accept_dialog(&mut self) {
        let Some(dialog) = &mut self.dialog else { return };
        let command = match dialog.command() {
            Ok(command) => command,
            Err(why) => {
                dialog.error = Some(why);
                return;
            }
        };
        let Some((disk, seg)) = self.disks.get(self.disk).map(|d| (d, d.segs.get(self.seg))) else { return };
        let seg = seg.cloned().unwrap_or_default();
        let label = dialog.label.text.trim().to_string();
        let shown_label = if label.is_empty() { String::from("без метки") } else { format!("«{label}»") };
        let (title, detail, text, action, danger) = match dialog.kind {
            Kind::Create => (
                "Создать простой том?",
                format!("Было: нераспределено {}", size_text(seg.bytes())),
                format!("Станет: том {shown_label} {} {} МБ, подключён в /mnt/", FS_TITLES[dialog.fs], dialog.size.text.trim()),
                "Создать",
                false,
            ),
            Kind::Format => (
                "Форматировать том?",
                format!("Было: «{}» — {}, {}", seg.title(), fs_title(&seg.fs), size_text(seg.bytes())),
                format!("Станет: пустой том {shown_label} {}. Все файлы будут удалены.", FS_TITLES[dialog.fs]),
                "Форматировать",
                true,
            ),
            Kind::Resize { extend } => (
                if extend { "Расширить том?" } else { "Сжать том?" },
                format!("Было: «{}» — {} МБ", seg.title(), dialog.limits.1),
                format!(
                    "Станет: {} МБ{}",
                    dialog.size.text.trim(),
                    match (extend, seg.role.as_str()) {
                        (true, _) => "",
                        (false, "state") => "; освободившееся место станет нераспределённым. Компьютер перезагрузится, чтобы это сделать. Сохраните открытые документы.",
                        (false, _) => "; освободившееся место станет нераспределённым",
                    }
                ),
                if extend { "Расширить" } else { "Сжать" },
                false,
            ),
            Kind::Label => ("Изменить метку?", format!("Было: «{}»", seg.label), format!("Станет: {shown_label}"), "Изменить", false),
            Kind::Init => (
                "Создать таблицу разделов?",
                format!("Было: диск {} без таблицы, {}", disk.number, size_text(disk.bytes)),
                format!("Станет: пустая таблица {}, всё место — нераспределено", if dialog.fs == 1 { "MBR" } else { "GPT" }),
                "Создать",
                true,
            ),
        };
        // Раздел системы сжимается только при перезагрузке — сразу за ней.
        let command = if seg.role == "state" && matches!(dialog.kind, Kind::Resize { extend: false }) { format!("{command} now") } else { command };
        println(&format!("compmgmt: disks: confirm '{command}'"));
        self.confirm = Some(Confirm { command, title: String::from(title), detail, text, action, danger, focus: if danger { 1 } else { 0 } });
        self.dialog = None;
    }

    fn execute(&mut self) {
        let Some(confirm) = self.confirm.take() else { return };
        println(&format!("compmgmt: disks: run '{}'", confirm.command));
        match run(&confirm.command) {
            Ok(text) => {
                let last = text.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("готово").trim().to_string();
                println(&format!("compmgmt: disks: done: {last}"));
                self.note = Some(format!("Готово: {}", last.trim_start_matches("diskpart: ")));
            }
            Err(why) => {
                println(&format!("compmgmt: disks: failed: {why}"));
                self.note = Some(format!("Не выполнено: {why}"));
            }
        }
        self.load(true);
    }

    // --- ввод -----------------------------------------------------------------------

    pub fn key(&mut self, code: u32, mods: i32, latin: u32) -> bool {
        if let Some(confirm) = &mut self.confirm {
            match code {
                ESCAPE => self.confirm = None,
                ENTER => {
                    if confirm.focus == 0 {
                        self.execute();
                    } else {
                        self.confirm = None;
                    }
                }
                TAB | WIN_KEY_LEFT | WIN_KEY_RIGHT => confirm.focus = 1 - confirm.focus,
                _ => {}
            }
            return true;
        }
        if let Some(dialog) = &mut self.dialog {
            let fields = dialog.fields();
            match code {
                ESCAPE => self.dialog = None,
                ENTER => self.accept_dialog(),
                TAB | WIN_KEY_DOWN => dialog.focus = (dialog.focus + 1) % fields,
                WIN_KEY_UP => dialog.focus = (dialog.focus + fields - 1) % fields,
                _ => {
                    let kind = match (dialog.kind, dialog.focus) {
                        (Kind::Create, 0) | (Kind::Resize { .. }, _) => FieldKind::Size,
                        (Kind::Create, 1) | (Kind::Format, 0) => FieldKind::Fs,
                        (Kind::Init, _) => FieldKind::Scheme,
                        _ => FieldKind::Label,
                    };
                    match kind {
                        FieldKind::Size => {
                            dialog.size.key(code, mods, latin);
                        }
                        FieldKind::Label => {
                            dialog.label.key(code, mods, latin);
                        }
                        FieldKind::Fs => {
                            if code == WIN_KEY_RIGHT || code == ' ' as u32 {
                                dialog.fs = (dialog.fs + 1) % FS.len();
                            } else if code == WIN_KEY_LEFT {
                                dialog.fs = (dialog.fs + FS.len() - 1) % FS.len();
                            }
                        }
                        FieldKind::Scheme => {
                            if matches!(code, WIN_KEY_LEFT | WIN_KEY_RIGHT) || code == ' ' as u32 {
                                dialog.fs = 1 - dialog.fs.min(1);
                            }
                        }
                    }
                    dialog.error = None;
                }
            }
            return true;
        }
        if let Some(menu) = &mut self.menu {
            let count = menu.items.len();
            match code {
                ESCAPE => self.menu = None,
                WIN_KEY_DOWN => menu.selected = (menu.selected + 1) % count,
                WIN_KEY_UP => menu.selected = (menu.selected + count - 1) % count,
                ENTER => {
                    let index = menu.selected;
                    self.pick(index);
                }
                _ => {}
            }
            if let Some(menu) = &self.menu {
                if let Some(item) = menu.items.get(menu.selected) {
                    self.note = (!item.why.is_empty()).then(|| format!("«{}» недоступно: {}", item.title.trim_end_matches('…'), item.why));
                }
            }
            return true;
        }
        match code {
            WIN_KEY_LEFT => {
                self.seg = self.seg.saturating_sub(1);
                self.announce_selection();
            }
            WIN_KEY_RIGHT => {
                let count = self.disks.get(self.disk).map_or(0, |d| d.segs.len());
                self.seg = (self.seg + 1).min(count.saturating_sub(1));
                self.announce_selection();
            }
            WIN_KEY_UP => {
                self.disk = self.disk.saturating_sub(1);
                self.seg = 0;
                self.announce_selection();
            }
            WIN_KEY_DOWN => {
                self.disk = (self.disk + 1).min(self.disks.len().saturating_sub(1));
                self.seg = 0;
                self.announce_selection();
            }
            WIN_KEY_MENU => self.open_menu(self.anchor()),
            code if code == WIN_KEY_F1 + 9 && mods & WIN_MOD_SHIFT != 0 => self.open_menu(self.anchor()),
            _ => return false,
        }
        true
    }

    /// Где открыть меню с клавиатуры: у выбранного отрезка.
    fn anchor(&self) -> (i32, i32) {
        (i32::MIN, i32::MIN)
    }

    pub fn click(&mut self, ctx: Ctx, area: Rect, x: i32, y: i32) -> bool {
        if self.confirm.is_some() {
            let Some(confirm) = &self.confirm else { return true };
            let ask = kit::Ask {
                icon: mini_ui::glyphicon::Icon::Partition,
                tone: Tone::Warn,
                title: &confirm.title,
                detail: &confirm.detail,
                text: &confirm.text,
                action: confirm.action,
                weight: Weight::Primary,
            };
            match kit::ask_hit(ctx, area, &ask, x, y) {
                Some(true) => self.execute(),
                Some(false) => self.confirm = None,
                None => {}
            }
            return true;
        }
        if let Some(dialog) = &self.dialog {
            let lay = dialog_layout(ctx, area, dialog);
            if lay.buttons[0].contains(x, y) {
                self.accept_dialog();
            } else if lay.buttons[1].contains(x, y) {
                self.dialog = None;
            } else if let Some(index) = lay.fields.iter().position(|(_, field)| field.contains(x, y)) {
                let kind = Self::field_kind(dialog, index).1;
                if let Some(dialog) = &mut self.dialog {
                    dialog.focus = index;
                    match kind {
                        FieldKind::Fs => dialog.fs = (dialog.fs + 1) % FS.len(),
                        FieldKind::Scheme => dialog.fs = 1 - dialog.fs.min(1),
                        _ => {}
                    }
                }
            }
            return true;
        }
        if let Some(rect) = self.menu_rect(ctx, area) {
            let entries = self.menu.as_ref().map(Self::entries).unwrap_or_default();
            let hit = kit::menu_hit(ctx, rect, &entries, x, y);
            drop(entries);
            match hit {
                Some(index) => self.pick(index),
                None => self.menu = None,
            }
            return true;
        }
        if let Some((_, action)) = self.plan(ctx, area).button.filter(|(rect, _)| rect.contains(x, y)) {
            println(&format!("compmgmt: disks: button {action}"));
            self.start(action);
            return true;
        }
        self.select_at(ctx, area, x, y)
    }

    fn select_at(&mut self, ctx: Ctx, area: Rect, x: i32, y: i32) -> bool {
        let plan = self.plan(ctx, area);
        for (index, (label, bar, rects)) in plan.rows.iter().enumerate() {
            if label.contains(x, y) || (rects.is_empty() && bar.contains(x, y)) {
                self.disk = index;
                self.seg = 0;
                self.announce_selection();
                return true;
            }
            if let Some(at) = rects.iter().position(|rect| rect.contains(x, y)) {
                self.disk = index;
                self.seg = at;
                self.announce_selection();
                return true;
            }
        }
        false
    }

    pub fn click_right(&mut self, ctx: Ctx, area: Rect, x: i32, y: i32) -> bool {
        if self.modal() {
            return self.click(ctx, area, x, y);
        }
        if self.select_at(ctx, area, x, y) {
            self.open_menu((x, y));
            return true;
        }
        false
    }

    pub fn hover(&mut self, ctx: Ctx, area: Rect, x: i32, y: i32) -> bool {
        let Some(rect) = self.menu_rect(ctx, area) else { return false };
        let entries = self.menu.as_ref().map(Self::entries).unwrap_or_default();
        let hit = kit::menu_hit(ctx, rect, &entries, x, y);
        drop(entries);
        if let (Some(index), Some(menu)) = (hit, self.menu.as_mut()) {
            if menu.selected != index {
                menu.selected = index;
                let item = &menu.items[index];
                self.note = (!item.why.is_empty()).then(|| format!("«{}» недоступно: {}", item.title.trim_end_matches('…'), item.why));
                return true;
            }
        }
        false
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FieldKind {
    Size,
    Fs,
    Label,
    Scheme,
}

struct DialogLayout {
    card: Rect,
    fields: Vec<(Rect, Rect)>,
    buttons: [Rect; 2],
}

fn dialog_layout(ctx: Ctx, area: Rect, dialog: &Dialog) -> DialogLayout {
    let w = ctx.px(520).min(area.w.saturating_sub(ctx.px(24)));
    let rows = dialog.fields() as u32;
    let row_h = ctx.px(44);
    let head = u32::from(ctx.face(Role::Heading).line) + u32::from(ctx.face(Role::Body).line) + ctx.px(20);
    let h = ctx.px(22) * 2 + head + rows * row_h + ctx.px(40) + ctx.px(34);
    let card = Rect::new(area.x + (area.w as i32 - w as i32) / 2, area.y + (area.h as i32 - h as i32) / 2, w, h);
    let pad = ctx.px(22) as i32;
    let label_w = ctx.px(170);
    let mut fields = Vec::new();
    let mut y = card.y + pad + head as i32;
    for _ in 0..rows {
        let label = Rect::new(card.x + pad, y, label_w, ctx.px(34));
        let field = Rect::new(label.right(), y, card.w.saturating_sub(label_w + pad as u32 * 2), ctx.px(34));
        fields.push((label, field));
        y += row_h as i32;
    }
    let bw = ctx.px(140);
    let by = card.bottom() - pad - ctx.px(34) as i32;
    let no = Rect::new(card.right() - pad - bw as i32, by, bw, ctx.px(34));
    let yes = Rect::new(no.x - ctx.px(8) as i32 - bw as i32, by, bw, ctx.px(34));
    DialogLayout { card, fields, buttons: [yes, no] }
}

/// Где открыть меню с клавиатуры: у выбранного отрезка.
fn keyboard_anchor(panel: &Panel, ctx: Ctx, area: Rect) -> (i32, i32) {
    let plan = panel.plan(ctx, area);
    plan.rows
        .get(panel.disk)
        .and_then(|(label, _, rects)| rects.get(panel.seg).or(Some(label)).copied())
        .map_or((area.x + 40, area.y + 40), |rect| (rect.x + ctx.px(20) as i32, rect.y + rect.h as i32 / 2))
}
