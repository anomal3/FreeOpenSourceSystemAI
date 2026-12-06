//! The format of the account file and the constants the installer still owns.
//!
//! Since 06.12 (Roman: "the account in one place only") the installer does not
//! ask for a name or a password and writes no `/etc/passwd`: the first start
//! of the installed system (`crates/kernel/src/ui/oobe.rs`) asks for the
//! computer name, the user name and the password and creates the account with
//! `user::signin::create_account`. What stays here is the description of what
//! that code writes, because the kernel, `sshd` and `rdpd` read the same line.
//!
//! # Про пароль — прямо и без обиняков
//!
//! Настоящей функции выведения ключа (KDF) нет. Ни PBKDF2, ни scrypt, ни Argon2
//! в проекте не реализованы для паролей входа. Пароль сохраняется как соль плюс
//! многократно повторённый FNV-1a, и алгоритм записан в самой строке —
//! `fnv1a64-4096`. Это **не** защита от подбора: FNV быстр по построению.
//! Смысл конструкции в другом: пароль не лежит на диске открытым текстом, а
//! формат уже содержит поле алгоритма, поэтому переход на настоящий KDF не
//! потребует менять формат — появится второй тег, старые записи останутся
//! читаемыми. (ПИН-код хранится иначе: PBKDF2-HMAC-SHA256, см. `signin.rs`.)
//!
//! # Where it is written
//!
//! `/etc/passwd` (mode 0640, owner root) on the state partition, one line
//! `name:uid:gid:mode:home:algorithm:salt:digest`; uid and gid are
//! [`FIRST_UID`], the home directory is `/home/<name>` (mode [`HOME_MODE`],
//! owner [`FIRST_UID`]).

/// The first uid of an ordinary user, the Unix convention. The installer still
/// hands `/opt`, `/var/lib/pkg` and the font cache to this uid, so that the
/// account made later by the first-run setup can install packages at once.
pub const FIRST_UID: u32 = 1000;
