#!/bin/sh
# MailCraft под FreeOS: ветки по ОС у него — явные списки (linux, freebsd…),
# FreeOS сама попадает в «прочие» (eframe::run_native, без трея и D-Bus).
# Окна winit и устройства wgpu наш eframe не даёт (`winit_window()` и
# `wgpu_render_state` — всегда None), код вокруг них собирается как есть.
#
# Выбор видеокарты и её пределов (модуль graphics) - только для wgpu: у FreeOS
# рисует процессор.
M=apps/mailcraft/src/main.rs
sed -i -e 's/^\(pub \|pub(crate) \)\?mod graphics;$/#[cfg(not(target_os = "freeos"))]\n&/' \
    -e 's/^    graphics::fit_limits_to_adapter(&mut options);$/    #[cfg(not(target_os = "freeos"))]\n&/' $M
[ "$(grep -c 'target_os = "freeos"' $M)" -ge 2 ] || { echo "mailcraft/patch.sh: graphics не выключился"; exit 1; }
echo "mailcraft/patch.sh: $(grep -c 'target_os = "freeos"' $M) правок в main.rs"
