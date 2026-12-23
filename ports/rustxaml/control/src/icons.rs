// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! Значки темы стола для `Image` RustXaml. Тема - пачка FIPK (QOI внутри), а
//! `Image` в строке списка берёт только файл PNG: нужные значки один раз
//! пишутся PNG без сжатия во временный каталог, при выходе он убирается.

use std::fs;
use std::path::PathBuf;

use mini_ui::image::{ICON_THEMES, Image, icon_pack_path, pack_entry};

pub struct Icons {
    dir: PathBuf,
}

impl Icons {
    /// Разложить значки `names` текущей темы.
    pub fn new<'a>(names: impl Iterator<Item = &'a str>) -> Self {
        let dir = std::env::temp_dir().join(format!("control-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let (theme, wide) = crate::sys::icon_theme();
        // Значок 48 точек: на большом экране масштаб обычно 150-200 %.
        let side = if wide { 96 } else { 64 };
        let theme = ICON_THEMES.get(usize::from(theme)).map_or("glossy", |theme| theme.0);
        let own = fs::read(icon_pack_path(theme)).unwrap_or_default();
        let base = if theme == "glossy" { Vec::new() } else { fs::read(icon_pack_path("glossy")).unwrap_or_default() };
        let mut missing = Vec::new();
        for name in names {
            let path = dir.join(format!("{name}.png"));
            if path.exists() {
                continue;
            }
            let found = [&own, &base].into_iter().find_map(|pack| if pack.len() < 12 { None } else { pack_entry(pack, name) });
            if let Some(image) = found.and_then(|bytes| Image::parse_for(bytes, side)) {
                let _ = fs::write(&path, png(&image));
            } else {
                missing.push(name);
            }
        }
        if !missing.is_empty() {
            crate::sys::println(&format!("control: theme '{theme}' has no icons: {}", missing.join(" ")));
        }
        Self { dir }
    }

    pub fn path(&self, name: &str) -> String {
        self.dir.join(format!("{name}.png")).to_string_lossy().into_owned()
    }
}

impl Drop for Icons {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn crc(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let sum = crc(&out[start..]);
    out.extend_from_slice(&sum.to_be_bytes());
}

/// PNG RGBA без сжатия (блоки deflate «как есть»).
fn png(image: &Image) -> Vec<u8> {
    let mut raw = Vec::new();
    for y in 0..image.height {
        raw.push(0);
        for x in 0..image.width {
            raw.extend_from_slice(&image.pixel(x, y));
        }
    }
    let mut data = vec![0x78, 0x01];
    let mut blocks = raw.chunks(0xFFFF).peekable();
    while let Some(block) = blocks.next() {
        data.push(u8::from(blocks.peek().is_none()));
        data.extend_from_slice(&(block.len() as u16).to_le_bytes());
        data.extend_from_slice(&(!(block.len() as u16)).to_le_bytes());
        data.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for byte in &raw {
        a = (a + u32::from(*byte)) % 65521;
        b = (b + a) % 65521;
    }
    data.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut head = Vec::new();
    head.extend_from_slice(&image.width.to_be_bytes());
    head.extend_from_slice(&image.height.to_be_bytes());
    head.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &head);
    chunk(&mut out, b"IDAT", &data);
    chunk(&mut out, b"IEND", &[]);
    out
}
