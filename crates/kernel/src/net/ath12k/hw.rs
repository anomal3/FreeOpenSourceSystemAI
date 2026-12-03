//! The card's register window and memory shared with it.
//!
//! BAR 0 of the WCN7850 is 2 MiB, but the chip's register space is 32 MiB:
//! offsets below 512 KiB are reached directly, everything above goes through
//! a sliding window — the page number (`offset[24:19]`) is written to the
//! window register `0x310c` with bit 30 set, and the register then appears at
//! `BAR + 512 KiB + offset[18:0]` (Linux `ath12k_pci_read32`, WCN7850 has no
//! static window map). The MHI registers sit at the start of the BAR.

use alloc::string::String;
use core::sync::atomic::Ordering;

use crate::mm::{PAGE_SIZE, PageFlags, PhysAddr};
use crate::pci;

/// Window register (Linux `WINDOW_REG_ADDRESS`).
const WINDOW_REG: usize = 0x310c;
const WINDOW_ENABLE: u32 = 1 << 30;
const WINDOW_START: u32 = 0x8_0000;
const WINDOW_RANGE_MASK: u32 = 0x7_ffff;
/// MHI registers seen through the chip address map (`PCI_MHIREGLEN_REG` ..
/// `PCI_MHI_REGION_END`): reached at the start of the BAR instead.
const MHI_REGION: (u32, u32) = (0x1e0_e100, 0x1e0_effc);

/// BAR 0, mapped uncached.
pub struct Bar {
    base: usize,
    len: usize,
    window: core::sync::atomic::AtomicU32,
}

impl Bar {
    /// Map BAR 0 of `device`.
    ///
    /// # Safety
    ///
    /// The device is the card this driver owns; nobody else maps it.
    pub unsafe fn map(device: &pci::Device) -> Result<Self, String> {
        let phys = device.memory_bar(0).ok_or_else(|| String::from("BAR 0 is not a memory BAR"))?;
        let len = device.memory_bar_size(0).unwrap_or(2 * 1024 * 1024) as usize;
        let len = len.max(1024 * 1024).next_multiple_of(PAGE_SIZE);
        let virt = phys.to_direct_map();
        let flags = PageFlags::READ | PageFlags::WRITE | PageFlags::DEVICE;
        // SAFETY: contract of the function; device registers, `DEVICE` semantics.
        unsafe { crate::arch::map_active(virt, phys, len, flags) }
            .map_err(|err| alloc::format!("cannot map BAR 0 at {:#x}: {err:?}", phys.as_u64()))?;
        Ok(Self { base: virt.as_usize(), len, window: core::sync::atomic::AtomicU32::new(u32::MAX) })
    }

    /// Virtual address of the mapping.
    pub fn base(&self) -> usize {
        self.base
    }

    /// Size of the mapped BAR.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Direct 32-bit read at a BAR offset (MHI, BHI, the always-on page).
    pub fn r(&self, offset: usize) -> u32 {
        if offset + 4 > self.len {
            return u32::MAX;
        }
        // SAFETY: inside the mapped BAR, aligned register.
        unsafe { ((self.base + offset) as *const u32).read_volatile() }
    }

    /// Direct 32-bit write at a BAR offset.
    pub fn w(&self, offset: usize, value: u32) {
        if offset + 4 > self.len {
            return;
        }
        // SAFETY: see `r`.
        unsafe { ((self.base + offset) as *mut u32).write_volatile(value) }
    }

    /// Doorbell: a 64-bit value, high word first (Linux `mhi_write_db`).
    pub fn doorbell(&self, offset: usize, value: u64) {
        self.w(offset + 4, (value >> 32) as u32);
        self.w(offset, value as u32);
    }

    fn select(&self, offset: u32) {
        let window = (offset >> 19) & 0x3f;
        if self.window.load(Ordering::Relaxed) != window {
            self.w(WINDOW_REG, WINDOW_ENABLE | window);
            let _ = self.r(WINDOW_REG);
            self.window.store(window, Ordering::Relaxed);
        }
    }

    /// Forget the window: after a SoC reset the register is cleared.
    pub fn reset_window(&self) {
        self.window.store(u32::MAX, Ordering::Relaxed);
    }

    /// Read a chip register (Linux `ath12k_pci_read32`).
    pub fn read32(&self, offset: u32) -> u32 {
        if offset < WINDOW_START {
            return self.r(offset as usize);
        }
        if (MHI_REGION.0..=MHI_REGION.1).contains(&offset) {
            return self.r(((offset - MHI_REGION.0) & WINDOW_RANGE_MASK) as usize);
        }
        self.select(offset);
        self.r((WINDOW_START + (offset & WINDOW_RANGE_MASK)) as usize)
    }

    /// Write a chip register (Linux `ath12k_pci_write32`).
    pub fn write32(&self, offset: u32, value: u32) {
        if offset < WINDOW_START {
            self.w(offset as usize, value);
            return;
        }
        if (MHI_REGION.0..=MHI_REGION.1).contains(&offset) {
            self.w(((offset - MHI_REGION.0) & WINDOW_RANGE_MASK) as usize, value);
            return;
        }
        self.select(offset);
        self.w((WINDOW_START + (offset & WINDOW_RANGE_MASK)) as usize, value);
    }
}

/// Physically contiguous memory shared with the card. x86 PCIe snoops the
/// caches, so the direct map (write-back) is coherent, as Linux's
/// `dma_alloc_coherent` on x86 is.
pub struct Mem {
    pub phys: u64,
    ptr: *mut u8,
    pub len: usize,
    pages: usize,
}

// SAFETY: the memory belongs to the driver; the card's task is its only user
// (the network card handle reaches it under the driver's lock).
unsafe impl Send for Mem {}

impl Mem {
    /// `bytes` rounded up to pages, zeroed, aligned to `align` bytes (a
    /// power of two, at least a page).
    pub fn new(bytes: usize, align: usize) -> Result<Self, String> {
        let pages = bytes.max(1).div_ceil(PAGE_SIZE);
        let align_pages = (align / PAGE_SIZE).max(1);
        let phys = crate::mm::frame::with(|f| {
            if align_pages > 1 { f.allocate_aligned(pages, align_pages) } else { f.allocate_contiguous(pages) }
        })
        .flatten()
        .ok_or_else(|| alloc::format!("no {} KiB of contiguous memory", pages * PAGE_SIZE / 1024))?;
        if phys.as_u64() + (pages * PAGE_SIZE) as u64 > 1 << 36 {
            // The card addresses 36 bits (Linux `ATH12K_PCI_DMA_MASK`).
            // SAFETY: just allocated, nobody else knows it.
            crate::mm::frame::with(|f| unsafe { f.free_contiguous(phys, pages) });
            return Err(String::from("memory above 64 GiB, the card cannot reach it"));
        }
        let ptr = phys.to_direct_map().as_usize() as *mut u8;
        Ok(Self { phys: phys.as_u64(), ptr, len: pages * PAGE_SIZE, pages })
    }

    pub fn bytes(&self) -> &mut [u8] {
        // SAFETY: the pages belong to this `Mem` until it is dropped.
        unsafe { core::slice::from_raw_parts_mut(self.ptr, self.len) }
    }

    pub fn w32(&self, at: usize, v: u32) {
        debug_assert!(at + 4 <= self.len);
        // SAFETY: inside the region; shared with the card, so `volatile`.
        unsafe { (self.ptr.add(at) as *mut u32).write_volatile(v) }
    }

    pub fn r32(&self, at: usize) -> u32 {
        debug_assert!(at + 4 <= self.len);
        // SAFETY: see `w32`.
        unsafe { (self.ptr.add(at) as *const u32).read_volatile() }
    }

    pub fn w64(&self, at: usize, v: u64) {
        self.w32(at, v as u32);
        self.w32(at + 4, (v >> 32) as u32);
    }

    pub fn r64(&self, at: usize) -> u64 {
        u64::from(self.r32(at)) | (u64::from(self.r32(at + 4)) << 32)
    }

    /// Copy bytes in (volatile, the card may read them at once after).
    pub fn put(&self, at: usize, data: &[u8]) {
        let end = (at + data.len()).min(self.len);
        for (offset, byte) in (at..end).zip(data) {
            // SAFETY: inside the region.
            unsafe { self.ptr.add(offset).write_volatile(*byte) }
        }
        core::sync::atomic::fence(Ordering::SeqCst);
    }

    /// Copy bytes out.
    pub fn get(&self, at: usize, out: &mut [u8]) {
        core::sync::atomic::fence(Ordering::SeqCst);
        let end = (at + out.len()).min(self.len);
        for (slot, offset) in out.iter_mut().zip(at..end) {
            // SAFETY: inside the region.
            *slot = unsafe { self.ptr.add(offset).read_volatile() };
        }
    }
}

impl Drop for Mem {
    fn drop(&mut self) {
        // SAFETY: the pages came from `allocate_contiguous`/`_aligned` of this
        // pool; the owner drops a `Mem` only after the card stopped using it
        // (reset or never told).
        crate::mm::frame::with(|f| unsafe { f.free_contiguous(PhysAddr::new(self.phys), self.pages) });
    }
}

// --- reset (Linux `ath12k_pci_sw_reset`, `ath12k_pci_power_up`) --------------

const PCIE_SOC_GLOBAL_RESET: u32 = 0x3008;
const PCIE_SOC_GLOBAL_RESET_V: u32 = 1;
const WLAON_WARM_SW_ENTRY: u32 = 0x1f8_0504;
const WLAON_SOC_RESET_CAUSE_REG: u32 = 0x1f8_060c;
const PCIE_Q6_COOKIE_ADDR: u32 = 0x1f8_0500;
const PCIE_PCIE_PARF_LTSSM: u32 = 0x1e0_81b0;
const PARM_LTSSM_VALUE: u32 = 0x111;
/// WCN7850 `gcc_gcc_pcie_hot_rst` (`hal_wcn7850.c`).
const GCC_GCC_PCIE_HOT_RST: u32 = 0x1e4_0304;
const GCC_GCC_PCIE_HOT_RST_VAL: u32 = 0x10;
const PCIE_PCIE_INT_ALL_CLEAR: u32 = 0x1e0_8228;
const WLAON_QFPROM_PWR_CTRL_REG: u32 = 0x1f8_031c;
const QFPROM_PWR_CTRL_VDD4BLOW_MASK: u32 = 0x4;
/// TCSR SoC hardware version (`TCSR_SOC_HW_VERSION`), major in 11:8.
pub const TCSR_SOC_HW_VERSION: u32 = 0x1b0_0000;

fn mdelay(ms: u64) {
    crate::sched::sleep_ms(ms);
}

/// Bring the SoC to a known state before the firmware download, as
/// `ath12k_pci_sw_reset(ab, true)` does; returns lines for the log.
pub fn sw_reset(bar: &Bar, log: &mut impl FnMut(String)) {
    // ath12k_pci_enable_ltssm
    let mut ltssm = bar.read32(PCIE_PCIE_PARF_LTSSM);
    for _ in 0..5 {
        if ltssm == PARM_LTSSM_VALUE {
            break;
        }
        if ltssm == u32::MAX {
            mdelay(5);
        }
        bar.write32(PCIE_PCIE_PARF_LTSSM, PARM_LTSSM_VALUE);
        ltssm = bar.read32(PCIE_PCIE_PARF_LTSSM);
    }
    let hot = bar.read32(GCC_GCC_PCIE_HOT_RST) | GCC_GCC_PCIE_HOT_RST_VAL;
    bar.write32(GCC_GCC_PCIE_HOT_RST, hot);
    let hot = bar.read32(GCC_GCC_PCIE_HOT_RST);
    mdelay(5);
    // ath12k_pci_clear_all_intrs
    bar.write32(PCIE_PCIE_INT_ALL_CLEAR, u32::MAX);
    // ath12k_pci_set_wlaon_pwr_ctrl
    let pwr = bar.read32(WLAON_QFPROM_PWR_CTRL_REG) & !QFPROM_PWR_CTRL_VDD4BLOW_MASK;
    bar.write32(WLAON_QFPROM_PWR_CTRL_REG, pwr);
    // ath12k_mhi_clear_vector
    for reg in [
        ath12k::mhi::PCIE_TXVECDB,
        ath12k::mhi::PCIE_TXVECSTATUS,
        ath12k::mhi::PCIE_RXVECDB,
        ath12k::mhi::PCIE_RXVECSTATUS,
    ] {
        bar.write32(reg, 0);
    }
    // ath12k_pci_clear_dbg_registers
    let cookie = bar.read32(PCIE_Q6_COOKIE_ADDR);
    let warm = bar.read32(WLAON_WARM_SW_ENTRY);
    mdelay(10);
    bar.write32(WLAON_WARM_SW_ENTRY, 0);
    mdelay(10);
    let cause = bar.read32(WLAON_SOC_RESET_CAUSE_REG);
    log(alloc::format!(
        "reset: LTSSM {ltssm:#x}, PCIe hot reset {hot:#x}, Q6 cookie {cookie:#x}, warm entry {warm:#x}, last reset cause {cause}"
    ));
    // ath12k_pci_soc_global_reset
    let val = bar.read32(PCIE_SOC_GLOBAL_RESET) | PCIE_SOC_GLOBAL_RESET_V;
    bar.write32(PCIE_SOC_GLOBAL_RESET, val);
    let _ = bar.read32(PCIE_SOC_GLOBAL_RESET);
    mdelay(10);
    bar.write32(PCIE_SOC_GLOBAL_RESET, val & !PCIE_SOC_GLOBAL_RESET_V);
    let _ = bar.read32(PCIE_SOC_GLOBAL_RESET);
    mdelay(10);
    let after = bar.read32(PCIE_SOC_GLOBAL_RESET);
    if after == u32::MAX {
        log(String::from("reset: the PCIe link went down during the SoC global reset"));
    }
    // The window register is cleared by the reset.
    bar.reset_window();
    // ath12k_mhi_set_mhictrl_reset: clears a SYSERR left by the reset.
    let status = bar.r(ath12k::mhi::MHISTATUS);
    bar.w(ath12k::mhi::MHICTRL, ath12k::mhi::MHICTRL_RESET);
    mdelay(10);
    log(alloc::format!("reset: SoC global reset done, MHISTATUS was {status:#x}"));
}

/// Turn ASPM L0s/L1 off on the card's link (Linux `ath12k_pci_aspm_disable`:
/// the switch to mission mode fails with them on). Returns the old LNKCTL.
///
/// # Safety
///
/// `device` is the card this driver owns.
pub unsafe fn aspm_disable(device: &pci::Device) -> Option<u16> {
    let mut at = None;
    device.for_each_capability(|id, offset| {
        if id == 0x10 {
            at = Some(offset);
            false
        } else {
            true
        }
    });
    let cap = at?;
    // Link Control is the low half of the dword at +0x10.
    let dword = device.config32(cap + 0x10);
    let old = dword as u16;
    if old & 0x3 != 0 {
        // SAFETY: contract; only the ASPM control bits change.
        unsafe { device.write_config32(cap + 0x10, dword & !0x3) };
    }
    Some(old)
}
