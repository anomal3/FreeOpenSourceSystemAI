//! Цели второй волны: контейнер `.fzc`, ISO 9660, EDID, SSH/SFTP, SMB, RDP,
//! WPA и текстовые файлы обновления.
//!
//! # Общие приёмы
//!
//! **Роль в первом байте.** У SSH, SMB и RDP по нескольку разборщиков, и
//! образец каждого — свой формат. Если звать все разборщики на каждом входе,
//! девять из десяти вызовов получают чужой формат и тут же отказывают.
//! Поэтому первый байт входа выбирает разборщик (по модулю числа ролей), а
//! образцы строятся как «роль + байты». Порча иногда меняет и роль — это даёт
//! разборщику формат, которого он не ждёт, что тоже полезно.
//!
//! **Исправление контрольных сумм.** У `.fzc` и EDID контрольная сумма стоит
//! первой же проверкой, и слепая порча не проходит дальше неё никогда. Цель
//! гоняет вход три раза: как есть, с пересчитанной суммой, и (для `.fzc`) с
//! пересчитанной только суммой заголовка. Вход, у которого сумма сошлась, —
//! это ровно то, что подсунул бы тот, кто знает формат.

use crate::view::View;

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn with_role(role: u8, mut body: Vec<u8>) -> Vec<u8> {
    body.insert(0, role);
    body
}

// ============================================================ fzc ==========

#[must_use]
pub fn fzc_containers() -> Vec<Vec<u8>> {
    let mut text = Vec::new();
    for index in 0..1200u32 {
        text.extend_from_slice(format!("line {index} of the package payload\n").as_bytes());
    }
    let mut noise = Vec::new();
    let mut x = 0x1234_5678u32;
    for _ in 0..9000 {
        x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        noise.push((x >> 24) as u8);
    }
    vec![fzc::encode(&text, 4096, 6), fzc::encode(&noise, 4096, 1)]
}

fn fzc_fix(bytes: &mut [u8], index_too: bool) {
    if bytes.len() < 32 {
        return;
    }
    if index_too {
        let count = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
        let end = 32usize.saturating_add(count.saturating_mul(8));
        if end <= bytes.len() {
            let crc = fzc::crc32(&bytes[32..end]);
            bytes[24..28].copy_from_slice(&crc.to_le_bytes());
        }
    }
    let crc = fzc::crc32(&bytes[..28]);
    bytes[28..32].copy_from_slice(&crc.to_le_bytes());
}

fn fzc_read(bytes: &[u8]) {
    let mut src: &[u8] = bytes;
    let Ok(mut reader) = fzc::Reader::open(&mut src, 2) else { return };
    let size = reader.size();
    let _ = (reader.chunk_size(), reader.chunks(), reader.container_len());
    let mut buf = [0u8; 5000];
    for offset in [0, 1, size / 2, size.saturating_sub(3000), size.saturating_sub(1), size, u64::MAX - 100, u64::MAX] {
        let _ = reader.read_at(&mut src, offset, &mut buf);
    }
}

pub fn fzc_run(bytes: &[u8]) {
    let _ = fzc::is_fzc(bytes);
    fzc_read(bytes);
    let mut fixed = bytes.to_vec();
    fzc_fix(&mut fixed, true);
    fzc_read(&fixed);
    let mut fixed = bytes.to_vec();
    fzc_fix(&mut fixed, false);
    fzc_read(&fixed);
}

// ============================================================ iso ==========

#[must_use]
pub fn iso_volumes() -> Vec<Vec<u8>> {
    let boot = vec![0u8; 8192];
    let big = vec![7u8; 5000];
    let files: [(&str, &[u8]); 4] = [
        ("EFI/BOOT/BOOTX64.EFI", b"efi"),
        ("FREEOS/BIN/VDSO", &big),
        ("FREEOS/PKG/BASE.FZC", b"pkg"),
        ("README.TXT", b"hi"),
    ];
    vec![disk::iso9660::build(&disk::iso9660::Options {
        label: "FUZZ",
        application: "FOSSAI FUZZ 1",
        boot_image: &boot,
        files: &files,
    })]
}

fn iso_walk(reader: &mut disk::iso9660::Reader<View<'_>>, dir: disk::iso9660::Entry, depth: u32, budget: &mut u32) {
    if depth > 3 {
        return;
    }
    let Ok(entries) = reader.list(&dir) else { return };
    for (_, entry) in entries {
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        if entry.dir {
            iso_walk(reader, entry, depth + 1, budget);
        } else {
            let mut buf = [0u8; 600];
            let _ = reader.read_at(&entry, 0, &mut buf);
            let _ = reader.read_at(&entry, entry.size.saturating_sub(10), &mut buf);
            let _ = reader.read_at(&entry, u64::MAX, &mut buf);
        }
    }
}

pub fn iso_run(bytes: &[u8]) {
    let _ = disk::iso9660::read_file(bytes, "EFI/BOOT/BOOTX64.EFI");
    let _ = disk::iso9660::read_file(bytes, "FREEOS/BIN/VDSO");
    let Ok(mut reader) = disk::iso9660::Reader::open(View::new(bytes)) else { return };
    let _ = reader.application();
    let _ = reader.volume_bytes();
    let root = reader.root();
    let mut budget = 200;
    iso_walk(&mut reader, root, 0, &mut budget);
    let _ = reader.lookup("FREEOS/BIN/VDSO");
    let _ = reader.lookup("efi\\boot");
}

// ============================================================ edid =========

fn edid_sample() -> Vec<u8> {
    let mut e = vec![0u8; 128];
    e[..8].copy_from_slice(&[0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0]);
    let id: u16 = (2 << 10) | (14 << 5) | 17;
    e[8..10].copy_from_slice(&id.to_be_bytes());
    e[18] = 1;
    e[19] = 4;
    e[20] = 0xa5;
    e[21] = 60;
    e[22] = 34;
    e[24] = 0x02;
    e[36] = 0x08;
    e[38] = 209;
    e[39] = 0xc0;
    for byte in &mut e[40..54] {
        *byte = 1;
    }
    let d = &mut e[54..72];
    d[0..2].copy_from_slice(&24150u16.to_le_bytes());
    d[2] = (2560 & 0xff) as u8;
    d[3] = 160;
    d[4] = ((2560 >> 8) as u8) << 4;
    d[5] = (1440 & 0xff) as u8;
    d[6] = 41;
    d[7] = ((1440 >> 8) as u8) << 4;
    d[8] = 48;
    d[9] = 32;
    d[10] = (3 << 4) | 5;
    d[17] = 0x1a;
    let n = &mut e[72..90];
    n[3] = 0xfc;
    n[5..14].copy_from_slice(b"BenQ LCD\n");
    // Пределы частот.
    let r = &mut e[90..108];
    r[3] = 0xfd;
    r[5] = 50;
    r[6] = 75;
    r[7] = 30;
    r[8] = 90;
    r[9] = 25;
    e[111] = 0x10;
    edid_checksum(&mut e);
    e
}

fn edid_checksum(bytes: &mut [u8]) {
    for block in bytes.chunks_exact_mut(128) {
        let sum = block[..127].iter().fold(0u8, |a, b| a.wrapping_add(*b));
        block[127] = 0u8.wrapping_sub(sum);
    }
}

#[must_use]
pub fn edid_blocks() -> Vec<Vec<u8>> {
    let base = edid_sample();
    let mut cea = base.clone();
    cea[126] = 1;
    let mut ext = vec![0u8; 128];
    ext[0] = 0x02;
    ext[1] = 3;
    ext[2] = 8; // DTD сразу после одного блока видеорежимов
    ext[3] = 0x80;
    ext[4] = (2 << 5) | 3;
    ext[5..8].copy_from_slice(&[16, 4, 0x81]);
    ext[8..26].copy_from_slice(&cea[54..72]);
    cea.extend_from_slice(&ext);
    let mut did = base.clone();
    did[126] = 1;
    let mut ext = vec![0u8; 128];
    ext[0] = 0x70;
    ext[1] = 0x13;
    ext[2] = 24;
    ext[5] = 0x03;
    ext[6] = 0x00;
    ext[7] = 20;
    ext[8..11].copy_from_slice(&[0x10, 0x27, 0x80]);
    ext[11] = 0x80;
    ext[12..14].copy_from_slice(&1919u16.to_le_bytes());
    ext[14..16].copy_from_slice(&159u16.to_le_bytes());
    ext[16..18].copy_from_slice(&87u16.to_le_bytes());
    ext[18..20].copy_from_slice(&43u16.to_le_bytes());
    ext[20..22].copy_from_slice(&1079u16.to_le_bytes());
    ext[22..24].copy_from_slice(&44u16.to_le_bytes());
    ext[24..26].copy_from_slice(&3u16.to_le_bytes());
    ext[26..28].copy_from_slice(&4u16.to_le_bytes());
    did.extend_from_slice(&ext);
    edid_checksum(&mut did);
    edid_checksum(&mut cea);
    vec![base, cea, did]
}

fn edid_use(bytes: &[u8]) {
    let Ok(monitor) = edid::parse(bytes) else { return };
    let _ = monitor.maker_str();
    let _ = monitor.preferred();
    for (width, height) in monitor.resolutions() {
        let _ = monitor.refresh_rates(width, height);
        let _ = monitor.find(width, height, 60_000);
    }
    for mode in &monitor.modes {
        let _ = (mode.refresh_mhz(), mode.refresh_hz());
    }
}

pub fn edid_run(bytes: &[u8]) {
    edid_use(bytes);
    let mut fixed = bytes.to_vec();
    edid_checksum(&mut fixed);
    edid_use(&fixed);
    // Расширения, у которых хозяин поправил только сумму блока 0.
    let _ = edid::cvt(
        u32::from(bytes.first().copied().unwrap_or(0)) * 64,
        u32::from(bytes.get(1).copied().unwrap_or(0)) * 64,
        u32::from(bytes.get(2).copied().unwrap_or(0)),
        edid::Source::Established,
    );
}

// ============================================================ ssh ==========

fn ssh_build(f: impl FnOnce(&mut ssh::wire::Writer<'_>)) -> Vec<u8> {
    let mut buffer = vec![0u8; 4096];
    let len = {
        let mut writer = ssh::wire::Writer::new(&mut buffer);
        f(&mut writer);
        writer.len()
    };
    buffer.truncate(len);
    buffer
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(chunk.get(1).copied().unwrap_or(0)) << 8)
            | u32::from(chunk.get(2).copied().unwrap_or(0));
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Файловая система-заглушка для SFTP: ни от чего не зависит и ничего не
/// выделяет по чужим числам.
#[derive(Default)]
pub struct StubFs {
    dir_position: u8,
}

impl ssh::sftp::Fs for StubFs {
    fn open_read(&mut self, _path: &str) -> Result<i64, ssh::sftp::FsError> {
        Ok(5)
    }
    fn open_write(&mut self, _path: &str, _truncate: bool) -> Result<i64, ssh::sftp::FsError> {
        Ok(6)
    }
    fn create(&mut self, _path: &str, _mode: u32) -> Result<i64, ssh::sftp::FsError> {
        Ok(7)
    }
    fn read_at(&mut self, _file: i64, offset: u64, buffer: &mut [u8]) -> Result<usize, ssh::sftp::FsError> {
        if offset > 100 {
            return Ok(0);
        }
        let n = buffer.len().min(100 - offset as usize);
        buffer[..n].fill(0x41);
        Ok(n)
    }
    fn write_at(&mut self, _file: i64, _offset: u64, data: &[u8]) -> Result<usize, ssh::sftp::FsError> {
        Ok(data.len())
    }
    fn size(&mut self, _file: i64) -> Result<u64, ssh::sftp::FsError> {
        Ok(100)
    }
    fn fstat(&mut self, _file: i64) -> Result<ssh::sftp::Meta, ssh::sftp::FsError> {
        Ok(ssh::sftp::Meta { size: 100, mode: 0o644, uid: 1000, gid: 1000, directory: false, mtime: Some(1) })
    }
    fn stat(&mut self, path: &str) -> Result<ssh::sftp::Meta, ssh::sftp::FsError> {
        Ok(ssh::sftp::Meta { size: 100, mode: 0o755, uid: 0, gid: 0, directory: path.len() % 2 == 0, mtime: None })
    }
    fn next_entry(
        &mut self,
        _dir: i64,
        name: &mut [u8; ssh::sftp::MAX_NAME],
    ) -> Result<Option<(usize, ssh::sftp::Meta)>, ssh::sftp::FsError> {
        self.dir_position += 1;
        if self.dir_position > 40 {
            return Ok(None);
        }
        name[..5].copy_from_slice(b"entry");
        Ok(Some((5, ssh::sftp::Meta { size: 3, mode: 0o644, uid: 1, gid: 1, directory: false, mtime: Some(7) })))
    }
    fn close(&mut self, _file: i64) {}
    fn mkdir(&mut self, _path: &str, _mode: u32) -> Result<(), ssh::sftp::FsError> {
        Ok(())
    }
    fn remove(&mut self, _path: &str) -> Result<(), ssh::sftp::FsError> {
        Ok(())
    }
    fn rename(&mut self, _old: &str, _new: &str) -> Result<(), ssh::sftp::FsError> {
        Ok(())
    }
}

fn sftp_message(kind: u8, id: u32, f: impl FnOnce(&mut ssh::wire::Writer<'_>)) -> Vec<u8> {
    ssh_build(|w| {
        w.byte(kind).u32(id);
        f(w);
    })
}

/// Сервер с одним открытым файлом и одним открытым каталогом, плюс их
/// дескрипторы — чтобы образцы READ/WRITE/READDIR несли настоящий дескриптор.
fn sftp_session() -> (ssh::sftp::Server<StubFs>, Vec<u8>, Vec<u8>) {
    let mut server = ssh::sftp::Server::new(StubFs { dir_position: 0 }, "/home/u");
    let mut reply = vec![0u8; ssh::sftp::REPLY_BUFFER];
    let init = ssh_build(|w| {
        w.byte(ssh::sftp::FXP_INIT).u32(3);
    });
    server.handle(&init, &mut reply);
    let open = sftp_message(ssh::sftp::FXP_OPEN, 1, |w| {
        w.string(b"/home/u/f.txt").u32(ssh::sftp::FXF_READ | ssh::sftp::FXF_WRITE | ssh::sftp::FXF_CREAT).u32(0);
    });
    let n = server.handle(&open, &mut reply);
    let file = handle_of(&reply[..n]);
    let opendir = sftp_message(ssh::sftp::FXP_OPENDIR, 2, |w| {
        w.string(b"/home/u");
    });
    let n = server.handle(&opendir, &mut reply);
    let dir = handle_of(&reply[..n]);
    (server, file, dir)
}

fn handle_of(reply: &[u8]) -> Vec<u8> {
    // длина(4) тип(1) номер(4) строка(4 + n)
    if reply.len() < 13 || reply[4] != ssh::sftp::FXP_HANDLE {
        return Vec::new();
    }
    let len = u32::from_be_bytes([reply[9], reply[10], reply[11], reply[12]]) as usize;
    reply.get(13..13 + len).map(<[u8]>::to_vec).unwrap_or_default()
}

#[must_use]
pub fn ssh_inputs() -> Vec<Vec<u8>> {
    let mut seeds = Vec::new();

    // 0: бинарный пакет транспорта без шифрования вокруг KEXINIT клиента.
    let mut transport = ssh::Transport::new([1; 32], [2; 32]);
    let mut out = [0u8; 1024];
    let n = transport.write_kexinit([9; 16], &mut out).unwrap_or(0);
    let kexinit = out[..n].to_vec();
    let mut packet = Vec::new();
    packet.extend_from_slice(&((1 + kexinit.len() + 6) as u32).to_be_bytes());
    packet.push(6);
    packet.extend_from_slice(&kexinit);
    packet.extend_from_slice(&[0; 6]);
    seeds.push(with_role(0, packet));
    // 1: KEXINIT как есть.
    seeds.push(with_role(1, kexinit));
    // 2: KEX_ECDH_INIT.
    seeds.push(with_role(2, ssh_build(|w| {
        w.byte(30).string(&[9; 32]);
    })));
    // 3: запрос входа по ключу, с подписью и без.
    let key = [0x42u8; 32];
    let blob = ssh_build(|w| {
        w.string(b"ssh-ed25519").string(&key);
    });
    let signature = ssh_build(|w| {
        w.string(b"ssh-ed25519").string(&[0x17; 64]);
    });
    for with_signature in [false, true] {
        seeds.push(with_role(3, ssh_build(|w| {
            w.byte(50).string(b"user").string(b"ssh-connection").string(b"publickey");
            w.byte(u8::from(with_signature)).string(b"ssh-ed25519").string(&blob);
            if with_signature {
                w.string(&signature);
            }
        })));
    }
    seeds.push(with_role(3, ssh_build(|w| {
        w.byte(50).string(b"user").string(b"ssh-connection").string(b"password").byte(0).string(b"secret");
    })));
    // 4: файл authorized_keys и base64.
    let line = format!("# comment\nssh-ed25519 {} roman@pc\nssh-rsa AAAA x\n", base64(&blob));
    seeds.push(with_role(4, line.into_bytes()));
    // 5: сообщения SFTP с настоящими дескрипторами.
    let (_, file, dir) = sftp_session();
    use ssh::sftp::*;
    let messages = [
        sftp_message(FXP_OPEN, 10, |w| {
            w.string(b"/home/u/new.txt").u32(FXF_WRITE | FXF_CREAT | FXF_TRUNC).u32(ATTR_PERMISSIONS | ATTR_SIZE).u32(0o600).u32(0).u32(0);
        }),
        sftp_message(FXP_READ, 11, |w| {
            w.string(&file).u32(0).u32(0).u32(4096);
        }),
        sftp_message(FXP_WRITE, 12, |w| {
            w.string(&file).u32(0).u32(0).string(b"hello");
        }),
        sftp_message(FXP_READDIR, 13, |w| {
            w.string(&dir);
        }),
        sftp_message(FXP_FSTAT, 14, |w| {
            w.string(&file);
        }),
        sftp_message(FXP_CLOSE, 15, |w| {
            w.string(&file);
        }),
        sftp_message(FXP_STAT, 16, |w| {
            w.string(b"/etc/../home/./u//x");
        }),
        sftp_message(FXP_REALPATH, 17, |w| {
            w.string(b"../../..");
        }),
        sftp_message(FXP_RENAME, 18, |w| {
            w.string(b"a").string(b"b");
        }),
        sftp_message(FXP_MKDIR, 19, |w| {
            w.string(b"d").u32(ATTR_PERMISSIONS).u32(0o755);
        }),
        sftp_message(FXP_SETSTAT, 20, |w| {
            w.string(b"a").u32(ATTR_SIZE | ATTR_UIDGID | ATTR_PERMISSIONS | ATTR_ACMODTIME).u64_pair();
        }),
    ];
    for message in messages {
        seeds.push(with_role(5, message));
    }
    seeds
}

trait WriterExt {
    fn u64_pair(&mut self) -> &mut Self;
}

impl WriterExt for ssh::wire::Writer<'_> {
    fn u64_pair(&mut self) -> &mut Self {
        self.u32(0).u32(100).u32(1000).u32(1000).u32(0o644).u32(1).u32(2)
    }
}

pub fn ssh_run(bytes: &[u8]) {
    let Some((&role, rest)) = bytes.split_first() else { return };
    match role % 6 {
        0 => {
            let mut transport = ssh::Transport::new([1; 32], [2; 32]);
            let _ = transport.packet_size(rest);
            let mut copy = rest.to_vec();
            let _ = transport.open_packet(&mut copy);
            let mut copy = rest.to_vec();
            transport.enable_encryption();
            let _ = transport.open_packet(&mut copy);
        }
        1 => {
            let mut transport = ssh::Transport::new([1; 32], [2; 32]);
            let mut out = [0u8; 1024];
            let _ = transport.write_kexinit([0; 16], &mut out);
            let _ = transport.read_kexinit(rest);
            let _ = transport.set_peer_version(rest);
        }
        2 => {
            let mut transport = ssh::Transport::new([1; 32], [2; 32]);
            let mut out = [0u8; 1024];
            let _ = transport.set_peer_version(b"SSH-2.0-fuzz");
            let n = transport.write_kexinit([0; 16], &mut out).unwrap_or(0);
            let mut peer = ssh::Transport::new([3; 32], [4; 32]);
            let mut other = [0u8; 1024];
            let _ = peer.write_kexinit([5; 16], &mut other);
            let _ = transport.read_kexinit(&out[..n]);
            let mut reply = [0u8; 1024];
            let _ = transport.reply_to_kex(rest, &mut reply);
            let mut small = [0u8; 16];
            let _ = transport.reply_to_kex(rest, &mut small);
        }
        3 => {
            if let Some(request) = ssh::auth::parse_request(rest) {
                let _ = ssh::auth::key_from_blob(request.key_blob);
                let mut scratch = [0u8; 512];
                let _ = ssh::auth::verify(&request, &[0; 32], &mut scratch);
                let mut tiny = [0u8; 4];
                let _ = ssh::auth::verify(&request, &[0; 32], &mut tiny);
            }
        }
        4 => {
            let _ = ssh::auth::authorized(rest, &[0x42; 32]);
            let mut out = [0u8; 256];
            let _ = ssh::auth::base64_decode(rest, &mut out);
            let mut small = [0u8; 3];
            let _ = ssh::auth::base64_decode(rest, &mut small);
            let _ = ssh::wire::list_contains(rest, "ssh-ed25519");
        }
        _ => {
            let (mut server, _, _) = sftp_session();
            let mut reply = vec![0u8; ssh::sftp::REPLY_BUFFER];
            let _ = server.handle(rest, &mut reply);
            let _ = server.handle(rest, &mut reply);
            let mut small = [0u8; 16];
            let _ = server.handle(rest, &mut small);
            server.close_all();
            let _ = ssh::sftp::frame_len(rest);
            let _ = ssh::sftp::resolve("/home/u", rest);
        }
    }
}

// ============================================================ smb ==========

fn smb_header(command: u16, status: u32, message_id: u64, session: u64, tree: u32) -> Vec<u8> {
    let mut h = vec![0u8; 64];
    h[..4].copy_from_slice(&[0xfe, b'S', b'M', b'B']);
    h[4..6].copy_from_slice(&64u16.to_le_bytes());
    h[8..12].copy_from_slice(&status.to_le_bytes());
    h[12..14].copy_from_slice(&command.to_le_bytes());
    h[14..16].copy_from_slice(&1u16.to_le_bytes());
    h[16..20].copy_from_slice(&1u32.to_le_bytes());
    h[24..32].copy_from_slice(&message_id.to_le_bytes());
    h[36..40].copy_from_slice(&tree.to_le_bytes());
    h[40..48].copy_from_slice(&session.to_le_bytes());
    h
}

fn netbios(message: &[u8]) -> Vec<u8> {
    let len = message.len();
    let mut out = vec![0, (len >> 16) as u8, (len >> 8) as u8, len as u8];
    out.extend_from_slice(message);
    out
}

fn der_tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    if content.len() < 0x80 {
        out.push(content.len() as u8);
    } else {
        out.extend_from_slice(&[0x82, (content.len() >> 8) as u8, content.len() as u8]);
    }
    out.extend_from_slice(content);
    out
}

fn ntlm_challenge() -> Vec<u8> {
    let mut m = Vec::new();
    m.extend_from_slice(b"NTLMSSP\0");
    m.extend_from_slice(&2u32.to_le_bytes());
    m.extend_from_slice(&[0; 8]); // target name
    m.extend_from_slice(&0xE288_8215u32.to_le_bytes() as &[u8]);
    m.extend_from_slice(&[0x11; 8]); // server challenge
    m.extend_from_slice(&[0; 8]);
    let mut info = Vec::new();
    info.extend_from_slice(&1u16.to_le_bytes());
    let name = utf16("SRV");
    info.extend_from_slice(&(name.len() as u16).to_le_bytes());
    info.extend_from_slice(&name);
    info.extend_from_slice(&[0; 4]);
    m.extend_from_slice(&(info.len() as u16).to_le_bytes());
    m.extend_from_slice(&(info.len() as u16).to_le_bytes());
    m.extend_from_slice(&56u32.to_le_bytes());
    m.extend_from_slice(&[0; 8]); // version
    m.extend_from_slice(&info);
    m
}

fn spnego_resp(token: &[u8]) -> Vec<u8> {
    let state = der_tlv(0xa0, &der_tlv(0x0a, &[1]));
    let inner = der_tlv(0xa2, &der_tlv(0x04, token));
    let mut seq = state;
    seq.extend_from_slice(&inner);
    der_tlv(0xa1, &der_tlv(0x30, &seq))
}

fn dir_entry(name: &str, next: bool) -> Vec<u8> {
    let units = utf16(name);
    let len = (64 + units.len() + 7) & !7;
    let mut e = vec![0u8; len];
    if next {
        e[..4].copy_from_slice(&(len as u32).to_le_bytes());
    }
    e[40..48].copy_from_slice(&1234u64.to_le_bytes());
    e[56..60].copy_from_slice(&0x20u32.to_le_bytes());
    e[60..64].copy_from_slice(&(units.len() as u32).to_le_bytes());
    e[64..64 + units.len()].copy_from_slice(&units);
    e
}

/// Ответы сервера одного сеанса подряд: то, что `Client` прочтёт из сокета.
fn smb_script() -> Vec<u8> {
    let mut stream = Vec::new();
    // NEGOTIATE (диалект 2.1.0).
    let mut m = smb_header(0, 0, 0, 0, 0);
    let mut b = vec![0u8; 64];
    b[..2].copy_from_slice(&65u16.to_le_bytes());
    b[2..4].copy_from_slice(&1u16.to_le_bytes());
    b[4..6].copy_from_slice(&0x0210u16.to_le_bytes());
    b[28..32].copy_from_slice(&65_536u32.to_le_bytes());
    b[32..36].copy_from_slice(&65_536u32.to_le_bytes());
    b[36..40].copy_from_slice(&65_536u32.to_le_bytes());
    m.extend_from_slice(&b);
    stream.extend(netbios(&m));
    // SESSION_SETUP, первый круг: вызов NTLM.
    let blob = spnego_resp(&ntlm_challenge());
    let mut m = smb_header(1, 0xC000_0016, 1, 0x1111, 0);
    let mut b = vec![0u8; 8];
    b[..2].copy_from_slice(&9u16.to_le_bytes());
    b[4..6].copy_from_slice(&72u16.to_le_bytes());
    b[6..8].copy_from_slice(&(blob.len() as u16).to_le_bytes());
    m.extend_from_slice(&b);
    m.extend_from_slice(&blob);
    stream.extend(netbios(&m));
    // Второй круг: вошли.
    let mut m = smb_header(1, 0, 2, 0x1111, 0);
    let mut b = vec![0u8; 8];
    b[..2].copy_from_slice(&9u16.to_le_bytes());
    b[4..6].copy_from_slice(&72u16.to_le_bytes());
    m.extend_from_slice(&b);
    stream.extend(netbios(&m));
    // TREE_CONNECT.
    let mut m = smb_header(3, 0, 3, 0x1111, 5);
    let mut b = vec![0u8; 16];
    b[..2].copy_from_slice(&16u16.to_le_bytes());
    b[2] = 1;
    m.extend_from_slice(&b);
    stream.extend(netbios(&m));
    // CREATE.
    let mut m = smb_header(5, 0, 4, 0x1111, 5);
    let mut b = vec![0u8; 88];
    b[..2].copy_from_slice(&89u16.to_le_bytes());
    b[48..56].copy_from_slice(&4096u64.to_le_bytes());
    b[64..80].copy_from_slice(&[0x33; 16]);
    m.extend_from_slice(&b);
    stream.extend(netbios(&m));
    // READ.
    let mut m = smb_header(8, 0, 5, 0x1111, 5);
    let mut b = vec![0u8; 16];
    b[..2].copy_from_slice(&17u16.to_le_bytes());
    b[2] = 80;
    b[4..8].copy_from_slice(&16u32.to_le_bytes());
    m.extend_from_slice(&b);
    m.extend_from_slice(&[0x55; 16]);
    stream.extend(netbios(&m));
    // QUERY_DIRECTORY: две записи.
    let mut data = dir_entry("Документ.txt", true);
    data.extend(dir_entry("Папка", false));
    let mut m = smb_header(14, 0, 6, 0x1111, 5);
    let mut b = vec![0u8; 8];
    b[..2].copy_from_slice(&9u16.to_le_bytes());
    b[2..4].copy_from_slice(&72u16.to_le_bytes());
    b[4..8].copy_from_slice(&(data.len() as u32).to_le_bytes());
    m.extend_from_slice(&b);
    m.extend_from_slice(&data);
    stream.extend(netbios(&m));
    // Дальше: «больше файлов нет» и CLOSE.
    for (id, command, status) in [(7u64, 14u16, 0x8000_0006u32), (8, 6, 0)] {
        let mut m = smb_header(command, status, id, 0x1111, 5);
        m.extend_from_slice(&[9, 0, 0, 0, 0, 0, 0, 0]);
        stream.extend(netbios(&m));
    }
    stream
}

struct Scripted<'a> {
    data: &'a [u8],
    at: usize,
}

impl smb::Transport for Scripted<'_> {
    fn send(&mut self, _data: &[u8]) -> Result<(), smb::Error> {
        Ok(())
    }
    fn recv_exact(&mut self, buf: &mut [u8]) -> Result<(), smb::Error> {
        let end = self.at.checked_add(buf.len()).ok_or(smb::Error::Io)?;
        let part = self.data.get(self.at..end).ok_or(smb::Error::Closed)?;
        buf.copy_from_slice(part);
        self.at = end;
        Ok(())
    }
    fn random(&mut self, out: &mut [u8]) {
        out.fill(0x77);
    }
    fn filetime(&self) -> u64 {
        132_000_000_000_000_000
    }
}

/// Прогнать клиента по записанным ответам. Возвращает, сколько шагов прошло:
/// тест образцов по этому числу проверяет, что образец доходит до конца, а не
/// спотыкается на первом ответе.
pub fn smb_session(data: &[u8]) -> u32 {
    let transport = Scripted { data, at: 0 };
    let Ok(mut client) = smb::Client::connect(transport, "srv") else { return 0 };
    let _ = client.server_requires_signing();
    let auth = smb::Auth::User(smb::ntlm::Identity {
        user: "u".into(),
        domain: "d".into(),
        nt_hash: smb::ntlm::nt_hash("p"),
    });
    if client.login(&auth, "ws").is_err() {
        return 1;
    }
    let _ = client.is_guest_or_null();
    let Ok(tree) = client.tree_connect("share") else { return 2 };
    let Ok(opened) = client.create(tree, "a\\b", 0x0012_0089, 1, 0, 0) else { return 3 };
    if client.read(tree, opened.id, 0, 16).is_err() {
        return 4;
    }
    if client.list(tree, opened.id).is_err() {
        return 5;
    }
    let _ = client.close(tree, opened.id);
    6
}

#[must_use]
pub fn smb_inputs() -> Vec<Vec<u8>> {
    let mut seeds = Vec::new();
    seeds.push(with_role(0, smb_header(0, 0, 0, 0, 0)));
    seeds.push(with_role(1, ntlm_challenge()));
    seeds.push(with_role(2, spnego_resp(&ntlm_challenge())));
    // RPC: BIND_ACK-подобный и RESPONSE-подобный PDU.
    let mut ack = vec![0u8; 60];
    ack[0] = 5;
    ack[2] = 12;
    ack[3] = 3;
    ack[8..10].copy_from_slice(&60u16.to_le_bytes());
    ack[24..26].copy_from_slice(&4u16.to_le_bytes());
    seeds.push(with_role(3, ack));
    let mut response = vec![0u8; 24];
    response[0] = 5;
    response[2] = 2;
    response[3] = 3;
    let stub = {
        let mut w = smb::wire::Writer::new();
        w.u32(1).u32(1).u32(0x2_0000).u32(1).u32(0x2_0004).u32(1);
        w.u32(0x2_0008).u32(0).u32(0x2_000c);
        for name in ["C$", "Remark"] {
            let units = utf16(&format!("{name}\0"));
            let count = (units.len() / 2) as u32;
            w.u32(count).u32(0).u32(count).bytes(&units).align(4);
        }
        w.u32(1).u32(0).u32(0);
        w.buf
    };
    response.extend_from_slice(&stub);
    let total = response.len() as u16;
    response[8..10].copy_from_slice(&total.to_le_bytes());
    seeds.push(with_role(3, response));
    // Каталог.
    let mut data = dir_entry("a.txt", true);
    data.extend(dir_entry("b", false));
    seeds.push(with_role(4, data));
    // Имена: NetBIOS и DNS.
    seeds.push(with_role(5, smb::names::nb_name_query(7, "SRV", 0x20, true)));
    seeds.push(with_role(5, smb::names::nb_name_response(7, "SRV", 0x20, [192, 168, 0, 1])));
    seeds.push(with_role(5, smb::names::nb_node_status_response(7, &[("SRV", 0x20, true), ("WG", 0, false)], [1, 2, 3, 4, 5, 6])));
    seeds.push(with_role(5, smb::names::dns_query(9, "srv.local", 1, true)));
    seeds.push(with_role(5, smb::names::llmnr_response(9, "srv", [10, 0, 0, 5])));
    seeds.push(with_role(5, smb::names::wsd_probe(&[7; 16])));
    // Весь сеанс.
    seeds.push(with_role(6, smb_script()));
    seeds
}

pub fn smb_run(bytes: &[u8]) {
    let Some((&role, rest)) = bytes.split_first() else { return };
    match role % 7 {
        0 => {
            let _ = smb::smb2::Header::parse(rest);
        }
        1 => {
            if let Ok(challenge) = smb::ntlm::Challenge::parse(rest) {
                let _ = challenge.computer_name();
                let _ = challenge.av(1);
                let _ = challenge.av(7);
            }
        }
        2 => {
            let _ = smb::spnego::parse(rest);
        }
        3 => {
            let _ = smb::rpc::check_bind_ack(rest);
            if let Ok(Some(stub)) = smb::rpc::response_stub(rest) {
                let _ = smb::rpc::parse_share_enum(&stub);
            }
            let _ = smb::rpc::parse_share_enum(rest);
        }
        4 => {
            let mut out = Vec::new();
            let _ = smb::client::parse_directory(rest, &mut out);
        }
        5 => {
            let _ = smb::names::nb_parse_response(rest);
            let _ = smb::names::nb_parse_query(rest);
            if let Some(message) = smb::names::dns_parse(rest) {
                let _ = smb::names::dns_is_query(&message);
                let _ = smb::names::mdns_smb_hosts(&message);
            }
            let _ = smb::names::wsd_is_computer(rest);
        }
        _ => {
            let _ = smb_session(rest);
        }
    }
}

// ============================================================ rdp ==========

fn ber(tag: &[u8], content: &[u8]) -> Vec<u8> {
    rdp::der::tlv(tag, content)
}

fn per_len(len: usize) -> Vec<u8> {
    if len < 0x80 { vec![len as u8] } else { vec![0x80 | (len >> 8) as u8, len as u8] }
}

fn client_blocks() -> Vec<u8> {
    let mut core = Vec::new();
    core.extend_from_slice(&0x0008_0004u32.to_le_bytes());
    core.extend_from_slice(&1920u16.to_le_bytes());
    core.extend_from_slice(&1080u16.to_le_bytes());
    core.extend_from_slice(&[0; 4]);
    core.extend_from_slice(&0x0409u32.to_le_bytes());
    core.extend_from_slice(&19041u32.to_le_bytes());
    let mut name = utf16("PC");
    name.resize(32, 0);
    core.extend_from_slice(&name);
    core.extend_from_slice(&[0; 12 + 64 + 2 + 2 + 4]);
    core.extend_from_slice(&[32, 0, 0xff, 0, 1, 0]);
    core.extend_from_slice(&[0; 64 + 2]);
    core.extend_from_slice(&3u32.to_le_bytes());
    let mut blocks = Vec::new();
    blocks.extend_from_slice(&0xC001u16.to_le_bytes());
    blocks.extend_from_slice(&((core.len() + 4) as u16).to_le_bytes());
    blocks.extend_from_slice(&core);
    let mut net = Vec::new();
    net.extend_from_slice(&2u32.to_le_bytes());
    for (name, options) in [(b"rdpsnd\0\0", 0xC000_0000u32), (b"cliprdr\0", 0xC000_0000)] {
        net.extend_from_slice(name);
        net.extend_from_slice(&options.to_le_bytes());
    }
    blocks.extend_from_slice(&0xC003u16.to_le_bytes());
    blocks.extend_from_slice(&((net.len() + 4) as u16).to_le_bytes());
    blocks.extend_from_slice(&net);
    let mut mon = Vec::new();
    mon.extend_from_slice(&0u32.to_le_bytes());
    mon.extend_from_slice(&1u32.to_le_bytes());
    for value in [0u32, 0, 1919, 1079, 1] {
        mon.extend_from_slice(&value.to_le_bytes());
    }
    blocks.extend_from_slice(&0xC005u16.to_le_bytes());
    blocks.extend_from_slice(&((mon.len() + 4) as u16).to_le_bytes());
    blocks.extend_from_slice(&mon);
    blocks
}

fn connect_initial() -> Vec<u8> {
    let blocks = client_blocks();
    let mut user_data = vec![0x00, 0x05, 0x00, 0x14, 0x7c, 0x00, 0x01];
    user_data.extend(per_len(blocks.len() + 14));
    user_data.extend_from_slice(&[0x00, 0x08, 0x00, 0x10, 0x00, 0x01, 0xc0, 0x00, b'D', b'u', b'c', b'a']);
    user_data.extend(per_len(blocks.len()));
    user_data.extend_from_slice(&blocks);
    let mut content = Vec::new();
    content.extend(ber(&[0x04], &[1]));
    content.extend(ber(&[0x04], &[1]));
    content.extend(ber(&[0x01], &[0xff]));
    content.extend(ber(&[0x30], &[]));
    content.extend(ber(&[0x04], &user_data));
    ber(&[0x7f, 0x65], &content)
}

fn ts_request(token: &[u8]) -> Vec<u8> {
    let version = rdp::der::ctx(0, &rdp::der::int(6));
    let nego = rdp::der::ctx(1, &rdp::der::seq(&[&rdp::der::seq(&[&rdp::der::ctx(0, &rdp::der::octets(token))])]));
    rdp::der::seq(&[&version, &nego])
}

fn ts_request_with_key(token: &[u8], key: &[u8]) -> Vec<u8> {
    let version = rdp::der::ctx(0, &rdp::der::int(6));
    let nego = rdp::der::ctx(1, &rdp::der::seq(&[&rdp::der::seq(&[&rdp::der::ctx(0, &rdp::der::octets(token))])]));
    let pub_key = rdp::der::ctx(3, &rdp::der::octets(key));
    rdp::der::seq(&[&version, &nego, &pub_key])
}

fn ntlm_negotiate() -> Vec<u8> {
    let mut m = Vec::new();
    m.extend_from_slice(b"NTLMSSP\0");
    m.extend_from_slice(&1u32.to_le_bytes());
    m.extend_from_slice(&0xE208_8297u32.to_le_bytes());
    m.extend_from_slice(&[0; 16]);
    m.extend_from_slice(&[10, 0, 0, 0, 0, 0, 0, 15]);
    m
}

fn ntlm_authenticate() -> Vec<u8> {
    let domain = utf16("D");
    let user = utf16("user");
    let workstation = utf16("W");
    let lm = [0u8; 24];
    let nt = [0x5au8; 16 + 44];
    let key = [0u8; 16];
    let base = 64u32;
    let mut m = Vec::new();
    m.extend_from_slice(b"NTLMSSP\0");
    m.extend_from_slice(&3u32.to_le_bytes());
    let mut at = base;
    let mut field = |m: &mut Vec<u8>, len: usize| {
        m.extend_from_slice(&(len as u16).to_le_bytes());
        m.extend_from_slice(&(len as u16).to_le_bytes());
        m.extend_from_slice(&at.to_le_bytes());
        at += len as u32;
    };
    field(&mut m, lm.len());
    field(&mut m, nt.len());
    field(&mut m, domain.len());
    field(&mut m, user.len());
    field(&mut m, workstation.len());
    field(&mut m, key.len());
    m.extend_from_slice(&0xE208_8297u32.to_le_bytes());
    m.resize(base as usize, 0);
    for part in [&lm[..], &nt[..], &domain, &user, &workstation, &key] {
        m.extend_from_slice(part);
    }
    m
}

#[must_use]
pub fn rdp_inputs() -> Vec<Vec<u8>> {
    let mut seeds = Vec::new();
    // 0: X.224 Connection Request с cookie и RDP_NEG_REQ.
    let cookie = b"Cookie: mstshash=user\r\n";
    let mut cr = vec![0u8; 0];
    cr.extend_from_slice(&[(6 + cookie.len() + 8) as u8, 0xE0, 0, 0, 0, 0, 0]);
    cr.extend_from_slice(cookie);
    cr.extend_from_slice(&[1, 0, 8, 0, 0x0b, 0, 0, 0]);
    seeds.push(with_role(0, rdp::pdu::tpkt(&cr)));
    // 1: MCS Connect-Initial.
    seeds.push(with_role(1, connect_initial()));
    // 2: MCS Send Data Request.
    let mut mcs = vec![25 << 2, 0, 3, 0x03, 0xeb, 0x70];
    mcs.extend(per_len(12));
    mcs.extend_from_slice(&[0; 12]);
    seeds.push(with_role(2, rdp::pdu::x224_data(&mcs)));
    seeds.push(with_role(2, rdp::pdu::x224_data(&[14 << 2, 0, 3, 0x03, 0xeb])));
    // 3: Client Info (Unicode).
    let mut info = Vec::new();
    info.extend_from_slice(&0x0040u16.to_le_bytes());
    info.extend_from_slice(&0u16.to_le_bytes());
    info.extend_from_slice(&0u32.to_le_bytes());
    info.extend_from_slice(&0x0000_0010u32.to_le_bytes());
    let (domain, user, password) = (utf16("D"), utf16("user"), utf16("secret"));
    for part in [&domain, &user, &password] {
        info.extend_from_slice(&(part.len() as u16).to_le_bytes());
    }
    info.extend_from_slice(&[0; 4]);
    for part in [&domain, &user, &password] {
        info.extend_from_slice(part);
        info.extend_from_slice(&[0, 0]);
    }
    info.extend_from_slice(&[0; 4]);
    seeds.push(with_role(3, info));
    // 4: Confirm Active в оболочке Share Control и Share Data.
    let mut confirm = Vec::new();
    confirm.extend_from_slice(&0x0001_03EAu32.to_le_bytes());
    confirm.extend_from_slice(&1002u16.to_le_bytes());
    confirm.extend_from_slice(&6u16.to_le_bytes());
    confirm.extend_from_slice(&40u16.to_le_bytes());
    confirm.extend_from_slice(b"MSTSC\0");
    confirm.extend_from_slice(&2u16.to_le_bytes());
    confirm.extend_from_slice(&[0; 2]);
    let mut general = vec![0u8; 24];
    general[..2].copy_from_slice(&1u16.to_le_bytes());
    general[2..4].copy_from_slice(&24u16.to_le_bytes());
    general[14..16].copy_from_slice(&1u16.to_le_bytes());
    confirm.extend_from_slice(&general);
    let mut bitmap = vec![0u8; 28];
    bitmap[..2].copy_from_slice(&2u16.to_le_bytes());
    bitmap[2..4].copy_from_slice(&28u16.to_le_bytes());
    bitmap[4..6].copy_from_slice(&32u16.to_le_bytes());
    bitmap[12..14].copy_from_slice(&1920u16.to_le_bytes());
    bitmap[14..16].copy_from_slice(&1080u16.to_le_bytes());
    confirm.extend_from_slice(&bitmap);
    seeds.push(with_role(4, rdp::pdu::share_control(3, &confirm)));
    seeds.push(with_role(4, rdp::pdu::share_control(7, &rdp::pdu::share_data(0x1f, &[1, 0, 0, 0, 0, 0, 0, 0]))));
    // 5: ввод — быстрый путь и обычный.
    seeds.push(with_role(5, vec![0x08, 14, 0x01, 0x1e, 0x20, 0x01, 0x80, 0x10, 0x00, 0x20, 0x00, 0x00, 0x00, 0x00, 0x00]));
    let mut slow = vec![2, 0, 0, 0];
    for (kind, a, b, c) in [(4u16, 0u16, 0x1e, 0), (0x8001, 0x8000, 100, 200)] {
        slow.extend_from_slice(&0u32.to_le_bytes());
        for value in [kind, a, b, c] {
            slow.extend_from_slice(&value.to_le_bytes());
        }
    }
    seeds.push(with_role(5, slow));
    // 6: CredSSP и NTLM.
    seeds.push(with_role(6, ts_request(&ntlm_negotiate())));
    seeds.push(with_role(6, ts_request_with_key(&ntlm_authenticate(), &[0x66; 40])));
    seeds.push(with_role(6, ntlm_negotiate()));
    seeds.push(with_role(6, ntlm_authenticate()));
    // 7: виртуальные каналы буфера обмена и звука.
    let clip = |kind: u16, flags: u16, body: &[u8]| {
        let mut m = Vec::new();
        m.extend_from_slice(&kind.to_le_bytes());
        m.extend_from_slice(&flags.to_le_bytes());
        m.extend_from_slice(&(body.len() as u32).to_le_bytes());
        m.extend_from_slice(body);
        m
    };
    seeds.push(with_role(7, clip(7, 0, &[1, 0, 0, 0, 1, 0, 12, 0, 2, 0, 0, 0, 2, 0, 0, 0])));
    let mut list = 13u32.to_le_bytes().to_vec();
    list.extend_from_slice(&[0, 0]);
    seeds.push(with_role(7, clip(2, 0, &list)));
    seeds.push(with_role(7, clip(4, 0, &13u32.to_le_bytes())));
    let mut text = utf16("hello\r\nworld");
    text.extend_from_slice(&[0, 0]);
    seeds.push(with_role(7, clip(5, 1, &text)));
    let snd = |kind: u8, body: &[u8]| {
        let mut m = vec![kind, 0];
        m.extend_from_slice(&(body.len() as u16).to_le_bytes());
        m.extend_from_slice(body);
        m
    };
    let mut formats = Vec::new();
    formats.extend_from_slice(&[0; 12]);
    formats.extend_from_slice(&0u16.to_le_bytes());
    formats.extend_from_slice(&1u16.to_le_bytes());
    formats.push(0);
    formats.extend_from_slice(&8u16.to_le_bytes());
    formats.push(0);
    formats.extend_from_slice(&1u16.to_le_bytes());
    formats.extend_from_slice(&2u16.to_le_bytes());
    formats.extend_from_slice(&48_000u32.to_le_bytes());
    formats.extend_from_slice(&192_000u32.to_le_bytes());
    formats.extend_from_slice(&4u16.to_le_bytes());
    formats.extend_from_slice(&16u16.to_le_bytes());
    formats.extend_from_slice(&0u16.to_le_bytes());
    seeds.push(with_role(8, snd(7, &formats)));
    seeds.push(with_role(8, snd(6, &[1, 0, 0, 0])));
    seeds.push(with_role(8, snd(5, &[1, 0, 2, 0])));
    // 9: ClientHello настоящего TLS-клиента.
    seeds.push(with_role(9, client_hello()));
    seeds
}

fn client_hello() -> Vec<u8> {
    let mut io = tls::Buffers::new();
    let roots = x509::Store::empty();
    let random = [0x31; 96];
    let Ok(session) = tls::Session::new(&mut io, roots, "example.com", 1_700_000_000, &random) else {
        return Vec::new();
    };
    session.outgoing().to_vec()
}

fn host_key() -> &'static rdp::cert::HostKey {
    static KEY: std::sync::OnceLock<rdp::cert::HostKey> = std::sync::OnceLock::new();
    KEY.get_or_init(|| rdp::cert::HostKey::from_secret(&[7; 32], "fuzz").expect("ключ узла"))
}

pub fn rdp_run(bytes: &[u8]) {
    let Some((&role, rest)) = bytes.split_first() else { return };
    match role % 10 {
        0 => {
            let _ = rdp::pdu::frame(rest);
            let _ = rdp::pdu::parse_connection_request(rest);
        }
        1 => {
            if let Some(client) = rdp::pdu::parse_connect_initial(rest) {
                let _ = rdp::pdu::connect_response(&client, 3);
                let _ = rdp::pdu::user_channel(client.channels.len());
            }
        }
        2 => {
            let _ = rdp::pdu::x224_payload(rest);
            let payload = rdp::pdu::x224_payload(rest).unwrap_or(rest);
            let _ = rdp::pdu::parse_mcs(payload);
            let _ = rdp::pdu::parse_mcs(rest);
        }
        3 => {
            let _ = rdp::pdu::parse_client_info(rest);
        }
        4 => {
            if let Some((_, body)) = rdp::pdu::parse_share_control(rest) {
                let _ = rdp::pdu::parse_confirm_active(body);
                let _ = rdp::pdu::parse_share_data(body);
            }
            let _ = rdp::pdu::parse_confirm_active(rest);
            let _ = rdp::pdu::parse_share_data(rest);
        }
        5 => {
            let _ = rdp::pdu::parse_fastpath_input(rest);
            let _ = rdp::pdu::parse_slowpath_input(rest);
        }
        6 => rdp_auth(rest),
        7 => {
            let mut clipboard = rdp::cliprdr::Clipboard::default();
            let _ = clipboard.on_message(rest);
            let _ = clipboard.on_message(rest);
            let _ = clipboard.offer_text();
        }
        8 => {
            let mut sound = rdp::rdpsnd::Sound::default();
            let _ = sound.on_message(rest, 1000);
            let _ = sound.on_message(rest, 2000);
            let _ = sound.wave(3000, &[0; 3840]);
        }
        _ => {
            let mut tls = rdp::tls13::TlsServer::new(host_key().clone(), [3; 64]);
            let _ = tls.feed(rest);
            let _ = tls.take_outgoing();
            let _ = tls.take_plaintext();
        }
    }
}

fn rdp_auth(rest: &[u8]) {
    use rdp::credssp::CredSsp;
    use rdp::ntlm::NtlmServer;
    let _ = rdp::credssp::complete(rest);
    if let Some((element, _)) = rdp::der::read(rest) {
        for item in rdp::der::items(element.content) {
            let _ = rdp::der::uint(item.content);
        }
    }
    let mut credssp = CredSsp::new(vec![0x66; 40], [1; 8], 132_000_000_000_000_000, "pc");
    let _ = credssp.feed(rest, |_, _| Some([1; 16]));
    let _ = credssp.feed(rest, |_, _| Some([1; 16]));
    // Второй круг: сначала настоящий NEGOTIATE, потом чужие байты.
    let mut credssp = CredSsp::new(vec![0x66; 40], [1; 8], 132_000_000_000_000_000, "pc");
    let _ = credssp.feed(&ts_request(&ntlm_negotiate()), |_, _| Some([1; 16]));
    let _ = credssp.feed(rest, |_, _| Some([1; 16]));
    let mut server = NtlmServer::new([1; 8], 1, "pc");
    let _ = NtlmServer::claimed(rest);
    let _ = server.challenge(&ntlm_negotiate());
    let _ = server.authenticate(rest, |_, _| Some([1; 16]));
    let _ = server.unseal(rest);
    let mut server = NtlmServer::new([1; 8], 1, "pc");
    let _ = server.challenge(rest);
}

// ============================================================ wpa ==========

#[must_use]
pub fn wpa_frames() -> Vec<Vec<u8>> {
    let mut gtk = vec![0xdd, 22, 0x00, 0x0f, 0xac, 0x01, 0x01, 0x00];
    gtk.extend_from_slice(&[0x77; 16]);
    let mut data = wpa::RSN_IE.to_vec();
    data.extend_from_slice(&gtk);
    let mut out = [0u8; 512];
    let n = wpa::build_as(&mut out, 2, 2, 16, 0x13ca, &[0, 0, 0, 0, 0, 0, 0, 1], &[0x42; 32], &data, &[9; 16]);
    let message3 = out[..n].to_vec();
    let n = wpa::build(&mut out, 0x010a, &[0; 8], &[0x24; 32], &[], &[9; 16]);
    let message1 = out[..n].to_vec();
    vec![message3, message1, gtk, vec![0xa6; 40]]
}

pub fn wpa_run(bytes: &[u8]) {
    if let Some(frame) = wpa::parse(bytes) {
        let _ = wpa::find_gtk(frame.data);
        let mut out = [0u8; 256];
        let _ = wpa::unwrap_key(&[1; 16], frame.data, &mut out);
    }
    let _ = wpa::verify(&[9; 16], bytes);
    let _ = wpa::find_gtk(bytes);
    let mut out = [0u8; 256];
    let _ = wpa::unwrap_key(&[1; 16], bytes, &mut out);
    let mut tiny = [0u8; 8];
    let _ = wpa::unwrap_key(&[1; 16], bytes, &mut tiny);
}

// ========================================================== osupdate =======

#[must_use]
pub fn update_texts() -> Vec<Vec<u8>> {
    let index = osupdate::index::build::render(&[
        osupdate::index::build::Offer {
            version: "0.9.1205",
            arch: "x86_64",
            file: "freeos-x86_64-0.9.1205.fpk",
            size: 123_456_789,
            sha256: [0xab; 32],
        },
        osupdate::index::build::Offer {
            version: "0.9.1205",
            arch: "aarch64",
            file: "freeos-aarch64-0.9.1205.fpk",
            size: 99,
            sha256: [0x01; 32],
        },
    ]);
    let drivers = osupdate::drivers::build::render(&[osupdate::drivers::build::Offer {
        drives: "10ec:8168 10ec:8125",
        arch: "x86_64",
        package: "net-rtl",
        version: "1.0",
        file: "net-rtl-1.0.fpk",
        size: 4096,
        sha256: [0x02; 32],
        requires: "net-rtl-firmware",
        manifest: Some([0x03; 32]),
    }]);
    let keys = format!("# trusted\ned25519 {}\ned25519 {} spare\nrsa nonsense\n", "ab".repeat(32), "01".repeat(32));
    let signature = osupdate::index::build::render_signature(&[0x5a; 64]);
    vec![index.into_bytes(), drivers.into_bytes(), keys.into_bytes(), signature.into_bytes()]
}

pub fn update_run(bytes: &[u8]) {
    let text = String::from_utf8_lossy(bytes);
    let text: &str = &text;
    if let Ok(index) = osupdate::index::Index::parse(text) {
        let _ = index.image("x86_64");
        let _ = index.image("aarch64");
        let _ = index.image("");
    }
    if let Ok(catalogue) = osupdate::drivers::Catalogue::parse(text) {
        let _ = catalogue.find(0x10ec, 0x8168, Some((0x1043, 0x8168)), "x86_64");
        let _ = catalogue.find(0, 0, None, "");
        let _ = catalogue.package("net-rtl-firmware", "x86_64");
        let _ = catalogue.entries("x86_64").count();
    }
    let trusted = osupdate::Trusted::parse(text);
    let _ = (trusted.len(), trusted.dropped());
    if let Some(signature) = osupdate::index::parse_signature(text) {
        let _ = trusted.verifies(&osupdate::index::digest(bytes), &signature);
    }
    let _ = osupdate::from_hex::<32>(text);
    let _ = osupdate::from_hex::<64>(text.trim());
    let mut parts = text.splitn(2, '\n');
    let (a, b) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let _ = osupdate::newer(a, b);
    let _ = osupdate::newer(b, a);
}

