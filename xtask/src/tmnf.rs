//! Trackmania Nations Forever (12.11.2026, шаг 8 плана Proton): настоящая
//! бесплатная игра на DirectX 9 (Nadeo, 2008) — итог вехи Proton.
//!
//! Пакет `tmnf` — установщик игры как есть (Inno Setup, 530 МБ) и сценарий
//! `bin/tmnf`: при первом запуске он ставит игру в свой префикс Wine (WoW64:
//! игра 32-битная) молча, потом запускает `TmForever.exe` через DXVK. Пакет
//! стоит на пакете `proton` и собирается вместе с ним (`FOSSAI_WITH_PROTON=1`).

use std::fs;
use std::path::PathBuf;

use anyhow::Result;
use fpk::Kind;
use fpk::build::{Builder, Entry};

use crate::cbuild;

/// Имя пакета.
pub const PACKAGE_FILE: &str = "tmnf-2.11.fpk";

/// Установщик с сервера Nadeo (Last-Modified 29.03.2011).
pub const URL: &str = "http://files.trackmaniaforever.com/tmnationsforever_setup.exe";
pub const SHA256: &str = "2f659138ed4409da404970841e18f03d29921beaf6a424824c8312ddb20f6355";

/// Trackmania is test-only (06.12.2026, Roman): it never enters release/ISO
/// builds; scenarios that need it set `FOSSAI_WITH_TMNF=1` (the harness does,
/// see `harness::scenarios`, and a manual `thirdparty`/`image` run can).
pub fn enabled() -> bool {
    std::env::var("FOSSAI_WITH_TMNF").is_ok_and(|value| value == "1")
}

/// Где лежит собранный пакет.
pub fn package_path() -> PathBuf {
    cbuild::games_dir().join(PACKAGE_FILE)
}

const SCRIPT: &str = "#!/bin/bash\n\
# Trackmania Nations Forever через Proton (12.11.2026).\n\
# Первый запуск ставит игру в свой префикс (WoW64 — игра 32-битная).\n\
P=/opt/proton/bin/fossai-proton\n\
export WINEPREFIX=${WINEPREFIX:-$HOME/.tmnf}\n\
export WINEARCH=wow64\n\
G=\"$WINEPREFIX/drive_c/TmNationsForever\"\n\
if [ ! -f \"$G/TmForever.exe\" ]; then\n\
    echo \"tmnf: installing into $WINEPREFIX\"\n\
    # Префикс — заранее и до конца: создание WoW64-префикса в QEMU дольше\n\
    # ожидания Wine («boot event wait timed out» → установщик без kernel32).\n\
    # Первая попытка — `--prefix` (17.11): шаблон из пакета Proton за секунды,\n\
    # без него — `wineboot`; дальше — `wineboot` ещё раз.\n\
    for try in 1 2 3; do\n\
        [ -f \"$WINEPREFIX/drive_c/windows/syswow64/kernel32.dll\" ] && [ -f \"$WINEPREFIX/system.reg\" ] && break\n\
        if [ $try = 1 ]; then echo \"tmnf: prefix\"; /opt/debian/bin/bash $P --prefix; continue; fi\n\
        echo \"tmnf: wineboot, try $try\"\n\
        /opt/debian/bin/bash $P wineboot -i\n\
        /opt/debian/bin/bash $P --run=wineserver -w\n\
    done\n\
    echo \"tmnf: prefix ready\"\n\
    /opt/debian/bin/bash $P /opt/tmnf/tmnationsforever_setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- '/DIR=C:\\TmNationsForever'\n\
    if [ ! -f \"$G/TmForever.exe\" ]; then echo \"tmnf: install FAILED\"; exit 1; fi\n\
    echo \"tmnf: installed\"\n\
fi\n\
cd \"$G\"\n\
# Отрисовка (18.11): видеокарты у Wine пока нет, кадры рисует процессор.\n\
# По умолчанию wined3d (Direct3D 9 -> OpenGL на llvmpipe, кадры/с - в\n\
# журнал): замер 18.11 в QEMU на 8 ЦП - 11 к/с в 1280x720 и 10 в 2560x1440\n\
# против 3-4 и 2,7 у DXVK на lavapipe. `--dxvk` - Vulkan (счётчик на экране),\n\
# пригодится, когда у Vulkan будет видеокарта.\n\
MODE=\n\
# Размер (P2, 18.11): игра сама берёт размер монитора (2560x1440 на ПК\n\
# Романа - вчетверо больше точек, чем 720p, и всё на процессоре).\n\
# `--720p` - виртуальный рабочий стол Wine 1280x720, `--1080p` - 1920x1080,\n\
# `--desktop=ШxВ` - свой. Пока ОПЫТ, не по умолчанию: в QEMU (18.11) стол\n\
# под нашим Wayland вышел отдельным окном 665x434, окно игры - своим, кадров\n\
# DXVK не было. По умолчанию (`--native`) - как раньше.\n\
# `--bench[=СЕКУНДЫ]` - замер: через СЕКУНДЫ (60) в журнал строка\n\
# `bench: tmnf dxvk 1280x720 avg N fps`, игра снимается.\n\
SIZE=\n\
BENCH=\n\
# Видеокарта (20.11): `--nvk` - DXVK на NVK без проверки, `--cpu` - кадры на\n\
# процессоре всегда; по умолчанию - сам (см. ниже).\n\
GPU=auto\n\
# VSync (D7, 21.11): по умолчанию - как в настройках графики самой игры;\n\
# `--vsync on|off` - навязать (DXVK_CONFIG, см. fossai-proton). Без VSync\n\
# игра рисует быстрее монитора.\n\
VS=()\n\
while :; do\n\
    case \"$1\" in\n\
        --wined3d) MODE=; shift ;;\n\
        --dxvk) MODE=--dxvk; shift ;;\n\
        --nvk) GPU=nvk; shift ;;\n\
        --radv) GPU=radv; shift ;;\n\
        --cpu) GPU=cpu; shift ;;\n\
        --720p) SIZE=1280x720; shift ;;\n\
        --1080p) SIZE=1920x1080; shift ;;\n\
        --desktop=*) SIZE=${1#--desktop=}; shift ;;\n\
        --native) SIZE=; shift ;;\n\
        --bench) BENCH=60; shift ;;\n\
        --bench=*) BENCH=${1#--bench=}; shift ;;\n\
        --vsync) VS=(--vsync \"$2\"); shift 2 ;;\n\
        --vsync=*) VS=(--vsync \"${1#--vsync=}\"); shift ;;\n\
        *) break ;;\n\
    esac\n\
done\n\
# Есть узел видеокарты (/dev/dri/renderD128: ядро поднимает его, как только\n\
# GSP-RM ответил) и драйвер NVK в пакете Proton - Direct3D 9 через DXVK на\n\
# видеокарте (RTX 3060 через GSP-RM), без проб. До 21.11 здесь была проба\n\
# vulkaninfo через /opt/debian/bin/timeout, которого в образе нет: проба\n\
# падала (код 127), и игра на ПК Романа шла на процессоре (журнал 13).\n\
# Решение - строкой `tmnf: renderer ...` и в журнал ядра.\n\
klog() { echo \"$1\"; [ -w /dev/kmsg ] && echo \"$1\" > /dev/kmsg; }\n\
WHY=\n\
if [ \"$GPU\" = auto ]; then\n\
    if [ \"$FOSSAI_VULKAN\" = lvp ]; then GPU=cpu; WHY=\"FOSSAI_VULKAN=lvp\"\n\
    elif [ ! -e /dev/dri/renderD128 ]; then GPU=cpu; WHY=\"no /dev/dri/renderD128 (GPU driver not attached)\"\n\
    elif UEV=/sys/class/drm/renderD128/device/uevent; D=; [ -r $UEV ] && D=$(< $UEV); [ \"${D#*DRIVER=amdgpu}\" != \"$D\" ] && [ -e /opt/proton/share/vulkan/icd.d/radeon_icd.x86_64.json ]; then GPU=radv; WHY=\"AMD render node /dev/dri/renderD128 present\"\n\
    elif [ ! -e /opt/proton/share/vulkan/icd.d/nouveau_icd.x86_64.json ]; then GPU=cpu; WHY=\"no NVK driver in the proton package\"\n\
    else GPU=nvk; WHY=\"render node /dev/dri/renderD128 present\"; fi\n\
else\n\
    WHY=\"--$GPU given\"\n\
fi\n\
if [ \"$GPU\" = nvk ] || [ \"$GPU\" = radv ]; then MODE=--dxvk; export FOSSAI_VULKAN=$GPU; fi\n\
if [ \"$GPU\" = cpu ] && [ -z \"$MODE\" ]; then export FOSSAI_VULKAN=lvp; fi\n\
# `+fps` и у DXVK (20.11): Wine 11 считает кадры Vulkan в win32u, а\n\
# fossai-proton раз в 5 с кладёт сводку в журнал ядра (/dev/kmsg).\n\
[ -n \"$MODE\" ] && export DXVK_HUD=${DXVK_HUD:-fps,frametimes}\n\
export WINEDEBUG=${WINEDEBUG:-fixme-all,+fps}\n\
A=()\n\
[ -n \"$SIZE\" ] && A+=(\"--desktop=$SIZE\")\n\
R=dxvk; [ -z \"$MODE\" ] && R=wined3d; [ \"$GPU\" = nvk ] && R=dxvk-nvk; [ \"$GPU\" = radv ] && R=dxvk-radv\n\
[ -n \"$BENCH\" ] && A+=(\"--bench=$BENCH,tmnf $R ${SIZE:-native}\")\n\
klog \"tmnf: renderer $R ($WHY), Vulkan ${FOSSAI_VULKAN:-auto}, size ${SIZE:-native}\"\n\
echo \"tmnf: starting TmForever.exe ($R, ${SIZE:-native size})\"\n\
# NVK выбран сам (не `--nvk`) и игра вышла с ошибкой за первые 20 с (DXVK\n\
# не создал устройство) - ещё раз на процессоре, с причиной в журнале.\n\
if [ \"$WHY\" = \"render node /dev/dri/renderD128 present\" ] && [ -z \"$BENCH\" ] && [ -z \"$TMNF_NO_FALLBACK\" ]; then\n\
    t=$SECONDS\n\
    /opt/debian/bin/bash $P \"${VS[@]}\" \"${A[@]}\" \"$@\" $MODE \"$G/TmForever.exe\"\n\
    rc=$?\n\
    if [ $rc -ne 0 ] && [ $((SECONDS - t)) -lt 20 ]; then\n\
        klog \"tmnf: DXVK on NVK exited with $rc after $((SECONDS - t)) s - falling back to the CPU (wined3d on llvmpipe)\"\n\
        export FOSSAI_VULKAN=lvp; unset DXVK_HUD\n\
        exec /opt/debian/bin/bash $P \"${VS[@]}\" \"${A[@]}\" \"$@\" \"$G/TmForever.exe\"\n\
    fi\n\
    exit $rc\n\
fi\n\
exec /opt/debian/bin/bash $P \"${VS[@]}\" \"${A[@]}\" \"$@\" $MODE \"$G/TmForever.exe\"\n";

/// Собрать пакет.
pub fn build() -> Result<()> {
    let setup = crate::java::cached_download(URL, SHA256)?;
    let data = fs::read(&setup)?;
    let mut builder = Builder::new(Kind::Package, "tmnf", "2.11");
    builder.field("summary", "Trackmania Nations Forever (Nadeo, freeware, DirectX 9) through Proton and DXVK");
    builder.field("about", "Trackmania Nations Forever");
    builder.field("start", "/opt/debian/bin/bash /opt/tmnf/bin/tmnf");
    builder.field("permissions", "windows files net jit");
    builder.requires("proton");
    builder.file(&Entry { path: String::from("bin/tmnf"), mode: 0o755, uid: 0, gid: 0, data: SCRIPT.as_bytes().to_vec() });
    builder.file(&Entry { path: String::from("tmnationsforever_setup.exe"), mode: 0o644, uid: 0, gid: 0, data });
    let out = package_path();
    fs::create_dir_all(out.parent().unwrap())?;
    fs::write(&out, builder.finish())?;
    say!("tmnf: {}", out.display());
    Ok(())
}
