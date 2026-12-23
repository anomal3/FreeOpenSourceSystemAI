//! Проверки формата на хосте.
//!
//! Проверяется здесь не Ed25519 — он чужой и проверен, — а **разбор**: то, что
//! написанное сборщиком читается читателем, и то, что подделки отвергаются. Обе
//! ошибки этого рода выглядят на машине одинаково («обновление не встало») и
//! ищутся в подписи, а не в разборе текста.

use crate::drivers::{self, Catalogue};
use crate::index::{self, Index};
use crate::keys::Trusted;

/// Индекс, собранный сборщиком, разбирается разбором.
///
/// Смысл именно в паре: два места пишут и читают один формат, и разойтись они
/// могут молча — на машине это выглядело бы как «сервер отдаёт мусор».
#[test]
fn what_the_builder_writes_the_reader_reads() {
    let text = index::build::render(&[
        index::build::Offer {
            version: "0.3",
            arch: "x86_64",
            file: "freeos-0.3-x86_64.fpk",
            size: 25_165_824,
            sha256: [0x11; 32],
        },
        index::build::Offer {
            version: "0.3",
            arch: "aarch64",
            file: "freeos-0.3-aarch64.fpk",
            size: 25_165_800,
            sha256: [0x22; 32],
        },
    ]);

    let index = Index::parse(&text).expect("индекс разбирается");
    let image = index.image("aarch64").expect("запись для aarch64 есть");
    assert_eq!(image.version, "0.3");
    assert_eq!(image.file, "freeos-0.3-aarch64.fpk");
    assert_eq!(image.size, 25_165_800);
    assert_eq!(image.sha256, [0x22; 32]);

    // Запись первой архитектуры не перетекла во вторую полями.
    let first = index.image("x86_64").expect("запись для x86_64 есть");
    assert_eq!(first.file, "freeos-0.3-x86_64.fpk");
    assert_eq!(first.sha256, [0x11; 32]);

    // Архитектуры, которой в индексе нет, не находится — а не подставляется
    // первая попавшаяся.
    assert!(matches!(index.image("riscv64"), Err(index::Error::NoImage)));
}

/// Отозванный выпуск виден читателю, остальные нет; `revoked=` в записи
/// образа (после `[image]`) отзывом не считается.
#[test]
fn a_revoked_release_is_seen_by_the_reader() {
    let offer = index::build::Offer {
        version: "0.10.3",
        arch: "x86_64",
        file: "freeos-0.10.3-x86_64.fpk",
        size: 1,
        sha256: [0x33; 32],
    };
    let text = index::build::render_with_revoked(&[offer], &["0.10.2", "0.10.3"]);
    let index = Index::parse(&text).expect("индекс разбирается");
    assert!(index.revoked("0.10.2") && index.revoked("0.10.3"));
    assert!(!index.revoked("0.10.4") && !index.revoked("0.10"));
    // Запись образа читается как раньше.
    assert_eq!(index.image("x86_64").expect("запись есть").version, "0.10.3");
    let plain = index::build::render(&[]);
    assert!(!Index::parse(&plain).expect("разбирается").revoked("0.10.3"));
    let sneaky = "format=1\n[image]\nrevoked=9.9\nversion=1\narch=x86_64\n";
    assert!(!Index::parse(sneaky).expect("разбирается").revoked("9.9"));
}

/// Индекс более нового формата отвергается **своим** отказом.
///
/// Не «файл испорчен»: он не испорчен, он новее. Человеку это говорит
/// «обновитесь иначе», а «испорчен» отправило бы его чинить сервер.
#[test]
fn a_newer_format_is_refused_by_name() {
    let text = "format=2\n[image]\nversion=9\n";
    assert!(matches!(Index::parse(text), Err(index::Error::Format(2))));

    let text = "just some text from a captive portal\n";
    assert!(matches!(Index::parse(text), Err(index::Error::NoFormat)));
}

/// Имя файла с путём внутри отвергается.
///
/// Оно приходит из сети и превращается в путь у нас: `../../os-keys` в этом
/// поле означал бы, что индекс волен назвать любой файл на машине.
#[test]
fn a_file_name_with_a_path_in_it_is_refused() {
    let text = "format=1\n[image]\nversion=1\narch=x86_64\nfile=../os-keys\nsize=1\nsha256=00\n";
    let index = Index::parse(text).expect("заголовок разбирается");
    assert!(matches!(index.image("x86_64"), Err(index::Error::Field(_))));
}

/// Подпись индекса проверяется тем же ключом, что стоит в `/os-keys`.
///
/// И **не** проверяется чужим: проверка, которую проходит кто угодно, ничего не
/// доказывает.
#[test]
fn the_index_signature_checks_out_against_the_trusted_file() {
    use ed25519_dalek::{Signer, SigningKey};

    let key = SigningKey::from_bytes(&[7u8; 32]);
    let stranger = SigningKey::from_bytes(&[9u8; 32]);
    let text = index::build::render(&[index::build::Offer {
        version: "0.3",
        arch: "x86_64",
        file: "freeos-0.3-x86_64.fpk",
        size: 16,
        sha256: [0; 32],
    }]);

    let digest = index::digest(text.as_bytes());
    let signature = key.sign(&digest);
    let sig_text = index::build::render_signature(&signature.to_bytes());
    let parsed = index::parse_signature(&sig_text).expect("подпись разбирается");
    assert_eq!(parsed, signature.to_bytes());

    let trusted = Trusted::parse(&alloc::format!(
        "# comment\ned25519 {} working\n",
        crate::to_hex(&key.verifying_key().to_bytes())
    ));
    assert_eq!(trusted.len(), 1);
    assert!(trusted.verifies(&digest, &parsed));

    // Тот же индекс, подписанный другим ключом, не принимается.
    let forged = stranger.sign(&digest);
    assert!(!trusted.verifies(&digest, &forged.to_bytes()));

    // И правка индекса ломает подпись: подписан файл, а не запись в нём.
    let tampered = text.replace("version=0.3", "version=9.9");
    assert!(!trusted.verifies(&index::digest(tampered.as_bytes()), &parsed));
}

/// Список без ключей — это отказ, а не разрешение.
#[test]
fn an_empty_key_file_trusts_nobody() {
    let trusted = Trusted::parse("# nothing here\n\n");
    assert!(trusted.is_empty());
    assert!(!trusted.verifies(&[0u8; 32], &[0u8; 64]));

    // Ключ чужого вида пропускается, а не роняет разбор — как в
    // `authorized_keys`.
    let trusted = Trusted::parse("rsa AAAA...\ned25519 0011 short\n");
    assert!(trusted.is_empty());
}

/// Ключей больше, чем помещается, — и об этом можно сказать вслух.
#[test]
fn keys_beyond_the_limit_are_counted_not_hidden() {
    let mut text = alloc::string::String::new();
    for index in 0..(crate::keys::MAX_KEYS + 2) {
        text.push_str(&alloc::format!(
            "ed25519 {} key-{index}\n",
            crate::to_hex(&[index as u8; 32])
        ));
    }
    let trusted = Trusted::parse(&text);
    assert_eq!(trusted.len(), crate::keys::MAX_KEYS);
    assert_eq!(trusted.dropped(), 2);
}

/// Каталог драйверов, собранный сборщиком, разбирается разбором, и запись
/// находится по устройству **и** архитектуре — не по чему-то одному.
#[test]
fn the_driver_catalogue_finds_by_device_and_arch() {
    let offer = |arch, file, byte| drivers::build::Offer {
        drives: "1234:11e8 1234:11e9",
        arch,
        package: "edu",
        version: "1.0",
        file,
        size: 4096,
        sha256: [byte; 32],
        requires: "",
        manifest: None,
    };
    let text = drivers::build::render(&[
        offer("x86_64", "edu-1.0-x86_64.fpk", 0x11),
        offer("aarch64", "edu-1.0-aarch64.fpk", 0x22),
    ]);
    let catalogue = Catalogue::parse(&text).expect("каталог разбирается");

    let found = catalogue.find(0x1234, 0x11e8, None, "aarch64").expect("драйвер есть");
    assert_eq!(found.package, "edu");
    assert_eq!(found.file, "edu-1.0-aarch64.fpk");
    assert_eq!(found.sha256, [0x22; 32]);
    // Второе устройство той же записи.
    assert_eq!(catalogue.find(0x1234, 0x11e9, None, "x86_64").expect("и второе").sha256, [0x11; 32]);
    // Чужого устройства и чужой архитектуры нет — а не первая попавшаяся запись.
    assert_eq!(catalogue.find(0x8086, 0x100e, None, "x86_64").unwrap_err(), drivers::Error::NoDriver);
    assert_eq!(catalogue.find(0x1234, 0x11e8, None, "riscv64").unwrap_err(), drivers::Error::NoDriver);
}

/// Каталог с путём в имени файла и каталог чужого формата отвергаются.
#[test]
fn a_driver_catalogue_with_a_path_or_a_newer_format_is_refused() {
    let text = "format=1
[driver]
drives=1234:11e8
arch=x86_64
package=edu
version=1
                file=../os-keys
size=1
sha256=00
";
    let catalogue = Catalogue::parse(text).expect("заголовок разбирается");
    assert!(matches!(catalogue.find(0x1234, 0x11e8, None, "x86_64"), Err(drivers::Error::Field(_))));

    assert_eq!(Catalogue::parse("format=2
").unwrap_err(), drivers::Error::Format(2));
    assert_eq!(Catalogue::parse("<html>
").unwrap_err(), drivers::Error::NoFormat);
    // Индекс обновлений каталогом не притворится: заголовок тот же, а записей
    // `[driver]` в нём нет.
    let index_text = index::build::render(&[index::build::Offer {
        version: "0.3",
        arch: "x86_64",
        file: "freeos-0.3-x86_64.fpk",
        size: 16,
        sha256: [0; 32],
    }]);
    let catalogue = Catalogue::parse(&index_text).expect("заголовок общий");
    assert_eq!(catalogue.find(0x1234, 0x11e8, None, "x86_64").unwrap_err(), drivers::Error::NoDriver);
}

/// Подпись индекса не годится как подпись каталога, даже по тем же байтам.
///
/// Ради этого у каталога своя приставка: без неё подписанный индекс,
/// выложенный под именем `drivers`, проходил бы проверку подписи.
#[test]
fn an_index_signature_does_not_sign_a_catalogue() {
    use ed25519_dalek::{Signer, SigningKey};

    let key = SigningKey::from_bytes(&[7u8; 32]);
    let trusted = Trusted::parse(&alloc::format!(
        "ed25519 {} working
",
        crate::to_hex(&key.verifying_key().to_bytes())
    ));
    let bytes = b"format=1
";
    let as_index = key.sign(&index::digest(bytes)).to_bytes();
    assert!(trusted.verifies(&index::digest(bytes), &as_index));
    assert!(!trusted.verifies(&drivers::digest(bytes), &as_index));

    let as_catalogue = key.sign(&drivers::digest(bytes)).to_bytes();
    let text = drivers::build::render_signature(&as_catalogue);
    let parsed = index::parse_signature(&text).expect("строка подписи общая");
    assert!(trusted.verifies(&drivers::digest(bytes), &parsed));
}

/// Machines in the field (03.12): 0.9.1155 installers wrote `version=0.9.0`
/// into `/os-release`, the 0.9.1160 update wrote `0.9.1160`; the next
/// pre-release `0.9.<build>` has to be newer than both, and the harness test
/// versions `0.10`/`0.11` newer than any `0.9.<build>` - otherwise those
/// machines would refuse the release as a rollback.
#[test]
fn a_new_build_is_newer_than_the_systems_in_the_field() {
    assert!(crate::newer("0.9.1164", "0.9.0"));
    assert!(crate::newer("0.9.1164", "0.9.1160"));
    assert!(crate::newer("0.9.1161", "0.9.1160"));
    assert!(!crate::newer("0.9.1160", "0.9.1164"));
    assert!(!crate::newer("0.9.1164", "0.9.1164"));
    assert!(crate::newer("0.10", "0.9.1164"));
    assert!(crate::newer("0.11", "0.10"));
    assert!(!crate::newer("0.9", "0.9.1160"));
}

/// Копия старых умолчаний в `/etc` уступает новому эталону, правка человека —
/// нет (14.12, GitHub основным).
#[test]
fn stock_update_configs_are_recognised() {
    use crate::servers::{is_official, is_stock};
    let old_default = "# comment\nserver=89.125.121.42\nport=80\npath=/freeos/\n\
        server=https://github.com/anomal3/FreeOpenSourceSystemAI/releases/latest/download/\n";
    assert!(is_stock(old_default));
    let named = "server=https://game.blueboxproduction.ru/freeos/\nserver=http://game.blueboxproduction.ru/freeos/\n\
        server=https://github.com/anomal3/FreeOpenSourceSystemAI/releases/latest/download\n";
    assert!(is_stock(named));
    let custom = "server=10.0.2.2\nport=2002\npath=/\nserver=https://10.0.2.2:2003/\n";
    assert!(!is_stock(custom));
    let mixed = "server=https://mirror.example.org/fossai/\nserver=https://game.blueboxproduction.ru/freeos/\n";
    assert!(!is_stock(mixed));
    assert!(!is_stock("# nothing\n"));
    assert!(is_official("GAME.blueboxproduction.ru"));
    assert!(!is_official("https://github.com/someone/else/releases/latest/download/"));
}

/// Новый запасной сервер (18.12) официальный; копия умолчаний 14.12 (GitHub +
/// game.*) по-прежнему уступает эталону, чужой сервер рядом с новым — нет.
#[test]
fn new_update_host_is_official() {
    use crate::servers::{is_official, is_stock, OWN_HOST};
    assert_eq!(OWN_HOST, "update.fossai.blueboxproduction.ru");
    assert!(is_official("https://update.fossai.blueboxproduction.ru/freeos/"));
    assert!(is_official("http://Update.Fossai.Blueboxproduction.ru:80/freeos/"));
    assert!(is_official("141.133.204.65"));
    assert!(!is_official("https://fossai.blueboxproduction.ru/freeos/"));
    assert!(!is_official("https://update.fossai.blueboxproduction.ru.evil.example/freeos/"));
    let current = "server=https://github.com/anomal3/FreeOpenSourceSystemAI/releases/latest/download/\n\
        server=https://update.fossai.blueboxproduction.ru/freeos/\n\
        server=http://update.fossai.blueboxproduction.ru/freeos/\n";
    assert!(is_stock(current));
    let previous = "server=https://github.com/anomal3/FreeOpenSourceSystemAI/releases/latest/download/\n\
        server=https://game.blueboxproduction.ru/freeos/\nserver=http://game.blueboxproduction.ru/freeos/\n";
    assert!(is_stock(previous));
    let mixed = "server=https://update.fossai.blueboxproduction.ru/freeos/\nserver=http://192.168.1.5/repo/\n";
    assert!(!is_stock(mixed));
}

/// Каталог сетевых компонентов (21.12): что пишет сборщик, читает разбор; поиск
/// по имени **и** архитектуре; у сжатого файла есть размер после разжатия.
#[test]
fn the_component_catalogue_finds_by_id_and_arch() {
    use crate::components::{self, build::Offer};

    let offer = |id, arch, file, unpacked, needs| Offer {
        id,
        arch,
        package: id,
        version: "11",
        file,
        size: 1000,
        sha256: [0x33; 32],
        unpacked,
        needs,
        title: "Proton",
        drives: "",
        manifest: Some([5; 32]),
    };
    let text = components::build::render(&[
        offer("proton", "x86_64", "proton-11-x86_64.fzc", 4000, ""),
        offer("ddk", "x86_64", "ddk-1-x86_64.fpk", 0, "proton"),
        offer("proton", "aarch64", "proton-11-aarch64.fzc", 4000, ""),
    ]);
    let catalogue = components::Catalogue::parse(&text).expect("каталог разбирается");
    let found = catalogue.find("proton", "x86_64").expect("компонент есть");
    assert_eq!(found.file, "proton-11-x86_64.fzc");
    assert!(found.packed());
    assert_eq!(found.unpacked, 4000);
    assert_eq!(found.name(), "Proton");
    assert_eq!(found.manifest, Some([5; 32]));
    let ddk = catalogue.find("ddk", "x86_64").expect("второй");
    assert!(!ddk.packed());
    assert_eq!(ddk.needs().collect::<alloc::vec::Vec<_>>(), ["proton"]);
    assert_eq!(catalogue.entries("x86_64").count(), 2);
    assert_eq!(catalogue.find("proton", "riscv64").unwrap_err(), components::Error::NoComponent);
    assert_eq!(catalogue.find("vlc", "x86_64").unwrap_err(), components::Error::NoComponent);
}

/// Путь в имени файла, плохое имя компонента и `.fzc` без размера после
/// разжатия отвергаются; подпись каталога драйверов этот каталог не подписывает.
#[test]
fn a_bad_component_record_or_a_foreign_signature_is_refused() {
    use crate::components;
    use ed25519_dalek::{Signer, SigningKey};

    let record = |id: &str, file: &str, unpacked: &str| {
        alloc::format!("format=1\n[component]\nid={id}\narch=x86_64\npackage=x\nversion=1\nfile={file}\nsize=1\nsha256={}\n{unpacked}", "00".repeat(32))
    };
    let path = record("x", "../os-keys", "");
    let bad_id = record("X/../y", "x.fpk", "");
    let no_unpacked = record("x", "x.fzc", "");
    let good = record("x", "x.fzc", "unpacked=5\n");
    for text in [&path, &bad_id, &no_unpacked] {
        let catalogue = components::Catalogue::parse(text).expect("заголовок");
        assert!(catalogue.entries("x86_64").next().is_none(), "{text}");
    }
    assert!(matches!(components::Catalogue::parse(&path).unwrap().find("x", "x86_64"), Err(components::Error::Field(_))));
    assert_eq!(components::Catalogue::parse(&good).unwrap().find("x", "x86_64").unwrap().unpacked, 5);
    assert!(components::valid_id("ldhost-ddk2"));
    assert!(!components::valid_id("-x") && !components::valid_id("a b") && !components::valid_id(""));
    // 21.12: `want=wine` прежних установок качает Proton.
    assert_eq!(components::current_id("wine"), "proton");
    assert_eq!(components::current_id("obs"), "obs");

    let key = SigningKey::from_bytes(&[9u8; 32]);
    let trusted = Trusted::parse(&alloc::format!("ed25519 {} working\n", crate::to_hex(&key.verifying_key().to_bytes())));
    let as_drivers = key.sign(&drivers::digest(good.as_bytes())).to_bytes();
    assert!(!trusted.verifies(&components::digest(good.as_bytes()), &as_drivers));
    let own = key.sign(&components::digest(good.as_bytes())).to_bytes();
    let parsed = index::parse_signature(&components::build::render_signature(&own)).expect("строка подписи");
    assert!(trusted.verifies(&components::digest(good.as_bytes()), &parsed));
}

/// 23.12: драйвер-хост называет карты с подсистемой и требует прошивку,
/// запись которой `drives` не несёт: по карте её не находят, по имени - да.
#[test]
fn a_driver_names_the_firmware_it_requires() {
    let offer = |package, drives, requires| drivers::build::Offer {
        drives,
        arch: "x86_64",
        package,
        version: "1.0.17",
        file: "f.fpk",
        size: 1,
        sha256: [1; 32],
        requires,
        manifest: Some([7; 32]),
    };
    let text = drivers::build::render(&[
        offer("ldhost-wifi", "14e4:4365/14e4:4365 10ec:8852", "wifi-iwlwifi ldhost-wifi-firmware"),
        offer("ldhost-wifi-firmware", "", ""),
    ]);
    let catalogue = drivers::Catalogue::parse(&text).expect("каталог разбирается");
    let wifi = catalogue.find(0x10ec, 0x8852, Some((1, 2)), "x86_64").expect("карта названа");
    assert_eq!(wifi.requires, "wifi-iwlwifi ldhost-wifi-firmware");
    assert!(catalogue.find(0x14e4, 0x4365, Some((0x14e4, 0x4365)), "x86_64").is_ok());
    assert_eq!(catalogue.find(0x14e4, 0x4365, Some((0x105b, 0xe071)), "x86_64").unwrap_err(), drivers::Error::NoDriver);
    assert_eq!(catalogue.package("ldhost-wifi-firmware", "x86_64").expect("прошивка").version, "1.0.17");
    assert_eq!(catalogue.entries("x86_64").count(), 2);
}

/// 23.12: запись-драйвер каталога компонентов предлагается по карте.
#[test]
fn a_driver_component_is_offered_by_the_card() {
    use crate::components::{self, build::Offer};
    let offer = |id, drives| Offer { id, arch: "x86_64", package: id, version: "1", file: "x.fpk", size: 1, sha256: [0; 32], unpacked: 0, needs: "", title: "", drives, manifest: None };
    let text = components::build::render(&[offer("broadcom-wl", "14e4:4365 14e4:43a0"), offer("vlc", "")]);
    let catalogue = components::Catalogue::parse(&text).expect("каталог разбирается");
    let wl = catalogue.find("broadcom-wl", "x86_64").expect("запись");
    assert!(wl.driver() && wl.drives(0x14e4, 0x43a0, None) && !wl.drives(0x8086, 0x43a0, None));
    assert!(!catalogue.find("vlc", "x86_64").expect("запись").driver());
}

#[test]
fn the_same_version_with_another_content_replaces() {
    use crate::replaces;
    let (a, b) = ([1u8; 32], [2u8; 32]);
    assert!(replaces("0.2.2", None, "0.1", None));
    assert!(replaces("1.0", Some(&a), "1.0", Some(&b)));
    assert!(!replaces("1.0", Some(&a), "1.0", Some(&a)));
    assert!(!replaces("1.0", None, "1.0", Some(&b)));
    assert!(!replaces("1.0", Some(&a), "1.0.17", Some(&b)), "никогда не назад");
}
