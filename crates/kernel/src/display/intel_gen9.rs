//! Intel graphics Gen9 … display 13 (Skylake … Raptor Lake): what is
//! connected, read-only (30.11, веха «драйверы»).
//!
//! `intel.rs` switches the panel mode on Gen5–8; on newer chips the firmware
//! (GOP) already gives the panel its own mode, and setting other modes or
//! lighting a second monitor needs DPLLs, link training and power wells —
//! not done. This module tells what the machine has, so the next step can be
//! written against real logs:
//!
//! - platform and display version by PCI ID (`intel_disp::identify`);
//! - the VBT from the ACPI OpRegion (`ASLS`, mailbox 4 or `RVDA`): every
//!   port the board wires, as eDP/DP/HDMI/DVI, with its DDC pin and AUX
//!   channel;
//! - what the firmware lit: transcoders → port, signal, lanes, active size;
//!   `DDI_BUF_CTL` per port; the hotplug status bits per port;
//! - the monitor on each port: EDID over GMBUS (HDMI/DVI — the PCH I²C
//!   controller is always powered) or I²C-over-AUX (DP/eDP, only on ports
//!   the firmware lit: an unlit Type-C/DP port's AUX power well may be off,
//!   and this module writes no power-well register).
//!
//! At boot the report goes to the log (`intel-gfx` lines); `intel outputs`
//! runs it again — that is the hotplug check: plug a monitor in, run it.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use intel_disp::vbt::{self, Output, Vbt, VbtAt};
use intel_disp::{Platform, dpaux as aux, gmbus, state};

use crate::mm::{PageFlags, PhysAddr, VirtAddr};
use crate::sync::SpinLock;

/// Register window mapped: everything used lies below 1 MiB (`0xC5120`).
const MMIO_LEN: usize = 1024 * 1024;

struct Gpu {
    device: crate::pci::Device,
    platform: Platform,
    mmio: VirtAddr,
    vbt: Option<Vbt>,
    vbt_note: String,
}

static GPU: SpinLock<Option<Gpu>> = SpinLock::new(None);
/// Probed once (found or not).
static PROBED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

impl Gpu {
    fn read(&self, offset: usize) -> u32 {
        // SAFETY: the window is mapped as device memory; offsets are below `MMIO_LEN`.
        unsafe { ((self.mmio.as_usize() + offset) as *const u32).read_volatile() }
    }

    fn write(&self, offset: usize, value: u32) {
        // SAFETY: see `read`; only GMBUS, AUX and clock-gate registers are written.
        unsafe { ((self.mmio.as_usize() + offset) as *mut u32).write_volatile(value) }
    }

    fn wait(&self, offset: usize, ms: u64, done: impl Fn(u32) -> bool) -> Option<u32> {
        let until = crate::time::uptime_ns().saturating_add(ms * 1_000_000);
        for _ in 0..20_000_000u32 {
            let v = self.read(offset);
            if done(v) {
                return Some(v);
            }
            if crate::time::uptime_ns() >= until {
                break;
            }
            core::hint::spin_loop();
        }
        let v = self.read(offset);
        done(v).then_some(v)
    }

    /// `len` bytes from I²C address `addr`, register `index`, over GMBUS `pin`.
    fn gmbus_read(&self, pin: u8, addr: u8, index: u8, out: &mut [u8]) -> Result<(), &'static str> {
        let gate = gmbus::clock_gate(self.platform.pch);
        if let Some((reg, bit)) = gate {
            self.write(reg, self.read(reg) | bit);
        }
        let result = self.gmbus_transfer(pin, addr, index, out);
        // Bus back to idle whatever happened.
        self.write(gmbus::GMBUS1, gmbus::STOP);
        let _ = self.wait(gmbus::GMBUS2, 10, |v| v & gmbus::ACTIVE == 0);
        if result.is_err() {
            self.write(gmbus::GMBUS1, gmbus::SW_CLR_INT);
            self.write(gmbus::GMBUS1, 0);
        }
        self.write(gmbus::GMBUS0, 0);
        if let Some((reg, bit)) = gate {
            self.write(reg, self.read(reg) & !bit);
        }
        result
    }

    fn gmbus_transfer(&self, pin: u8, addr: u8, index: u8, out: &mut [u8]) -> Result<(), &'static str> {
        self.write(gmbus::GMBUS0, 0);
        self.write(gmbus::GMBUS4, 0);
        self.write(gmbus::GMBUS0, gmbus::select(pin));
        self.write(gmbus::GMBUS1, gmbus::read_command(addr, out.len(), Some(index)));
        let mut at = 0;
        while at < out.len() {
            let status = self
                .wait(gmbus::GMBUS2, 50, |v| v & (gmbus::HW_RDY | gmbus::SATOER) != 0)
                .ok_or("GMBUS timeout")?;
            if status & gmbus::SATOER != 0 {
                return Err("no answer (NAK)");
            }
            at += gmbus::unpack(self.read(gmbus::GMBUS3), &mut out[at..]);
        }
        let status = self
            .wait(gmbus::GMBUS2, 50, |v| v & (gmbus::HW_WAIT_PHASE | gmbus::SATOER) != 0)
            .ok_or("GMBUS did not finish")?;
        if status & gmbus::SATOER != 0 {
            return Err("NAK at the end");
        }
        Ok(())
    }

    /// One AUX message; the received bytes go to `reply`, the count back.
    fn aux_transfer(&self, ch: u8, message: &[u8], reply: &mut [u8; 20]) -> Result<usize, &'static str> {
        let ctl = aux::ctl(ch);
        self.wait(ctl, 3, |v| v & aux::SEND_BUSY == 0).ok_or("AUX busy")?;
        for _ in 0..5 {
            let words = aux::pack(message);
            for (i, &w) in words.iter().enumerate().take(message.len().div_ceil(4)) {
                self.write(aux::data(ch, i), w);
            }
            self.write(ctl, aux::send_ctl(message.len()));
            let status = self.wait(ctl, 10, |v| v & aux::SEND_BUSY == 0).ok_or("AUX stuck")?;
            self.write(ctl, status | aux::DONE | aux::TIME_OUT_ERROR | aux::RECEIVE_ERROR);
            if status & (aux::TIME_OUT_ERROR | aux::RECEIVE_ERROR) != 0 {
                spin_us(500);
                continue;
            }
            let n = aux::received(status);
            if n == 0 || n > 20 {
                return Err("AUX empty reply");
            }
            let mut words = [0u32; 5];
            for (i, w) in words.iter_mut().enumerate().take(n.div_ceil(4)) {
                *w = self.read(aux::data(ch, i));
            }
            aux::unpack(&words, &mut reply[..n]);
            return Ok(n);
        }
        Err("AUX timeout")
    }

    /// I²C-over-AUX message with DEFER retries; the reply bytes after the
    /// status byte go to `out`.
    fn aux_i2c(&self, ch: u8, req: u8, addr: u32, size: usize, payload: &[u8], out: &mut [u8]) -> Result<usize, &'static str> {
        let (message, len) = aux::request(req, addr, size, payload);
        for _ in 0..7 {
            let mut reply = [0u8; 20];
            let n = self.aux_transfer(ch, &message[..len], &mut reply)?;
            match aux::i2c_reply(reply[0]) {
                aux::Reply::Ack => {
                    let got = (n - 1).min(out.len());
                    out[..got].copy_from_slice(&reply[1..=got]);
                    return Ok(got);
                }
                aux::Reply::Defer => spin_us(500),
                aux::Reply::Nack => return Err("sink said NAK"),
            }
        }
        Err("sink kept deferring")
    }

    /// EDID block 0 over AUX (I²C address 0x50).
    fn aux_edid(&self, ch: u8, out: &mut [u8; 128]) -> Result<(), &'static str> {
        let result = (|| {
            self.aux_i2c(ch, aux::I2C_WRITE | aux::I2C_MOT, 0x50, 1, &[0], &mut [])?;
            let mut at = 0;
            while at < out.len() {
                let size = aux::MAX_PAYLOAD.min(out.len() - at);
                let got = self.aux_i2c(ch, aux::I2C_READ | aux::I2C_MOT, 0x50, size, &[], &mut out[at..at + size])?;
                if got == 0 {
                    return Err("short EDID read");
                }
                at += got;
            }
            Ok(())
        })();
        // End the I²C transaction (address-only, no MOT).
        let _ = self.aux_i2c(ch, aux::I2C_READ, 0x50, 0, &[], &mut []);
        result
    }
}

fn spin_us(us: u64) {
    let until = crate::time::uptime_ns().saturating_add(us * 1000);
    for _ in 0..10_000_000u32 {
        if crate::time::uptime_ns() >= until {
            return;
        }
        core::hint::spin_loop();
    }
}

/// Find the adapter, map its registers, read the VBT. `false` — no Gen9+
/// Intel graphics here.
fn find() -> bool {
    if PROBED.swap(true, core::sync::atomic::Ordering::AcqRel) {
        return GPU.lock().is_some();
    }
    let rsdp = crate::acpi::rsdp();
    if rsdp == 0 {
        return false;
    }
    let mut found = None;
    // SAFETY: the bus walk only reads configuration space.
    unsafe {
        if let Ok(root) = crate::pci::Root::discover(rsdp) {
            crate::pci::for_each(&root, |device| {
                if device.vendor == 0x8086 && device.class == 0x03 && intel_disp::identify(device.device).is_some() {
                    found = Some(*device);
                    return false;
                }
                true
            });
        }
    }
    let Some(device) = found else { return false };
    let Some(platform) = intel_disp::identify(device.device) else { return false };
    let Some(mmio_phys) = device.memory_bar(0) else {
        crate::kprintln!("  intel-gfx   : {} {:04x}: no register BAR", platform.name, device.device);
        return false;
    };
    let mmio = mmio_phys.to_direct_map();
    // SAFETY: the device's register BAR; nothing executes from it.
    if unsafe { crate::arch::map_active(mmio, mmio_phys, MMIO_LEN, PageFlags::READ | PageFlags::WRITE | PageFlags::DEVICE) }.is_err() {
        crate::kprintln!("  intel-gfx   : cannot map the registers");
        return false;
    }
    let (vbt, vbt_note) = read_vbt(&device);
    *GPU.lock() = Some(Gpu { device, platform, mmio, vbt, vbt_note });
    true
}

/// The VBT out of the OpRegion: `(parsed, where it came from or why not)`.
fn read_vbt(device: &crate::pci::Device) -> (Option<Vbt>, String) {
    let asls = u64::from(device.config32(vbt::ASLS));
    if asls == 0 || asls == 0xFFFF_FFFF {
        return (None, String::from("no OpRegion (ASLS 0)"));
    }
    let Some(op) = map_bytes(asls, vbt::OPREGION_SIZE) else {
        return (None, format!("cannot map the OpRegion at {asls:#x}"));
    };
    let place = match vbt::locate(op, asls) {
        Ok(place) => place,
        Err(err) => return (None, format!("OpRegion at {asls:#x}: {err}")),
    };
    let (bytes, note) = match place {
        VbtAt::Mailbox { offset, len } => (Some(&op[offset..offset + len]), format!("OpRegion {asls:#x} mailbox 4")),
        VbtAt::Physical { phys, len } => {
            let len = len.min(64 * 1024);
            (map_bytes(phys, len), format!("OpRegion {asls:#x}, RVDA {phys:#x} ({len} bytes)"))
        }
    };
    let Some(bytes) = bytes else {
        return (None, format!("{note}: cannot map"));
    };
    match vbt::parse(bytes) {
        Ok(parsed) => (Some(parsed), note),
        Err(err) => (None, format!("{note}: {err}")),
    }
}

/// Map firmware memory read-only and borrow it for the kernel's lifetime.
fn map_bytes(phys: u64, len: usize) -> Option<&'static [u8]> {
    let start = phys & !0xFFF;
    let span = (phys - start) as usize + len;
    let base = PhysAddr::new(start);
    let virt = base.to_direct_map();
    // SAFETY: ACPI firmware memory (OpRegion / VBT), only read.
    unsafe { crate::arch::map_active(virt, base, span.next_multiple_of(4096), PageFlags::READ) }.ok()?;
    // SAFETY: just mapped, `len` bytes from `phys`; the firmware keeps it.
    Some(unsafe { core::slice::from_raw_parts((virt.as_usize() + (phys - start) as usize) as *const u8, len) })
}

/// The full report: platform, VBT ports with what is on them, lit
/// transcoders, hotplug bits. `None` — no Gen9+ Intel graphics.
#[must_use]
pub fn report() -> Option<Vec<String>> {
    if !find() {
        return None;
    }
    let guard = GPU.lock();
    let gpu = guard.as_ref()?;
    let p = gpu.platform;
    let mut out = Vec::new();
    out.push(format!(
        "{} {:04x}:{:04x} {} (display {}, PCH {:?}), registers at {:#x}",
        gpu.device.address, gpu.device.vendor, gpu.device.device, p.name, p.display, p.pch,
        crate::display::physical(gpu.mmio.as_usize() as u64)
    ));
    let sde = gpu.read(state::SDEISR);
    let de_port = gpu.read(state::DE_PORT_ISR);
    let de_hpd = if p.display >= 11 { gpu.read(state::DE_HPD_ISR) } else { 0 };
    out.push(format!(
        "hotplug status: SDEISR {sde:#010x}, DE_PORT_ISR {de_port:#010x}, DE_HPD_ISR {de_hpd:#010x}, SFUSE_STRAP {:#010x}",
        gpu.read(state::SFUSE_STRAP)
    ));

    // Lit transcoders.
    let mut lit_ports = Vec::new();
    for &(name, base) in p.transcoders() {
        let Some(lit) = state::decode_ddi_func(p.display, gpu.read(state::trans_ddi_func_ctl(base))) else {
            continue;
        };
        let (w, h) = state::active_size(gpu.read(state::trans_htotal(base)), gpu.read(state::trans_vtotal(base)));
        let port = lit.port.map_or('-', intel_disp::port_letter);
        out.push(format!(
            "transcoder {name}: on -> port {port}, {}, {} bpc, {} lane(s), {w}x{h}",
            lit.mode.name(), lit.bpc, lit.lanes
        ));
        if let Some(port) = lit.port {
            lit_ports.push(port);
        }
    }
    for pipe in 0..3 {
        let ctl = gpu.read(state::plane_ctl(pipe));
        if ctl & (1 << 31) != 0 {
            let size = gpu.read(state::plane_size(pipe));
            out.push(format!(
                "plane 1 of pipe {}: control {ctl:#010x}, {}x{}, stride {:#x}, surface {:#x}",
                char::from(b'A' + pipe as u8),
                (size & 0xFFFF) + 1,
                (size >> 16) + 1,
                gpu.read(state::plane_stride(pipe)),
                gpu.read(state::plane_surf(pipe)) & !0xFFF
            ));
        }
    }

    let Some(table) = gpu.vbt.as_ref() else {
        out.push(format!("VBT: {}; ports unknown", gpu.vbt_note));
        return Some(out);
    };
    out.push(format!(
        "VBT {} from {}: {} output(s){}",
        table.version,
        gpu.vbt_note,
        table.count,
        table.panel_type.map_or(String::new(), |t| format!(", panel type {t}"))
    ));
    for child in table.children() {
        let kind = child.output();
        let Some(port) = p.port_of_dvo(child.dvo_port) else {
            out.push(format!("  {} on DVO port {} (no port on {})", kind.name(), child.dvo_port, p.name));
            continue;
        };
        let letter = intel_disp::port_letter(port);
        let buf = gpu.read(state::ddi_buf_ctl(port));
        let lit = lit_ports.contains(&port) || buf & state::DDI_BUF_ENABLE != 0;
        let (sde_mask, port_mask, hpd_mask) = p.hpd_bits(port);
        let plugged = sde & sde_mask != 0 || de_port & port_mask != 0 || de_hpd & hpd_mask != 0;
        let mut line = format!(
            "  port {letter}: {}{}{}, {}, hotplug {}",
            kind.name(),
            if child.usb_type_c { " (USB-C)" } else { "" },
            if child.thunderbolt { " (Thunderbolt)" } else { "" },
            if lit { "lit by the firmware" } else { "dark" },
            if kind.internal() { "n/a (panel)" } else if plugged { "PLUGGED" } else { "empty" }
        );
        // The monitor: GMBUS for HDMI/DVI, AUX for DP/eDP on lit ports.
        let mut edid = [0u8; 128];
        let read: Result<&'static str, &'static str> = if kind.uses_aux() {
            match p.aux_channel(child.aux_channel, port) {
                Some(ch) if lit => gpu.aux_edid(ch, &mut edid).map(|()| "AUX"),
                Some(_) => Err("not read: DP port not lit (AUX power)"),
                None => Err("no AUX channel"),
            }
        } else if matches!(kind, Output::Hdmi | Output::Dvi | Output::DpDualMode | Output::Crt) {
            match p.gmbus_pin(child.ddc_pin) {
                Some(pin) => gpu.gmbus_read(pin, 0x50, 0, &mut edid).map(|()| "GMBUS"),
                None => Err("no DDC pin"),
            }
        } else {
            Err("no EDID path")
        };
        match read {
            Ok(how) => match edid::parse(&edid) {
                Ok(monitor) => {
                    let mode = monitor.preferred().map_or(String::from("no modes"), |m| {
                        format!("{}x{}@{}", m.width, m.height, m.refresh_hz())
                    });
                    line.push_str(&format!(
                        ", monitor {} {} \"{}\" {mode} ({} modes, EDID over {how})",
                        monitor.maker_str(),
                        monitor.product,
                        monitor.name,
                        monitor.modes.len()
                    ));
                }
                Err(_) => line.push_str(&format!(", EDID over {how} unreadable ({:02x?}…)", &edid[..8])),
            },
            Err(why) => line.push_str(&format!(", EDID: {why}")),
        }
        out.push(line);
    }
    Some(out)
}

/// Boot: the report into the log (LOG.TXT on the hardware).
pub fn log_at_boot() {
    if let Some(lines) = report() {
        for line in lines {
            crate::kprintln!("  intel-gfx   : {line}");
        }
    }
}
