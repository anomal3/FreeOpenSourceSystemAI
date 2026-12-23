//! «Освободить место, занятое системой» (23.12): слоты A/B, которым
//! установщик до 14.12 отдавал по трети диска, ужимаются до нынешнего правила
//! ([`disk::gpt::slot_bytes`]), а место достаётся разделу состояния.
//!
//! # Как лежат разделы
//!
//! ```text
//! было:  ESP | A ............ | B ............ | состояние ......
//! стало: ESP | A . | B . | состояние ..............................
//! ```
//!
//! Состояние лежит **последним**, и расти ему можно только влево: начало
//! раздела обязано переехать. Содержимое btrfs при этом не двигается — см.
//! [`btrfs::Writer::extend_front`]. У состояния на ext2 (установки до 02.11)
//! так нельзя: место остаётся нераспределённым, на нём создают том.
//!
//! # Когда работает
//!
//! При загрузке, до монтирования корня и состояния: ни один раздел никем не
//! открыт. Просьба лежит на ESP, исполняет её ядро (`kernel/src/relayout.rs`).
//!
//! # Обрыв питания
//!
//! Правило одно: **пишется только туда, что нынешняя таблица разделов не
//! считает нужным**, а переключает состояния одна запись GPT, которая сама
//! переживает обрыв ([`disk::gpt::write_table`]). Шаги:
//!
//! 1. Том слота A во всю треть диска (его создал установщик; обновление пишет
//!    в слот образ, и такой том мал) переписывается файл за файлом в новый
//!    маленький том в хвосте раздела B, за содержимым B; сверяется. Таблица:
//!    A теперь там, B — только по своё содержимое.
//! 2. A копируется в начало области слотов, B — следом; каждая копия читается
//!    обратно и сверяется с источником. Оба источника целы. Таблица: оба
//!    слота на новых местах, одинаковые.
//! 3. Том состояния получает новое описание с началом сразу за слотами;
//!    прежнее описание цело. Таблица: состояние начинается там.
//!
//! Обрыв до записи таблицы — работает прежняя раскладка, после — новая; оба
//! слота загружаются в любой момент. [`run`] начинает с чтения диска и
//! продолжает с того места, где остановились, — отдельной отметки «какой шаг»
//! нет, и врать ей не о чем.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod clone;
#[cfg(test)]
mod tests;

use alloc::vec::Vec;
use core::fmt;

use disk::gpt::{self, Partition, Table};
use disk::{BlockDevice, zero_sectors};
use slots::Slot;

const MIB: u64 = 1024 * 1024;
/// Меньший выигрыш не стоит перезагрузки (и не хватит копиям суперблока).
pub const MIN_GAIN: u64 = 512 * MIB;
/// Размер слота округляется вверх: пересчёт после обрыва видит чуть другую
/// занятость и обязан получить то же число.
const SLOT_STEP: u64 = 256 * MIB;
const CHUNK: usize = 1024 * 1024;

/// Почему сделать нельзя. Ничего не записано.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Таблицы GPT нет или она не читается.
    NoTable,
    /// Нет одного из разделов: ESP, A, B, состояние.
    NotSlots,
    /// Между слотами и состоянием есть чужой раздел, или порядок другой.
    Foreign,
    /// Слоты уже обычного размера.
    Already,
    /// Работающий слот не читается как ext2.
    BadRoot,
    /// На диске не найти промежуточного места.
    NoRoom,
    /// В слоте лежит больше, чем поместится в новый.
    TooFull,
    /// Раздел состояния заполнен: новым описаниям тома негде лечь.
    StateFull,
    /// Том состояния не открывается на запись нашим писателем.
    StateBad,
}

impl Refusal {
    #[must_use]
    pub const fn russian(self) -> &'static str {
        match self {
            Self::NoTable => "таблица разделов GPT не читается",
            Self::NotSlots => "на этом диске нет двух слотов системы и раздела состояния",
            Self::Foreign => "разделы лежат не так, как их кладёт установщик FossAi: между слотами есть чужой раздел",
            Self::Already => "система уже занимает столько, сколько ей нужно",
            Self::BadRoot => "работающий слот системы не читается: проверьте диск",
            Self::NoRoom => "на диске не хватает места для безопасного переноса слотов",
            Self::TooFull => "вместе с системой лежат пакеты программ прежней установки: установите обновление системы и повторите",
            Self::StateFull => "раздел с вашими файлами заполнен: освободите хотя бы 100 МБ",
            Self::StateBad => "раздел с вашими файлами не открывается для изменения: проверьте диск",
        }
    }
}

/// Отказ посреди работы. Диск при этом в загружаемом состоянии.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Refused(Refusal),
    Disk(disk::Error),
    Ext2(ext2::Error),
    Btrfs(btrfs::Error),
    /// Записанное прочиталось другим.
    Verify,
}

impl From<disk::Error> for Error {
    fn from(err: disk::Error) -> Self {
        Self::Disk(err)
    }
}
impl From<ext2::Error> for Error {
    fn from(err: ext2::Error) -> Self {
        Self::Ext2(err)
    }
}
impl From<btrfs::Error> for Error {
    fn from(err: btrfs::Error) -> Self {
        Self::Btrfs(err)
    }
}
impl From<Refusal> for Error {
    fn from(why: Refusal) -> Self {
        Self::Refused(why)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(why) => f.write_str(why.russian()),
            Self::Disk(err) => write!(f, "диск: {err}"),
            Self::Ext2(err) => write!(f, "слот системы: {err}"),
            Self::Btrfs(err) => write!(f, "раздел состояния: {err}"),
            Self::Verify => f.write_str("записанное не совпало с исходным при проверке"),
        }
    }
}

/// Что сейчас делается — для экрана загрузки и для проверок обрыва.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Слот A переписывается в маленький том.
    Clone,
    /// Слоты копируются на новые места.
    Copy,
    /// Записана таблица разделов со слотами на новых местах.
    SlotsSwitched,
    /// Том состояния расширяется.
    State,
}

/// Было и станет, байты.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub slot_was: u64,
    pub slot_now: u64,
    pub state_was: u64,
    /// Размер раздела состояния после; равен прежнему, если том состояния
    /// влево не растёт (не btrfs) — тогда место станет нераспределённым.
    pub state_now: u64,
    pub freed: u64,
}

impl Plan {
    /// Место достанется разделу состояния (иначе — останется пустым).
    #[must_use]
    pub const fn state_grows(&self) -> bool {
        self.state_now > self.state_was
    }
}

/// Том ext2 в слоте.
#[derive(Clone, Copy, Debug)]
struct Root {
    /// Размер тома, секторов.
    sectors: u64,
    /// Занято файлами и каталогами, байт.
    used: u64,
    /// Из них пакеты в `/media`: до 14.12 установщик клал их в слот, хотя
    /// системе они не нужны и первое же обновление их там не оставляет.
    packages: u64,
}

impl Root {
    const fn system(&self) -> u64 {
        self.used.saturating_sub(self.packages)
    }
}

struct Survey {
    table: Table,
    sector: u64,
    a: Partition,
    b: Partition,
    state: Partition,
    /// Начало области слотов.
    region: u64,
    /// Новый размер слота, секторов.
    slot: u64,
    root_a: Option<Root>,
    root_b: Option<Root>,
    state_btrfs: bool,
    active: Slot,
}

fn root_at(dev: &mut dyn BlockDevice, part: &Partition) -> Option<Root> {
    let sector = u64::from(dev.sector_size());
    let fs = ext2::Ext2::mount(dev, part.first_lba).ok()?;
    let geometry = fs.geometry();
    let sectors = geometry.volume_bytes().div_ceil(sector);
    if sectors > part.range().sectors() {
        return None;
    }
    let mut raw = [0u8; 4096];
    let len = (2048 / sector).max(1) * sector;
    dev.read(part.first_lba, &mut raw[..len as usize]).ok()?;
    let free = u32::from_le_bytes([raw[1036], raw[1037], raw[1038], raw[1039]]);
    let used = geometry.data_bytes().saturating_sub(u64::from(free) * u64::from(geometry.block_size.bytes()));
    let mut packages = 0;
    if let Ok(media) = fs.resolve(dev, clone::PACKAGES) {
        for entry in fs.list(dev, &media).ok()? {
            packages += geometry.file_bytes(fs.inode(dev, entry.inode).ok()?.size);
        }
    }
    Some(Root { sectors, used, packages })
}

fn survey(dev: &mut dyn BlockDevice, active: Slot) -> Result<Survey, Error> {
    let (table, _) = gpt::read_either(dev).map_err(|_| Refusal::NoTable)?;
    let sector = u64::from(dev.sector_size());
    let step = gpt::alignment_sectors(sector as usize);
    let one = |kind| {
        let mut all = table.partitions.iter().filter(|part| part.type_guid == kind);
        match (all.next(), all.next()) {
            (Some(part), None) => Ok(*part),
            _ => Err(Refusal::NotSlots),
        }
    };
    let esp = one(gpt::ESP_TYPE)?;
    let a = one(gpt::FREEOS_ROOT_TYPE)?;
    let b = one(gpt::FREEOS_ROOT_B_TYPE)?;
    let state = one(gpt::FREEOS_STATE_TYPE)?;
    // Область слотов: от конца предыдущего чужого раздела до состояния.
    let previous = table
        .partitions
        .iter()
        .filter(|part| part.index != a.index && part.index != b.index && part.index != state.index)
        .filter(|part| part.first_lba < state.first_lba)
        .map(|part| part.last_lba)
        .max()
        .unwrap_or(0);
    let region = (previous + 1).div_ceil(step) * step;
    if previous == 0 || a.first_lba < region || b.first_lba < region || a.last_lba >= state.first_lba || b.last_lba >= state.first_lba {
        return Err(Refusal::Foreign.into());
    }
    let root_a = root_at(dev, &a);
    let root_b = root_at(dev, &b);
    let running = match active {
        Slot::A => root_a,
        Slot::B => root_b,
    }
    .ok_or(Refusal::BadRoot)?;
    let slot = gpt::slot_bytes(dev.sector_count() * sector, esp.range().sectors() * sector, running.system()).ok_or(Refusal::NoRoom)?;
    let slot = slot.div_ceil(SLOT_STEP) * SLOT_STEP / sector;
    let state_btrfs = btrfs::detect(dev, state.first_lba);
    Ok(Survey { table, sector, a, b, state, region, slot, root_a, root_b, state_btrfs, active })
}

impl Survey {
    /// Слоты уже стоят подряд с начала области, одинаковые.
    fn compact(&self) -> bool {
        self.a.first_lba == self.region
            && self.b.first_lba == self.a.last_lba + 1
            && self.a.range().sectors() == self.b.range().sectors()
    }

    /// Обычная раскладка с лишним местом в слотах или оборванный перенос.
    fn slots_to_move(&self) -> bool {
        let gain = self.state.first_lba.saturating_sub(self.region + 2 * self.slot) * self.sector;
        gain >= MIN_GAIN && !(self.compact() && self.a.range().sectors() <= self.slot + SLOT_STEP / self.sector)
    }

    /// Пустое место между слотами и состоянием, секторов, кратно мегабайту.
    fn gap(&self) -> u64 {
        let step = MIB / self.sector;
        self.state.first_lba.saturating_sub(self.a.last_lba.max(self.b.last_lba) + 1) / step * step
    }

    fn big(&self, root: Option<Root>) -> bool {
        root.is_some_and(|root| root.sectors > self.slot)
    }

    /// Куда лечь маленькой копии A: за содержимым B и за новыми местами обоих
    /// слотов. `(начало, секторов)`.
    fn scratch(&self, root: Root) -> Result<(u64, u64), Refusal> {
        let step = MIB / self.sector;
        // Пустому B остаётся мегабайт: раздел не бывает нулевым.
        let after_b = self.b.first_lba + self.root_b.map_or(step, |b| b.sectors.div_ceil(step) * step);
        let first = after_b.max(self.region + 2 * self.slot + SLOT_STEP / self.sector);
        let size = self.clone_sectors(root);
        if first < self.b.first_lba || first + size > self.b.last_lba + 1 {
            return Err(Refusal::NoRoom);
        }
        Ok((first, size))
    }

    /// Лягут ли `used` байт файлов в новый слот с запасом на описания.
    const fn fits(&self, used: u64) -> bool {
        used + used / 16 + 64 * MIB <= self.slot * self.sector
    }

    /// Запасной слот прежней установки не помещается вместе с пакетами — копия
    /// делается без них: программы из них давно стоят в `/opt`, а систему для
    /// отката держит сам слот.
    fn drops_packages(&self, root: Root) -> bool {
        !self.fits(root.used)
    }

    fn clone_sectors(&self, root: Root) -> u64 {
        let used = if self.drops_packages(root) { root.system() } else { root.used };
        let wanted = (used * 2 + 256 * MIB) / self.sector;
        (wanted.div_ceil(MIB / self.sector) * (MIB / self.sector)).min(self.slot)
    }

    /// Проверка всего, что можно проверить до первой записи.
    fn feasible(&self) -> Result<(), Refusal> {
        if !self.slots_to_move() {
            return Ok(());
        }
        // Обновление пишет в слот образ, и он мал; том B во всю треть диска
        // сюда попасть не мог — такой не трогаем.
        if self.big(self.root_b) {
            return Err(Refusal::TooFull);
        }
        let mut a = Placed::of(self.a.first_lba, self.root_a);
        if let Some(root) = self.root_a.filter(|_| self.big(self.root_a)) {
            if !self.fits(root.used) && (!self.fits(root.system()) || self.active == Slot::A) {
                return Err(Refusal::TooFull);
            }
            let (first, size) = self.scratch(root)?;
            a = Placed { first, sectors: size };
        }
        let b = Placed::of(self.b.first_lba, self.root_b);
        let (to_a, to_b) = (self.region, self.region + self.slot);
        // Новое место не должно накрывать ни одного живого источника (кроме
        // самого себя, если слот уже стоит на месте).
        // У пустого слота затирается первый мегабайт.
        let clear = |to: u64, len: u64, source: Placed| {
            let len = len.max(MIB / self.sector);
            source.sectors == 0 || to + len <= source.first || source.first + source.sectors <= to
        };
        let a_ok = a.first == to_a || clear(to_a, a.sectors, a) && clear(to_a, a.sectors, b);
        let b_ok = b.first == to_b || clear(to_b, b.sectors, b) && clear(to_b, b.sectors, a);
        if a_ok && b_ok { Ok(()) } else { Err(Refusal::NoRoom) }
    }
}

/// Содержимое слота на диске; `sectors == 0` — слот пуст.
#[derive(Clone, Copy)]
struct Placed {
    first: u64,
    sectors: u64,
}

impl Placed {
    fn of(first: u64, root: Option<Root>) -> Self {
        Self { first, sectors: root.map_or(0, |root| root.sectors) }
    }
}

/// Что получится: было → станет. Ничего не пишет.
pub fn plan(dev: &mut dyn BlockDevice, active: Slot) -> Result<Plan, Error> {
    let s = survey(dev, active)?;
    s.feasible()?;
    // Сколько держит система: от начала слотов до раздела состояния, поровну.
    // Длина самих разделов посреди оборванной работы — промежуточная, человеку
    // она ничего не скажет.
    let slot_was = (s.state.first_lba - s.region) / 2;
    let (slot_now, end) = if s.slots_to_move() {
        (s.slot, s.region + 2 * s.slot)
    } else {
        (s.a.range().sectors(), s.a.last_lba.max(s.b.last_lba) + 1)
    };
    let step = MIB / s.sector;
    let freed = s.state.first_lba.saturating_sub(end) / step * step * s.sector;
    // Только пустое место перед состоянием, которое ему не отдать, — не работа.
    if freed < MIN_GAIN || (!s.slots_to_move() && !s.state_btrfs) {
        return Err(Refusal::Already.into());
    }
    let state_was = s.state.range().sectors() * s.sector;
    Ok(Plan {
        slot_was: slot_was * s.sector,
        slot_now: slot_now * s.sector,
        state_was,
        state_now: if s.state_btrfs { state_was + freed } else { state_was },
        freed,
    })
}

/// Сделать (или доделать после обрыва). `show` получает шаг и промилле шага.
///
/// `active` — загруженный слот; он обязан быть подтверждён, а обновление не
/// должно ждать записи (проверяет вызывающий).
pub fn run(dev: &mut dyn BlockDevice, active: Slot, show: &mut dyn FnMut(Stage, u32)) -> Result<Plan, Error> {
    let plan = plan(dev, active)?;
    disk::check_device(dev)?;
    let mut s = survey(dev, active)?;
    if plan.state_grows() {
        rehearse(dev, &s, plan.freed)?;
    }
    if s.slots_to_move() {
        if let Some(root) = s.root_a.filter(|_| s.big(s.root_a)) {
            let (first, size) = s.scratch(root)?;
            clone::tree(dev, s.a.first_lba, first, size, s.drops_packages(root), &mut |permille| show(Stage::Clone, permille))?;
            edit(dev, &s.table, |part| {
                if part.index == s.a.index {
                    (part.first_lba, part.last_lba) = (first, first + size - 1);
                } else if part.index == s.b.index {
                    part.last_lba = first - 1;
                }
            })?;
            s = survey(dev, active)?;
            if s.big(s.root_a) {
                return Err(Error::Verify);
            }
            s.feasible()?;
        }
        let a = Placed::of(s.a.first_lba, s.root_a);
        let b = Placed::of(s.b.first_lba, s.root_b);
        let all = (a.sectors + b.sectors).max(1);
        let mut tell = |done: u64| show(Stage::Copy, (done.min(all) * 1000 / all) as u32);
        copy_root(dev, a, s.region, &mut |done| tell(done))?;
        copy_root(dev, b, s.region + s.slot, &mut |done| tell(a.sectors + done))?;
        let (region, slot) = (s.region, s.slot);
        edit(dev, &s.table, |part| {
            if part.index == s.a.index {
                (part.first_lba, part.last_lba) = (region, region + slot - 1);
            } else if part.index == s.b.index {
                (part.first_lba, part.last_lba) = (region + slot, region + 2 * slot - 1);
            }
        })?;
        show(Stage::SlotsSwitched, 1000);
        s = survey(dev, active)?;
    }
    let gap = s.gap();
    if s.state_btrfs && gap * s.sector >= btrfs::MIN_FRONT_GROWTH {
        show(Stage::State, 0);
        let mut writer = btrfs::Writer::open(dev, s.state.first_lba)?;
        writer.extend_front(dev, gap * s.sector)?;
        drop(writer);
        // Новый том обязан открываться раньше, чем на него укажет таблица.
        btrfs::Writer::open(dev, s.state.first_lba - gap)?;
        edit(dev, &s.table, |part| {
            if part.index == s.state.index {
                part.first_lba -= gap;
            }
        })?;
        show(Stage::State, 1000);
    }
    Ok(plan)
}

/// Репетиция последнего шага: [`btrfs::Writer::extend_front`] целиком, но
/// записи не доходят до диска. Полный или непонятный том отказывает здесь — до
/// того, как тронут хоть один слот.
fn rehearse(dev: &mut dyn BlockDevice, s: &Survey, delta: u64) -> Result<(), Refusal> {
    let mut dry = DryRun(dev);
    btrfs::Writer::open(&mut dry, s.state.first_lba)
        .and_then(|mut writer| writer.extend_front(&mut dry, delta))
        .map_err(|err| if err == btrfs::Error::NoSpace { Refusal::StateFull } else { Refusal::StateBad })
}

/// Устройство, на котором всё читается и ничего не пишется.
struct DryRun<'a>(&'a mut dyn BlockDevice);

impl BlockDevice for DryRun<'_> {
    fn sector_size(&self) -> u32 {
        self.0.sector_size()
    }
    fn sector_count(&self) -> u64 {
        self.0.sector_count()
    }
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> disk::Result<()> {
        self.0.read(lba, buf)
    }
    fn write(&mut self, _: u64, _: &[u8]) -> disk::Result<()> {
        Ok(())
    }
    fn flush(&mut self) -> disk::Result<()> {
        Ok(())
    }
}

/// Наименьший размер, до которого сожмётся раздел состояния (btrfs), и
/// нынешний, байты.
pub fn state_limits(dev: &mut dyn BlockDevice) -> Result<(u64, u64), Error> {
    let (_, state) = state_part(dev)?;
    let writer = btrfs::Writer::open(dev, state.first_lba)?;
    Ok((writer.min_bytes()?, state.range().sectors() * u64::from(dev.sector_size())))
}

/// Сжать раздел состояния до `bytes`: сначала том, потом раздел (обрыв между
/// ними оставляет раздел больше тома — и всё цело). Хвост — нераспределён.
pub fn shrink_state(dev: &mut dyn BlockDevice, bytes: u64) -> Result<(), Error> {
    let (table, state) = state_part(dev)?;
    let sector = u64::from(dev.sector_size());
    let sectors = bytes / MIB * MIB / sector;
    if sectors >= state.range().sectors() {
        return Err(Refusal::Already.into());
    }
    let mut writer = btrfs::Writer::open(dev, state.first_lba)?;
    if writer.total_bytes() > sectors * sector {
        writer.resize(dev, sectors * sector)?;
    }
    drop(writer);
    edit(dev, &table, |part| {
        if part.index == state.index {
            part.last_lba = part.first_lba + sectors - 1;
        }
    })
}

fn state_part(dev: &mut dyn BlockDevice) -> Result<(Table, Partition), Error> {
    let (table, _) = gpt::read_either(dev).map_err(|_| Refusal::NoTable)?;
    let state = *table.find(gpt::FREEOS_STATE_TYPE).ok_or(Refusal::NotSlots)?;
    if !btrfs::detect(dev, state.first_lba) {
        return Err(Error::Btrfs(btrfs::Error::Unsupported));
    }
    Ok((table, state))
}

/// Записать таблицу с правкой — единственный способ что-то переключить.
/// Всё записанное раньше к этому времени уже на носителе (`flush`).
fn edit(dev: &mut dyn BlockDevice, table: &Table, mut change: impl FnMut(&mut Partition)) -> Result<(), Error> {
    dev.flush()?;
    let mut parts: Vec<Partition> = table.partitions.clone();
    for part in &mut parts {
        change(part);
    }
    gpt::write_table(dev, table.disk_guid, &parts)?;
    Ok(())
}

/// Том слота — на новое место, со сверкой. Пустой слот — затёртое начало:
/// остаток прежнего тома там приняли бы за систему.
fn copy_root(dev: &mut dyn BlockDevice, from: Placed, to: u64, tell: &mut dyn FnMut(u64)) -> Result<(), Error> {
    let sector = u64::from(dev.sector_size());
    if from.sectors == 0 {
        zero_sectors(dev, to, MIB / sector)?;
        dev.flush()?;
        return Ok(());
    }
    if from.first == to {
        return Ok(());
    }
    let mut buffer = clone::zeroed(CHUNK)?;
    let mut back = clone::zeroed(CHUNK)?;
    let step = CHUNK as u64 / sector;
    let mut pass = |dev: &mut dyn BlockDevice, check: bool| -> Result<(), Error> {
        let mut done = 0;
        while done < from.sectors {
            let count = (from.sectors - done).min(step);
            let len = (count * sector) as usize;
            dev.read(from.first + done, &mut buffer[..len])?;
            if check {
                dev.read(to + done, &mut back[..len])?;
                if buffer[..len] != back[..len] {
                    return Err(Error::Verify);
                }
            } else {
                dev.write(to + done, &buffer[..len])?;
            }
            done += count;
            tell(if check { (from.sectors + done) / 2 } else { done / 2 });
        }
        dev.flush()?;
        Ok(())
    };
    pass(dev, false)?;
    pass(dev, true)
}
