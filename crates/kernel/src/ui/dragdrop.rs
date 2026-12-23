//! Drag and drop between program windows and the desktop (27.11, Roman on
//! image 0.9.1121, hw-log20).
//!
//! Two complaints: a file dragged from «Файлы» onto the desktop was not
//! copied (between windows it was - the windows of «Файлы» agree through a
//! mailbox, and the desktop, drawn by the kernel, never read it), and nothing
//! showed what was dragged once the pointer left the window (the program can
//! draw only inside its own surface).
//!
//! The contract, both through `SYS_CLIPBOARD`:
//!
//! * `CLIP_DRAG` - the program drags things: the count and up to three names
//!   (`d`/`f` and the name, a line each). The desktop shows a half-transparent
//!   copy of their icons under the pointer over all layers until the left
//!   button is released (or the program says an empty text). Asked while
//!   the button is not held by a program window, the request is dropped:
//!   a late one must not leave a ghost on the screen.
//! * `CLIP_DROP` - the program asks where its drag ended. The desktop
//!   remembers the place of the last left button release of a program
//!   window (bare desktop: the desktop folder and the cell under the
//!   pointer; a folder icon: that folder). The answer is the folder; the
//!   program copies or moves there itself, with its own progress window, and
//!   the new icons take the cell they were dropped on when they appear.

use alloc::string::String;
use alloc::vec::Vec;

use crate::kprintln;
use crate::sync::SpinLock;

use super::compositor::Compositor;

/// A ghost asked by a program: `Some(None)` - take it away.
static REQUEST: SpinLock<Option<Option<(Vec<(bool, String)>, usize)>>> = SpinLock::new(None);

/// Where a program's drag was released.
enum Target {
    /// On the desktop: the folder, the cell (bare desktop only).
    Folder(String, Option<usize>),
    /// Over a terminal window (14.12, ROADMAP 14.12 row 26): the paths are
    /// typed into its line.
    Terminal,
    /// Over a window of a Linux program (23.12): its page or list takes the
    /// files - the task, its window, the point in it.
    Linux(u32, u32, i32, i32),
}

/// What [`take_drop`] answers.
pub enum Dropped {
    /// Put the things into this folder.
    Folder(String),
    /// Their paths were typed into the terminal; nothing more to do.
    Typed,
}

/// Where the last left button release of a program window happened, if
/// on the desktop or a terminal window: when (ms) and where.
static LAST_DROP: SpinLock<Option<(u64, Target)>> = SpinLock::new(None);

/// How long the program has to ask after the release.
const DROP_FRESH_MS: u64 = 3_000;

/// Most names in a ghost (the stack shows three).
const GHOST_NAMES: usize = 3;

/// `CLIP_DRAG`: the wire `count\n` then `d name` / `f name` lines; empty -
/// take the ghost away. `false` - not understood.
pub fn request_ghost(wire: &str) -> bool {
    if wire.is_empty() {
        *REQUEST.lock() = Some(None);
        return true;
    }
    let mut lines = wire.split('\n');
    let Some(count) = lines.next().and_then(|line| line.trim().parse::<usize>().ok()) else {
        return false;
    };
    let items: Vec<(bool, String)> = lines
        .filter_map(|line| {
            let (kind, name) = line.split_once(' ')?;
            Some((kind == "d", String::from(name)))
        })
        .filter(|(_, name)| !name.is_empty())
        .take(GHOST_NAMES)
        .collect();
    if items.is_empty() || count == 0 {
        return false;
    }
    *REQUEST.lock() = Some(Some((items, count.max(1))));
    true
}

/// Apply a ghost request (every pointer event, before it is handled).
pub fn apply(desktop: &mut Compositor) {
    let Some(request) = REQUEST.lock().take() else {
        return;
    };
    match request {
        Some((items, count)) => {
            // Only while a program window holds the left button.
            if !desktop.captured().is_some_and(|(_, buttons)| buttons & 1 != 0) {
                return;
            }
            if desktop.show_program_ghost(&items, count) {
                kprintln!("  desktop     : drag ghost of {count} item(s) from a program");
            }
        }
        None => {
            if desktop.program_ghost() {
                desktop.set_drag_ghost(None, true);
            }
        }
    }
}

/// The left button of program window was released at `x, y` (before the
/// window hears it): the ghost goes, and a release on the desktop is
/// remembered for `CLIP_DROP`.
pub fn released(desktop: &mut Compositor, x: i32, y: i32) {
    let had_ghost = desktop.program_ghost();
    if had_ghost {
        desktop.set_drag_ghost(None, true);
    }
    *REQUEST.lock() = None;
    // Things dragged (a ghost was up) over a terminal window: it comes to
    // the front - the typed paths go to the focused window - and the
    // program's `CLIP_DROP` types them.
    if had_ghost && focus_terminal_at(desktop, x, y) {
        kprintln!("  desktop     : drag released over the terminal at {x},{y}");
        *LAST_DROP.lock() = Some((crate::time::uptime_ms(), Target::Terminal));
        return;
    }
    if had_ghost {
        if let Some((task, slot, lx, ly)) = linux_window_at(desktop, x, y) {
            *LAST_DROP.lock() = Some((crate::time::uptime_ms(), Target::Linux(task, slot, lx, ly)));
            return;
        }
    }
    if !desktop.bare_desktop_at(x, y) {
        *LAST_DROP.lock() = None;
        return;
    }
    // On a folder icon - into the folder; on another icon or the bare
    // desktop - into the desktop folder, at the cell under the pointer.
    let folder = desktop
        .icon_at(x, y)
        .filter(|index| matches!(desktop.icon_kind(*index), Some(super::icons::Kind::Folder)))
        .and_then(|index| desktop.icon_path(index));
    let (dir, slot) = match folder {
        Some(path) => (path, None),
        None => {
            let dir = super::context::desktop_dir();
            let _ = super::context::ensure_dir(&dir);
            (dir, desktop.icon_slot_at(x, y))
        }
    };
    if had_ghost {
        kprintln!("  desktop     : drag released over the desktop at {x},{y} ({dir}{})", slot.map_or_else(String::new, |slot| alloc::format!(", cell {slot}")));
    }
    *LAST_DROP.lock() = Some((crate::time::uptime_ms(), Target::Folder(dir, slot)));
}

/// `CLIP_DROP`: the program's drag of `paths` ended - on the desktop or a
/// terminal? `None` - elsewhere (or too long ago).
pub fn take_drop(paths: &[String]) -> Option<Dropped> {
    let (at, target) = LAST_DROP.lock().take()?;
    if crate::time::uptime_ms().saturating_sub(at) > DROP_FRESH_MS || paths.is_empty() {
        return None;
    }
    let (dir, slot) = match target {
        Target::Folder(dir, slot) => (dir, slot),
        Target::Terminal => {
            type_paths(paths);
            return Some(Dropped::Typed);
        }
        #[cfg(target_arch = "x86_64")]
        Target::Linux(task, slot, x, y) => {
            crate::linux::wayland::drop_files(task, slot, x, y, paths);
            return Some(Dropped::Typed);
        }
        #[cfg(not(target_arch = "x86_64"))]
        Target::Linux(..) => return None,
    };
    if let Some(slot) = slot {
        let targets: Vec<String> = paths
            .iter()
            .map(|path| {
                let name = path.trim_end_matches('/').rsplit('/').next().unwrap_or(path);
                alloc::format!("{}/{name}", dir.trim_end_matches('/'))
            })
            .collect();
        super::icons::expect_at(&targets, slot);
    }
    kprintln!(
        "  desktop     : {} item(s) dropped on the desktop into {dir}{}",
        paths.len(),
        slot.map_or_else(String::new, |slot| alloc::format!(" at cell {slot}"))
    );
    Some(Dropped::Folder(dir))
}

/// The window of a Linux program at `x, y` that takes dropped files: raised
/// and focused; its task, window number and the point inside.
pub fn linux_window_at(desktop: &mut Compositor, x: i32, y: i32) -> Option<(u32, u32, i32, i32)> {
    let (app, lx, ly) = desktop.program_under(x, y)?;
    let super::window::App::Program(task, slot) = app else {
        return None;
    };
    #[cfg(target_arch = "x86_64")]
    let takes = crate::linux::wayland::takes_drops(task);
    #[cfg(not(target_arch = "x86_64"))]
    let takes = false;
    if !takes {
        return None;
    }
    let (index, _) = desktop.window_at(x, y)?;
    desktop.raise(index);
    Some((task, slot, lx, ly))
}

/// The top window at `x, y` is a terminal (its text, title or tab strip,
/// not a resize edge): raise and focus it. `false` - not a terminal.
pub fn focus_terminal_at(desktop: &mut Compositor, x: i32, y: i32) -> bool {
    use super::window::Hit;
    let Some((index, hit)) = desktop.window_at(x, y) else {
        return false;
    };
    if !matches!(hit, Hit::Body | Hit::Title | Hit::Tab(_)) || !desktop.app_at(index).is_some_and(super::window::App::is_terminal) {
        return false;
    }
    desktop.raise(index);
    true
}

/// Type `paths` into the focused terminal's line (14.12): quoted when
/// needed, separated and followed by a space - as a dropped file in the
/// terminals of other systems. Through the paste queue: a long list must
/// not overflow the input queue.
pub fn type_paths(paths: &[String]) {
    let mut line = String::new();
    for path in paths.iter().filter(|path| !path.is_empty()) {
        line.push_str(&shell_quote(path));
        line.push(' ');
    }
    if line.is_empty() {
        return;
    }
    kprintln!("  terminal    : dropped {} path(s): {}", paths.len(), line.trim_end());
    super::queue_typing(&line);
    crate::sched::wake_input();
}

/// `path` as one shell word: as is when it has only plain characters; in
/// double quotes when nothing inside is special to them (the shell of
/// FossAi knows only `"…"`, sh and bash know both); otherwise in single
/// quotes (a `'` inside becomes `'\''`).
#[must_use]
pub fn shell_quote(path: &str) -> String {
    let plain = |ch: char| ch.is_alphanumeric() || matches!(ch, '/' | '.' | '_' | '-' | '+' | ',' | ':' | '@' | '%' | '=');
    if !path.is_empty() && path.chars().all(plain) {
        return String::from(path);
    }
    if !path.chars().any(|ch| matches!(ch, '"' | '$' | '`' | '\\' | '!') || ch.is_control()) {
        return alloc::format!("\"{path}\"");
    }
    let mut quoted = String::from("'");
    for ch in path.chars() {
        if ch == '\'' {
            quoted.push_str("'\\''");
        } else if !ch.is_control() {
            quoted.push(ch);
        }
    }
    quoted.push('\'');
    quoted
}

/// Desktop icons released over a program window (27.11, ROADMAP: "desktop
/// icons cannot be dropped into Files"): when (ms) and the wire for
/// `CLIP_TAKE` - `c` (Ctrl: copy), `M` (Shift: move) or `m` (the program
/// decides: the same volume moves, another copies), then a path a line.
static HANDOFF: SpinLock<Option<(u64, String)>> = SpinLock::new(None);

/// How long the window under the pointer has to take the icons.
const HANDOFF_FRESH_MS: u64 = 1_500;

/// The desktop's things `paths` were released over a program window; the
/// window takes them with `CLIP_TAKE` when it hears the pointer.
pub fn hand_off(paths: &[String], mode: char) {
    let mut wire = String::new();
    wire.push(mode);
    for path in paths {
        wire.push('\n');
        wire.push_str(path);
    }
    *HANDOFF.lock() = Some((crate::time::uptime_ms(), wire));
}

/// `CLIP_TAKE`: things the desktop dropped on a window, if fresh (taken
/// once).
pub fn take_handoff() -> Option<String> {
    let (at, wire) = HANDOFF.lock().take()?;
    (crate::time::uptime_ms().saturating_sub(at) <= HANDOFF_FRESH_MS).then_some(wire)
}
