// SPDX-License-Identifier: MIT OR Apache-2.0
//
// @NAME@ - a network driver for FossAi written in Rust (DDK template "net").
//
// The template is a whole working driver of the Intel 8254x family (e1000;
// QEMU's 82540EM, 8086:100e): reset, MAC from the receive address registers
// or the EEPROM, receive and transmit descriptor rings in DMA memory,
// interrupts, link. For another card keep the shape - `start` (reset, rings,
// MAC), `NetCard` (receive, transmit, link, interrupt) - and replace the
// registers with the ones of its datasheet.
//
// Шаблон - рабочий драйвер Intel 8254x (e1000, 82540EM QEMU): сброс, MAC,
// кольца приёма и передачи в памяти DMA, прерывания, линк. Для другой карты
// оставьте форму (`start`, `NetCard`) и поменяйте регистры по её описанию.

#![no_std]
#![no_main]

use fossai_driver::log::Mac;
use fossai_driver::net::{self, NetCard};
use fossai_driver::prelude::*;

fossai_driver::driver_main!(main);

/// The card of this driver (ddk new --pci). Карта этого драйвера.
const PCI_ID: (u16, u16) = (@VENDOR@, @DEVICE@);

// ── Registers (Intel 8254x Software Developer's Manual, section 13) ──────────
const CTRL: usize = 0x0000;
const STATUS: usize = 0x0008;
const EERD: usize = 0x0014;
const ICR: usize = 0x00C0;
const IMS: usize = 0x00D0;
const IMC: usize = 0x00D8;
const RCTL: usize = 0x0100;
const TCTL: usize = 0x0400;
const TIPG: usize = 0x0410;
const RDBAL: usize = 0x2800;
const RDBAH: usize = 0x2804;
const RDLEN: usize = 0x2808;
const RDH: usize = 0x2810;
const RDT: usize = 0x2818;
const TDBAL: usize = 0x3800;
const TDBAH: usize = 0x3804;
const TDLEN: usize = 0x3808;
const TDH: usize = 0x3810;
const TDT: usize = 0x3818;
const MTA: usize = 0x5200;
const RAL0: usize = 0x5400;
const RAH0: usize = 0x5404;

const CTRL_ASDE: u32 = 1 << 5;
const CTRL_SLU: u32 = 1 << 6;
const CTRL_RST: u32 = 1 << 26;
const CTRL_LRST: u32 = 1 << 3;
const CTRL_ILOS: u32 = 1 << 7;
const CTRL_VME: u32 = 1 << 30;
const CTRL_PHY_RST: u32 = 1 << 31;
const STATUS_LU: u32 = 1 << 1;
const RAH_AV: u32 = 1 << 31;
const EERD_START: u32 = 1 << 0;
const EERD_DONE: u32 = 1 << 4;
const RCTL_EN: u32 = 1 << 1;
const RCTL_BAM: u32 = 1 << 15;
const RCTL_SECRC: u32 = 1 << 26;
const TCTL_EN: u32 = 1 << 1;
const TCTL_PSP: u32 = 1 << 3;
const TCTL_CT: u32 = 0x10 << 4;
const TCTL_COLD: u32 = 0x40 << 12;
/// Interrupts: transmit done, link change, receive (timer, overrun, low).
const IMS_ALL: u32 = (1 << 0) | (1 << 2) | (1 << 4) | (1 << 6) | (1 << 7);

/// Descriptors per ring; 16 bytes each.
const SLOTS: usize = 32;
const DESC: usize = 16;
/// Bytes of a packet buffer (RCTL.BSIZE = 00: 2048).
const BUFFER: usize = 2048;
/// Descriptor status: done; end of packet.
const DD: u8 = 1 << 0;
/// Transmit command: end of packet, insert FCS, report status.
const CMD_EOP: u8 = 1 << 0;
const CMD_IFCS: u8 = 1 << 1;
const CMD_RS: u8 = 1 << 3;

struct Card {
    regs: Mmio,
    /// Receive descriptors at 0, transmit descriptors at 2048.
    rings: Dma,
    /// Receive buffers, then transmit buffers.
    buffers: Dma,
    mac: [u8; 6],
    rx_next: usize,
    tx_next: usize,
    tx_clean: usize,
    frame: Box<[u8; BUFFER]>,
    received: u64,
    sent: u64,
}

const RX_RING: usize = 0;
const TX_RING: usize = 2048;

impl Card {
    fn start(dev: &Device) -> Result<Self> {
        let regs = dev.map_bar(0)?;
        log!("BAR0: {} KiB of registers", regs.len() / 1024);
        // Quiet, reset, quiet again (the reset turns interrupts back on).
        regs.write32(IMC, u32::MAX);
        regs.set32(CTRL, CTRL_RST);
        sleep_ms(10);
        if !regs.wait32(CTRL, CTRL_RST, 0, 100) {
            return Err(Error::Driver("the card did not come out of reset"));
        }
        regs.write32(IMC, u32::MAX);
        let _ = regs.read32(ICR);

        let mac = read_mac(&regs)?;
        log!("hardware address {}", Mac(&mac));

        // Link: auto speed, set link up; no PHY/link reset, no VLAN.
        let ctrl = regs.read32(CTRL) & !(CTRL_LRST | CTRL_PHY_RST | CTRL_ILOS | CTRL_VME);
        regs.write32(CTRL, ctrl | CTRL_SLU | CTRL_ASDE);
        for at in 0..128 {
            regs.write32(MTA + 4 * at, 0);
        }

        // DMA memory: descriptors below 4 GiB (the registers take 64 bits,
        // but some 8254x parts do not), buffers too.
        let rings = dev.dma_below(4096, 0xFFFF_FFFF)?;
        let buffers = dev.dma_below(2 * SLOTS * BUFFER, 0xFFFF_FFFF)?;
        for slot in 0..SLOTS {
            let desc = RX_RING + slot * DESC;
            rings.write64(desc, buffers.phys_at(slot * BUFFER));
            rings.write8(desc + 12, 0);
        }
        regs.write32(RDBAL, rings.phys_at(RX_RING) as u32);
        regs.write32(RDBAH, (rings.phys_at(RX_RING) >> 32) as u32);
        regs.write32(RDLEN, (SLOTS * DESC) as u32);
        regs.write32(RDH, 0);
        regs.write32(RDT, (SLOTS - 1) as u32);
        regs.write32(RCTL, RCTL_EN | RCTL_BAM | RCTL_SECRC);

        regs.write32(TDBAL, rings.phys_at(TX_RING) as u32);
        regs.write32(TDBAH, (rings.phys_at(TX_RING) >> 32) as u32);
        regs.write32(TDLEN, (SLOTS * DESC) as u32);
        regs.write32(TDH, 0);
        regs.write32(TDT, 0);
        regs.write32(TCTL, TCTL_EN | TCTL_PSP | TCTL_CT | TCTL_COLD);
        regs.write32(TIPG, 0x0060_200A);

        regs.write32(IMS, IMS_ALL);
        log!("rings of {SLOTS} descriptors, {} KiB of DMA memory", (rings.len() + buffers.len()) / 1024);
        Ok(Self { regs, rings, buffers, mac, rx_next: 0, tx_next: 0, tx_clean: 0, frame: Box::new([0; BUFFER]), received: 0, sent: 0 })
    }
}

/// The address: the first receive address register (the card loads it from
/// the EEPROM at reset), else the EEPROM words 0-2.
fn read_mac(regs: &Mmio) -> Result<[u8; 6]> {
    let (low, high) = (regs.read32(RAL0), regs.read32(RAH0));
    if high & RAH_AV != 0 && (low != 0 || high & 0xFFFF != 0) {
        let b = low.to_le_bytes();
        let h = high.to_le_bytes();
        return Ok([b[0], b[1], b[2], b[3], h[0], h[1]]);
    }
    let mut mac = [0u8; 6];
    for word in 0..3 {
        regs.write32(EERD, EERD_START | (word << 8));
        if !regs.wait32(EERD, EERD_DONE, EERD_DONE, 10) {
            return Err(Error::Driver("the EEPROM did not answer"));
        }
        let data = (regs.read32(EERD) >> 16) as u16;
        mac[2 * word as usize] = data as u8;
        mac[2 * word as usize + 1] = (data >> 8) as u8;
    }
    let b = mac;
    regs.write32(RAL0, u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    regs.write32(RAH0, u32::from(b[4]) | (u32::from(b[5]) << 8) | RAH_AV);
    Ok(mac)
}

impl NetCard for Card {
    fn mac(&self) -> [u8; 6] {
        self.mac
    }

    fn link(&mut self) -> (bool, u32) {
        let status = self.regs.read32(STATUS);
        let mbit = match (status >> 6) & 3 {
            0 => 10,
            1 => 100,
            _ => 1000,
        };
        (status & STATUS_LU != 0, mbit)
    }

    fn interrupt(&mut self) {
        // Reading ICR clears the cause: the INTx line goes quiet.
        let _ = self.regs.read32(ICR);
    }

    fn receive(&mut self, budget: usize, deliver: &mut dyn FnMut(&[u8]) -> bool) -> usize {
        let mut handed = 0;
        while handed < budget {
            let desc = RX_RING + self.rx_next * DESC;
            if self.rings.read8(desc + 12) & DD == 0 {
                break;
            }
            let len = usize::from(self.rings.read16(desc + 8)).min(BUFFER);
            self.buffers.read_bytes(self.rx_next * BUFFER, &mut self.frame[..len]);
            if self.rings.read8(desc + 13) == 0 && len > 0 && !deliver(&self.frame[..len]) {
                // The kernel's ring is full: the frame stays for the next pass.
                break;
            }
            // Give the descriptor back to the card.
            self.rings.write8(desc + 12, 0);
            self.regs.write32(RDT, self.rx_next as u32);
            self.rx_next = (self.rx_next + 1) % SLOTS;
            self.received += 1;
            handed += 1;
        }
        handed
    }

    fn transmit(&mut self, frame: &[u8]) -> bool {
        if (self.tx_next + 1) % SLOTS == self.tx_clean {
            self.reclaim();
            if (self.tx_next + 1) % SLOTS == self.tx_clean {
                return false;
            }
        }
        let len = frame.len().min(BUFFER);
        let slot = self.tx_next;
        let buffer = (SLOTS + slot) * BUFFER;
        self.buffers.write_bytes(buffer, &frame[..len]);
        let desc = TX_RING + slot * DESC;
        self.rings.write64(desc, self.buffers.phys_at(buffer));
        self.rings.write16(desc + 8, len as u16);
        self.rings.write8(desc + 10, 0);
        self.rings.write8(desc + 12, 0);
        self.rings.write8(desc + 11, CMD_EOP | CMD_IFCS | CMD_RS);
        self.tx_next = (slot + 1) % SLOTS;
        self.regs.barrier();
        self.regs.write32(TDT, self.tx_next as u32);
        self.sent += 1;
        true
    }

    fn reclaim(&mut self) {
        while self.tx_clean != self.tx_next && self.rings.read8(TX_RING + self.tx_clean * DESC + 12) & DD != 0 {
            self.tx_clean = (self.tx_clean + 1) % SLOTS;
        }
    }

    fn counters(&self) -> (u64, u64) {
        (self.received, self.sent)
    }
}

fn main(args: Args) -> Result<()> {
    let dev = Device::from_args(&args)?;
    if (dev.vendor(), dev.device()) != PCI_ID {
        log!("note: written for {:04x}:{:04x}, started for {:04x}:{:04x}", PCI_ID.0, PCI_ID.1, dev.vendor(), dev.device());
    }
    let mut card = Card::start(&dev)?;
    net::serve(&dev, &mut card)
}
