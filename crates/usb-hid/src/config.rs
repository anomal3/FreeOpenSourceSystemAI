//! Интерфейсы HID в дескрипторе конфигурации USB.
//!
//! Жил в ядре (`usb/mod.rs`) и переехал сюда 03.12 ради одного: составные
//! устройства — приёмник «клавиатура + мышь + медиаклавиши», игровая мышь с
//! тремя интерфейсами — в QEMU не бывают вовсе (там клавиатура и мышь всегда
//! отдельные устройства с одним интерфейсом), и перебор их интерфейсов можно
//! проверить только на хосте, дескрипторами настоящих устройств.

/// Типы дескрипторов (USB 2.0, глава 9).
const DESC_CONFIGURATION: u8 = 2;
const DESC_INTERFACE: u8 = 4;
const DESC_ENDPOINT: u8 = 5;
/// Дескриптор HID (HID 1.11, 6.2.1): между интерфейсом и его точками.
const DESC_HID: u8 = 0x21;
/// Дескриптор отчётов.
const DESC_REPORT: u8 = 0x22;
/// Класс интерфейса HID.
const CLASS_HID: u8 = 3;
/// Подкласс «boot interface».
const SUBCLASS_BOOT: u8 = 1;
/// Направление IN в адресе точки.
const ENDPOINT_IN: u8 = 0x80;
/// Длина дескриптора конфигурации без вложенных.
const CONFIG_DESC_LEN: usize = 9;

/// Найденный интерфейс HID и его конечная точка прерываний.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HidInterface {
    /// Протокол boot-подкласса: 1 — клавиатура, 2 — мышь, ноль — «устройство
    /// не сказало, что оно такое».
    ///
    /// Ноль законен и встречается чаще, чем кажется: его объявляет всякий
    /// интерфейс без boot-подкласса, в том числе планшет. Что это за устройство,
    /// в таком случае говорит только дескриптор отчётов.
    pub protocol: u8,
    /// Объявлен ли boot-подкласс. Означает ровно одно: у устройства есть
    /// запасной формат отчёта на случай, если дескриптор разобрать не удалось.
    pub boot: bool,
    /// Значение `bConfigurationValue`, которое надо выставить `SET_CONFIGURATION`.
    pub configuration: u8,
    /// Номер интерфейса — он же `wIndex` в запросах класса HID.
    pub interface: u8,
    /// Номер конечной точки (без бита направления).
    pub endpoint: u8,
    /// Размер пакета этой конечной точки. У boot-клавиатуры это 8, но брать
    /// значение из дескриптора, а не из ожиданий, — единственный способ не
    /// сломаться на устройстве, которое сообщает больше.
    pub max_packet_size: u16,
    /// `bInterval` из дескриптора: как часто хост должен опрашивать точку.
    pub interval: u8,
    /// Длина дескриптора отчётов из дескриптора HID; ноль — устройство его не
    /// объявило, и читать нечего.
    pub report_len: u16,
    /// Сколько всего интерфейсов класса HID у этой конфигурации.
    ///
    /// Больше одного означает составное устройство — «мышь», внутри которой
    /// живёт ещё и клавиатура. Драйверы поднимают их все (xHCI и EHCI с 0.8,
    /// OHCI с 03.12); число нужно затем, чтобы такое устройство было видно в
    /// сводке.
    pub interfaces: u8,
}

/// Найти в дескрипторе конфигурации первый интерфейс HID с точкой
/// прерываний IN.
///
/// Подкласс и протокол при этом не требуются: интерфейс без boot-подкласса —
/// это не «чужое устройство», а устройство, о котором придётся прочитать его
/// дескриптор отчётов. Именно такие интерфейсы объявляют планшеты.
///
/// `bytes` — конфигурация целиком, вместе с вложенными дескрипторами
/// интерфейсов и конечных точек: устройство отдаёт их одним куском, и разбирать
/// их надо тоже одним проходом.
#[must_use]
pub fn find_hid(bytes: &[u8]) -> Option<HidInterface> {
    find_hid_nth(bytes, 0)
}

/// Найти `skip`-й по счёту интерфейс HID с конечной точкой прерываний.
///
/// # Зачем считать, а не брать первый
///
/// Потому что составное устройство — это норма, а не редкость. Приёмник
/// беспроводной мыши почти всегда объявляет два-три интерфейса: нулевой —
/// клавиатура (чтобы работать в меню загрузки), первый — мышь, иногда второй —
/// собственные кнопки изготовителя. Драйвер, берущий первый интерфейс, поднимает
/// у такого приёмника клавиатуру, которая никогда ничего не пришлёт, и не
/// открывает точку, по которой едет мышь.
///
/// Альтернативные настройки (`bAlternateSetting` ≠ 0) пропускаются: у HID их не
/// бывает, а у соседних интерфейсов (звук гарнитуры) точки альтернатив — не наши.
#[must_use]
pub fn find_hid_nth(bytes: &[u8], skip: u8) -> Option<HidInterface> {
    if bytes.len() < CONFIG_DESC_LEN || bytes[1] != DESC_CONFIGURATION {
        return None;
    }
    let configuration = bytes[5];
    let mut seen = 0u8;

    // Сколько всего интерфейсов HID — считается отдельным проходом, до поиска:
    // ответ нужен уже в той записи, которую вернёт первый же найденный.
    let interfaces = hid_interfaces(bytes);

    let mut offset = usize::from(bytes[0]).max(2);
    let mut current: Option<HidInterface> = None;

    while offset + 2 <= bytes.len() {
        let length = usize::from(bytes[offset]);
        let kind = bytes[offset + 1];
        // Нулевая длина — это бесконечный цикл, а не пустой дескриптор.
        if length < 2 || offset + length > bytes.len() {
            break;
        }

        match kind {
            DESC_INTERFACE if length >= 9 => {
                let alternate = bytes[offset + 3];
                let class = bytes[offset + 5];
                let subclass = bytes[offset + 6];
                let protocol = bytes[offset + 7];
                current = if class == CLASS_HID && alternate == 0 {
                    Some(HidInterface {
                        protocol,
                        boot: subclass == SUBCLASS_BOOT,
                        configuration,
                        interface: bytes[offset + 2],
                        endpoint: 0,
                        max_packet_size: 0,
                        interval: 0,
                        report_len: 0,
                        interfaces,
                    })
                } else {
                    // Не наш интерфейс: его конечные точки нас не касаются, и
                    // забыть про него надо здесь, а не проверять потом.
                    None
                };
            }
            // Дескриптор HID идёт после своего интерфейса и до его конечных
            // точек. Длина дескриптора отчётов лежит именно здесь, и другого
            // способа её узнать нет: запросить отчётов «сколько есть» нельзя,
            // wLength в запросе обязателен.
            DESC_HID if length >= 9 => {
                if let Some(found) = current.as_mut() {
                    found.report_len = report_descriptor_len(&bytes[offset..offset + length]);
                }
            }
            DESC_ENDPOINT if length >= 7 => {
                if let Some(mut found) = current {
                    let address = bytes[offset + 2];
                    let attributes = bytes[offset + 3];
                    // Нужна точка типа Interrupt (биты 1:0 = 11) и направления
                    // IN (бит 7 адреса). Устройство может объявлять и OUT-точку
                    // — у клавиатуры это светодиоды, — и перепутать их значит
                    // ждать отчёты оттуда, откуда они не приходят.
                    if attributes & 0b11 == 0b11 && address & ENDPOINT_IN != 0 {
                        found.endpoint = address & 0x0F;
                        found.max_packet_size =
                            u16::from_le_bytes([bytes[offset + 4], bytes[offset + 5]]) & 0x07FF;
                        found.interval = bytes[offset + 6];
                        if seen == skip {
                            return Some(found);
                        }
                        // Этот интерфейс посчитан — вторая его точка не должна
                        // сойти за следующий интерфейс.
                        seen += 1;
                        current = None;
                    }
                }
            }
            _ => {}
        }

        offset += length;
    }
    None
}

/// Сколько интерфейсов класса HID объявляет конфигурация (основные
/// настройки, без альтернатив).
#[must_use]
pub fn hid_interfaces(bytes: &[u8]) -> u8 {
    let mut found = 0u8;
    let Some(&first) = bytes.first() else {
        return 0;
    };
    let mut offset = usize::from(first).max(2);
    while offset + 2 <= bytes.len() {
        let length = usize::from(bytes[offset]);
        if length < 2 || offset + length > bytes.len() {
            break;
        }
        if bytes[offset + 1] == DESC_INTERFACE && length >= 9 && bytes[offset + 5] == CLASS_HID && bytes[offset + 3] == 0 {
            found = found.saturating_add(1);
        }
        offset += length;
    }
    found
}

/// Все интерфейсы HID конфигурации с точкой прерываний IN, по порядку.
pub fn all_hid(bytes: &[u8]) -> impl Iterator<Item = HidInterface> + '_ {
    let total = hid_interfaces(bytes);
    (0..total).filter_map(move |index| find_hid_nth(bytes, index))
}

/// Длина дескриптора отчётов из дескриптора HID.
///
/// Устройство перечисляет свои подчинённые дескрипторы парами «тип, длина»,
/// начиная со смещения 6, и число пар лежит в байте 5. Нужен тип
/// [`DESC_REPORT`]: рядом с ним встречается физический дескриптор
/// (расположение кнопок на руке), который ядру не нужен и который нельзя
/// перепутать с отчётами — иначе будет прочитано не то и не той длины.
fn report_descriptor_len(hid: &[u8]) -> u16 {
    let count = usize::from(hid[5]);
    for index in 0..count {
        let at = 6 + index * 3;
        if at + 3 > hid.len() {
            break;
        }
        if hid[at] == DESC_REPORT {
            return u16::from_le_bytes([hid[at + 1], hid[at + 2]]);
        }
    }
    0
}
