#!/bin/sh
# GridCraft под FreeOS: правки скриптом (cwd - исходник выпуска).
#
# 1. FreeOS - unix, но не «настольный Linux»: fc-match и прочее - запасная ветка.
# 2. Рамку окна рисует стол FossAi: свои кнопки «свернуть/закрыть» в полосе
#    программы (как на Linux без рамки) были бы вторым рядом тех же кнопок.
# 3. Чем кончилось открытие файла из командной строки (двойной щелчок) - в журнал.
M=apps/gridcraft/src/main.rs
find apps/gridcraft crates/ui-egui -name '*.rs' -o -name Cargo.toml | xargs sed -i \
    -e 's/all(unix, not(target_os = "macos"))/all(unix, not(any(target_os = "macos", target_os = "freeos")))/g'
sed -i 's/app.window_controls = cfg!(not(any(target_os = "macos", target_os = "windows")))/app.window_controls = cfg!(not(any(target_os = "macos", target_os = "windows", target_os = "freeos")))/' $M
grep -q 'app.window_controls = .*freeos' $M || { echo "gridcraft/patch.sh: window_controls не поправился"; exit 1; }
perl -0pi -e 's/    for f in &files \{\n        app\.open_path\(f\);\n    \}/    for f in &files {\n        app.open_path(f);\n        match &app.message {\n            Some((_, e)) => log::warn!("could not open {f}: {e}"),\n            None => log::info!("opened {f}"),\n        }\n    }/' $M
# 4. Обновления ставит система (пакеты), а не программа.
sed -i 's/^\( *\)rt\.updater\.check_at_start();/\1if cfg!(not(target_os = "freeos")) {\n\1    rt.updater.check_at_start();\n\1}/' crates/ui-egui/src/updates_ui.rs
grep -q 'could not open {f}' $M || { echo "gridcraft/patch.sh: журнал открытия не вставился"; exit 1; }
