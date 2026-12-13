// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев

//! DMA memory of the host for the Linux layer (`dma_alloc_coherent`,
//! receive buffers, skb heads, pages, bounce buffers).
//!
//! The kernel gives a program physically contiguous, uncached, zeroed memory
//! with `SYS_DMA_ALLOC`, at most `MAX_DMA_BYTES` in all, and never takes it
//! back before the program ends. So the host asks for it in chunks of
//! [`CHUNK_BYTES`] and cuts them with a first-fit free list
//! (`linked_list_allocator`), one per chunk; inside a chunk the bus address is
//! the chunk's plus the offset.

use core::alloc::Layout;
use core::cell::UnsafeCell;
use core::ptr::NonNull;

use ldhost_rt::dma_alloc_below;
use linked_list_allocator::Heap;

/// Bytes asked of the kernel at a time (a smaller request is tried when the
/// budget left is smaller).
const CHUNK_BYTES: usize = 128 * 1024;
/// Chunks at most.
const CHUNKS: usize = 128;
const PAGE: usize = 4096;

struct Chunk {
    virt: usize,
    phys: u64,
    len: usize,
    heap: Heap,
}

struct Pool {
    chunks: [Option<Chunk>; CHUNKS],
    /// Bytes taken from the kernel.
    taken: usize,
    /// The highest physical address the device reaches (`dma_set_mask`,
    /// 13.12); 0 - any.
    limit: u64,
}

struct Global(UnsafeCell<Pool>);

// SAFETY: the host has one thread (see `ldhost_rt` and `compat/include/ldhost/host.h`).
unsafe impl Sync for Global {}

static POOL: Global = Global(UnsafeCell::new(Pool {
    chunks: [const { None }; CHUNKS],
    taken: 0,
    limit: 0,
}));

fn pool() -> &'static mut Pool {
    // SAFETY: one thread, and no caller keeps the reference across a call
    // that could come back here.
    unsafe { &mut *POOL.0.get() }
}

impl Pool {
    fn grow(&mut self, layout: Layout) -> Option<usize> {
        let slot = self.chunks.iter().position(Option::is_none)?;
        let need = (layout.size() + layout.align()).next_multiple_of(PAGE);
        let mut phys = 0u64;
        let mut len = need.max(CHUNK_BYTES);
        let mut base = dma_alloc_below(len, &mut phys, self.limit);
        if base < 0 && len > need {
            // The budget left is smaller than a chunk: just what is asked.
            len = need;
            base = dma_alloc_below(len, &mut phys, self.limit);
        }
        if base < 0 {
            return None;
        }
        let mut heap = Heap::empty();
        // SAFETY: the kernel has just given the program these `len` bytes; they
        // overlap nothing and live until the end.
        unsafe { heap.init(base as usize as *mut u8, len) };
        self.chunks[slot] = Some(Chunk {
            virt: base as usize,
            phys,
            len,
            heap,
        });
        self.taken += len;
        Some(slot)
    }

    fn alloc(&mut self, size: usize, align: usize) -> Option<(usize, u64)> {
        let layout = Layout::from_size_align(size.max(1), align.max(8)).ok()?;
        let found = self.chunks.iter_mut().flatten().find_map(|chunk| {
            let block = chunk.heap.allocate_first_fit(layout).ok()?;
            Some((
                block.as_ptr() as usize,
                chunk.phys + (block.as_ptr() as usize - chunk.virt) as u64,
            ))
        });
        let (virt, phys) = match found {
            Some(found) => found,
            None => {
                let slot = self.grow(layout)?;
                let chunk = self.chunks[slot].as_mut()?;
                let block = chunk.heap.allocate_first_fit(layout).ok()?;
                (
                    block.as_ptr() as usize,
                    chunk.phys + (block.as_ptr() as usize - chunk.virt) as u64,
                )
            }
        };
        // SAFETY: the block was just given for `size` bytes. Linux promises
        // zeroed memory from `dma_alloc_coherent`; a reused block is not.
        unsafe { core::ptr::write_bytes(virt as *mut u8, 0, size) };
        Some((virt, phys))
    }

    fn chunk_of(&mut self, at: usize) -> Option<&mut Chunk> {
        self.chunks
            .iter_mut()
            .flatten()
            .find(|chunk| at >= chunk.virt && at < chunk.virt + chunk.len)
    }
}

/// `size` bytes aligned to `align`: the address and the bus address.
pub fn alloc(size: usize, align: usize) -> Option<(usize, u64)> {
    pool().alloc(size, align)
}

/// Give back a block of [`alloc`] with the same size and alignment.
pub fn free(at: usize, size: usize, align: usize) {
    let Ok(layout) = Layout::from_size_align(size.max(1), align.max(8)) else {
        return;
    };
    let Some(block) = NonNull::new(at as *mut u8) else {
        return;
    };
    if let Some(chunk) = pool().chunk_of(at) {
        // SAFETY: the block came from this chunk's heap with this layout - the
        // contract of `ldh_host_dma_free` (compat/include/ldhost/host.h).
        unsafe { chunk.heap.deallocate(block, layout) };
    }
}

/// The bus address of `at` if it lies in DMA memory of the host.
pub fn phys(at: usize) -> Option<u64> {
    pool()
        .chunk_of(at)
        .map(|chunk| chunk.phys + (at - chunk.virt) as u64)
}

/// The address of bus address `phys` if it lies in DMA memory of the host.
pub fn virt(phys: u64) -> Option<usize> {
    pool()
        .chunks
        .iter()
        .flatten()
        .find(|chunk| phys >= chunk.phys && phys < chunk.phys + chunk.len as u64)
        .map(|chunk| chunk.virt + (phys - chunk.phys) as usize)
}

/// Bytes of DMA memory taken from the kernel for the layer.
/// The device reaches physical addresses up to `mask` (`dma_set_mask`): later
/// chunks come from below it. `false` - a chunk already taken lies above.
pub fn set_limit(mask: u64) -> bool {
    let pool = pool();
    let limit = if mask == u64::MAX { 0 } else { mask };
    if limit != 0 && (pool.limit == 0 || limit < pool.limit) {
        pool.limit = limit;
    }
    pool.chunks
        .iter()
        .flatten()
        .all(|chunk| limit == 0 || chunk.phys + chunk.len as u64 - 1 <= limit)
}

/// DMA memory still to be had: what the program may yet ask of the kernel
/// plus what is free inside the chunks (13.12; the layer keeps a reserve for
/// the frames of the kernel, see `ldh_alloc_pages`).
pub fn left() -> usize {
    let pool = pool();
    let inside: usize = pool.chunks.iter().flatten().map(|chunk| chunk.heap.free()).sum();
    BUDGET.saturating_sub(pool.taken + OUTSIDE.load(core::sync::atomic::Ordering::Relaxed)) + inside
}

/// DMA memory the host took from the kernel past the pool (the network ring).
static OUTSIDE: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// Count `bytes` of DMA memory taken past the pool (13.12): the budget of the
/// program is one for both.
pub fn note_outside(bytes: usize) {
    OUTSIDE.fetch_add(bytes, core::sync::atomic::Ordering::Relaxed);
}

/// The kernel's limit of DMA memory for one program (`MAX_DMA_BYTES`).
const BUDGET: usize = 16 * 1024 * 1024;

pub fn taken() -> usize {
    pool().taken
}
