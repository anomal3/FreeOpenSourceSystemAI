//! Context info: the table in DRAM a gen2 device reads to boot itself
//! (Linux `iwl-context-info.h`, `iwl-context-info-gen3.h`,
//! `pcie/ctxt-info*.c`).
//!
//! The 22000 family takes one structure (`iwl_context_info`, 1792 bytes) at
//! `CSR_CTXT_INFO_BA`: RX ring addresses, the command queue, and the DRAM
//! addresses of every firmware section — LMAC, UMAC and paging — then starts
//! on `UREG_CPU_INIT_RUN`. The AX210 family splits it in three: a small
//! `iwl_context_info_gen3` (104 bytes) at `CSR_CTXT_INFO_ADDR` points to a
//! "peripheral scratch" (`iwl_prph_scratch`, the sections and RX config) and
//! a "peripheral info" page; the image loader (IML) goes to
//! `CSR_IML_DATA_ADDR` and the boot starts by `CSR_AUTO_FUNC_BOOT_ENA`.

/// Section slots per kind (`IWL_MAX_DRAM_ENTRY`).
pub const MAX_DRAM_ENTRY: usize = 64;
/// `iwl_context_info_dram`: three arrays of 64 addresses.
pub const DRAM_SIZE: usize = 3 * MAX_DRAM_ENTRY * 8;
/// `sizeof(struct iwl_context_info)`.
pub const CONTEXT_INFO_SIZE: usize = 1792;
/// `sizeof(struct iwl_context_info_gen3)`.
pub const CONTEXT_INFO_GEN3_SIZE: usize = 104;
/// `sizeof(struct iwl_prph_scratch)`.
pub const PRPH_SCRATCH_SIZE: usize = 84 + 4 + 4 + 32 + DRAM_SIZE;
/// Offset of the DRAM arrays inside the scratch.
pub const PRPH_SCRATCH_DRAM: usize = 84 + 4 + 4 + 32;
/// Offset of the DRAM arrays inside `iwl_context_info`.
pub const CONTEXT_INFO_DRAM: usize = 8 + 8 + 8 + 24 + 16 + 16 + 16 + 16 + 16 + 64;
/// Offset of `pnvm_cfg` inside the scratch (`ctrl_cfg.pnvm_cfg`).
pub const PRPH_SCRATCH_PNVM: usize = 16;

/// Control flags of `iwl_context_info`.
pub const CTXT_INFO_TFD_FORMAT_LONG: u32 = 0x0100;
pub const CTXT_INFO_RB_CB_SIZE_POS: u32 = 4;
pub const CTXT_INFO_RB_SIZE_POS: u32 = 9;
pub const CTXT_INFO_RB_SIZE_4K: u32 = 0x4;

/// Control flags of the scratch.
pub const PRPH_SCRATCH_RB_SIZE_4K: u32 = 1 << 16;
pub const PRPH_SCRATCH_MTR_MODE: u32 = 1 << 17;
pub const PRPH_MTR_FORMAT_256B: u32 = 0xC0000;

/// The DRAM addresses of the firmware sections.
#[derive(Clone, Debug, Default)]
pub struct Dram {
    pub lmac: alloc::vec::Vec<u64>,
    pub umac: alloc::vec::Vec<u64>,
    pub paging: alloc::vec::Vec<u64>,
}

impl Dram {
    /// Write `iwl_context_info_dram` (umac, lmac, virtual — in that order).
    fn write(&self, out: &mut [u8]) {
        for (slot, list) in [&self.umac, &self.lmac, &self.paging].into_iter().enumerate() {
            for (i, addr) in list.iter().take(MAX_DRAM_ENTRY).enumerate() {
                let at = slot * MAX_DRAM_ENTRY * 8 + i * 8;
                out[at..at + 8].copy_from_slice(&addr.to_le_bytes());
            }
        }
    }

    /// Does every list fit.
    #[must_use]
    pub fn fits(&self) -> bool {
        self.lmac.len() <= MAX_DRAM_ENTRY && self.umac.len() <= MAX_DRAM_ENTRY && self.paging.len() <= MAX_DRAM_ENTRY
    }
}

fn put16(out: &mut [u8], at: usize, v: u16) {
    out[at..at + 2].copy_from_slice(&v.to_le_bytes());
}
fn put32(out: &mut [u8], at: usize, v: u32) {
    out[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn put64(out: &mut [u8], at: usize, v: u64) {
    out[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

/// RX and command queue addresses for the context info.
#[derive(Clone, Copy, Debug, Default)]
pub struct Queues {
    /// Free buffer descriptors.
    pub free_rbd: u64,
    /// Used (completion) descriptors.
    pub used_rbd: u64,
    /// Closed-buffer status.
    pub status: u64,
    /// RX descriptors in the ring (power of two).
    pub rbds: usize,
    /// Command queue TFD ring.
    pub cmd_queue: u64,
    /// Command queue entries.
    pub cmd_entries: usize,
}

/// `iwl_context_info` of the 22000 family (`iwl_pcie_ctxt_info_init`).
#[must_use]
pub fn context_info(hw_rev: u32, queues: &Queues, dram: &Dram) -> [u8; CONTEXT_INFO_SIZE] {
    let mut out = [0u8; CONTEXT_INFO_SIZE];
    // version: mac_id, version 0, size in dwords
    put16(&mut out, 0, hw_rev as u16);
    put16(&mut out, 2, 0);
    put16(&mut out, 4, (CONTEXT_INFO_SIZE / 4) as u16);
    let flags = CTXT_INFO_TFD_FORMAT_LONG
        | (crate::queue::rx_queue_cb_size(queues.rbds) << CTXT_INFO_RB_CB_SIZE_POS)
        | (CTXT_INFO_RB_SIZE_4K << CTXT_INFO_RB_SIZE_POS);
    put32(&mut out, 8, flags);
    // reserved0 at 16; rbd_cfg at 24
    put64(&mut out, 24, queues.free_rbd);
    put64(&mut out, 32, queues.used_rbd);
    put64(&mut out, 40, queues.status);
    // hcmd_cfg at 48: address, size code
    put64(&mut out, 48, queues.cmd_queue);
    out[56] = crate::queue::tfd_queue_cb_size(queues.cmd_entries) as u8;
    dram.write(&mut out[CONTEXT_INFO_DRAM..CONTEXT_INFO_DRAM + DRAM_SIZE]);
    out
}

/// The three gen3 structures.
pub struct Gen3 {
    pub scratch: alloc::vec::Vec<u8>,
    pub info: [u8; CONTEXT_INFO_GEN3_SIZE],
}

/// Addresses of the gen3 pieces.
#[derive(Clone, Copy, Debug, Default)]
pub struct Gen3Addrs {
    /// `iwl_prph_scratch`.
    pub scratch: u64,
    /// The `iwl_prph_info` page (4 KiB): the head/tail index arrays live in
    /// its second half.
    pub prph_info: u64,
}

/// Build `iwl_prph_scratch` and `iwl_context_info_gen3`
/// (`iwl_pcie_ctxt_info_gen3_init`) for 4 KiB buffers.
#[must_use]
pub fn context_info_gen3(hw_rev: u32, queues: &Queues, dram: &Dram, at: &Gen3Addrs) -> Gen3 {
    let mut scratch = alloc::vec![0u8; PRPH_SCRATCH_SIZE];
    // ctrl_cfg.version
    put16(&mut scratch, 0, hw_rev as u16);
    put16(&mut scratch, 2, 0);
    put16(&mut scratch, 4, (PRPH_SCRATCH_SIZE / 4) as u16);
    // ctrl_cfg.control
    put32(&mut scratch, 8, PRPH_SCRATCH_RB_SIZE_4K | PRPH_SCRATCH_MTR_MODE | PRPH_MTR_FORMAT_256B);
    // pnvm_cfg at 16 (set later), hwm_cfg at 32, rbd_cfg at 48
    put64(&mut scratch, 48, queues.free_rbd);
    // reduce_power_cfg at 60, step_cfg at 76: zero.
    dram.write(&mut scratch[PRPH_SCRATCH_DRAM..PRPH_SCRATCH_DRAM + DRAM_SIZE]);

    let mut info = [0u8; CONTEXT_INFO_GEN3_SIZE];
    // version 0, size: Linux leaves both zero.
    put64(&mut info, 8, at.prph_info);
    put64(&mut info, 16, queues.status); // cr_head_idx_arr
    put64(&mut info, 24, at.prph_info + 2048); // tr_tail_idx_arr
    put64(&mut info, 32, at.prph_info + 3072); // cr_tail_idx_arr
    // tr_head_idx_arr at 40, cr/tr idx arr sizes at 48/50: zero.
    put64(&mut info, 52, queues.cmd_queue); // mtr_base
    put64(&mut info, 60, queues.used_rbd); // mcr_base
    put16(&mut info, 68, crate::queue::tfd_queue_cb_size(queues.cmd_entries) as u16);
    put16(&mut info, 70, crate::queue::rx_queue_cb_size(queues.rbds) as u16);
    // doorbell/msi vectors, header sizes, ring flags: zero.
    put64(&mut info, 88, at.scratch);
    put32(&mut info, 96, PRPH_SCRATCH_SIZE as u32);
    Gen3 { scratch, info }
}

/// Write the PNVM location into a scratch (`iwl_pcie_set_continuous_pnvm`).
pub fn set_pnvm(scratch: &mut [u8], addr: u64, len: u32) {
    put64(scratch, PRPH_SCRATCH_PNVM, addr);
    put32(scratch, PRPH_SCRATCH_PNVM + 8, len);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queues() -> Queues {
        Queues {
            free_rbd: 0x1000_0000,
            used_rbd: 0x1000_1000,
            status: 0x1000_2000,
            rbds: 256,
            cmd_queue: 0x2000_0000,
            cmd_entries: 32,
        }
    }

    #[test]
    fn sizes_are_the_linux_ones() {
        assert_eq!(CONTEXT_INFO_SIZE, 8 + 8 + 8 + 24 + 16 + 16 + 16 + 16 + 16 + 64 + DRAM_SIZE + 64);
        assert_eq!(CONTEXT_INFO_DRAM, 192);
        assert_eq!(PRPH_SCRATCH_SIZE, 1660);
        assert_eq!(CONTEXT_INFO_GEN3_SIZE, 2 + 2 + 4 + 8 * 5 + 2 + 2 + 8 + 8 + 2 * 6 + 4 + 2 + 2 + 8 + 4 + 4);
    }

    #[test]
    fn context_info_22000() {
        let dram = Dram { lmac: alloc::vec![0xA000, 0xB000], umac: alloc::vec![0xC000], paging: alloc::vec![0xD000] };
        let out = context_info(0x0000_0340, &queues(), &dram);
        assert_eq!(&out[0..6], &[0x40, 0x03, 0, 0, 0xC0, 0x01]);
        // TFD long | log2(256) << 4 | 4K << 9
        assert_eq!(u32::from_le_bytes(out[8..12].try_into().unwrap()), 0x0100 | 0x80 | 0x800);
        assert_eq!(u64::from_le_bytes(out[24..32].try_into().unwrap()), 0x1000_0000);
        assert_eq!(u64::from_le_bytes(out[40..48].try_into().unwrap()), 0x1000_2000);
        assert_eq!(u64::from_le_bytes(out[48..56].try_into().unwrap()), 0x2000_0000);
        assert_eq!(out[56], 2);
        // umac first, then lmac, then paging
        let d = CONTEXT_INFO_DRAM;
        assert_eq!(u64::from_le_bytes(out[d..d + 8].try_into().unwrap()), 0xC000);
        assert_eq!(u64::from_le_bytes(out[d + 512..d + 520].try_into().unwrap()), 0xA000);
        assert_eq!(u64::from_le_bytes(out[d + 520..d + 528].try_into().unwrap()), 0xB000);
        assert_eq!(u64::from_le_bytes(out[d + 1024..d + 1032].try_into().unwrap()), 0xD000);
    }

    #[test]
    fn gen3_layout() {
        let dram = Dram { lmac: alloc::vec![0xA000], umac: alloc::vec![0xC000], paging: alloc::vec![] };
        let at = Gen3Addrs { scratch: 0x3000_0000, prph_info: 0x4000_0000 };
        let mut g = context_info_gen3(0x420, &queues(), &dram, &at);
        assert_eq!(u16::from_le_bytes(g.scratch[4..6].try_into().unwrap()), 415);
        assert_eq!(u32::from_le_bytes(g.scratch[8..12].try_into().unwrap()), 0x0003_0000 | 0xC0000);
        assert_eq!(u64::from_le_bytes(g.scratch[48..56].try_into().unwrap()), 0x1000_0000);
        let d = PRPH_SCRATCH_DRAM;
        assert_eq!(u64::from_le_bytes(g.scratch[d..d + 8].try_into().unwrap()), 0xC000);
        assert_eq!(u64::from_le_bytes(g.info[8..16].try_into().unwrap()), 0x4000_0000);
        assert_eq!(u64::from_le_bytes(g.info[16..24].try_into().unwrap()), 0x1000_2000);
        assert_eq!(u64::from_le_bytes(g.info[24..32].try_into().unwrap()), 0x4000_0800);
        assert_eq!(u64::from_le_bytes(g.info[32..40].try_into().unwrap()), 0x4000_0C00);
        assert_eq!(u64::from_le_bytes(g.info[52..60].try_into().unwrap()), 0x2000_0000);
        assert_eq!(u64::from_le_bytes(g.info[60..68].try_into().unwrap()), 0x1000_1000);
        assert_eq!(u16::from_le_bytes(g.info[68..70].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(g.info[70..72].try_into().unwrap()), 8);
        assert_eq!(u64::from_le_bytes(g.info[88..96].try_into().unwrap()), 0x3000_0000);
        assert_eq!(u32::from_le_bytes(g.info[96..100].try_into().unwrap()), 1660);
        set_pnvm(&mut g.scratch, 0x5000_0000, 0x1234);
        assert_eq!(u64::from_le_bytes(g.scratch[16..24].try_into().unwrap()), 0x5000_0000);
        assert_eq!(u32::from_le_bytes(g.scratch[24..28].try_into().unwrap()), 0x1234);
    }
}
