//! Окно выбора файла — системное `/bin/filedlg` (одно на все программы
//! FossAi: Блокнот, .NET, Chromium…), модальное к окну приложения. Окно
//! сообщения — своё, на egui.

use std::path::{Path, PathBuf};

use crate::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel, Mode, cancel_of};

/// Программа окна и начало строки ответа (`user_progs::filedlg`).
const PROGRAM: &str = "/bin/filedlg --stdin";
const ANSWER: &str = "\x1efiledlg-answer\t";

/// Запрос окну: строки `ключ\tзначение` (`user_progs::filedlg::request_text`).
fn request(dialog: &FileDialog, mode: Mode, owner: i64) -> String {
    let clean = |text: &str| text.replace(['\n', '\r', '\t'], " ");
    let kind = match mode {
        Mode::Save => "save",
        Mode::Folder | Mode::Folders => "folder",
        Mode::File | Mode::Files => "open",
    };
    let tag = std::env::args().next().and_then(|p| Path::new(&p).file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_else(|| String::from("craft"));
    let mut out = format!("mode\t{kind}\nowner\t{owner}\ntag\t{}\n", clean(&tag));
    if mode == Mode::Files {
        out.push_str("multi\t1\n");
    }
    if let Some(title) = &dialog.title {
        out.push_str(&format!("title\t{}\n", clean(title)));
    }
    if let Some(dir) = dialog.directory.as_ref().filter(|d| d.is_dir()) {
        out.push_str(&format!("dir\t{}\n", clean(&dir.to_string_lossy())));
    }
    if let Some(name) = &dialog.file_name {
        out.push_str(&format!("name\t{}\n", clean(name)));
    }
    // Свои `(*.docx)` в подписи не нужны: маски окно дописывает само.
    for filter in &dialog.filters {
        let label = filter.name.split(" (").next().unwrap_or(&filter.name);
        out.push_str(&format!("filter\t{}\t{}\n", clean(label), filter.extensions.join(";")));
    }
    out
}

/// Ответ окна (`ok` и пути через табуляцию или `cancel`).
fn answer(rest: &str) -> Option<Vec<PathBuf>> {
    let paths: Vec<PathBuf> = rest.strip_prefix("ok\t")?.split('\t').filter(|p| !p.is_empty()).map(PathBuf::from).collect();
    (!paths.is_empty()).then_some(paths)
}

pub(crate) fn pick(dialog: FileDialog, mode: Mode) -> Option<Vec<PathBuf>> {
    let request = request(&dialog, mode, eframe::freeos::main_window());
    let mut chosen = None;
    // Прочие строки — журнал окна.
    eframe::freeos::ask_program(PROGRAM, &request, |line| match line.strip_prefix(ANSWER) {
        Some(rest) => chosen = answer(rest),
        None if !line.is_empty() => println!("{line}"),
        None => {}
    })?;
    println!("rfd: {mode:?} answer {chosen:?}");
    chosen
}

pub(crate) fn message(m: MessageDialog) -> MessageDialogResult {
    let title = if m.title.is_empty() { String::from("Сообщение") } else { m.title.clone() };
    let buttons: Vec<(String, MessageDialogResult)> = match &m.buttons {
        MessageButtons::Ok => vec![("OK".into(), MessageDialogResult::Ok)],
        MessageButtons::OkCancel => vec![("OK".into(), MessageDialogResult::Ok), ("Отмена".into(), MessageDialogResult::Cancel)],
        MessageButtons::YesNo => vec![("Да".into(), MessageDialogResult::Yes), ("Нет".into(), MessageDialogResult::No)],
        MessageButtons::YesNoCancel => vec![("Да".into(), MessageDialogResult::Yes), ("Нет".into(), MessageDialogResult::No), ("Отмена".into(), MessageDialogResult::Cancel)],
        MessageButtons::OkCustom(ok) => vec![(ok.clone(), MessageDialogResult::Custom(ok.clone()))],
        MessageButtons::OkCancelCustom(ok, cancel) => vec![(ok.clone(), MessageDialogResult::Custom(ok.clone())), (cancel.clone(), MessageDialogResult::Custom(cancel.clone()))],
        MessageButtons::YesNoCancelCustom(yes, no, cancel) => vec![
            (yes.clone(), MessageDialogResult::Custom(yes.clone())),
            (no.clone(), MessageDialogResult::Custom(no.clone())),
            (cancel.clone(), MessageDialogResult::Custom(cancel.clone())),
        ],
    };
    let icon = match m.level {
        MessageLevel::Info => "ℹ",
        MessageLevel::Warning => "⚠",
        MessageLevel::Error => "⛔",
    };
    let answer = eframe::freeos::run_modal(&title, 480, 200, |root| {
        let mut answer = None;
        egui::CentralPanel::default().show(root, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.heading(icon);
                ui.label(&m.description);
            });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                for (label, result) in &buttons {
                    if ui.button(label).clicked() {
                        answer = Some(result.clone());
                    }
                }
            });
        });
        answer
    });
    answer.unwrap_or_else(|| cancel_of(&m.buttons))
}
