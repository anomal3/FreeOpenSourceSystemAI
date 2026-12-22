//! Тесты NTFS на образе, который собрала **Windows** (Windows PE из
//! Windows Server 2022: `diskpart` → `format fs=ntfs quick`, файлы через
//! `xcopy`, `compact /c`, `fsutil sparse`, `fsutil hardlink`, `mklink`,
//! потоки ADS, 1500 файлов в одном каталоге), диск 64 МиБ, MBR, раздел с
//! сектора 128. Содержимое файлов — по тем же формулам, что здесь
//! (`lines`, `noise`).
//!
//! Записанное нами проверяется своим же чтением здесь и `chkdsk` Windows
//! снаружи: `NTFS_OUT=<каталог> cargo test -p disk ntfs` сохраняет образы
//! после записи (`mutate.raw`, `regrow.raw`; см. записку дня).

use std::io::Read as _;
use std::string::{String, ToString};
use std::vec::Vec;
use std::{format, vec};

use super::*;
use crate::MemDisk;

const FIXTURE: &[u8] = include_bytes!("../../testdata/ntfs-win.img.gz");
const BASE: u64 = 128;
const SECTORS: u64 = 128_896;
const NOW: u64 = 1_797_000_000;
const TEXT: &str = "Съешь же ещё этих мягких французских булок, да выпей чаю";

fn image() -> Vec<u8> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(FIXTURE).read_to_end(&mut out).unwrap();
    out
}

fn open(bytes: Vec<u8>) -> Volume<MemDisk> {
    Volume::mount(MemDisk::from_vec(bytes).unwrap(), BASE, SECTORS, false).unwrap()
}

fn path(volume: &mut Volume<MemDisk>, path: &str) -> Node {
    let mut node = volume.root().unwrap();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        node = volume.lookup(&node, part).unwrap_or_else(|e| panic!("{path}: {part}: {e}"));
    }
    node
}

fn read_all(volume: &mut Volume<MemDisk>, node: &Node) -> Vec<u8> {
    let mut buf = vec![0u8; node.size() as usize];
    let mut done = 0;
    // Кусками неровной длины — через границы кластеров и единиц сжатия.
    while done < buf.len() {
        let take = (buf.len() - done).min(100_003);
        let got = volume.read(node, done as u64, &mut buf[done..done + take]).unwrap();
        assert_eq!(got, take);
        done += got;
    }
    buf
}

fn cat(volume: &mut Volume<MemDisk>, p: &str) -> Vec<u8> {
    let node = path(volume, p);
    read_all(volume, &node)
}

fn lines(count: usize, word: &str) -> Vec<u8> {
    let mut out = String::new();
    for i in 0..count {
        out.push_str(&format!("line {i:08}: {word}\r\n"));
    }
    out.into_bytes()
}

fn noise(n: usize, seed: u32) -> Vec<u8> {
    let mut x = seed;
    (0..n)
        .map(|_| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (x >> 16) as u8
        })
        .collect()
}

fn mixed() -> Vec<u8> {
    let mut v = lines(20000, TEXT);
    v.extend(noise(262_144, 7));
    v.extend(lines(20000, "tail"));
    v
}

fn names(volume: &mut Volume<MemDisk>, p: &str) -> Vec<String> {
    let dir = path(volume, p);
    let mut out: Vec<String> = volume.list(&dir).unwrap().into_iter().map(|n| n.name).collect();
    out.sort();
    out
}

/// Сохранить образ для `chkdsk` Windows (`NTFS_OUT=<каталог>`).
fn save(name: &str, bytes: &[u8]) {
    if let Ok(dir) = std::env::var("NTFS_OUT") {
        std::fs::write(std::path::Path::new(&dir).join(name), bytes).unwrap();
    }
}

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed) ^ (i >> 9) as u8).collect()
}

#[test]
fn reads_windows_volume() {
    let mut v = open(image());
    assert_eq!(v.label(), "FOSSAITEST");
    assert_eq!(v.version(), (3, 1));
    assert_eq!(v.read_only_reason(), None, "Windows closed the volume cleanly");
    let root = names(&mut v, "/");
    for expected in [
        "UPPER lower.TXT",
        "empty.txt",
        "small.txt",
        "Документы",
        "big.bin",
        "compressed",
        "sparse.bin",
        "ads.txt",
        "linked.txt",
        "hardlink.txt",
        "symlink.txt",
        "symdir",
        "many",
        "deep",
        "junction",
    ] {
        assert!(root.iter().any(|n| n == expected), "{expected} not in {root:?}");
    }
    assert!(!root.iter().any(|n| n.starts_with('$')), "metafiles hidden: {root:?}");
    assert_eq!(cat(&mut v, "small.txt"), b"small resident file\r\n");
    assert_eq!(cat(&mut v, "empty.txt"), b"");
    assert_eq!(cat(&mut v, "upper LOWER.txt"), b"case\r\n", "case-insensitive lookup");
    assert_eq!(cat(&mut v, "Документы/Отчёт за декабрь.txt"), lines(50, "отчёт"));
    assert_eq!(cat(&mut v, "документы/ОТЧЁТ ЗА ДЕКАБРЬ.TXT"), lines(50, "отчёт"), "Cyrillic upcase");
    assert_eq!(cat(&mut v, "Документы/Ёлка и ёж — длинное имя файла с пробелами №1.txt").len(), 10);
    assert_eq!(cat(&mut v, "big.bin"), lines(100_000, TEXT));
    // Сжатые: big.bin со списком атрибутов (две записи-продолжения).
    assert_eq!(cat(&mut v, "compressed/big.bin"), lines(100_000, TEXT));
    assert_eq!(cat(&mut v, "compressed/mixed.bin"), mixed());
    assert_eq!(cat(&mut v, "compressed/small.txt"), b"small resident file\r\n");
    // Разреженный: дырка 1 МиБ с 64 КиБ.
    let mut sparse = mixed();
    sparse[65536..65536 + 1_048_576].fill(0);
    assert_eq!(cat(&mut v, "sparse.bin"), sparse);
    assert_eq!(cat(&mut v, "ads.txt"), b"main stream\r\n", "main stream, ADS ignored");
    assert_eq!(cat(&mut v, "linked.txt"), b"linked file\r\n");
    assert_eq!(cat(&mut v, "hardlink.txt"), b"linked file\r\n");
    assert_eq!(path(&mut v, "linked.txt").id(), path(&mut v, "hardlink.txt").id());
    assert_eq!(path(&mut v, "symlink.txt").size(), 0);
    assert!(path(&mut v, "junction").is_dir());
    let many = names(&mut v, "many");
    assert_eq!(many.len(), 1500);
    for i in [1, 2, 777, 1000, 1499, 1500] {
        assert_eq!(cat(&mut v, &format!("many/f{i}.txt")), format!("file number {i}\r\n").into_bytes());
    }
    assert_eq!(cat(&mut v, "deep/1/2/3/4/5/6/7/8/9/10/11/12/deep.txt"), b"deep\r\n");
    let (total, free) = v.space();
    assert_eq!(total, 16111 * 4096);
    assert_eq!(free, 9723 * 4096, "free clusters as chkdsk said");
}

/// Изменения, после которых образ проверяет `chkdsk` Windows.
fn mutate(v: &mut Volume<MemDisk>) {
    let root = v.root().unwrap();
    // Новые файлы: маленький (в записи), средний, большой, с кириллицей.
    let small = v.create(&root, "новый маленький.txt", false, NOW).unwrap();
    v.write(&small, 0, "привет, NTFS\r\n".as_bytes(), NOW).unwrap();
    let medium = v.create(&root, "medium.bin", false, NOW).unwrap();
    let data = pattern(300_000, 3);
    let mut node = medium;
    for (i, piece) in data.chunks(65536).enumerate() {
        node = v.write(&node, (i * 65536) as u64, piece, NOW).unwrap();
    }
    assert_eq!(node.size(), 300_000);
    // Растёт из записи в кластеры.
    let grow = v.create(&root, "grows.txt", false, NOW).unwrap();
    let mut grow = v.write(&grow, 0, b"start", NOW).unwrap();
    grow = v.write(&grow, 5, &pattern(10_000, 9), NOW).unwrap();
    v.truncate(&grow, 7000, NOW).unwrap();
    // Каталоги: новый, вложенный, с множеством файлов (разбиение узлов).
    let dir = v.create(&root, "Папка FossAi", true, NOW).unwrap();
    let sub = v.create(&dir, "вложенная", true, NOW).unwrap();
    let f = v.create(&sub, "файл.txt", false, NOW).unwrap();
    v.write(&f, 0, b"nested\r\n", NOW).unwrap();
    let bulk = v.create(&root, "bulk", true, NOW).unwrap();
    for i in 0..600 {
        let f = v.create(&bulk, &format!("Файл номер {i:04} с довольно длинным именем.txt"), false, NOW).unwrap();
        v.write(&f, 0, format!("{i}\r\n").as_bytes(), NOW).unwrap();
    }
    // Удаления в большом каталоге Windows (дерево перестраивается).
    let many = path(v, "many");
    for i in (1..=1500).step_by(3) {
        v.remove(&many, &format!("f{i}.txt"), false, NOW).unwrap();
    }
    // Вставки в него же.
    for i in 0..200 {
        let f = v.create(&many, &format!("new{i}.txt"), false, NOW).unwrap();
        v.write(&f, 0, b"new\r\n", NOW).unwrap();
    }
    // Переименования: в том же каталоге, смена регистра, в другой каталог.
    v.rename(&root, "small.txt", &root, "small renamed.txt", NOW).unwrap();
    v.rename(&root, "UPPER lower.TXT", &root, "upper LOWER.txt", NOW).unwrap();
    let docs = path(v, "Документы");
    v.rename(&docs, "Отчёт за декабрь.txt", &dir, "Отчёт.txt", NOW).unwrap();
    // Удаления: файл с потоком, жёсткая ссылка (одно имя), ссылка Windows
    // (точка повторной обработки — запись в $Reparse), сжатый, разреженный.
    v.remove(&root, "ads.txt", false, NOW).unwrap();
    v.remove(&root, "hardlink.txt", false, NOW).unwrap();
    v.remove(&root, "symlink.txt", false, NOW).unwrap();
    v.remove(&root, "sparse.bin", false, NOW).unwrap();
    let compressed = path(v, "compressed");
    v.remove(&compressed, "big.bin", false, NOW).unwrap();
    // Сжатый: запись отказывает, усечение до нуля делает обычным.
    let cm = path(v, "compressed/mixed.bin");
    assert_eq!(v.write(&cm, 0, b"x", NOW).unwrap_err(), Error::Compressed);
    let cm = v.truncate(&cm, 0, NOW).unwrap();
    v.write(&cm, 0, b"now plain\r\n", NOW).unwrap();
    // Пустые каталоги удаляются, непустые — нет.
    assert_eq!(v.remove(&root, "deep", true, NOW).unwrap_err(), Error::NotEmpty);
    let empty = v.create(&root, "пустой", true, NOW).unwrap();
    let _ = empty;
    v.remove(&root, "пустой", true, NOW).unwrap();
    // Перезапись большого файла с середины и дописывание.
    let big = path(v, "big.bin");
    let big = v.write(&big, 5_000_000, &pattern(100_000, 1), NOW).unwrap();
    v.write(&big, big.size(), b"appended\r\n", NOW).unwrap();
    // Жёсткая ссылка.
    let linked = path(v, "linked.txt");
    v.link(&linked, &dir, "ссылка.txt", NOW).unwrap();
    v.clean().unwrap();
}

#[test]
fn writes_and_reads_back() {
    let mut v = open(image());
    let (_, free_before) = v.space();
    mutate(&mut v);
    let bytes = v.into_device().into_vec();
    save("mutate.raw", &bytes);
    let mut v = open(bytes);
    assert_eq!(v.read_only_reason(), None, "clean after close");
    assert_eq!(cat(&mut v, "новый маленький.txt"), "привет, NTFS\r\n".as_bytes());
    assert_eq!(cat(&mut v, "medium.bin"), pattern(300_000, 3));
    let mut grow = b"start".to_vec();
    grow.extend(pattern(10_000, 9));
    grow.truncate(7000);
    assert_eq!(cat(&mut v, "grows.txt"), grow);
    assert_eq!(cat(&mut v, "Папка FossAi/вложенная/файл.txt"), b"nested\r\n");
    let bulk = names(&mut v, "bulk");
    assert_eq!(bulk.len(), 600);
    assert_eq!(cat(&mut v, "bulk/Файл номер 0599 с довольно длинным именем.txt"), b"599\r\n");
    let many = names(&mut v, "many");
    assert_eq!(many.len(), 1500 - 500 + 200);
    assert!(!many.iter().any(|n| n == "f1.txt"));
    assert_eq!(cat(&mut v, "many/f2.txt"), b"file number 2\r\n");
    assert_eq!(cat(&mut v, "many/new199.txt"), b"new\r\n");
    assert_eq!(cat(&mut v, "small renamed.txt"), b"small resident file\r\n");
    assert!(names(&mut v, "/").iter().any(|n| n == "upper LOWER.txt"));
    assert_eq!(cat(&mut v, "Папка FossAi/Отчёт.txt"), lines(50, "отчёт"));
    assert_eq!(names(&mut v, "Документы").len(), 1);
    for gone in ["ads.txt", "hardlink.txt", "symlink.txt", "sparse.bin", "small.txt"] {
        assert!(!names(&mut v, "/").iter().any(|n| n == gone), "{gone} still there");
    }
    assert_eq!(cat(&mut v, "linked.txt"), b"linked file\r\n");
    assert_eq!(cat(&mut v, "Папка FossAi/ссылка.txt"), b"linked file\r\n");
    assert_eq!(cat(&mut v, "compressed/mixed.bin"), b"now plain\r\n");
    let mut big = lines(100_000, TEXT);
    big[5_000_000..5_100_000].copy_from_slice(&pattern(100_000, 1));
    big.extend_from_slice(b"appended\r\n");
    assert_eq!(cat(&mut v, "big.bin"), big);
    let (_, free_after) = v.space();
    assert!(free_after > 0 && free_after != free_before);
    // Свободное место по карте совпадает с пересчётом после повторного
    // монтирования (пересчёт — при монтировании).
}

#[test]
fn delete_everything_then_reuse() {
    let mut v = open(image());
    let many = path(&mut v, "many");
    for i in 1..=1500 {
        v.remove(&many, &format!("f{i}.txt"), false, NOW).unwrap();
    }
    assert!(names(&mut v, "many").is_empty());
    let root = v.root().unwrap();
    v.remove(&root, "many", true, NOW).unwrap();
    let (_, free_mid) = v.space();
    // MFT растёт, когда записей не хватает.
    let dir = v.create(&root, "again", true, NOW).unwrap();
    for i in 0..2000 {
        v.create(&dir, &format!("{i}"), false, NOW).unwrap();
    }
    v.clean().unwrap();
    let bytes = v.into_device().into_vec();
    save("regrow.raw", &bytes);
    let mut v = open(bytes);
    assert_eq!(names(&mut v, "again").len(), 2000);
    let (_, free_end) = v.space();
    assert!(free_end <= free_mid);
}

#[test]
fn rejects_bad_names_and_duplicates() {
    let mut v = open(image());
    let root = v.root().unwrap();
    for bad in ["", "a/b", "a:b", "what?", "dot.", "space ", ".", "..", "a\u{1}b"] {
        assert_eq!(v.create(&root, bad, false, NOW).unwrap_err(), Error::BadName, "{bad:?}");
    }
    assert_eq!(v.create(&root, "SMALL.TXT", false, NOW).unwrap_err(), Error::Exists);
    assert_eq!(v.lookup(&root, "$MFT").unwrap_err(), Error::NotFound, "metafiles are hidden");
}

/// Журнал после аварийного выключения Windows: только чтение.
#[test]
fn dirty_log_mounts_read_only() {
    let mut bytes = image();
    let mut v = open(bytes.clone());
    // Восстановить «грязную» область перезапуска: client_in_use_list = 0,
    // флаг чистоты снят — так её оставляет Windows при сбое.
    let rec = v.read_record(MFT_LOGFILE).unwrap();
    let Some(Data::NonResident { runs, .. }) = v.gather(&rec, record::AT_DATA, &[]).unwrap() else { panic!() };
    let lcn = runs[0].lcn.unwrap();
    for page in 0..2usize {
        let at = (BASE as usize * 512) + (lcn as usize * 4096) + page * 4096;
        let mut buf = bytes[at..at + 4096].to_vec();
        record::unfix(&mut buf).unwrap();
        let ra = usize::from(u16_at(&buf, 0x18));
        record::put16(&mut buf, ra + 0x0C, 0);
        let flags = u16_at(&buf, ra + 0x0E) & !2;
        record::put16(&mut buf, ra + 0x0E, flags);
        record::fix(&mut buf);
        bytes[at..at + 4096].copy_from_slice(&buf);
    }
    let mut v = open(bytes);
    assert_eq!(v.read_only_reason(), Some(ReadOnlyReason::LogDirty));
    let root = v.root().unwrap();
    assert_eq!(v.create(&root, "x", false, NOW).unwrap_err(), Error::ReadOnly);
    assert_eq!(cat(&mut v, "small.txt"), b"small resident file\r\n");
    let _ = ToString::to_string("");
}

#[test]
fn runs_round_trip() {
    let list = vec![
        runs::Run { vcn: 0, len: 16, lcn: Some(5000) },
        runs::Run { vcn: 16, len: 300, lcn: None },
        runs::Run { vcn: 316, len: 1, lcn: Some(10) },
        runs::Run { vcn: 317, len: 70000, lcn: Some(1 << 33) },
    ];
    let bytes = runs::encode(&list);
    assert_eq!(runs::decode(&bytes, 0).unwrap(), list);
}

#[test]
fn garbage_does_not_panic() {
    let mut bytes = image();
    let base = BASE as usize * 512;
    let mut seed = 1u32;
    for round in 0..40 {
        let mut copy = bytes.clone();
        for _ in 0..64 {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            // Портим MFT (кластер 0x14fa) и первые индексы.
            let at = base + 0x14fa * 4096 + (seed as usize >> 4) % (200 * 1024);
            copy[at] ^= (seed >> 24) as u8 | 1;
        }
        if let Ok(mut v) = Volume::mount(MemDisk::from_vec(copy).unwrap(), BASE, SECTORS, round % 2 == 0) {
            if let Ok(root) = v.root() {
                if let Ok(list) = v.list(&root) {
                    for node in list.iter().take(50) {
                        if node.is_dir() {
                            let _ = v.list(node);
                        } else {
                            let mut buf = vec![0u8; 4096];
                            let _ = v.read(node, 0, &mut buf);
                        }
                    }
                }
                let _ = v.create(&root, "x", false, NOW);
            }
        }
    }
    bytes.clear();
}

/// Образ, который Windows не закрыла (питание выключено при смонтированном
/// томе): `NTFS_DIRTY=<образ.gz> cargo test -p disk windows_power_cut --
/// --ignored`. Ожидается: только чтение по журналу, файлы читаются.
#[test]
#[ignore = "needs NTFS_DIRTY=<image.gz> made by Windows (see the day note)"]
fn windows_power_cut() {
    let path = std::env::var("NTFS_DIRTY").unwrap();
    let packed = std::fs::read(path).unwrap();
    let mut bytes = Vec::new();
    flate2::read::GzDecoder::new(packed.as_slice()).read_to_end(&mut bytes).unwrap();
    let mut v = open(bytes);
    assert_eq!(v.read_only_reason(), Some(ReadOnlyReason::LogDirty));
    assert_eq!(cat(&mut v, "small.txt"), b"small resident file\r\n");
    let root = v.root().unwrap();
    assert_eq!(v.create(&root, "x", false, NOW).unwrap_err(), Error::ReadOnly);
}
