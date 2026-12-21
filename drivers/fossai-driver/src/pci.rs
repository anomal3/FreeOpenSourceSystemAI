// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев

//! A PCI card held by the driver: configuration space, BARs, I/O ports,
//! interrupts. Карта PCI, взятая драйвером.
//!
//! [`Device::open`] takes the card from the kernel (`SYS_DEVICE_OPEN`; the
//! package needs `permissions=devices`, the DDK writes it). The kernel turns
//! bus mastering on, gives the card an MSI vector (or subscribes the program to
//! its INTx line when it has no MSI), and takes everything back when the
//! program ends. Two cards per program at most.
//!
//! # Interrupts / Прерывания
//!
//! [`Device::wait_irq`] sleeps until the card interrupts (or the kernel rings
//! the doorbell of the network ring, [`crate::net`]) and says how many came.
//! With an INTx line the kernel silences the card (`Interrupt Disable`) when it
//! fires and lets it speak again on the next wait: **clear the cause in the
//! card's own register before waiting again** (read ICR, write ISR...), or the
//! line fires at once once more.
//!
//! Ядро будит программу по прерыванию карты (или по звонку сетевого кольца).
//! У линии INTx ядро гасит карту при срабатывании и открывает на следующем
//! ожидании: **снимите причину в регистре карты до следующего ожидания**.

use crate::dma::Dma;
use crate::error::{Error, Result};
use crate::mmio::Mmio;
use crate::sys::{
    DEVICE_MAP_SIZE, DEVICE_OPEN_INTX, DEVICE_WIDTH_SHIFT, DEVICE_WRITE, ERR_UNSUPPORTED, SYS_DEVICE_CONFIG, SYS_DEVICE_MAP,
    SYS_DEVICE_OPEN, SYS_DEVICE_PORT, SYS_DEVICE_WAIT, syscall,
};

/// Configuration space: `Command`.
pub const COMMAND: usize = 0x04;
/// `Command`: memory space decoding.
pub const COMMAND_MEMORY: u16 = 1 << 1;
/// `Command`: bus mastering (the card may do DMA).
pub const COMMAND_BUS_MASTER: u16 = 1 << 2;
/// Configuration space: the first BAR.
pub const BAR0: usize = 0x10;
/// Configuration space: the capabilities pointer.
pub const CAPABILITIES: usize = 0x34;

/// What the interrupt wait said. Что сказало ожидание прерывания.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Irq {
    /// This many interrupts (or doorbells) came since the last wait.
    Came(u64),
    /// The time ran out.
    Timeout,
}

/// A held PCI function. Взятая функция PCI.
pub struct Device {
    handle: usize,
    vendor: u16,
    device: u16,
    /// The kernel has no interrupts for it (no MSI, no routed line): poll.
    polled: core::cell::Cell<bool>,
}

impl Device {
    /// Take the first card `vendor:device`.
    /// Взять первую карту `vendor:device`.
    pub fn open(vendor: u16, device: u16) -> Result<Self> {
        Self::open_nth(vendor, device, 0, false)
    }

    /// Take the `index`-th card `vendor:device` (0 - the first); `intx` asks for
    /// the INTx line even when the card has MSI.
    pub fn open_nth(vendor: u16, device: u16, index: u16, intx: bool) -> Result<Self> {
        let id = (usize::from(vendor) << 16) | usize::from(device);
        let flags = usize::from(index) | if intx { DEVICE_OPEN_INTX } else { 0 };
        // SAFETY: numbers.
        let handle = Error::check(unsafe { syscall(SYS_DEVICE_OPEN, id, flags, 0) })? as usize;
        crate::log!("{vendor:04x}:{device:04x} taken (handle {handle})");
        Ok(Self { handle, vendor, device, polled: core::cell::Cell::new(false) })
    }

    /// The card `drvd` named on the command line (`vvvv:dddd`).
    /// Карта, которую `drvd` назвал в командной строке.
    pub fn from_args(args: &crate::Args) -> Result<Self> {
        let (vendor, device) = args.pci_id().ok_or(Error::Driver("usage: <driver> vvvv:dddd [place] (drvd starts it so)"))?;
        crate::log!("starting for {vendor:04x}:{device:04x} at {}", args.place());
        Self::open(vendor, device)
    }

    /// The handle of the kernel (for [`crate::sys`] calls).
    #[must_use]
    pub const fn handle(&self) -> usize {
        self.handle
    }

    /// Vendor id. Код производителя.
    #[must_use]
    pub const fn vendor(&self) -> u16 {
        self.vendor
    }

    /// Device id. Код устройства.
    #[must_use]
    pub const fn device(&self) -> u16 {
        self.device
    }

    fn config(&self, offset: usize, width: usize, write: Option<u32>) -> Result<u32> {
        let arg = offset | (width << DEVICE_WIDTH_SHIFT) | if write.is_some() { DEVICE_WRITE } else { 0 };
        // SAFETY: numbers.
        let answer = unsafe { syscall(SYS_DEVICE_CONFIG, self.handle, arg, write.unwrap_or(0) as usize) };
        Ok(Error::check(answer)? as u32)
    }

    /// Read a byte of the configuration space (the first 256 bytes).
    pub fn config_read8(&self, offset: usize) -> Result<u8> {
        Ok(self.config(offset, 1, None)? as u8)
    }

    /// Read 16 bits of the configuration space.
    pub fn config_read16(&self, offset: usize) -> Result<u16> {
        Ok(self.config(offset, 2, None)? as u16)
    }

    /// Read 32 bits of the configuration space.
    /// Прочитать 32 бита конфигурационного пространства.
    pub fn config_read32(&self, offset: usize) -> Result<u32> {
        self.config(offset, 4, None)
    }

    /// Write a byte of the configuration space. The BARs and the ROM belong to
    /// the kernel (refused).
    pub fn config_write8(&self, offset: usize, value: u8) -> Result<()> {
        self.config(offset, 1, Some(u32::from(value))).map(drop)
    }

    /// Write 16 bits of the configuration space.
    pub fn config_write16(&self, offset: usize, value: u16) -> Result<()> {
        self.config(offset, 2, Some(u32::from(value))).map(drop)
    }

    /// Write 32 bits of the configuration space.
    pub fn config_write32(&self, offset: usize, value: u32) -> Result<()> {
        self.config(offset, 4, Some(value)).map(drop)
    }

    /// Revision id (offset 8).
    pub fn revision(&self) -> Result<u8> {
        self.config_read8(0x08)
    }

    /// `(subsystem vendor, subsystem device)` (offset 0x2C).
    pub fn subsystem(&self) -> Result<(u16, u16)> {
        let word = self.config_read32(0x2C)?;
        Ok((word as u16, (word >> 16) as u16))
    }

    /// Walk the capability list: the offset of capability `id` (0x05 MSI,
    /// 0x10 PCI Express, 0x11 MSI-X, 0x01 power management), if any.
    pub fn find_capability(&self, id: u8) -> Result<Option<usize>> {
        let status = self.config_read16(0x06)?;
        if status & (1 << 4) == 0 {
            return Ok(None);
        }
        let mut at = usize::from(self.config_read8(CAPABILITIES)? & 0xFC);
        for _ in 0..48 {
            if at < 0x40 {
                return Ok(None);
            }
            if self.config_read8(at)? == id {
                return Ok(Some(at));
            }
            at = usize::from(self.config_read8(at + 1)? & 0xFC);
        }
        Ok(None)
    }

    /// Size of BAR `bar` in bytes (an I/O BAR: ports), nothing mapped.
    pub fn bar_size(&self, bar: usize) -> Result<u64> {
        // SAFETY: numbers.
        Error::check(unsafe { syscall(SYS_DEVICE_MAP, self.handle, bar | DEVICE_MAP_SIZE, 0) })
    }

    /// Map memory BAR `bar` (uncached, whole; at most 16 MiB).
    /// Отобразить BAR памяти `bar` (без кэша, целиком).
    pub fn map_bar(&self, bar: usize) -> Result<Mmio> {
        let len = self.bar_size(bar)? as usize;
        // SAFETY: numbers.
        let base = Error::check(unsafe { syscall(SYS_DEVICE_MAP, self.handle, bar, 0) })? as usize;
        // SAFETY: the kernel mapped the whole BAR, `len` bytes, for the life of
        // the program.
        Ok(unsafe { Mmio::new(base, len) })
    }

    /// The I/O ports of I/O BAR `bar`. Порты BAR ввода-вывода `bar`.
    pub fn ports(&self, bar: usize) -> Result<Ports> {
        if bar > 5 {
            return Err(Error::Driver("no such BAR"));
        }
        let word = self.config_read32(BAR0 + 4 * bar)?;
        if word & 1 == 0 {
            return Err(Error::Driver("not an I/O BAR"));
        }
        let len = self.bar_size(bar)?;
        Ok(Ports { handle: self.handle, base: (word & 0xFFFC) as u16, len: len.min(0x1_0000) as u32 })
    }

    /// DMA memory for this card (see [`Dma::new`]).
    pub fn dma(&self, len: usize) -> Result<Dma> {
        Dma::new(len)
    }

    /// DMA memory below physical `limit` (`dma_set_mask`): `0xFFFF_FFFF` for
    /// 32-bit descriptors.
    pub fn dma_below(&self, len: usize, limit: u64) -> Result<Dma> {
        Dma::below(len, limit)
    }

    /// Wait for an interrupt at most `ms`. A card the kernel has no
    /// interrupts for (no MSI, no routed line) is polled: a sleep of
    /// `min(ms, 1)` and `Came(1)`.
    ///
    /// Ждать прерывания не дольше `ms`. Без прерываний - опрос раз в мс.
    pub fn wait_irq(&self, ms: u64) -> Result<Irq> {
        if self.polled.get() {
            crate::time::sleep_ms(ms.min(1));
            return Ok(Irq::Came(1));
        }
        // SAFETY: numbers.
        let answer = unsafe { syscall(SYS_DEVICE_WAIT, self.handle, ms as usize, 0) };
        if answer == ERR_UNSUPPORTED {
            crate::log!("no interrupts for this card: polling every millisecond");
            self.polled.set(true);
            return Ok(Irq::Came(1));
        }
        match Error::check(answer)? {
            0 => Ok(Irq::Timeout),
            n => Ok(Irq::Came(n)),
        }
    }

    /// The card has interrupts (it is not polled).
    #[must_use]
    pub fn has_interrupts(&self) -> bool {
        !self.polled.get()
    }
}

/// The I/O ports of an I/O BAR; offsets from its start.
/// Порты BAR ввода-вывода; смещения от его начала.
#[derive(Clone, Copy, Debug)]
pub struct Ports {
    handle: usize,
    base: u16,
    len: u32,
}

impl Ports {
    /// The first port.
    #[must_use]
    pub const fn base(&self) -> u16 {
        self.base
    }

    /// How many ports.
    #[must_use]
    pub const fn len(&self) -> u32 {
        self.len
    }

    /// No ports.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn io(&self, offset: u16, width: usize, write: Option<u32>) -> u32 {
        assert!(u32::from(offset) + width as u32 <= self.len, "port outside the I/O BAR");
        let port = usize::from(self.base + offset);
        let arg = port | (width << DEVICE_WIDTH_SHIFT) | if write.is_some() { DEVICE_WRITE } else { 0 };
        // SAFETY: numbers; the kernel checks the port is inside the BAR.
        let answer = unsafe { syscall(SYS_DEVICE_PORT, self.handle, arg, write.unwrap_or(0) as usize) };
        answer.max(0) as u32
    }

    /// `inb`.
    #[must_use]
    pub fn read8(&self, offset: u16) -> u8 {
        self.io(offset, 1, None) as u8
    }

    /// `inw`.
    #[must_use]
    pub fn read16(&self, offset: u16) -> u16 {
        self.io(offset, 2, None) as u16
    }

    /// `inl`.
    #[must_use]
    pub fn read32(&self, offset: u16) -> u32 {
        self.io(offset, 4, None)
    }

    /// `outb`.
    pub fn write8(&self, offset: u16, value: u8) {
        self.io(offset, 1, Some(u32::from(value)));
    }

    /// `outw`.
    pub fn write16(&self, offset: u16, value: u16) {
        self.io(offset, 2, Some(u32::from(value)));
    }

    /// `outl`.
    pub fn write32(&self, offset: u16, value: u32) {
        self.io(offset, 4, Some(value));
    }
}
