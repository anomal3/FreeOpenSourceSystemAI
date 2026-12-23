//! Загружаемые программы (до 23.12 «сетевые компоненты», 21.12): Proton, Chromium, OBS и VLC больше не едут
//! в ISO — их скачивает установленная система.
//!
//! Что качать, лежит в `/etc/components.cfg` (`want=proton obs`): его пишет
//! установщик для отмеченных «из интернета» и правит страница «Параметры ›
//! Приложения › Загружаемые программы». Качает и ставит программа
//! `/bin/sysupdate components` (подписанный каталог `components` репозитория,
//! докачка, разжатие `fzc`, `pkg install`); ход она пишет в
//! `/var/lib/components/status`, который читает страница.
//!
//! Здесь — только когда её запускать: после первой настройки (вместе с
//! программами с носителя, `oobe::start_packages`), на каждой загрузке
//! установленной системы, пока в `want=` есть неустановленное, и по кнопке
//! «Скачать»/«Повторить». Одна служба за раз: задача запоминается.
//! Оболочка: `ui components [status|start|refresh|add <id>|remove <id>|set <id>...]`.
//!
//! Несвободный компонент (21.12, `broadcom-wl`): пакет - наша открытая
//! обвязка, а закрытую часть Broadcom служба скачивает на этой машине, только
//! если человек принял лицензию Broadcom: `ui components accept <id>` пишет
//! `accept=` (и `want=`) и, как `devmode on`, всегда спрашивает человека
//! окном UAC ([`needs_consent`], `user/syscall.rs`).

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::kprintln;
use crate::sync::SpinLock;

/// Файл в `/etc` (через `crate::config`).
const CONFIG: &str = "components.cfg";

/// Ход работы службы.
const STATUS: &str = "/var/lib/components/status";

/// Компонент, о котором система знает заранее (до первого ответа каталога).
pub struct Known {
    pub id: &'static str,
    pub title: &'static str,
    pub about: &'static str,
    /// Примерно столько качать, МБ (сжатый файл выпуска 0.9.1292).
    pub mib: u64,
    /// Драйвер, а не программа (23.12, `kind=driver` каталога): предлагается
    /// только на машине с картой, которую он ведёт ([`offered`]); ставят его
    /// из Диспетчера устройств.
    pub driver: bool,
}

/// Что показывать на странице «Загружаемые программы» (23.12): программы -
/// всегда, драйвер - если в машине есть его карта или он уже стоит.
pub fn offered() -> impl Iterator<Item = &'static Known> {
    KNOWN.iter().filter(|known| !known.driver || installed(known.id) || driver_fits(known.id))
}

/// Есть ли в машине карта, которую ведёт драйвер `id`.
fn driver_fits(id: &str) -> bool {
    id == "broadcom-wl"
        && crate::devices::report().lines().filter(|line| line.starts_with("pci\t")).any(|line| {
            let mut fields = line.split('\t').skip(2);
            let id = fields.next().and_then(devnames::parse_id);
            let subsystem = fields.nth(5).and_then(devnames::parse_id);
            id.is_some_and(|(vendor, device)| devnames::support::wl_runs(vendor, device, subsystem))
        })
}

/// Тяжёлые пакеты, ушедшие из ISO (порядок страницы).
pub const KNOWN: [Known; 12] = [
    Known { id: "proton", title: "Proton", about: "Игры и программы Windows (Wine внутри Proton)", mib: 581, driver: false },
    Known { id: "chromium", title: "Chromium", about: "Браузер Chromium из Debian", mib: 152, driver: false },
    Known { id: "obs", title: "OBS Studio", about: "Запись экрана и трансляции", mib: 245, driver: false },
    Known { id: "vlc", title: "VLC", about: "Проигрыватель видео и музыки", mib: 92, driver: false },
    // 23.12: on the ISO, but a person who removed one had no way back.
    Known { id: "obsos", title: "OBSOS", about: "Браузер FossAi на движке Servo", mib: 39, driver: false },
    Known { id: "wordcraft", title: "WordCraft", about: "Документы: .docx, .odt, .rtf", mib: 43, driver: false },
    Known { id: "gridcraft", title: "GridCraft", about: "Таблицы: .xlsx, .ods, .csv", mib: 13, driver: false },
    Known { id: "pdfcraft", title: "PdfCraft", about: "Просмотр и правка PDF", mib: 37, driver: false },
    Known { id: "mailcraft", title: "MailCraft", about: "Почта (пока на английском)", mib: 19, driver: false },
    // 21.12: the DDK - build, run and test a driver of Linux on this machine.
    Known { id: "ddk", title: "Набор для драйверов (DDK)", about: "Драйверы Linux на C: сборка, проверка и отправка разработчикам", mib: 86, driver: false },
    // 21.12, DDK stage 2: rustc and cargo for drivers in Rust (needs ddk).
    Known { id: "ddk-rust", title: "Rust для драйверов (DDK)", about: "Драйверы на Rust: rustc и cargo в системе, крейт fossai-driver (нужен DDK)", mib: 170, driver: false },
    // 21.12: non-free - Broadcom's closed part is fetched by this machine
    // from Broadcom after the person accepts its licence.
    Known {
        id: "broadcom-wl",
        title: "Broadcom wl (несвободный)",
        about: "Несвободный драйвер Wi-Fi Broadcom (BCM43142, BCM4352, BCM4360, b43-карты); закрытую часть машина скачает с сайта Broadcom после вашего согласия",
        mib: 8,
        driver: true,
    },
];

/// Задача службы, пока она идёт.
static TASK: SpinLock<Option<crate::sched::TaskId>> = SpinLock::new(None);

/// Годится ли строка именем компонента (как у `osupdate::components`).
fn valid(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && !id.starts_with('-') && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Что качать: `want=` из `/etc/components.cfg`.
#[must_use]
pub fn wanted() -> Vec<String> {
    let text = crate::config::text(CONFIG, 8192);
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        if let Some(list) = line.trim().strip_prefix("want=") {
            // 21.12: `wine` - теперь `proton` (`osupdate::components::current_id`).
            for id in list.split([' ', ',']).filter(|id| valid(id)).map(osupdate::components::current_id) {
                if !out.iter().any(|have| have == id) {
                    out.push(id.to_string());
                }
            }
        }
    }
    out
}

fn store(list: &[String]) -> Result<(), String> {
    let mut text = crate::config::text(CONFIG, 8192);
    if text.is_empty() {
        text = String::from(
            "# Network components: downloaded and installed in the background by\n\
             # `sysupdate components` from the repositories of /etc/update.cfg.\n",
        );
    }
    let text = crate::config::replace_key(&text, "want", &list.join(" "));
    crate::config::write(CONFIG, &text).map_err(|err| format!("{err:?}"))
}

/// Добавить компонент в `want=` (и запустить службу).
pub fn add(id: &str) -> Result<(), String> {
    if !valid(id) {
        return Err(format!("'{id}' - не имя компонента"));
    }
    let mut list = wanted();
    if !list.iter().any(|have| have == id) {
        list.push(id.to_string());
        store(&list)?;
        kprintln!("  components  : '{id}' added to /etc/components.cfg");
    }
    start("asked").map(|_| ())
}

/// Принятые человеком лицензии несвободных компонентов: `accept=` (21.12).
#[must_use]
pub fn accepted() -> Vec<String> {
    let text = crate::config::text(CONFIG, 8192);
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        if let Some(list) = line.trim().strip_prefix("accept=") {
            out.extend(list.split([' ', ',']).filter(|id| valid(id)).map(ToString::to_string));
        }
    }
    out
}

/// Человек принял лицензию несвободного компонента `id` (окно UAC уже было):
/// `accept=` и `want=`, служба запускается.
pub fn accept(id: &str) -> Result<(), String> {
    if !valid(id) {
        return Err(format!("'{id}' - не имя компонента"));
    }
    let mut list = accepted();
    if !list.iter().any(|have| have == id) {
        list.push(id.to_string());
        let mut text = crate::config::text(CONFIG, 8192);
        if text.is_empty() {
            text = String::from("# Network components (sysupdate components).\n");
        }
        let text = crate::config::replace_key(&text, "accept", &list.join(" "));
        crate::config::write(CONFIG, &text).map_err(|err| format!("{err:?}"))?;
        kprintln!("  components  : the licence of '{id}' accepted (/etc/components.cfg accept=)");
    }
    add(id)
}

/// Команда, которую из программы исполняют только после окна UAC: принять
/// лицензию несвободного компонента (21.12).
#[must_use]
pub fn needs_consent(command: &str) -> bool {
    let mut words = command.split_whitespace();
    words.next() == Some("ui") && words.next() == Some("components") && words.next() == Some("accept")
}

/// Убрать компонент из `want=`; стоящий пакет снимает `pkg remove`.
pub fn remove(id: &str) -> Result<(), String> {
    let package = state(id).map_or_else(|| id.to_string(), |s| s.package);
    if installed(&package) && !crate::user::pkguse::users(&package).is_empty() {
        return Err(format!("Сначала закройте «{}»: программа сейчас работает", crate::user::pkguse::caption(&package)));
    }
    let list: Vec<String> = wanted().into_iter().filter(|have| have != id).collect();
    store(&list)?;
    kprintln!("  components  : '{id}' removed from /etc/components.cfg");
    // 21.12: the closed part a non-free component fetched (`to=` of its
    // fetch.cfg, only under /var/lib) goes with it.
    if let Some(Ok((bytes, _))) = crate::fs::read(&format!("/opt/{package}/fetch.cfg"), 16384) {
        let text = String::from_utf8_lossy(&bytes).into_owned();
        for to in text.lines().filter_map(|line| line.trim().strip_prefix("to=")) {
            if to.starts_with("/var/lib/") && !to.contains("..") && matches!(crate::fs::remove_as(crate::vfs::perm::Credentials::ROOT, to), Some(Ok(()))) {
                kprintln!("  components  : removed {to}");
            }
        }
    }
    if installed(&package) {
        let line = format!("/bin/pkg remove --notify {package}");
        crate::user::spawn(&line, crate::vfs::perm::Credentials::ROOT).map_err(|err| format!("{err:?}"))?;
        kprintln!("  components  : started '{line}'");
    }
    Ok(())
}

/// Стоит ли пакет (`/var/lib/pkg/<имя>.pkg`).
#[must_use]
pub fn installed(package: &str) -> bool {
    valid(package) && matches!(crate::fs::read(&format!("/var/lib/pkg/{package}.pkg"), 1), Some(Ok(_)))
}

/// Строка файла состояния службы.
#[derive(Clone, Default)]
pub struct State {
    pub id: String,
    /// `queued`, `network`, `downloading`, `unpacking`, `waiting`,
    /// `installing`, `installed`, `retry`, `failed`.
    pub state: String,
    pub done: u64,
    pub total: u64,
    pub title: String,
    pub package: String,
    pub version: String,
    pub note: String,
}

/// Всё, что служба написала в последний раз.
#[must_use]
pub fn states() -> Vec<State> {
    let Some(Ok((bytes, _))) = crate::fs::read(STATUS, 16384) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&bytes).into_owned();
    text.lines()
        .filter_map(|line| {
            let mut out = State::default();
            for field in line.split('\t') {
                let Some((key, value)) = field.split_once('=') else { continue };
                match key {
                    "id" => out.id = value.to_string(),
                    "state" => out.state = value.to_string(),
                    "done" => out.done = value.parse().unwrap_or(0),
                    "total" => out.total = value.parse().unwrap_or(0),
                    "title" => out.title = value.to_string(),
                    "package" => out.package = value.to_string(),
                    "version" => out.version = value.to_string(),
                    "note" => out.note = value.to_string(),
                    _ => {}
                }
            }
            (!out.id.is_empty()).then_some(out)
        })
        .collect()
}

/// Состояние одного компонента.
#[must_use]
pub fn state(id: &str) -> Option<State> {
    states().into_iter().find(|s| s.id == id)
}

/// Идёт ли служба.
#[must_use]
pub fn running() -> bool {
    let mut task = TASK.lock();
    if let Some(id) = *task {
        if matches!(crate::sched::lookup(id), Some((_, s)) if s != crate::sched::TaskState::Finished) {
            return true;
        }
        *task = None;
    }
    false
}

/// Запустить службу, если есть что ставить и она ещё не идёт.
/// `Ok(true)` — запущена сейчас.
pub fn start(why: &str) -> Result<bool, String> {
    if wanted().is_empty() {
        return Ok(false);
    }
    if running() {
        return Ok(false);
    }
    let line = "/bin/sysupdate components";
    let id = crate::user::spawn_with(line, crate::vfs::perm::Credentials::ROOT, true).map_err(|err| format!("{err:?}"))?;
    *TASK.lock() = Some(id);
    kprintln!("  components  : '{line}' started as {id} ({why})");
    Ok(true)
}

/// На загрузке установленной системы и после первой настройки: есть
/// неустановленное — служба. Стенд (`\FREEOS\CONSOLE`) запускает её сам.
pub fn resume(boot_flags: u64) {
    if boot_flags & boot_info::BOOT_CONSOLE != 0 || mini_ui::theme::is_mobile() || !crate::user::signin::oobe_done() {
        return;
    }
    NEXT_DAILY.store(crate::time::uptime_ms() + DAILY_LOOK_MS, core::sync::atomic::Ordering::Relaxed);
    // 23.12: the oversized system slots of an old installation, too.
    crate::diskmgr::auto_begin();
    let pending = wanted().into_iter().any(|id| {
        let package = state(&id).map_or_else(|| id.clone(), |s| if s.package.is_empty() { id.clone() } else { s.package });
        !installed(&package)
    });
    // Обновить стоящее - первым (23.12): компонент, которого нет в каталоге,
    // ждал бы вечно, и OBSOS с Craft не обновились бы никогда.
    if matches!(refresh("boot", pending), Ok(true)) {
        return;
    }
    if pending {
        if let Err(err) = start("boot") {
            kprintln!("  components  : not started: {err}");
        }
    }
}

/// Систему обновили (23.12): пакеты-драйверы, OBSOS, Craft и загружаемые
/// программы лежат на разделе состояния, образ их не несёт - `sysupdate
/// refresh` приводит стоящие к этому выпуску. Раз на версию системы: отметку
/// `/var/lib/components/refreshed` пишет сама программа, когда всё получилось.
/// `pending` - потом докачать и выбранное (`want=`).
///
/// С 23.12 ещё и раз в сутки ([`daily`]): программы выходят и без выпуска
/// системы. Отметка та же, её возраст - время изменения файла.
pub fn refresh(why: &str, pending: bool) -> Result<bool, String> {
    let text = |path: &str| crate::fs::read(path, 4096).and_then(Result::ok).map_or(String::new(), |(bytes, _)| String::from_utf8_lossy(&bytes).into_owned());
    let done = text("/var/lib/components/refreshed");
    let system = text("/os-release").lines().find_map(|line| line.trim().strip_prefix("version=").map(|version| version.trim().to_string())).unwrap_or_default();
    if why == "boot" && (system.is_empty() || (done.trim() == system && !stale())) {
        return Ok(false);
    }
    if running() {
        return Err(String::from("служба загрузки занята"));
    }
    let line = if pending { "/bin/sysupdate refresh --components" } else { "/bin/sysupdate refresh" };
    let id = crate::user::spawn_with(line, crate::vfs::perm::Credentials::ROOT, true).map_err(|err| format!("{err:?}"))?;
    *TASK.lock() = Some(id);
    kprintln!("  components  : '{line}' started as {id} ({why})");
    Ok(true)
}

/// Сутки прошли с последней удачной проверки (или её не было).
fn stale() -> bool {
    match crate::fs::resolve_as(crate::vfs::perm::Credentials::ROOT, "/var/lib/components/refreshed", crate::vfs::perm::Access::NONE) {
        Some(Ok(node)) => crate::time::now_unix_u32().abs_diff(node.times().mtime) >= 24 * 3600,
        _ => true,
    }
}

/// Когда [`daily`] смотрит снова (мс работы системы); `u64::MAX` - никогда:
/// живая система, стенд, не пройдена первая настройка.
static NEXT_DAILY: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(u64::MAX);
/// Как часто смотреть, не прошли ли сутки: чтение одной отметки на диске.
const DAILY_LOOK_MS: u64 = 60 * 60 * 1000;

/// Раз в сутки, если машину не выключают: новые версии стоящих программ и
/// уведомление о новой системе. Стол зовёт на каждом обороте, до срока это
/// одно сравнение; `sysupdate` живёт несколько секунд.
pub fn daily() {
    use core::sync::atomic::Ordering;
    let now = crate::time::uptime_ms();
    if now < NEXT_DAILY.load(Ordering::Relaxed) {
        return;
    }
    NEXT_DAILY.store(now + DAILY_LOOK_MS, Ordering::Relaxed);
    if !stale() {
        return;
    }
    if let Ok(true) = refresh("daily", false) {
        // Не вышло или ждёт обновления системы - не чаще четырёх раз в сутки.
        NEXT_DAILY.store(now + 6 * DAILY_LOOK_MS, Ordering::Relaxed);
    }
}

/// Строка для человека: что с компонентом сейчас.
#[must_use]
pub fn describe(state: &State) -> String {
    let mib = |bytes: u64| bytes / (1024 * 1024);
    let percent = if state.total == 0 { 0 } else { state.done.min(state.total) * 100 / state.total };
    match state.state.as_str() {
        "installed" => {
            if state.version.is_empty() { String::from("Установлен") } else { format!("Установлен · версия {}", state.version) }
        }
        "downloading" => format!("Скачивается: {percent} % ({} из {} МБ)", mib(state.done), mib(state.total)),
        "unpacking" => format!("Распаковывается: {percent} %"),
        "waiting" => String::from("Ждёт установки программ с носителя"),
        "installing" => String::from("Устанавливается…"),
        "network" => String::from("Ждёт подключения к сети"),
        "queued" => String::from("В очереди"),
        "retry" => format!("Не удалось: {} · повтор позже", state.note),
        "failed" => format!("Ошибка: {}", state.note),
        other => String::from(other),
    }
}

/// `ui components [start|add <id>|remove <id>|status]`.
pub fn command(words: &str) -> Result<String, String> {
    let words: Vec<&str> = words.split_whitespace().collect();
    match words.as_slice() {
        [] | ["status"] => {
            let mut out = format!("want={} running={}", wanted().join(","), running());
            for s in states() {
                out.push_str(&format!("; {} {} {}/{}", s.id, s.state, s.done, s.total));
            }
            Ok(out)
        }
        ["start"] => start("shell").map(|started| String::from(if started { "started" } else { "nothing to start or running" })),
        // The harness: what `daily` does when its hour comes.
        ["daily"] => {
            NEXT_DAILY.store(0, core::sync::atomic::Ordering::Relaxed);
            Ok(format!("daily check now, stale={}", stale()))
        }
        ["refresh"] => refresh("shell", false).map(|started| String::from(if started { "started" } else { "not started" })),
        ["add", id] => add(id).map(|()| format!("{id} added")),
        ["accept", id] => accept(id).map(|()| format!("{id} accepted")),
        // The whole list at once (the harness: `ui components set demo`).
        ["set", ids @ ..] => {
            if let Some(bad) = ids.iter().find(|id| !valid(id)) {
                return Err(format!("'{bad}' - не имя компонента"));
            }
            let list: Vec<String> = ids.iter().map(|id| (*id).to_string()).collect();
            store(&list)?;
            kprintln!("  components  : want={} written to /etc/components.cfg", list.join(" "));
            start("shell").map(|started| format!("want={} ({})", list.join(" "), if started { "started" } else { "not started" }))
        }
        ["remove", id] => remove(id).map(|()| format!("{id} removed")),
        _ => Err(String::from("usage: ui components [status|start|refresh|add <id>|accept <id>|remove <id>|set <id>...]")),
    }
}
