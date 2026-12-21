// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев

//! The heap of a driver: `alloc` works (`Box`, `Vec`, `String`).
//! Куча драйвера: работает `alloc`.
//!
//! Small blocks (up to 4 KiB) come from size classes - powers of two, each
//! with a free list, carved from chunks of 64 KiB of `SYS_MMAP` (a chunk is
//! page-aligned, so a block is aligned to its size). A bigger block is a
//! mapping of its own, given back to the kernel when freed. Alignment above a
//! page is not served (null). No lock: a driver has one thread.

// On a development machine (tests of the crate) the heap is not installed.
#![cfg_attr(not(target_os = "none"), allow(dead_code))]

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;

/// The smallest class: 16 bytes.
const MIN_SHIFT: u32 = 4;
/// The biggest class: 4 KiB.
const MAX_SHIFT: u32 = 12;
const CLASSES: usize = (MAX_SHIFT - MIN_SHIFT + 1) as usize;
/// A chunk carved into blocks of one class.
const CHUNK: usize = 64 * 1024;
const PAGE: usize = 4096;

struct Lists {
    free: [usize; CLASSES],
}

struct Heap(UnsafeCell<Lists>);

// SAFETY: one thread (see the module documentation).
unsafe impl Sync for Heap {}

#[cfg(target_os = "none")]
#[global_allocator]
static HEAP: Heap = Heap(UnsafeCell::new(Lists { free: [0; CLASSES] }));

/// The class of a layout, or `None` for a big block.
fn class(layout: Layout) -> Option<usize> {
    let want = layout.size().max(layout.align()).max(1 << MIN_SHIFT);
    if want > 1 << MAX_SHIFT {
        return None;
    }
    let shift = usize::BITS - (want - 1).leading_zeros();
    Some((shift - MIN_SHIFT) as usize)
}

impl Lists {
    fn refill(&mut self, class: usize) -> bool {
        let size = 1usize << (class as u32 + MIN_SHIFT);
        let base = crate::sys::mmap(CHUNK);
        if base <= 0 {
            return false;
        }
        let base = base as usize;
        // Thread the blocks of the chunk onto the list, the first on top.
        let mut at = base + CHUNK;
        while at > base {
            at -= size;
            // SAFETY: inside the fresh chunk; a block holds a pointer (16+ bytes).
            unsafe { (at as *mut usize).write(self.free[class]) };
            self.free[class] = at;
        }
        true
    }
}

// SAFETY: a block of a class is handed out once and comes back to the same
// class (the layout picks it); a big block is a mapping of its own. No races
// (one thread).
unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the only reference, for the duration of the call.
        let lists = unsafe { &mut *self.0.get() };
        match class(layout) {
            Some(class) => {
                if lists.free[class] == 0 && !lists.refill(class) {
                    return core::ptr::null_mut();
                }
                let block = lists.free[class];
                // SAFETY: a free block holds the next one.
                lists.free[class] = unsafe { (block as *const usize).read() };
                block as *mut u8
            }
            None if layout.align() <= PAGE => {
                let base = crate::sys::mmap(layout.size().next_multiple_of(PAGE));
                if base <= 0 { core::ptr::null_mut() } else { base as usize as *mut u8 }
            }
            None => core::ptr::null_mut(),
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if ptr.is_null() {
            return;
        }
        // SAFETY: the only reference, for the duration of the call.
        let lists = unsafe { &mut *self.0.get() };
        match class(layout) {
            Some(class) => {
                // SAFETY: the block came from this class; it holds the next one now.
                unsafe { (ptr as *mut usize).write(lists.free[class]) };
                lists.free[class] = ptr as usize;
            }
            None => {
                // SAFETY: a big block is a mapping of exactly this size.
                unsafe { crate::sys::munmap(ptr as usize, layout.size().next_multiple_of(PAGE)) };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::class;
    use core::alloc::Layout;

    #[test]
    fn classes() {
        assert_eq!(class(Layout::from_size_align(1, 1).unwrap()), Some(0));
        assert_eq!(class(Layout::from_size_align(16, 8).unwrap()), Some(0));
        assert_eq!(class(Layout::from_size_align(17, 8).unwrap()), Some(1));
        assert_eq!(class(Layout::from_size_align(8, 64).unwrap()), Some(2));
        assert_eq!(class(Layout::from_size_align(4096, 8).unwrap()), Some(8));
        assert_eq!(class(Layout::from_size_align(4097, 8).unwrap()), None);
    }
}
