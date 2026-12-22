//! Сетевые компоненты (21.12, решение владельца): тяжёлые необязательные
//! пакеты — Proton, Chromium, OBS, VLC — больше не едут в ISO.
//!
//! ISO 0.9.1292 — 2 047 868 928 байт, до предела ассета GitHub (2 ГиБ − 64 МиБ,
//! проверка в `release-iso`) оставалось 32,5 МБ. Эти пакеты выкладываются
//! отдельными файлами в репозиторий обновлений (выпуск GitHub и зеркало) с
//! подписанным каталогом `components` (`osupdate::components`), установщик
//! по-прежнему предлагает их как компоненты, а выбранные скачивает при первом
//! запуске служба `sysupdate components`.
//!
//! * [`online`] — включён ли режим (`FOSSAI_HEAVY_ONLINE=1`): тогда
//!   `package::build_samples` и живой набор `image::collect` эти пакеты на
//!   носитель не кладут. `release-iso` включает его сам, если не сказано
//!   `FOSSAI_ISO_EMBED_HEAVY=1` (старое поведение, для офлайн-сборок).
//! * [`build`] — каталог для выпуска: каждый собранный тяжёлый пакет
//!   сжимается контейнером `fzc` (как в дереве ISO: Proton 2,0 ГБ → 581 МиБ) в
//!   `<пакет>-<версия>-<арх>.fzc`, плюс `components` и `components.sig`.
//!   Сжатое кэшируется в `build/components-cache` по размеру и времени
//!   исходного пакета.
//! * [`build_stand`] — то же для стенда: лёгкий пробный компонент `demo` вместо
//!   двух гигабайт Proton (сценарии `components-online`, `components-nonet`).

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fpk::Kind;
use fpk::build::{Builder, Entry};
use osupdate::components;

use crate::arch::Arch;
use crate::{keys, paths};

/// GitHub allows 2 GiB per release asset; keep 64 MiB of margin (as `release`).
const ASSET_LIMIT: u64 = 2 * 1024 * 1024 * 1024 - 64 * 1024 * 1024;

/// Тяжёлый пакет, который стал сетевым компонентом.
pub struct Heavy {
    /// Имя компонента (`components=`/`online=` установщика, каталог).
    pub id: &'static str,
    /// Имя для человека.
    pub title: &'static str,
    /// Имя файла пакета на носителе (`/media/<file>`).
    pub file: &'static str,
    /// Где лежит собранный пакет.
    pub path: PathBuf,
}

/// Все тяжёлые пакеты, в порядке каталога.
pub fn heavy() -> Vec<Heavy> {
    vec![
        Heavy { id: "chromium", title: "Chromium", file: crate::chromium::PACKAGE_FILE, path: crate::chromium::package_path() },
        Heavy { id: "proton", title: "Proton", file: crate::proton::PACKAGE_FILE, path: crate::proton::package_path() },
        Heavy { id: "obs", title: "OBS Studio", file: crate::obs::PACKAGE_FILE, path: crate::obs::package_path() },
        Heavy { id: "vlc", title: "VLC", file: crate::vlc::PACKAGE_FILE, path: crate::vlc::package_path() },
        // .NET 10 - `crate::dotnet`. 22.12: `dotnet` is the native CoreCLR,
        // `dotnet-icu` its ICU data, `dotnet-linux` the bridge (CoreCLR
        // linux-x64 through the Linux layer) under the SDK and programs with
        // native libraries of Linux.
        Heavy { id: "dotnet", title: ".NET 10 (ASP.NET Core)", file: crate::dotnet::PACKAGE_FILE, path: crate::dotnet::package_path() },
        Heavy { id: "dotnet-icu", title: ".NET 10: ICU data (cultures)", file: crate::dotnet::ICU_PACKAGE_FILE, path: crate::dotnet::icu_package_path() },
        Heavy { id: "dotnet-linux", title: ".NET 10 linux-x64 (Linux layer)", file: crate::dotnet::LINUX_PACKAGE_FILE, path: crate::dotnet::linux_package_path() },
        Heavy { id: "dotnet-sdk", title: ".NET 10 SDK", file: crate::dotnet::SDK_PACKAGE_FILE, path: crate::dotnet::sdk_package_path() },
    ]
}

/// Тяжёлые пакеты уходят с носителя в сеть (`FOSSAI_HEAVY_ONLINE=1`).
pub fn online() -> bool {
    std::env::var("FOSSAI_HEAVY_ONLINE").is_ok_and(|value| value == "1")
}

/// Этот файл пакета — тяжёлый и носитель его не несёт (режим [`online`]).
pub fn off_medium(file: &str) -> bool {
    online() && heavy().iter().any(|heavy| heavy.file == file)
}

/// Один пакет каталога, готовый к записи.
struct Record {
    arch: &'static str,
    id: String,
    title: String,
    package: String,
    version: String,
    file: String,
    size: u64,
    sha256: [u8; 32],
    unpacked: u64,
    /// Компоненты, которые ставятся раньше (`needs=`; 21.12: `ddk-rust` -> `ddk`).
    needs: &'static str,
}

/// Имя и версия пакета из его манифеста (как их потом прочитает `pkg`).
fn name_version(bytes: &[u8]) -> Result<(String, String)> {
    let header = fpk::Header::parse(bytes).map_err(|err| anyhow::anyhow!("пакет не разбирается: {err:?}"))?;
    let start = header.manifest_offset() as usize;
    let manifest_bytes = &bytes[start..start + header.manifest_len as usize];
    let manifest = fpk::Manifest::parse(&header, manifest_bytes).map_err(|err| anyhow::anyhow!("манифест не разбирается: {err:?}"))?;
    let name = manifest.name().map_err(|err| anyhow::anyhow!("{err:?}"))?;
    let version = manifest.version().map_err(|err| anyhow::anyhow!("{err:?}"))?;
    Ok((name.to_string(), version.to_string()))
}

/// Сжать пакет в `fzc`, с кэшем по размеру и времени исходника.
fn packed(id: &str, source: &Path, bytes: &[u8]) -> Result<Vec<u8>> {
    let cache = paths::build_dir().join("components-cache");
    fs::create_dir_all(&cache).with_context(|| format!("не удалось создать {}", cache.display()))?;
    let meta = fs::metadata(source)?;
    let stamp = format!(
        "{} {}\n",
        meta.len(),
        meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
    );
    let packed_path = cache.join(format!("{id}.fzc"));
    let stamp_path = cache.join(format!("{id}.stamp"));
    if fs::read_to_string(&stamp_path).is_ok_and(|have| have == stamp) {
        if let Ok(data) = fs::read(&packed_path) {
            say!("компоненты: {id} - сжатое из кэша ({} МиБ)", data.len() >> 20);
            return Ok(data);
        }
    }
    let started = std::time::Instant::now();
    let data = crate::image::compress_parallel(bytes, 9);
    say!(
        "компоненты: {id} сжат {} -> {} МиБ за {:.1} с",
        bytes.len() >> 20,
        data.len() >> 20,
        started.elapsed().as_secs_f64()
    );
    fs::write(&packed_path, &data)?;
    fs::write(&stamp_path, stamp)?;
    Ok(data)
}

/// Положить файл компонента в репозиторий и составить запись.
fn record(id: &str, title: &str, arch: Arch, bytes: &[u8], data: Option<Vec<u8>>, dir: &Path) -> Result<Record> {
    let (package, version) = name_version(bytes)?;
    let (file, body, unpacked) = match data {
        Some(data) => (format!("{package}-{version}-{}.fzc", arch.name()), data, bytes.len() as u64),
        None => (format!("{package}-{version}-{}.fpk", arch.name()), bytes.to_vec(), 0),
    };
    if body.len() as u64 >= ASSET_LIMIT {
        bail!(
            "компонент {id}: {file} - {} байт, больше предела ассета GitHub ({ASSET_LIMIT}); нужна выкладка частями",
            body.len()
        );
    }
    let target = dir.join(&file);
    fs::write(&target, &body).with_context(|| format!("не удалось записать {}", target.display()))?;
    say!("компоненты: {} ({} байт{})", target.display(), body.len(), if unpacked > 0 { format!(", пакет {unpacked}") } else { String::new() });
    Ok(Record {
        arch: arch.name(),
        id: id.to_string(),
        title: title.to_string(),
        package,
        version,
        file,
        size: body.len() as u64,
        sha256: osupdate::index::build::hash(&body),
        unpacked,
        needs: "",
    })
}

/// Записать `components` и `components.sig`.
fn write_catalogue(records: &[Record], dir: &Path) -> Result<()> {
    let offers: Vec<components::build::Offer<'_>> = records
        .iter()
        .map(|r| components::build::Offer {
            id: &r.id,
            arch: r.arch,
            package: &r.package,
            version: &r.version,
            file: &r.file,
            size: r.size,
            sha256: r.sha256,
            unpacked: r.unpacked,
            needs: r.needs,
            title: &r.title,
        })
        .collect();
    let path = dir.join(components::FILE);
    fs::write(&path, components::build::render(&offers).as_bytes()).with_context(|| format!("не удалось записать {}", path.display()))?;
    // Подпись — по записанным байтам, как у индекса.
    let signature = keys::sign_components(&fs::read(&path)?)?;
    let sig_path = dir.join(components::SIGNATURE_FILE);
    fs::write(&sig_path, components::build::render_signature(&signature).as_bytes())
        .with_context(|| format!("не удалось записать {}", sig_path.display()))?;
    say!("компоненты: {} и {} ({} шт.)", path.display(), sig_path.display(), records.len());
    Ok(())
}

/// Каталог компонентов выпуска: все собранные тяжёлые пакеты (x86-64 - их
/// другой архитектуры нет), сжатые `fzc`. Один каталог на все архитектуры,
/// как индекс.
pub fn build(arches: &[Arch], dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("не удалось создать каталог {}", dir.display()))?;
    let mut records = Vec::new();
    if let Some(&arch) = arches.iter().find(|arch| **arch == Arch::X86_64) {
        for heavy in heavy() {
            if !heavy.path.is_file() {
                say!("компоненты: {} пропущен - нет {} (cargo xtask thirdparty --only ...)", heavy.id, heavy.path.display());
                continue;
            }
            let bytes = fs::read(&heavy.path).with_context(|| format!("не удалось прочитать {}", heavy.path.display()))?;
            let data = packed(heavy.id, &heavy.path, &bytes)?;
            let mut entry = record(heavy.id, heavy.title, arch, &bytes, Some(data), dir)?;
            // 21.12: the .NET SDK stands on the runtime; 22.12: on the bridge
            // dotnet-linux (the SDK runs through the Linux layer), the ICU data
            // on the native runtime.
            match heavy.id {
                "dotnet-sdk" => entry.needs = "dotnet-linux",
                "dotnet-icu" => entry.needs = "dotnet",
                _ => {}
            }
            records.push(entry);
        }
        // 21.12: the DDK (`crate::ddk`) - built here: it carries objects of
        // this very build of the driver host.
        let ddk = crate::ddk::build(arch)?;
        let bytes = fs::read(&ddk).with_context(|| format!("не удалось прочитать {}", ddk.display()))?;
        let data = packed(crate::ddk::PACKAGE, &ddk, &bytes)?;
        records.push(record(crate::ddk::PACKAGE, DDK_TITLE, arch, &bytes, Some(data), dir)?);
        // 21.12, DDK stage 2: Rust for drivers (rustc, cargo, fossai-driver),
        // after the DDK (`needs=ddk`).
        records.push(ddk_rust_record(arch, &crate::ddk_rust::build(arch)?, dir)?);
        // 21.12: the non-free Broadcom wl - only our open part; its closed
        // part the machine fetches from Broadcom itself (`crate::broadcom_wl`).
        let wl = crate::broadcom_wl::package(arch, true)?;
        let data = crate::image::compress_parallel(&wl, 6);
        records.push(record(crate::broadcom_wl::PACKAGE, crate::broadcom_wl::TITLE, arch, &wl, Some(data), dir)?);
    }
    write_catalogue(&records, dir)
}

/// Запись `ddk-rust` (нужен `ddk`).
fn ddk_rust_record(arch: Arch, path: &Path, dir: &Path) -> Result<Record> {
    let bytes = fs::read(path).with_context(|| format!("не удалось прочитать {}", path.display()))?;
    let data = packed(crate::ddk_rust::PACKAGE, path, &bytes)?;
    let mut record = record(crate::ddk_rust::PACKAGE, crate::ddk_rust::TITLE, arch, &bytes, Some(data), dir)?;
    record.needs = crate::ddk::PACKAGE;
    Ok(record)
}

/// Имя DDK в каталоге (для человека).
const DDK_TITLE: &str = "Набор для драйверов (DDK)";

/// Пробный компонент стенда: `demo` 1.0, около 3 МиБ (половина — текст,
/// половина — плохо сжимаемое), чтобы файл `fzc` был больше мегабайта и
/// сервер стенда мог оборвать его на середине.
fn demo_package() -> Vec<u8> {
    let mut text = Vec::with_capacity(3 << 19);
    let mut n = 0u32;
    while text.len() < 3 << 19 {
        text.extend_from_slice(format!("FossAi network component test line {n}\n").as_bytes());
        n += 1;
    }
    let mut noise = vec![0u8; 3 << 19];
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    for byte in &mut noise {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *byte = x as u8;
    }
    let mut demo = Builder::new(Kind::Package, "demo", "1.0");
    demo.field("summary", "A test network component of the harness");
    demo.file(&Entry { path: String::from("share/readme.txt"), mode: 0o644, uid: 0, gid: 0, data: b"FossAi network component: demo\n".to_vec() });
    demo.file(&Entry { path: String::from("share/text.txt"), mode: 0o644, uid: 0, gid: 0, data: text });
    demo.file(&Entry { path: String::from("share/noise.bin"), mode: 0o644, uid: 0, gid: 0, data: noise });
    demo.finish()
}

/// Каталог компонентов стенда: `demo` (сжатый `fzc`); с `ddk` - ещё DDK
/// этой сборки (сценарии `ddk-*`, 21.12); с `wl` - пакет `broadcom-wl`
/// (сценарий `broadcom-wl`).
pub fn build_stand(arch: Arch, dir: &Path, ddk: Option<&Path>, ddk_rust: Option<&Path>, wl: Option<&[u8]>) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("не удалось создать каталог {}", dir.display()))?;
    let bytes = demo_package();
    let data = crate::image::compress_parallel(&bytes, 6);
    let mut records = vec![record("demo", "Пробный компонент", arch, &bytes, Some(data), dir)?];
    if let Some(ddk) = ddk {
        let bytes = fs::read(ddk).with_context(|| format!("не удалось прочитать {}", ddk.display()))?;
        let data = packed(crate::ddk::PACKAGE, ddk, &bytes)?;
        records.push(record(crate::ddk::PACKAGE, DDK_TITLE, arch, &bytes, Some(data), dir)?);
    }
    if let Some(path) = ddk_rust {
        records.push(ddk_rust_record(arch, path, dir)?);
    }
    if let Some(wl) = wl {
        let data = crate::image::compress_parallel(wl, 6);
        records.push(record(crate::broadcom_wl::PACKAGE, crate::broadcom_wl::TITLE, arch, wl, Some(data), dir)?);
    }
    write_catalogue(&records, dir)
}
