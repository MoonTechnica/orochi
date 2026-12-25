//! The allocator of every Orochi program on macOS.
//!
//! Measured 2026-12-25 on macOS 27.2.1: a buffer of some megabytes that grew as it was written
//! (a `Vec` pushed to, a conversation made into JSON) stayed in the process's footprint after
//! it was dropped, as much again every time: forty of 30 MB left 1,149 MB, and nothing gave it
//! back. It is the system's `realloc` of a large block. Moving such a block by hand, as
//! `GlobalAlloc`'s own default does, left 61 MB and took no longer.
use std::alloc::{GlobalAlloc, Layout, System};

pub struct Returning;

/// Below this the system's `realloc` gave everything back (1 MB did, 2 MB was not tried apart).
const LARGE: usize = 1 << 20;

unsafe impl GlobalAlloc for Returning {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        unsafe { System.dealloc(at, layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        unsafe {
            if layout.size().max(size) < LARGE {
                return System.realloc(at, layout, size);
            }
            let to = System.alloc(Layout::from_size_align_unchecked(size, layout.align()));
            if !to.is_null() {
                std::ptr::copy_nonoverlapping(at, to, layout.size().min(size));
                System.dealloc(at, layout);
            }
            to
        }
    }
}
