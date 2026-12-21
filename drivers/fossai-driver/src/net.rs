// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев

//! A network card of the system: the ring that the kernel's network stack
//! reads and writes (`SYS_NETDEV`), and the loop of a network driver.
//!
//! Сетевая карта системы: кольцо, которое читает и пишет сетевой стек ядра,
//! и цикл сетевого драйвера.
//!
//! The ring is one buffer of DMA memory: a page of header (magic, driver name,
//! MAC, link, speed, four free-running counters), 32 slots of 2048 bytes for
//! frames from the card to the kernel (rx) and 32 from the kernel to the card
//! (tx). The kernel's DHCP, ARP, IP, TCP... then work through this card like
//! through a card of its own.
//!
//! The simple way is [`serve`]: write a type with [`NetCard`] (receive what the
//! card has, send a frame, say the link) and give it the device:
//!
//! ```ignore
//! let dev = Device::from_args(&args)?;
//! let mut card = MyCard::start(&dev)?;      // rings of the card, reset, MAC
//! fossai_driver::net::serve(&dev, &mut card) // never returns
//! ```

use core::sync::atomic::{Ordering, fence};

use crate::dma::Dma;
use crate::error::{Error, Result};
use crate::log::Mac;
use crate::pci::Device;
use crate::sys::{
    NETDEV_DOORBELL, NETDEV_DRIVER_NAMED, NETDEV_DRIVER_RUST, NETDEV_REGISTER, NETRING_BYTES, NETRING_DRIVER_AT,
    NETRING_HEADER_BYTES, NETRING_LINK_AT, NETRING_MAC_AT, NETRING_MAGIC, NETRING_MAGIC_AT, NETRING_NAME_AT,
    NETRING_NAME_BYTES, NETRING_RX_HEAD_AT, NETRING_RX_TAIL_AT, NETRING_SLOT_BYTES, NETRING_SLOTS, NETRING_SPEED_AT,
    NETRING_TX_HEAD_AT, NETRING_TX_TAIL_AT, SYS_NETDEV, syscall,
};

/// The biggest frame a slot takes (without the FCS).
pub const MAX_FRAME: usize = NETRING_SLOT_BYTES - 4;

/// The network ring of the kernel. Сетевое кольцо ядра.
pub struct NetRing {
    ring: Dma,
}

impl NetRing {
    /// Allocate the ring and write its header: the card's `mac`, the driver's
    /// `name` (`a-z0-9_-`, up to 23; the system shows `<name> (rust)`).
    ///
    /// Выделить кольцо и записать заголовок: MAC карты, имя драйвера.
    pub fn new(mac: [u8; 6], name: &str) -> Result<Self> {
        Self::with_driver(mac, name, NETDEV_DRIVER_RUST)
    }

    /// As [`NetRing::new`] with the driver id of the header
    /// (`sys::NETDEV_DRIVER_NAMED` - `<name> (linux)`, for kernels before 21.12).
    pub fn with_driver(mac: [u8; 6], name: &str, driver: u32) -> Result<Self> {
        if mac == [0; 6] || mac[0] & 1 != 0 {
            return Err(Error::Driver("the MAC address is zero or a group address"));
        }
        if name.is_empty() || name.len() >= NETRING_NAME_BYTES || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            return Err(Error::Driver("the driver name of the ring: a-z, 0-9, _ and -, up to 23"));
        }
        let ring = Dma::new(NETRING_BYTES)?;
        for (at, byte) in mac.iter().enumerate() {
            ring.write8(NETRING_MAC_AT + at, *byte);
        }
        for (at, byte) in name.bytes().enumerate() {
            ring.write8(NETRING_NAME_AT + at, byte);
        }
        ring.write32(NETRING_DRIVER_AT, driver);
        fence(Ordering::Release);
        ring.write32(NETRING_MAGIC_AT, NETRING_MAGIC);
        Ok(Self { ring })
    }

    /// Make the card of `dev` a network interface of the system.
    /// Сделать карту сетевым интерфейсом системы.
    pub fn register(&self, dev: &Device) -> Result<()> {
        // SAFETY: numbers.
        let answer = unsafe { syscall(SYS_NETDEV, NETDEV_REGISTER, dev.handle(), self.ring.phys() as usize) };
        if answer < 0 && self.ring.read32(NETRING_DRIVER_AT) == NETDEV_DRIVER_RUST {
            // A kernel before 21.12 does not know the id of a Rust driver.
            self.ring.write32(NETRING_DRIVER_AT, NETDEV_DRIVER_NAMED);
            // SAFETY: numbers.
            let again = unsafe { syscall(SYS_NETDEV, NETDEV_REGISTER, dev.handle(), self.ring.phys() as usize) };
            return Error::check(again).map(drop);
        }
        Error::check(answer).map(drop)
    }

    /// The cable and the speed (Mbit/s, 0 - unknown).
    pub fn set_link(&self, up: bool, mbit: u32) {
        self.ring.write32(NETRING_SPEED_AT, mbit);
        self.ring.write32(NETRING_LINK_AT, u32::from(up));
    }

    /// Free rx slots (frames the kernel has not taken yet fill the rest).
    #[must_use]
    pub fn rx_room(&self) -> usize {
        let used = self.ring.read32(NETRING_RX_HEAD_AT).wrapping_sub(self.ring.read32(NETRING_RX_TAIL_AT)) as usize;
        NETRING_SLOTS.saturating_sub(used)
    }

    /// A frame from the card to the kernel; `false` - the ring is full or the
    /// frame too big (dropped). Кадр от карты ядру.
    pub fn rx_push(&self, frame: &[u8]) -> bool {
        let head = self.ring.read32(NETRING_RX_HEAD_AT);
        if self.rx_room() == 0 || frame.len() > MAX_FRAME || frame.is_empty() {
            return false;
        }
        let at = NETRING_HEADER_BYTES + (head as usize % NETRING_SLOTS) * NETRING_SLOT_BYTES;
        self.ring.write16(at, frame.len() as u16);
        self.ring.write_bytes(at + 4, frame);
        fence(Ordering::Release);
        self.ring.write32(NETRING_RX_HEAD_AT, head.wrapping_add(1));
        true
    }

    /// The next frame from the kernel, copied into `out`; it stays in the ring
    /// until [`NetRing::tx_done`]. Следующий кадр от ядра.
    pub fn tx_peek(&self, out: &mut [u8; NETRING_SLOT_BYTES]) -> Option<usize> {
        let head = self.ring.read32(NETRING_TX_HEAD_AT);
        let tail = self.ring.read32(NETRING_TX_TAIL_AT);
        if head == tail {
            return None;
        }
        fence(Ordering::Acquire);
        let at = NETRING_HEADER_BYTES + NETRING_SLOTS * NETRING_SLOT_BYTES + (tail as usize % NETRING_SLOTS) * NETRING_SLOT_BYTES;
        let len = usize::from(self.ring.read16(at)).min(MAX_FRAME);
        self.ring.read_bytes(at + 4, &mut out[..len]);
        Some(len)
    }

    /// The frame of [`NetRing::tx_peek`] went to the card.
    pub fn tx_done(&self) {
        let tail = self.ring.read32(NETRING_TX_TAIL_AT);
        self.ring.write32(NETRING_TX_TAIL_AT, tail.wrapping_add(1));
    }

    /// "Frames are in the rx ring": wake the kernel's network task now.
    pub fn doorbell(&self) {
        // SAFETY: numbers.
        unsafe { syscall(SYS_NETDEV, NETDEV_DOORBELL, 0, 0) };
    }
}

/// A network card for [`serve`]. Сетевая карта для [`serve`].
///
/// All methods are called from one loop, one at a time; none should block for
/// long (the loop also carries the frames of the kernel).
pub trait NetCard {
    /// The name of the driver in the system (`<name> (rust)`); by default the
    /// package name. Имя драйвера в системе.
    fn name(&self) -> &str {
        crate::log::name()
    }

    /// The hardware address. Адрес карты.
    fn mac(&self) -> [u8; 6];

    /// The cable is in, and the speed in Mbit/s (0 - unknown).
    /// Кабель вставлен; скорость.
    fn link(&mut self) -> (bool, u32);

    /// The card interrupted (or the loop woke for another reason): read and
    /// clear its cause register **here** - before the next wait.
    /// Карта прервала: прочитать и снять причину **здесь**.
    fn interrupt(&mut self) {}

    /// Hand the received frames to `deliver`, at most `budget` of them; how
    /// many were handed. `deliver` returns `false` when the kernel's ring is
    /// full - keep the frame in the card then and stop.
    /// Отдать принятые кадры, не больше `budget`.
    fn receive(&mut self, budget: usize, deliver: &mut dyn FnMut(&[u8]) -> bool) -> usize;

    /// Send one frame; `false` - no room in the card's queue now (the loop
    /// tries again later). Отправить кадр; `false` - очередь карты полна.
    fn transmit(&mut self, frame: &[u8]) -> bool;

    /// Take back what the card has sent (descriptors done).
    fn reclaim(&mut self) {}

    /// `(received, sent)` frames, for the log line every 5 s.
    fn counters(&self) -> (u64, u64) {
        (0, 0)
    }
}

/// Run a network driver: the ring, the registration, then the loop - wait for
/// an interrupt or the doorbell, [`NetCard::interrupt`], the link, received
/// frames to the kernel, the kernel's frames to the card. Never returns; an
/// error of the start ends the program (`drvd` sees it).
///
/// Запустить сетевой драйвер: кольцо, регистрация, затем цикл. Не
/// возвращается.
pub fn serve(dev: &Device, card: &mut dyn NetCard) -> ! {
    match run(dev, card) {
        Ok(never) => match never {},
        Err(error) => {
            crate::log!("the network interface did not start: {error}");
            crate::sys::exit(1)
        }
    }
}

enum Never {}

fn run(dev: &Device, card: &mut dyn NetCard) -> Result<Never> {
    let mac = card.mac();
    let ring = NetRing::new(mac, card.name())?;
    let (mut up, mut mbit) = card.link();
    ring.set_link(up, mbit);
    ring.register(dev)?;
    crate::log!("{} (rust) is a network interface of the system, hardware address {}", card.name(), Mac(&mac));
    crate::log!("link {}{}", if up { "up" } else { "down" }, if up && mbit > 0 { alloc::format!(", {mbit} Mbit/s") } else { alloc::string::String::new() });
    let mut frame = alloc::boxed::Box::new([0u8; NETRING_SLOT_BYTES]);
    let mut pending_tx = false;
    let mut last_report = crate::time::uptime_ms();
    let mut shown = (0u64, 0u64);
    loop {
        // Short while the card's queue held a frame back; otherwise until an
        // interrupt, the doorbell of the kernel, or a second for the link.
        let wait = if pending_tx { 1 } else { 1000 };
        let _ = dev.wait_irq(wait)?;
        card.interrupt();
        let link = card.link();
        if link != (up, mbit) {
            (up, mbit) = link;
            ring.set_link(up, mbit);
            crate::log!("link {}", if up { "up" } else { "down" });
        }
        let room = ring.rx_room();
        let got = if room > 0 { card.receive(room, &mut |data: &[u8]| ring.rx_push(data)) } else { 0 };
        if got > 0 {
            ring.doorbell();
        }
        card.reclaim();
        pending_tx = false;
        while let Some(len) = ring.tx_peek(&mut frame) {
            if !card.transmit(&frame[..len]) {
                pending_tx = true;
                break;
            }
            ring.tx_done();
        }
        let now = crate::time::uptime_ms();
        if now.saturating_sub(last_report) >= 5_000 {
            last_report = now;
            let counters = card.counters();
            if counters != shown {
                shown = counters;
                crate::log!("frames received {}, sent {}", counters.0, counters.1);
            }
        }
    }
}
