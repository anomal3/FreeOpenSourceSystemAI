//! Чей `update.cfg` лежит в `/etc`: человека или старого образа (14.12).
//!
//! Роман, 14.12: «sysupdate install качает 231 МБ со своего сервера и встаёт на
//! 10–22 %». Теперь основной источник — GitHub Releases, свой сервер — запасной
//! (порядок в эталоне `/usr/share/defaults/etc/update.cfg`). Но правка в `/etc`
//! читается раньше эталона, и машина, у которой там лежит копия **прежних**
//! умолчаний (свой сервер первым, старая запись на адрес `89.125.121.42`),
//! нового порядка так и не увидела бы.
//!
//! Правило: если в `/etc/update.cfg` названы **только** официальные репозитории
//! (свой сервер по имени или по адресу — нынешний или прежний, GitHub проекта),
//! это не выбор человека, а след старого образа — и порядок берётся из эталона.
//! Файл с хоть одним чужим сервером остаётся как есть: его писал человек.
//!
//! 18.12: запасной сервер переехал на `update.fossai.blueboxproduction.ru`.
//! Прежний (`game.blueboxproduction.ru`, он же `89.125.121.42`) остаётся за
//! баг-трекером; копия умолчаний с ним в `/etc` — тоже след старого образа.
//!
//! Решают одинаково `/bin/sysupdate` и «Параметры» ядра — отсюда общий крейт.

/// GitHub Releases проекта: ассеты последнего выпуска.
pub const GITHUB: &str = "https://github.com/anomal3/FreeOpenSourceSystemAI/releases/latest/download/";

/// Свой (запасной) сервер обновлений по имени (с 18.12).
pub const OWN_HOST: &str = "update.fossai.blueboxproduction.ru";

/// Он же по адресу.
pub const OWN_ADDRESS: &str = "141.133.204.65";

/// Прежний свой сервер по имени (29.11–18.12): его называют умолчания образов
/// до 18.12.
pub const OLD_HOST: &str = "game.blueboxproduction.ru";

/// Прежний по адресу — старая трёхстрочная запись умолчаний (`server=` без
/// схемы, `port=80`, `path=/freeos/`) до 29.11.
pub const OLD_ADDRESS: &str = "89.125.121.42";

fn own_host(host: &str) -> bool {
    [OWN_HOST, OLD_HOST].iter().any(|h| host.eq_ignore_ascii_case(h)) || host == OWN_ADDRESS || host == OLD_ADDRESS
}

/// Официальный ли это репозиторий: значение строки `server=`.
#[must_use]
pub fn is_official(value: &str) -> bool {
    let value = value.trim();
    let rest = value.strip_prefix("https://").or_else(|| value.strip_prefix("http://"));
    let Some(rest) = rest else {
        // The old entry: a bare host (its port and path are separate lines).
        return own_host(value);
    };
    let host = rest.split(['/', ':']).next().unwrap_or("");
    if own_host(host) {
        return true;
    }
    value.trim_end_matches('/').eq_ignore_ascii_case(GITHUB.trim_end_matches('/'))
}

/// Хвост адреса «последний выпуск GitHub» и постоянный выпуск программ.
const LATEST: &str = "/releases/latest/download/";
const TOOLS: &str = "/releases/download/tools/";

/// Где у репозитория `base` лежат загружаемые программы (23.12): у GitHub —
/// отдельный постоянный выпуск с тегом `tools` (выпуск системы не выкладывает
/// гигабайты заново), у своего сервера — каталог `tools/`. Адрес отдаётся в
/// `out` двумя кусками подряд. Нет там каталога компонентов или файла —
/// ищут, как раньше, рядом с индексом.
pub fn tools_base(base: &str, out: &mut dyn FnMut(&str)) {
    let trimmed = base.trim().trim_end_matches('/');
    match trimmed.strip_suffix(LATEST.trim_end_matches('/')) {
        Some(project) => {
            out(project);
            out(TOOLS);
        }
        None => {
            out(trimmed);
            out("/tools/");
        }
    }
}

/// Итоги последнего опроса серверов (21.12): `sysupdate` пишет строку на
/// сервер после `check`, `install`, каталога драйверов и компонентов, а
/// «Параметры › Обновление системы» показывают по ним «GitHub — доступен»
/// вместо адресов. Поля через табуляцию: `server=<адрес>`, `state=ok|fail`,
/// `ms=<время ответа>`, `at=<время Unix>`, `version=<что предложил>`,
/// `chosen=1` (последнее обновление взято отсюда), `note=<причина отказа>`.
pub const STATUS_FILE: &str = "/var/lib/osupdate/servers.status";

/// Каталог [`STATUS_FILE`].
pub const STATUS_DIR: &str = "/var/lib/osupdate";

/// Кто это — для человека, без адреса (21.12, Роман: «для чего в
/// параметрах ссылки? в GitHub всё есть»).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Label<'a> {
    /// GitHub Releases проекта.
    GitHub,
    /// Своё зеркало по HTTPS (или без схемы).
    Mirror,
    /// Своё зеркало по обычному HTTP — запасной путь для машины без часов.
    MirrorPlain,
    /// Прежний свой сервер (`game.*`, `89.125.121.42`).
    Old,
    /// Чужой сервер: имя узла (с портом, если он назван), без схемы и пути.
    Other(&'a str),
}

/// Имя узла строки `server=`: без схемы, порта и пути.
#[must_use]
pub fn host(value: &str) -> &str {
    let value = value.trim();
    let rest = value.strip_prefix("https://").or_else(|| value.strip_prefix("http://")).unwrap_or(value);
    rest.split(['/', ':']).next().unwrap_or("")
}

/// Как назвать сервер строки `server=` человеку.
#[must_use]
pub fn label(value: &str) -> Label<'_> {
    let value = value.trim();
    let name = host(value);
    if value.trim_end_matches('/').eq_ignore_ascii_case(GITHUB.trim_end_matches('/')) || name.eq_ignore_ascii_case("github.com") {
        return Label::GitHub;
    }
    if name.eq_ignore_ascii_case(OWN_HOST) || name == OWN_ADDRESS {
        return if value.starts_with("http://") { Label::MirrorPlain } else { Label::Mirror };
    }
    if name.eq_ignore_ascii_case(OLD_HOST) || name == OLD_ADDRESS {
        return Label::Old;
    }
    let rest = value.strip_prefix("https://").or_else(|| value.strip_prefix("http://")).unwrap_or(value);
    Label::Other(rest.split('/').next().unwrap_or(""))
}

/// Один ли это сервер: строка `server=` и адрес из [`STATUS_FILE`]
/// (`sysupdate` дописывает косую черту, старая запись без схемы становится
/// `http://узел/путь/`).
#[must_use]
pub fn same(config: &str, status: &str) -> bool {
    let config = config.trim();
    let status = status.trim();
    if config.starts_with("http://") || config.starts_with("https://") {
        config.trim_end_matches('/').eq_ignore_ascii_case(status.trim_end_matches('/'))
    } else {
        status.starts_with("http://") && host(status).eq_ignore_ascii_case(config)
    }
}

/// Файл настроек — копия умолчаний какого-то образа: строки `server=` есть, и
/// все они официальные. Тогда верен порядок эталона нового образа.
#[must_use]
pub fn is_stock(text: &str) -> bool {
    let mut any = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() == "server" {
            if !is_official(value) {
                return false;
            }
            any = true;
        }
    }
    any
}

#[cfg(test)]
mod label_tests {
    use super::{GITHUB, Label, label, same, tools_base};

    #[test]
    fn tools_live_next_to_every_repository() {
        let at = |base: &str| {
            let mut text = alloc::string::String::new();
            tools_base(base, &mut |part| text.push_str(part));
            text
        };
        assert_eq!(at(GITHUB), "https://github.com/anomal3/FreeOpenSourceSystemAI/releases/download/tools/");
        assert_eq!(at("https://update.fossai.blueboxproduction.ru/freeos/"), "https://update.fossai.blueboxproduction.ru/freeos/tools/");
        assert_eq!(at("http://10.0.2.2:27001/"), "http://10.0.2.2:27001/tools/");
        assert_eq!(label(&at(GITHUB)), Label::GitHub);
    }

    #[test]
    fn names_of_the_stock_servers() {
        assert_eq!(label(GITHUB), Label::GitHub);
        assert_eq!(label("https://update.fossai.blueboxproduction.ru/freeos/"), Label::Mirror);
        assert_eq!(label("http://update.fossai.blueboxproduction.ru/freeos/"), Label::MirrorPlain);
        assert_eq!(label("89.125.121.42"), Label::Old);
        assert_eq!(label("http://10.0.2.2:8080/freeos/"), Label::Other("10.0.2.2:8080"));
        assert_eq!(label("10.0.2.2"), Label::Other("10.0.2.2"));
    }

    #[test]
    fn a_status_line_finds_its_config_line() {
        assert!(same("https://update.fossai.blueboxproduction.ru/freeos", "https://update.fossai.blueboxproduction.ru/freeos/"));
        assert!(same("89.125.121.42", "http://89.125.121.42/freeos/"));
        assert!(!same("https://update.fossai.blueboxproduction.ru/freeos/", "http://update.fossai.blueboxproduction.ru/freeos/"));
    }
}
