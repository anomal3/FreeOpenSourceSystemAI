//! Падения, найденные фаззером второй волны (09.12.2026), как постоянные тесты.
//!
//! Входы собраны руками, а не взяты из файлов `build/fuzz/crashes`: файл
//! может пропасть, а строка в тесте — нет.

use freeos_fuzz::more;

/// `.fzc`: заголовок с верной суммой и `count` в миллиарды. Раньше индекс
/// выделялся сразу по `count * 8` (до 32 ГиБ) — отказ выделения вместо ошибки.
#[test]
fn fzc_huge_chunk_count_is_an_error_not_an_allocation() {
    let mut head = vec![0u8; 32];
    head[..4].copy_from_slice(b"FZC1");
    head[4..6].copy_from_slice(&1u16.to_le_bytes());
    head[6..8].copy_from_slice(&1u16.to_le_bytes());
    head[8..12].copy_from_slice(&4096u32.to_le_bytes());
    head[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
    head[16..24].copy_from_slice(&(4096u64 * u64::from(u32::MAX)).to_le_bytes());
    let crc = fzc::crc32(&head[..28]);
    head[28..32].copy_from_slice(&crc.to_le_bytes());
    let mut src: &[u8] = &head;
    assert!(fzc::Reader::open(&mut src, 1).is_err());
    more::fzc_run(&head);
}

/// ISO 9660, `read_file`: запись каталога длиннее самого каталога, имя за его
/// концом. Раньше `dir[at + 32]` выходило за границу.
#[test]
fn iso_read_file_survives_a_record_past_the_directory() {
    let mut image = vec![0u8; 24 * 2048];
    let pvd = 16 * 2048;
    image[pvd] = 1;
    image[pvd + 1..pvd + 6].copy_from_slice(b"CD001");
    image[pvd + 158..pvd + 162].copy_from_slice(&20u32.to_le_bytes());
    image[pvd + 166..pvd + 170].copy_from_slice(&20u32.to_le_bytes());
    image[20 * 2048] = 10; // длина записи 10, а имя «по длине» лежит с 32-го байта
    assert_eq!(disk::iso9660::read_file(&image, "A"), None);
    more::iso_run(&image);
}

/// SMB2: ответ в 50 байт проходил разбор заголовка (поля читаются до 48-го), а
/// клиент потом брал тело как `response[64..]` и падал.
#[test]
fn smb_short_response_is_malformed_not_a_panic() {
    let mut message = vec![0u8; 50];
    message[..4].copy_from_slice(&[0xfe, b'S', b'M', b'B']);
    message[4..6].copy_from_slice(&64u16.to_le_bytes());
    assert!(smb::smb2::Header::parse(&message).is_none());
    let mut stream = vec![0, 0, 0, 50];
    stream.extend_from_slice(&message);
    assert_eq!(more::smb_session(&stream), 0);
}

/// EDID: `cvt` с нулевой высотой или абсурдной частотой делил на ноль и
/// вычитал без знака.
#[test]
fn edid_cvt_accepts_any_numbers() {
    for (w, h, r) in [(1920, 0, 60), (0, 1080, 0), (1920, 1080, 5000), (u32::MAX, u32::MAX, u32::MAX), (0, 0, 0), (640, 480, 1)] {
        let _ = edid::cvt(w, h, r, edid::Source::Standard);
    }
}
