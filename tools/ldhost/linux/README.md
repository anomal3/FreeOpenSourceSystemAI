# Исходники драйверов Linux

Здесь лежат **неизменённые** файлы ядра Linux, которые собираются в драйвер-хост `ldhost` поверх слоя `../compat`.

- **Версия:** тег `v6.12` (файл `VERSION`) из https://github.com/torvalds/linux (то же, что архив `linux-6.12.tar.xz` на kernel.org). Все драйверы здесь - из одного тега; обновление тега - для всех сразу.
- **Лицензия:** GPL-2.0-only (как у ядра Linux: `COPYING` - файл ядра; полный текст GPL-2.0 - `../LICENSE`). Авторские права - у авторов файлов, указаны в их заголовках (`SPDX-License-Identifier: GPL-2.0`, `Copyright(c) 1999 - 2006 Intel Corporation`).
- **Берётся только нужное:** каталог драйвера целиком, раскладка путей - как в дереве Linux (`drivers/net/ethernet/intel/e1000/...`). Заголовки ядра (`include/linux/...`) **не** копируются: их заменяет свой слой `../compat/include`.
- **Какие модули собираются:** `MODULES` (строка на модуль; список исходников берётся из `Makefile` каталога, как у Kbuild).

| Модуль | Каталог | Файлы | Проверено |
|---|---|---|---|
| `e1000` | `drivers/net/ethernet/intel/e1000` | `Makefile`, `e1000.h`, `e1000_ethtool.c`, `e1000_hw.c`, `e1000_hw.h`, `e1000_main.c`, `e1000_osdep.h`, `e1000_param.c` | QEMU `-device e1000` (82540EM), сценарий `ldhost-e1000` |

SHA-256 файлов `e1000` (v6.12):

```text
789af8834dcf4d8251226a976c665143100da5e48967f5b6e9afd305b4ff1bae  Makefile
b210b51829faf870d4b6563d2f82afb6c6ae33fad95ea7a4858bb404d32fd872  e1000.h
b120b1fcbceede9811cffdb1be4e72867456a8bc3eb3cf067799de6fb68c9ec2  e1000_ethtool.c
ef8b207d22cac4560e71196077a9e1f50f697ad86e4f79bf1e68caf57d96a298  e1000_hw.c
e3c8b99f42b640c98560341017474978ca0c23452dc0754eb63fc67009380ea3  e1000_hw.h
cbf3e1c7443bbb9d51e299bb6d017d08c99dd9ba3aa5c58383deefab7b8d5c60  e1000_main.c
14ee85dc1070095ded89a137c791082f7dc3b30b036c177de179220f3d1b72a7  e1000_osdep.h
25a3debe1be12609f76d347043f6e160376d344f54d72e9b5cf17bbd5d2fec7c  e1000_param.c
```

Править эти файлы нельзя: всё, чего драйверу не хватает, дописывается в `../compat`. Как добавить следующий драйвер - `../README.md`, раздел «Как добавить драйвер Linux».


## Проводные драйверы (13.12)

| Модуль | Каталог | Проверено |
|---|---|---|
| `e1000e` | `drivers/net/ethernet/intel/e1000e` | QEMU `-device e1000e`, сценарий `ldhost-e1000e` |
| `igb` | `drivers/net/ethernet/intel/igb` | QEMU `-device igb`, сценарий `ldhost-igb` |
| `bnx2`, `tg3` | `drivers/net/ethernet/broadcom` (только `bnx2.*`, `tg3.*`, `Makefile`) | сборка |
| `alx` | `drivers/net/ethernet/atheros/alx` | сборка |
| `atl1c` | `drivers/net/ethernet/atheros/atl1c` | сборка |
| `sky2` | `drivers/net/ethernet/marvell` (только `sky2.*`, `Makefile`) | сборка |
| `r8169` | `drivers/net/ethernet/realtek` (только `r8169*`, `Makefile`) | сборка |
| `realtek` (PHY) | `drivers/net/phy` (только `realtek.c`, `Makefile`) | сборка |
| (`igc`) | `drivers/net/ethernet/intel/igc` | лежит, не собирается (см. `../README.md`) |

SHA-256 (v6.12, сверено с `linux-6.12.tar.xz`):

```text
e3ef5f336bd380eadcd87f66cd44a28ecc546b8f1266a5f4ab90bd7d3a044978  drivers/net/ethernet/atheros/alx/Makefile
0ac6445e832c3413be3887917203699139ec05553270c5006b5a33ba5e2a158d  drivers/net/ethernet/atheros/alx/alx.h
81a568f17c736bcc8dbd0db1775e7d4877c2f063f74ee11754d320664b4ecb00  drivers/net/ethernet/atheros/alx/ethtool.c
bf9ac0fa98031523e05d5d62c08ee116fd4a437f66538c95eac18adda10ff89b  drivers/net/ethernet/atheros/alx/hw.c
fcc0306b37382cf8e2f75eafb6bd8696a4a5e360110e5cfe800485f4eebe55aa  drivers/net/ethernet/atheros/alx/hw.h
a1c53a58a68aa9f3b5e56fc2cae2febab695af5707547154c822601fca895851  drivers/net/ethernet/atheros/alx/main.c
88a23ab8e6fe814efe81910bd8806f5988d367a628458154edaebdf4ccbe4902  drivers/net/ethernet/atheros/alx/reg.h
99c33337084a1f1c7064f16a469fd6d24d3fa8c480d19a33e3d26c639c5d9994  drivers/net/ethernet/atheros/atl1c/Makefile
7bf670f562fe584682674f3299d6882e53030d0b5c9e40e7c3fa5a8485c3fb75  drivers/net/ethernet/atheros/atl1c/atl1c.h
fe3c5f30e18b76354cab36311b7f3ccc51b30d1168a1396430483b13c7b121ab  drivers/net/ethernet/atheros/atl1c/atl1c_ethtool.c
501366fd4c79911570731ab06004847066d78bbffca83f7c796234edf15f6984  drivers/net/ethernet/atheros/atl1c/atl1c_hw.c
27509f517a6b6181be8d562d18dd8106fd2ac7000bdd338ae0f7ee13102800a5  drivers/net/ethernet/atheros/atl1c/atl1c_hw.h
fefc6218f18e203c03459be3440a5af8e7fddea072770a67b6d49d7cd6f9e56f  drivers/net/ethernet/atheros/atl1c/atl1c_main.c
37086213304cc879644f45cbf7ec170c9e7f24ad238c9f1f9372b5dd254b7e8c  drivers/net/ethernet/broadcom/Makefile
b163d3d935e8f2c0fc6afedac37dca6f2ff2c17a7765381a871b287843cff245  drivers/net/ethernet/broadcom/bnx2.c
a2cd98166f04cdd93b5bf16b51a51102b8f2217bbfb7712753a06915c1e31d9b  drivers/net/ethernet/broadcom/bnx2.h
54161b0931cae7c1ba38934a92d87839053ce11e4fd6641fc968c64ea2776772  drivers/net/ethernet/broadcom/bnx2_fw.h
b9c8ff3927100f3b4768898144caf1f5c8c94591c1ea33b2c40745e1850a7d16  drivers/net/ethernet/broadcom/tg3.c
d763c979e75be1a1a33e3c361fa4e71d87bd53de896822a5c2deb8fdca4eb9ff  drivers/net/ethernet/broadcom/tg3.h
9de87341a098b53d2e1bd49f273b9702ef91185729a57d5fc2b4c7f25bec7e50  drivers/net/ethernet/intel/e1000e/80003es2lan.c
9ed1e0a2d99b2c3ee5c687ccecc77895bb22e5326381dcf7828847a844e3703c  drivers/net/ethernet/intel/e1000e/80003es2lan.h
b900361ee762bce852b6283fd636cc1c94736f1175736628d473eaecb1e3320d  drivers/net/ethernet/intel/e1000e/82571.c
0a2450cae941b014b86a31af2f3ced25330038c722fadd1b8acb405d1950ae38  drivers/net/ethernet/intel/e1000e/82571.h
78707ef3a8df95617650845b1e54a5569e463f1360f3e0f225f5d79f2628fb2c  drivers/net/ethernet/intel/e1000e/Makefile
2279b9e9b409174f13caffb0289be530acb4671343316b70bdb4fad0e44f21f0  drivers/net/ethernet/intel/e1000e/defines.h
66b4970457417fd71eb203045f21a01a74c4da268f5e07f474b2cfe3e202ca11  drivers/net/ethernet/intel/e1000e/e1000.h
8c5ed67b92407c4550c034f74b69ee9b923d9942f37ac3698b1ee7afc715b602  drivers/net/ethernet/intel/e1000e/e1000e_trace.h
169958c0d4e35a5886a8e00b3b0266d388452723e2a54be1704bf0851fcb44c4  drivers/net/ethernet/intel/e1000e/ethtool.c
dc445129685c031290c5fc3993397acaee5db935350050b538cf071f9957c615  drivers/net/ethernet/intel/e1000e/hw.h
23c41b300e7e5d1d48e6c2a52f6deeeb5c344d19d4b30c42dcd6ff2b438832c4  drivers/net/ethernet/intel/e1000e/ich8lan.c
f3ba061deb8c9092fcec7f8b5fd3b106591d1137deda01b2814cac9744636800  drivers/net/ethernet/intel/e1000e/ich8lan.h
fdd818bdd55bacf0b1e624e65468da90fe86b3474e8c497c95c71cf80be89314  drivers/net/ethernet/intel/e1000e/mac.c
777da9f0d17de07a19980bd6028169d7b3638be0f742760f54c033c252f8303d  drivers/net/ethernet/intel/e1000e/mac.h
bb66d36d470c503df247eebf0d2c976ec3d72197d788cc2caa6cd6a5aeee7737  drivers/net/ethernet/intel/e1000e/manage.c
96d855151edf4822f841abcb098e6efc5341d6cdfc35e7a8f37938e74b40082a  drivers/net/ethernet/intel/e1000e/manage.h
283cbcb0754a322e7df569ee676de7a9c4f8606590da19e3f478c02846ec26b0  drivers/net/ethernet/intel/e1000e/netdev.c
1fdc4aa0ad6b8f1e749cc9712a9f32524c01b47c5cbec2abb3db155169a08e8d  drivers/net/ethernet/intel/e1000e/nvm.c
b6714f02335fbfd864b364b44b6a8c8176bf947f965faed479f4db15bc1e9ec7  drivers/net/ethernet/intel/e1000e/nvm.h
49cfaa11457b101626230d8a5c70cca82e29ddada54641284674863543c703fb  drivers/net/ethernet/intel/e1000e/param.c
9be29547dd94354cfd5b55160ca36c1b5ffef49ffd14294f6defb0b3d04c81ad  drivers/net/ethernet/intel/e1000e/phy.c
08ad67fb4d47bc9bcf985cad117f84571ab0498057347b2a7187c27a9639a022  drivers/net/ethernet/intel/e1000e/phy.h
49f9e48926f5548495ab0718c54838edc3b9b0dfe0b18f0d31a91caffab9caa7  drivers/net/ethernet/intel/e1000e/ptp.c
d88b2d94c0e44ea791b01a9958788bd43993f39e41fa19a102313fef5420c45f  drivers/net/ethernet/intel/e1000e/regs.h
73811841b5e2aa0b9001f0c62a7104895ce741114164acc68ef04f5eb7b134ec  drivers/net/ethernet/intel/igb/Makefile
e7b16347d46e970d18e991b509689db5a47bb9e5591e3a2d4a3acd561ebf0ec6  drivers/net/ethernet/intel/igb/e1000_82575.c
f7a063f4a44accf006b898a58d28ddfd6a7bab85ec43b568b6471f832021b700  drivers/net/ethernet/intel/igb/e1000_82575.h
4c33369c68d5b6f7d0a350ead02bc766be3fee76cd7bb9e2ef07f3cae2527e33  drivers/net/ethernet/intel/igb/e1000_defines.h
addee814ac22664a4eeacbfd37ae3ab86d2575e91f59fd25332f81e0a9e1d43c  drivers/net/ethernet/intel/igb/e1000_hw.h
6a439a03453eebacf40641e306c4e7e47c1e2fe4701791ecd0e12e9373379d4d  drivers/net/ethernet/intel/igb/e1000_i210.c
b31e29eb25800099f6e57de85f2164b1a58562ba41b1640bd348d28578ffd8a1  drivers/net/ethernet/intel/igb/e1000_i210.h
48983fb7a36f4b015abc73a35436debecc92f56906a00bd82062a59f43ac310c  drivers/net/ethernet/intel/igb/e1000_mac.c
120a5ca65c2ded8ddc52d0a1e9151a1fdeee039868ea8b56ee6d8cc40808ef1b  drivers/net/ethernet/intel/igb/e1000_mac.h
88779ff43059bd460bd8205517ca428857aa452bc5e7b27948187ebd6a74d5df  drivers/net/ethernet/intel/igb/e1000_mbx.c
d01856746a560812ee7d5ff7b61cc61d674a51120138f3aede89fcb1d7077439  drivers/net/ethernet/intel/igb/e1000_mbx.h
0d3fa0ffad23e685a2bf535aac7f1ecfd057b04d7148c0d32d2b63c82dcba315  drivers/net/ethernet/intel/igb/e1000_nvm.c
755f92931f37c9a97e38710bd009ada4b027d0c59c107bd39c12fb3c984fdff5  drivers/net/ethernet/intel/igb/e1000_nvm.h
62a15ecb53ae95efe1222281aefdaa05011f7788891db2f8b9e61249834ff8f1  drivers/net/ethernet/intel/igb/e1000_phy.c
e2a7c7f7bcf997dc02bf463ba6f84c4faac6f1368991c1473a448cdd073a5843  drivers/net/ethernet/intel/igb/e1000_phy.h
9a52706c34114a6e03bdefa83adee5224c5052514017282875eb22b8b17bb269  drivers/net/ethernet/intel/igb/e1000_regs.h
e4ce3e0194e90dc2f118b63cc7a81251f534af5277ea99fbd2464c9206c78c84  drivers/net/ethernet/intel/igb/igb.h
d26a13bfab8ce35d21ecc60de643ff117abc231c1de912e62e458bb53baf17c5  drivers/net/ethernet/intel/igb/igb_ethtool.c
5609770fbfe4b2de347652e4d4d3ef6e4e3a4086bed20c9f713c5281b164e6ed  drivers/net/ethernet/intel/igb/igb_hwmon.c
02d70acc747b5dbedb229dad4ec09e0bc1988dda4c43f46dbb914965efa62e6e  drivers/net/ethernet/intel/igb/igb_main.c
2b7205f171b53d2e382f11cf28c8cab328e4e4cd1585209f9d62dff04ad5026b  drivers/net/ethernet/intel/igb/igb_ptp.c
52fa84978a3c1303c1945e979dd79151b4ba504233a0b9860f8a21250362e6cd  drivers/net/ethernet/intel/igc/Makefile
ee23eba3040e68d57cda95e1217c65380cb6cfb82a09af35633e2d0debfdccdf  drivers/net/ethernet/intel/igc/igc.h
40693e0241a98ebbec6a42b8304050b8c6be34a30721df2ca741a73e2013ed4b  drivers/net/ethernet/intel/igc/igc_base.c
9117d7dd912ccb8457336cb99e3f5213ab63ab45fc502e17938e1ac42f57472d  drivers/net/ethernet/intel/igc/igc_base.h
f78ba005e163d6eaa91e43a09088f273a7cc6a77fbefd8b427256688e31edb67  drivers/net/ethernet/intel/igc/igc_defines.h
2fd343dd0fbff884e57264d98d2e91c657d07b7fb3f3e9383409aca2e7b3e650  drivers/net/ethernet/intel/igc/igc_diag.c
839e685a1b621a39c63fbd91268a4f0254a41822120bda4b9af053b311ae573c  drivers/net/ethernet/intel/igc/igc_diag.h
3199aa26b1b245f5d54b06a90b0e938018a10846957fc8df1c1a2f8726f36f02  drivers/net/ethernet/intel/igc/igc_dump.c
e297e12458a21ce3b23129b5a1e9aea6b4bf4494fe9e0edd14f8ca5aaf2c19fc  drivers/net/ethernet/intel/igc/igc_ethtool.c
631f7efd61a4eca177033c69204161125fcfbf4544a3ac4e337f6e24c3c6f2d9  drivers/net/ethernet/intel/igc/igc_hw.h
b9340ff35856146df04e0aa360f87b13ad99734ba3896fa844455b55a0827549  drivers/net/ethernet/intel/igc/igc_i225.c
5530f99f0413554dc789ed7d9fca27bf2b660896bc2d8db77e37c3f35ffb974a  drivers/net/ethernet/intel/igc/igc_i225.h
6a259c04854e63f881854b6052a5713985a3bebca07cec29f6dc757428705315  drivers/net/ethernet/intel/igc/igc_leds.c
b038ec0ec22843fae44a10b950be830c3091857367bfa958ba45aa3eed256ccc  drivers/net/ethernet/intel/igc/igc_mac.c
c0343e80285dd63b2d01177c27727da0ecfde336f4f9176b79f973f84bbad561  drivers/net/ethernet/intel/igc/igc_mac.h
2578b86408c31b00b802edcf508a84cdcd888453c53d55d18801de084f38f809  drivers/net/ethernet/intel/igc/igc_main.c
6de7a1bba933eba73a0fc59a9fda598250ca71ce0962eb84a0d84104d8f2f0cc  drivers/net/ethernet/intel/igc/igc_nvm.c
1591e1e7b4271adb8d5283ed353102d0c7f0a6f00583bee16cde506ae4b32569  drivers/net/ethernet/intel/igc/igc_nvm.h
5a30b77f6f0d368eead9383991bb7e54bf24cd5dd3881517fe1729528583d3ca  drivers/net/ethernet/intel/igc/igc_phy.c
23f14ce1e1190a07c05b742622112fe3f10298d7f9036137a453ccc264de9153  drivers/net/ethernet/intel/igc/igc_phy.h
c12d03c3113f4c7f42450a9abc1ecb1642e784ce51396972d0b1eabb41783d7f  drivers/net/ethernet/intel/igc/igc_ptp.c
a71400016d05233bb570581a130b7a5b6cbab70c457a5637510cb7f734e54530  drivers/net/ethernet/intel/igc/igc_regs.h
7813e6428d8ba77ca7ae701aebf011fbbe052301379a0e33ea0a476ef287a617  drivers/net/ethernet/intel/igc/igc_tsn.c
4660c4e1e54f18c4d7741eec5e9373fa7065793fb13e89214fa45995eb38d7c3  drivers/net/ethernet/intel/igc/igc_tsn.h
b89a063659e3a29eda4e225621c8696b6ddd06aabfee29e07054fd0803960ed8  drivers/net/ethernet/intel/igc/igc_xdp.c
0aea61b77459979aa260e9fd69f4ebf5ea4f12ecd17ccc25135dcf04e0837521  drivers/net/ethernet/intel/igc/igc_xdp.h
834c70d5447d4a0aca68fa19fd52ffd22a45219dc1a2878984d2f73984612e34  drivers/net/ethernet/marvell/Makefile
14be33aece156e4de651ff6be622ded5c76fd944b0da49d70781200a811ce8e6  drivers/net/ethernet/marvell/sky2.c
5a4e48ab08fddff99a9514035d0628a5b1a91705bbe00de6da26565feb49a14b  drivers/net/ethernet/marvell/sky2.h
f99296226241df317457b07b29e37307506846949fe4ac88b2f224b4bef1b502  drivers/net/ethernet/realtek/Makefile
0caa32bf62eae054150f858d20d02e0da4b4aff8635e238b306cd6cf42056a2f  drivers/net/ethernet/realtek/r8169.h
95d3ab823a5874495a75a23bba912804eb1c940fe33876d8292ae68582cc87a2  drivers/net/ethernet/realtek/r8169_firmware.c
d3ccb59f6f0eefd714d1aa7e7b475b42c4951fcad12c1e241be0037f1955c94a  drivers/net/ethernet/realtek/r8169_firmware.h
1a28b21e32518dfe0c16b108aa3d9a5df1625952607d12ac1c4b3fd2ff5d9d1f  drivers/net/ethernet/realtek/r8169_leds.c
c7d8ba27d0266db93d5177388b95a688d825ec7244e674a5fd2f2f10d74a0417  drivers/net/ethernet/realtek/r8169_main.c
3462237a279ecaf29fc14d5021d68e6aeb45e0123493e3e9e200c64c1944b84b  drivers/net/ethernet/realtek/r8169_phy_config.c
9962d397431c71f73909ee8adeed4eb455f03b6a638f62638c771f696a2f5bfd  drivers/net/phy/Makefile
0cb29edc739e7eff9323be96e7fc51f587ff9c767bbd3992d3f7ff9ba9117d79  drivers/net/phy/realtek.c
```

## Wi-Fi: Atheros ath9k (20.12)

Собираются только в Wi-Fi-хост (`MODULES.wifi`, `FOSSAI_LDHOST_WIFI=1`). Файлы - без изменений из `linux-6.12` (сверены с `build/linux-src` побайтно); из каталога взяты только собираемые `.c` и заголовки, которые они включают (без `debug*.c`, `trace.c`, AHB, USB `htc_*`/`hif_usb*`/`wmi*`, BT coex `mci.c`/`btcoex.c`/`ar9003_mci.c`/`ar9003_aic.c`).

| Модуль | Каталог | Сборка | Проверено |
|---|---|---|---|
| `ath` | `drivers/net/wireless/ath` (`main.c regd.c hw.c key.c dfs_pattern_detector.c dfs_pri_detector.c`, заголовки, `Makefile`, `Kconfig`) | `ath-objs` (без `CONFIG_ATH_DEBUG`, `CONFIG_ATH_TRACEPOINTS`) | сборка |
| `ath9k_hw` | `drivers/net/wireless/ath/ath9k` | `ath9k_hw-y` + `CONFIG_ATH9K_PCOEM` (`ar9003_rtt.c`) | сборка |
| `ath9k_common` | `drivers/net/wireless/ath/ath9k` | `ath9k_common-y` | сборка |
| `ath9k` | `drivers/net/wireless/ath/ath9k` | `ath9k-y` + `CONFIG_ATH9K_PCI` (`pci.c`) | сборка |
| (заголовок) | `include/linux/ath9k_platform.h` | интерфейсный заголовок (его включают `init.c`, `hw.c`, `eeprom.c`) | - |

Kconfig сборки (`../compat/include/ldhost/kmore.h`): `CONFIG_ATH_COMMON`, `CONFIG_ATH9K_HW`, `CONFIG_ATH9K_COMMON`, `CONFIG_ATH9K`, `CONFIG_ATH9K_PCI`, `CONFIG_ATH9K_PCOEM`; выключены DEBUGFS, AHB, BTCOEX_SUPPORT, CHANNEL_CONTEXT, RFKILL, DFS_CERTIFIED, WOW, DYNACK, HWRNG, TX99. Чего не хватило слою - `../compat/include/ldhost/wdrv.h`, `../compat/src/wdrv.c`.

## Wi-Fi: Realtek rtw89 (20.12)

Собираются только в Wi-Fi-хост (`MODULES.wifi`, `FOSSAI_LDHOST_WIFI=1`). Каталог `drivers/net/wireless/realtek/rtw89` - без изменений из `linux-6.12` (сверен с `build/linux-src` побайтно, 90 файлов): все `.h`, `Makefile`, `Kconfig` и все `.c`, кроме `debug.c` (только с `CONFIG_RTW89_DEBUG`) и `wow.c` (только с `CONFIG_PM`); USB/SDIO в v6.12 у rtw89 нет.

| Модуль | Сборка | Чипы (PCI id `10ec:`) | Проверено |
|---|---|---|---|
| `rtw89_core` | `rtw89_core-y` (`core.c mac80211.c mac.c mac_be.c phy.c phy_be.c fw.c cam.c efuse.c efuse_be.c regd.c sar.c coex.c ps.c chan.c ser.c acpi.c util.c`) | - | сборка |
| `rtw89_pci` | `rtw89_pci-y` (`pci.c pci_be.c`) | - | сборка |
| `rtw89_8851b`, `rtw89_8851be` | `-objs` | RTL8851BE (`b851`) | сборка |
| `rtw89_8852a`, `rtw89_8852ae` | `-objs` | RTL8852AE (`8852`, `a85a`) | сборка |
| `rtw89_8852b_common`, `rtw89_8852b`, `rtw89_8852be` | `-objs` | RTL8852BE (`b852`, `b85b`) | сборка |
| `rtw89_8852bt`, `rtw89_8852bte` | `-objs` | RTL8852BE-VT (`b520`) | сборка |
| `rtw89_8852c`, `rtw89_8852ce` | `-objs` | RTL8852CE (`c852`) | сборка |
| `rtw89_8922a`, `rtw89_8922ae` | `-objs` | RTL8922AE (`8922`) | сборка |

Kconfig сборки (`../compat/include/ldhost/kmore.h`): `CONFIG_RTW89_CORE`, `_PCI`, чипы `8851B(E) 8852A(E) 8852B_COMMON 8852B(E) 8852BT(E) 8852C(E) 8922A(E)`; выключены `RTW89_DEBUG`/`DEBUGMSG`/`DEBUGFS`, `PM` (WoWLAN). Чего не хватило слою - `../compat/include/ldhost/wdrv.h` (раздел rtw89), `../compat/include/ldhost/pci.h`. Прошивки - пакет `ldhost-wifi-firmware` (`xtask/src/ldwififw.rs`).

## Wi-Fi: MediaTek mt76 (20.12)

Собираются только в Wi-Fi-хост (`MODULES.wifi`, `FOSSAI_LDHOST_WIFI=1`). Каталог `drivers/net/wireless/mediatek/mt76` - без изменений из `linux-6.12` (сверен с `build/linux-src` побайтно, 62 файла): в корне `Kconfig`, `Makefile`, заголовки ядра mt76/connac/mt792x и собираемые `.c`; `mt7921/` и `mt7925/` - `Kconfig`, `Makefile`, заголовки, общая часть и PCI. Не взяты: USB/SDIO (`usb*.c`, `sdio*.c`, `mt7921/sdio*.c`, `*/usb.c`), `testmode.c` (`CONFIG_NL80211_TESTMODE`), `mt792x_acpi_sar.c` (`CONFIG_ACPI`), остальные чипы (mt76x0/x2, mt7603, mt7615/mt7663, mt7915, mt7996). Плюс `include/linux/soc/mediatek/mtk_wed.h` (v6.12): без `CONFIG_NET_MEDIATEK_SOC_WED` - структура и заглушки.

| Модуль | Сборка | Чипы (PCI id) | Проверено |
|---|---|---|---|
| `mt76` | `mt76-y` + `pci.o` (`mmio util trace dma mac80211 debugfs eeprom tx agg-rx mcu wed pci`) | - | сборка |
| `mt76_connac_lib` | `mt76-connac-lib-y` (`mt76_connac_mcu mt76_connac_mac mt76_connac3_mac`) | - | сборка |
| `mt792x_lib` | `mt792x-lib-y` (`mt792x_core mt792x_mac mt792x_trace mt792x_debugfs mt792x_dma`) | - | сборка |
| `mt7921_common`, `mt7921e` | `mt7921-common-y`, `mt7921e-y` | MT7921 (`14c3:7961`, `14c3:0608` AMD RZ608), MT7920 (`14c3:7920`), MT7922 (`14c3:7922`, `0b48:7922`, `14c3:0616` AMD RZ616) | сборка |
| `mt7925_common`, `mt7925e` | `mt7925-common-y`, `mt7925e-y` | MT7925 (`14c3:7925`, `14c3:0717`) | сборка |

Имена Kbuild с дефисом не идентификаторы C - объекты перечислены в строках `MODULES.wifi`. Kconfig сборки (`../compat/include/ldhost/kmore.h`): `CONFIG_MT76_CORE`, `MT76_CONNAC_LIB`, `MT792x_LIB`, `MT7921_COMMON`, `MT7921E`, `MT7925_COMMON`, `MT7925E`; выключены LEDS, WED, TESTMODE, ACPI, HWMON. Чего не хватало слою - `../compat/include/ldhost/wdrv.h` (раздел mt76: kthread, page_pool, USB/SDIO и дерево устройств «нет»), `../compat/src/wdrv.c`, `../compat/include/ldhost/time.h` (`schedule()`, `wake_up_process()`). Прошивки - пакет `ldhost-wifi-firmware` (`xtask/src/ldwififw.rs`, `mediatek/*`, `LICENCE.mediatek`).

## Wi-Fi: Qualcomm Atheros ath10k (21.12)

Собираются только в Wi-Fi-хост (`MODULES.wifi`, `FOSSAI_LDHOST_WIFI=1`). Каталог `drivers/net/wireless/ath/ath10k` - без изменений из `linux-6.12` (скопирован из `build/linux-src`, 45 файлов): `Kconfig`, `Makefile`, собираемые `.c` (`mac debug core htc htt htt_rx htt_tx txrx wmi wmi-tlv bmi hw p2p swap ce pci`) и заголовки, кроме шин, которые не берутся (`sdio.h`, `usb.h`, `snoc.h`, `qmi*.h`); `ahb.h` нужен `pci.h` (без `CONFIG_ATH10K_AHB` - заглушки). Не взяты: `ahb.c`, `sdio.c`, `usb.c`, `snoc.c`, `qmi*.c`, `debugfs_sta.c`, `spectral.c`, `testmode.c`, `thermal.c`, `leds.c`, `coredump.c`, `wow.c`, `trace.c`. Общая библиотека `ath` - та же, что у ath9k.

| Модуль | Сборка | Чипы (PCI id) | Проверено |
|---|---|---|---|
| `ath10k_core` | `ath10k_core-y` + `CONFIG_ATH10K_CE` (`ce.o`) | - | сборка |
| `ath10k_pci` | `ath10k_pci-y` (`pci.o`) | QCA988x (`168c:003c`, `0777:11ac` Ubiquiti), QCA6174/QCA6164 (`168c:003e`, `168c:0041`), QCA9377 (`168c:0042`), QCA99x0 (`168c:0040`), QCA9888 (`168c:0056`), QCA9984 (`168c:0046`), QCA9887 (`168c:0050`) | сборка |

Kconfig сборки (`../compat/include/ldhost/kmore.h`): `CONFIG_ATH10K`, `CONFIG_ATH10K_CE`, `CONFIG_ATH10K_PCI`; выключены AHB, SDIO, USB, SNOC, DEBUG/DEBUGFS, TRACING, `NL80211_TESTMODE`, SPECTRAL, THERMAL, LEDS, `DEV_COREDUMP`, `PM` (WoWLAN). Чего не хватило слою - `../compat/include/ldhost/wdrv.h` (раздел ath10k), `../compat/src/wdrv.c` (`strlcat`). Прошивки - пакет `ldhost-wifi-firmware` (`xtask/src/ldwififw.rs`, `ath10k/*`, `LICENSE.QualcommAtheros_ath10k`).

## Wi-Fi: Realtek rtlwifi (21.12)

Собираются только в Wi-Fi-хост (`MODULES.wifi`, `FOSSAI_LDHOST_WIFI=1`). Каталог `drivers/net/wireless/realtek/rtlwifi` - без изменений из `linux-6.12` (скопирован из `build/linux-src`, 244 файла): корень без `usb.c`/`usb.h`; `btcoexist` без `halbtc8822bwifionly.*` (Makefile его не собирает); `rtl8192c`, `rtl8192ce`, `rtl8192se`, `rtl8192d`, `rtl8192de`, `rtl8723com`, `rtl8723ae`, `rtl8723be`, `rtl8188ee`, `rtl8192ee`, `rtl8821ae` целиком. Не взяты USB-чипы `rtl8192cu`, `rtl8192du`.

| Модуль | Сборка | Чипы (PCI id `10ec:`) | Проверено |
|---|---|---|---|
| `rtlwifi` | `rtlwifi-objs` (`base cam core debug efuse ps rc regd stats`) | - | сборка |
| `rtl_pci` | `rtl_pci-objs` (`pci.o`) | - | сборка |
| `btcoexist` | `btcoexist-objs` | - | сборка |
| `rtl8192c_common`, `rtl8192ce` | объекты в строке, `-objs` | RTL8192CE/8188CE/8191CE (`8191 8178 8177 8176`) | сборка |
| `rtl8192se` | `-objs` | RTL8192SE/8191SE (`8192 8171 8172 8173 8174`) | сборка |
| `rtl8192d_common`, `rtl8192de` | объекты в строке, `-objs` | RTL8192DE (`8193 002b`) | сборка |
| `rtl8723_common`, `rtl8723ae`, `rtl8723be` | объекты в строке, `-objs` | RTL8723AE (`8723`), RTL8723BE (`b723`) | сборка |
| `rtl8188ee` | `-objs` | RTL8188EE (`8179`) | сборка |
| `rtl8192ee` | `-objs` | RTL8192EE (`818b`) | сборка |
| `rtl8821ae` | `-objs` | RTL8821AE (`8821`), RTL8812AE (`8812`) | сборка |

Kconfig сборки (`../compat/include/ldhost/kmore.h`): `CONFIG_RTL_CARDS`, `RTLWIFI`, `RTLWIFI_PCI`, `RTLBTCOEXIST`, `RTL8192C_COMMON`, `RTL8192D_COMMON`, `RTL8723_COMMON`, `RTL8192CE`, `RTL8192SE`, `RTL8192DE`, `RTL8723AE`, `RTL8723BE`, `RTL8188EE`, `RTL8192EE`, `RTL8821AE`; выключены `RTLWIFI_DEBUG`, `RTLWIFI_USB`. Чего не хватило слою - `../compat/include/ldhost/wdrv.h` (раздел rtlwifi: `local_save_flags`, `abs_diff`). Строки стоят после rtw88: id, который объявят оба, достанется rtw88 (первый зарегистрированный драйвер). Прошивки - пакет `ldhost-wifi-firmware` (`xtask/src/ldwififw.rs`, `rtlwifi/*`, `LICENCE.rtlwifi_firmware.txt`; `rtl8192eefw.bin` - ссылка WHENCE на `rtl8192eu_nic.bin`, список `LINKS`).

## Wi-Fi: Intel iwldvm (21.12)

Собирается только в Wi-Fi-хост (`MODULES.wifi`, `FOSSAI_LDHOST_WIFI=1`). Каталог `drivers/net/wireless/intel/iwlwifi/dvm` - без изменений из `linux-6.12` (24 файла: скопированы из `build/linux-src`, там концы строк CRLF - приведены к LF; SHA-256 сверены с тегом v6.12 на github.com/torvalds/linux): `Makefile`, все `.c`, кроме `led.c` (`CONFIG_IWLWIFI_LEDS`) и `debugfs.c` (`CONFIG_IWLWIFI_DEBUGFS`), и все `.h`. Остальной `iwlwifi` (`cfg/1000.c 2000.c 5000.c 6000.c`, таблица `pcie/drv.c`) уже лежал - его включает `CONFIG_IWLDVM`.

| Модуль | Сборка | Карты (PCI id `8086:`) | Проверено |
|---|---|---|---|
| `iwlwifi` | `CONFIG_IWLMVM CONFIG_IWLDVM` (+ `cfg/1000.o 2000.o 5000.o 6000.o`) | все из `iwl_hw_card_ids` | `ldhost-wifi-hwsim` (без Intel) |
| `iwldvm` | объекты `dvm/*.o` в строке (`main rs mac80211 ucode tx lib calib tt sta rx eeprom power scan rxon devices`) | 5100 (`4232 4237`), 5300 (`4235 4236`), 5350 (`423a 423b`), 5150 (`423c 423d`), 6200/6300 (`422b 422c 4238 4239`), 6205 (`0082 0085`), 1030 (`008a 008b`), 6230 (`0090 0091`), 6250 (`0087 0089`), 6150 (`0885 0886`), 1000 (`0083 0084`), 100 (`08ae 08af`), 130 (`0896 0897`), 2200 (`0890 0891`), 2230 (`0887 0888`), 6235 (`088e 088f`), 105 (`0894 0895`), 135 (`0892 0893`) | сборка |

Kconfig сборки (`../compat/include/ldhost/kmore.h`): `CONFIG_IWLDVM`; выключены `IWLWIFI_LEDS`, `IWLWIFI_DEBUGFS`. Чего не хватило слою - `../compat/include/ldhost/wdrv.h` (раздел iwldvm: `be64_to_cpup`, `kelvin_to_celsius`/`celsius_to_kelvin`). Прошивки - пакет `ldhost-wifi-firmware` (`xtask/src/ldwififw.rs`, `intel/iwlwifi/iwlwifi-*.ucode` в `firmware/` без каталога, `LICENCE.iwlwifi_firmware`).

SHA-256 (v6.12):

```text
7101ef57b4fc80494ef265908dd4bf2ae84d124e4797886bbe32018137413ab0  drivers/net/wireless/intel/iwlwifi/dvm/Makefile
3ece9b50b4afcdfc56c87a692169731f3990b7dec5afad89d46845c87ebc0f71  drivers/net/wireless/intel/iwlwifi/dvm/agn.h
a8287623f2c6e18228fa81f62e3e2567d81a65328d8ae08f5441d85faffa2514  drivers/net/wireless/intel/iwlwifi/dvm/calib.c
156931a85aeefcf76cc64435d023a24ce1ea3efc9f35ccb6988ca8a442650778  drivers/net/wireless/intel/iwlwifi/dvm/calib.h
1983bad32c455a6146fb48a83af79b24122e96576e6aee4643734c295ab81858  drivers/net/wireless/intel/iwlwifi/dvm/commands.h
0a6bda3495ef9adecdb7f1da39449c872f7e533c8dd73a1130052f47242c0f82  drivers/net/wireless/intel/iwlwifi/dvm/dev.h
4e9edc5d594b8df2cf97332f352c3d7743e99ca2ad17e05c582b60fb8f967af5  drivers/net/wireless/intel/iwlwifi/dvm/devices.c
7c2bb2e7161b1bd80546658875509e0fdb69370b2a565dd6446bb61110a353ca  drivers/net/wireless/intel/iwlwifi/dvm/eeprom.c
b2a475ebb64a846b352725b34cc26bac97abc72ce2e108ee0971d88fb7c36d97  drivers/net/wireless/intel/iwlwifi/dvm/led.h
e3d5efb07ec3445864d82a16f88a479d85a440cba9f57ae7a577efd5df1a0368  drivers/net/wireless/intel/iwlwifi/dvm/lib.c
a9e09b7899eafad77a53024d4340e20f729eee698566d7b8722908bba2a3711e  drivers/net/wireless/intel/iwlwifi/dvm/mac80211.c
05ea058993ba1f8d2fa0deb4d90194198b2a171fe668f4b12f96fe1705975d28  drivers/net/wireless/intel/iwlwifi/dvm/main.c
992764942e9691ca6268980721b300c22acce465e32d021bbb05b0a0c4b6e953  drivers/net/wireless/intel/iwlwifi/dvm/power.c
b7a1d55226b503b0afa66307d43306f93ca109eea8d6f09fe68e581a60d85aac  drivers/net/wireless/intel/iwlwifi/dvm/power.h
fd745ed7c63f575f6085ac7f8e4e87ee2cdaa150d4201468748c020604a6f1bc  drivers/net/wireless/intel/iwlwifi/dvm/rs.c
d711c94e0f2fceb196eca46d3d4b3b1b2cda79a67295d254892b657e573a0a03  drivers/net/wireless/intel/iwlwifi/dvm/rs.h
2e46bc0c9de0f255936583f1917672dff6cdc9341cda11eb8cbe7b96404f570b  drivers/net/wireless/intel/iwlwifi/dvm/rx.c
d9378963115678839f8dc6da4c6b2c4486826cf8212824e4b3be9ba783f61a18  drivers/net/wireless/intel/iwlwifi/dvm/rxon.c
bb4d457076be2d3d533c018d827d64218338d8131bb9aa4a824280773321d47d  drivers/net/wireless/intel/iwlwifi/dvm/scan.c
5bc45e3db5b5e8075dd179678195896d497e95b83f14e73f85f5f819a682c0f0  drivers/net/wireless/intel/iwlwifi/dvm/sta.c
5372e9d1dd447df352b78000fe6d22d360faaaac446369deabb0d942908159c3  drivers/net/wireless/intel/iwlwifi/dvm/tt.c
75209913b9f3aae2f766c4c8c8cf03a003149f52ddc23ec7c61c63d3bea7dc1c  drivers/net/wireless/intel/iwlwifi/dvm/tt.h
1fc54cccef0e2fa70cc20763a080fc5dafb59caf38bd87fe5573bd5ef5a0162a  drivers/net/wireless/intel/iwlwifi/dvm/tx.c
87990f8854c61745ace4a3e3a8a14bd057c9432acc7efd60e900a0a143c05576  drivers/net/wireless/intel/iwlwifi/dvm/ucode.c
```
