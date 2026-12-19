//! Paravirtual help from KVM (17.12.2026): the steal-time area and the PV TLB
//! flush.
//!
//! # Why
//!
//! Under KVM a virtual processor is a host thread. When the host has fewer
//! cores than the guest has processors (GitHub Actions: 4 cores, `schedq`
//! runs 8 and 16 processors), a vCPU is regularly taken off its core for
//! milliseconds. A TLB shootdown ([`super::smp::shootdown`]) sends it an IPI
//! and spins until it answers - so `munmap` waited for the host scheduler:
//! 6..36 ms worst in CI run 49572124681 (`tlblat: FAILED munmap does not wait
//! for a whole read on another cpu`).
//!
//! Linux solves this the same way (`kvm_flush_tlb_multi`): every vCPU
//! registers a 64-byte steal-time record (`MSR_KVM_STEAL_TIME`); KVM sets
//! `preempted` in it when it takes the vCPU off its core. A shootdown that
//! finds the flag sets `KVM_VCPU_FLUSH_TLB` next to it with one
//! compare-exchange instead of the IPI, and does not wait: KVM clears the
//! byte and flushes that vCPU's TLB itself before it runs guest code again.
//! If the vCPU came back between the read and the exchange, the exchange
//! fails and the usual IPI is sent.
//!
//! Only when KVM offers both `KVM_FEATURE_STEAL_TIME` and
//! `KVM_FEATURE_PV_TLB_FLUSH` and does not hint "realtime" (vCPUs pinned,
//! never preempted). Under TCG/WHPX/real hardware nothing changes.

use core::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};

use crate::smp::MAX_CPUS;

const MSR_KVM_STEAL_TIME: u32 = 0x4b56_4d03;
const FEATURE_STEAL_TIME: u32 = 1 << 5;
const FEATURE_PV_TLB_FLUSH: u32 = 1 << 9;
/// `CPUID.4000_0001H:EDX[0]` - vCPUs are never preempted.
const HINTS_REALTIME: u32 = 1 << 0;
const VCPU_PREEMPTED: u8 = 1 << 0;
const VCPU_FLUSH_TLB: u8 = 1 << 1;

/// One `struct kvm_steal_time` per processor; `preempted` is at offset 16.
const RECORD: usize = 64;
const PREEMPTED_AT: usize = 16;
const PAGE: usize = 4096;

/// Virtual address of the records (0 - PV flush is off) and their physical
/// address.
static AREA: AtomicUsize = AtomicUsize::new(0);
static AREA_PHYS: AtomicU64 = AtomicU64::new(0);

/// This processor wrote its record's address into the MSR.
static ON: [AtomicBool; MAX_CPUS] = [const { AtomicBool::new(false) }; MAX_CPUS];

/// Flushes left to KVM instead of an IPI - `perf-diag`.
static PV_FLUSHES: AtomicU64 = AtomicU64::new(0);

/// `(features EAX, hints EDX)` of leaf `0x4000_0001` when the hypervisor is KVM.
fn kvm_features() -> Option<(u32, u32)> {
    if super::cpuid(1, 0).ecx & (1 << 31) == 0 {
        return None;
    }
    let top = super::cpuid(0x4000_0000, 0);
    let mut vendor = [0u8; 12];
    vendor[..4].copy_from_slice(&top.ebx.to_le_bytes());
    vendor[4..8].copy_from_slice(&top.ecx.to_le_bytes());
    vendor[8..].copy_from_slice(&top.edx.to_le_bytes());
    if &vendor != b"KVMKVMKVM\0\0\0" {
        return None;
    }
    // Old KVM answers 0 here, meaning "up to 0x4000_0001".
    if top.eax != 0 && top.eax < 0x4000_0001 {
        return None;
    }
    let leaf = super::cpuid(0x4000_0001, 0);
    Some((leaf.eax, leaf.edx))
}

/// Set up the records and register the boot processor. Called once by
/// [`super::smp::prepare`] before the other processors start.
pub fn prepare() {
    let Some((features, hints)) = kvm_features() else {
        return;
    };
    let want = FEATURE_STEAL_TIME | FEATURE_PV_TLB_FLUSH;
    if features & want != want || hints & HINTS_REALTIME != 0 {
        crate::kprintln!(
            "  kvm         : PV TLB flush not offered (features {features:#x}, hints {hints:#x}); shootdowns use IPIs only"
        );
        return;
    }
    let frames = (MAX_CPUS * RECORD).div_ceil(PAGE);
    let Some(phys) = crate::mm::frame::take_contiguous_zeroed(frames, 0) else {
        crate::kprintln!("  kvm         : no memory for the steal-time records; shootdowns use IPIs only");
        return;
    };
    let Some(virt) = crate::mm::frame::with(|pool| pool.access(phys).as_usize()) else {
        return;
    };
    AREA_PHYS.store(phys.as_u64(), Ordering::Relaxed);
    AREA.store(virt, Ordering::Release);
    register_this_cpu();
    crate::kprintln!("  kvm         : PV TLB flush on: a preempted vCPU is flushed by KVM, not waited for");
}

/// Give KVM this processor's record. Every processor calls it once, the boot
/// one from [`prepare`], the others from `secondary_entry`.
pub fn register_this_cpu() {
    if AREA.load(Ordering::Acquire) == 0 {
        return;
    }
    let me = super::smp::current_index();
    if me >= MAX_CPUS {
        return;
    }
    let phys = AREA_PHYS.load(Ordering::Relaxed) + (me * RECORD) as u64;
    // SAFETY: KVM declared `KVM_FEATURE_STEAL_TIME` (checked in `prepare`);
    // the record is 64-byte aligned, zeroed and belongs to this processor
    // for the life of the system.
    unsafe { super::wrmsr(MSR_KVM_STEAL_TIME, phys | 1) };
    ON[me].store(true, Ordering::Release);
}

/// `cpu` is off its host core right now: leave its TLB flush to KVM and
/// return `true` - no IPI and no waiting needed. `false` - it runs (or PV
/// flush is off), send the IPI.
#[inline]
pub fn flush_if_preempted(cpu: usize) -> bool {
    let area = AREA.load(Ordering::Acquire);
    if area == 0 || cpu >= MAX_CPUS || !ON[cpu].load(Ordering::Acquire) {
        return false;
    }
    // SAFETY: the record lives as long as the system; KVM writes this byte
    // with atomic operations too.
    let state = unsafe { &*((area + cpu * RECORD + PREEMPTED_AT) as *const AtomicU8) };
    let now = state.load(Ordering::Acquire);
    if now & VCPU_PREEMPTED == 0 {
        return false;
    }
    if now & VCPU_FLUSH_TLB != 0
        || state.compare_exchange(now, now | VCPU_FLUSH_TLB, Ordering::AcqRel, Ordering::Acquire).is_ok()
    {
        PV_FLUSHES.fetch_add(1, Ordering::Relaxed);
        return true;
    }
    false
}

/// Flushes left to KVM since boot.
#[must_use]
pub fn pv_flushes() -> u64 {
    PV_FLUSHES.load(Ordering::Relaxed)
}
