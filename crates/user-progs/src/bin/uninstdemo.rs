//! Программа пакета-образца `demo` (21.12, сценарий `appwiz-traces`): при
//! первом запуске оставляет всё, что оставляют настоящие программы, — чтобы
//! «Программы и компоненты» нашли это после удаления пакета:
//!
//! * `~/.config/demo/settings.cfg` — настройки;
//! * `~/.cache/demo/thumbs.bin` — кэш (64 КиБ);
//! * `~/.local/share/demo/library.db` и `~/.local/share/demo/Документы/заметка.txt`
//!   — данные и «документ человека» внутри них (его окно не отмечает);
//! * ключи реестра `demo/firstrun`, `demo/window` (раздел `demo`),
//!   `apps/demo/caption`, связь `.demo` -> `/opt/demo/bin/demo`;
//! * значок на столе `~/Desktop/Demo.desktop`;
//! * `/opt/demo/data/state.db` — файл вне описи пакета.
//!
//! В `/bin` не едет: лежит только в пакете (`xtask/src/appwizdemo.rs`).

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;

use user_progs::{close, exit, mkdir, open_write, println, stat, write};

fn make_dirs(path: &str) {
    let mut built = String::new();
    for part in path.split('/').filter(|part| !part.is_empty()) {
        built.push('/');
        built.push_str(part);
        let mut info = user_abi::Stat::default();
        if stat(&built, &mut info) < 0 {
            mkdir(&built, 0o755);
        }
    }
}

fn put(path: &str, data: &[u8]) -> bool {
    if let Some((dir, _)) = path.rsplit_once('/') {
        make_dirs(dir);
    }
    let fd = open_write(path, true, true);
    if fd < 0 {
        println(&format!("demo: cannot write {path} ({fd})"));
        return false;
    }
    let ok = write(fd, data) == data.len() as i64;
    close(fd);
    ok
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(_argc: usize, _argv: *const *const u8) -> ! {
    let home = user_progs::filedlg::home_dir();
    let mut made = 0;
    let cache = alloc::vec![0x5Au8; 64 * 1024];
    let files: [(String, &[u8]); 6] = [
        (format!("{home}/.config/demo/settings.cfg"), b"theme=dark\nlanguage=ru\n"),
        (format!("{home}/.cache/demo/thumbs.bin"), &cache),
        (format!("{home}/.local/share/demo/library.db"), b"demo library v1\n"),
        (format!("{home}/.local/share/demo/\u{0414}\u{043e}\u{043a}\u{0443}\u{043c}\u{0435}\u{043d}\u{0442}\u{044b}/\u{0437}\u{0430}\u{043c}\u{0435}\u{0442}\u{043a}\u{0430}.txt"), "Моя заметка, сделанная в Demo.\n".as_bytes()),
        (format!("{home}/Desktop/Demo.desktop"), b"[Desktop Entry]\nType=Application\nName=Demo\nExec=/opt/demo/bin/demo %f\nIcon=package\n"),
        (String::from("/opt/demo/data/state.db"), b"demo state: first run done\n"),
    ];
    for (path, data) in &files {
        if put(path, data) {
            made += 1;
        }
    }
    let keys = [
        ("user", "demo/firstrun", "1"),
        ("user", "demo/window", "800x600"),
        ("user", "apps/demo/caption", "Demo"),
        ("user", "filetypes/.demo/default", "/opt/demo/bin/demo"),
        ("user", "filetypes/.demo/openwith/demo", "/opt/demo/bin/demo"),
    ];
    let mut set = 0;
    for (scope, key, value) in keys {
        match user_progs::reg_set(scope, key, value) {
            Ok(()) => set += 1,
            Err(code) => println(&format!("demo: reg set {key} failed ({code})")),
        }
    }
    println(&format!("demo: first run: {made} file(s), {set} registry key(s), the .demo association and the desktop icon made"));
    exit(0)
}
