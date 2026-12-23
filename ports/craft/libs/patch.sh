#!/bin/sh
# craft-libs под FreeOS (общие крейты программ Craft; cwd - копия исходника той
# ревизии, что названа в Cargo.toml программы).
#
# FreeOS - unix, но не «настольный Linux»: X11/Wayland, D-Bus (zbus), порталов
# нет. Ветки `unix, not(macos…)` крейта craft-platform - это они; FreeOS из них
# исключается и попадает в запасные ветки для прочих ОС. Остальные крейты
# (каталоги XDG, права файлов) на FreeOS верны как есть.
P=crates/platform
find $P -name '*.rs' -o -name Cargo.toml | xargs sed -i \
    -e 's/unix, not(target_os = "macos")/unix, not(any(target_os = "macos", target_os = "freeos"))/g' \
    -e 's/target_os = "android", target_os = "emscripten")/target_os = "android", target_os = "emscripten", target_os = "freeos")/g'
# Наблюдателя за темой на FreeOS нет: перечисление без вариантов (`match` по
# ссылке на него требует ветки).
A=$P/src/appearance.rs
if [ -f $A ]; then
    sed -i 's/^\( *\)match &mut self\.worker {$/&\n\1    #[cfg(target_os = "freeos")]\n\1    _ => {}/' $A
fi
# Буфер обмена: своя ветка рядом с windows и macos.
O=$P/src/clipboard/offer
if [ -f $O/mod.rs ]; then
    cp /work/ports/craft/libs/offer-freeos.rs $O/freeos.rs
    sed -i 's/any(windows, target_os = "macos")/any(windows, target_os = "macos", target_os = "freeos")/g' $O/mod.rs
    sed -i '0,/^mod windows;$/s//mod windows;\n#[cfg(target_os = "freeos")]\nmod freeos;/' $O/mod.rs
    sed -i '0,/^use self::windows as platform;$/s//use self::windows as platform;\n#[cfg(target_os = "freeos")]\nuse self::freeos as platform;/' $O/mod.rs
fi
echo "libs/patch.sh: $(grep -rl 'target_os = "freeos"' crates | wc -l) файлов с веткой freeos"
