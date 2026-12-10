//! Загрузочный образ ISO 9660 с El Torito: то, что можно отдать человеку.
//!
//! # Зачем он, когда есть образ диска
//!
//! Затем, что образ диска нужно куда-то записать, а ISO — подключить. Гипервизор
//! (VirtualBox, VMware, Hyper-V) принимает его как привод одним пунктом меню, и
//! система стартует, ничего на диск не записывая. Это единственный способ
//! показать её тому, у кого нет ни QEMU, ни свободной машины, ни желания
//! разбираться ни в том, ни в другом.
//!
//! # Как это грузится
//!
//! Не через ISO 9660. Прошивка UEFI читает **El Torito** — таблицу загрузочных
//! записей, придуманную для CD, — находит там запись с платформой `0xEF` («EFI»)
//! и берёт из неё образ, который монтирует как обычный раздел FAT. Дальше всё
//! как с флешки: `\EFI\BOOT\BOOTX64.EFI` (или `BOOTAA64.EFI`) и наш загрузчик.
//!
//! Отсюда устройство образа: внутри ISO лежит целиком готовый том FAT32 — тот
//! же самый, который [`crate::fat32`] пишет на ESP, собранный тем же кодом. ISO
//! 9660 вокруг него нужен ровно для того, чтобы носитель считался носителем:
//! чтобы у него были дескриптор тома, таблица путей и корневой каталог.
//!
//! # Чего здесь нет намеренно
//!
//! * **Rock Ridge и Joliet.** Это расширения для длинных имён и прав в самом ISO
//!   9660. Файлы, которые важны, лежат внутри загрузочного образа FAT, а не в
//!   ISO, и единственный файл снаружи — текстовый.
//! * **BIOS-загрузки (`isohybrid`, `isolinux`).** Проект грузится только через
//!   UEFI, и вторая загрузочная запись означала бы вторую цепочку загрузки,
//!   которую нечем проверить.
//!
//! # Гибрид
//!
//! Первые 32 КиБ тома (системная область) свободны: сборщик образа кладёт туда
//! защитный MBR и GPT с разделом ESP, указывающим на тот же образ FAT32, что
//! лежит в El Torito. Так один файл грузится и как CD/виртуальный привод, и при
//! записи на флешку «как есть». Дерево каталогов нужно для зеркала малых
//! файлов (`/EFI/BOOT`, `/FREEOS`): им пользуются режим ISO в Rufus и Ventoy.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// Размер логического сектора ISO 9660. Не 512: у оптического носителя блок
/// всегда 2048 байт, и все поля дескрипторов считают именно в них.
pub const SECTOR_SIZE: usize = 2048;

/// Первые шестнадцать секторов (32 КиБ) — «системная область»: место под код
/// и таблицы разделов тех, кто грузится не через El Torito. Сборщик образа
/// кладёт сюда защитный MBR и GPT (512-байтные сектора 0..33), чтобы тот же
/// файл, записанный на флешку «как есть», грузился прошивкой UEFI по таблице
/// разделов (гибридный ISO, как у Ubuntu). Здесь она остаётся нулевой.
pub const SYSTEM_AREA_SECTORS: usize = 16;

/// Сектор с основным дескриптором тома.
const PVD_SECTOR: usize = SYSTEM_AREA_SECTORS;
/// Сектор с загрузочной записью El Torito.
const BOOT_RECORD_SECTOR: usize = PVD_SECTOR + 1;
/// Сектор с признаком конца набора дескрипторов.
const TERMINATOR_SECTOR: usize = BOOT_RECORD_SECTOR + 1;
/// Сектор с каталогом загрузочных записей El Torito.
const BOOT_CATALOG_SECTOR: usize = TERMINATOR_SECTOR + 1;
/// Сектор, с которого идут таблицы путей, каталоги и содержимое.
const FIRST_TABLE_SECTOR: usize = BOOT_CATALOG_SECTOR + 1;

/// Платформа `0xEF` в El Torito — это UEFI. Значение назначено спецификацией
/// UEFI (приложение о загрузке с оптического носителя), а не самим El Torito,
/// который знал только x86, PowerPC и Mac.
const PLATFORM_EFI: u8 = 0xEF;

/// Платформа `0x00` — x86. Стоит в проверочной записи, которая описывает
/// каталог целиком, а не конкретную загрузку: она досталась El Torito от BIOS и
/// к выбору загружаемого образа отношения не имеет.
const PLATFORM_X86: u8 = 0x00;

/// Что положить в образ.
pub struct Options<'a> {
    /// Метка тома: до 32 знаков, заглавные латинские буквы, цифры и `_`.
    pub label: &'a str,
    /// Идентификатор приложения (до 128 знаков) — по нему носитель опознаётся
    /// загрузчиком и установщиком, например `FOSSAI LIVE 1234`.
    pub application: &'a str,
    /// Готовый том FAT32 — тот, что прошивка смонтирует как ESP.
    pub boot_image: &'a [u8],
    /// Файлы, видимые в самом ISO. Путь с `/`, имена приводятся к ISO 9660
    /// (заглавные, без расширений Joliet/Rock Ridge); каталоги создаются сами.
    pub files: &'a [(&'a str, &'a [u8])],
}

/// Готовый образ и то, что нужно сборщику гибридной разметки.
pub struct Image {
    /// Байты тома, кратны [`SECTOR_SIZE`].
    pub bytes: Vec<u8>,
    /// Сектор (по 2048 байт) начала загрузочного образа FAT32 — раздел ESP
    /// гибридной GPT указывает ровно туда.
    pub boot_sector: usize,
}

/// Собрать образ целиком.
///
/// Возвращает готовые байты: писать их в файл или отдавать гипервизору — дело
/// вызывающего.
#[must_use]
pub fn build(options: &Options<'_>) -> Vec<u8> {
    build_image(options).bytes
}

/// Узел дерева каталогов при сборке.
struct Dir {
    /// Имя в ISO (у корня пусто).
    name: String,
    parent: usize,
    /// Индексы подкаталогов, по имени.
    dirs: Vec<usize>,
    /// Индексы файлов, по имени.
    files: Vec<usize>,
    sector: usize,
    size: usize,
}

struct FileEntry<'a> {
    name: String,
    data: &'a [u8],
    sector: usize,
}

/// Собрать образ и сообщить, где лежит загрузочный том.
#[must_use]
pub fn build_image(options: &Options<'_>) -> Image {
    // Раскладка считается заранее, до единой записи: сектор загрузочного образа
    // и его размер попадают в каталог El Torito, а тот лежит **раньше** самого
    // образа. Писать «вперёд по потоку» здесь нельзя.
    let mut dirs = vec![Dir {
        name: String::new(),
        parent: 0,
        dirs: Vec::new(),
        files: Vec::new(),
        sector: 0,
        size: 0,
    }];
    let mut files: Vec<FileEntry<'_>> = Vec::new();
    for (path, data) in options.files {
        let mut parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        let Some(file_name) = parts.pop() else { continue };
        let mut at = 0;
        for part in parts {
            let name = iso_dir_name(part);
            let found = dirs[at].dirs.iter().copied().find(|&child| dirs[child].name == name);
            at = match found {
                Some(child) => child,
                None => {
                    dirs.push(Dir {
                        name,
                        parent: at,
                        dirs: Vec::new(),
                        files: Vec::new(),
                        sector: 0,
                        size: 0,
                    });
                    let child = dirs.len() - 1;
                    dirs[at].dirs.push(child);
                    child
                }
            };
        }
        files.push(FileEntry { name: iso_file_name(file_name), data, sector: 0 });
        let index = files.len() - 1;
        dirs[at].files.push(index);
    }
    // Записи каталога идут по возрастанию имени, как требует спецификация.
    for index in 0..dirs.len() {
        let mut children = core::mem::take(&mut dirs[index].dirs);
        children.sort_by(|a, b| dirs[*a].name.cmp(&dirs[*b].name));
        dirs[index].dirs = children;
        let mut members = core::mem::take(&mut dirs[index].files);
        members.sort_by(|a, b| files[*a].name.cmp(&files[*b].name));
        dirs[index].files = members;
    }
    // Порядок таблицы путей: по уровням, внутри уровня — по родителю и имени.
    // Обход в ширину по уже отсортированным детям даёт ровно его.
    let mut order = vec![0usize];
    let mut cursor = 0;
    while cursor < order.len() {
        let current = order[cursor];
        cursor += 1;
        let children = dirs[current].dirs.clone();
        order.extend(children);
    }
    let mut number_of = vec![0usize; dirs.len()];
    for (position, dir) in order.iter().enumerate() {
        number_of[*dir] = position + 1;
    }

    let table_bytes: usize = order
        .iter()
        .map(|&dir| {
            let len = if dir == 0 { 1 } else { dirs[dir].name.len() };
            8 + len + (len & 1)
        })
        .sum();
    let table_sectors = sectors_for(table_bytes);
    let table_l = FIRST_TABLE_SECTOR;
    let table_m = table_l + table_sectors;
    let mut next = table_m + table_sectors;

    for &dir in &order {
        let mut bytes = 68; // «.» и «..»
        let mut used = 68;
        let entries = dirs[dir].dirs.iter().map(|&c| record_len(dirs[c].name.len())).chain(
            dirs[dir].files.iter().map(|&f| record_len(files[f].name.len())),
        );
        for len in entries {
            if (used % SECTOR_SIZE) + len > SECTOR_SIZE {
                used = used.div_ceil(SECTOR_SIZE) * SECTOR_SIZE;
            }
            used += len;
            bytes = used;
        }
        let sectors = sectors_for(bytes.max(1));
        dirs[dir].sector = next;
        dirs[dir].size = sectors * SECTOR_SIZE;
        next += sectors;
    }

    let boot_start = next;
    next += sectors_for(options.boot_image.len());
    for file in &mut files {
        file.sector = next;
        next += sectors_for(file.data.len());
    }
    let total_sectors = next;

    let mut image = vec![0u8; total_sectors * SECTOR_SIZE];

    write_primary_descriptor(&mut image, options, total_sectors, table_bytes, table_l, table_m, &dirs[0]);
    write_boot_record(&mut image);
    write_terminator(&mut image);
    write_boot_catalog(&mut image, boot_start, options.boot_image.len());
    write_path_tables(&mut image, &dirs, &order, &number_of, table_l, table_m);
    for &dir in &order {
        write_directory(&mut image, &dirs, &files, dir);
    }

    put_bytes(&mut image, boot_start * SECTOR_SIZE, options.boot_image);
    for file in &files {
        put_bytes(&mut image, file.sector * SECTOR_SIZE, file.data);
    }

    Image { bytes: image, boot_sector: boot_start }
}

/// Сколько секторов занимает столько байт.
fn sectors_for(bytes: usize) -> usize {
    bytes.div_ceil(SECTOR_SIZE)
}

/// Основной дескриптор тома: то, по чему носитель опознаётся как ISO 9660.
fn write_primary_descriptor(
    image: &mut [u8],
    options: &Options<'_>,
    total_sectors: usize,
    table_bytes: usize,
    table_l: usize,
    table_m: usize,
    root: &Dir,
) {
    let at = PVD_SECTOR * SECTOR_SIZE;
    image[at] = 1; // тип: основной дескриптор
    put_bytes(image, at + 1, b"CD001");
    image[at + 6] = 1; // версия

    // Идентификаторы системы и тома. Пробелы, а не нули: спецификация требует
    // строк, дополненных пробелами, и часть читателей на нулях спотыкается.
    put_padded(image, at + 8, 32, "");
    put_padded(image, at + 40, 32, options.label);

    put_both_u32(image, at + 80, total_sectors as u32); // размер тома в секторах
    put_both_u16(image, at + 120, 1); // число томов в наборе
    put_both_u16(image, at + 124, 1); // номер этого тома
    put_both_u16(image, at + 128, SECTOR_SIZE as u16);

    put_both_u32(image, at + 132, table_bytes as u32);
    put_u32_le(image, at + 140, table_l as u32);
    put_u32_be(image, at + 148, table_m as u32);

    // Запись корневого каталога лежит внутри дескриптора — 34 байта на месте.
    let record = directory_record(0, root.sector as u32, root.size as u32);
    put_bytes(image, at + 156, &record);

    // Прочие идентификаторы: пробелы. Приложение — наш опознавательный знак.
    for (offset, len) in [(190, 128), (318, 128), (446, 128), (702, 37), (739, 37), (776, 37)] {
        put_padded(image, at + offset, len, "");
    }
    put_padded(image, at + 574, 128, options.application);

    // Даты тома: спецификация допускает «не задано» — все цифры нулевые.
    for offset in [813, 830, 847, 864] {
        put_bytes(image, at + offset, b"0000000000000000");
    }
    image[at + 881] = 1; // версия структуры файлов
}

/// Загрузочная запись El Torito: указывает, где лежит каталог записей.
fn write_boot_record(image: &mut [u8]) {
    let at = BOOT_RECORD_SECTOR * SECTOR_SIZE;
    image[at] = 0; // тип: загрузочная запись
    put_bytes(image, at + 1, b"CD001");
    image[at + 6] = 1;
    // Строка опознаётся прошивкой буквально: любое отличие — и El Torito на
    // носителе просто не будет найден.
    put_bytes(image, at + 7, b"EL TORITO SPECIFICATION");
    put_u32_le(image, at + 71, BOOT_CATALOG_SECTOR as u32);
}

/// Конец набора дескрипторов.
fn write_terminator(image: &mut [u8]) {
    let at = TERMINATOR_SECTOR * SECTOR_SIZE;
    image[at] = 0xFF;
    put_bytes(image, at + 1, b"CD001");
    image[at + 6] = 1;
}

/// Каталог загрузочных записей El Torito.
///
/// # Почему четыре записи, а не две
///
/// Потому что двух прошивке не хватает, и выяснилось это ровно так, как такие
/// вещи и выясняются: OVMF **увидел** носитель (в оболочке он числится как
/// `FS0: CDROM`, то есть ISO 9660 разобран), но грузиться с него не стал и ушёл
/// в UEFI Shell. Ни ошибки, ни строчки в журнале.
///
/// Причина в том, что каталог El Torito родом из мира BIOS, и EFI туда
/// добавлен **секцией**, а не заменой первых записей. Раскладка обязана быть
/// такой:
///
/// 1. проверочная запись — общая шапка каталога, платформа в ней `0x00`;
/// 2. запись по умолчанию — та, что грузил бы BIOS; у нас она помечена
///    незагрузочной, потому что BIOS-пути в проекте нет;
/// 3. заголовок секции с платформой `0xEF` — вот его и ищет прошивка UEFI;
/// 4. запись секции — где лежит образ и сколько его.
///
/// Соблазн выкинуть вторую запись велик (она ничего не грузит), но место под
/// неё занято по спецификации: заголовок секции обязан идти после записи по
/// умолчанию, а не вместо неё.
fn write_boot_catalog(image: &mut [u8], boot_start: usize, boot_bytes: usize) {
    let at = BOOT_CATALOG_SECTOR * SECTOR_SIZE;

    // 1. Проверочная запись. Содержательны в ней платформа и контрольная сумма:
    // сумма всех 16-битных слов записи обязана быть нулём, и по ней прошивка
    // отличает каталог от случайных байтов.
    image[at] = 0x01;
    image[at + 1] = PLATFORM_X86;
    put_padded(image, at + 4, 24, "FreeOS");
    image[at + 30] = 0x55;
    image[at + 31] = 0xAA;
    let checksum = catalog_checksum(&image[at..at + 32]);
    put_u16_le(image, at + 28, checksum);

    // 2. Запись по умолчанию: «не загружать». Ноль в первом байте — это и есть
    // «незагрузочная», и именно так помечают пустое место те, у кого нет
    // BIOS-пути.
    let default = at + 32;
    image[default] = 0x00;
    image[default + 1] = 0; // без эмуляции

    // 3. Заголовок секции EFI. `0x91` — «последний заголовок»: секций больше не
    // будет, и прошивке не нужно искать дальше.
    let header = at + 64;
    image[header] = 0x91;
    image[header + 1] = PLATFORM_EFI;
    put_u16_le(image, header + 2, 1); // записей в секции — одна
    put_padded(image, header + 4, 28, "UEFI");

    // 4. Запись секции: где образ и сколько его.
    let entry = at + 96;
    image[entry] = 0x88; // загрузочная
    image[entry + 1] = 0; // без эмуляции: образ монтируется как есть
    // Размер в «виртуальных секторах» по 512 байт. Поле шестнадцатибитное и при
    // большом образе переполняется; прошивки UEFI берут настоящий размер из
    // самой файловой системы, но ноль здесь часть из них считает ошибкой.
    let sectors_512 = boot_bytes.div_ceil(512).min(u16::MAX as usize) as u16;
    put_u16_le(image, entry + 6, sectors_512);
    put_u32_le(image, entry + 8, boot_start as u32);
}

/// Контрольная сумма проверочной записи: сумма 16-битных слов до нуля.
fn catalog_checksum(entry: &[u8]) -> u16 {
    let mut sum: u16 = 0;
    for word in entry.chunks_exact(2) {
        sum = sum.wrapping_add(u16::from_le_bytes([word[0], word[1]]));
    }
    // Дополнение до нуля: сумма всей записи вместе с этим полем даст ноль.
    sum.wrapping_neg()
}

/// Таблицы путей: одна с порядком байт от младшего, вторая от старшего.
///
/// Обе обязательны по спецификации и описывают одно и то же дерево каталогов.
fn write_path_tables(
    image: &mut [u8],
    dirs: &[Dir],
    order: &[usize],
    number_of: &[usize],
    table_l: usize,
    table_m: usize,
) {
    let mut l = table_l * SECTOR_SIZE;
    let mut m = table_m * SECTOR_SIZE;
    for &index in order {
        let dir = &dirs[index];
        let name: &[u8] = if index == 0 { &[0] } else { dir.name.as_bytes() };
        let parent = number_of[dir.parent] as u16;
        image[l] = name.len() as u8;
        put_u32_le(image, l + 2, dir.sector as u32);
        put_u16_le(image, l + 6, parent);
        put_bytes(image, l + 8, name);
        image[m] = name.len() as u8;
        put_u32_be(image, m + 2, dir.sector as u32);
        put_u16_be(image, m + 6, parent);
        put_bytes(image, m + 8, name);
        let step = 8 + name.len() + (name.len() & 1);
        l += step;
        m += step;
    }
}

/// Длина записи каталога с именем такой длины: чётная, как требует спецификация.
fn record_len(name_len: usize) -> usize {
    let len = 33 + name_len;
    len + (len & 1)
}

/// Записи одного каталога: «.», «..», подкаталоги и файлы.
fn write_directory(image: &mut [u8], dirs: &[Dir], files: &[FileEntry<'_>], index: usize) {
    let dir = &dirs[index];
    let base = dir.sector * SECTOR_SIZE;
    let parent = &dirs[dir.parent];

    let dot = directory_record(0, dir.sector as u32, dir.size as u32);
    put_bytes(image, base, &dot);
    let dotdot = directory_record(1, parent.sector as u32, parent.size as u32);
    put_bytes(image, base + 34, &dotdot);

    let mut offset = base + 68;
    let mut put = |image: &mut [u8], record: Vec<u8>| {
        // Запись не имеет права пересекать границу сектора: читатель берёт
        // каталог посекторно, и разорванная запись для него — конец каталога.
        if ((offset - base) % SECTOR_SIZE) + record.len() > SECTOR_SIZE {
            offset = base + ((offset - base) / SECTOR_SIZE + 1) * SECTOR_SIZE;
        }
        put_bytes(image, offset, &record);
        offset += record.len();
    };
    for &child in &dir.dirs {
        let child = &dirs[child];
        put(image, named_record(&child.name, child.sector as u32, child.size as u32, true));
    }
    for &file in &dir.files {
        let file = &files[file];
        put(image, named_record(&file.name, file.sector as u32, file.data.len() as u32, false));
    }
}

/// Запись каталога для «.» или «..».
fn directory_record(name: u8, sector: u32, size: u32) -> [u8; 34] {
    let mut record = [0u8; 34];
    record[0] = 34;
    put_u32_le(&mut record, 2, sector);
    put_u32_be(&mut record, 6, sector);
    put_u32_le(&mut record, 10, size);
    put_u32_be(&mut record, 14, size);
    record[18..25].copy_from_slice(&[0, 0, 0, 0, 0, 0, 0]); // дата не задана
    record[25] = 0x02;
    put_u16_le(&mut record, 28, 1); // номер тома
    put_u16_be(&mut record, 30, 1);
    record[32] = 1; // длина имени
    record[33] = name; // 0 — «.», 1 — «..»
    record
}

/// Запись каталога для файла или подкаталога.
fn named_record(name: &str, sector: u32, size: u32, directory: bool) -> Vec<u8> {
    let mut record = vec![0u8; record_len(name.len())];
    record[0] = record.len() as u8;
    put_u32_le(&mut record, 2, sector);
    put_u32_be(&mut record, 6, sector);
    put_u32_le(&mut record, 10, size);
    put_u32_be(&mut record, 14, size);
    record[25] = if directory { 0x02 } else { 0 };
    put_u16_le(&mut record, 28, 1);
    put_u16_be(&mut record, 30, 1);
    record[32] = name.len() as u8;
    record[33..33 + name.len()].copy_from_slice(name.as_bytes());
    record
}

/// Имя каталога в ISO 9660 без расширений: заглавные буквы, цифры, `_`.
fn iso_dir_name(name: &str) -> String {
    name.chars()
        .map(|ch| {
            let ch = ch.to_ascii_uppercase();
            if ch.is_ascii_alphanumeric() || ch == '_' { ch } else { '_' }
        })
        .collect()
}

/// Имя файла: заглавные буквы, цифры, `_`, точка и версия `;1`. Точка стоит
/// всегда (`LIVE.;1`): так требует уровень 1, а читатели отбрасывают и точку,
/// и версию.
///
/// Приводится, а не проверяется: имя приходит из кода этого репозитория, и
/// отказ здесь означал бы сломанную сборку вместо файла с непривычным именем.
fn iso_file_name(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        let ch = ch.to_ascii_uppercase();
        if ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if !out.contains('.') {
        out.push('.');
    }
    out.push_str(";1");
    out
}

/// Найти файл по пути (`EFI/BOOT/BOOTX64.EFI`) в готовом томе и вернуть его
/// байты. Читатель минимальный — ровно то, что пишет [`build_image`], без
/// Joliet и Rock Ridge; нужен тестам и будущему поиску носителя.
#[must_use]
pub fn read_file<'a>(volume: &'a [u8], path: &str) -> Option<&'a [u8]> {
    let pvd = PVD_SECTOR * SECTOR_SIZE;
    if volume.get(pvd + 1..pvd + 6)? != b"CD001" {
        return None;
    }
    let (mut sector, mut size) = (le32(volume, pvd + 158)?, le32(volume, pvd + 166)?);
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    for (position, part) in parts.iter().enumerate() {
        let last = position + 1 == parts.len();
        let wanted = if last { iso_file_name(part) } else { iso_dir_name(part) };
        let dir = volume.get(sector * SECTOR_SIZE..sector * SECTOR_SIZE + size)?;
        let mut at = 0;
        let mut found = None;
        while at < dir.len() {
            let len = dir[at] as usize;
            if len == 0 {
                at = (at / SECTOR_SIZE + 1) * SECTOR_SIZE;
                continue;
            }
            // Запись обязана уместиться в каталоге целиком, а имя — в записи:
            // длины приходят с чужого диска.
            let record = dir.get(at..at + len)?;
            let name_len = *record.get(32)? as usize;
            let name = record.get(33..33 + name_len)?;
            if name == wanted.as_bytes() {
                found = Some((le32(dir, at + 2)?, le32(dir, at + 10)?));
                break;
            }
            at += len;
        }
        (sector, size) = found?;
        if last {
            return volume.get(sector * SECTOR_SIZE..sector * SECTOR_SIZE + size);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Потоковый читатель тома на блочном устройстве (этап 2)
// ---------------------------------------------------------------------------

/// Байтовое смещение основного дескриптора: не зависит от размера сектора
/// устройства (на CD это блок 16 по 2048, на флешке с DD — сектор 64 по 512).
pub const PVD_OFFSET: u64 = (PVD_SECTOR * SECTOR_SIZE) as u64;

/// Запись каталога или файла, найденная читателем.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Байтовое смещение начала данных от начала тома.
    pub offset: u64,
    /// Размер в байтах.
    pub size: u64,
    /// Каталог ли это.
    pub dir: bool,
}

/// Читатель ISO 9660 поверх [`crate::BlockDevice`]: обход каталогов и чтение
/// кусками по смещению, файлы целиком в память не берутся. Том начинается с
/// байта 0 устройства (гибридный ISO на флешке и CD выглядят одинаково).
#[derive(Clone)]
pub struct Reader<D> {
    dev: D,
    sector: usize,
    root: Entry,
    application: String,
    volume_bytes: u64,
}

fn read_error() -> crate::Error {
    crate::Error::Io
}

impl<D: crate::BlockDevice> Reader<D> {
    /// Открыть том: найти основной дескриптор и корневой каталог.
    pub fn open(dev: D) -> crate::Result<Self> {
        let sector = dev.sector_size() as usize;
        if sector == 0 || !sector.is_power_of_two() {
            return Err(crate::Error::UnsupportedSectorSize(dev.sector_size()));
        }
        let mut reader = Self {
            dev,
            sector,
            root: Entry { offset: 0, size: 0, dir: true },
            application: String::new(),
            volume_bytes: 0,
        };
        let mut pvd = vec![0u8; SECTOR_SIZE];
        reader.read_bytes(PVD_OFFSET, &mut pvd)?;
        if pvd[0] != 1 || &pvd[1..6] != b"CD001" {
            return Err(crate::Error::Corrupt);
        }
        let logical = u16::from_le_bytes([pvd[128], pvd[129]]) as u64;
        if logical != SECTOR_SIZE as u64 {
            return Err(crate::Error::Corrupt);
        }
        let blocks = u32::from_le_bytes([pvd[80], pvd[81], pvd[82], pvd[83]]) as u64;
        reader.volume_bytes = blocks * logical;
        let lba = u32::from_le_bytes([pvd[158], pvd[159], pvd[160], pvd[161]]) as u64;
        let size = u32::from_le_bytes([pvd[166], pvd[167], pvd[168], pvd[169]]) as u64;
        reader.root = Entry { offset: lba * logical, size, dir: true };
        reader.application = String::from_utf8_lossy(&pvd[574..574 + 128]).trim().into();
        Ok(reader)
    }

    /// Идентификатор приложения из дескриптора (`FOSSAI INSTALLER 1234`).
    #[must_use]
    pub fn application(&self) -> &str {
        &self.application
    }

    /// Размер тома по дескриптору, в байтах.
    #[must_use]
    pub fn volume_bytes(&self) -> u64 {
        self.volume_bytes
    }

    /// Корневой каталог.
    #[must_use]
    pub fn root(&self) -> Entry {
        self.root
    }

    /// Прочитать байты по смещению от начала устройства. Середина, лежащая на
    /// границах секторов, читается прямо в буфер вызывающего одной командой.
    pub fn read_bytes(&mut self, offset: u64, buf: &mut [u8]) -> crate::Result<()> {
        let sector = self.sector as u64;
        let mut done = 0usize;
        let mut scratch: Vec<u8> = Vec::new();
        while done < buf.len() {
            let at = offset + done as u64;
            let in_sector = (at % sector) as usize;
            let left = buf.len() - done;
            if in_sector == 0 && left >= self.sector {
                let whole = left / self.sector * self.sector;
                self.dev.read(at / sector, &mut buf[done..done + whole]).map_err(|_| read_error())?;
                done += whole;
            } else {
                if scratch.is_empty() {
                    scratch = vec![0u8; self.sector];
                }
                self.dev.read(at / sector, &mut scratch).map_err(|_| read_error())?;
                let take = left.min(self.sector - in_sector);
                buf[done..done + take].copy_from_slice(&scratch[in_sector..in_sector + take]);
                done += take;
            }
        }
        Ok(())
    }

    /// Содержимое каталога: имя без версии `;1` и хвостовой точки, и запись.
    pub fn list(&mut self, dir: &Entry) -> crate::Result<Vec<(String, Entry)>> {
        if !dir.dir || dir.size > 64 * 1024 * 1024 {
            return Err(crate::Error::NotADirectory);
        }
        let mut data = vec![0u8; dir.size as usize];
        self.read_bytes(dir.offset, &mut data)?;
        let mut out = Vec::new();
        let mut at = 0usize;
        while at < data.len() {
            let len = data[at] as usize;
            if len == 0 {
                at = (at / SECTOR_SIZE + 1) * SECTOR_SIZE;
                continue;
            }
            if len < 34 || at + len > data.len() {
                return Err(crate::Error::Corrupt);
            }
            let name_len = data[at + 32] as usize;
            if 33 + name_len > len {
                return Err(crate::Error::Corrupt);
            }
            let raw = &data[at + 33..at + 33 + name_len];
            let is_dir = data[at + 25] & 0x02 != 0;
            // «.» и «..» (один байт 0 или 1) пропускаются.
            if !(name_len == 1 && raw[0] <= 1) {
                let mut name = String::from_utf8_lossy(raw).into_owned();
                if let Some(cut) = name.find(';') {
                    name.truncate(cut);
                }
                if name.ends_with('.') {
                    name.pop();
                }
                let sector = u32::from_le_bytes([data[at + 2], data[at + 3], data[at + 4], data[at + 5]]) as u64;
                let size = u32::from_le_bytes([data[at + 10], data[at + 11], data[at + 12], data[at + 13]]) as u64;
                out.push((name, Entry { offset: sector * SECTOR_SIZE as u64, size, dir: is_dir }));
            }
            at += len;
        }
        Ok(out)
    }

    /// Найти по пути (`FREEOS/BIN/VDSO`, регистр не важен, `/` или `\\`).
    pub fn lookup(&mut self, path: &str) -> crate::Result<Entry> {
        let mut at = self.root;
        for part in path.split(|c| c == '/' || c == '\\').filter(|p| !p.is_empty()) {
            let found = self.list(&at)?.into_iter().find(|(name, _)| name.eq_ignore_ascii_case(part));
            at = found.ok_or(crate::Error::NotFound)?.1;
        }
        Ok(at)
    }

    /// Прочитать до `buf.len()` байт файла со смещения; у конца файла меньше.
    pub fn read_at(&mut self, file: &Entry, offset: u64, buf: &mut [u8]) -> crate::Result<usize> {
        if offset >= file.size {
            return Ok(0);
        }
        let want = buf.len().min((file.size - offset) as usize);
        self.read_bytes(file.offset + offset, &mut buf[..want])?;
        Ok(want)
    }
}

fn le32(data: &[u8], at: usize) -> Option<usize> {
    let bytes = data.get(at..at + 4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize)
}

// ---------------------------------------------------------------------------
// Запись чисел
//
// ISO 9660 хранит числа **дважды**: сперва от младшего байта, следом от
// старшего. Так носитель читается процессором с любым порядком байт без
// перестановок — решение из времён, когда это было не праздным вопросом.
// ---------------------------------------------------------------------------

fn put_bytes(image: &mut [u8], at: usize, data: &[u8]) {
    image[at..at + data.len()].copy_from_slice(data);
}

/// Строка, дополненная пробелами до нужной длины и обрезанная по ней же.
fn put_padded(image: &mut [u8], at: usize, len: usize, text: &str) {
    for index in 0..len {
        image[at + index] = b' ';
    }
    let bytes = text.as_bytes();
    let copy = bytes.len().min(len);
    image[at..at + copy].copy_from_slice(&bytes[..copy]);
}

fn put_u16_le(image: &mut [u8], at: usize, value: u16) {
    image[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u16_be(image: &mut [u8], at: usize, value: u16) {
    image[at..at + 2].copy_from_slice(&value.to_be_bytes());
}

fn put_u32_le(image: &mut [u8], at: usize, value: u32) {
    image[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u32_be(image: &mut [u8], at: usize, value: u32) {
    image[at..at + 4].copy_from_slice(&value.to_be_bytes());
}

/// Число в обоих порядках подряд — так ISO 9660 хранит все размеры.
fn put_both_u16(image: &mut [u8], at: usize, value: u16) {
    put_u16_le(image, at, value);
    put_u16_be(image, at + 2, value);
}

fn put_both_u32(image: &mut [u8], at: usize, value: u32) {
    put_u32_le(image, at, value);
    put_u32_be(image, at + 4, value);
}

/// # Чем проверяется этот модуль
///
/// Тесты ниже проверяют раскладку: поля, на которые прошивка смотрит, и сумму,
/// по которой она отличает каталог от мусора, плюс обход дерева собственным
/// минимальным читателем. Настоящую проверку делает прошивка: сценарии стенда
/// `iso`, `iso-usb` и `iso-install` грузят систему с этого носителя через OVMF
/// (CD, USB-диск, установка) — ту же edk2, что стоит в VirtualBox и на
/// реальных машинах.
#[cfg(test)]
mod tests {
    use super::*;

    fn boot_image() -> Vec<u8> {
        let mut data = vec![0u8; SECTOR_SIZE * 3 + 17];
        data[0] = 0xAA;
        data[SECTOR_SIZE] = 0xBB;
        let last = data.len() - 1;
        data[last] = 0xCC;
        data
    }

    fn build_sample() -> Image {
        let boot = boot_image();
        build_image(&Options {
            label: "FREEOS",
            application: "FOSSAI TEST 1",
            boot_image: &boot,
            files: &[
                ("README.TXT", b"boot me" as &[u8]),
                ("EFI/BOOT/BOOTX64.EFI", b"efi" as &[u8]),
                ("FREEOS/KERNEL.ELF", b"kernel" as &[u8]),
                ("FREEOS/LIVE", b"" as &[u8]),
                ("FREEOS/INITRD.IMG", b"initrd" as &[u8]),
            ],
        })
    }

    #[test]
    fn the_volume_looks_like_iso9660() {
        let image = build_sample().bytes;
        let pvd = PVD_SECTOR * SECTOR_SIZE;
        assert_eq!(image[pvd], 1, "не основной дескриптор");
        assert_eq!(&image[pvd + 1..pvd + 6], b"CD001", "нет сигнатуры ISO 9660");
        assert_eq!(&image[pvd + 40..pvd + 46], b"FREEOS", "метка тома потерялась");
        assert_eq!(&image[pvd + 574..pvd + 587], b"FOSSAI TEST 1", "нет идентификатора приложения");
    }

    #[test]
    fn files_are_found_in_directories() {
        let image = build_sample().bytes;
        assert_eq!(read_file(&image, "README.TXT"), Some(&b"boot me"[..]));
        assert_eq!(read_file(&image, "EFI/BOOT/BOOTX64.EFI"), Some(&b"efi"[..]));
        assert_eq!(read_file(&image, "FREEOS/KERNEL.ELF"), Some(&b"kernel"[..]));
        assert_eq!(read_file(&image, "FREEOS/INITRD.IMG"), Some(&b"initrd"[..]));
        assert_eq!(read_file(&image, "FREEOS/LIVE"), Some(&b""[..]));
        assert_eq!(read_file(&image, "FREEOS/NOPE"), None);
    }

    #[test]
    fn the_boot_image_is_where_the_catalog_says() {
        let boot = boot_image();
        let built = build_sample();
        let image = &built.bytes;

        let catalog = BOOT_CATALOG_SECTOR * SECTOR_SIZE;
        assert_eq!(image[catalog], 0x01, "нет проверочной записи");
        assert_eq!(image[catalog + 64], 0x91, "нет заголовка последней секции");
        assert_eq!(image[catalog + 65], PLATFORM_EFI, "секция не для EFI");
        assert_eq!(image[catalog + 30], 0x55);
        assert_eq!(image[catalog + 31], 0xAA);
        assert_eq!(image[catalog + 96], 0x88, "запись секции не загрузочная");

        let start = u32::from_le_bytes([
            image[catalog + 104],
            image[catalog + 105],
            image[catalog + 106],
            image[catalog + 107],
        ]) as usize;
        assert_eq!(start, built.boot_sector);
        let at = start * SECTOR_SIZE;
        assert_eq!(&image[at..at + boot.len()], &boot[..], "образ лежит не там");
    }

    #[test]
    fn the_validation_entry_sums_to_zero() {
        let image = build_sample().bytes;
        let at = BOOT_CATALOG_SECTOR * SECTOR_SIZE;
        let sum = image[at..at + 32]
            .chunks_exact(2)
            .fold(0u16, |acc, word| acc.wrapping_add(u16::from_le_bytes([word[0], word[1]])));
        assert_eq!(sum, 0, "контрольная сумма записи не сходится");
    }

    #[test]
    fn the_boot_record_points_at_the_catalog() {
        let image = build_sample().bytes;
        let at = BOOT_RECORD_SECTOR * SECTOR_SIZE;
        assert_eq!(&image[at + 1..at + 6], b"CD001");
        assert_eq!(&image[at + 7..at + 30], b"EL TORITO SPECIFICATION");
        let pointer = u32::from_le_bytes([image[at + 71], image[at + 72], image[at + 73], image[at + 74]]);
        assert_eq!(pointer as usize, BOOT_CATALOG_SECTOR);
    }

    #[test]
    fn the_declared_size_matches_the_image() {
        let image = build_sample().bytes;
        let at = PVD_SECTOR * SECTOR_SIZE;
        let sectors = u32::from_le_bytes([image[at + 80], image[at + 81], image[at + 82], image[at + 83]]);
        assert_eq!(sectors as usize * SECTOR_SIZE, image.len());
    }

    /// A block device over memory with a chosen sector size (2048 = CD, 512 = DD).
    struct Mem {
        data: Vec<u8>,
        sector: u32,
    }
    impl crate::BlockDevice for Mem {
        fn sector_size(&self) -> u32 {
            self.sector
        }
        fn sector_count(&self) -> u64 {
            (self.data.len() / self.sector as usize) as u64
        }
        fn read(&mut self, lba: u64, buf: &mut [u8]) -> crate::Result<()> {
            let at = lba as usize * self.sector as usize;
            let src = self.data.get(at..at + buf.len()).ok_or(crate::Error::OutOfRange)?;
            buf.copy_from_slice(src);
            Ok(())
        }
        fn write(&mut self, _: u64, _: &[u8]) -> crate::Result<()> {
            Err(crate::Error::ReadOnly)
        }
        fn flush(&mut self) -> crate::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_streaming_reader_works_on_2048_and_512_sectors() {
        let image = build_sample().bytes;
        for sector in [2048u32, 512, 4096] {
            let mut reader = Reader::open(Mem { data: image.clone(), sector }).unwrap();
            assert_eq!(reader.application(), "FOSSAI TEST 1");
            let kernel = reader.lookup("freeos/kernel.elf").unwrap();
            assert_eq!(kernel.size, 6);
            let mut buf = [0u8; 16];
            let got = reader.read_at(&kernel, 2, &mut buf).unwrap();
            assert_eq!(&buf[..got], b"rnel");
            assert_eq!(reader.read_at(&kernel, 6, &mut buf).unwrap(), 0);
            let dir = reader.lookup("FREEOS").unwrap();
            let names: Vec<String> = reader.list(&dir).unwrap().into_iter().map(|e| e.0).collect();
            assert_eq!(names, ["INITRD.IMG", "KERNEL.ELF", "LIVE"]);
            assert!(reader.lookup("FREEOS/NOPE").is_err());
        }
    }

    #[test]
    fn the_system_area_stays_free() {
        let image = build_sample().bytes;
        assert!(image[..SYSTEM_AREA_SECTORS * SECTOR_SIZE].iter().all(|&b| b == 0));
    }
}
