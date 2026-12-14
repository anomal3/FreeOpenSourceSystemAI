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
//! (свой сервер по имени или по адресу, GitHub проекта), это не выбор
//! человека, а след старого образа — и порядок берётся из эталона. Файл с хоть
//! одним чужим сервером остаётся как есть: его писал человек.
//!
//! Решают одинаково `/bin/sysupdate` и «Параметры» ядра — отсюда общий крейт.

/// GitHub Releases проекта: ассеты последнего выпуска.
pub const GITHUB: &str = "https://github.com/anomal3/FreeOpenSourceSystemAI/releases/latest/download/";

/// Свой сервер обновлений по имени (с 29.11).
pub const OWN_HOST: &str = "game.blueboxproduction.ru";

/// Он же по адресу — старая трёхстрочная запись умолчаний (`server=` без
/// схемы, `port=80`, `path=/freeos/`) до 29.11.
pub const OWN_ADDRESS: &str = "89.125.121.42";

/// Официальный ли это репозиторий: значение строки `server=`.
#[must_use]
pub fn is_official(value: &str) -> bool {
    let value = value.trim();
    let rest = value.strip_prefix("https://").or_else(|| value.strip_prefix("http://"));
    let Some(rest) = rest else {
        // The old entry: a bare host (its port and path are separate lines).
        return value.eq_ignore_ascii_case(OWN_HOST) || value == OWN_ADDRESS;
    };
    let host = rest.split(['/', ':']).next().unwrap_or("");
    if host.eq_ignore_ascii_case(OWN_HOST) || host == OWN_ADDRESS {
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
