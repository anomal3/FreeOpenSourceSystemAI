//! Word steps of text editing (29.11, Roman: Ctrl+Backspace in «Блокнот»
//! erased one letter).
//!
//! The same rules as Windows edit controls, shared by every text field
//! (`filedlg::Line` - the file dialog, «Файлы», the archiver, network
//! settings - and the editor of «Блокнот»):
//!
//! * a character is a space, a word character (a letter of any alphabet,
//!   a digit, `_`) or punctuation - a run of punctuation is a word of its
//!   own (`foo.bar` is three stops);
//! * Ctrl+Right goes past the run under the caret and the spaces after it -
//!   to the start of the next word; Ctrl+Left goes back over spaces and then
//!   to the start of the run before them;
//! * Ctrl+Backspace / Ctrl+Delete erase from the caret to that stop.
//!
//! Positions are in characters (not bytes), as the fields keep their caret.

/// Kind of a character for word steps.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Class {
    Space,
    Word,
    Punct,
}

fn class(ch: char) -> Class {
    if ch.is_whitespace() {
        Class::Space
    } else if ch.is_alphanumeric() || ch == '_' {
        Class::Word
    } else {
        Class::Punct
    }
}

/// Where Ctrl+Left from character `at` of `line` stops (0 at the start).
#[must_use]
pub fn left(line: &str, at: usize) -> usize {
    let chars: alloc::vec::Vec<Class> = line.chars().map(class).collect();
    let mut at = at.min(chars.len());
    while at > 0 && chars[at - 1] == Class::Space {
        at -= 1;
    }
    if at == 0 {
        return 0;
    }
    let kind = chars[at - 1];
    while at > 0 && chars[at - 1] == kind {
        at -= 1;
    }
    at
}

/// Where Ctrl+Right from character `at` of `line` stops (the length at the
/// end).
#[must_use]
pub fn right(line: &str, at: usize) -> usize {
    let chars: alloc::vec::Vec<Class> = line.chars().map(class).collect();
    let len = chars.len();
    let mut at = at.min(len);
    if at < len && chars[at] != Class::Space {
        let kind = chars[at];
        while at < len && chars[at] == kind {
            at += 1;
        }
    }
    while at < len && chars[at] == Class::Space {
        at += 1;
    }
    at
}

#[cfg(test)]
mod tests {
    use super::{left, right};

    #[test]
    fn steps_like_windows() {
        let line = "hello fossai  world";
        assert_eq!(right(line, 0), 6);
        assert_eq!(right(line, 6), 14);
        assert_eq!(right(line, 14), 19);
        assert_eq!(left(line, 19), 14);
        assert_eq!(left(line, 14), 6);
        assert_eq!(left(line, 8), 6);
        assert_eq!(left(line, 6), 0);
        assert_eq!(left(line, 0), 0);
    }

    #[test]
    fn punctuation_and_cyrillic() {
        // «foo.bar» - three stops; Cyrillic letters are word characters.
        assert_eq!(right("foo.bar", 0), 3);
        assert_eq!(right("foo.bar", 3), 4);
        assert_eq!(left("foo.bar", 7), 4);
        assert_eq!(left("foo.bar", 4), 3);
        assert_eq!(right("привет мир", 0), 7);
        assert_eq!(left("привет мир", 10), 7);
        assert_eq!(left("x = 42; // ответ", 16), 11);
    }
}
