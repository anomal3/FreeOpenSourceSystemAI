//! The file dialog: "Open", "Save as", "Choose a folder".
//!
//! The dialog is a separate system program with its own window, modal to the
//! window of yours. It does not block the event loop: start it, then ask
//! [`FileDialog::poll`] from `App::step` (called every ~30 ms) until it answers.
//!
//! ```ignore
//! self.dialog = FileDialog::open(&[("Text files", &["txt"])]).ok();   // on click
//! // in App::step:
//! if let Some(d) = self.dialog.as_mut() {
//!     if let Some(answer) = d.poll() {
//!         self.dialog = None;
//!         if let Answer::Chosen(path) = answer { /* use path */ }
//!     }
//! }
//! ```

use alloc::string::String;
use alloc::vec::Vec;

use user_progs::filedlg::{Dialog, Filter, Options, Outcome};

use crate::{Error, Result};

/// What the person chose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The full path of the file or folder.
    Chosen(String),
    /// The dialog was cancelled or closed.
    Cancelled,
}

/// A dialog that is open now.
pub struct FileDialog {
    inner: Dialog,
}

fn filters(list: &[(&str, &[&str])]) -> Vec<Filter> {
    let mut out: Vec<Filter> = list.iter().map(|(name, exts)| Filter::new(name, exts)).collect();
    out.push(Filter::all());
    out
}

impl FileDialog {
    /// "Open file". `types` - the file kinds offered: (name, extensions without
    /// the dot); "All files" is always added.
    pub fn open(types: &[(&str, &[&str])]) -> Result<Self> {
        Self::start(&Options::open().filters(filters(types)))
    }

    /// "Save as" with the suggested file name.
    pub fn save(suggested_name: &str, types: &[(&str, &[&str])]) -> Result<Self> {
        Self::start(&Options::save(suggested_name).filters(filters(types)))
    }

    /// "Choose a folder".
    pub fn folder() -> Result<Self> {
        Self::start(&Options::folder())
    }

    fn start(options: &Options) -> Result<Self> {
        let tag = "app";
        Dialog::start(options, tag).map(|inner| Self { inner }).map_err(|_| Error::Unsupported)
    }

    /// The answer, or `None` while the dialog is still open.
    pub fn poll(&mut self) -> Option<Answer> {
        match self.inner.poll()? {
            Outcome::Chosen(path) => Some(Answer::Chosen(path)),
            Outcome::Cancelled => Some(Answer::Cancelled),
            Outcome::Pending => None,
        }
    }
}
