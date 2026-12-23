//! Перенос на дисках «как у людей» (32 ГиБ, 100 ГиБ, 1 ТиБ) в разреженной
//! памяти, с обрывом питания на записях.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use alloc::{boxed::Box, format};
use std::collections::HashMap;

use disk::gpt::{self, PartitionSpec, Range};
use disk::guid::Guid;
use disk::{BlockDevice, fat32};
use slots::Slot;

use super::*;

const GIB: u64 = 1024 * MIB;
const PAGE: usize = 64 * 1024;

#[derive(Clone)]
enum Op {
    Write(u64, Vec<u8>),
    Flush,
}

/// Разреженный диск; по просьбе записывает журнал записей.
#[derive(Clone)]
struct Sparse {
    pages: HashMap<u64, Arc<Box<[u8]>>>,
    sectors: u64,
    log: Option<Vec<Op>>,
}

impl Sparse {
    fn new(bytes: u64) -> Self {
        Self { pages: HashMap::new(), sectors: bytes / 512, log: None }
    }

    fn put(&mut self, lba: u64, buf: &[u8]) {
        let mut at = lba * 512;
        let mut rest = buf;
        while !rest.is_empty() {
            let (page, within) = (at / PAGE as u64, (at % PAGE as u64) as usize);
            let take = rest.len().min(PAGE - within);
            let piece = &rest[..take];
            if self.pages.contains_key(&page) || piece.iter().any(|&byte| byte != 0) {
                let slot = self.pages.entry(page).or_insert_with(|| Arc::new(vec![0u8; PAGE].into_boxed_slice()));
                Arc::make_mut(slot)[within..within + take].copy_from_slice(piece);
            }
            at += take as u64;
            rest = &rest[take..];
        }
    }

    fn apply(&mut self, op: &Op) {
        if let Op::Write(lba, data) = op {
            self.put(*lba, data);
        }
    }
}

impl BlockDevice for Sparse {
    fn sector_size(&self) -> u32 {
        512
    }
    fn sector_count(&self) -> u64 {
        self.sectors
    }
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> disk::Result<()> {
        if lba + buf.len() as u64 / 512 > self.sectors {
            return Err(disk::Error::OutOfRange);
        }
        let mut at = lba * 512;
        let mut done = 0;
        while done < buf.len() {
            let (page, within) = (at / PAGE as u64, (at % PAGE as u64) as usize);
            let take = (buf.len() - done).min(PAGE - within);
            match self.pages.get(&page) {
                Some(data) => buf[done..done + take].copy_from_slice(&data[within..within + take]),
                None => buf[done..done + take].fill(0),
            }
            at += take as u64;
            done += take;
        }
        Ok(())
    }
    fn write(&mut self, lba: u64, buf: &[u8]) -> disk::Result<()> {
        if lba + buf.len() as u64 / 512 > self.sectors {
            return Err(disk::Error::OutOfRange);
        }
        if let Some(log) = &mut self.log {
            log.push(Op::Write(lba, buf.to_vec()));
        }
        self.put(lba, buf);
        Ok(())
    }
    fn flush(&mut self) -> disk::Result<()> {
        if let Some(log) = &mut self.log {
            log.push(Op::Flush);
        }
        Ok(())
    }
}

type Files = Vec<(String, Vec<u8>)>;

fn system(tag: u8) -> Files {
    let mut out = vec![(String::from("os-release"), format!("version=0.9.{tag}\n").into_bytes())];
    for index in 0..40usize {
        let len = 1 + index * index * 1500;
        out.push((format!("bin/prog{index}"), (0..len).map(|at| (at * 7 + index) as u8 ^ tag).collect()));
    }
    for index in 0..200usize {
        out.push((format!("usr/share/icons/set{}/icon{index}.svg", index % 7), format!("<svg {tag} {index}>").into_bytes()));
    }
    out
}

fn fill_root(dev: &mut Sparse, first: u64, sectors: u64, files: &Files) {
    let options = ext2::FormatOptions { label: "FreeOS", uuid: [7; 16], time: 1_790_000_000 };
    let mut fs = ext2::format(dev, first, sectors, &options).unwrap();
    for dir in ["etc", "home", "var", "opt", "root", "media"] {
        fs.create_dir_path(dev, dir, 0o755, 0, 0).unwrap();
    }
    for (path, data) in files {
        let mode = if path.starts_with("bin/") { 0o755 } else { 0o644 };
        fs.write_file_path(dev, path, data, mode, 0, 0).unwrap();
    }
    fs.flush_everywhere(dev).unwrap();
}

/// Как лежит слот до переноса.
#[derive(Clone, Copy, PartialEq)]
enum Content {
    Empty,
    /// Установщик: том во весь раздел.
    Whole,
    /// Обновление: образ, маленький том.
    Image,
}

struct Machine {
    disk: Sparse,
    a: Files,
    b: Files,
    state: Vec<u8>,
}

/// Диск, размеченный установщиком до 14.12: слоты по трети.
fn machine(disk_bytes: u64, a: Content, b: Content, ext2_state: bool) -> Machine {
    let mut dev = Sparse::new(disk_bytes);
    let third = (disk_bytes - 600 * MIB) / 3;
    let layout = gpt::plan(dev.sectors, 512, 512 * MIB, gpt::Scheme::Slots { slot_bytes: third }).unwrap();
    let (root_a, root_b, state) = (layout.root.unwrap(), layout.root_b.unwrap(), layout.state.unwrap());
    let spec = |type_guid, salt: u8, range: Range, name| PartitionSpec {
        type_guid,
        unique_guid: Guid::from_entropy([salt; 16]),
        first_lba: range.first_lba,
        last_lba: range.last_lba,
        attributes: 0,
        name,
    };
    gpt::write(
        &mut dev,
        Guid::from_entropy([9; 16]),
        &[
            spec(gpt::ESP_TYPE, 1, layout.esp, "FreeOS ESP"),
            spec(gpt::FREEOS_ROOT_TYPE, 2, root_a, "FreeOS root A"),
            spec(gpt::FREEOS_ROOT_B_TYPE, 3, root_b, "FreeOS root B"),
            spec(gpt::FREEOS_STATE_TYPE, 4, state, "FreeOS state"),
        ],
    )
    .unwrap();
    let stamp = fat32::Timestamp::new(2026, 12, 1, 0, 0, 0);
    let mut esp = fat32::format(&mut dev, layout.esp, &fat32::FormatOptions { label: "ESP", volume_id: 1, timestamp: stamp }).unwrap();
    esp.write_file_path(&mut dev, "kernel-a.elf", b"kernel").unwrap();
    esp.finish(&mut dev).unwrap();
    let files = [system(1), system(2)];
    for (content, range, files) in [(a, root_a, &files[0]), (b, root_b, &files[1])] {
        match content {
            Content::Empty => {}
            Content::Whole => fill_root(&mut dev, range.first_lba, range.sectors(), files),
            Content::Image => fill_root(&mut dev, range.first_lba, 300 * MIB / 512, files),
        }
    }
    let data: Vec<u8> = (0..12 * MIB as usize).map(|at| (at / 4096) as u8 ^ (at * 13) as u8).collect();
    if ext2_state {
        let mut fs = ext2::format(&mut dev, state.first_lba, state.sectors(), &ext2::FormatOptions { label: "state", uuid: [8; 16], time: 1 }).unwrap();
        fs.write_file_path(&mut dev, "home/roman/doc.bin", &data, 0o600, 1000, 1000).unwrap();
        fs.flush_everywhere(&mut dev).unwrap();
    } else {
        btrfs::format(&mut dev, state.first_lba, state.sectors(), &btrfs::FormatOptions { label: "FREEOS-STATE", uuid: [8; 16], time: 1 }).unwrap();
        let mut writer = btrfs::Writer::open(&mut dev, state.first_lba).unwrap();
        let attrs = btrfs::Attributes { mode: 0o600, uid: 1000, gid: 1000, time: 1 };
        writer.create_file(&mut dev, 256, "doc.bin", &data, &attrs).unwrap();
        writer.commit(&mut dev).unwrap();
    }
    let [a, b] = files;
    Machine { disk: dev, a, b, state: data }
}

fn part(dev: &mut Sparse, kind: Guid) -> Range {
    gpt::read_either(dev).expect("таблица разделов").0.find(kind).expect("раздел").range()
}

fn expect_root(dev: &mut Sparse, kind: Guid, files: &Files, when: &str) {
    let range = part(dev, kind);
    let fs = ext2::Ext2::mount(dev, range.first_lba).unwrap_or_else(|err| panic!("{when}: слот не монтируется: {err}"));
    assert!(fs.geometry().volume_bytes() <= range.bytes(512), "{when}: том больше раздела");
    for (path, data) in files {
        let node = fs.resolve(dev, path).unwrap_or_else(|err| panic!("{when}: {path}: {err}"));
        assert!(fs.read_file(dev, &node).unwrap() == *data, "{when}: {path} не тот");
        assert_eq!(node.mode, if path.starts_with("bin/") { 0o755 } else { 0o644 }, "{when}: {path}: права");
    }
}

fn expect_state(dev: &mut Sparse, data: &[u8], when: &str) -> u64 {
    let range = part(dev, gpt::FREEOS_STATE_TYPE);
    let mut fs = btrfs::Btrfs::mount(dev, range.first_lba).unwrap_or_else(|err| panic!("{when}: состояние не монтируется: {err}"));
    assert!(fs.usage().0 <= range.bytes(512), "{when}: том состояния больше раздела");
    let node = fs.resolve(dev, "/doc.bin").unwrap();
    assert!(fs.read_file(dev, &node).unwrap() == data, "{when}: файл человека не тот");
    let report = fs.check(dev).unwrap();
    assert!(report.is_clean(), "{when}: {:?}", report.problems);
    fs.usage().0
}

fn quiet(_: Stage, _: u32) {}

/// Раскладка после: слоты маленькие и рядом, состояние — всё остальное.
fn expect_final(dev: &mut Sparse, slot: u64, when: &str) {
    let (a, b, state) = (part(dev, gpt::FREEOS_ROOT_TYPE), part(dev, gpt::FREEOS_ROOT_B_TYPE), part(dev, gpt::FREEOS_STATE_TYPE));
    assert_eq!((a.bytes(512), b.bytes(512)), (slot, slot), "{when}");
    assert_eq!((b.first_lba, state.first_lba), (a.last_lba + 1, b.last_lba + 1), "{when}: разделы не подряд");
    assert_eq!(a.first_lba, part(dev, gpt::ESP_TYPE).last_lba + 1, "{when}");
}

#[test]
fn every_kind_of_installation_ends_compact() {
    for (active, a, b) in [
        (Slot::A, Content::Whole, Content::Empty),
        (Slot::B, Content::Whole, Content::Image),
        (Slot::A, Content::Whole, Content::Image),
        (Slot::A, Content::Image, Content::Image),
        (Slot::B, Content::Image, Content::Image),
        (Slot::B, Content::Empty, Content::Image),
    ] {
        let when = format!("загружен {}, A {}, B {}", active.name(), a as u8, b as u8);
        let mut m = machine(32 * GIB, a, b, false);
        let planned = plan(&mut m.disk, active).unwrap_or_else(|err| panic!("{when}: {err}"));
        assert_eq!(planned.slot_now, 2 * GIB, "{when}");
        assert!(planned.freed > 16 * GIB && planned.state_now == planned.state_was + planned.freed, "{when}: {planned:?}");
        run(&mut m.disk, active, &mut quiet).unwrap_or_else(|err| panic!("{when}: {err}"));
        expect_final(&mut m.disk, 2 * GIB, &when);
        for (content, kind, files) in [(a, gpt::FREEOS_ROOT_TYPE, &m.a), (b, gpt::FREEOS_ROOT_B_TYPE, &m.b)] {
            if content == Content::Empty {
                let range = part(&mut m.disk, kind);
                assert!(ext2::Ext2::mount(&mut m.disk, range.first_lba).is_err(), "{when}: в пустом слоте нашёлся том");
            } else {
                expect_root(&mut m.disk, kind, files, &when);
            }
        }
        // Том считает секторами по 4 КиБ, раздел — по 512 байт.
        assert_eq!(expect_state(&mut m.disk, &m.state, &when), planned.state_now / 4096 * 4096, "{when}");
        // Второй раз делать нечего.
        assert_eq!(plan(&mut m.disk, active), Err(Error::Refused(Refusal::Already)), "{when}");
    }
}

#[test]
fn a_big_disk_moves_the_far_superblock_copy_too() {
    // 1 ТиБ: у слота в треть диска таблица групп в десятки блоков, а третья
    // копия суперблока btrfs (256 ГиБ) попадает внутрь тома.
    let mut m = machine(1024 * GIB, Content::Whole, Content::Image, false);
    let planned = plan(&mut m.disk, Slot::B).unwrap();
    assert_eq!(planned.slot_now, 5 * GIB);
    run(&mut m.disk, Slot::B, &mut quiet).unwrap();
    expect_final(&mut m.disk, 5 * GIB, "1 ТиБ");
    expect_root(&mut m.disk, gpt::FREEOS_ROOT_TYPE, &m.a, "1 ТиБ");
    expect_root(&mut m.disk, gpt::FREEOS_ROOT_B_TYPE, &m.b, "1 ТиБ");
    assert_eq!(expect_state(&mut m.disk, &m.state, "1 ТиБ"), planned.state_now / 4096 * 4096);
}

#[test]
fn an_ext2_state_keeps_its_place_and_the_room_stays_free() {
    let mut m = machine(32 * GIB, Content::Image, Content::Image, true);
    let was = part(&mut m.disk, gpt::FREEOS_STATE_TYPE);
    let planned = plan(&mut m.disk, Slot::A).unwrap();
    assert!(!planned.state_grows());
    run(&mut m.disk, Slot::A, &mut quiet).unwrap();
    assert_eq!(part(&mut m.disk, gpt::FREEOS_STATE_TYPE), was);
    let map = disk::diskmap::Map::read(&mut m.disk).unwrap();
    let free: u64 = map
        .segments()
        .iter()
        .map(|segment| match segment {
            disk::diskmap::Segment::Free { first_lba, last_lba } => (last_lba - first_lba + 1) * 512,
            disk::diskmap::Segment::Part(_) => 0,
        })
        .sum();
    assert_eq!(free, planned.freed);
    assert_eq!(plan(&mut m.disk, Slot::A), Err(Error::Refused(Refusal::Already)));
}

#[test]
fn what_cannot_be_done_is_refused_without_a_write() {
    // Новая раскладка — уже нужного размера.
    let mut dev = machine(32 * GIB, Content::Image, Content::Image, false).disk;
    run(&mut dev, Slot::A, &mut quiet).unwrap();
    dev.log = Some(Vec::new());
    assert_eq!(run(&mut dev, Slot::A, &mut quiet), Err(Error::Refused(Refusal::Already)));
    assert!(dev.log.as_ref().unwrap().is_empty());
    // Чужой раздел между слотами и состоянием.
    let mut dev = machine(32 * GIB, Content::Image, Content::Image, false).disk;
    let (table, _) = gpt::read_either(&mut dev).unwrap();
    let b = *table.find(gpt::FREEOS_ROOT_B_TYPE).unwrap();
    let mut parts = table.partitions.clone();
    parts.iter_mut().find(|p| p.index == b.index).unwrap().last_lba -= 4096;
    parts.push(Partition { index: 9, type_guid: disk::diskmap::LINUX_DATA_TYPE, unique_guid: Guid::from_entropy([5; 16]), first_lba: b.last_lba - 2047, ..b });
    gpt::write_table(&mut dev, table.disk_guid, &parts).unwrap();
    dev.log = Some(Vec::new());
    assert_eq!(run(&mut dev, Slot::A, &mut quiet), Err(Error::Refused(Refusal::Foreign)));
    assert!(dev.log.as_ref().unwrap().is_empty());
    // Работающий слот пуст.
    let mut dev = machine(32 * GIB, Content::Image, Content::Empty, false).disk;
    assert_eq!(plan(&mut dev, Slot::B), Err(Error::Refused(Refusal::BadRoot)));
}

/// Раздел состояния, забитый до отказа (и почти до отказа): либо сделано, либо
/// отказ без единой записи — но не половина.
#[test]
fn a_full_state_is_refused_before_anything_or_carried_through() {
    let attrs = btrfs::Attributes { mode: 0o600, uid: 1000, gid: 1000, time: 1 };
    let mut refused = 0;
    for spare in [0usize, 1, 40] {
        let mut m = machine(14 * GIB, Content::Whole, Content::Image, false);
        let first = part(&mut m.disk, gpt::FREEOS_STATE_TYPE).first_lba;
        let mut writer = btrfs::Writer::open(&mut m.disk, first).unwrap();
        // Крупным — почти всё, дальше мелочью: кончаются и куски, и метаданные.
        let zeros = vec![0u8; 64 * MIB as usize];
        let mut index = 0;
        'fill: for size in [64 * MIB as usize, 4 * MIB as usize, 64 * 1024, 4096, 1500] {
            let mut full = 0;
            loop {
                let done = writer.create_file(&mut m.disk, 256, &format!("fill{index}"), &zeros[..size], &attrs).and_then(|_| if index % 16 == 0 || size > MIB as usize { writer.commit(&mut m.disk) } else { Ok(()) });
                index += 1;
                if done.is_err() {
                    writer = btrfs::Writer::open(&mut m.disk, first).unwrap();
                    full += 1;
                    if full > 1 {
                        continue 'fill;
                    }
                }
            }
        }
        for at in 0..spare {
            if writer.unlink(&mut m.disk, 256, &format!("fill{at}"), 1).is_ok() {
                writer.commit(&mut m.disk).unwrap();
            }
        }
        drop(writer);
        let before = m.disk.pages.clone();
        match run(&mut m.disk, Slot::B, &mut quiet) {
            Ok(_) => expect_final(&mut m.disk, 2 * GIB, "полный том"),
            Err(err) => {
                assert_eq!(err, Error::Refused(Refusal::StateFull), "запас {spare}");
                assert!(before.len() == m.disk.pages.len() && before.iter().all(|(at, page)| m.disk.pages[at] == *page), "отказ после записи");
                refused += 1;
            }
        }
        expect_root(&mut m.disk, gpt::FREEOS_ROOT_TYPE, &m.a, "полный том");
        expect_root(&mut m.disk, gpt::FREEOS_ROOT_B_TYPE, &m.b, "полный том");
        expect_state(&mut m.disk, &m.state, "полный том");
        std::println!("запас {spare}: файлов {index}, отказов {refused}");
    }
    assert!(refused < 3, "с запасом в сорок файлов по 64 МиБ обязано пройти");
}

/// Том состояния с испорченным деревом: отказ до того, как тронуты слоты.
#[test]
fn a_damaged_state_is_refused_before_anything() {
    let mut m = machine(32 * GIB, Content::Whole, Content::Image, false);
    let first = part(&mut m.disk, gpt::FREEOS_STATE_TYPE).first_lba;
    // Второй мегабайт и дальше: системный кусок и метаданные; суперблок цел.
    m.disk.write(first + 2048, &vec![0xA5; 24 * MIB as usize]).unwrap();
    m.disk.log = Some(Vec::new());
    assert_eq!(run(&mut m.disk, Slot::B, &mut quiet), Err(Error::Refused(Refusal::StateBad)));
    assert!(m.disk.log.as_ref().unwrap().is_empty());
}

/// Установка до 14.12: в слоте A вместе с системой лежат гигабайты пакетов.
#[test]
fn packages_of_an_old_installation_do_not_count_as_the_system() {
    let build = |active_a: bool| {
        let mut m = machine(32 * GIB, Content::Empty, if active_a { Content::Empty } else { Content::Image }, false);
        let a = part(&mut m.disk, gpt::FREEOS_ROOT_TYPE);
        fill_root(&mut m.disk, a.first_lba, a.sectors(), &m.a);
        let mut fs = ext2::Editor::open(&mut m.disk, a.first_lba).unwrap();
        let block = vec![7u8; 256 * MIB as usize];
        for index in 0..12 {
            fs.write_file_path(&mut m.disk, &format!("media/pack{index}.fpk"), &block, 0o644, 0, 0).unwrap();
        }
        fs.flush_everywhere(&mut m.disk).unwrap();
        m
    };
    // Работает обновлённый слот B: запасной A переезжает без пакетов.
    let mut m = build(false);
    assert_eq!(plan(&mut m.disk, Slot::B).unwrap().slot_now, 2 * GIB);
    run(&mut m.disk, Slot::B, &mut quiet).unwrap();
    expect_final(&mut m.disk, 2 * GIB, "пакеты");
    expect_root(&mut m.disk, gpt::FREEOS_ROOT_TYPE, &m.a, "пакеты");
    expect_root(&mut m.disk, gpt::FREEOS_ROOT_B_TYPE, &m.b, "пакеты");
    expect_state(&mut m.disk, &m.state, "пакеты");
    let a = part(&mut m.disk, gpt::FREEOS_ROOT_TYPE);
    let fs = ext2::Ext2::mount(&mut m.disk, a.first_lba).unwrap();
    let media = fs.resolve(&mut m.disk, "media").unwrap();
    assert!(fs.list(&mut m.disk, &media).unwrap().is_empty());
    // Работает сам A с пакетами: выбросить их молча нельзя — отказ без записи.
    let mut m = build(true);
    m.disk.log = Some(Vec::new());
    assert_eq!(run(&mut m.disk, Slot::A, &mut quiet), Err(Error::Refused(Refusal::TooFull)));
    assert!(m.disk.log.as_ref().unwrap().is_empty());
}

#[test]
fn the_state_shrinks_and_leaves_free_room() {
    let mut m = machine(32 * GIB, Content::Image, Content::Image, false);
    let (min, now) = state_limits(&mut m.disk).unwrap();
    assert!(min < 2 * GIB && now > 10 * GIB, "{min} {now}");
    shrink_state(&mut m.disk, 4 * GIB).unwrap();
    assert_eq!(part(&mut m.disk, gpt::FREEOS_STATE_TYPE).bytes(512), 4 * GIB);
    assert_eq!(expect_state(&mut m.disk, &m.state, "после сжатия"), 4 * GIB);
    assert_eq!(shrink_state(&mut m.disk, 4 * GIB), Err(Error::Refused(Refusal::Already)));
}

/// Псевдослучайность без внешних крейтов.
fn next(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

/// Обрыв питания: до `cut` всё на диске, из записей после последнего `flush`
/// — произвольная часть (кэш диска пишет их в любом порядке).
fn power_cuts(active: Slot, a: Content, b: Content) {
    let m = machine(32 * GIB, a, b, false);
    let mut dev = m.disk.clone();
    dev.log = Some(Vec::new());
    run(&mut dev, active, &mut quiet).unwrap();
    let ops = dev.log.take().unwrap();
    let last = m.disk.sectors - 40;
    // Каждая запись рядом с таблицей разделов и сотня равномерно.
    let table: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter(|(_, op)| matches!(op, Op::Write(lba, _) if *lba < 34 || *lba > last))
        .map(|(at, _)| at)
        .collect();
    assert!(table.len() >= 10, "таблица записана {} раз", table.len());
    let step = (ops.len() / 60).max(1);
    let mut cuts: Vec<usize> = (0..=ops.len()).step_by(step).collect();
    for &at in &table {
        cuts.extend([at, at + 1, at + 2]);
    }
    cuts.retain(|&at| at <= ops.len());
    cuts.sort_unstable();
    cuts.dedup();

    let mut seed = 0x1234_5678_9ABC_DEF1u64;
    // Надёжно записанное: всё до последнего flush перед обрывом.
    let mut solid = m.disk.clone();
    let mut solid_to = 0;
    for &cut in &cuts {
        let flushed = ops[..cut].iter().rposition(|op| matches!(op, Op::Flush)).map_or(0, |at| at + 1);
        for op in &ops[solid_to..flushed.max(solid_to)] {
            solid.apply(op);
        }
        solid_to = flushed.max(solid_to);
        for all in [true, false] {
            let mut dev = solid.clone();
            for op in &ops[solid_to..cut] {
                if all || next(&mut seed) % 2 == 0 {
                    dev.apply(op);
                }
            }
            let when = format!("загружен {}, обрыв после {cut} из {} ({})", active.name(), ops.len(), if all { "все" } else { "часть" });
            let check = |dev: &mut Sparse, when: &str| {
                if a != Content::Empty {
                    expect_root(dev, gpt::FREEOS_ROOT_TYPE, &m.a, when);
                }
                if b != Content::Empty {
                    expect_root(dev, gpt::FREEOS_ROOT_B_TYPE, &m.b, when);
                }
                expect_state(dev, &m.state, when)
            };
            // Машина загружается: оба слота и файлы человека на месте.
            check(&mut dev, &when);
            // И доделывает работу.
            match run(&mut dev, active, &mut quiet) {
                Ok(_) | Err(Error::Refused(Refusal::Already)) => {}
                Err(err) => panic!("{when}: повтор: {err}"),
            }
            expect_final(&mut dev, 2 * GIB, &when);
            check(&mut dev, &format!("{when}, доделано"));
        }
    }
}

#[test]
fn a_power_cut_anywhere_keeps_a_fresh_installation_bootable() {
    power_cuts(Slot::A, Content::Whole, Content::Empty);
}

#[test]
fn a_power_cut_anywhere_keeps_an_updated_installation_bootable() {
    power_cuts(Slot::B, Content::Whole, Content::Image);
}

#[test]
fn a_power_cut_anywhere_keeps_a_twice_updated_installation_bootable() {
    power_cuts(Slot::A, Content::Image, Content::Image);
}

/// Образ для `btrfs check` из Linux: `RELAYOUT_DUMP=<файл>` — раздел
/// состояния после переноса, без хвоста пустых страниц.
#[test]
#[ignore = "пишет образ в файл из RELAYOUT_DUMP"]
fn dump_the_state_for_linux() {
    use std::io::{Seek, SeekFrom, Write};
    let path = std::env::var("RELAYOUT_DUMP").expect("RELAYOUT_DUMP");
    let mut m = machine(32 * GIB, Content::Whole, Content::Image, false);
    run(&mut m.disk, Slot::B, &mut quiet).unwrap();
    let range = part(&mut m.disk, gpt::FREEOS_STATE_TYPE);
    let mut writer = btrfs::Writer::open(&mut m.disk, range.first_lba).unwrap();
    let attrs = btrfs::Attributes { mode: 0o600, uid: 1000, gid: 1000, time: 2 };
    writer.create_file(&mut m.disk, 256, "after.bin", &m.state, &attrs).unwrap();
    writer.commit(&mut m.disk).unwrap();
    drop(writer);
    // Страницы списком «смещение, байты»: разреженный файл собирает Linux.
    let mut out = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let (first, end) = (range.first_lba * 512, (range.last_lba + 1) * 512);
    out.write_all(&(end - first).to_le_bytes()).unwrap();
    let mut pages: Vec<_> = m.disk.pages.iter().collect();
    pages.sort_unstable_by_key(|(at, _)| **at);
    for (at, data) in pages {
        let start = at * PAGE as u64;
        if start + PAGE as u64 <= first || start >= end {
            continue;
        }
        let skip = first.saturating_sub(start) as usize;
        let take = (end - start).min(PAGE as u64) as usize;
        out.write_all(&(start + skip as u64 - first).to_le_bytes()).unwrap();
        out.write_all(&((take - skip) as u64).to_le_bytes()).unwrap();
        out.write_all(&data[skip..take]).unwrap();
    }
    let _ = out.seek(SeekFrom::Current(0));
}
