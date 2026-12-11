// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! The hand-off contract between the UEFI bootloader and the kernel.
//!
//! This crate is deliberately dependency-free and `#![no_std]`. It is linked
//! into two binaries that are compiled for *different targets* (a UEFI
//! application and a freestanding kernel), so every type crossing the boundary
//! is `#[repr(C)]` with explicit padding and no Rust-layout-dependent types
//! (no `Option`, no references, no enums without `repr`).
//!
//! Absent values are encoded as sentinel `0` addresses rather than `Option`,
//! because `Option<T>` has no guaranteed C layout for the types used here.

#![no_std]

/// Identifies a valid [`BootInfo`] hand-off. Spells "FREEOS" plus a tag.
pub const BOOT_INFO_MAGIC: u64 = 0x4652_4545_4F53_0001;

/// Incremented whenever [`BootInfo`] changes shape. The kernel refuses to boot
/// on a mismatch instead of silently reading garbage from an older bootloader.
///
/// Revision 2 added [`BootInfo::kernel`], which the kernel needs to apply W^X
/// to its own image. Revision 3 added [`BootInfo::initrd`]. Revision 4 added
/// [`BootInfo::wall_clock`]: the kernel has no clock of its own to ask.
/// Revision 5 added [`BootInfo::wall_clock_counter`], which says *when* that
/// clock was read. Revision 6 added [`BootInfo::boot_flags`]: what the person
/// in front of the machine chose in the bootloader menu. Revision 7 added the
/// A/B slot fields — which system this boot came from, how many attempts it has
/// left, and whether the bootloader had already given up on the other one.
/// Revision 9 added [`BootInfo::live_keys`]: SSH keys for a live boot.
/// Revision 10 added [`BootInfo::build`]: the build number of the image.
pub const BOOT_INFO_REVISION: u32 = 10;

/// How many bytes of `authorized_keys` the bootloader passes for a live boot.
/// An ed25519 line is about a hundred bytes; this holds a couple of dozen.
pub const LIVE_KEYS_MAX: usize = 2048;

/// Boot without the desktop, without services, and with the root filesystem
/// mounted read-only.
///
/// The minimum that starts: whatever broke is usually one of the things safe
/// mode leaves out, and a read-only root cannot be damaged further by a system
/// that is already misbehaving.
pub const BOOT_SAFE_MODE: u64 = 1 << 0;

/// Check the root volume before mounting it, even if it claims to be clean.
///
/// The automatic check runs only on a volume that was not closed cleanly. This
/// is the way to ask for it anyway — after a crash whose damage the flag did
/// not capture, or simply to be sure.
pub const BOOT_CHECK_DISK: u64 = 1 << 1;

/// За машиной никого нет: она запущена стендом, а не человеком.
///
/// Ставится, когда на загрузочном разделе лежит файл `FREEOS/AUTORUN.CFG`, —
/// его кладёт туда стенд и никогда не кладёт установщик. Разница видна ровно в
/// одном месте: оболочка закрывает сеанс по простою, чтобы прогон, которому
/// никто ничего не набирает, заканчивался сам, а не висел до таймаута. Человек
/// за настоящей машиной этого предела не встречает вовсе — он читает баннер и
/// думает столько, сколько нужно.
pub const BOOT_UNATTENDED: u64 = 1 << 2;

/// Не будить остальные процессоры: работать на одном загрузочном.
///
/// Пункт меню для машины, на которой запуск остальных процессоров вешает или
/// перезагружает систему. Первой такой машиной стал ноутбук ASUS K53SD: сначала
/// тройная ошибка в трамплине, затем зависание сразу за строкой `cpu 1 online`.
/// Система на одном процессоре медленнее, но работает — и позволяет увидеть,
/// что сломается на этой машине следующим.
pub const BOOT_ONE_CPU: u64 = 1 << 3;

/// Booted from a live medium (`\FREEOS\LIVE` on the boot volume, written by
/// `xtask image`/`iso`): the system on the stick runs, and a FreeOS root found
/// on an internal disk is left alone (0.8). Without it, a stick booted on a
/// machine with FreeOS installed ran the installed `/bin` of another version
/// under its own kernel — ASUS K53SD.
pub const BOOT_LIVE: u64 = 1 << 4;

/// Boot-menu item 5, "keep the firmware's display mode" (70c): the kernel
/// must not reprogram the display either — no native-resolution switch on
/// Intel graphics. This is the way back for a machine whose screen goes dark.
pub const BOOT_FIRMWARE_DISPLAY: u64 = 1 << 5;

/// Verbose boot (24.11): the boot log on the screen instead of the logo and
/// the bar. Boot-menu item 7 for one boot, or the first line `verbose` of
/// `\FREEOS\BOOT.CFG` (written by the kernel from «Параметры →
/// Восстановление → Подробная загрузка») for every boot.
pub const BOOT_VERBOSE: u64 = 1 << 6;

/// Open the console window (the shell of the first session) at boot (25.11):
/// `\FREEOS\CONSOLE` on the boot volume, put there by the test harness only.
/// Without it the desktop starts without a terminal window — the shell runs
/// and opens on demand (Start → «Терминал»); the log lives in «Журнал
/// событий» and the log file (Roman: «at boot a terminal keeps printing logs»).
pub const BOOT_CONSOLE: u64 = 1 << 7;

/// First bytes of the load options the installer gives the live loader of
/// the single release ISO (8.12); the address of a [`LiveSplash`] follows as
/// a little-endian `u64`.
pub const LIVE_SPLASH_TAG: [u8; 8] = *b"FOSSAIUI";

/// Load options of the live loader for a verbose start from the start window
/// (11.12): no menu, the loader's log and the kernel's boot log on the screen.
pub const LIVE_VERBOSE_TAG: [u8; 8] = *b"FOSSAIVB";

/// The "Preparing FossAi" picture the start window hands to the live loader
/// (8.12): the loader reads ~115 MiB from the stick before the kernel runs,
/// and without this the screen showed the firmware console for that time.
///
/// The memory belongs to the installer, which stays loaded while the loader
/// runs (`StartImage` returns into it only on failure).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LiveSplash {
    /// [`LIVE_SPLASH_TAG`] as a number, a cheap check of the pointer.
    pub magic: u64,
    /// The picture: `width * height` pixels, words in `Blt` order
    /// (blue, green, red, reserved bytes = `0x00RRGGBB`), panel pixels.
    pub pixels: u64,
    pub width: u32,
    pub height: u32,
    /// Where it was shown (panel pixels), to put it back at the same place.
    pub x: u32,
    pub y: u32,
    /// The progress bar inside the picture (picture coordinates). The
    /// picture shows it empty; `bar_full` is the same rectangle drawn full
    /// (`bar_w * bar_h` pixels), and the loader copies its left part over.
    pub bar_x: u32,
    pub bar_y: u32,
    pub bar_w: u32,
    pub bar_h: u32,
    pub bar_full: u64,
    /// Colour around the picture when the mode is larger than it.
    pub backdrop: u32,
}

impl LiveSplash {
    pub const MAGIC: u64 = u64::from_le_bytes(LIVE_SPLASH_TAG);
}

/// Which instruction set the bootloader was built for.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    X86_64 = 1,
    AArch64 = 2,
}

/// Byte order of the colour channels within a 32-bit framebuffer pixel.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    /// Byte 0 red, byte 1 green, byte 2 blue, byte 3 reserved.
    Rgb = 0,
    /// Byte 0 blue, byte 1 green, byte 2 red, byte 3 reserved.
    Bgr = 1,
    /// A format we could not translate; treat the framebuffer as unusable.
    Unknown = 2,
}

/// A linear framebuffer obtained from the UEFI Graphics Output Protocol.
///
/// Check [`Framebuffer::is_present`] before use: a machine booted headless has
/// no GOP and reports `base == 0`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Framebuffer {
    /// Physical address of the first pixel. `0` means "no framebuffer".
    pub base: u64,
    /// Total size of the framebuffer in bytes.
    pub size: u64,
    /// Visible width in pixels.
    pub width: u32,
    /// Visible height in pixels.
    pub height: u32,
    /// Pixels per scanline. May exceed `width`: rows can be padded, so address
    /// a pixel as `base + (y * stride + x) * 4`, never `y * width + x`.
    pub stride: u32,
    pub format: PixelFormat,
}

impl Framebuffer {
    /// A sentinel meaning the firmware exposed no usable GOP framebuffer.
    pub const NONE: Self = Self {
        base: 0,
        size: 0,
        width: 0,
        height: 0,
        stride: 0,
        format: PixelFormat::Unknown,
    };

    #[must_use]
    pub const fn is_present(&self) -> bool {
        self.base != 0
    }
}

/// How the kernel may treat a physical memory range.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryKind {
    /// Free for the kernel's frame allocator.
    Usable = 0,
    /// Firmware-reserved or MMIO. Never allocate from this.
    Reserved = 1,
    /// ACPI tables; reclaimable once the kernel has parsed them.
    AcpiReclaimable = 2,
    /// ACPI non-volatile storage; must be preserved.
    AcpiNvs = 3,
    /// Holds the bootloader itself, the memory map, and `BootInfo`. Reclaimable
    /// once the kernel has copied out everything it needs.
    BootloaderReclaimable = 4,
    /// The loaded kernel image.
    Kernel = 5,
    /// Backing store of the framebuffer.
    Framebuffer = 6,
}

/// One physical memory range. Regions are sorted by `start` and never overlap.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct MemoryRegion {
    pub start: u64,
    /// Length in bytes. Always a multiple of 4 KiB.
    pub len: u64,
    pub kind: MemoryKind,
    _reserved: u32,
}

impl MemoryRegion {
    #[must_use]
    pub const fn new(start: u64, len: u64, kind: MemoryKind) -> Self {
        Self { start, len, kind, _reserved: 0 }
    }

    /// One past the last byte of this region.
    #[must_use]
    pub const fn end(&self) -> u64 {
        self.start + self.len
    }
}

/// Points at the array of [`MemoryRegion`]s the bootloader built.
///
/// The array lives in [`MemoryKind::BootloaderReclaimable`] memory, so the
/// kernel must copy it before reclaiming that memory.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct MemoryMap {
    /// Physical address of the first `MemoryRegion`.
    pub ptr: u64,
    /// Number of entries.
    pub len: u64,
}

impl MemoryMap {
    pub const EMPTY: Self = Self { ptr: 0, len: 0 };

    /// # Safety
    ///
    /// Only valid while the region array is still mapped and identity-mapped at
    /// `ptr`, and before the bootloader-reclaimable memory has been reused.
    #[must_use]
    pub unsafe fn as_slice(&self) -> &[MemoryRegion] {
        if self.ptr == 0 || self.len == 0 {
            return &[];
        }
        // SAFETY: the caller guarantees `ptr` still points at `len` initialised,
        // properly aligned `MemoryRegion`s for the lifetime of the borrow.
        unsafe { core::slice::from_raw_parts(self.ptr as *const MemoryRegion, self.len as usize) }
    }
}

/// Everything the bootloader hands the kernel at `ExitBootServices` time.
///
/// The kernel receives this by pointer and must validate [`BootInfo::is_valid`]
/// before touching any other field.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct BootInfo {
    pub magic: u64,
    pub revision: u32,
    pub arch: Arch,
    pub framebuffer: Framebuffer,
    pub memory_map: MemoryMap,
    /// Where the kernel image was placed, and its per-segment permissions.
    pub kernel: KernelImage,
    /// Filesystem image loaded alongside the kernel, if any.
    pub initrd: Initrd,
    /// Physical address of the ACPI RSDP, or `0` if the firmware exposed none.
    pub acpi_rsdp: u64,
    /// Physical address of a flattened device tree, or `0` if none. Reserved
    /// for ARM platforms whose firmware provides DTB instead of ACPI.
    pub device_tree: u64,
    /// Seconds since the Unix epoch, UTC, read from the firmware clock just
    /// before `ExitBootServices`. `0` means the firmware had no clock to ask.
    ///
    /// The kernel cannot obtain this by itself without a per-platform RTC
    /// driver — CMOS on x86-64, PL031 on the QEMU `virt` board, and nothing at
    /// all on a Raspberry Pi 4, which ships without a battery-backed clock.
    /// UEFI already abstracts all three behind `GetTime`, and this is the last
    /// moment at which it can be called: boot services are about to go away.
    ///
    /// It is a starting point, not a clock. The kernel adds its own uptime to
    /// it, so the pair drifts exactly as much as the timer does, and a machine
    /// that stays up for a month will show that drift.
    pub wall_clock: u64,
    /// The monotonic counter — the TSC on x86-64, `CNTPCT_EL0` on AArch64 —
    /// sampled in the same breath as [`BootInfo::wall_clock`]. Zero if the
    /// clock was unavailable.
    ///
    /// Without it the kernel knows *what* the time was but not *when* that was
    /// true, and everything between the reading and the kernel's first tick —
    /// `ExitBootServices`, the jump, memory setup, the heap — becomes a
    /// permanent lag. Under emulation that is seconds, and it was measured:
    /// seven of them. With it, the kernel subtracts the interval it can now
    /// see, because the counter is the same hardware register on both sides of
    /// the hand-off and does not restart in between.
    pub wall_clock_counter: u64,
    /// What was chosen in the bootloader menu: [`BOOT_SAFE_MODE`],
    /// [`BOOT_CHECK_DISK`], [`BOOT_UNATTENDED`], or zero for an ordinary boot.
    ///
    /// A field in the stable contract rather than a file the kernel would have
    /// to find and parse: the choice is made before there is a filesystem to
    /// read it from, and by the one component that has the person's attention.
    pub boot_flags: u64,
    /// Which system slot this boot came from: `0` none, `1` slot A, `2` slot B.
    ///
    /// Zero is not a failure. It is what a live image says — booted from an
    /// ISO or from a single-root install there is no A/B pair, nothing to roll
    /// back to, and nothing to confirm. The kernel must tell the two apart:
    /// confirming a boot that has no slot record would mean writing to an ESP
    /// that never asked for it.
    pub boot_slot: u8,
    /// How many attempts the active slot has left after this one.
    ///
    /// Meaningful only while the slot is unconfirmed; a confirmed slot carries
    /// the full count and does not spend it.
    pub slot_tries: u8,
    /// Set when the bootloader gave up on the active slot and came back to the
    /// previous one.
    ///
    /// The kernel says this out loud, and it is the bootloader that must pass
    /// it: by the time the system is up, the record on the ESP has already been
    /// rewritten, and "we are on slot A" no longer distinguishes an ordinary
    /// boot from a rollback.
    pub rolled_back: u8,
    /// Physical address of the SMBIOS entry point divided by 16, little
    /// endian, or zeros (29.11, hardware profile for bug reports).
    ///
    /// These five bytes were padding, and a loader older than this field
    /// leaves them zero: the field costs no revision bump, so a new kernel
    /// started by an old loader (or the other way round) still boots and only
    /// knows nothing of the board. Entry points are 16-byte aligned, so 40
    /// bits of `address >> 4` reach 16 TiB. See [`BootInfo::smbios_entry`].
    smbios: [u8; 5],
    /// The screen mode asked for in Settings (`FREEOS/DISPLAY.CFG`), or zeros.
    ///
    /// The bootloader can only pick from the firmware's list, so a mode that
    /// is not on it stays unset. The kernel reads the request here and sets
    /// the mode itself where it drives the adapter (Bochs VBE, ramfb) — before
    /// the desktop starts, because the machine's form (phone or PC) and the UI
    /// scale are decided once, from the first screen. Passed rather than read
    /// again from the ESP: a live boot has no partition table the kernel
    /// knows the ESP by.
    pub requested_width: u32,
    pub requested_height: u32,
    /// `authorized_keys` found by the bootloader in `\FREEOS\authorized_keys`
    /// on any FAT volume the firmware can read (phase 68o), or empty.
    ///
    /// A live image has no accounts, so its SSH server lets nobody in. A key
    /// put on a stick by the person holding the machine is the one way in: it
    /// never reaches a released image, and whoever can write to the boot
    /// stick already owns the machine. Read by the bootloader because the
    /// firmware reads sticks on every USB controller, ours do not yet.
    pub live_keys: [u8; LIVE_KEYS_MAX],
    pub live_keys_len: u32,
    /// Build number of the image (`\FREEOS\BUILD`, written by `xtask`), or
    /// zero. Shown in "About" next to the version: images of one version are
    /// rebuilt many times a day, and only the number tells them apart.
    pub build: u32,
}

/// Segment is readable.
pub const SEG_READ: u32 = 1 << 0;
/// Segment is writable.
pub const SEG_WRITE: u32 = 1 << 1;
/// Segment holds executable code.
pub const SEG_EXEC: u32 = 1 << 2;

/// One loaded segment of the kernel image, with the permissions the ELF asked
/// for.
///
/// The kernel cannot derive these itself: it is linked without a linker script,
/// so it has no `__text_start`-style symbols to consult. The bootloader, on the
/// other hand, has already parsed the program headers and knows exactly which
/// bytes are code and which are data — so it passes that knowledge along rather
/// than making the kernel rediscover it.
///
/// Without this, the only way to build page tables would be to map the whole
/// image writable *and* executable, which is precisely the W^X violation the
/// mapping is supposed to prevent.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct KernelSegment {
    /// Address in memory after placement and relocation, rounded down to a page.
    pub base: u64,
    /// Length in bytes, rounded up to a whole number of pages.
    pub len: u64,
    /// Any combination of [`SEG_READ`], [`SEG_WRITE`], [`SEG_EXEC`].
    pub flags: u32,
    _reserved: u32,
}

impl KernelSegment {
    #[must_use]
    pub const fn new(base: u64, len: u64, flags: u32) -> Self {
        Self { base, len, flags, _reserved: 0 }
    }

    #[must_use]
    pub const fn is_executable(&self) -> bool {
        self.flags & SEG_EXEC != 0
    }

    #[must_use]
    pub const fn is_writable(&self) -> bool {
        self.flags & SEG_WRITE != 0
    }
}

/// Where the kernel image ended up, and how its segments want to be protected.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct KernelImage {
    /// Lowest address of the placed image.
    pub base: u64,
    /// Total span in bytes, covering every segment and any padding between them.
    pub size: u64,
    /// Physical address of a [`KernelSegment`] array, or `0` if none was passed.
    pub segments_ptr: u64,
    /// Number of entries in that array.
    pub segments_len: u64,
}

impl KernelImage {
    pub const EMPTY: Self = Self { base: 0, size: 0, segments_ptr: 0, segments_len: 0 };

    /// # Safety
    ///
    /// Same conditions as [`MemoryMap::as_slice`]: the array must still be
    /// mapped at `segments_ptr` and its memory not yet reclaimed.
    #[must_use]
    pub unsafe fn segments(&self) -> &[KernelSegment] {
        if self.segments_ptr == 0 || self.segments_len == 0 {
            return &[];
        }
        // SAFETY: the caller guarantees the array is still live and correctly
        // aligned for `segments_len` entries.
        unsafe {
            core::slice::from_raw_parts(
                self.segments_ptr as *const KernelSegment,
                self.segments_len as usize,
            )
        }
    }
}

/// A filesystem image the bootloader loaded into memory alongside the kernel.
///
/// This is how the kernel gets files before it can drive a disk controller.
/// Writing an AHCI or SD driver is the most platform-specific work left, and
/// making "the kernel can open a file" wait on it would stall everything built
/// on top. The image is read from the same volume the loader booted from, so
/// no block driver is involved on the kernel side at all.
///
/// The memory holding it is marked [`MemoryKind::Reserved`], not
/// bootloader-reclaimable: the kernel reads from it long after boot.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Initrd {
    /// Physical address of the first byte, or `0` if no image was loaded.
    pub base: u64,
    /// Size in bytes.
    pub size: u64,
}

impl Initrd {
    pub const NONE: Self = Self { base: 0, size: 0 };

    #[must_use]
    pub const fn is_present(&self) -> bool {
        self.base != 0 && self.size != 0
    }
}

/// Сигнатура точки входа ядра.
///
/// Загрузчик берёт адрес из ELF-заголовка ядра, приводит его к этому типу и
/// вызывает, передавая указатель на [`BootInfo`]. Возврат не предусмотрен: к
/// моменту вызова `ExitBootServices` уже сделан, и возвращаться попросту
/// некуда — прошивки больше нет.
///
/// Явный ABI здесь обязателен, и `extern "C"` для этого НЕ годится.
///
/// Две стороны вызова собираются под разные таргеты, и `extern "C"` означает у
/// них разное: под `x86_64-unknown-uefi` это Microsoft x64 (первый аргумент в
/// `RCX`), а под `x86_64-unknown-none` — System V (первый аргумент в `RDI`).
/// Обе стороны компилируются молча, а в рантайме ядро читает регистр, в котором
/// лежит мусор, — ошибка проявляется как «BootInfo повреждён», уводя от
/// настоящей причины. Поэтому на x86-64 соглашение фиксируется явно.
///
/// На AArch64 расхождения нет: и UEFI, и freestanding-таргет используют
/// AAPCS64, так что `extern "C"` там означает ровно одно и то же.
#[cfg(target_arch = "x86_64")]
pub type KernelEntry = extern "sysv64" fn(boot_info: *const BootInfo) -> !;

#[cfg(target_arch = "aarch64")]
pub type KernelEntry = extern "C" fn(boot_info: *const BootInfo) -> !;

impl BootInfo {
    #[must_use]
    pub const fn new(arch: Arch) -> Self {
        Self {
            magic: BOOT_INFO_MAGIC,
            revision: BOOT_INFO_REVISION,
            arch,
            framebuffer: Framebuffer::NONE,
            memory_map: MemoryMap::EMPTY,
            kernel: KernelImage::EMPTY,
            initrd: Initrd::NONE,
            acpi_rsdp: 0,
            device_tree: 0,
            wall_clock: 0,
            wall_clock_counter: 0,
            boot_flags: 0,
            boot_slot: 0,
            slot_tries: 0,
            rolled_back: 0,
            smbios: [0; 5],
            requested_width: 0,
            requested_height: 0,
            live_keys: [0; LIVE_KEYS_MAX],
            live_keys_len: 0,
            build: 0,
        }
    }

    /// Whether this boot came from an A/B slot at all.
    ///
    /// A live image has none, and the difference matters: a system with no slot
    /// record has nothing to confirm and nothing to fall back to.
    #[must_use]
    pub const fn has_slot(&self) -> bool {
        self.boot_slot != 0
    }

    /// Physical address of the SMBIOS entry point (`_SM_` or `_SM3_`), or 0.
    #[must_use]
    pub const fn smbios_entry(&self) -> u64 {
        let b = self.smbios;
        let packed = (b[0] as u64) | (b[1] as u64) << 8 | (b[2] as u64) << 16 | (b[3] as u64) << 24 | (b[4] as u64) << 32;
        packed << 4
    }

    /// Remember the SMBIOS entry point. An address that is not 16-byte
    /// aligned or does not fit is dropped: the kernel then reports no board.
    pub fn set_smbios_entry(&mut self, address: u64) {
        let packed = address >> 4;
        if address & 0xf != 0 || packed >> 40 != 0 {
            self.smbios = [0; 5];
            return;
        }
        let bytes = packed.to_le_bytes();
        self.smbios.copy_from_slice(&bytes[..5]);
    }

    /// Whether the bootloader fell back to the previous slot before this boot.
    #[must_use]
    pub const fn came_back(&self) -> bool {
        self.rolled_back != 0
    }

    /// True when this really is a `BootInfo` of a revision the kernel understands.
    #[must_use]
    pub const fn is_valid(&self) -> bool {
        self.magic == BOOT_INFO_MAGIC && self.revision == BOOT_INFO_REVISION
    }

    /// Whether the machine was asked to boot without the desktop and with a
    /// read-only root.
    #[must_use]
    pub const fn safe_mode(&self) -> bool {
        self.boot_flags & BOOT_SAFE_MODE != 0
    }

    /// Whether the root volume must be checked even if it says it is clean.
    #[must_use]
    pub const fn check_disk(&self) -> bool {
        self.boot_flags & BOOT_CHECK_DISK != 0
    }

    /// Whether nobody is sitting at this machine — see [`BOOT_UNATTENDED`].
    #[must_use]
    pub const fn unattended(&self) -> bool {
        self.boot_flags & BOOT_UNATTENDED != 0
    }

    /// Whether the other processors must stay asleep — see [`BOOT_ONE_CPU`].
    #[must_use]
    pub const fn one_cpu(&self) -> bool {
        self.boot_flags & BOOT_ONE_CPU != 0
    }
}
