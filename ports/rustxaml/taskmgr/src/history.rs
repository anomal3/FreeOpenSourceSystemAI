// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! История по минутам: кто ел процессор и память (по образцу Argus).
//!
//! # Ноль в простое
//!
//! Службы, которая копит историю всё время, нет и не будет (правило 8
//! AGENTS.md): история пишется, **только пока окно Диспетчера открыто** —
//! тем же обновлением раз в секунду, что рисует таблицу, без своего таймера
//! и без своей задачи. Минута, в которую окно было закрыто, просто не
//! записана, и раздел «История» показывает пропуск честно. Стоимость —
//! одна строка в файл раз в минуту.
//!
//! # Файл
//!
//! `/var/lib/taskmgr/history.log` (нет права писать в `/var/lib` —
//! `~/.local/share/taskmgr/history.log`, на живой системе без диска —
//! `/tmp/taskmgr/history.log`), строка на минуту:
//! `<секунды Unix>\t<ЦП, %>\t<память, байт>\t<топ ЦП>\t<топ памяти>`, топ —
//! `имя=значение` через `|`, пять первых. Больше [`LIMIT`] — старшая
//! половина выбрасывается: в 256 КиБ входит около двух суток работы.

use std::collections::BTreeMap;

use crate::model::Monitor;

/// Предел файла истории.
pub const LIMIT: u64 = 256 * 1024;
/// Сколько программ помнит минута.
const TOP: usize = 5;

/// Минута истории.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Minute {
    pub at: u64,
    pub cpu: f64,
    pub mem: u64,
    pub top_cpu: Vec<(String, f64)>,
    pub top_mem: Vec<(String, u64)>,
}

impl Minute {
    pub fn line(&self) -> String {
        let cpu: Vec<String> = self.top_cpu.iter().map(|(n, v)| format!("{}={v:.1}", clean(n))).collect();
        let mem: Vec<String> = self.top_mem.iter().map(|(n, v)| format!("{}={v}", clean(n))).collect();
        format!("{}\t{:.1}\t{}\t{}\t{}", self.at, self.cpu, self.mem, cpu.join("|"), mem.join("|"))
    }

    pub fn parse(line: &str) -> Option<Self> {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 5 {
            return None;
        }
        let pairs = |text: &str| -> Vec<(String, String)> {
            text.split('|')
                .filter_map(|p| p.rsplit_once('='))
                .map(|(n, v)| (n.to_string(), v.to_string()))
                .collect()
        };
        Some(Self {
            at: f[0].parse().ok()?,
            cpu: f[1].parse().ok()?,
            mem: f[2].parse().ok()?,
            top_cpu: pairs(f[3]).into_iter().filter_map(|(n, v)| Some((n, v.parse().ok()?))).collect(),
            top_mem: pairs(f[4]).into_iter().filter_map(|(n, v)| Some((n, v.parse().ok()?))).collect(),
        })
    }
}

fn clean(name: &str) -> String {
    name.chars().map(|c| if matches!(c, '\t' | '\n' | '|' | '=') { '_' } else { c }).collect()
}

/// Копилка текущей минуты и файл.
#[derive(Default)]
pub struct History {
    path: Option<String>,
    /// Длина «минуты», с: 60, стенд укорачивает (`taskmgr --minute 5`).
    pub period: u64,
    minute: u64,
    samples: u32,
    cpu_sum: f64,
    mem_sum: u64,
    by_name_cpu: BTreeMap<String, f64>,
    by_name_mem: BTreeMap<String, u64>,
    pub minutes: Vec<Minute>,
    /// Файл открыт на дописывание, пока открыто окно: одна строка в минуту
    /// без открытия заново (и «Кто держит файл» находит Диспетчер по нему).
    file: Option<std::fs::File>,
}

impl History {
    pub fn open() -> Self {
        let mut me = Self {
            path: None,
            period: 60,
            minute: 0,
            samples: 0,
            cpu_sum: 0.0,
            mem_sum: 0,
            by_name_cpu: BTreeMap::new(),
            by_name_mem: BTreeMap::new(),
            minutes: Vec::new(),
            file: None,
        };
        for path in candidates() {
            if let Ok(text) = std::fs::read_to_string(&path) {
                me.minutes = text.lines().filter_map(Minute::parse).collect();
                me.path = Some(path);
                break;
            }
        }
        me.attach();
        me
    }

    /// Открыть файл на дописывание: известный, иначе первый, где можно.
    fn attach(&mut self) {
        let paths: Vec<String> = match &self.path {
            Some(path) => vec![path.clone()],
            None => candidates(),
        };
        for path in paths {
            if let Some(dir) = path.rsplit_once('/').map(|(d, _)| d) {
                let _ = std::fs::create_dir_all(dir);
            }
            // `O_APPEND` у libc FossAi нет: дописывание — сдвигом в конец перед записью.
            if let Ok(file) = std::fs::OpenOptions::new().create(true).write(true).open(&path) {
                crate::sys::println(&format!("taskmgr: history in {path}"));
                self.file = Some(file);
                self.path = Some(path);
                return;
            }
        }
        crate::sys::println("taskmgr: history is not kept: no place to write");
    }

    /// Ещё один снимок окна. Минута кончилась — строка в файл.
    pub fn sample(&mut self, monitor: &Monitor, unix: u64) -> Option<Minute> {
        if unix == 0 {
            return None;
        }
        let minute = unix / self.period.max(1);
        let mut done = None;
        if minute != self.minute {
            if self.samples > 0 && self.minute != 0 {
                done = Some(self.close());
            }
            self.minute = minute;
        }
        self.samples += 1;
        self.cpu_sum += monitor.cpu_total;
        self.mem_sum += monitor.mem_used();
        for p in &monitor.processes {
            let name = p.label();
            *self.by_name_cpu.entry(name.clone()).or_default() += p.cpu;
            let mem = self.by_name_mem.entry(name).or_default();
            *mem = (*mem).max(p.mem_bytes);
        }
        if let Some(minute) = &done {
            self.store(minute);
        }
        done
    }

    fn close(&mut self) -> Minute {
        let n = f64::from(self.samples.max(1));
        let mut cpu: Vec<(String, f64)> = self.by_name_cpu.iter().map(|(k, v)| (k.clone(), v / n)).filter(|(_, v)| *v >= 0.05).collect();
        cpu.sort_by(|a, b| b.1.total_cmp(&a.1));
        cpu.truncate(TOP);
        let mut mem: Vec<(String, u64)> = self.by_name_mem.iter().map(|(k, v)| (k.clone(), *v)).collect();
        mem.sort_by(|a, b| b.1.cmp(&a.1));
        mem.truncate(TOP);
        let minute = Minute { at: self.minute * self.period.max(1), cpu: self.cpu_sum / n, mem: self.mem_sum / u64::from(self.samples.max(1)), top_cpu: cpu, top_mem: mem };
        self.samples = 0;
        self.cpu_sum = 0.0;
        self.mem_sum = 0;
        self.by_name_cpu.clear();
        self.by_name_mem.clear();
        minute
    }

    /// Дописать минуту; файл больше [`LIMIT`] — выбросить старшую половину.
    fn store(&mut self, minute: &Minute) {
        use std::io::{Seek, Write};
        self.minutes.push(minute.clone());
        let Some(path) = self.path.clone() else { return };
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if size + 200 > LIMIT {
            let keep = self.minutes.len() / 2;
            self.minutes.drain(..self.minutes.len() - keep);
            let text: String = self.minutes.iter().map(|m| m.line() + "\n").collect();
            self.file = None;
            let _ = std::fs::write(&path, text);
            self.attach();
            return;
        }
        if let Some(file) = self.file.as_mut()
            && (file.seek(std::io::SeekFrom::End(0)).is_err() || file.write_all((minute.line() + "\n").as_bytes()).is_err())
        {
            self.file = None;
        }
    }

    pub fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    /// Минуты за последние `hours` часов до `now`.
    pub fn since(&self, now: u64, hours: u64) -> Vec<&Minute> {
        let from = now.saturating_sub(hours * 3600);
        self.minutes.iter().filter(|m| m.at >= from).collect()
    }
}

/// Кто ел больше всех за минуты: имя, средний ЦП по минутам, где он был в
/// топе, наибольшая память, сколько минут в топе.
pub fn leaders(minutes: &[&Minute]) -> Vec<(String, f64, u64, usize)> {
    let mut map: BTreeMap<String, (f64, u64, usize)> = BTreeMap::new();
    for m in minutes {
        for (name, cpu) in &m.top_cpu {
            let e = map.entry(name.clone()).or_default();
            e.0 += cpu;
            e.2 += 1;
        }
        for (name, mem) in &m.top_mem {
            let e = map.entry(name.clone()).or_default();
            e.1 = e.1.max(*mem);
        }
    }
    let total = minutes.len().max(1) as f64;
    let mut out: Vec<(String, f64, u64, usize)> = map.into_iter().map(|(n, (cpu, mem, k))| (n, cpu / total, mem, k)).collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then(b.2.cmp(&a.2)));
    out
}

fn candidates() -> Vec<String> {
    let mut out = vec![String::from("/var/lib/taskmgr/history.log")];
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        out.push(format!("{home}/.local/share/taskmgr/history.log"));
    }
    // Живая система без диска: `/var/lib` в образе только для чтения — история
    // в памяти до перезагрузки.
    out.push(String::from("/tmp/taskmgr/history.log"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minute_round_trip() {
        let m = Minute { at: 1_800_000_000, cpu: 12.5, mem: 1 << 30, top_cpu: vec![("files".into(), 7.5)], top_mem: vec![("obsos".into(), 500 << 20)] };
        assert_eq!(Minute::parse(&m.line()), Some(m));
    }

    #[test]
    fn leaders_average_over_all_minutes() {
        let a = Minute { at: 60, cpu: 10.0, mem: 0, top_cpu: vec![("x".into(), 10.0)], top_mem: vec![("x".into(), 5)] };
        let b = Minute { at: 120, cpu: 0.0, mem: 0, top_cpu: vec![], top_mem: vec![("x".into(), 9)] };
        let l = leaders(&[&a, &b]);
        assert_eq!(l[0], ("x".into(), 5.0, 9, 1));
    }
}
