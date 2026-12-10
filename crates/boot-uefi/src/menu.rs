//! Меню загрузчика: единственное место, где человек может вмешаться до того,
//! как система начнёт работать.
//!
//! # Почему оно здесь, а не в ядре
//!
//! Затем, что ядру может быть уже поздно. Безопасный режим нужен ровно тогда,
//! когда обычная загрузка не доходит до конца, — а всё, что умеет спрашивать в
//! ядре, к этому моменту ещё не поднялось. Клавиатура здесь прошивочная
//! (`Simple Text Input`), та же, которой пользуется установщик: она работает и
//! на машине, где наш USB-стек не завёлся вовсе.
//!
//! # Почему ожидание такое короткое
//!
//! Полсекунды — это полсекунды на **каждой** загрузке до конца времён. Меню,
//! которое стоит секунду и показывается раз в год, — плохая сделка, поэтому
//! ожидание короткое, а попасть в меню можно и клавишей, нажатой заранее:
//! прошивка копит нажатия в буфере, и загрузчик находит их сразу.
//!
//! Обратное свойство не менее важно: машина, на которой никто ничего не
//! нажимает, обязана грузиться ровно как раньше. Стенд именно так и грузится в
//! доброй сотне прогонов, и если бы меню требовало ответа, оно сломало бы их
//! все разом.

use core::time::Duration;

use boot_info::{BOOT_CHECK_DISK, BOOT_ONE_CPU, BOOT_SAFE_MODE, BOOT_VERBOSE};
use uefi::proto::console::text::{Key, ScanCode};
use uefi::{boot, system};

/// Сколько ждать нажатия, прежде чем грузиться обычным порядком.
const WAIT: Duration = Duration::from_millis(500);

/// Шаг опроса клавиатуры.
const POLL: Duration = Duration::from_millis(25);

/// Сколько ждать выбора в открытом меню.
///
/// Здесь ожидание длинное и это правильно: меню открылось потому, что человек
/// об этом попросил, и захлопнуть его через секунду значило бы не показать
/// вовсе. Предел всё же есть — машина, которую попросили показать меню и
/// оставили, обязана в конце концов загрузиться сама.
const CHOICE_WAIT: Duration = Duration::from_secs(60);

/// Что выбрал человек.
#[derive(Clone, Copy, Default)]
pub struct Choice {
    /// Флаги для [`boot_info::BootInfo`].
    pub flags: u64,
    /// Не трогать режим экрана, который выставила прошивка, и показать, какие
    /// режимы она предлагает. Ядру это знать незачем: режим выбирается здесь,
    /// до `ExitBootServices`, поэтому в `boot_flags` пункт не попадает.
    pub keep_display: bool,
}

/// Спросить, как грузиться, в начале работы.
pub fn choose() -> Choice {
    // Нажатие могло случиться и до нашего запуска: прошивка держит его в
    // буфере. Первое же чтение его и достанет — ждать ради этого не нужно.
    if wait_for_key(WAIT).is_none() {
        return Choice::default();
    }
    ask()
}

/// Спросить ещё раз — перед самой точкой невозврата и **не ожидая**.
///
/// Нужно потому, что «нажать заранее» работает не везде одинаково. На x86-64
/// нажатие копит контроллер клавиатуры, и оно доживает до нашего запуска. На
/// машине, где клавиатура приходит по USB, до инициализации её прошивкой
/// нажимать некуда, а инициализация заканчивается позже, чем начинается наше
/// первое ожидание. Второй опрос ловит нажатие, сделанное **пока грузится
/// ядро**, и стоит он ровно одного чтения буфера: обычная загрузка не
/// задерживается ни на миллисекунду.
///
/// Режим экрана к этому моменту уже выбран, поэтому пятый пункт здесь значит
/// просто обычную загрузку.
pub fn choose_late() -> u64 {
    if wait_for_key(Duration::ZERO).is_none() {
        return 0;
    }
    ask().flags
}

/// Подождать любого нажатия — чтобы напечатанное успели прочитать или
/// сфотографировать. Предел тот же, что у меню: машина, которую оставили,
/// обязана загрузиться сама.
pub fn pause() {
    println!("  press any key to boot (or wait {} s)", CHOICE_WAIT.as_secs());
    let _ = wait_for_key(CHOICE_WAIT);
}

/// Сколько ждать выбора слота в режиме восстановления.
const RECOVERY_WAIT: Duration = Duration::from_secs(20);

/// Режим восстановления: оба слота не подтвердились. Показать выбор и вернуть
/// слот; без нажатия — `default` (слот, на который откатились, то есть
/// последний, что работал раньше).
pub fn pick_slot(default: slots::Slot, failed_version: &str) -> slots::Slot {
    println!("");
    println!("---- RECOVERY ---------------------------------------------------");
    println!("  Neither system slot confirmed a successful start.");
    if !failed_version.is_empty() {
        println!("  The update {failed_version} was cancelled; your files are untouched.");
    }
    println!("  A. Start slot A{}", if default == slots::Slot::A { "  (default)" } else { "" });
    println!("  B. Start slot B{}", if default == slots::Slot::B { "  (default)" } else { "" });
    println!("  choose A or B ({} s to the default):", RECOVERY_WAIT.as_secs());
    loop {
        match wait_for_key(RECOVERY_WAIT) {
            None => {
                println!("  no choice made, starting slot {}", default.name());
                return default;
            }
            Some(Key::Printable(character)) => match char::from(character) {
                'a' | 'A' => return slots::Slot::A,
                'b' | 'B' => return slots::Slot::B,
                '\r' | '\n' => return default,
                _ => println!("  press A or B"),
            },
            Some(Key::Special(_)) => return default,
        }
    }
}

/// Показать меню и дождаться выбора.
fn ask() -> Choice {
    loop {
        show();
        let Some(key) = wait_for_key(CHOICE_WAIT) else {
            println!("  no choice made, booting normally");
            return Choice::default();
        };
        match key {
            Key::Printable(character) => match char::from(character) {
                '1' | '\r' | '\n' => return chosen("normal boot", 0),
                '2' => return chosen("safe mode: no desktop, root read-only", BOOT_SAFE_MODE),
                '3' => return chosen("checking the root volume before mounting", BOOT_CHECK_DISK),
                '4' => {
                    return chosen(
                        "safe mode with a disk check",
                        BOOT_SAFE_MODE | BOOT_CHECK_DISK,
                    );
                }
                '5' => {
                    println!("  keeping the firmware's display mode");
                    return Choice { flags: 0, keep_display: true };
                }
                '6' => return chosen("one processor: the others stay asleep", BOOT_ONE_CPU),
                '7' => return chosen("verbose boot: the boot log on the screen", BOOT_VERBOSE),
                _ => println!("  unknown choice, try again"),
            },
            Key::Special(ScanCode::ESCAPE) => return chosen("normal boot", 0),
            Key::Special(_) => println!("  unknown choice, try again"),
        }
    }
}

fn chosen(what: &str, flags: u64) -> Choice {
    println!("  {what}");
    Choice { flags, keep_display: false }
}

fn show() {
    println!("");
    println!("---- boot menu --------------------------------------------------");
    println!("  1. Start FossAi normally            (Enter)");
    println!("  2. Safe mode: no desktop, read-only root");
    println!("  3. Check the root volume, then start");
    println!("  4. Safe mode and check the volume");
    println!("  5. Keep the firmware's display mode (if the screen goes black)");
    println!("  6. Start on one processor (if the boot hangs at \"processors\")");
    println!("  7. Verbose boot: the boot log instead of the logo");
    println!("");
    println!("  choose 1-7:");
}

/// Дождаться нажатия не дольше `limit`.
///
/// Опросом, а не ожиданием события: у `Simple Text Input` событие есть, но
/// ждать его вместе с таймером означает работать с массивом событий прошивки,
/// а выигрыш — доли процента одной загрузки. Опрос раз в двадцать пять
/// миллисекунд человек не отличит от мгновенного.
fn wait_for_key(limit: Duration) -> Option<Key> {
    let mut waited = Duration::ZERO;
    loop {
        let key = system::with_stdin(|stdin| stdin.read_key().ok().flatten());
        if key.is_some() {
            return key;
        }
        if waited >= limit {
            return None;
        }
        boot::stall(POLL);
        waited += POLL;
    }
}
