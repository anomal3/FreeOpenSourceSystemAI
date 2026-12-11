// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев

//! The heap of the host: `alloc` works (`Box`, `Vec`, later `kmalloc` of the
//! Linux layer).
//!
//! Memory comes from `SYS_MMAP` in arenas: the first one when the first byte is
//! asked for (a host that allocates nothing costs nothing), the next one when
//! the arenas there are cannot serve a request - at least [`ARENA_BYTES`], or
//! the request with room for its alignment. Each arena is a first-fit free list
//! (`linked_list_allocator`, MIT OR Apache-2.0); a freed block goes back to the
//! arena whose range holds it.
//!
//! No lock: the host has one thread, and a program has no interrupt handlers
//! that could step into the middle of an allocation.

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ptr::NonNull;

use linked_list_allocator::Heap;

/// Bytes of an ordinary arena.
pub const ARENA_BYTES: usize = 1024 * 1024;
/// Arenas at most; then allocation fails (null, not a panic).
const ARENAS: usize = 32;

struct Arenas {
    heaps: [Heap; ARENAS],
    used: usize,
}

struct HostHeap(UnsafeCell<Arenas>);

// SAFETY: one thread (see the module documentation), no two calls at a time.
unsafe impl Sync for HostHeap {}

#[global_allocator]
static HEAP: HostHeap = HostHeap(UnsafeCell::new(Arenas { heaps: [const { Heap::empty() }; ARENAS], used: 0 }));

impl Arenas {
    /// Map one more arena that can hold `layout`.
    fn grow(&mut self, layout: Layout) -> bool {
        if self.used == ARENAS {
            return false;
        }
        let want = layout.size().saturating_add(layout.align()).saturating_add(4096);
        let bytes = want.max(ARENA_BYTES).next_multiple_of(4096);
        let base = crate::mmap(bytes);
        if base < 0 {
            return false;
        }
        // SAFETY: the kernel has just given this range to the program whole; it
        // overlaps nothing and lives until the end.
        unsafe { self.heaps[self.used].init(base as usize as *mut u8, bytes) };
        self.used += 1;
        true
    }

    fn take(&mut self, layout: Layout) -> *mut u8 {
        for heap in &mut self.heaps[..self.used] {
            if let Ok(block) = heap.allocate_first_fit(layout) {
                return block.as_ptr();
            }
        }
        if !self.grow(layout) {
            return core::ptr::null_mut();
        }
        self.heaps[self.used - 1].allocate_first_fit(layout).map_or(core::ptr::null_mut(), NonNull::as_ptr)
    }
}

// SAFETY: `alloc` returns null or a block of a heap for this size and
// alignment that overlaps no live block; `dealloc` gives the block back to the
// arena it came from, with its layout. No races (see `HostHeap`).
unsafe impl GlobalAlloc for HostHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the only reference, for the duration of this call.
        let arenas = unsafe { &mut *self.0.get() };
        arenas.take(layout)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let Some(block) = NonNull::new(ptr) else {
            return;
        };
        // SAFETY: the only reference, for the duration of this call.
        let arenas = unsafe { &mut *self.0.get() };
        let at = ptr as usize;
        let used = arenas.used;
        for heap in &mut arenas.heaps[..used] {
            if at >= heap.bottom() as usize && at < heap.top() as usize {
                // SAFETY: the block was given by this arena with this layout -
                // the contract of `GlobalAlloc`.
                unsafe { heap.deallocate(block, layout) };
                return;
            }
        }
    }
}
