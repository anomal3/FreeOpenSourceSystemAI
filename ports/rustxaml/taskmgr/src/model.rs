// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! Данные Диспетчера задач без окна: задачи из `SYS_TASKS`, процессы,
//! родители и окна из `SYS_PROCINFO`, доли процессора и скорости разностью
//! двух снимков, загрузка каждого ядра (по его задаче `idle`).
//!
//! Задача ядра FossAi — это поток: потоки одной программы делят процесс.
//! Процесс здесь — номер его первой задачи (`SYS_PROCINFO` «процесс»), у
//! программы Linux — её `pid`.

use std::collections::BTreeMap;

use crate::sys;

/// Род процесса — столбец «Тип» и пометка в подробностях.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Flavor {
    /// Родная программа FossAi.
    Native,
    /// Программа Linux через слой Linux.
    Linux,
    /// Программа Windows в Proton (Wine внутри слоя Linux).
    Proton,
    /// Задача ядра.
    Kernel,
}

impl Flavor {
    pub fn title(self) -> &'static str {
        match self {
            Flavor::Native => "Родная",
            Flavor::Linux => "Слой Linux",
            Flavor::Proton => "Proton",
            Flavor::Kernel => "Ядро",
        }
    }
}

/// Одна задача из `SYS_TASKS`.
#[derive(Clone, Debug, Default)]
pub struct Task {
    pub id: u32,
    pub name: String,
    pub state: String,
    pub cpu_ms: u64,
    /// `program`, `service`, `kernel`.
    pub kind: String,
    pub uid: Option<u32>,
    pub path: String,
    pub pages: Option<u64>,
    pub disk_bytes: u64,
    pub net_bytes: u64,
    pub nice: i32,
    pub policy: u32,
}

impl Task {
    /// `id\tимя\tсостояние\tмс\tрод\tuid\tпуть\tпереключения\tстраницы\tдиск\tсеть\tnice\tpolicy`.
    pub fn parse(line: &str) -> Option<Self> {
        let mut f = line.split('\t');
        let id = f.next()?.parse().ok()?;
        let name = f.next()?.to_string();
        let state = f.next()?.to_string();
        let cpu_ms = f.next()?.parse().ok()?;
        let kind = f.next()?.to_string();
        let uid = f.next()?.parse().ok();
        let path = f.next().unwrap_or("").to_string();
        let _switches = f.next();
        let pages = f.next().and_then(|t| t.parse().ok());
        let disk_bytes = f.next().and_then(|t| t.parse().ok()).unwrap_or(0);
        let net_bytes = f.next().and_then(|t| t.parse().ok()).unwrap_or(0);
        let nice = f.next().and_then(|t| t.parse().ok()).unwrap_or(0);
        let policy = f.next().and_then(|t| t.parse().ok()).unwrap_or(0);
        Some(Self { id, name, state, cpu_ms, kind, uid, path, pages, disk_bytes, net_bytes, nice, policy })
    }

    pub fn is_idle(&self) -> bool {
        self.kind == "kernel" && self.name.starts_with("idle")
    }
}

/// Строка `PROCINFO_LIST`.
#[derive(Clone, Debug, Default)]
struct Link {
    process: u32,
    parent: u32,
    linux: bool,
    window: Option<(String, bool)>,
}

/// Процесс: потоки одной программы вместе (или одна задача ядра).
#[derive(Clone, Debug)]
pub struct Process {
    pub pid: u32,
    pub name: String,
    pub path: String,
    pub service: bool,
    pub flavor: Flavor,
    pub uid: Option<u32>,
    pub threads: Vec<u32>,
    /// Процесс-родитель; `0` — нет (или родитель — задача ядра).
    pub parent: u32,
    /// Окно: заголовок и «Не отвечает».
    pub window: Option<(String, bool)>,
    pub state: String,
    pub cpu_ms: u64,
    pub mem_bytes: u64,
    pub disk_bytes: u64,
    pub net_bytes: u64,
    pub nice: i32,
    pub policy: u32,
    /// Доля процессора за последний промежуток, 0..100 (все ядра — 100).
    pub cpu: f64,
    pub disk_rate: u64,
    pub net_rate: u64,
}

impl Process {
    pub fn hung(&self) -> bool {
        self.window.as_ref().is_some_and(|(_, hung)| *hung)
    }

    /// Подпись: у программы — имя файла, у окна — его заголовок рядом.
    pub fn label(&self) -> String {
        if self.flavor == Flavor::Kernel {
            return self.name.clone();
        }
        let file = self.path.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or(&self.name);
        file.to_string()
    }
}

/// Сокет стека: строка `PROCINFO_SOCKETS`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Socket {
    pub tcp: bool,
    pub index: usize,
    pub owner: u32,
    pub state: String,
    pub port: u16,
    pub remote: String,
    pub remote_port: u16,
    pub send: u64,
    pub recv: u64,
}

/// Снимок системы и всё, что из него посчитано.
/// Задача между двумя снимками: номер и порядковый среди задач с тем же номером.
///
/// Холостые задачи всех процессоров приходят из `SYS_TASKS` с одним номером 0 -
/// по строке на процессор, в порядке процессоров. Пока прошлый снимок искался
/// по одному номеру, разность каждого ядра считалась от последней холостой
/// задачи: ядро, простоявшее с загрузки меньше всех (обычно ЦП 0 - он грузил
/// систему), всегда выходило занятым на 100 %, остальные - на 0 %, а общая
/// загрузка - ровно 1/N (23.12, 0.9.1384 на KVM: «ЦП 0 - 100 %, всего 25 %»).
type Key = (u32, u32);

fn keys(tasks: &[Task]) -> Vec<Key> {
    let mut seen: BTreeMap<u32, u32> = BTreeMap::new();
    tasks
        .iter()
        .map(|t| {
            let n = seen.entry(t.id).or_insert(0);
            let key = (t.id, *n);
            *n += 1;
            key
        })
        .collect()
}

/// Занятость каждого ядра за `elapsed` мс: 100 - доля его задачи `idle`.
fn core_busy(tasks: &[Task], keys: &[Key], before: &BTreeMap<Key, (u64, u64, u64)>, elapsed: u64) -> Vec<f64> {
    tasks
        .iter()
        .zip(keys)
        .filter(|(t, _)| t.is_idle())
        .map(|(t, key)| match before.get(key) {
            Some((was, _, _)) if elapsed > 0 => {
                (100.0 - t.cpu_ms.saturating_sub(*was) as f64 * 100.0 / elapsed as f64).clamp(0.0, 100.0)
            }
            _ => 0.0,
        })
        .collect()
}

#[derive(Default)]
pub struct Monitor {
    pub tasks: Vec<Task>,
    pub processes: Vec<Process>,
    /// Задача -> процесс.
    pub owner: BTreeMap<u32, u32>,
    pub cpus: usize,
    /// Загрузка каждого ядра, 0..100 (по задаче `idle<N>`).
    pub per_cpu: Vec<f64>,
    /// Общая загрузка, 0..100.
    pub cpu_total: f64,
    pub disk_rate: u64,
    pub net_rate: u64,
    pub info: user_abi::SysInfo,
    pub mem: user_abi::MemInfo,
    /// Ядро знает `SYS_PROCINFO` (новое ядро).
    pub procinfo: bool,
    before: BTreeMap<Key, (u64, u64, u64)>,
    before_at: u64,
}

impl Monitor {
    pub fn new() -> Self {
        Self { cpus: 1, ..Self::default() }
    }

    pub fn mem_used(&self) -> u64 {
        self.info.frames_total.saturating_sub(self.info.frames_free)
    }

    pub fn process(&self, pid: u32) -> Option<&Process> {
        self.processes.iter().find(|p| p.pid == pid)
    }

    /// Новый снимок: задачи, процессы, разности.
    pub fn refresh(&mut self) {
        let now = sys::uptime_ms();
        let tasks: Vec<Task> =
            sys::tasks_text().lines().filter_map(Task::parse).filter(|t| t.state != "finished").collect();
        let elapsed = now.saturating_sub(self.before_at);
        let first = self.before_at == 0 || elapsed == 0;
        let idle: Vec<&Task> = tasks.iter().filter(|t| t.is_idle()).collect();
        self.cpus = idle.len().max(1);
        let keys = keys(&tasks);

        // Доля задачи — мс на процессоре за промежуток на промежуток.
        let share = |key: &Key, ms: u64, before: &BTreeMap<Key, (u64, u64, u64)>| -> f64 {
            match before.get(key) {
                Some((was, _, _)) if !first => (ms.saturating_sub(*was) as f64 * 100.0 / elapsed as f64).min(100.0),
                _ => 0.0,
            }
        };
        // Ядра — по своим задачам `idle`: занятость = 100 - простой.
        self.per_cpu = if first { vec![0.0; idle.len()] } else { core_busy(&tasks, &keys, &self.before, elapsed) };
        self.cpu_total =
            if self.per_cpu.is_empty() { 0.0 } else { self.per_cpu.iter().sum::<f64>() / self.per_cpu.len() as f64 };

        // Процессы и окна — у нового ядра.
        let mut links: BTreeMap<u32, Link> = BTreeMap::new();
        match sys::procinfo(user_abi::PROCINFO_LIST, 0) {
            Ok(text) => {
                self.procinfo = true;
                for line in text.lines() {
                    let f: Vec<&str> = line.split('\t').collect();
                    if f.len() < 5 {
                        continue;
                    }
                    let (Ok(task), Ok(process), Ok(parent)) = (f[0].parse(), f[1].parse(), f[2].parse()) else {
                        continue;
                    };
                    let window = match f[4] {
                        "w" => Some((f.get(5).copied().unwrap_or("").to_string(), false)),
                        "h" => Some((f.get(5).copied().unwrap_or("").to_string(), true)),
                        _ => None,
                    };
                    links.insert(task, Link { process, parent, linux: f[3] == "linux", window });
                }
            }
            Err(_) => self.procinfo = false,
        }

        let mut owner = BTreeMap::new();
        let mut order: Vec<u32> = Vec::new();
        let mut by_pid: BTreeMap<u32, Process> = BTreeMap::new();
        let (mut disk_sum, mut net_sum) = (0u64, 0u64);
        for (task, key) in tasks.iter().zip(&keys) {
            if task.is_idle() {
                continue;
            }
            let link = links.get(&task.id);
            let pid = link.map_or(task.id, |l| if l.process != 0 { l.process } else { task.id });
            owner.insert(task.id, pid);
            let cpu = share(key, task.cpu_ms, &self.before);
            let (disk_rate, net_rate) = match self.before.get(key) {
                Some((_, disk, net)) if !first => (
                    task.disk_bytes.saturating_sub(*disk) * 1000 / elapsed,
                    task.net_bytes.saturating_sub(*net) * 1000 / elapsed,
                ),
                _ => (0, 0),
            };
            disk_sum += disk_rate;
            net_sum += net_rate;
            let entry = by_pid.entry(pid).or_insert_with(|| {
                order.push(pid);
                let flavor = if task.kind == "kernel" {
                    Flavor::Kernel
                } else if link.is_some_and(|l| l.linux) {
                    let lower = task.path.to_ascii_lowercase();
                    if lower.contains("wine") || lower.contains("proton") { Flavor::Proton } else { Flavor::Linux }
                } else {
                    Flavor::Native
                };
                Process {
                    pid,
                    name: task.name.clone(),
                    path: task.path.clone(),
                    service: task.kind == "service",
                    flavor,
                    uid: task.uid,
                    threads: Vec::new(),
                    parent: 0,
                    window: None,
                    state: task.state.clone(),
                    cpu_ms: 0,
                    mem_bytes: 0,
                    disk_bytes: 0,
                    net_bytes: 0,
                    nice: task.nice,
                    policy: task.policy,
                    cpu: 0.0,
                    disk_rate: 0,
                    net_rate: 0,
                }
            });
            entry.threads.push(task.id);
            entry.cpu_ms += task.cpu_ms;
            // Потоки делят память: страницы у всех одни.
            entry.mem_bytes = entry.mem_bytes.max(task.pages.unwrap_or(0) * 4096);
            entry.disk_bytes += task.disk_bytes;
            entry.net_bytes += task.net_bytes;
            entry.cpu += cpu;
            entry.disk_rate += disk_rate;
            entry.net_rate += net_rate;
            if task.state == "running" {
                entry.state = task.state.clone();
            }
            if task.id == pid {
                entry.nice = task.nice;
                entry.policy = task.policy;
                if let Some(l) = link {
                    entry.parent = l.parent;
                }
            }
            if let Some(window) = link.and_then(|l| l.window.clone())
                && entry.window.as_ref().is_none_or(|(_, hung)| !hung)
            {
                entry.window = Some(window);
            }
        }
        // Родитель — процесс задачи-родителя; задача ядра (стол, оболочка) —
        // тоже процесс в дереве.
        let mut processes: Vec<Process> = order.into_iter().filter_map(|pid| by_pid.remove(&pid)).collect();
        for process in &mut processes {
            process.cpu = (process.cpu / self.cpus as f64).min(100.0);
            process.parent = owner.get(&process.parent).copied().unwrap_or(0);
            if process.parent == process.pid {
                process.parent = 0;
            }
        }
        self.before = tasks.iter().zip(&keys).map(|(t, key)| (*key, (t.cpu_ms, t.disk_bytes, t.net_bytes))).collect();
        self.before_at = now;
        self.disk_rate = disk_sum;
        self.net_rate = net_sum;
        self.owner = owner;
        self.processes = processes;
        self.tasks = tasks;
        if let Some(info) = sys::sysinfo() {
            self.info = info;
        }
        if let Some(mem) = sys::meminfo() {
            self.mem = mem;
        }
    }

    /// Процесс и все его потомки — для «Завершить дерево»; потомки первыми.
    pub fn tree_of(&self, pid: u32) -> Vec<u32> {
        let mut out = Vec::new();
        self.collect(pid, &mut out, 0);
        out
    }

    fn collect(&self, pid: u32, out: &mut Vec<u32>, depth: usize) {
        if depth > 64 || out.contains(&pid) {
            return;
        }
        for child in self.processes.iter().filter(|p| p.parent == pid && p.pid != pid) {
            self.collect(child.pid, out, depth + 1);
        }
        out.push(pid);
    }

    /// Порядок дерева: (процесс, глубина, последний ли среди братьев).
    pub fn tree_order(&self) -> Vec<(usize, usize, bool)> {
        let mut out = Vec::new();
        let known = |pid: u32| self.processes.iter().any(|p| p.pid == pid);
        let roots: Vec<usize> = (0..self.processes.len())
            .filter(|&i| {
                let p = &self.processes[i];
                p.parent == 0 || !known(p.parent)
            })
            .collect();
        let count = roots.len();
        for (n, root) in roots.into_iter().enumerate() {
            self.walk(root, 0, n + 1 == count, &mut out);
        }
        out
    }

    fn walk(&self, index: usize, depth: usize, last: bool, out: &mut Vec<(usize, usize, bool)>) {
        if depth > 64 || out.iter().any(|(i, _, _)| *i == index) {
            return;
        }
        out.push((index, depth, last));
        let pid = self.processes[index].pid;
        let children: Vec<usize> =
            (0..self.processes.len()).filter(|&i| self.processes[i].parent == pid && self.processes[i].pid != pid).collect();
        let count = children.len();
        for (n, child) in children.into_iter().enumerate() {
            self.walk(child, depth + 1, n + 1 == count, out);
        }
    }
}

/// Сокеты стека (`PROCINFO_SOCKETS`).
pub fn sockets() -> Vec<Socket> {
    let Ok(text) = sys::procinfo(user_abi::PROCINFO_SOCKETS, 0) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() < 9 {
                return None;
            }
            Some(Socket {
                tcp: f[0] == "tcp",
                index: f[1].parse().ok()?,
                owner: f[2].parse().unwrap_or(0),
                state: f[3].to_string(),
                port: f[4].parse().unwrap_or(0),
                remote: f[5].to_string(),
                remote_port: f[6].parse().unwrap_or(0),
                send: f[7].parse().unwrap_or(0),
                recv: f[8].parse().unwrap_or(0),
            })
        })
        .collect()
}

/// Открытый файл процесса (`PROCINFO_FILES`): процесс, задача, дескриптор, путь.
pub fn open_files() -> Vec<(u32, u32, usize, String)> {
    let Ok(text) = sys::procinfo(user_abi::PROCINFO_FILES, 0) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| {
            let mut f = line.splitn(4, '\t');
            Some((f.next()?.parse().ok()?, f.next()?.parse().ok()?, f.next()?.parse().ok()?, f.next()?.to_string()))
        })
        .collect()
}

/// Подробности процесса (`PROCINFO_DETAIL`).
#[derive(Clone, Debug, Default)]
pub struct Detail {
    pub path: String,
    pub cmdline: String,
    pub cwd: String,
    pub uid: String,
    pub gid: String,
    pub rights: String,
    pub threads: Vec<u32>,
    /// Дескриптор, вид, путь.
    pub files: Vec<(usize, String, String)>,
}

/// `Err(код)`: [`user_abi::ERR_PERMISSION`] — чужой процесс, нужен администратор.
pub fn detail(task: u32) -> Result<Detail, i64> {
    let text = sys::procinfo(user_abi::PROCINFO_DETAIL, task as usize)?;
    let mut out = Detail::default();
    for line in text.lines() {
        let mut f = line.splitn(2, '\t');
        let (Some(key), Some(value)) = (f.next(), f.next()) else {
            continue;
        };
        match key {
            "path" => out.path = value.to_string(),
            "cmdline" => out.cmdline = value.to_string(),
            "cwd" => out.cwd = value.to_string(),
            "uid" => out.uid = value.to_string(),
            "gid" => out.gid = value.to_string(),
            "rights" => out.rights = value.to_string(),
            "thread" => out.threads.extend(value.parse::<u32>().ok()),
            "file" => {
                let mut g = value.splitn(3, '\t');
                if let (Some(fd), Some(kind)) = (g.next().and_then(|t| t.parse().ok()), g.next()) {
                    out.files.push((fd, kind.to_string(), g.next().unwrap_or("").to_string()));
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

/// Имена пользователей из `/etc/passwd` (закрыт — номера).
pub fn accounts() -> Vec<(String, u32)> {
    std::fs::read_to_string("/etc/passwd")
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let mut f = line.split(':');
            let name = f.next()?;
            let _ = f.next();
            let uid = f.next()?.parse().ok()?;
            (!name.is_empty()).then(|| (name.to_string(), uid))
        })
        .collect()
}

/// Пакет `.fpk`, которому принадлежит программа: `/opt/<имя>/…` и запись
/// в реестре пакетов (`/var/lib/pkg/<имя>`): имя, версия, права манифеста.
pub fn package_of(path: &str) -> Option<(String, String, String)> {
    let name = path.strip_prefix("/opt/")?.split('/').next()?.to_string();
    let manifest = std::fs::read_to_string(format!("/var/lib/pkg/{name}.pkg")).ok()?;
    let field = |key: &str| sysconf::value(&manifest, key).map(str::to_string).unwrap_or_default();
    Some((name, field("version"), field("permissions")))
}

/// Видеокарты из переписи устройств: класс `display`/`vga`.
/// Название программы по-русски (для строк «Приложений»); `None` - своего нет.
pub fn app_title(file: &str) -> Option<&'static str> {
    Some(match file {
        "taskmgr" => "Диспетчер задач",
        "sysmon" => "Монитор системы",
        "files" => "Файлы",
        "notepad" => "Блокнот",
        "calc" => "Калькулятор",
        "settings" => "Параметры",
        "devmgr" => "Диспетчер устройств",
        "compmgmt" => "Управление компьютером",
        "control" => "Панель управления",
        "regedit" => "Редактор реестра",
        "appwiz" => "Программы и компоненты",
        "eventlog" => "Журнал событий",
        "services" => "Службы",
        "photos" => "Фотографии",
        "mstsc" => "Подключение к удалённому рабочему столу",
        "7zz" | "archiver" => "Архиватор 7-Zip",
        "startup" => "Автозагрузка",
        "cleanmgr" => "Очистка диска",
        "sysinfo" => "Сведения о системе",
        "charmap" => "Таблица символов",
        "screenrec" => "Запись экрана",
        "ncpa" => "Сетевые подключения",
        "cfgedit" => "Редактор конфигурации",
        "run" => "Выполнить",
        _ => return None,
    })
}

pub fn gpus() -> Vec<String> {
    sys::devices_text()
        .lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split('\t').collect();
            let what = f.get(3)?.to_ascii_lowercase();
            // Человеческое имя по производителю; номера и драйвер - в скобках после.
            (what.contains("display") || what.contains("vga") || what.contains("3d controller")).then(|| {
                let ids = f.get(2).copied().unwrap_or("");
                let vendor = match ids.split(':').next().unwrap_or("").to_ascii_lowercase().as_str() {
                    "10de" => "NVIDIA",
                    "1002" => "AMD",
                    "8086" => "Intel",
                    "1234" => "Виртуальный адаптер QEMU",
                    "15ad" => "Виртуальный адаптер VMware",
                    "1af4" => "Виртуальный адаптер virtio",
                    "80ee" => "Виртуальный адаптер VirtualBox",
                    _ => "Видеоадаптер",
                };
                format!("{vendor} (драйвер: {}; {ids})", f.get(4).filter(|d| !d.is_empty()).unwrap_or(&"нет"))
            })
        })
        .collect()
}

pub fn size_text(bytes: u64) -> String {
    const K: f64 = 1024.0;
    let b = bytes as f64;
    let text = if b < K {
        format!("{bytes} Б")
    } else if b < K * K {
        format!("{:.0} КБ", b / K)
    } else if b < K * K * K {
        format!("{:.1} МБ", b / K / K)
    } else {
        format!("{:.2} ГБ", b / K / K / K)
    };
    text.replace('.', ",")
}

/// Скорость в МБ/с (как в Windows и Argus): мелочь — в КБ/с, ноль — «0 МБ/с».
pub fn rate_text(bytes_per_s: u64) -> String {
    if bytes_per_s == 0 { String::from("0 МБ/с") } else { format!("{}/с", size_text(bytes_per_s)) }
}

/// Том из `SYS_MOUNTS`.
pub struct Volume {
    pub point: String,
    pub fs: String,
    pub label: String,
    pub total: Option<u64>,
    pub free: Option<u64>,
}

/// Тома с занятым местом (оболочка не показывается: `proc`, `dev` и подобные без размера
/// остаются в списке с пометкой — как раньше в мониторе ресурсов).
pub fn volumes() -> Vec<Volume> {
    sys::mounts_text()
        .lines()
        .filter_map(|line| {
            let mut f = line.split('\t');
            let point = f.next()?.to_string();
            let fs = f.next().unwrap_or("?").to_string();
            let total = f.next().and_then(|t| t.parse().ok());
            let free = f.next().and_then(|t| t.parse().ok());
            let label = f.next().unwrap_or("").trim().to_string();
            Some(Volume { point, fs, label, total, free })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_line() {
        let t = Task::parse("12\tfiles\trunning\t340\tprogram\t1000\t/bin/files\t9\t300\t4096\t0\t0\t0").unwrap();
        assert_eq!((t.id, t.cpu_ms, t.pages, t.uid), (12, 340, Some(300), Some(1000)));
        let k = Task::parse("0\tidle0\tready\t5000\tkernel\t-\t\t1\t-\t0\t0\t0\t0").unwrap();
        assert!(k.is_idle() && k.uid.is_none());
    }

    #[test]
    fn every_core_against_its_own_idle_task() {
        // Четыре холостые задачи с номером 0; ЦП 0 грузил систему и простоял меньше всех.
        let idle = |ms: u64| Task::parse(&format!("0\tidle\tready\t{ms}\tkernel\t-\t\t1\t-\t0\t0\t0\t0")).unwrap();
        let was: Vec<Task> = [1_000, 9_000, 9_100, 9_050].into_iter().map(idle).collect();
        let keys = keys(&was);
        assert_eq!(keys, vec![(0, 0), (0, 1), (0, 2), (0, 3)]);
        let before = was.iter().zip(&keys).map(|(t, k)| (*k, (t.cpu_ms, 0, 0))).collect();
        // Секунду спустя: ЦП 0 и 2 простаивали всю секунду, ЦП 1 - половину, ЦП 3 - 990 мс.
        let now: Vec<Task> = [2_000, 9_500, 10_100, 10_040].into_iter().map(idle).collect();
        let busy = core_busy(&now, &keys, &before, 1_000);
        assert_eq!(busy.len(), 4);
        let rounded: Vec<i64> = busy.iter().map(|b| b.round() as i64).collect();
        assert_eq!(rounded, vec![0, 50, 0, 1]);
    }

    #[test]
    fn tree_order_and_tree_of() {
        let mut m = Monitor::new();
        let p = |pid, parent| Process {
            pid,
            name: format!("p{pid}"),
            path: String::new(),
            service: false,
            flavor: Flavor::Native,
            uid: None,
            threads: vec![pid],
            parent,
            window: None,
            state: String::new(),
            cpu_ms: 0,
            mem_bytes: 0,
            disk_bytes: 0,
            net_bytes: 0,
            nice: 0,
            policy: 0,
            cpu: 0.0,
            disk_rate: 0,
            net_rate: 0,
        };
        m.processes = vec![p(1, 0), p(5, 1), p(7, 5), p(9, 1), p(20, 0)];
        let order: Vec<u32> = m.tree_order().iter().map(|(i, _, _)| m.processes[*i].pid).collect();
        assert_eq!(order, vec![1, 5, 7, 9, 20]);
        assert_eq!(m.tree_of(5), vec![7, 5]);
        assert_eq!(m.tree_of(1), vec![7, 5, 9, 1]);
    }
}
