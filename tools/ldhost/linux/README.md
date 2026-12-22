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
## Wi-Fi: Broadcom brcmfmac (21.12)

Собираются только в Wi-Fi-хост (`MODULES.wifi`, `FOSSAI_LDHOST_WIFI=1`). Каталог `drivers/net/wireless/broadcom/brcm80211` - без изменений из `linux-6.12` (68 файлов: скопированы из `build/linux-src`, там концы строк CRLF - приведены к LF; SHA-256 сверены с тегом v6.12 на github.com/torvalds/linux): `Kconfig`, `Makefile`; `brcmutil/` (`Makefile`, `utils.c`, `d11.c`); `include/` (7 заголовков); `brcmfmac/` - `Kconfig`, `Makefile`, собираемые `.c` и все заголовки, кроме `sdio.h` и `usb.h`; из `wcc/`, `cyw/`, `bca/` - `Makefile`, `core.c`, `vops.h`. Не взяты: `brcmsmac/`, `sdio.c`, `bcmsdh.c`, `usb.c`, `bcdc.c`, `fwsignal.c` (SDIO/USB), `debug.c` (`CONFIG_BRCMDBG`), `tracepoint.c`, `of.c`, `dmi.c`, `acpi.c`, вендорные `module.c` (части встроены). Плюс интерфейсные заголовки тега в `include/`: `linux/bcma/bcma_regs.h`, `linux/ssb/ssb_regs.h`, `linux/mmc/sdio_ids.h`, `linux/platform_data/brcmfmac.h`, `linux/bcm47xx_nvram.h` (без `CONFIG_BCM47XX_NVRAM` - заглушки). `linux/bcma/bcma.h` - свой в слое (`../compat/include/linux/bcma/bcma.h`: номера ядер бэкплейна и биты chipcommon), настоящий тянет весь драйвер шины bcma.

| Модуль | Сборка | Чипы (PCI id `14e4:`) | Проверено |
|---|---|---|---|
| `brcmutil` | объекты в строке (`utils.o d11.o`: Makefile пишет `brcmutil-objs =`) | - | сборка |
| `brcmfmac` | `brcmfmac-objs` + `CONFIG_BRCMFMAC` (`wcc/core.o cyw/core.o bca/core.o`, как при `=y`), `CONFIG_BRCMFMAC_PROTO_MSGBUF` (`commonring.o flowring.o msgbuf.o`), `CONFIG_BRCMFMAC_PCIE` (`pcie.o`) | BCM4350 (`43a3`), 4354 (`4354`), 4355 (`43dc`, `4355`*), 4356 (`43ec`), 43567/43570 (`43d3 43d9 aa31`), 4358 (`43e9`), 4359 (`43ef`), 43602 (`43ba 43bb 43bc aa52`), 4364 (`4464`), 4365 (`43ca 43cb 43cc`, `4365`*), 4366 (`43c3 43c4 43c5`), 4371 (`440d`), 43596 (`4415`), Apple 4377/4378/4387 (`4488 4425 4433`) | сборка |

\* только с подсистемой `14e4:4355`/`14e4:4365`; таблица сверяет и класс (0x0280).

Kconfig сборки (`../compat/include/ldhost/kmore.h`): `CONFIG_BRCMUTIL`, `CONFIG_BRCMFMAC`, `CONFIG_BRCMFMAC_PROTO_MSGBUF`, `CONFIG_BRCMFMAC_PCIE`; выключены `BRCMFMAC_SDIO`, `BRCMFMAC_USB`, `BRCMFMAC_PROTO_BCDC`, `BRCMDBG`, `BRCM_TRACING`, `OF`, `DMI`, `ACPI`. `-I $(src)/../include` Makefile-ов xtask берёт из `ccflags-y` (`xtask/src/ldhost_c.rs`, `makefile_includes`), четыре `core.c` различает имя объекта с подкаталогом. Чего не хватило слою - `../compat/include/ldhost/wdrv.h` (раздел brcmfmac: `EBADE`, `strsep`/`strreplace`/`skip_spaces`/`strchrnul`/`strnstr`, `pci_err`, `dev_get_platdata`, `platform_driver_probe`, `kstrtou8_from_user`), `../compat/src/wdrv.c`, поле `coredump` в `struct device_driver`, `../compat/include/linux/kmod.h`. Прошивки - пакет `ldhost-wifi-firmware` (`xtask/src/ldwififw.rs`, `brcm/brcmfmac*-pcie.bin`, `LICENCE.broadcom_bcm43xx`; 4356/43570 - файлы Cypress под именами-ссылками WHENCE, `LICENCE.cypress`).

SHA-256 (v6.12):

```text
0bf7381b92a15ff0109fe8ce2a2638d8d4e198210a5d933ec1f74ef33d667d53  drivers/net/wireless/broadcom/brcm80211/Kconfig
8a5ff43aee9f1d230a30a54634f294b6678932a1b3581ba97241dc2062a7f2f2  drivers/net/wireless/broadcom/brcm80211/Makefile
bcf68063fb3d3d3659bf7c166dfe1da7bf54353247c925578e961b3446175648  drivers/net/wireless/broadcom/brcm80211/brcmfmac/Kconfig
fba4e66e491186c5fdd295d81602a83abc5f8b827a104f9910fe6aa9214f815f  drivers/net/wireless/broadcom/brcm80211/brcmfmac/Makefile
6c39522eb3de877fcd9970e5931f89118f75d0894d2dc049ca7be602725e52d2  drivers/net/wireless/broadcom/brcm80211/brcmfmac/bca/Makefile
525a8d8c27b5980241966e93e7ee252d1e4ad1d2be2ce8b257a761707dcc6d21  drivers/net/wireless/broadcom/brcm80211/brcmfmac/bca/core.c
4c8bc4a10d463cd4f9494745da61706044e7b30b782af0b8d0338a4cab08f60a  drivers/net/wireless/broadcom/brcm80211/brcmfmac/bca/vops.h
98aca9e796804b6cd0f15c490370c674bbdb2b1be84e3210c0a657a14afc6fea  drivers/net/wireless/broadcom/brcm80211/brcmfmac/bcdc.h
cd3e7a906f0286ee5b50f3312c5ef280a71488904f1525a3a084b23e4f633d06  drivers/net/wireless/broadcom/brcm80211/brcmfmac/btcoex.c
2be4914926e397f223564af45b31cf350bd5d9f67c1494752f9148ae41607bee  drivers/net/wireless/broadcom/brcm80211/brcmfmac/btcoex.h
0390e2d78c3548a8c453afa2c057de4b22528e580ff93487501b9850b7f98dd4  drivers/net/wireless/broadcom/brcm80211/brcmfmac/bus.h
6a284e7a99a6ff113fdb4cc654f9012415c703360e77bc09286c4da863201965  drivers/net/wireless/broadcom/brcm80211/brcmfmac/cfg80211.c
4d2fea920263192a9acdc435db729d54b2564636ff1c2de809300ca132b5da9f  drivers/net/wireless/broadcom/brcm80211/brcmfmac/cfg80211.h
35e56e8a52efe0c4257138f7ac7bd41ccb2c2422ca5b121ea2fb91bb9b0b7f19  drivers/net/wireless/broadcom/brcm80211/brcmfmac/chip.c
cb6ffbc01bfd35629acfaf87daa8f5a6ef4f9ce4f4f393c19b05c2bd18ff791e  drivers/net/wireless/broadcom/brcm80211/brcmfmac/chip.h
ac1ddcb0c33196a67fc4df5cd96310c96865096b58e446806eed7e72bb95b28a  drivers/net/wireless/broadcom/brcm80211/brcmfmac/common.c
85862f3beab95d048fecb2b25f78a6c81b59411839d35f445508f62c954fd0f8  drivers/net/wireless/broadcom/brcm80211/brcmfmac/common.h
4a5a5ac64da90251b1a6a24262d421f47c3ab365d58a95633bdf7380a3472473  drivers/net/wireless/broadcom/brcm80211/brcmfmac/commonring.c
b2899336d680ca868536b25d1601ae99325ab66aaf1c565b4e638c71827b7369  drivers/net/wireless/broadcom/brcm80211/brcmfmac/commonring.h
30f196c6b803034e1bc1feb5844cab45e995153634ffb7697fd6f16bc941cd85  drivers/net/wireless/broadcom/brcm80211/brcmfmac/core.c
c1bba3a720d997f12ac4691e8f1a861c05e459bb582a3a489cfc7e84f4bd9351  drivers/net/wireless/broadcom/brcm80211/brcmfmac/core.h
4778fece953ca85f9d9e46a5f8edc1fa23139e09afcb043929ac1778dde4e6ca  drivers/net/wireless/broadcom/brcm80211/brcmfmac/cyw/Makefile
8f38b97fbdfa1617110a6b90d20cb62e63e46b1d2c7ba30cf2468ce0924b1850  drivers/net/wireless/broadcom/brcm80211/brcmfmac/cyw/core.c
003495b3c00879aa9e0f32085d2eeb42f318cffbe202c8ed6b2c94848aad99ac  drivers/net/wireless/broadcom/brcm80211/brcmfmac/cyw/vops.h
05baaf3bf1d6d3364482b5f139555d4fb9b1b4c0379ad91853696ee3b05063bb  drivers/net/wireless/broadcom/brcm80211/brcmfmac/debug.h
e0ba8d8628cfe4fa0632946e408a1978a9ca77a3101f780fab053f1cef5153e1  drivers/net/wireless/broadcom/brcm80211/brcmfmac/feature.c
6ac518de142552073f6283d9ae02161400ff49ef200ba81e293235329e93c284  drivers/net/wireless/broadcom/brcm80211/brcmfmac/feature.h
fe7fda445945401f605b133eabd40a7aa48fa23373eadcbc16364f7edccd4326  drivers/net/wireless/broadcom/brcm80211/brcmfmac/firmware.c
166e4115f3d25e27526d94e04322286228e33ae2b6c983985c1d6d2a56c40123  drivers/net/wireless/broadcom/brcm80211/brcmfmac/firmware.h
6b90cbb432c14a0e4df4dcb1e9f4c0451997823fba975fd3dd231906bda62fca  drivers/net/wireless/broadcom/brcm80211/brcmfmac/flowring.c
4b8c494a06a911f3a01c45aa42e4cb93a53aac78cab644288996a27420200925  drivers/net/wireless/broadcom/brcm80211/brcmfmac/flowring.h
670a6b425de01e0dfb7b7d10320d2426592ef4ce351ff82e30c1e4c75057bb0f  drivers/net/wireless/broadcom/brcm80211/brcmfmac/fweh.c
29fc2d186a905807f7c5ba0d8d348cfa7715afe311cc07c06e8d9af65fcf417a  drivers/net/wireless/broadcom/brcm80211/brcmfmac/fweh.h
1ba05bb9a089f6da2e7cdc863473c6168e2443e5c97d9e4906a94bde8bb202a9  drivers/net/wireless/broadcom/brcm80211/brcmfmac/fwil.c
9c2f30d3f8c8b678649c9884610bbcaae3a6304a02d5eea061213d05f58cfd64  drivers/net/wireless/broadcom/brcm80211/brcmfmac/fwil.h
fa2f1b88f6b33c92a39a86bf4cfda9f368cf025347e03cf4614de9d7be46456d  drivers/net/wireless/broadcom/brcm80211/brcmfmac/fwil_types.h
51f14e634a8bf96de8d31a4861064038f9755daa1df6be80ef4e391b5e0c1966  drivers/net/wireless/broadcom/brcm80211/brcmfmac/fwsignal.h
0b495cc8e5287c1f24b1ae411f0d74c6c0bbe491a866c1982f6a0d0eb616a7c1  drivers/net/wireless/broadcom/brcm80211/brcmfmac/fwvid.c
912f537b680ff26d7bd991496d1ba02241134a930887133d2550c52794f9e135  drivers/net/wireless/broadcom/brcm80211/brcmfmac/fwvid.h
d4d4e75ba50fcd669b93fd9d8c7a21d72086f98bed5a3d89ca67490f51fc0909  drivers/net/wireless/broadcom/brcm80211/brcmfmac/msgbuf.c
982683ed0fe0d984acbac405e1e5a9fe84fe0b1c54a9ab793c5961df8c3c9519  drivers/net/wireless/broadcom/brcm80211/brcmfmac/msgbuf.h
baacd163130d7bb9219f74aafeedc306cfb85a3f18e949de52c8cff95a917381  drivers/net/wireless/broadcom/brcm80211/brcmfmac/of.h
af6b02b20ec49fc675f62b88992da0822d0be68eb17865fec0f2cdb579d7ab49  drivers/net/wireless/broadcom/brcm80211/brcmfmac/p2p.c
53ddd5be1c28b118d0faa2dc1204a96c8dfcca1b2d587900bd5a4e24f6d92ba8  drivers/net/wireless/broadcom/brcm80211/brcmfmac/p2p.h
695404a3bc5bfab013b72a1d905451d6d116e774f4c926562d746ad87ad3e7be  drivers/net/wireless/broadcom/brcm80211/brcmfmac/pcie.c
5d48671dc3226f929b813a0f48038d51a9a1b7de29711f41954fc4b6ce48680b  drivers/net/wireless/broadcom/brcm80211/brcmfmac/pcie.h
995a7c936261e36f9728f78d4de5d0057b4b100f126f7cf6a22f7cc411d02c6f  drivers/net/wireless/broadcom/brcm80211/brcmfmac/pno.c
190211270b7ab6f92dc63acde26c2cb87aedc1774f98eafe6953e4f583f94512  drivers/net/wireless/broadcom/brcm80211/brcmfmac/pno.h
cc1e10c665025493434978fb86d31d22a12a5d997e247c4bea98011e3d27494d  drivers/net/wireless/broadcom/brcm80211/brcmfmac/proto.c
1c815ae635b0aa6434861be03d44eb715a4c6c359f4c9b834566c4de8944e081  drivers/net/wireless/broadcom/brcm80211/brcmfmac/proto.h
1e76ac445913a9a77bf1d2fb501144048394125b638f831fb12ba4e406799932  drivers/net/wireless/broadcom/brcm80211/brcmfmac/tracepoint.h
3ddfd4441d70028324e92e91d2c2dd78d708bf5ed7f26194fb150c5189fe6414  drivers/net/wireless/broadcom/brcm80211/brcmfmac/vendor.c
24b201a75470706ceb47d4526db2b246aef7b89c17ec864eb7dfd7042841928f  drivers/net/wireless/broadcom/brcm80211/brcmfmac/vendor.h
c5d3e784b7629c9af24ee00bb133047baa6439e47893252e6514b64c38713e37  drivers/net/wireless/broadcom/brcm80211/brcmfmac/wcc/Makefile
aff28cf21674307ef7f179927f572c1947e1b7eb74f79b77a9a734f5a12281a6  drivers/net/wireless/broadcom/brcm80211/brcmfmac/wcc/core.c
1197bea9205d535c10fbd63dd498e92c2eae882e1392aa5a0e9a66c555d11788  drivers/net/wireless/broadcom/brcm80211/brcmfmac/wcc/vops.h
ff938acbe02c36881a51f83ca93e0265122edbb346fc8ca958946768e5dbb994  drivers/net/wireless/broadcom/brcm80211/brcmfmac/xtlv.c
6e2d62dda30960e008bd29c2cd9b5f9b9a20884014f65f6b32d3b9f32f912983  drivers/net/wireless/broadcom/brcm80211/brcmfmac/xtlv.h
de13f08a2ba4deb7305d8ce587fa6fbca3d90a216fa831b3c532297b26eefe79  drivers/net/wireless/broadcom/brcm80211/brcmutil/Makefile
2f0d5cdc730d2c44899d2e9e198a1ced86ed1d99ad730a2d97a7a4833b84c37b  drivers/net/wireless/broadcom/brcm80211/brcmutil/d11.c
ed34c600de6e952234b278d7c8b8d05ec4790c0e1dec2ea2a86e5b3bfaa5b0a1  drivers/net/wireless/broadcom/brcm80211/brcmutil/utils.c
794a3157c718348bdf62385bfca90e58094b1edb16dac0a54284b730f81adf78  drivers/net/wireless/broadcom/brcm80211/include/brcm_hw_ids.h
1ed2dcc37d792957f2f722b38f6ac1688d210f83316ddacc53a107b7cc3cfe0d  drivers/net/wireless/broadcom/brcm80211/include/brcmu_d11.h
b033458f10401bde6e2ef1c14f64f137f15c0858c8df934f22718e248201d478  drivers/net/wireless/broadcom/brcm80211/include/brcmu_utils.h
e768af55936c75aa9e8cc679b9c6c0bd199b3b0e08dad8bd15792f9596517423  drivers/net/wireless/broadcom/brcm80211/include/brcmu_wifi.h
1e7e449c3e54b725c6b7dc8ef1dfd8a4b8a5027941b496a1f211b36b4cfe1ddf  drivers/net/wireless/broadcom/brcm80211/include/chipcommon.h
80568f1354dd96c0dbd49f64939e652d9d25d12a2d54c890068bf64eda23466a  drivers/net/wireless/broadcom/brcm80211/include/defs.h
7b74ceaf8afce6ec9c79f9f3053c5120d6e68a61c41f19a8cb6084a65046fbfa  drivers/net/wireless/broadcom/brcm80211/include/soc.h
f35de15858b68caafd910ef84c70660f89629de5a2d9856846263bf32ec19731  include/linux/bcm47xx_nvram.h
5738adb64c2ca9396cabc197e4525667016747aa4a3beed3037f2e954f8c7023  include/linux/bcma/bcma_regs.h
26a7853e7eee97104bda55f1d64fb3e381aa6632d20e7097252713c005c1c358  include/linux/mmc/sdio_ids.h
5126ea2a9752d6a34153e375c10835f54f1db0cb2b1505bf244d2e76358e49ff  include/linux/platform_data/brcmfmac.h
0dae88c2296d4fcbf7e0b4664b5f3ab00b11a7f3b4011ce0635408868f634e44  include/linux/ssb/ssb_regs.h
```

## Wi-Fi: Broadcom brcmsmac на шине bcma (21.12)

Собираются только в Wi-Fi-хост (`MODULES.wifi`). Из тега v6.12 (SHA-256 сверены с `linux-6.12.tar.xz` kernel.org; `brcmsmac/` - из `build/linux-src`, CRLF -> LF): `drivers/net/wireless/broadcom/brcm80211/brcmsmac/` целиком (без изменений; `led.c` не собирается - нет `CONFIG_BRCMSMAC_LEDS`), `drivers/bcma/` - `Kconfig`, `Makefile`, `bcma_private.h`, `scan.h` и собираемые `main.c scan.c core.c sprom.c driver_chipcommon.c driver_chipcommon_pmu.c driver_chipcommon_b.c driver_pci.c driver_pcie2.c host_pci.c` (без SoC-хоста, flash, GPIO, MIPS, GMAC, PCI host mode); заголовки `include/linux/bcma/*.h` (кроме `bcma_soc.h`; `bcma_regs.h` уже был), `include/linux/ssb/ssb.h` и `ssb_driver_{chipcommon,extif,mips,pci}.h` (`bcma.h` берёт `struct ssb_sprom`), `include/linux/bcm47xx_wdt.h`, `include/linux/cordic.h` (ISC), `include/linux/platform_data/brcmnand.h`. Свой `compat/include/linux/bcma/bcma.h` убран: brcmfmac теперь видит настоящий.

| Модуль | Сборка | Чипы (PCI id `14e4:`) | Проверено |
|---|---|---|---|
| `bcma` | `CONFIG_BCMA_HOST_PCI CONFIG_BCMA_DRIVER_PCI`, `ids=` - в `drives` только карты brcmsmac | шина: PCI-мост чипа, ядра бэкплейна, chipcommon/PMU, SPROM/OTP, ядро PCIe | сборка |
| `brcmsmac` | весь `brcmsmac-y` (с `phy/`) | BCM4313 (`4727`, `4313`), BCM43224 (`4353`, `0576`, `a8d8`), BCM43225 (`4357`) | сборка |

Таблица PCI `bcma` называет и чужие карты: b43 (4331, 4358, 4359, 43a9, 43aa), только `wl` (4360, 43a0, 43b1, BCM43142 `4365` Dell/HP/Foxconn) - слово `ids=` строки `MODULES.wifi` (`xtask/src/ldhost_c.rs`) оставляет в `drives` пакета только карты, которые знает `brcms_c_chipmatch_pci`. Kconfig (`kmore.h`): `CONFIG_BCMA`, `CONFIG_BCMA_HOST_PCI`, `CONFIG_BCMA_DRIVER_PCI`, `CONFIG_BRCMSMAC`. Слой: маленькое ядро драйверов (`struct bus_type` с `match/probe/remove`, `driver_register`, `device_add` связывают устройства шины и драйверы в любом порядке - `compat/src/kmore.c`), `fs_initcall` по имени функции (`wnet.h`: у bcma их два), `module_exit` без точки с запятой, `bcma_device_id`/`ssb_device_id`, OF «нет», `int_sqrt`, свой CORDIC (`cordic_calc_iq`, `compat/src/wdrv.c`), `EIDRM`. Прошивки - `brcm/bcm43xx-0.fw`, `brcm/bcm43xx_hdr-0.fw` в `ldhost-wifi-firmware` (`LICENCE.broadcom_bcm43xx`).

SHA-256 (v6.12):

```text
ad2701d8f56634a3157d0c7eb8582922d2f152b9c59be7d2d2b6c3507eb62217  drivers/bcma/Kconfig
3bc4ab9dbcf1991c648402dd9d3006258c65f13409b52b029fef9b2ff6cbe141  drivers/bcma/Makefile
443557825485265ef1297b754ff977ed7cf06eab9bcf84331d2e0458a29bd199  drivers/bcma/bcma_private.h
a98c3cd149970b014f63a86409f585bed71cddbc9b211faac3335a1fe10127ad  drivers/bcma/core.c
495e87b475a4a5b3e1f5e908e1bd7d1259abb52b64197e076e99d12b5fe2f3a6  drivers/bcma/driver_chipcommon.c
eb6977652a50e41c52763930ed24af3c84b4c43b50b3ba94e9af4e4b8307a9b4  drivers/bcma/driver_chipcommon_b.c
0e3be71bd4213268606984a4bb6c10fd4eee8be8ad44f5af284f3baf4e8fd68d  drivers/bcma/driver_chipcommon_pmu.c
775c42bcc929c07151bf9fac3aeb72a8585e9362b89c934045c94e83d108a8fc  drivers/bcma/driver_pci.c
803678ddafa1dbd8c4b0fb11c7f71b9803b57fb8721202e056df72283dba893c  drivers/bcma/driver_pcie2.c
4ca982d917f65ba6c3f9e06edcbbd77abf9094b9cd4aae5d55fed1971acc3428  drivers/bcma/host_pci.c
cf4b8b3d2557f4c55f4634dc6a1791958c4a748ee4e6e0be89f86df4878133e6  drivers/bcma/main.c
5d0f52df69e544392e9e6efb6e2909850918c12f18dc8f2466ebcc9fcd233fd2  drivers/bcma/scan.c
4b2dff724d39df4404e7a21a07769554d875fe403cb1109304f9df98e080bd07  drivers/bcma/scan.h
b27ea54201c722d764ad9b1dbf777cfe4e7e0744f3ca441872df38944ce9aba5  drivers/bcma/sprom.c
7deb6d790f3155b1689c694d7adb9a753e36dd823e7c7f99943767c3fdea9315  drivers/net/wireless/broadcom/brcm80211/brcmsmac/Makefile
895658966ed0348c6cde7f9707c38b37845fccea74220c8a1807ca6e4658a917  drivers/net/wireless/broadcom/brcm80211/brcmsmac/aiutils.c
11ae42f20c3af5f71d308dc49826757d46090c16ab372f216b37f523f1bea260  drivers/net/wireless/broadcom/brcm80211/brcmsmac/aiutils.h
dee7899cc12da9af30934abc9f455930cc54c576323a27e30531d3ed47c1b5ea  drivers/net/wireless/broadcom/brcm80211/brcmsmac/ampdu.c
26d3dc57b767ed1a56dd6d80add0ec95d755d66ed1bfbe7efb300d640bf3e0aa  drivers/net/wireless/broadcom/brcm80211/brcmsmac/ampdu.h
5a0bb0974cb380affe086829f41eb658358fdca2e6e0d6588908b8bfa4a2c970  drivers/net/wireless/broadcom/brcm80211/brcmsmac/antsel.c
b4647b12724755c89cebb514fbbab7291f8fb278822b012d246cb5a175013c72  drivers/net/wireless/broadcom/brcm80211/brcmsmac/antsel.h
e7795bc7a40e1b2f9f79f0f342b59f1800c350cd04ce457c7d984c069c9174d8  drivers/net/wireless/broadcom/brcm80211/brcmsmac/brcms_trace_brcmsmac.h
a9470e64e75713f167169306813185a7c6af5462af9eca0655aca7773cf7de19  drivers/net/wireless/broadcom/brcm80211/brcmsmac/brcms_trace_brcmsmac_msg.h
b60725fc02c0f2cffe4f8396f2789a157017cac60066d443be42a121375db046  drivers/net/wireless/broadcom/brcm80211/brcmsmac/brcms_trace_brcmsmac_tx.h
fc322430639d2b5fdcf483a1e452788f65d1ba48cd22473ceb8a6f35d8121237  drivers/net/wireless/broadcom/brcm80211/brcmsmac/brcms_trace_events.c
450706195ef88a6170536bf1e391752079219d8284217ec63af1b5bcf6aac9e6  drivers/net/wireless/broadcom/brcm80211/brcmsmac/brcms_trace_events.h
3e88c886f18d466f015ba048e7f66bda40d2f1031c9d9be66f9d60b510e8916c  drivers/net/wireless/broadcom/brcm80211/brcmsmac/channel.c
6bb7dd194995401dc372daf7d6d81609747a9b7f3b875680b677ff5510d36588  drivers/net/wireless/broadcom/brcm80211/brcmsmac/channel.h
4fcb03bded6a20b1ecb91e2614199e30496e05ae51c023a28b40f85014734e9e  drivers/net/wireless/broadcom/brcm80211/brcmsmac/d11.h
c00fef428adbfceb95f7f1fd5b8eba8188787ea8e9b2a167edc3a34af48898e6  drivers/net/wireless/broadcom/brcm80211/brcmsmac/debug.c
654ee1d788f568e57a92b4d956346cd52e2d32d73b98aff5c6b533258c5c3778  drivers/net/wireless/broadcom/brcm80211/brcmsmac/debug.h
9728b391004be86a76b715947061b95dcd0072b5660d6c388105ce29a763706b  drivers/net/wireless/broadcom/brcm80211/brcmsmac/dma.c
af00a51162d2c7e7f8b838a3da3edecd0b3c5c594b8fab139a9ae2292e71d9c8  drivers/net/wireless/broadcom/brcm80211/brcmsmac/dma.h
5aa5dd3c1a75cd7dae9f785d60f341cf864845863f4a4bfdb988bed60a0bbf94  drivers/net/wireless/broadcom/brcm80211/brcmsmac/led.c
1dfb4784311f981aaf8fdbc4f1e2cffe9acfc1402098b420bfc052fcd0187f34  drivers/net/wireless/broadcom/brcm80211/brcmsmac/led.h
46afa5b61080a5c448823c3cfeb73b64f3eebdc6303d1af740fde409037e0d0b  drivers/net/wireless/broadcom/brcm80211/brcmsmac/mac80211_if.c
bf871e3802df616625aec901c9acd9784f5758cc375f77e16225637d70124b26  drivers/net/wireless/broadcom/brcm80211/brcmsmac/mac80211_if.h
464812fc6e8d142f05bdd88284211c4e33ef0d11f9766be3e59ff65b8b011ac4  drivers/net/wireless/broadcom/brcm80211/brcmsmac/main.c
9291c1809db6f8d209d8caf090b2eba041d1ee16e44a0f773eb16610f4477a96  drivers/net/wireless/broadcom/brcm80211/brcmsmac/main.h
372905dfca2fcc354e63faaad81af4f83ac72ae747789669e274faeab510cc13  drivers/net/wireless/broadcom/brcm80211/brcmsmac/phy/phy_cmn.c
7d5432cc6cee861b8a4e5b8d6b43b6b297870964b9fbf0ea29191ed4cab555e3  drivers/net/wireless/broadcom/brcm80211/brcmsmac/phy/phy_hal.h
36d3c0352c3cd717b522187224927cb6dae10a4edce6301ff942c892c3495d60  drivers/net/wireless/broadcom/brcm80211/brcmsmac/phy/phy_int.h
dca39a97e450f93e1301c15c096a34de3f40fe53a25470599256e5fe919bf1ef  drivers/net/wireless/broadcom/brcm80211/brcmsmac/phy/phy_lcn.c
82cc028594e343610c5183d07aacc4b82f72acdd68e7268e396197c27a9ca56f  drivers/net/wireless/broadcom/brcm80211/brcmsmac/phy/phy_lcn.h
1fbb33c4c7bf7d0e70cc0b78aa4796ecd93f51f027dbd547d79917ea016c6512  drivers/net/wireless/broadcom/brcm80211/brcmsmac/phy/phy_n.c
4eabc9a0109e4691f2cb9531e5324a82f9f53562ae428ada627739107591e7b2  drivers/net/wireless/broadcom/brcm80211/brcmsmac/phy/phy_qmath.c
291e3b0f32b3c0e3b6b0e5fbbbe0aff2688ef3a9be793614acdd1213cfc94856  drivers/net/wireless/broadcom/brcm80211/brcmsmac/phy/phy_qmath.h
9c2b416480e6bcf55efbae409b83901ef2120eb9479d6453c1b44daa4068ac18  drivers/net/wireless/broadcom/brcm80211/brcmsmac/phy/phy_radio.h
1ecb672937ef44898667584248cb22c69e7fe021d83c04c4bd8d0c59da2212ff  drivers/net/wireless/broadcom/brcm80211/brcmsmac/phy/phyreg_n.h
9b1028943e3717a0b5d71852855a9e4e2f79df88b6d5f17df4984d0107efc93a  drivers/net/wireless/broadcom/brcm80211/brcmsmac/phy/phytbl_lcn.c
7ab6d833720e0a202ebd0a989bd7a166d4a5607209239c7ebab5c0fe1fc928cc  drivers/net/wireless/broadcom/brcm80211/brcmsmac/phy/phytbl_lcn.h
32a0b50f2577fb27a13299e09c8879675c83c188b42f5a8e87baaccbfad84721  drivers/net/wireless/broadcom/brcm80211/brcmsmac/phy/phytbl_n.c
9a0bb4049fe76e48109fcdbf474294a97ffa34a0fdb6b10259094925ea602eec  drivers/net/wireless/broadcom/brcm80211/brcmsmac/phy/phytbl_n.h
ead0d0e97f1123f568aa85b385fc2288d54d98085d5671af8d37a2bdeb2be371  drivers/net/wireless/broadcom/brcm80211/brcmsmac/phy_shim.c
2227c465e0e54c52693ea27081866027a7950eb7caa03b8ec18771b66d742a9f  drivers/net/wireless/broadcom/brcm80211/brcmsmac/phy_shim.h
7267ac769bd7755720fee295e3bf8e0f7f7694b42f88a82e76d2ad2a475a35b8  drivers/net/wireless/broadcom/brcm80211/brcmsmac/pmu.c
064bc90318c1bb097439e79569402968401b58652bf3f4e7d886e53a31e4b58f  drivers/net/wireless/broadcom/brcm80211/brcmsmac/pmu.h
404d9d58c23867204ab3e1527ab4464986f9d8b96f2d9e6ade07cba99bf305ed  drivers/net/wireless/broadcom/brcm80211/brcmsmac/pub.h
9ba156e753aaebf9a9ac7f2bdc46e5d89e2f5ded5036d44f162eaa80c4cfd9c9  drivers/net/wireless/broadcom/brcm80211/brcmsmac/rate.c
edf4ca92fb7188c6d8b55e78bf428447ed5694e06eec5ed7cb989c6ce84d6241  drivers/net/wireless/broadcom/brcm80211/brcmsmac/rate.h
db10e9f031a82233086f2c2d9d10203c28c79bb5849c50f6dd0ec32a260396ce  drivers/net/wireless/broadcom/brcm80211/brcmsmac/scb.h
460ae07b17e4775f99bd97c0145c8e133d92823e68ee69d37614f7c9a68398fb  drivers/net/wireless/broadcom/brcm80211/brcmsmac/stf.c
0c80efb5f5ec1d4e22b63dda54c080d8cf724d54e064d30a56dc7fae8f363007  drivers/net/wireless/broadcom/brcm80211/brcmsmac/stf.h
1132d346140e4e699b3bf6028e82ca3402bc97938af9add52f5dca9760c2c92a  drivers/net/wireless/broadcom/brcm80211/brcmsmac/types.h
f008de611a676f9bdb9a1c5ff9c5f32ed60d45cd7fb433efc9e96dd13b08885a  drivers/net/wireless/broadcom/brcm80211/brcmsmac/ucode_loader.c
080da8bd3bdc1a19694a49eba0385fafa1fe2249ae3cf5ca6a66c7119d4270ca  drivers/net/wireless/broadcom/brcm80211/brcmsmac/ucode_loader.h
69db8a3343dbef5de49eabeae054a37fdc72bfe38ed8cf771960a73d72683a60  include/linux/bcm47xx_wdt.h
baf5a1fdbbe6ee119fa9179b524e13d2827c1502ed6d6954b67d605b4ab0b2db  include/linux/bcma/bcma.h
a793bcb5ec55760e6018d456f81d58690c9dff33c33cbc89a1a59759b490a058  include/linux/bcma/bcma_driver_arm_c9.h
3278707adf3e93ebdd1cb970495375d59b42a7a22bb4cd701ccb396e2597e83d  include/linux/bcma/bcma_driver_chipcommon.h
0819d0e4781d9a79deb97145a1890a32d4696faf297d9fe486526faf7420cf4f  include/linux/bcma/bcma_driver_gmac_cmn.h
348c45cd33105ef83c577704fa3403d7398980977eee4c55e4a9491542b321f7  include/linux/bcma/bcma_driver_mips.h
622de66d3ff13589ae3933a4af3a6ba8fe0bfa5774fb931900846cf89b151860  include/linux/bcma/bcma_driver_pci.h
ee2df0fc7b1fa04ce475d6dcca6cbacd49df39f4071a3d71188121946cc8b5aa  include/linux/bcma/bcma_driver_pcie2.h
be607773af77b9b24b40bad6c5ac676a5a2c90930d3bbcaa430eede18a3c5428  include/linux/cordic.h
0883434aa045da636c80dc324be5db04059828ad19cf43eee137a73b1ba2e011  include/linux/platform_data/brcmnand.h
cbc58855c45689e1ead62f56f4c7eeb5e489a328f1af0291e30a86d0a250978d  include/linux/ssb/ssb.h
63daccd1ad68b321a229c7b61d3c16eae985c6de9c8a843d663bdcc2e0006eeb  include/linux/ssb/ssb_driver_chipcommon.h
abeeaac4288f228b8ae9f47bd04866b2204fe529fb669056bb94045569924c2d  include/linux/ssb/ssb_driver_extif.h
c8a32c474e79fb613e27884692393af389c015404a1bc997d071d12b6623b544  include/linux/ssb/ssb_driver_mips.h
2552069e0ecbc3febc563fdc7a5191879d5a44203c65eecf0404f0dbc915033c  include/linux/ssb/ssb_driver_pci.h
e1e430ccbd3be73efc5cd224815606c26ef59a373c269a3a2946de1d1d40f585  include/uapi/linux/wireless.h
```

`include/uapi/linux/wireless.h` (типы Wireless Extensions) - для открытой части Broadcom wl (`../broadcom-wl`): `compat/include/linux/wireless.h` подключает его через `#include_next`.

## Кардридеры: MMC-ядро, sdhci-pci, rtsx_pci (22.12)

Хост `ldhost-storage` (`MODULES.storage`, пакет `ldhost-storage`): MMC-ядро Linux (`drivers/mmc/core`, без `block.c`/`queue.c` - вместо `mmc_block` свой мост `../compat/src/blk.c`), `sdhci` + `sdhci-pci` (SD-контроллеры по классу `0805`), `rtsx_pci` (ядро кардридеров Realtek PCIe, MFD) + `rtsx_pci_sdmmc`. Заголовки подсистемы - `include/linux/mmc/*`, `include/linux/rtsx_{pci,common}.h`, `include/linux/mfd/core.h`, `include/trace/events/mmc.h` - из того же тега без правок.

| Модуль | Каталог | Проверено |
|---|---|---|
| `mmc_core` | `drivers/mmc/core` | QEMU `-device sdhci-pci -device sd-card`, сценарий `ldhost-block` |
| `sdhci`, `sdhci_pci` | `drivers/mmc/host` (`sdhci*`, `cqhci.h`) | там же |
| `rtsx_pci` | `drivers/misc/cardreader` (`rtsx_pcr.*`, `rts5*`, `rtl8411.c`) | сборка, `ldhost --claims 10ec:5209` |
| `rtsx_pci_sdmmc` | `drivers/mmc/host/rtsx_pci_sdmmc.c` | сборка |

SHA-256 файлов (v6.12):

```text
42f74ac28ee6940c696013e99e3f72e34aa16ede693375a3528656ff52c2107d  drivers/misc/cardreader/Makefile
8ac8796757aa545841563409161d4c3ac116883423355182aa2eb9890d902737  drivers/misc/cardreader/rtl8411.c
6a4b486a0ba4cd78d80ed08997239e54981ebff7a300f6596fc1bbe5b1f03f54  drivers/misc/cardreader/rts5209.c
54a9a89335b7283c1075f75ebfe53a89cbb4d7e364e3b69a9770151841880201  drivers/misc/cardreader/rts5227.c
135ae6b66649cc6bcf3dc33d9175446e8d5211aa7c9fac81e2b3f695ccc4cf87  drivers/misc/cardreader/rts5228.c
a385d4db05a1aeaf3b2dda34942880b51d1441e817a4dcf04e650cfbbd9eab89  drivers/misc/cardreader/rts5228.h
fd352fcd7ff00a8557ae8eafc57ceaa71ad5a2053aa597059db92edced7fb591  drivers/misc/cardreader/rts5229.c
59977a82718c1b54c71ed0cb67c8ce62a1ac943cce650c1e1d99c3bb63e83809  drivers/misc/cardreader/rts5249.c
a3851e976764537969628e275420af41758506e3cfa377683fb1dd6e5566db4f  drivers/misc/cardreader/rts5260.c
9a1164cffe3254b84174e8f3a08226a0402323a772840b8ebf45bf55a5a6d34c  drivers/misc/cardreader/rts5260.h
e843d953f039672c04951f62680960c6e8d5a912748b01254152a1606116d534  drivers/misc/cardreader/rts5261.c
ac9f62949093505c3b999122232893c6e4ac0abc18c2bc1270dc7c31c528bad7  drivers/misc/cardreader/rts5261.h
dcdcb79654ba43f94629ca8fefbf117579f7d701d7a8e44802f0b1ccf1cac1d2  drivers/misc/cardreader/rts5264.c
8a293474e8be57b0478d7be71b10adc7b8cc94af7b5f4b9fb0e736e927516a15  drivers/misc/cardreader/rts5264.h
68fb18eee5ac81fb4fc89c0be9c9931327736aef4640b4e2fd79523669de4297  drivers/misc/cardreader/rtsx_pcr.c
1795f6356528a6c7313836e27f1a8374099f0bd8e5ba189ea0169ded6936566f  drivers/misc/cardreader/rtsx_pcr.h
597ba07dce6d38da17ac068496e6341c8ae4d4aadbb70bbb45efea0f5264480c  drivers/mmc/core/Makefile
8996a623d36c1051c5633330d3ee8f83867fa00071797c82801bb5e8dcd598b7  drivers/mmc/core/bus.c
bea2339b580d977a468f1421d42db322eae9001dd69ed818b24d94a3f1caf50f  drivers/mmc/core/bus.h
af7288209a62b3c0ffb47490f3f73d0cff1641289348c692e826030608e68ec0  drivers/mmc/core/card.h
c17b20f781a8f630aaf0c9f3bcfeb106838e123bbbf509ad46657b1906e705d0  drivers/mmc/core/core.c
023791e7b61ab939732bb154008819baef5a333e17a3358fa3c49628f80a6927  drivers/mmc/core/core.h
d72e9d095c95e50e33c25f76d91e15d12086670d834664622200c6d4f9768836  drivers/mmc/core/crypto.h
3670eaf5bf60eaade5fb5461266624b6a2f019a2afc5ee08ff8db8d6063d1e0a  drivers/mmc/core/host.c
f64e5d2b7b7e418427d3016ff6e5da18dfe475bc9da5a2a936536215c4b82212  drivers/mmc/core/host.h
0fd7f3f2df4561ccdbfd215bd50c078a2454f1653a8a3f1a77908606a250df96  drivers/mmc/core/mmc.c
4e42bfe626bbad9ae01a4e32bdffe7543eadf6c23ac02c88191a614f8a62f0c4  drivers/mmc/core/mmc_ops.c
5d166e093b627fbe367ee8ff3c5a095c74b59dfcccc48ce14cd39eed096de647  drivers/mmc/core/mmc_ops.h
0be2f4881479e0bdf7b3c5bc48aa825dfe54e4a1ca3dad8ccf3656493d2d15a6  drivers/mmc/core/pwrseq.h
fe1fb358da9b5a9d381a621f31bc92cbe7fbffa5a6b8ed34a46e28f9652eb0f3  drivers/mmc/core/quirks.h
e1f76dc225cc162d6d8f3828061a50477e51f4f97f65735662aafd6d4a2fe9ad  drivers/mmc/core/regulator.c
5ea1db39583424d71a75b47ce6e63c2aa5ace8fe41edc4ab52c599286b58421c  drivers/mmc/core/sd.c
1cc2af546d717c5aa6c160579151a1692eecb1d5cf889c41d0d43e0959d57f29  drivers/mmc/core/sd.h
0875042e7ee9deb24752db74986fb2874cbef649de13b076a012a1d8911123b9  drivers/mmc/core/sd_ops.c
1d88160d957dcda1a85baa027863b9764614c2f67e49c1073ccf1c521eb08773  drivers/mmc/core/sd_ops.h
8d987907e9ec106d3b3eab4b99bd8f368448acd0af62244b486d25205044b5f7  drivers/mmc/core/sdio.c
c76709c59e844a70e359f3e3c3a207c84270c7f7fe859fc9a5466ca8d083c3ba  drivers/mmc/core/sdio_bus.c
90fff82db1ddfb51a507a0034e3b6e655f00ba276505d97e34d61b7902457175  drivers/mmc/core/sdio_bus.h
5ff82f36a6c15fb9bb8836ec54bb53c44a0be9210e898a0db647bc702716d118  drivers/mmc/core/sdio_cis.c
2f1c2c20a5f297b75251306d48bcbc819b7cfb76361341b22bac566b1e85ac6a  drivers/mmc/core/sdio_cis.h
2f9db1b81f01d359faa689fb7609c04d6a9fdd7d833d16e201f74d7201e51e44  drivers/mmc/core/sdio_io.c
fd5785b240e66db8f658eaaedc22cd647535ea305a9179e7f66b9ae2527deabe  drivers/mmc/core/sdio_irq.c
23e6cd52c802263e69e95eacc4054a9afcd751da746ef6fa53f8312f93a7aa29  drivers/mmc/core/sdio_ops.c
d03784b8dae3b5ce7de79a0d3b253756ffa29c3d77fd686bd6af20682530f341  drivers/mmc/core/sdio_ops.h
27ba1d708e3fe8cf6803d775160b4b547c9d9bdab5872e3bf9f5badfc8c7e665  drivers/mmc/core/slot-gpio.c
35237d9f6ec7c01f97cd7f2a864889f33b914bdf090adb12a2df61228367a63e  drivers/mmc/core/slot-gpio.h
e22319406349844945b235dc69f0213f6586878f81735da3dbeb4ea13c5fc16e  drivers/mmc/host/Makefile
4ec437d2e7709adf685bb821b2d8bb9aa63035818ba2b81b54c8875f63b46be7  drivers/mmc/host/cqhci.h
73cc3257562823bd5216f73b02742e0e4d14c9e4b0e92ce6dafc35520cdfe895  drivers/mmc/host/rtsx_pci_sdmmc.c
f6fd45be226640adb257d3a2ab8230bc9cf8c40a88ba13f4a720a42239d9e54c  drivers/mmc/host/sdhci-cqhci.h
335114f8d76ec98c35492b283a0e6d2176fb35734032f7f1f4b22769032e9fb7  drivers/mmc/host/sdhci-pci-arasan.c
1f881b973a7d424f9b02d31fcb84849add981637591d142bb074d4d5e17374e1  drivers/mmc/host/sdhci-pci-core.c
550b33f32e2f514f7eec89620d40dc933642fa9fd1ec8c83d35ad3b05d824a23  drivers/mmc/host/sdhci-pci-dwc-mshc.c
5f708632f26e7e1119dd9bdb889d99c207aa4b0dc77a539396c0fca62f242ef4  drivers/mmc/host/sdhci-pci-gli.c
8381112b6f6754a45e14c56df43fe364083c6de3abe732c03b8b73865ad5bf01  drivers/mmc/host/sdhci-pci-o2micro.c
00e00b7f114cb6d9c458bf2a53ce19a7254d4a0c9ffc6b284eb955ff731276e5  drivers/mmc/host/sdhci-pci.h
362b77b92cab1daacf1585caaea6a3c51c4912dd06b1341f1355d4c70f2efad0  drivers/mmc/host/sdhci.c
07d7cf26124a46c3a3bae77a379b389177b838c98c8febfbcf5c766b8ea956ea  drivers/mmc/host/sdhci.h
b453ddb89ee8069671ac103803c1377b6363013b69850bdb6655de9499e976af  include/linux/mfd/core.h
2b3dc5ad3b10f230a5155fc4b401cf48bdb6e465c379bb84069a440cd6a8ee25  include/linux/mmc/card.h
6e6a0551c2499a00a106add2d13f3187581d9ef702672effe8fdb6c06ee153ee  include/linux/mmc/core.h
a167650e0d02c821d89ebe016290f38378c38b4b8fef366bf4ccca9fc9495597  include/linux/mmc/host.h
50a03b69f2a0c19c7c24d69d5a537fa76defdfc6a9cc7738a1c7d8751bdd5775  include/linux/mmc/mmc.h
7ae8b662b02f756ab782c500c648b42a320a1e43db8d66f5822668c35a18d073  include/linux/mmc/pm.h
4fcb402eb44225ddaafe8a1993daff0e107183f82144be925150548d0c31fae5  include/linux/mmc/sd.h
c2657f975c3f38c5c1071c63c7638913cc227296794010d3745d15e1fe414cbe  include/linux/mmc/sdio.h
35a4f06a40c80d425eb459d00a6fedce6963ab2b5a9c12b386465ebd2d0b6b79  include/linux/mmc/sdio_func.h
6de142c5057c4442ce36fa2fd6965b3b9177b31bd1924237d43e969ddbd345ee  include/linux/mmc/slot-gpio.h
fe2c727bffa4fdcd771636dd207f80329a52b12d4d2b2f949278f005f848b782  include/linux/rtsx_common.h
4dc7225b325a8a06473be33a877734db0f18b7d5e130990b9e59b6ac5399384e  include/linux/rtsx_pci.h
f400133f0699151e96bc2fcebdffb6ce67b143887d214b0259164cced5953114  include/trace/events/mmc.h
```
