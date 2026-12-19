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
