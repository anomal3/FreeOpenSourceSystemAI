//! Тесты читателя на образе, сделанном **чужой** реализацией.
//!
//! Ни один байт в `tests/fixture.img.gz` не написан этим крейтом: том создан
//! `mkfs.btrfs` v6.8.1, а наполнен ядром Linux через обычный `mount`. Это и
//! есть весь смысл тестов — читатель, сверенный со своим же писателем,
//! доказывает внутреннюю согласованность, а нужна согласованность с форматом.
//!
//! Что лежит в образе (кладёт `cargo xtask btrfs-fixture`, он же держит
//! эталон в одном месте с этим списком):
//!
//! | путь | что проверяет |
//! |---|---|
//! | `/hello.txt` | встроенный экстент: данные лежат в самом дереве |
//! | `/mixed.bin` | 3000 байт — больше предела встраивания, меньше сектора |
//! | `/holes.bin` | дыра посередине при `NO_HOLES`: экстента нет вовсе |
//! | `/dir/big.bin` | 4 МиБ: несколько экстентов, тысяча контрольных сумм |
//! | `/dir/sub/small.txt` | вложенность каталогов |
//! | `/many/f0000…f1999` | дерево высотой больше нуля: внутренние узлы |
//! | имя из 255 знаков | предел длины имени в записи каталога |
//!
//! Образ намеренно **не** пересоздаётся тестом: на машине без Linux
//! `mkfs.btrfs` взять негде, а проверять разбор формата надо и там.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use std::io::Read as _;

use disk::{BlockDevice, MemDisk};

use crate::layout::{u32_at, u64_at};
use crate::read::{Btrfs, FileType};
use crate::{Attributes, Error, FormatOptions, Key, Problem, Writer, format, item_type};

/// Развернуть образ из репозитория в память.
fn fixture() -> MemDisk {
    let packed = include_bytes!("../tests/fixture.img.gz");
    let mut raw = Vec::new();
    flate2::read::GzDecoder::new(&packed[..])
        .read_to_end(&mut raw)
        .expect("образец тома не разворачивается");
    MemDisk::from_vec(raw).expect("образец тома не кратен сектору")
}

/// Имя в 255 знаков — то же, что кладёт `xtask btrfs-fixture`.
fn long_name() -> String {
    "n".repeat(255)
}

#[test]
fn mounts_and_reports_what_mkfs_wrote() {
    let mut disk = fixture();
    let fs = Btrfs::mount(&mut disk, 0).expect("том не смонтировался");

    assert_eq!(fs.label(), "FREEOS-FIXTURE");
    assert_eq!(fs.sector_size(), 4096);
    assert_eq!(fs.node_size(), 16384);
    assert_eq!(fs.usage().0, 128 * 1024 * 1024);
    assert!(fs.was_clean(), "образ отмонтирован чисто, журнала быть не должно");
    // Куски: системный, метаданных и данных как минимум. Число не жёсткое —
    // важно, что карта собрана не из одного лишь суперблока.
    assert!(fs.chunks() >= 3, "в карте всего {} кусков", fs.chunks());
}

#[test]
fn reads_the_root_directory() {
    let mut disk = fixture();
    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    let root = fs.root(&mut disk).unwrap();
    assert_eq!(root.kind, FileType::Directory);

    let names: Vec<String> = fs
        .list(&mut disk, &root)
        .unwrap()
        .into_iter()
        .map(|entry| entry.name)
        .collect();

    for expected in ["hello.txt", "dir", "holes.bin", "mixed.bin", "many"] {
        assert!(names.contains(&expected.to_string()), "нет {expected} в {names:?}");
    }
    assert!(names.contains(&long_name()), "имя в 255 знаков потерялось");
    // Ни «.», ни «..» в btrfs в дереве нет вовсе — проверяем, что мы их не
    // выдумали.
    assert!(!names.iter().any(|name| name == "." || name == ".."));
}

#[test]
fn reads_an_inline_extent() {
    let mut disk = fixture();
    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    let node = fs.resolve(&mut disk, "/hello.txt").unwrap();
    assert_eq!(node.kind, FileType::Regular);
    assert_eq!(node.size, 17);
    assert_eq!(fs.read_file(&mut disk, &node).unwrap(), b"hello from btrfs\n");
}

#[test]
fn reads_a_file_shorter_than_a_sector() {
    let mut disk = fixture();
    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    let node = fs.resolve(&mut disk, "/mixed.bin").unwrap();
    assert_eq!(node.size, 3000);
    let data = fs.read_file(&mut disk, &node).unwrap();
    assert_eq!(data.len(), 3000);
    assert!(data.iter().all(|&byte| byte == b'M'));
}

#[test]
fn nested_directories_resolve() {
    let mut disk = fixture();
    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    let node = fs.resolve(&mut disk, "/dir/sub/small.txt").unwrap();
    assert_eq!(fs.read_file(&mut disk, &node).unwrap(), b"small\n");

    let dir = fs.resolve(&mut disk, "/dir").unwrap();
    assert_eq!(dir.kind, FileType::Directory);
    assert_eq!(fs.resolve(&mut disk, "/dir/sub").unwrap().kind, FileType::Directory);
    // Каталог — не файл, и попытка прочитать его обязана отличаться от пустого
    // ответа: молчаливый ноль здесь выглядел бы как пустой файл.
    assert_eq!(
        fs.read_at(&mut disk, &dir, 0, &mut [0u8; 16]).unwrap_err(),
        Error::IsADirectory
    );
}

#[test]
fn reads_four_megabytes_and_checks_every_sector() {
    let mut disk = fixture();
    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    let node = fs.resolve(&mut disk, "/dir/big.bin").unwrap();
    assert_eq!(node.size, 4 * 1024 * 1024);

    let data = fs.read_file(&mut disk, &node).unwrap();
    assert_eq!(data.len(), 4 * 1024 * 1024);
    // Узор задан генератором образа: шестнадцать знаков по кругу.
    let pattern = b"0123456789abcdef";
    for (index, byte) in data.iter().enumerate() {
        assert_eq!(*byte, pattern[index % 16], "разошлось на байте {index}");
    }
}

#[test]
fn reads_from_the_middle_of_a_big_file() {
    let mut disk = fixture();
    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    let node = fs.resolve(&mut disk, "/dir/big.bin").unwrap();

    // Чтение не с начала — отдельная проверка: экстент, покрывающий смещение,
    // находится шагом **назад** от результата поиска, и ошибка здесь видна
    // только на середине файла.
    let pattern = b"0123456789abcdef";
    for start in [1u64, 4095, 4096, 100_000, 1_048_576, 4 * 1024 * 1024 - 10] {
        let mut buf = [0u8; 64];
        let read = fs.read_at(&mut disk, &node, start, &mut buf).unwrap();
        assert!(read > 0, "нулевое чтение со смещения {start}");
        for (index, byte) in buf[..read].iter().enumerate() {
            let at = start as usize + index;
            assert_eq!(*byte, pattern[at % 16], "разошлось на байте {at}");
        }
    }
    // За концом файла читать нечего, и это не ошибка.
    assert_eq!(fs.read_at(&mut disk, &node, node.size, &mut [0u8; 8]).unwrap(), 0);
}

#[test]
fn a_hole_reads_as_zeros() {
    let mut disk = fixture();
    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    let node = fs.resolve(&mut disk, "/holes.bin").unwrap();
    assert_eq!(node.size, 1024 * 1024);

    let data = fs.read_file(&mut disk, &node).unwrap();
    assert_eq!(data.len(), 1024 * 1024);
    assert!(data[..4096].iter().all(|&byte| byte == b'A'), "первый сектор не тот");
    assert!(
        data[4096..1024 * 1024 - 4096].iter().all(|&byte| byte == 0),
        "дыра прочиталась не нулями"
    );
    assert!(
        data[1024 * 1024 - 4096..].iter().all(|&byte| byte == b'Z'),
        "последний сектор не тот"
    );
}

#[test]
fn walks_a_directory_of_two_thousand_files() {
    let mut disk = fixture();
    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    let many = fs.resolve(&mut disk, "/many").unwrap();

    let entries = fs.list(&mut disk, &many).unwrap();
    assert_eq!(entries.len(), 2000, "каталог обошёлся не целиком");

    // Обход через несколько листьев дерева проверяется именно так: у каталога
    // из двух тысяч записей элементы не помещаются в один узел, и переход
    // между листьями — самое хрупкое место обхода.
    let mut names: Vec<String> = entries.into_iter().map(|entry| entry.name).collect();
    names.sort();
    assert_eq!(names[0], "f0000");
    assert_eq!(names[1999], "f1999");

    // Поиск по имени идёт по хешу, а не перебором — и обязан находить то же
    // самое.
    for probe in ["f0000", "f0777", "f1999"] {
        let node = fs
            .lookup(&mut disk, &many, probe)
            .unwrap()
            .unwrap_or_else(|| panic!("{probe} не нашёлся"));
        let inode = fs.inode(&mut disk, node.inode).unwrap();
        let text = fs.read_file(&mut disk, &inode).unwrap();
        let number: u32 = probe[1..].parse().unwrap();
        assert_eq!(text, format!("file {number:04}\n").as_bytes());
    }
    assert!(fs.lookup(&mut disk, &many, "f2000").unwrap().is_none());
}

#[test]
fn a_name_of_two_hundred_fifty_five_characters_survives() {
    let mut disk = fixture();
    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    let path = format!("/{}", long_name());
    let node = fs.resolve(&mut disk, &path).unwrap();
    assert_eq!(fs.read_file(&mut disk, &node).unwrap(), b"long name\n");
}

#[test]
fn missing_names_are_not_found() {
    let mut disk = fixture();
    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    assert_eq!(fs.resolve(&mut disk, "/nothing").unwrap_err(), Error::NotFound);
    assert_eq!(
        fs.resolve(&mut disk, "/hello.txt/deeper").unwrap_err(),
        Error::NotADirectory
    );
}

#[test]
fn ownership_and_mode_come_from_the_inode() {
    let mut disk = fixture();
    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    // Образ наполнялся от root — то есть 0:0, и файлы 0644, каталоги 0755.
    let node = fs.resolve(&mut disk, "/hello.txt").unwrap();
    assert_eq!((node.uid, node.gid), (0, 0));
    assert_eq!(node.mode, 0o644);
    assert_eq!(node.links, 1);
    assert!(node.mtime > 1_700_000_000, "время правки не похоже на настоящее");

    let dir = fs.resolve(&mut disk, "/dir").unwrap();
    assert_eq!(dir.mode, 0o755);
}

#[test]
fn a_broken_checksum_is_reported_and_not_swallowed() {
    // Портим один байт данных `/dir/big.bin` и требуем, чтобы чтение отказало.
    // Это единственная проверка, ради которой btrfs здесь вообще появился:
    // ext2 отдал бы испорченный байт молча.
    let mut disk = fixture();
    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    let node = fs.resolve(&mut disk, "/dir/big.bin").unwrap();
    assert!(fs.read_file(&mut disk, &node).is_ok());

    let spoiled = {
        let mut raw = disk.into_vec();
        // Ищем узор в первом мегабайте данных и портим его. Точный адрес
        // экстента знать не нужно — достаточно того, что этот кусок данных
        // принадлежит файлу и накрыт суммой.
        let at = find_pattern(&raw, b"0123456789abcdef0123456789abcdef")
            .expect("узор файла не нашёлся в образе");
        raw[at] ^= 0xFF;
        raw
    };
    let mut disk = MemDisk::from_vec(spoiled).unwrap();
    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    let node = fs.resolve(&mut disk, "/dir/big.bin").unwrap();
    assert_eq!(
        fs.read_file(&mut disk, &node).unwrap_err(),
        Error::BadChecksum,
        "порча данных прошла незамеченной"
    );
}

#[test]
fn a_volume_without_the_signature_is_refused() {
    let mut raw = {
        let disk = fixture();
        disk.into_vec()
    };
    // Портим подпись во всех копиях суперблока, какие есть в образе.
    for offset in [0x1_0000usize, 0x400_0000] {
        if offset + 72 <= raw.len() {
            raw[offset + 64..offset + 72].fill(0);
        }
    }
    let mut disk = MemDisk::from_vec(raw).unwrap();
    assert!(matches!(
        Btrfs::mount(&mut disk, 0),
        Err(Error::Corrupt | Error::TooSmall)
    ));
}

#[test]
fn keys_order_the_way_the_format_says() {
    // Дерево сумм живёт под объектом −10, то есть 0xFFFF…F6, и при знаковом
    // сравнении оказалось бы **перед** корнем тома. Ошибка выглядела бы как
    // «сумм нет», то есть как порча данных.
    let csums = Key::new(u64::MAX - 9, item_type::EXTENT_CSUM, 0);
    let fs_tree = Key::new(5, item_type::ROOT_ITEM, 0);
    assert!(fs_tree < csums);

    // Переход к следующему ключу обязан переносить разряд, а не застревать.
    let last = Key::new(7, item_type::EXTENT_CSUM, u64::MAX);
    assert_eq!(last.next(), Key::new(7, item_type::EXTENT_CSUM + 1, 0));
    let very_last = Key::new(7, u8::MAX, u64::MAX);
    assert_eq!(very_last.next(), Key::new(8, 0, 0));
}

/// Первое вхождение образца в буфер.
fn find_pattern(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[test]
fn a_clean_volume_checks_out_clean() {
    let mut disk = fixture();
    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    let report = fs.check(&mut disk).expect("проверка не дошла до конца");

    assert!(report.is_clean(), "на чистом томе нашлось: {:?}", report.problems);
    // Две тысячи мелких файлов плюс шесть в корне и один в `dir/sub`. Точное
    // число здесь уместно: образец собирается рецептом, а не наугад, и
    // расхождение означало бы, что обход дерева не дошёл до конца.
    assert_eq!(report.files, 2000 + 5 + 1, "файлов найдено {}", report.files);
    // Корень, `dir`, `dir/sub`, `many`.
    assert_eq!(report.directories, 4, "каталогов найдено {}", report.directories);
    // Четыре мегабайта, мегабайт с дырой, три килобайта и мелочь.
    assert!(report.bytes > 5 * 1024 * 1024, "суммарный размер {}", report.bytes);
    // Сверены настоящие сектора, а не ноль: проверка, которая ничего не
    // прочитала, отчиталась бы точно так же.
    assert!(report.sectors > 1000, "сверено секторов {}", report.sectors);
}

#[test]
fn the_check_finds_broken_data_and_keeps_going() {
    let spoiled = {
        let disk = fixture();
        let mut raw = disk.into_vec();
        let at = find_pattern(&raw, b"0123456789abcdef0123456789abcdef")
            .expect("узор файла не нашёлся в образе");
        raw[at] ^= 0xFF;
        raw
    };
    let mut disk = MemDisk::from_vec(spoiled).unwrap();
    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    let report = fs.check(&mut disk).expect("проверка обязана дойти до конца");

    assert!(!report.is_clean(), "порча прошла незамеченной");
    assert!(
        report.problems.iter().any(|problem| matches!(problem, Problem::BadData { .. })),
        "нашлось не то: {:?}",
        report.problems
    );
    // Главное во всей проверке: найдя порчу, она не бросает том. Остальные
    // файлы обязаны быть просмотрены — иначе один испорченный сектор скрывал
    // бы все следующие.
    assert_eq!(report.files, 2006, "обход оборвался: файлов {}", report.files);
    assert!(!crate::describe(&report.problems[0]).unwrap().is_empty());
}

// --- свой mkfs ---------------------------------------------------------------
//
// Здесь том создаёт этот же крейт, и сам по себе такой тест доказывает только
// согласованность с собой — общая ошибка в понимании формата прошла бы и тут.
// Чужой взгляд на те же байты — `cargo xtask btrfs-linux-check` (`btrfs check`
// и ядро Linux). В `cargo test` остаётся то, что можно привязать к чужому без
// Linux: числа из дампа тома от `mkfs.btrfs` и поведение поверх такого тома.

const MIB: u64 = 1024 * 1024;

fn options() -> FormatOptions<'static> {
    FormatOptions {
        label: "FREEOS-STATE",
        uuid: [
            0x11, 0x11, 0x11, 0x11, 0x22, 0x22, 0x33, 0x33, 0x44, 0x44, 0x55, 0x55, 0x55, 0x55,
            0x55, 0x55,
        ],
        time: 1_789_289_131,
    }
}

#[test]
fn our_mkfs_mounts_with_our_reader() {
    let sectors = 128 * MIB / 512;
    let mut disk = MemDisk::new(sectors).unwrap();
    let mut fs = format(&mut disk, 0, sectors, &options()).expect("том не создался");

    assert_eq!(fs.label(), "FREEOS-STATE");
    assert_eq!((fs.sector_size(), fs.node_size()), (4096, 16384));
    assert_eq!(fs.usage(), (128 * MIB, 9 * 16384));
    assert!(fs.was_clean());
    assert_eq!(fs.chunks(), 3, "куски: системный, метаданных, данных");

    let root = fs.root(&mut disk).unwrap();
    assert_eq!(root.kind, FileType::Directory);
    assert_eq!((root.mode, root.uid, root.gid), (0o755, 0, 0));
    assert_eq!(root.mtime, 1_789_289_131);
    assert!(fs.list(&mut disk, &root).unwrap().is_empty(), "свежий том не пуст");

    let report = fs.check(&mut disk).expect("проверка не дошла до конца");
    assert!(report.is_clean(), "на свежем томе нашлось: {:?}", report.problems);
    assert_eq!((report.inodes, report.files, report.directories), (1, 0, 1));
}

#[test]
fn the_superblock_says_what_mkfs_says() {
    // Числа — из `btrfs inspect-internal dump-super` и `dump-tree` тома, который
    // `mkfs.btrfs` 6.8.1 создал с теми же параметрами (`-m single -d single`,
    // 128 МиБ). Совпадение с ними — единственное в этом разделе, что привязывает
    // наш mkfs к чужому без Linux.
    let sectors = 128 * MIB / 512;
    let mut disk = MemDisk::new(sectors).unwrap();
    format(&mut disk, 0, sectors, &options()).unwrap();
    let raw = disk.as_bytes();

    let sb = &raw[0x1_0000..0x1_0000 + 4096];
    assert_eq!(u64_at(sb, 120), 147_456, "bytes_used: девять узлов");
    assert_eq!(u32_at(sb, 160), 97, "sys_array_size: ключ и кусок с одной полосой");
    assert_eq!(u64_at(sb, 128), 6, "root_dir");
    assert_eq!(u64_at(sb, 180), 0x3, "compat_ro: дерево свободного места");
    assert_eq!(u64_at(sb, 188), 0x341, "incompat");
    assert_eq!(u32_at(sb, 156), 4096, "stripesize");
    assert_eq!(u64_at(sb, 201 + 16), 20_971_520, "dev_item.bytes_used: 4 + 8 + 8 МиБ");
    assert_eq!(&sb[299..299 + 12], b"FREEOS-STATE");

    // Копия на 64 МиБ знает своё место — и потому сумма у неё своя.
    let at = (64 * MIB) as usize;
    let mirror = &raw[at..at + 4096];
    assert_eq!(&mirror[64..72], b"_BHRfS_M");
    assert_eq!(u64_at(mirror, 48), 64 * MIB);
    assert_ne!(mirror[..4], sb[..4]);

    // Хеш имени `default` в каталоге дерева корней — из того же дампа.
    assert_eq!(crate::crc32c::name_hash(b"default"), 2_378_154_706);
}

#[test]
fn formats_a_partition_on_a_4k_disk_without_touching_its_neighbours() {
    let first_lba = 2048u64; // 8 МиБ при секторе 4096
    let sectors = 128 * MIB / 4096;
    let mut disk = MemDisk::with_sector_size(first_lba + sectors + 16, 4096).unwrap();
    let marker = [0xA5u8; 4096];
    disk.write(first_lba - 1, &marker).unwrap();
    disk.write(first_lba + sectors, &marker).unwrap();

    let mut fs = format(&mut disk, first_lba, sectors, &options()).expect("том не создался");
    let root = fs.root(&mut disk).unwrap();
    assert!(fs.list(&mut disk, &root).unwrap().is_empty());
    assert!(crate::detect(&mut disk, first_lba));

    let mut back = [0u8; 4096];
    disk.read(first_lba - 1, &mut back).unwrap();
    assert_eq!(back, marker, "затёрт сектор перед разделом");
    disk.read(first_lba + sectors, &mut back).unwrap();
    assert_eq!(back, marker, "затёрт сектор после раздела");
}

#[test]
fn a_volume_too_small_or_a_label_too_long_is_refused_before_any_write() {
    let sectors = 64 * MIB / 512;
    let mut disk = MemDisk::new(sectors).unwrap();
    assert_eq!(format(&mut disk, 0, sectors, &options()).err(), Some(Error::TooSmall));

    let sectors = 128 * MIB / 512;
    let mut disk = MemDisk::new(sectors).unwrap();
    let long = "x".repeat(256);
    let refused = format(&mut disk, 0, sectors, &FormatOptions { label: &long, ..options() });
    assert_eq!(refused.err(), Some(Error::BadName));
    // Раздел, выходящий за конец диска.
    assert_eq!(format(&mut disk, 1, sectors, &options()).err(), Some(Error::TooSmall));
    assert!(disk.as_bytes().iter().all(|&byte| byte == 0), "отказ после записи");
}

/// Носитель, который отказывает после заданного числа записей.
struct Failing {
    inner: MemDisk,
    writes_left: usize,
}

impl BlockDevice for Failing {
    fn sector_size(&self) -> u32 {
        self.inner.sector_size()
    }

    fn sector_count(&self) -> u64 {
        self.inner.sector_count()
    }

    fn read(&mut self, lba: u64, buf: &mut [u8]) -> core::result::Result<(), disk::Error> {
        self.inner.read(lba, buf)
    }

    fn write(&mut self, lba: u64, buf: &[u8]) -> core::result::Result<(), disk::Error> {
        if self.writes_left == 0 {
            // Вид отказа неважен: форматирование обязано остановиться на любом.
            return Err(disk::Error::OutOfRange);
        }
        self.writes_left -= 1;
        self.inner.write(lba, buf)
    }

    fn flush(&mut self) -> core::result::Result<(), disk::Error> {
        self.inner.flush()
    }
}

#[test]
fn an_interrupted_format_never_mounts_a_mixture() {
    // Форматируем поверх тома от `mkfs.btrfs` и обрываем запись на каждом шаге
    // по очереди. Старые деревья лежат по тем же адресам, что и новые, а копия
    // старого суперблока — на 64 МиБ. Допустимых исходов три: старый том
    // целиком, никакого тома или новый пустой. Недопустим четвёртый — старый
    // суперблок поверх наполовину новых деревьев.
    let pristine = fixture().into_vec();
    let mut completed = false;
    for limit in 0..=32 {
        let inner = MemDisk::from_vec(pristine.clone()).unwrap();
        let sectors = inner.sector_count();
        let mut dev = Failing { inner, writes_left: limit };
        let finished = format(&mut dev, 0, sectors, &options()).is_ok();
        completed |= finished;

        let mut disk = dev.inner;
        let Ok(mut fs) = Btrfs::mount(&mut disk, 0) else {
            assert!(!finished, "форматирование закончилось, а том не монтируется");
            continue;
        };
        let root = fs.root(&mut disk).unwrap_or_else(|err| panic!("обрыв после {limit}: {err}"));
        let names = fs
            .list(&mut disk, &root)
            .unwrap_or_else(|err| panic!("обрыв после {limit}: каталог не читается: {err}"));
        if names.is_empty() {
            assert_eq!(fs.label(), "FREEOS-STATE", "обрыв после {limit}: пустой, но не новый");
        } else {
            assert!(!finished, "форматирование закончилось, а том старый");
            let hello = fs.resolve(&mut disk, "/hello.txt").unwrap();
            assert_eq!(
                fs.read_file(&mut disk, &hello).unwrap(),
                b"hello from btrfs\n",
                "обрыв после {limit}: старый том смонтировался испорченным"
            );
        }
    }
    assert!(completed, "ни одно форматирование не дошло до конца — предел мал");
}

// --- запись в существующий том ------------------------------------------------
//
// Писатель проверяется нашим же читателем, и это опять согласованность с собой.
// Чужой взгляд — `cargo xtask btrfs-linux-check`, где записанное читает Linux.
// Здесь — то, что можно без Linux: запись поверх тома от `mkfs.btrfs`,
// наполненного ядром, десятки транзакций подряд, новый кусок, обрыв фиксации на
// каждой записи и нехватка места.

fn attrs() -> Attributes {
    Attributes { mode: 0o644, uid: 1000, gid: 1000, time: 1_789_300_000 }
}

fn dir_attrs() -> Attributes {
    Attributes { mode: 0o755, ..attrs() }
}

/// Узор, у которого соседние сектора различаются: сдвинутый на сектор экстент
/// прочитался бы не тем, а не тем же самым.
fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|at| ((at / 4096) as u8).wrapping_mul(97) ^ (at as u8).wrapping_mul(31) ^ seed)
        .collect()
}

fn fresh_volume(mib: u64) -> MemDisk {
    let sectors = mib * MIB / 512;
    let mut disk = MemDisk::new(sectors).unwrap();
    format(&mut disk, 0, sectors, &options()).expect("том не создался");
    disk
}

fn read_path(disk: &mut MemDisk, path: &str) -> Vec<u8> {
    let mut fs = Btrfs::mount(disk, 0).expect("том не монтируется");
    let node = fs.resolve(disk, path).unwrap_or_else(|err| panic!("{path}: {err}"));
    fs.read_file(disk, &node).unwrap_or_else(|err| panic!("{path}: {err}"))
}

fn assert_clean(disk: &mut MemDisk) -> crate::Report {
    let mut fs = Btrfs::mount(disk, 0).expect("том не монтируется");
    let report = fs.check(disk).expect("проверка не дошла до конца");
    assert!(report.is_clean(), "нашлось: {:?}", report.problems);
    report
}

#[test]
fn writes_files_and_directories_that_our_reader_reads_back() {
    let mut disk = fresh_volume(128);
    let mut writer = Writer::open(&mut disk, 0).expect("том не открылся на запись");
    let etc = writer.create_directory(&mut disk, 256, "etc", &dir_attrs()).unwrap();
    let home = writer.create_directory(&mut disk, 256, "home", &dir_attrs()).unwrap();
    let roman = writer.create_directory(&mut disk, home, "roman", &dir_attrs()).unwrap();
    // Три вида файла: встроенный, пустой (экстента нет вовсе) и обычный.
    writer.create_file(&mut disk, etc, "hostname", b"freeos\n", &attrs()).unwrap();
    writer.create_file(&mut disk, etc, "empty", b"", &attrs()).unwrap();
    let mixed = pattern(3000, 1);
    writer.create_file(&mut disk, etc, "mixed.bin", &mixed, &attrs()).unwrap();
    let big = pattern(1024 * 1024 + 123, 2);
    writer.create_file(&mut disk, roman, "big.bin", &big, &attrs()).unwrap();
    assert_eq!(writer.resolve(&mut disk, "/home/roman").unwrap(), roman, "писатель видит несохранённое");

    // До фиксации том на диске прежний: данные уже записаны, но на них не
    // ссылается ни один суперблок.
    {
        let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
        let root = fs.root(&mut disk).unwrap();
        assert!(fs.list(&mut disk, &root).unwrap().is_empty(), "видно до фиксации");
    }

    writer.commit(&mut disk).expect("фиксация не удалась");
    assert_eq!(writer.generation(), 2);

    assert_eq!(read_path(&mut disk, "/etc/hostname"), b"freeos\n");
    assert_eq!(read_path(&mut disk, "/etc/empty"), b"");
    assert_eq!(read_path(&mut disk, "/etc/mixed.bin"), mixed);
    assert_eq!(read_path(&mut disk, "/home/roman/big.bin"), big);

    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    assert_eq!(fs.generation(), 2);
    let node = fs.resolve(&mut disk, "/home/roman/big.bin").unwrap();
    assert_eq!((node.mode, node.uid, node.gid, node.mtime), (0o644, 1000, 1000, 1_789_300_000));
    let etc_node = fs.resolve(&mut disk, "/etc").unwrap();
    let names: Vec<String> = fs
        .list(&mut disk, &etc_node)
        .unwrap()
        .into_iter()
        .map(|entry| entry.name)
        .collect();
    assert_eq!(names, ["hostname", "empty", "mixed.bin"], "порядок перечисления — порядок создания");
    drop(fs);

    let report = assert_clean(&mut disk);
    assert_eq!((report.files, report.directories), (4, 4));
    // Один сектор у `mixed.bin` и 257 у `big.bin`: хвост сверен вместе с нулями.
    assert_eq!(report.sectors, 1 + 257);
}

fn writer_read(writer: &mut Writer, disk: &mut MemDisk, number: u64, offset: u64, len: usize) -> Vec<u8> {
    let mut out = alloc::vec![0u8; len];
    let got = writer.read_at(disk, number, offset, &mut out).unwrap();
    out.truncate(got);
    out
}

#[test]
fn the_writer_reads_what_it_has_not_committed_yet() {
    // Отложенная фиксация (30.10): пока писатель открыт, ядро читает его
    // память, а не диск. Здесь — всё, что запись умеет оставить в памяти до
    // фиксации, и сверка с тем, что после фиксации читает читатель с диска.
    let mut disk = fresh_volume(128);
    let mut writer = Writer::open(&mut disk, 0).unwrap();
    let dir = writer.create_directory(&mut disk, 256, "d", &dir_attrs()).unwrap();
    let small = writer.create_file(&mut disk, dir, "small", b"inline text\n", &attrs()).unwrap();
    let mut expected = pattern(300_077, 5);
    let big = writer.create_file(&mut disk, dir, "big", &expected, &attrs()).unwrap();
    let patch = pattern(10_000, 9);
    writer.write_at(&mut disk, big, 123_457, &patch, 1_789_300_001).unwrap();
    expected[123_457..133_457].copy_from_slice(&patch);
    writer.truncate(&mut disk, big, 400_000, 1_789_300_002).unwrap();
    expected.resize(400_000, 0);

    assert_eq!(writer_read(&mut writer, &mut disk, small, 0, 100), b"inline text\n");
    assert_eq!(writer_read(&mut writer, &mut disk, big, 0, 500_000), expected);
    assert_eq!(writer_read(&mut writer, &mut disk, big, 299_000, 5000), &expected[299_000..304_000]);
    assert_eq!(writer_read(&mut writer, &mut disk, big, 400_000, 10), b"");
    assert_eq!(writer.inode(&mut disk, big).unwrap().size, 400_000);
    let names: Vec<String> = writer.list(&mut disk, dir).unwrap().into_iter().map(|entry| entry.name).collect();
    assert_eq!(names, ["small", "big"]);

    assert!(writer.pending());
    writer.commit(&mut disk).unwrap();
    assert!(!writer.pending());
    assert_eq!(read_path(&mut disk, "/d/big"), expected);
    assert_eq!(writer_read(&mut writer, &mut disk, big, 0, 500_000), expected);
    assert_clean(&mut disk);
}

/// Носитель, который считает записанные байты.
struct Counting {
    inner: MemDisk,
    written: usize,
}

impl BlockDevice for Counting {
    fn sector_size(&self) -> u32 {
        self.inner.sector_size()
    }

    fn sector_count(&self) -> u64 {
        self.inner.sector_count()
    }

    fn read(&mut self, lba: u64, buf: &mut [u8]) -> core::result::Result<(), disk::Error> {
        self.inner.read(lba, buf)
    }

    fn write(&mut self, lba: u64, buf: &[u8]) -> core::result::Result<(), disk::Error> {
        self.written += buf.len();
        self.inner.write(lba, buf)
    }

    fn flush(&mut self) -> core::result::Result<(), disk::Error> {
        self.inner.flush()
    }
}

#[test]
fn a_small_edit_rewrites_a_few_nodes_not_whole_trees() {
    // Фиксация пишет только узлы, чьё содержимое изменилось (30.10): на томе
    // с тремя тысячами файлов — около сотни листьев — одна новая запись
    // трогает единицы узлов. И после нового открытия (раскладка прочитана с
    // диска), и во второй фиксации того же писателя (раскладка из памяти).
    let mut dev = Counting { inner: fresh_volume(128), written: 0 };
    {
        let mut writer = Writer::open(&mut dev, 0).unwrap();
        let dir = writer.create_directory(&mut dev, 256, "many", &dir_attrs()).unwrap();
        for n in 0..3000u32 {
            let text = format!("file {n}\n");
            writer.create_file(&mut dev, dir, &format!("f{n:04}"), text.as_bytes(), &attrs()).unwrap();
        }
        writer.commit(&mut dev).unwrap();
    }
    let whole = dev.written;
    let nodesize = 16 * 1024;
    assert!(whole > 60 * nodesize, "первая фиксация мала для проверки: {whole} байт");

    let mut writer = Writer::open(&mut dev, 0).unwrap();
    for (round, name) in ["one.txt", "two.txt"].into_iter().enumerate() {
        let before = dev.written;
        writer.create_file(&mut dev, 256, name, b"small\n", &attrs()).unwrap();
        writer.commit(&mut dev).unwrap();
        let wrote = dev.written - before;
        assert!(wrote < 16 * nodesize, "правка {round} записала {} узлов из ~{}", wrote / nodesize, whole / nodesize);
    }
    drop(writer);

    let mut disk = dev.inner;
    assert_eq!(read_path(&mut disk, "/two.txt"), b"small\n");
    assert_eq!(read_path(&mut disk, "/many/f2999"), b"file 2999\n");
    let report = assert_clean(&mut disk);
    assert_eq!((report.files, report.directories), (3002, 2));
}

/// Замер, не проверка (`cargo test -p btrfs --release -- --ignored --nocapture
/// commit_cost`): сколько стоит фиксация одной маленькой правки на томе с
/// двадцатью тысячами файлов — то, что осталось у писателя больших томов
/// (хеш всех узлов, вывод деревьев экстентов и свободного места).
#[test]
#[ignore]
fn commit_cost_on_a_big_volume() {
    // `BIG_DIRS` каталогов по тысяче файлов; `BIG_EXTENTS=1` — каждый файл
    // с экстентом (как у Debian и Rider), иначе каждый десятый.
    let dirs: u32 = std::env::var("BIG_DIRS").ok().and_then(|v| v.parse().ok()).unwrap_or(20);
    let extents = std::env::var("BIG_EXTENTS").is_ok_and(|v| v == "1");
    let mib = if extents { 64 + u64::from(dirs) * 12 } else { 512 };
    let mut dev = Counting { inner: fresh_volume(mib), written: 0 };
    let mut writer = Writer::open(&mut dev, 0).unwrap();
    for d in 0..dirs {
        let dir = writer.create_directory(&mut dev, 256, &format!("d{d:02}"), &dir_attrs()).unwrap();
        for n in 0..1000u32 {
            let big = extents || n % 10 == 0;
            let body = pattern(if big { 5000 } else { 300 }, n as u8);
            writer.create_file(&mut dev, dir, &format!("f{n:04}"), &body, &attrs()).unwrap();
        }
    }
    let started = std::time::Instant::now();
    writer.commit(&mut dev).unwrap();
    std::println!("first commit: {:?}, {} KiB written", started.elapsed(), dev.written / 1024);
    for round in 0..3 {
        let before = dev.written;
        let started = std::time::Instant::now();
        writer.create_file(&mut dev, 256, &format!("small{round}"), b"x\n", &attrs()).unwrap();
        writer.commit(&mut dev).unwrap();
        std::println!("small edit commit: {:?}, {} KiB written", started.elapsed(), (dev.written - before) / 1024);
    }
}

#[test]
fn a_big_fs_tree_is_loaded_leaf_by_leaf_and_survives_edits() {
    // Дерево ФС большого тома подгружается листьями (31.10): после нового
    // открытия в памяти — только то, чего касались. Правки в середине дерева,
    // перенос между каталогами, выгрузка после фиксации и подгрузка заново —
    // и всё, чего не трогали, читается с диска прежним.
    let mut dev = Counting { inner: fresh_volume(256), written: 0 };
    {
        let mut writer = Writer::open(&mut dev, 0).unwrap();
        for d in 0..6u32 {
            let dir = writer.create_directory(&mut dev, 256, &format!("d{d}"), &dir_attrs()).unwrap();
            for n in 0..800u32 {
                let body = pattern(if n % 50 == 0 { 9000 } else { 200 }, (d * 7 + n) as u8);
                writer.create_file(&mut dev, dir, &format!("f{n:03}"), &body, &attrs()).unwrap();
            }
        }
        writer.commit(&mut dev).unwrap();
    }

    let mut writer = Writer::open(&mut dev, 0).unwrap();
    let total = 6 * 800 * 4;
    assert!(writer.loaded_items() < total / 4, "открытие подгрузило {} элементов из ~{total}", writer.loaded_items());
    writer.set_loaded_limit(1);

    let d2 = writer.resolve(&mut dev, "/d2").unwrap();
    let d4 = writer.resolve(&mut dev, "/d4").unwrap();
    let f100 = writer.resolve(&mut dev, "/d2/f100").unwrap();
    let mut expected = pattern(9000, (2 * 7 + 100) as u8);
    assert_eq!(writer_read(&mut writer, &mut dev.inner, f100, 0, 20_000), expected);
    let patch = pattern(5000, 77);
    writer.write_at(&mut dev, f100, 1000, &patch, LATER).unwrap();
    expected[1000..6000].copy_from_slice(&patch);
    writer.unlink(&mut dev, d2, "f200", LATER).unwrap();
    writer.rename(&mut dev, d2, "f300", d4, "moved", LATER).unwrap();
    writer.create_file(&mut dev, d4, "new.bin", &pattern(12_000, 5), &attrs()).unwrap();
    writer.commit(&mut dev).unwrap();
    assert_eq!(writer.loaded_items(), 0, "после фиксации выгружено не всё");

    // Подгрузка заново после выгрузки — и вторая правка рядом.
    writer.truncate(&mut dev, f100, 3000, LATER).unwrap();
    expected.truncate(3000);
    writer.commit(&mut dev).unwrap();
    drop(writer);

    let mut disk = dev.inner;
    assert_eq!(read_path(&mut disk, "/d2/f100"), expected);
    assert_eq!(read_path(&mut disk, "/d4/moved"), pattern(9000, (2 * 7 + 300) as u8));
    assert_eq!(read_path(&mut disk, "/d4/new.bin"), pattern(12_000, 5));
    assert_eq!(read_path(&mut disk, "/d5/f799"), pattern(200, (5 * 7 + 799) as u8));
    assert_eq!(read_path(&mut disk, "/d0/f000"), pattern(9000, 0));
    {
        let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
        assert_eq!(fs.resolve(&mut disk, "/d2/f200").err(), Some(Error::NotFound));
        assert_eq!(fs.resolve(&mut disk, "/d2/f300").err(), Some(Error::NotFound));
    }
    let report = assert_clean(&mut disk);
    assert_eq!((report.files, report.directories), (6 * 800, 7));
}

#[test]
fn many_transactions_reuse_the_space_they_free() {
    // Каждая фиксация перестраивает дерево ФС на новом месте. Без повторного
    // использования освобождённых узлов сорок транзакций исписали бы
    // восьмимегабайтный кусок метаданных и потребовали бы нового — поэтому
    // проверяется число кусков, а не объём.
    let mut disk = fresh_volume(128);
    for round in 0..40u32 {
        let mut writer =
            Writer::open(&mut disk, 0).unwrap_or_else(|err| panic!("круг {round}: {err}"));
        let dir = writer.create_directory(&mut disk, 256, &format!("round{round:02}"), &dir_attrs()).unwrap();
        for n in 0..60u32 {
            let text = format!("round {round} file {n}\n");
            writer.create_file(&mut disk, dir, &format!("f{n:03}"), text.as_bytes(), &attrs()).unwrap();
        }
        writer.commit(&mut disk).unwrap_or_else(|err| panic!("круг {round}: {err}"));
    }

    let fs = Btrfs::mount(&mut disk, 0).unwrap();
    assert_eq!(fs.generation(), 41);
    assert_eq!(fs.chunks(), 3, "освобождённые узлы не пошли в дело");
    drop(fs);
    assert_eq!(read_path(&mut disk, "/round07/f042"), b"round 7 file 42\n");
    assert_eq!(read_path(&mut disk, "/round39/f059"), b"round 39 file 59\n");
    let report = assert_clean(&mut disk);
    assert_eq!((report.files, report.directories), (2400, 41));
}

#[test]
fn a_file_larger_than_the_data_chunk_gets_a_new_chunk() {
    let mut disk = fresh_volume(128);
    let big = pattern(20 * MIB as usize, 3);
    let mut writer = Writer::open(&mut disk, 0).unwrap();
    writer.create_file(&mut disk, 256, "twenty.bin", &big, &attrs()).unwrap();
    writer.commit(&mut disk).unwrap();

    let fs = Btrfs::mount(&mut disk, 0).unwrap();
    assert!(fs.chunks() >= 4, "кусков {} — новый не заведён", fs.chunks());
    drop(fs);
    assert_eq!(read_path(&mut disk, "/twenty.bin"), big);
    let report = assert_clean(&mut disk);
    assert_eq!(report.sectors, 20 * MIB / 4096);
}

#[test]
fn writes_into_a_volume_that_mkfs_and_linux_made() {
    // Дерево ФС здесь многоуровневое, дерево свободного места построено ядром
    // Linux, и ни одного байта не писал этот крейт.
    let mut disk = fixture();
    let mut writer = Writer::open(&mut disk, 0).expect("том от mkfs.btrfs не открылся на запись");
    let dir = writer.resolve(&mut disk, "/dir").unwrap();
    writer.create_file(&mut disk, dir, "ours.txt", b"written by freeos\n", &attrs()).unwrap();
    let blob = pattern(300_000, 4);
    writer.create_file(&mut disk, 256, "ours.bin", &blob, &attrs()).unwrap();
    assert_eq!(
        writer.create_file(&mut disk, 256, "hello.txt", b"x", &attrs()).err(),
        Some(Error::Exists)
    );
    writer.commit(&mut disk).expect("фиксация поверх тома от Linux не удалась");

    assert_eq!(read_path(&mut disk, "/dir/ours.txt"), b"written by freeos\n");
    assert_eq!(read_path(&mut disk, "/ours.bin"), blob);
    assert_eq!(read_path(&mut disk, "/hello.txt"), b"hello from btrfs\n");
    assert_eq!(read_path(&mut disk, "/many/f1999"), b"file 1999\n");
    let big = read_path(&mut disk, "/dir/big.bin");
    let expected = b"0123456789abcdef";
    assert!(big.iter().enumerate().all(|(at, byte)| *byte == expected[at % 16]), "чужой файл испорчен");
    let report = assert_clean(&mut disk);
    assert_eq!(report.files, 2006 + 2);
}

#[test]
fn an_interrupted_commit_leaves_the_old_volume_or_the_new_one() {
    let mut base = fresh_volume(128);
    {
        let mut writer = Writer::open(&mut base, 0).unwrap();
        writer.create_file(&mut base, 256, "before.txt", b"committed\n", &attrs()).unwrap();
        writer.commit(&mut base).unwrap();
    }
    let pristine = base.into_vec();
    let payload = pattern(200_000, 5);

    let (mut saw_old, mut saw_new) = (false, false);
    for limit in 0..80 {
        let inner = MemDisk::from_vec(pristine.clone()).unwrap();
        let mut dev = Failing { inner, writes_left: limit };
        let finished = {
            let mut attempt = || -> crate::Result<()> {
                let mut writer = Writer::open(&mut dev, 0)?;
                let dir = writer.create_directory(&mut dev, 256, "after", &dir_attrs())?;
                writer.create_file(&mut dev, dir, "payload.bin", &payload, &attrs())?;
                writer.commit(&mut dev)
            };
            attempt().is_ok()
        };

        let mut disk = dev.inner;
        let generation = Btrfs::mount(&mut disk, 0)
            .unwrap_or_else(|err| panic!("обрыв после {limit}: том не монтируется: {err}"))
            .generation();
        assert_eq!(read_path(&mut disk, "/before.txt"), b"committed\n", "обрыв после {limit}");
        match generation {
            2 => {
                assert!(!finished, "фиксация закончилась, а поколение старое");
                let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
                assert_eq!(fs.resolve(&mut disk, "/after").err(), Some(Error::NotFound));
                saw_old = true;
            }
            3 => {
                assert_eq!(read_path(&mut disk, "/after/payload.bin"), payload, "обрыв после {limit}");
                saw_new = true;
            }
            other => panic!("обрыв после {limit}: поколение {other}"),
        }
        assert_clean(&mut disk);
    }
    assert!(saw_old && saw_new, "обрывы не накрыли обе стороны фиксации");
}

#[test]
fn the_writer_refuses_what_it_must() {
    let mut disk = fresh_volume(128);
    let mut writer = Writer::open(&mut disk, 0).unwrap();
    let file = writer.create_file(&mut disk, 256, "file", b"x", &attrs()).unwrap();
    assert_eq!(writer.create_file(&mut disk, 256, "file", b"y", &attrs()).err(), Some(Error::Exists));
    assert_eq!(writer.create_directory(&mut disk, file, "sub", &dir_attrs()).err(), Some(Error::NotADirectory));
    assert_eq!(writer.create_directory(&mut disk, 256, "a/b", &dir_attrs()).err(), Some(Error::BadName));
    assert_eq!(writer.create_directory(&mut disk, 256, "", &dir_attrs()).err(), Some(Error::BadName));
    assert_eq!(writer.create_directory(&mut disk, 4242, "x", &dir_attrs()).err(), Some(Error::NotFound));
    // Отказы до изменений транзакцию не портят.
    writer.commit(&mut disk).unwrap();
    assert_eq!(read_path(&mut disk, "/file"), b"x");
    assert_clean(&mut disk);
}

#[test]
fn running_out_of_space_is_an_error_not_a_broken_volume() {
    let mut disk = fresh_volume(128);
    let chunk = pattern(16 * MIB as usize, 6);
    let mut stored = 0u32;
    loop {
        assert!(stored < 16, "128 МиБ не могут вместить {stored} файлов по 16 МиБ");
        let mut writer = Writer::open(&mut disk, 0).unwrap();
        match writer.create_file(&mut disk, 256, &format!("fill{stored:02}"), &chunk, &attrs()) {
            Ok(_) => match writer.commit(&mut disk) {
                Ok(()) => stored += 1,
                Err(err) => {
                    assert_eq!(err, Error::NoSpace);
                    break;
                }
            },
            Err(err) => {
                assert_eq!(err, Error::NoSpace);
                // Сорвавшаяся на середине операция не доедет до диска.
                assert_eq!(writer.commit(&mut disk).err(), Some(Error::Aborted));
                break;
            }
        }
    }
    assert!(stored >= 4, "поместилось всего {stored} файлов по 16 МиБ");
    let last = format!("/fill{:02}", stored - 1);
    assert_eq!(read_path(&mut disk, &last), chunk);
    let report = assert_clean(&mut disk);
    assert_eq!(report.files, u64::from(stored));
}

// --- изменение существующего --------------------------------------------------
//
// Запись поверх, укорачивание, удаление и переименование. Как и выше, наш
// читатель согласен с нашим писателем — это не доказательство формата, его даёт
// `cargo xtask btrfs-linux-check`. Здесь то, что без Linux: содержимое до байта,
// освобождение места, отказы и обрыв фиксации посреди правки.

const LATER: u64 = 1_789_400_000;

#[test]
fn overwrites_the_middle_of_a_file_and_writes_past_its_end() {
    let mut disk = fresh_volume(128);
    let mut writer = Writer::open(&mut disk, 0).unwrap();
    let mut expected = pattern(200_000, 8);
    let file = writer.create_file(&mut disk, 256, "data.bin", &expected, &attrs()).unwrap();
    writer.commit(&mut disk).unwrap();

    // Первый и последний сектора тронуты не целиком: их прежние байты обязаны
    // уцелеть, а их суммы — сверены при чтении.
    let patch = pattern(10_000, 9);
    writer.write_at(&mut disk, file, 5_000, &patch, LATER).unwrap();
    expected[5_000..15_000].copy_from_slice(&patch);
    writer.commit(&mut disk).unwrap();
    assert_eq!(read_path(&mut disk, "/data.bin"), expected);

    // Запись за концом оставляет дыру, которая читается нулями.
    writer.write_at(&mut disk, file, 300_000, b"tail", LATER).unwrap();
    expected.resize(300_000, 0);
    expected.extend_from_slice(b"tail");
    writer.commit(&mut disk).unwrap();
    assert_eq!(read_path(&mut disk, "/data.bin"), expected);

    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    let node = fs.resolve(&mut disk, "/data.bin").unwrap();
    assert_eq!((node.size, node.mtime), (300_004, LATER as i64));
    drop(fs);
    assert_clean(&mut disk);
}

#[test]
fn small_files_grow_out_of_the_leaf_and_shrink_back() {
    let mut disk = fresh_volume(128);
    let mut writer = Writer::open(&mut disk, 0).unwrap();
    let file = writer.create_file(&mut disk, 256, "note.txt", b"hello\n", &attrs()).unwrap();
    writer.write_at(&mut disk, file, 6, b"world\n", LATER).unwrap();
    writer.commit(&mut disk).unwrap();
    assert_eq!(read_path(&mut disk, "/note.txt"), b"hello\nworld\n");

    // Больше листа — встроенное содержимое переезжает в экстент.
    let big = pattern(5000, 10);
    writer.write_at(&mut disk, file, 0, &big, LATER).unwrap();
    writer.commit(&mut disk).unwrap();
    assert_eq!(read_path(&mut disk, "/note.txt"), big);

    // Укоротили и снова продлили: хвост последнего сектора обязан быть нулями,
    // а не тем, что там лежало до укорачивания.
    writer.truncate(&mut disk, file, 3000, LATER).unwrap();
    writer.truncate(&mut disk, file, 5000, LATER).unwrap();
    writer.commit(&mut disk).unwrap();
    let mut expected = big[..3000].to_vec();
    expected.resize(5000, 0);
    assert_eq!(read_path(&mut disk, "/note.txt"), expected);
    assert_clean(&mut disk);

    writer.truncate(&mut disk, file, 0, LATER).unwrap();
    writer.commit(&mut disk).unwrap();
    assert_eq!(read_path(&mut disk, "/note.txt"), b"");
    let report = assert_clean(&mut disk);
    assert_eq!(report.sectors, 0, "суммы укороченного до нуля файла остались");

    // Пустой файл снова становится встроенным.
    writer.write_at(&mut disk, file, 0, b"x", LATER).unwrap();
    writer.commit(&mut disk).unwrap();
    assert_eq!(read_path(&mut disk, "/note.txt"), b"x");
    assert_clean(&mut disk);
}

#[test]
fn deleting_frees_data_and_checksums() {
    let mut disk = fresh_volume(128);
    let mut writer = Writer::open(&mut disk, 0).unwrap();
    let big = pattern(4 * MIB as usize, 11);
    writer.create_file(&mut disk, 256, "big.bin", &big, &attrs()).unwrap();
    let dir = writer.create_directory(&mut disk, 256, "dir", &dir_attrs()).unwrap();
    writer.create_file(&mut disk, dir, "inside.txt", b"inside\n", &attrs()).unwrap();
    writer.commit(&mut disk).unwrap();
    let before = Btrfs::mount(&mut disk, 0).unwrap().usage().1;

    assert_eq!(writer.unlink(&mut disk, 256, "dir", LATER).err(), Some(Error::IsADirectory));
    assert_eq!(writer.remove_directory(&mut disk, 256, "big.bin", LATER).err(), Some(Error::NotADirectory));
    assert_eq!(writer.remove_directory(&mut disk, 256, "dir", LATER).err(), Some(Error::NotEmpty));
    assert_eq!(writer.unlink(&mut disk, 256, "nothing", LATER).err(), Some(Error::NotFound));

    writer.unlink(&mut disk, 256, "big.bin", LATER).unwrap();
    writer.unlink(&mut disk, dir, "inside.txt", LATER).unwrap();
    writer.remove_directory(&mut disk, 256, "dir", LATER).unwrap();
    writer.commit(&mut disk).unwrap();

    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    let after = fs.usage().1;
    assert!(after + 4 * MIB <= before, "место не освободилось: было {before}, стало {after}");
    assert_eq!(fs.resolve(&mut disk, "/dir").err(), Some(Error::NotFound));
    let root = fs.root(&mut disk).unwrap();
    assert_eq!(root.size, 0, "размер корня не вернулся к нулю");
    drop(fs);
    let report = assert_clean(&mut disk);
    assert_eq!((report.files, report.directories, report.sectors), (0, 1, 0));
}

/// Жёсткая ссылка (14.12): имя в другом каталоге и в том же, файл живёт до
/// последнего имени, проверка тома довольна.
#[test]
fn a_hard_link_keeps_the_file_until_its_last_name_goes() {
    let mut disk = fresh_volume(128);
    let mut writer = Writer::open(&mut disk, 0).unwrap();
    let dir = writer.create_directory(&mut disk, 256, "ssh", &dir_attrs()).unwrap();
    let file = writer.create_file(&mut disk, dir, "known_hosts", b"host key\n", &attrs()).unwrap();
    writer.hard_link(&mut disk, file, 256, "known_hosts.old", LATER).unwrap();
    writer.hard_link(&mut disk, file, dir, "second", LATER).unwrap();
    assert_eq!(writer.hard_link(&mut disk, file, 256, "known_hosts.old", LATER).err(), Some(Error::Exists));
    assert_eq!(writer.hard_link(&mut disk, dir, 256, "dir-link", LATER).err(), Some(Error::IsADirectory));
    writer.commit(&mut disk).unwrap();
    assert_clean(&mut disk);

    writer.unlink(&mut disk, dir, "known_hosts", LATER).unwrap();
    writer.unlink(&mut disk, dir, "second", LATER).unwrap();
    writer.commit(&mut disk).unwrap();
    {
        let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
        let node = fs.resolve(&mut disk, "/known_hosts.old").unwrap();
        assert_eq!(fs.read_file(&mut disk, &node).unwrap(), b"host key\n");
    }
    assert_clean(&mut disk);

    writer.unlink(&mut disk, 256, "known_hosts.old", LATER).unwrap();
    writer.remove_directory(&mut disk, 256, "ssh", LATER).unwrap();
    writer.commit(&mut disk).unwrap();
    let report = assert_clean(&mut disk);
    assert_eq!((report.files, report.directories), (0, 1));
}

#[test]
fn renames_within_and_across_directories() {
    let mut disk = fresh_volume(128);
    let mut writer = Writer::open(&mut disk, 0).unwrap();
    let a = writer.create_directory(&mut disk, 256, "a", &dir_attrs()).unwrap();
    let b = writer.create_directory(&mut disk, 256, "b", &dir_attrs()).unwrap();
    writer.create_file(&mut disk, a, "x", b"moved\n", &attrs()).unwrap();
    writer.create_file(&mut disk, b, "taken", b"taken\n", &attrs()).unwrap();
    writer.create_directory(&mut disk, a, "sub", &dir_attrs()).unwrap();
    writer.commit(&mut disk).unwrap();

    writer.rename(&mut disk, a, "x", a, "y", LATER).unwrap();
    writer.rename(&mut disk, a, "y", b, "z", LATER).unwrap();
    assert_eq!(writer.rename(&mut disk, b, "z", b, "taken", LATER).err(), Some(Error::Exists));
    writer.rename(&mut disk, a, "sub", a, "renamed", LATER).unwrap();
    assert_eq!(writer.rename(&mut disk, a, "nothing", a, "other", LATER).err(), Some(Error::NotFound));
    // Каталог — в другого родителя, с содержимым (`mkdtemp` и перенос на
    // место, как делает .NET), но не внутрь самого себя.
    let tmp = writer.create_directory(&mut disk, b, "tmp1234", &dir_attrs()).unwrap();
    writer.create_file(&mut disk, tmp, "payload", b"inside\n", &attrs()).unwrap();
    let deep = writer.create_directory(&mut disk, tmp, "deep", &dir_attrs()).unwrap();
    assert_eq!(writer.rename(&mut disk, b, "tmp1234", deep, "loop", LATER).err(), Some(Error::Unsupported));
    assert_eq!(writer.rename(&mut disk, b, "tmp1234", tmp, "self", LATER).err(), Some(Error::Unsupported));
    writer.rename(&mut disk, b, "tmp1234", a, "done", LATER).unwrap();
    writer.commit(&mut disk).unwrap();

    assert_eq!(read_path(&mut disk, "/b/z"), b"moved\n");
    assert_eq!(read_path(&mut disk, "/a/done/payload"), b"inside\n");
    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    assert_eq!(fs.resolve(&mut disk, "/a/x").err(), Some(Error::NotFound));
    assert_eq!(fs.resolve(&mut disk, "/a/y").err(), Some(Error::NotFound));
    assert_eq!(fs.resolve(&mut disk, "/b/tmp1234").err(), Some(Error::NotFound));
    let a_node = fs.resolve(&mut disk, "/a").unwrap();
    let names: Vec<String> = fs.list(&mut disk, &a_node).unwrap().into_iter().map(|entry| entry.name).collect();
    assert_eq!(names, ["renamed", "done"]);
    drop(fs);
    let report = assert_clean(&mut disk);
    assert_eq!((report.files, report.directories), (3, 6));
}

#[test]
fn paths_are_created_the_way_the_installer_needs() {
    let mut disk = fresh_volume(128);
    let mut writer = Writer::open(&mut disk, 0).unwrap();
    let owner = Attributes { mode: 0o600, uid: 1000, gid: 1000, time: LATER };
    writer.write_file_path(&mut disk, "/home/roman/.ssh/authorized_keys", b"ssh-ed25519 AAAA\n", &owner).unwrap();
    assert_eq!(
        writer.write_file_path(&mut disk, "home/roman/.ssh/authorized_keys", b"again", &owner).err(),
        Some(Error::Exists)
    );
    let opt = writer.create_dir_path(&mut disk, "/opt", &Attributes { mode: 0o755, uid: 1000, gid: 1000, time: LATER }).unwrap();
    assert_eq!(writer.create_dir_path(&mut disk, "opt/", &dir_attrs()).unwrap(), opt);
    assert_eq!(
        writer.create_dir_path(&mut disk, "/home/roman/.ssh/authorized_keys/x", &dir_attrs()).err(),
        Some(Error::NotADirectory)
    );
    writer.commit(&mut disk).unwrap();
    drop(writer);

    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    let ssh = fs.resolve(&mut disk, "/home/roman/.ssh").unwrap();
    assert_eq!((ssh.mode, ssh.uid, ssh.gid), (0o755, 1000, 1000));
    let key = fs.resolve(&mut disk, "/home/roman/.ssh/authorized_keys").unwrap();
    assert_eq!((key.mode, key.uid), (0o600, 1000));
    drop(fs);
    assert_eq!(read_path(&mut disk, "/home/roman/.ssh/authorized_keys"), b"ssh-ed25519 AAAA\n");
    assert_clean(&mut disk);
}

#[test]
fn chmod_changes_only_the_permission_bits() {
    let mut disk = fresh_volume(128);
    let mut writer = Writer::open(&mut disk, 0).unwrap();
    let file = writer.create_file(&mut disk, 256, "run.sh", b"#!/bin/sh\n", &attrs()).unwrap();
    let dir = writer.create_directory(&mut disk, 256, "box", &dir_attrs()).unwrap();
    writer.commit(&mut disk).unwrap();
    writer.set_mode(&mut disk, file, 0o4755, LATER).unwrap();
    writer.set_mode(&mut disk, dir, 0o1777, LATER).unwrap();
    assert_eq!(writer.inode(&mut disk, file).unwrap().mode, 0o4755);
    writer.commit(&mut disk).unwrap();
    drop(writer);

    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    let node = fs.resolve(&mut disk, "/run.sh").unwrap();
    assert_eq!((node.kind, node.mode), (FileType::Regular, 0o4755));
    let node = fs.resolve(&mut disk, "/box").unwrap();
    assert_eq!((node.kind, node.mode), (FileType::Directory, 0o1777));
    drop(fs);
    assert_eq!(read_path(&mut disk, "/run.sh"), b"#!/bin/sh\n");
    assert_clean(&mut disk);
}

#[test]
fn chown_changes_only_the_owner() {
    let mut disk = fresh_volume(128);
    let mut writer = Writer::open(&mut disk, 0).unwrap();
    let file = writer.create_file(&mut disk, 256, "note.txt", b"hello\n", &attrs()).unwrap();
    writer.set_mode(&mut disk, file, 0o600, LATER).unwrap();
    writer.commit(&mut disk).unwrap();
    writer.set_owner(&mut disk, file, 1002, 1003, LATER).unwrap();
    writer.commit(&mut disk).unwrap();
    drop(writer);

    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    let node = fs.resolve(&mut disk, "/note.txt").unwrap();
    assert_eq!((node.uid, node.gid, node.mode), (1002, 1003, 0o600));
    drop(fs);
    assert_eq!(read_path(&mut disk, "/note.txt"), b"hello\n");
    assert_clean(&mut disk);
}

#[test]
fn rewriting_a_file_again_and_again_reuses_its_space() {
    // Шестьдесят перезаписей по два мегабайта — это 120 МиБ на томе в 128.
    // Пройти это можно, только освобождая прежние экстенты.
    let mut disk = fresh_volume(128);
    let mut writer = Writer::open(&mut disk, 0).unwrap();
    let file = writer.create_file(&mut disk, 256, "config.bin", &pattern(2 * MIB as usize, 0), &attrs()).unwrap();
    writer.commit(&mut disk).unwrap();
    for round in 1..=60u8 {
        writer
            .write_at(&mut disk, file, 0, &pattern(2 * MIB as usize, round), LATER)
            .unwrap_or_else(|err| panic!("круг {round}: {err}"));
        writer.commit(&mut disk).unwrap_or_else(|err| panic!("круг {round}: {err}"));
    }
    assert_eq!(read_path(&mut disk, "/config.bin"), pattern(2 * MIB as usize, 60));
    let report = assert_clean(&mut disk);
    assert_eq!(report.sectors, 2 * MIB / 4096);
}

#[test]
fn edits_on_a_volume_that_mkfs_and_linux_made() {
    let mut disk = fixture();
    let mut writer = Writer::open(&mut disk, 0).unwrap();
    let big = writer.resolve(&mut disk, "/dir/big.bin").unwrap();
    // Экстенты этого файла сделало ядро Linux.
    writer.write_at(&mut disk, big, 1_000_000, b"FREEOS", LATER).unwrap();
    let mixed = writer.resolve(&mut disk, "/mixed.bin").unwrap();
    writer.truncate(&mut disk, mixed, 1000, LATER).unwrap();
    writer.unlink(&mut disk, 256, "holes.bin", LATER).unwrap();
    let dir = writer.resolve(&mut disk, "/dir").unwrap();
    writer.rename(&mut disk, 256, "hello.txt", dir, "hello2.txt", LATER).unwrap();
    writer.commit(&mut disk).unwrap();

    let data = read_path(&mut disk, "/dir/big.bin");
    let expected = b"0123456789abcdef";
    for (at, byte) in data.iter().enumerate() {
        let want = if (1_000_000..1_000_006).contains(&at) { b"FREEOS"[at - 1_000_000] } else { expected[at % 16] };
        assert_eq!(*byte, want, "разошлось на байте {at}");
    }
    assert_eq!(read_path(&mut disk, "/mixed.bin"), [b'M'; 1000]);
    assert_eq!(read_path(&mut disk, "/dir/hello2.txt"), b"hello from btrfs\n");
    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    assert_eq!(fs.resolve(&mut disk, "/holes.bin").err(), Some(Error::NotFound));
    drop(fs);
    let report = assert_clean(&mut disk);
    assert_eq!(report.files, 2006 - 1);
}

#[test]
fn an_interrupted_edit_leaves_the_old_volume_or_the_new_one() {
    let mut base = fresh_volume(128);
    let original = pattern(300_000, 12);
    {
        let mut writer = Writer::open(&mut base, 0).unwrap();
        writer.create_file(&mut base, 256, "data.bin", &original, &attrs()).unwrap();
        writer.create_file(&mut base, 256, "other.txt", b"other\n", &attrs()).unwrap();
        writer.commit(&mut base).unwrap();
    }
    let pristine = base.into_vec();
    let patch = pattern(50_000, 13);
    let mut edited = original.clone();
    edited[100_000..150_000].copy_from_slice(&patch);

    let (mut saw_old, mut saw_new) = (false, false);
    for limit in 0..60 {
        let inner = MemDisk::from_vec(pristine.clone()).unwrap();
        let mut dev = Failing { inner, writes_left: limit };
        let finished = {
            let mut attempt = || -> crate::Result<()> {
                let mut writer = Writer::open(&mut dev, 0)?;
                let file = writer.resolve(&mut dev, "/data.bin")?;
                writer.write_at(&mut dev, file, 100_000, &patch, LATER)?;
                writer.unlink(&mut dev, 256, "other.txt", LATER)?;
                writer.commit(&mut dev)
            };
            attempt().is_ok()
        };
        let mut disk = dev.inner;
        let generation = Btrfs::mount(&mut disk, 0)
            .unwrap_or_else(|err| panic!("обрыв после {limit}: {err}"))
            .generation();
        match generation {
            2 => {
                assert!(!finished);
                assert_eq!(read_path(&mut disk, "/data.bin"), original, "обрыв после {limit}");
                assert_eq!(read_path(&mut disk, "/other.txt"), b"other\n");
                saw_old = true;
            }
            3 => {
                assert_eq!(read_path(&mut disk, "/data.bin"), edited, "обрыв после {limit}");
                let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
                assert_eq!(fs.resolve(&mut disk, "/other.txt").err(), Some(Error::NotFound));
                saw_new = true;
            }
            other => panic!("обрыв после {limit}: поколение {other}"),
        }
        assert_clean(&mut disk);
    }
    assert!(saw_old && saw_new);
}

/// Детерминированный «шум» правок (24.11, btrfs-churn): xorshift.
struct Churn(u64);

impl Churn {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n.max(1)
    }
}

#[test]
fn churn_of_small_files_keeps_every_commit_working() {
    // 24.11: после установки Proton каждая фиксация раздела состояния
    // отказывала `Unsupported`, и правки пропадали. Подбор раскладки ходил по
    // кругу — дерево свободного места то помещалось в один новый лист, то
    // просило второй, — а запасной путь отказывал на подгружаемом дереве ФС.
    // Здесь — тот же шум, что у Wine и `pkg`: сотни правок на фиксацию
    // (создать, дописать, переписать середину, усечь, перенести, удалить),
    // дерево ФС выгружается после каждой фиксации, писатель иногда
    // открывается заново. До исправления 57-я фиксация кончалась отказом.
    let mut disk = fresh_volume(256);
    let mut rng = Churn(12u64.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut writer = Writer::open(&mut disk, 0).unwrap();
    writer.set_loaded_limit(1);
    let mut dirs: Vec<u64> = alloc::vec![256];
    // (каталог, имя, inode, размер)
    let mut files: Vec<(u64, String, u64, u64)> = Vec::new();
    let data = alloc::vec![0x5au8; 64 * 1024];
    let mut counter = 0u64;
    for round in 0..60 {
        let ops = 1 + rng.below(400);
        for _ in 0..ops {
            counter += 1;
            let time = LATER + counter;
            let done = match rng.below(100) {
                0..=4 => {
                    let parent = dirs[rng.below(dirs.len() as u64) as usize];
                    writer.create_directory(&mut disk, parent, &format!("d{counter}"), &dir_attrs()).map(|n| dirs.push(n))
                }
                5..=34 => {
                    let parent = dirs[rng.below(dirs.len() as u64) as usize];
                    let len = 2049 + rng.below(30_000) as usize;
                    let name = format!("f{counter}");
                    writer.create_file(&mut disk, parent, &name, &data[..len], &attrs()).map(|n| files.push((parent, name, n, len as u64)))
                }
                35..=54 if !files.is_empty() => {
                    let (parent, name, _, _) = files.swap_remove(rng.below(files.len() as u64) as usize);
                    writer.unlink(&mut disk, parent, &name, time)
                }
                55..=69 if !files.is_empty() => {
                    let at = rng.below(files.len() as u64) as usize;
                    let len = 2049 + rng.below(30_000) as usize;
                    let end = files[at].3;
                    files[at].3 += len as u64;
                    writer.write_at(&mut disk, files[at].2, end, &data[..len], time).map(|_| ())
                }
                70..=79 if !files.is_empty() => {
                    let at = rng.below(files.len() as u64) as usize;
                    let offset = rng.below(files[at].3 + 1);
                    let len = 2049 + rng.below(30_000) as usize;
                    files[at].3 = files[at].3.max(offset + len as u64);
                    writer.write_at(&mut disk, files[at].2, offset, &data[..len], time).map(|_| ())
                }
                80..=87 if !files.is_empty() => {
                    let at = rng.below(files.len() as u64) as usize;
                    let size = rng.below(files[at].3 + 1);
                    files[at].3 = size;
                    writer.truncate(&mut disk, files[at].2, size, time)
                }
                88..=95 if !files.is_empty() => {
                    let at = rng.below(files.len() as u64) as usize;
                    let parent = dirs[rng.below(dirs.len() as u64) as usize];
                    let name = format!("r{counter}");
                    let (old_parent, old_name) = (files[at].0, files[at].1.clone());
                    writer.rename(&mut disk, old_parent, &old_name, parent, &name, time).map(|()| {
                        files[at].0 = parent;
                        files[at].1 = name;
                    })
                }
                _ if !files.is_empty() => {
                    let at = rng.below(files.len() as u64) as usize;
                    writer.set_times(&mut disk, files[at].2, Some(time), Some(time), time)
                }
                _ => Ok(()),
            };
            done.unwrap_or_else(|err| panic!("правка {counter}: {err}"));
        }
        writer.commit(&mut disk).unwrap_or_else(|err| panic!("фиксация {round}: {err}"));
        if rng.below(20) == 0 {
            writer = Writer::open(&mut disk, 0).unwrap();
            writer.set_loaded_limit(1);
        }
    }
    drop(writer);

    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    assert_eq!(fs.generation(), 61);
    for (parent, name, number, size) in &files {
        let entry = fs.inode(&mut disk, *number).unwrap_or_else(|err| panic!("{name} в {parent}: {err}"));
        assert_eq!(entry.size, *size, "{name}");
        let content = fs.read_file(&mut disk, &entry).unwrap();
        assert!(content.iter().all(|&byte| byte == 0x5a), "{name}");
    }
    drop(fs);
    let report = assert_clean(&mut disk);
    assert_eq!(report.files, files.len() as u64);
}

/// 18.12 (CI 50159771223, сценарий `pkg-remove-reset`): `pkg remove debian`
/// на разделе состояния - 216 файлов в дереве каталогов, затем каталоги
/// снизу вверх, затем запись реестра в другом каталоге, одна фиксация. В CI
/// после сброса запись реестра пропала, а файлы остались; писатель здесь ни
/// при чём (причина - пропущенная фиксация `sync`, `flush_now` в
/// `kernel/src/fs/btrfsfs.rs`), проверка остаётся сторожем писателя.
/// `reopen` - писатель открыт заново после установки (подгружаемое дерево
/// ФС), иначе тот же, что ставил.
fn package_remove_sticks(reopen: bool) {
    let mut disk = fresh_volume(256);
    let mut writer = Writer::open(&mut disk, 0).unwrap();
    let opt = writer.create_directory(&mut disk, 256, "opt", &dir_attrs()).unwrap();
    let var = writer.create_directory(&mut disk, 256, "var", &dir_attrs()).unwrap();
    let lib = writer.create_directory(&mut disk, var, "lib", &dir_attrs()).unwrap();
    let registry = writer.create_directory(&mut disk, lib, "pkg", &dir_attrs()).unwrap();
    // Соседи: прочее состояние (/etc, /home) и другие записи реестра.
    let etc = writer.create_directory(&mut disk, 256, "etc", &dir_attrs()).unwrap();
    for n in 0..300u32 {
        writer.create_file(&mut disk, etc, &format!("conf{n:03}"), &pattern(300, n as u8), &attrs()).unwrap();
    }
    for name in ["drivers.pkg", "vlc.pkg"] {
        writer.create_file(&mut disk, registry, name, b"name=x\n", &attrs()).unwrap();
    }
    writer.commit(&mut disk).unwrap();

    // Установка: каталоги и файлы так, как их пишет ядро (пустой файл, потом
    // куски по 128 КиБ).
    let root = writer.create_directory(&mut disk, opt, "debian", &dir_attrs()).unwrap();
    let mut dirs: Vec<(u64, u64, String)> = Vec::new(); // (родитель, номер, имя)
    let mut files: Vec<(u64, String)> = Vec::new();
    let mut parent = root;
    for (d, name) in ["bin", "usr", "lib", "x86_64-linux-gnu", "share", "doc"].iter().enumerate() {
        let dir = writer.create_directory(&mut disk, if d % 2 == 0 { root } else { parent }, name, &dir_attrs()).unwrap();
        dirs.push((if d % 2 == 0 { root } else { parent }, dir, String::from(*name)));
        parent = dir;
        for n in 0..36u32 {
            let file = format!("{name}-{n:02}");
            let number = writer.create_file(&mut disk, dir, &file, &[], &attrs()).unwrap();
            let len = [200usize, 9000, 140_000, 300_000][(n % 4) as usize];
            let body = pattern(len, (d as u32 * 31 + n) as u8);
            for (k, piece) in body.chunks(128 * 1024).enumerate() {
                writer.write_at(&mut disk, number, (k * 128 * 1024) as u64, piece, LATER).unwrap();
            }
            files.push((dir, file));
        }
    }
    writer.create_file(&mut disk, registry, "debian.pkg", b"name=debian\n", &attrs()).unwrap();
    writer.commit(&mut disk).unwrap();
    if reopen {
        writer = Writer::open(&mut disk, 0).unwrap();
        writer.set_loaded_limit(1);
    }

    // Удаление по порядку `pkg remove`.
    for (dir, file) in &files {
        writer.unlink(&mut disk, *dir, file, LATER + 1).unwrap_or_else(|err| panic!("{file}: {err}"));
    }
    for (parent, dir, name) in dirs.iter().rev() {
        let _ = dir;
        writer.remove_directory(&mut disk, *parent, name, LATER + 1).unwrap_or_else(|err| panic!("{name}: {err}"));
    }
    writer.remove_directory(&mut disk, opt, "debian", LATER + 1).unwrap();
    writer.unlink(&mut disk, registry, "debian.pkg", LATER + 1).unwrap();
    writer.commit(&mut disk).unwrap();
    drop(writer);

    let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
    assert_eq!(fs.resolve(&mut disk, "/var/lib/pkg/debian.pkg").err(), Some(Error::NotFound));
    assert_eq!(fs.resolve(&mut disk, "/opt/debian/bin/bin-00").err(), Some(Error::NotFound), "файл пакета пережил удаление");
    assert_eq!(fs.resolve(&mut disk, "/opt/debian").err(), Some(Error::NotFound), "каталог пакета пережил удаление");
    assert!(fs.resolve(&mut disk, "/var/lib/pkg/vlc.pkg").is_ok());
    drop(fs);
    let report = assert_clean(&mut disk);
    assert_eq!(report.files, 302);
}

#[test]
fn a_package_remove_sticks_with_the_same_writer() {
    package_remove_sticks(false);
}

#[test]
fn a_package_remove_sticks_with_a_reopened_writer() {
    package_remove_sticks(true);
}

// --- 18.12: файлы, которых никто не писал (CI 50325562008) -----------------------
//
// В цепочке proton-tmnf -> proton-perf -> proton-tmnf-run `/opt/proton/lib/wine/x86_64-unix/wine`
// после proton-perf перестал запускаться (ENOEXEC), хотя proton-perf его не писал: он
// стирал и заново создавал префикс `~/.proton` (тысячи файлов) на томе с большим
// деревом ФС, которое писатель держит в памяти по листьям. Здесь то же в малом: после
// любой череды фиксаций и после обрыва на любой записи файл, который никто не трогал,
// читается байт в байт.

/// Каталог `/opt/proton`: (путь, содержимое) всех файлов, `wine` - среди них.
fn install_proton(disk: &mut dyn BlockDevice) -> Vec<(String, Vec<u8>)> {
    let mut writer = Writer::open(disk, 0).unwrap();
    writer.set_loaded_limit(64);
    let mut files = Vec::new();
    let sizes = [120usize, 3000, 9000, 40_000, 5000, 700];
    for d in 0..24u32 {
        let dir = format!("/opt/proton/lib/d{d:02}");
        writer.create_dir_path(disk, &dir, &dir_attrs()).unwrap();
        for n in 0..70u32 {
            let path = format!("{dir}/f{n:03}.so");
            let body = pattern(sizes[((d + n) % 6) as usize], (d * 7 + n) as u8);
            writer.write_file_path(disk, &path, &body, &attrs()).unwrap();
            files.push((path, body));
            if files.len() % 300 == 0 {
                writer.commit(disk).unwrap();
            }
        }
        if d == 11 {
            let wine = pattern(700_000, 77);
            writer.create_dir_path(disk, "/opt/proton/lib/wine/x86_64-unix", &dir_attrs()).unwrap();
            writer.write_file_path(disk, "/opt/proton/lib/wine/x86_64-unix/wine", &wine, &attrs()).unwrap();
            files.push((String::from("/opt/proton/lib/wine/x86_64-unix/wine"), wine));
        }
    }
    writer.create_dir_path(disk, "/home/roman", &dir_attrs()).unwrap();
    writer.commit(disk).unwrap();
    files
}

/// Один «прогон Wine»: `rm -rf ~/.proton`, затем новый префикс - файлы, дописывания
/// кусками, перезаписи и удаления, с фиксациями, как у службы раз в 5 с.
fn wineboot_round(writer: &mut Writer, disk: &mut dyn BlockDevice, round: u32) -> crate::Result<()> {
    let home = writer.resolve(disk, "/home/roman")?;
    if let Ok(prefix) = writer.resolve(disk, "/home/roman/.proton") {
        let mut stack = alloc::vec![(home, prefix, String::from(".proton"))];
        let mut order = Vec::new();
        while let Some((parent, dir, name)) = stack.pop() {
            for entry in writer.list(disk, dir)? {
                if entry.name == "." || entry.name == ".." {
                    continue;
                }
                if entry.kind == FileType::Directory {
                    stack.push((dir, entry.inode, entry.name.clone()));
                } else {
                    writer.unlink(disk, dir, &entry.name, LATER)?;
                }
            }
            order.push((parent, name));
        }
        for (parent, name) in order.into_iter().rev() {
            writer.remove_directory(disk, parent, &name, LATER)?;
        }
        writer.commit(disk)?;
    }
    let prefix = writer.create_directory(disk, home, ".proton", &dir_attrs())?;
    for d in 0..6u32 {
        let dir = writer.create_directory(disk, prefix, &format!("sys{d}"), &dir_attrs())?;
        for n in 0..90u32 {
            let len = [64usize, 4096, 13_000, 150_000, 900][((n + round) % 5) as usize];
            let number = writer.create_file(disk, dir, &format!("x{n:03}.dll"), &[], &attrs())?;
            let body = pattern(len, (round * 13 + d * 5 + n) as u8);
            for (k, piece) in body.chunks(32 * 1024).enumerate() {
                writer.write_at(disk, number, (k * 32 * 1024) as u64, piece, LATER)?;
            }
            if n % 7 == 3 {
                // Перезапись середины (реестр, журналы).
                let patch = pattern(len.min(2000), 200);
                writer.write_at(disk, number, (len / 3) as u64, &patch, LATER)?;
            }
            if n % 11 == 5 {
                writer.unlink(disk, dir, &format!("x{n:03}.dll"), LATER)?;
            }
            if n % 30 == 29 {
                writer.commit(disk)?;
            }
        }
    }
    writer.commit(disk)
}

fn assert_untouched(disk: &mut MemDisk, files: &[(String, Vec<u8>)], when: &str) {
    let mut fs = Btrfs::mount(disk, 0).unwrap_or_else(|err| panic!("{when}: том не монтируется: {err}"));
    for (path, body) in files {
        let node = fs.resolve(disk, path).unwrap_or_else(|err| panic!("{when}: {path}: {err}"));
        let got = fs.read_file(disk, &node).unwrap_or_else(|err| panic!("{when}: {path}: {err}"));
        assert!(got == *body, "{when}: {path} изменился, хотя его никто не писал");
    }
}

#[test]
fn paged_edits_never_change_a_file_nobody_wrote() {
    let mut disk = fresh_volume(256);
    let files = install_proton(&mut disk);
    assert_untouched(&mut disk, &files, "после установки");
    for round in 0..3u32 {
        // Каждая загрузка - новый писатель, дерево ФС по листьям.
        let mut writer = Writer::open(&mut disk, 0).unwrap();
        writer.set_loaded_limit(1);
        wineboot_round(&mut writer, &mut disk, round).unwrap();
        drop(writer);
        assert_untouched(&mut disk, &files, &format!("после прогона {round}"));
        assert_clean(&mut disk);
    }
}

/// Устройство, на которое после `cut` записей не попадает ничего: так диск видит
/// выключение питания (или `kill` QEMU).
struct PowerCut {
    inner: MemDisk,
    writes: usize,
    cut: usize,
}

impl BlockDevice for PowerCut {
    fn sector_size(&self) -> u32 {
        self.inner.sector_size()
    }

    fn sector_count(&self) -> u64 {
        self.inner.sector_count()
    }

    fn read(&mut self, lba: u64, buf: &mut [u8]) -> core::result::Result<(), disk::Error> {
        self.inner.read(lba, buf)
    }

    fn write(&mut self, lba: u64, buf: &[u8]) -> core::result::Result<(), disk::Error> {
        self.writes += 1;
        if self.writes > self.cut {
            return Err(disk::Error::OutOfRange);
        }
        self.inner.write(lba, buf)
    }

    fn flush(&mut self) -> core::result::Result<(), disk::Error> {
        self.inner.flush()
    }
}

#[test]
fn a_power_cut_during_a_prefix_rebuild_keeps_untouched_files() {
    // Том после установки и одного прогона; затем второй прогон на одном писателе
    // (как у ядра: десятки фиксаций), и питание пропадает после `cut` записей.
    let mut base = fresh_volume(256);
    let files = install_proton(&mut base);
    {
        let mut writer = Writer::open(&mut base, 0).unwrap();
        writer.set_loaded_limit(1);
        wineboot_round(&mut writer, &mut base, 0).unwrap();
    }
    let pristine = base.into_vec();

    // Сколько записей делает прогон целиком.
    let total = {
        let mut dev = PowerCut { inner: MemDisk::from_vec(pristine.clone()).unwrap(), writes: 0, cut: usize::MAX };
        let mut writer = Writer::open(&mut dev, 0).unwrap();
        writer.set_loaded_limit(1);
        wineboot_round(&mut writer, &mut dev, 1).unwrap();
        dev.writes
    };
    assert!(total > 100, "прогон сделал всего {total} записей");

    let mut generations = alloc::collections::BTreeSet::new();
    let step = (total / 97).max(1);
    let mut cut = 0;
    while cut <= total {
        let mut dev = PowerCut { inner: MemDisk::from_vec(pristine.clone()).unwrap(), writes: 0, cut };
        {
            let mut writer = Writer::open(&mut dev, 0).unwrap();
            writer.set_loaded_limit(1);
            // Ошибка записи обрывает прогон: дальше на диск не попадает ничего - как
            // при `kill` QEMU.
            let _ = wineboot_round(&mut writer, &mut dev, 1);
        }
        let mut disk = dev.inner;
        let generation = Btrfs::mount(&mut disk, 0)
            .unwrap_or_else(|err| panic!("обрыв после {cut} из {total}: том не монтируется: {err}"))
            .generation();
        generations.insert(generation);
        assert_untouched(&mut disk, &files, &format!("обрыв после {cut} из {total}"));
        let mut fs = Btrfs::mount(&mut disk, 0).unwrap();
        let report = fs.check(&mut disk).expect("проверка не дошла до конца");
        assert!(report.is_clean(), "обрыв после {cut} из {total}: {:?}", report.problems);
        cut += step;
    }
    assert!(generations.len() > 3, "обрывы не попали между фиксациями: {generations:?}");
}

// --- размер тома (21.12, «Управление дисками») ---------------------------------

/// Куски и отрезки устройства сходятся, лежат внутри тома и не перекрываются.
fn assert_device_layout(disk: &mut dyn BlockDevice, when: &str) -> u64 {
    let writer = Writer::open(disk, 0).unwrap_or_else(|err| panic!("{when}: писатель не открылся: {err}"));
    let (total, chunks, mut extents) = writer.device_layout();
    let mut physical: Vec<(u64, u64)> = chunks.iter().map(|&(_, len, at)| (at, len)).collect();
    physical.sort_unstable();
    extents.sort_unstable();
    assert_eq!(physical, extents, "{when}: куски и отрезки устройства расходятся");
    for pair in physical.windows(2) {
        assert!(pair[0].0 + pair[0].1 <= pair[1].0, "{when}: куски перекрываются: {pair:?}");
    }
    for &(at, len) in &physical {
        assert!(at + len <= total, "{when}: кусок {at}+{len} за концом тома {total}");
        assert!(at >= MIB, "{when}: кусок в первом мегабайте");
    }
    total
}

fn write_file(disk: &mut dyn BlockDevice, name: &str, data: &[u8]) {
    let mut writer = Writer::open(disk, 0).unwrap();
    writer.create_file(disk, 256, name, data, &attrs()).unwrap();
    writer.commit(disk).unwrap();
}

#[test]
fn a_grown_volume_takes_the_new_space() {
    // Раздел 512 МиБ, том на первой половине.
    let mut disk = MemDisk::new(512 * MIB / 512).unwrap();
    format(&mut disk, 0, 256 * MIB / 512, &options()).unwrap();
    let keep = pattern(3 * MIB as usize, 9);
    write_file(&mut disk, "keep.bin", &keep);
    {
        let mut writer = Writer::open(&mut disk, 0).unwrap();
        writer.resize(&mut disk, 512 * MIB).unwrap();
        assert_eq!(writer.total_bytes(), 512 * MIB);
    }
    assert_eq!(Btrfs::mount(&mut disk, 0).unwrap().usage().0, 512 * MIB);
    assert_eq!(assert_device_layout(&mut disk, "после расширения"), 512 * MIB);
    // Файл, которому места в старом томе не хватило бы.
    let big = pattern(300 * MIB as usize, 3);
    write_file(&mut disk, "big.bin", &big);
    assert_eq!(read_path(&mut disk, "/keep.bin"), keep);
    assert_eq!(read_path(&mut disk, "/big.bin"), big);
    assert_clean(&mut disk);
    assert_device_layout(&mut disk, "после записи");
}

/// Том 512 МиБ: A (230 МиБ) и B (30 МиБ), A удалён — кусок B лежит за
/// 256 МиБ, а перед ним пустые куски A.
fn volume_with_tail_data() -> (MemDisk, Vec<u8>) {
    let mut disk = fresh_volume(512);
    let a = pattern(230 * MIB as usize, 1);
    let b = pattern(30 * MIB as usize, 2);
    write_file(&mut disk, "a.bin", &a);
    write_file(&mut disk, "b.bin", &b);
    write_file(&mut disk, "small.txt", b"small\n");
    {
        let mut writer = Writer::open(&mut disk, 0).unwrap();
        writer.unlink(&mut disk, 256, "a.bin", 1).unwrap();
        writer.commit(&mut disk).unwrap();
    }
    let (_, chunks, _) = Writer::open(&mut disk, 0).unwrap().device_layout();
    assert!(chunks.iter().any(|&(_, len, at)| at + len > 256 * MIB), "кусков за 256 МиБ нет: {chunks:?}");
    (disk, b)
}

#[test]
fn a_shrunk_volume_moves_its_tail_inside() {
    let (mut disk, b) = volume_with_tail_data();
    {
        let mut writer = Writer::open(&mut disk, 0).unwrap();
        let min = writer.min_bytes().unwrap();
        assert!(min <= 256 * MIB, "оценка {min}");
        // Меньше, чем занято, — отказ без единой записи.
        assert!(writer.resize(&mut disk, 128 * MIB).is_err());
    }
    assert_eq!(read_path(&mut disk, "/b.bin"), b);
    {
        let mut writer = Writer::open(&mut disk, 0).unwrap();
        writer.resize(&mut disk, 256 * MIB).unwrap();
    }
    assert_eq!(assert_device_layout(&mut disk, "после сжатия"), 256 * MIB);
    assert_eq!(Btrfs::mount(&mut disk, 0).unwrap().usage().0, 256 * MIB);
    assert_eq!(read_path(&mut disk, "/b.bin"), b);
    assert_clean(&mut disk);
    // Хвост раздела больше не нужен тому: затираем — том обязан жить.
    let mut raw = disk.into_vec();
    raw[256 * MIB as usize..].fill(0xA5);
    let mut disk = MemDisk::from_vec(raw).unwrap();
    assert_eq!(read_path(&mut disk, "/b.bin"), b);
    // И пишется дальше.
    write_file(&mut disk, "after.txt", b"after shrink\n");
    assert_eq!(read_path(&mut disk, "/after.txt"), b"after shrink\n");
    assert_clean(&mut disk);
    assert_device_layout(&mut disk, "после записи");
}

#[test]
fn a_power_cut_during_a_shrink_leaves_the_old_volume_or_the_new_one() {
    let (base, b) = volume_with_tail_data();
    let pristine = base.into_vec();
    let total = {
        let mut dev = PowerCut { inner: MemDisk::from_vec(pristine.clone()).unwrap(), writes: 0, cut: usize::MAX };
        let mut writer = Writer::open(&mut dev, 0).unwrap();
        writer.resize(&mut dev, 256 * MIB).unwrap();
        dev.writes
    };
    let step = (total / 31).max(1);
    let (mut saw_old, mut saw_new) = (false, false);
    let mut cut = 0;
    while cut <= total + step {
        let mut dev = PowerCut { inner: MemDisk::from_vec(pristine.clone()).unwrap(), writes: 0, cut };
        {
            let mut writer = Writer::open(&mut dev, 0).unwrap();
            let _ = writer.resize(&mut dev, 256 * MIB);
        }
        let mut disk = dev.inner;
        let when = format!("обрыв после {cut} из {total}");
        let size = Btrfs::mount(&mut disk, 0).unwrap_or_else(|err| panic!("{when}: том не монтируется: {err}")).usage().0;
        match size {
            s if s == 512 * MIB => saw_old = true,
            s if s == 256 * MIB => saw_new = true,
            other => panic!("{when}: размер {other}"),
        }
        assert_eq!(read_path(&mut disk, "/b.bin"), b, "{when}");
        assert_clean(&mut disk);
        assert_device_layout(&mut disk, &when);
        cut += step;
    }
    assert!(saw_old && saw_new, "обрывы не накрыли обе стороны");
}

#[test]
fn a_power_cut_during_a_grow_leaves_the_old_size_or_the_new_one() {
    let mut base = MemDisk::new(512 * MIB / 512).unwrap();
    format(&mut base, 0, 200 * MIB / 512, &options()).unwrap();
    let keep = pattern(2 * MIB as usize, 4);
    write_file(&mut base, "keep.bin", &keep);
    let pristine = base.into_vec();
    let (mut saw_old, mut saw_new) = (false, false);
    for cut in 0..40 {
        let mut dev = PowerCut { inner: MemDisk::from_vec(pristine.clone()).unwrap(), writes: 0, cut };
        {
            let mut writer = Writer::open(&mut dev, 0).unwrap();
            let _ = writer.resize(&mut dev, 500 * MIB);
        }
        let mut disk = dev.inner;
        let size = Btrfs::mount(&mut disk, 0).unwrap().usage().0;
        if size == 200 * MIB {
            saw_old = true;
        } else {
            assert_eq!(size, 500 * MIB, "обрыв после {cut}");
            saw_new = true;
        }
        assert_eq!(read_path(&mut disk, "/keep.bin"), keep);
        assert_clean(&mut disk);
        assert_device_layout(&mut disk, &format!("обрыв после {cut}"));
    }
    assert!(saw_old && saw_new);
}

#[test]
fn the_label_changes_in_one_commit() {
    let mut disk = fresh_volume(128);
    {
        let mut writer = Writer::open(&mut disk, 0).unwrap();
        writer.set_label(&mut disk, "DATA1").unwrap();
        assert_eq!(writer.label(), "DATA1");
        assert_eq!(writer.set_label(&mut disk, &"x".repeat(300)).err(), Some(Error::BadName));
    }
    assert_eq!(Btrfs::mount(&mut disk, 0).unwrap().label(), "DATA1");
    assert_clean(&mut disk);
}

// --- расширение влево (23.12, «Освободить место, занятое системой») ------------

/// Том `mib` МиБ, начинающийся с `front` МиБ диска; перед ним — мусор.
fn volume_behind_a_gap(front: u64, mib: u64) -> (MemDisk, Vec<u8>) {
    let mut raw = alloc::vec![0xA5u8; ((front + mib) * MIB) as usize];
    raw[(front * MIB) as usize..].fill(0);
    let mut disk = MemDisk::from_vec(raw).unwrap();
    let first = front * MIB / 512;
    format(&mut disk, first, mib * MIB / 512, &options()).unwrap();
    let data = pattern(40 * MIB as usize, 7);
    let mut writer = Writer::open(&mut disk, first).unwrap();
    writer.create_file(&mut disk, 256, "keep.bin", &data, &attrs()).unwrap();
    writer.create_file(&mut disk, 256, "small.txt", b"small", &attrs()).unwrap();
    writer.commit(&mut disk).unwrap();
    (disk, data)
}

fn expect_volume(disk: &mut MemDisk, first: u64, total: u64, data: &[u8], when: &str) {
    let mut fs = Btrfs::mount(disk, first).unwrap_or_else(|err| panic!("{when}: том с {first} не монтируется: {err}"));
    assert_eq!(fs.usage().0, total, "{when}: размер");
    let node = fs.resolve(disk, "/keep.bin").unwrap();
    assert!(fs.read_file(disk, &node).unwrap() == data, "{when}: файл не тот");
    let report = fs.check(disk).unwrap();
    assert!(report.is_clean(), "{when}: {:?}", report.problems);
}

#[test]
fn the_front_moves_left_without_moving_data() {
    let (mut disk, data) = volume_behind_a_gap(256, 256);
    let before = disk.as_bytes().to_vec();
    {
        let mut writer = Writer::open(&mut disk, 256 * MIB / 512).unwrap();
        assert_eq!(writer.extend_front(&mut disk, 64 * MIB).err(), Some(Error::TooSmall));
        assert_eq!(writer.extend_front(&mut disk, 300 * MIB).err(), Some(Error::TooSmall));
        writer.extend_front(&mut disk, 200 * MIB).unwrap();
        assert_eq!(writer.total_bytes(), 456 * MIB);
    }
    // До правки таблицы разделов прежний том жив весь, на прежнем месте.
    expect_volume(&mut disk, 256 * MIB / 512, 256 * MIB, &data, "прежнее начало");
    // И новый — с нового начала.
    let front = 56 * MIB / 512;
    expect_volume(&mut disk, front, 456 * MIB, &data, "новое начало");
    // Перед новым началом не тронуто ничего.
    assert!(disk.as_bytes()[..56 * MIB as usize] == before[..56 * MIB as usize]);

    // Том пишется дальше и занимает освободившееся.
    let big = pattern(250 * MIB as usize, 5);
    let mut writer = Writer::open(&mut disk, front).unwrap();
    writer.create_file(&mut disk, 256, "big.bin", &big, &attrs()).unwrap();
    writer.unlink(&mut disk, 256, "small.txt", 1).unwrap();
    writer.commit(&mut disk).unwrap();
    let (total, chunks, mut extents) = writer.device_layout();
    let mut physical: Vec<(u64, u64)> = chunks.iter().map(|&(_, len, at)| (at, len)).collect();
    physical.sort_unstable();
    extents.sort_unstable();
    assert_eq!(physical, extents);
    assert!(physical.windows(2).all(|pair| pair[0].0 + pair[0].1 <= pair[1].0));
    assert!(physical.iter().all(|&(at, len)| at >= MIB && at + len <= total));
    drop(writer);
    expect_volume(&mut disk, front, 456 * MIB, &data, "после записи");
}

#[test]
fn a_power_cut_while_the_front_moves_keeps_the_old_volume() {
    let (base, data) = volume_behind_a_gap(256, 200);
    let pristine = base.into_vec();
    let first = 256 * MIB / 512;
    for cut in 0..60 {
        let mut dev = PowerCut { inner: MemDisk::from_vec(pristine.clone()).unwrap(), writes: 0, cut };
        let done = Writer::open(&mut dev, first).unwrap().extend_front(&mut dev, 256 * MIB).is_ok();
        let mut disk = dev.inner;
        // Таблица разделов ещё прежняя: открывается прежний том, и повтор
        // начинается с него же.
        expect_volume(&mut disk, first, 200 * MIB, &data, &format!("обрыв после {cut}"));
        Writer::open(&mut disk, first).unwrap().extend_front(&mut disk, 256 * MIB).unwrap();
        expect_volume(&mut disk, 0, 456 * MIB, &data, &format!("повтор после {cut}"));
        if done {
            return;
        }
    }
    panic!("за шестьдесят записей расширение не кончилось");
}
