// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев

//! Intel 8254x (e1000) for the driver host - the stage 2 stand-in.
//!
//! Written in Rust from the 8254x register description (the same one the
//! kernel's own `net/e1000.rs` follows); no Linux source is in this file. It
//! walks the way a Linux driver walks and that the layer has to carry:
//!
//! 1. PCI configuration space through `SYS_DEVICE_CONFIG` (`pci_read_config_*`);
//! 2. BAR 0 through `SYS_DEVICE_MAP` (`ioremap`);
//! 3. descriptor rings and buffers in `SYS_DMA_ALLOC` memory
//!    (`dma_alloc_coherent`), with the physical addresses the card needs;
//! 4. reset, the hardware address from the EEPROM (`e1000_read_mac_addr`);
//! 5. the interrupt (`request_irq`): the cause register is read and cleared in
//!    the loop of the host;
//! 6. rx/tx rings of 16 descriptors (`e1000_clean_rx_irq`, `e1000_xmit_frame`);
//!    the frames cross into the kernel through the network ring.

use user_progs::{device_config_read, device_config_write, device_map, dma_alloc, sleep_ms};

use crate::{Ring, hex, mac_text};

const VENDOR_INTEL: u16 = 0x8086;
/// 82540EM - the card QEMU emulates with `-device e1000`.
const DEVICE_82540EM: u16 = 0x100E;

const REG_CTRL: usize = 0x0000;
const REG_STATUS: usize = 0x0008;
const REG_EERD: usize = 0x0014;
const REG_ICR: usize = 0x00C0;
const REG_ITR: usize = 0x00C4;
const REG_IMS: usize = 0x00D0;
const REG_IMC: usize = 0x00D8;
const REG_RCTL: usize = 0x0100;
const REG_TCTL: usize = 0x0400;
const REG_TIPG: usize = 0x0410;
const REG_RDBAL: usize = 0x2800;
const REG_RDBAH: usize = 0x2804;
const REG_RDLEN: usize = 0x2808;
const REG_RDH: usize = 0x2810;
const REG_RDT: usize = 0x2818;
const REG_TDBAL: usize = 0x3800;
const REG_TDBAH: usize = 0x3804;
const REG_TDLEN: usize = 0x3808;
const REG_TDH: usize = 0x3810;
const REG_TDT: usize = 0x3818;
const REG_MTA: usize = 0x5200;
const MTA_WORDS: usize = 128;
const REG_RAL0: usize = 0x5400;
const REG_RAH0: usize = 0x5404;

const CTRL_SLU: u32 = 1 << 6;
const CTRL_ASDE: u32 = 1 << 5;
const CTRL_RST: u32 = 1 << 26;
const STATUS_LU: u32 = 1 << 1;
const EERD_START: u32 = 1 << 0;
const EERD_DONE: u32 = 1 << 4;
const RCTL_EN: u32 = 1 << 1;
const RCTL_BAM: u32 = 1 << 15;
const RCTL_SECRC: u32 = 1 << 26;
const TCTL_EN: u32 = 1 << 1;
const TCTL_PSP: u32 = 1 << 3;
const TCTL_CT: u32 = 0x0F << 4;
const TCTL_COLD: u32 = 0x40 << 12;
const TIPG_DEFAULT: u32 = 10 | (8 << 10) | (6 << 20);
const RAH_AV: u32 = 1 << 31;
const ICR_LSC: u32 = 1 << 2;
const ICR_RXDMT0: u32 = 1 << 4;
const ICR_RXO: u32 = 1 << 6;
const ICR_RXT0: u32 = 1 << 7;
const CAUSES: u32 = ICR_LSC | ICR_RXDMT0 | ICR_RXO | ICR_RXT0;

const DESC_DD: u8 = 1 << 0;
const DESC_EOP: u8 = 1 << 1;
const TX_EOP: u8 = 1 << 0;
const TX_IFCS: u8 = 1 << 1;
const TX_RS: u8 = 1 << 3;

const RING: usize = 32;
const DESC: usize = 16;
const BUFFER: usize = 2048;

/// Does this host carry a driver for the device.
pub fn drives(vendor: u16, device: u16) -> bool {
    vendor == VENDOR_INTEL && device == DEVICE_82540EM
}

pub struct E1000 {
    regs: usize,
    /// The rings: rx descriptors at 0, tx descriptors at 1024 of the first page.
    hw: usize,
    hw_phys: u64,
    rx_next: usize,
    tx_next: usize,
    mac: [u8; 6],
    received: u64,
    sent: u64,
    interrupts: u64,
    link_up: bool,
    announced_rx: bool,
    announced_tx: bool,
    announced_irq: bool,
}

impl E1000 {
    fn read(&self, reg: usize) -> u32 {
        // SAFETY: BAR 0 is mapped whole by the kernel; the offsets are the card's registers.
        unsafe { ((self.regs + reg) as *const u32).read_volatile() }
    }

    fn write(&self, reg: usize, value: u32) {
        // SAFETY: see `read`.
        unsafe { ((self.regs + reg) as *mut u32).write_volatile(value) }
    }

    fn rx_desc(&self, index: usize) -> usize {
        self.hw + index * DESC
    }

    fn tx_desc(&self, index: usize) -> usize {
        self.hw + 1024 + index * DESC
    }

    fn rx_buffer(&self, index: usize) -> usize {
        self.hw + 4096 + index * BUFFER
    }

    fn tx_buffer(&self, index: usize) -> usize {
        self.hw + 4096 + RING * BUFFER + index * BUFFER
    }

    pub fn mac(&self) -> [u8; 6] {
        self.mac
    }

    /// (frames received, frames sent, interrupts)
    pub fn counters(&self) -> (u64, u64, u64) {
        (self.received, self.sent, self.interrupts)
    }

    fn eeprom_word(&self, word: u32) -> Option<u16> {
        self.write(REG_EERD, EERD_START | (word << 8));
        for _ in 0..100_000 {
            let value = self.read(REG_EERD);
            if value & EERD_DONE != 0 {
                return Some((value >> 16) as u16);
            }
        }
        None
    }

    /// Take the card: the steps of `e1000_probe` + `e1000_open`.
    pub fn open(handle: usize) -> Result<Self, (&'static str, i64)> {
        // 1. Configuration space: who is this, and what did the kernel switch on.
        let id = device_config_read(handle, 0x00, 4);
        let sub = device_config_read(handle, 0x2C, 4);
        let command = device_config_read(handle, 0x04, 2);
        if id < 0 || sub < 0 || command < 0 {
            return Err(("cannot read the PCI configuration space", id.min(sub).min(command)));
        }
        let mut b = [[0u8; 16]; 4];
        let [b0, b1, b2, b3] = &mut b;
        user_progs::Line::new()
            .str("ldhost: PCI ")
            .str(hex((id & 0xFFFF) as u64, 4, b0))
            .str(":")
            .str(hex((id >> 16) as u64 & 0xFFFF, 4, b1))
            .str(" subsystem ")
            .str(hex((sub & 0xFFFF) as u64, 4, b2))
            .str(":")
            .str(hex((sub >> 16) as u64 & 0xFFFF, 4, b3))
            .str(" command ")
            .str(hex(command as u64, 4, &mut [0u8; 16]))
            .end();
        // The card must be a bus master and answer memory (the kernel did it;
        // a driver says it itself, as `pci_set_master` does).
        let want = (command as u32) | 0x0006;
        if device_config_write(handle, 0x04, 2, want) < 0 {
            return Err(("cannot set the PCI command register", -1));
        }
        // The BARs are the kernel's: the write is refused.
        let refused = device_config_write(handle, 0x10, 4, 0);
        if refused != user_abi::ERR_PERMISSION {
            return Err(("the kernel let the program move a BAR", refused));
        }

        // 2. The registers.
        let regs = device_map(handle, 0);
        if regs < 0 {
            return Err(("cannot map BAR 0", regs));
        }

        // 3. Rings and buffers in DMA memory.
        let mut hw_phys = 0u64;
        let hw = dma_alloc(4096 + 2 * RING * BUFFER, &mut hw_phys);
        if hw < 0 {
            return Err(("no DMA memory for the descriptor rings", hw));
        }

        let mut nic = Self {
            regs: regs as usize,
            hw: hw as usize,
            hw_phys,
            rx_next: 0,
            tx_next: 0,
            mac: [0; 6],
            received: 0,
            sent: 0,
            interrupts: 0,
            link_up: false,
            announced_rx: false,
            announced_tx: false,
            announced_irq: false,
        };

        // 4. Reset and the hardware address.
        nic.write(REG_IMC, u32::MAX);
        nic.write(REG_CTRL, nic.read(REG_CTRL) | CTRL_RST);
        let mut waited = 0;
        while nic.read(REG_CTRL) & CTRL_RST != 0 {
            sleep_ms(1);
            waited += 1;
            if waited > 200 {
                return Err(("the card did not come out of reset", 0));
            }
        }
        nic.write(REG_IMC, u32::MAX);
        let _ = nic.read(REG_ICR);

        let mut mac = [0u8; 6];
        for word in 0..3u32 {
            let Some(value) = nic.eeprom_word(word) else {
                return Err(("the EEPROM does not answer", i64::from(word)));
            };
            mac[word as usize * 2] = value as u8;
            mac[word as usize * 2 + 1] = (value >> 8) as u8;
        }
        let low = nic.read(REG_RAL0).to_le_bytes();
        let high = nic.read(REG_RAH0);
        let filter = [low[0], low[1], low[2], low[3], high as u8, (high >> 8) as u8];
        let (mut t1, mut t2) = ([0u8; 17], [0u8; 17]);
        user_progs::Line::new()
            .str("ldhost: e1000 EEPROM address ")
            .str(mac_text(&mac, &mut t1))
            .str(if filter == mac && high & RAH_AV != 0 { ", the receive filter agrees: " } else { ", the receive filter says " })
            .str(mac_text(&filter, &mut t2))
            .end();
        if mac == [0; 6] || mac[0] & 1 != 0 {
            return Err(("the EEPROM holds no usable address", 0));
        }
        nic.mac = mac;

        // 5. Receive filter, rings, interrupts, the line.
        let low = u32::from_le_bytes([mac[0], mac[1], mac[2], mac[3]]);
        let high = u32::from(u16::from_le_bytes([mac[4], mac[5]]));
        nic.write(REG_RAL0, low);
        nic.write(REG_RAH0, high | RAH_AV);
        for word in 0..MTA_WORDS {
            nic.write(REG_MTA + word * 4, 0);
        }
        let rx_ring = nic.hw_phys;
        let tx_ring = nic.hw_phys + 1024;
        for index in 0..RING {
            let buffer = nic.hw_phys + (4096 + index * BUFFER) as u64;
            // SAFETY: inside the DMA page of the rings.
            unsafe { (nic.rx_desc(index) as *mut u64).write_volatile(buffer) };
        }
        nic.write(REG_RDBAL, rx_ring as u32);
        nic.write(REG_RDBAH, (rx_ring >> 32) as u32);
        nic.write(REG_RDLEN, (RING * DESC) as u32);
        nic.write(REG_RDH, 0);
        nic.write(REG_RDT, (RING - 1) as u32);
        nic.write(REG_RCTL, RCTL_EN | RCTL_BAM | RCTL_SECRC);
        nic.write(REG_TDBAL, tx_ring as u32);
        nic.write(REG_TDBAH, (tx_ring >> 32) as u32);
        nic.write(REG_TDLEN, (RING * DESC) as u32);
        nic.write(REG_TDH, 0);
        nic.write(REG_TDT, 0);
        nic.write(REG_TIPG, TIPG_DEFAULT);
        nic.write(REG_TCTL, TCTL_EN | TCTL_PSP | TCTL_CT | TCTL_COLD);
        let ctrl = nic.read(REG_CTRL);
        nic.write(REG_CTRL, ctrl | CTRL_SLU | CTRL_ASDE);
        // A wake-up of a process costs a scheduler turn: let the card collect
        // frames for a millisecond (`ITR` counts 256 ns) and interrupt once for
        // the batch, as Linux's `e1000` does with its dynamic throttling.
        nic.write(REG_ITR, 3906);
        let _ = nic.read(REG_ICR);
        nic.write(REG_IMS, CAUSES);
        Ok(nic)
    }

    /// Tell the kernel the cable and the speed.
    pub fn refresh_link(&mut self, ring: &Ring) {
        let status = self.read(REG_STATUS);
        let up = status & STATUS_LU != 0;
        let mbit = match (status >> 6) & 3 {
            0 => 10,
            1 => 100,
            _ => 1000,
        };
        ring.set_link(up, if up { mbit } else { 0 });
        if up != self.link_up {
            self.link_up = up;
            if up {
                user_progs::Line::new().str("ldhost: e1000 link is up, ").num(u64::from(mbit)).str(" Mbit/s").end();
            } else {
                user_progs::println("ldhost: e1000 link is down");
            }
        }
    }

    /// One turn of the host's loop: causes, frames from the wire, frames to it.
    pub fn service(&mut self, ring: &Ring) {
        // Reading the cause register clears it - and lets the line go.
        let causes = self.read(REG_ICR);
        if causes != 0 {
            self.interrupts += 1;
            if !self.announced_irq {
                self.announced_irq = true;
                let mut b = [0u8; 16];
                user_progs::Line::new()
                    .str("ldhost: e1000 interrupt arrived, causes 0x")
                    .str(hex(u64::from(causes), 8, &mut b))
                    .end();
            }
        }
        if causes & ICR_LSC != 0 || !self.link_up {
            self.refresh_link(ring);
        }

        // Frames from the wire.
        let mut pushed = false;
        loop {
            let desc = self.rx_desc(self.rx_next);
            // SAFETY: a descriptor of the ring in DMA memory.
            let status = unsafe { ((desc + 12) as *const u8).read_volatile() };
            if status & DESC_DD == 0 {
                break;
            }
            // SAFETY: see above.
            let length = unsafe { ((desc + 8) as *const u16).read_volatile() } as usize;
            if status & DESC_EOP != 0 && length > 0 && length <= 1514 {
                // SAFETY: the buffer of this descriptor, `length` bytes.
                let frame = unsafe { core::slice::from_raw_parts(self.rx_buffer(self.rx_next) as *const u8, length) };
                if ring.rx_push(frame) {
                    pushed = true;
                    self.received += 1;
                    if !self.announced_rx {
                        self.announced_rx = true;
                        user_progs::Line::new().str("ldhost: e1000 first frame from the wire, ").num(length as u64).str(" bytes").end();
                    }
                }
            }
            // SAFETY: the same descriptor; the buffer goes back to the card.
            unsafe { ((desc + 12) as *mut u8).write_volatile(0) };
            self.write(REG_RDT, self.rx_next as u32);
            self.rx_next = (self.rx_next + 1) % RING;
        }

        if pushed {
            // The kernel's network task takes them now, not on its timer.
            user_progs::netdev_doorbell();
        }

        // Frames from the kernel.
        let mut frame = [0u8; crate::NETRING_SLOT_BYTES];
        while let Some(length) = ring.tx_peek(&mut frame) {
            if !self.transmit(&frame[..length]) {
                break;
            }
            ring.tx_done();
        }
    }

    /// Put one frame into the tx ring; `false` - no free descriptor yet.
    fn transmit(&mut self, frame: &[u8]) -> bool {
        if frame.is_empty() || frame.len() > 1514 {
            return true;
        }
        let index = self.tx_next;
        let desc = self.tx_desc(index);
        // SAFETY: a descriptor of the ring.
        let (status, old) = unsafe { (((desc + 12) as *const u8).read_volatile(), ((desc + 8) as *const u16).read_volatile()) };
        if old != 0 && status & DESC_DD == 0 {
            return false;
        }
        let buffer = self.tx_buffer(index);
        // SAFETY: the buffer of this descriptor.
        unsafe {
            for (at, byte) in frame.iter().enumerate() {
                ((buffer + at) as *mut u8).write_volatile(*byte);
            }
        }
        let phys = self.hw_phys + (4096 + RING * BUFFER + index * BUFFER) as u64;
        // SAFETY: the description first, the command after, as the card reads it whole.
        unsafe {
            (desc as *mut u64).write_volatile(phys);
            ((desc + 8) as *mut u16).write_volatile(frame.len() as u16);
            ((desc + 10) as *mut u8).write_volatile(0);
            ((desc + 11) as *mut u8).write_volatile(TX_EOP | TX_IFCS | TX_RS);
            ((desc + 12) as *mut u8).write_volatile(0);
            ((desc + 13) as *mut u8).write_volatile(0);
            ((desc + 14) as *mut u16).write_volatile(0);
        }
        self.tx_next = (index + 1) % RING;
        self.write(REG_TDT, self.tx_next as u32);
        self.sent += 1;
        if !self.announced_tx {
            self.announced_tx = true;
            user_progs::Line::new().str("ldhost: e1000 first frame to the wire, ").num(frame.len() as u64).str(" bytes").end();
        }
        true
    }
}
