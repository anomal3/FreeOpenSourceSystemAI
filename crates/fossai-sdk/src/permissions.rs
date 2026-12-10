//! Permissions of a package.
//!
//! A package states in its manifest (`permissions=net files windows`) what the
//! program needs; the system refuses the rest. v1 has **no question to the
//! person at run time**: the decision is made at install time and the
//! installer prints it. This module lets the program ask what it was given, so
//! it can switch a feature off instead of failing:
//!
//! ```ignore
//! if permissions::check("myapp", Permission::Net) == Decision::Denied {
//!     /* hide the "Update" button */
//! }
//! ```
//!
//! A program started **not** from a package (from `/bin`, a shell, a stick)
//! has everything except [`Permission::Jit`]; for it the answer is
//! [`Decision::Granted`] (the same rule the kernel applies).

pub use fpk::Rights;

use alloc::format;

/// A permission a package can ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    /// Network sockets and names. Enforced by the kernel.
    Net,
    /// Files outside the package folder. Declared; **not yet enforced**.
    Files,
    /// A window on the desktop. Enforced.
    Windows,
    /// A PCI device (drivers); a package asking for it must be signed by a key the
    /// system trusts. Enforced.
    Devices,
    /// Memory to write and run own machine code (Linux programs: Java, V8).
    /// Enforced.
    Jit,
}

impl Permission {
    /// The name in the manifest.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Net => "net",
            Self::Files => "files",
            Self::Windows => "windows",
            Self::Devices => "devices",
            Self::Jit => "jit",
        }
    }

    /// The same as a bit of [`Rights`].
    #[must_use]
    pub const fn right(self) -> Rights {
        match self {
            Self::Net => Rights::NET,
            Self::Files => Rights::FILES,
            Self::Windows => Rights::WINDOWS,
            Self::Devices => Rights::DEVICES,
            Self::Jit => Rights::JIT,
        }
    }
}

/// The answer to [`check`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// The program may.
    Granted,
    /// The manifest of the package does not name it, so the system refuses.
    Denied,
}

/// What the installed package `package` is allowed, from its registry record
/// `/var/lib/pkg/<name>.pkg`. `None` - the package is not installed (then the
/// program runs outside a package; see the module description).
#[must_use]
pub fn declared(package: &str) -> Option<Rights> {
    let text = crate::fs::read_to_string(&format!("/var/lib/pkg/{package}.pkg")).ok()?;
    for line in text.lines() {
        if let Some(list) = line.trim().strip_prefix("permissions=") {
            return Rights::parse(list).ok();
        }
    }
    Some(Rights::NONE)
}

/// Is `permission` granted to the installed package `package`?
#[must_use]
pub fn check(package: &str, permission: Permission) -> Decision {
    match declared(package) {
        None => {
            if permission == Permission::Jit {
                Decision::Denied
            } else {
                Decision::Granted
            }
        }
        Some(rights) if rights.contains(permission.right()) => Decision::Granted,
        Some(_) => Decision::Denied,
    }
}

/// Ask for a permission **at run time**. v1 has no dialog: this is [`check`]
/// plus the promise that a future system may ask the person and answer
/// `Granted` after the "Allow" button. Write programs as if it may take time.
#[must_use]
pub fn request(package: &str, permission: Permission) -> Decision {
    check(package, permission)
}
