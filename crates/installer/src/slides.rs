//! The slideshow of the installation window (06.12, Roman: "like Ubuntu's
//! installer, but in our style").
//!
//! The slides are DATA: `slides.txt`, embedded with `include_str!`, one
//! `[slide]` block per slide with an icon name and the title and text in each
//! language. Adding a slide to a new version is adding a block to that file;
//! the window (`wizard.rs`) shows any number of slides, 1..N.

use alloc::vec::Vec;

use mini_ui::iconset::Fi;

/// The text of the slides.
const SOURCE: &str = include_str!("slides.txt");

/// Seconds one slide stays on the screen.
pub const SECONDS: u32 = 18;

/// The pictures of the slides: real screenshots of FossAi, 640x360 QOI (the
/// format `mini_ui::qoi` decodes), made by a script from the shots in
/// `docs/screenshots` and `photos/` (see ROADMAP). A new picture is one file
/// in `assets/slides/` plus one line here; `slides.txt` refers to it by the
/// name before the dot. An unknown name or a broken file shows the icon.
const IMAGES: [(&str, &[u8]); 4] = [
    ("start", include_bytes!("../assets/slides/start.qoi")),
    ("apps", include_bytes!("../assets/slides/apps.qoi")),
    ("wifi", include_bytes!("../assets/slides/wifi.qoi")),
    ("remote", include_bytes!("../assets/slides/remote.qoi")),
];

/// The picture bytes by the name used in `slides.txt` (empty: none).
fn image_by_name(name: &str) -> &'static [u8] {
    IMAGES.iter().find(|(known, _)| *known == name).map_or(&[], |(_, bytes)| bytes)
}

/// One slide.
#[derive(Clone, Copy)]
pub struct Slide {
    pub icon: Fi,
    /// QOI bytes of the screenshot; empty when the slide has none (the icon
    /// is shown instead).
    pub image: &'static [u8],
    pub ru_title: &'static str,
    pub ru_text: &'static str,
    pub en_title: &'static str,
    pub en_text: &'static str,
}

impl Slide {
    /// Title and text in the language of the setup (Russian when the slide
    /// has no English version).
    #[must_use]
    pub fn texts(&self, russian: bool) -> (&'static str, &'static str) {
        if russian || self.en_title.is_empty() {
            (self.ru_title, self.ru_text)
        } else {
            (self.en_title, if self.en_text.is_empty() { self.ru_text } else { self.en_text })
        }
    }
}

/// An icon by the name used in `slides.txt`.
#[must_use]
pub fn icon_by_name(name: &str) -> Fi {
    match name {
        "Home" => Fi::Home,
        "Cpu" => Fi::Cpu,
        "Keyboard" => Fi::Keyboard,
        "Palette" => Fi::Palette,
        "Folder" => Fi::Folder,
        "Apps" => Fi::Apps,
        "User" => Fi::User,
        "Clock" => Fi::Clock,
        "Shield" => Fi::Shield,
        "ShieldCheck" => Fi::ShieldCheck,
        "Refresh" => Fi::Refresh,
        "History" => Fi::History,
        "Monitor" => Fi::Monitor,
        "Laptop" => Fi::Laptop,
        "Drive" => Fi::Drive,
        "Usb" => Fi::Usb,
        "Memory" => Fi::Memory,
        "Info" => Fi::Info,
        "Layers" => Fi::Layers,
        "Server" => Fi::Server,
        "Globe" => Fi::Globe,
        "Bell" => Fi::Bell,
        "Lock" => Fi::Lock,
        "Terminal" => Fi::Terminal,
        "Package" => Fi::Package,
        "Image" => Fi::Image,
        "Disc" => Fi::Disc,
        "Download" => Fi::Download,
        "Wifi" => Fi::Wifi,
        "Bluetooth" => Fi::Bluetooth,
        "Speaker" => Fi::Speaker,
        "NetworkWired" => Fi::NetworkWired,
        "Sliders" => Fi::Sliders,
        "Activity" => Fi::Activity,
        "Compress" => Fi::Compress,
        _ => Fi::Logo,
    }
}

/// All the slides of the build, in file order.
#[must_use]
pub fn all() -> Vec<Slide> {
    let mut out: Vec<Slide> = Vec::new();
    let mut open = false;
    for line in SOURCE.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line == "[slide]" {
            out.push(Slide { icon: Fi::Logo, image: &[], ru_title: "", ru_text: "", en_title: "", en_text: "" });
            open = true;
            continue;
        }
        let (Some((key, value)), true) = (line.split_once('='), open) else { continue };
        let (key, value) = (key.trim(), value.trim());
        let Some(slide) = out.last_mut() else { continue };
        match key {
            "icon" => slide.icon = icon_by_name(value),
            "image" => slide.image = image_by_name(value),
            "ru.title" => slide.ru_title = value,
            "ru.text" => slide.ru_text = value,
            "en.title" => slide.en_title = value,
            "en.text" => slide.en_text = value,
            _ => {}
        }
    }
    // A block without any text is a typo, not a slide.
    out.retain(|slide| !slide.ru_title.is_empty() || !slide.en_title.is_empty());
    out
}
