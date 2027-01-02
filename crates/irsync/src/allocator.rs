//! The allocator of the musl builds: jemalloc, or musl's own on a kernel
//! with pages larger than jemalloc is built for (ADR-0024, decision 20).
//!
//! musl's own allocator hands every large block back to the kernel at once
//! and is slow under many threads. jemalloc saves a daemon a few
//! percent of its CPU on a first copy and about a fifth on a re-sync.
//! But it is built for one page size and refuses to work on a kernel with
//! larger pages, which some arm64 kernels have. Built for the largest, 64
//! KiB, it costs a client about 90 MiB more at its peak on every arm64
//! machine. So it is built for 4 KiB pages, and the page size is looked at
//! once, before the first allocation.

// Unsafe, and not in irsync-platform, because it calls jemalloc and not the
// operating system: `GlobalAlloc` is an unsafe trait, and jemalloc's message
// hook a C variable.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicU8, Ordering};

use tikv_jemallocator::Jemalloc;

/// The page size jemalloc is built for: `.cargo/config.toml` sets it for
/// arm64, and every x86_64 kernel has it.
const BUILT_FOR: usize = 4096;

/// jemalloc where it works, else musl's allocator.
pub struct Allocator;

const UNKNOWN: u8 = 0;
const JEMALLOC: u8 = 1;
const MUSL: u8 = 2;

/// Which of the two this process uses. The page size never changes while
/// it runs, so every thread comes to the same answer, and a block always
/// goes back to the allocator it came from.
static CHOICE: AtomicU8 = AtomicU8::new(UNKNOWN);

fn choice_for(page_size: usize) -> u8 {
    if page_size > BUILT_FOR {
        MUSL
    } else {
        JEMALLOC
    }
}

#[inline]
fn uses_jemalloc() -> bool {
    match CHOICE.load(Ordering::Relaxed) {
        UNKNOWN => choose() == JEMALLOC,
        choice => choice == JEMALLOC,
    }
}

#[cold]
fn choose() -> u8 {
    let choice = choice_for(irsync_platform::page_size());
    CHOICE.store(choice, Ordering::Relaxed);
    choice
}

// SAFETY: each call goes unchanged to jemalloc or to the system's
// allocator, which both keep the trait's promises, and always to the same
// one of the two (see `CHOICE`).
unsafe impl GlobalAlloc for Allocator {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller keeps the trait's contract, which is theirs too.
        unsafe {
            if uses_jemalloc() {
                Jemalloc.alloc(layout)
            } else {
                System.alloc(layout)
            }
        }
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: as in `alloc`.
        unsafe {
            if uses_jemalloc() {
                Jemalloc.alloc_zeroed(layout)
            } else {
                System.alloc_zeroed(layout)
            }
        }
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: as in `alloc`; `ptr` came from the same allocator.
        unsafe {
            if uses_jemalloc() {
                Jemalloc.dealloc(ptr, layout)
            } else {
                System.dealloc(ptr, layout)
            }
        }
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: as in `dealloc`.
        unsafe {
            if uses_jemalloc() {
                Jemalloc.realloc(ptr, layout, new_size)
            } else {
                System.realloc(ptr, layout, new_size)
            }
        }
    }
}

/// jemalloc sets itself up before `main`, used or not, and on a kernel with
/// larger pages writes "Unsupported system page size" to stderr, at every
/// start. This runs before it (a numbered section comes before the plain
/// `.init_array` jemalloc's own is in) and, where jemalloc is not used,
/// takes its messages away.
#[used]
#[unsafe(link_section = ".init_array.00098")]
static BEFORE_JEMALLOC: extern "C" fn() = quiet_if_unused;

extern "C" fn quiet_if_unused() {
    if !uses_jemalloc() {
        // SAFETY: nothing else writes this variable, and no second thread
        // is there yet to read it: this runs before `main`.
        unsafe { tikv_jemalloc_sys::malloc_message = Some(no_message) };
    }
}

unsafe extern "C" fn no_message(_: *mut c_void, _: *const c_char) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jemalloc_is_used_only_where_its_pages_are_large_enough() {
        assert_eq!(choice_for(4096), JEMALLOC);
        assert_eq!(choice_for(16384), MUSL);
        assert_eq!(choice_for(65536), MUSL);
    }

    /// The page size jemalloc was really built with, so `BUILT_FOR` and the
    /// build's setting cannot drift apart.
    #[test]
    fn jemalloc_is_built_for_the_page_size_the_choice_assumes() {
        let mut page = 0usize;
        let mut len = size_of::<usize>();
        // SAFETY: "arenas.page" is a size_t, and `page` and `len` are a
        // place for one and its length; nothing is set.
        let rc = unsafe {
            tikv_jemalloc_sys::mallctl(
                c"arenas.page".as_ptr(),
                (&raw mut page).cast(),
                &raw mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        assert_eq!((rc, page), (0, BUILT_FOR));
    }
}
