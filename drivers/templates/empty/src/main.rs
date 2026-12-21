// SPDX-License-Identifier: MIT OR Apache-2.0
//
// @NAME@ - a driver for FossAi written in Rust (DDK template "empty").
//
// It takes the card, tells what it has (ids, revision, BARs, capabilities),
// maps the first memory BAR and then waits for interrupts. Write the driver
// from here: the registers of the card are `regs.read32(offset)` /
// `regs.write32(offset, value)`, DMA memory is `dev.dma(bytes)`, and a network
// card becomes an interface of the system with `fossai_driver::net::serve`
// (see the template "net").
//
// Берёт карту, рассказывает о ней (коды, ревизия, BAR, возможности),
// отображает первый BAR памяти и ждёт прерываний. Драйвер пишется отсюда.

#![no_std]
#![no_main]

use fossai_driver::prelude::*;

fossai_driver::driver_main!(main);

/// The card of this driver (ddk new --pci). Карта этого драйвера.
const PCI_ID: (u16, u16) = (@VENDOR@, @DEVICE@);

fn main(args: Args) -> Result<()> {
    let dev = Device::from_args(&args)?;
    if (dev.vendor(), dev.device()) != PCI_ID {
        log!("note: written for {:04x}:{:04x}, started for {:04x}:{:04x}", PCI_ID.0, PCI_ID.1, dev.vendor(), dev.device());
    }
    let class = dev.config_read32(0x08)?;
    let (sub_vendor, sub_device) = dev.subsystem()?;
    log!("revision {:#04x}, class {:06x}, subsystem {sub_vendor:04x}:{sub_device:04x}", class & 0xFF, class >> 8);
    for (id, name) in [(0x01, "power management"), (0x05, "MSI"), (0x10, "PCI Express"), (0x11, "MSI-X")] {
        if let Some(at) = dev.find_capability(id)? {
            log!("capability {name} at {at:#x}");
        }
    }
    let mut regs: Option<Mmio> = None;
    let mut bar = 0;
    while bar < 6 {
        let word = dev.config_read32(0x10 + 4 * bar)?;
        // A 64-bit memory BAR takes the next slot too.
        let next = if word & 0b111 == 0b100 { bar + 2 } else { bar + 1 };
        if let Ok(size) = dev.bar_size(bar) {
            if word & 1 != 0 {
                log!("BAR{bar}: I/O ports at {:#x}, {size}", word & 0xFFFC);
            } else {
                log!("BAR{bar}: memory, {} KiB", size / 1024);
                if regs.is_none() {
                    regs = Some(dev.map_bar(bar)?);
                }
            }
        }
        bar = next;
    }
    if let Some(regs) = &regs {
        log!("first register: {:#010x}", regs.read32(0));
    }
    log!("ready; waiting for interrupts");
    let mut count = 0u64;
    let mut told = uptime_ms();
    loop {
        if let Irq::Came(n) = dev.wait_irq(1000)? {
            // Clear the cause in the card's register here (INTx).
            count += n;
        }
        if uptime_ms().saturating_sub(told) >= 10_000 {
            told = uptime_ms();
            log!("{count} interrupt(s) so far");
        }
    }
}
