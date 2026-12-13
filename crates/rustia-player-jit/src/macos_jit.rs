//! Bounded native code publication under macOS Hardened Runtime.
use super::{backend, CompileError};
use std::ffi::{c_char, CStr};
use std::sync::{Mutex, OnceLock};

const CAPACITY: usize = 64 * 1024 * 1024;

unsafe extern "C" {
    fn rustia_hardened_init(capacity: usize, page: usize) -> *const c_char;
    fn rustia_hardened_publish(
        start: usize,
        span: usize,
        bytes: *const u8,
        length: usize,
    ) -> *const u8;
}

struct Arena {
    occupied_pages: Mutex<Vec<bool>>,
    page: usize,
}

static ARENA: OnceLock<Result<Arena, &'static str>> = OnceLock::new();

pub(super) struct HardenedCode {
    arena: &'static Arena,
    start_page: usize,
    pages: usize,
}

impl HardenedCode {
    pub(super) fn publish(bytes: &[u8]) -> Result<(Self, *const u8), CompileError> {
        if bytes.is_empty() || bytes.len() > CAPACITY {
            return Err(CompileError::Unsupported);
        }
        let arena = ARENA
            .get_or_init(|| {
                let page = region::page::size();
                // SAFETY: OnceLock invokes the initializer at most once per process.
                let failure = unsafe { rustia_hardened_init(CAPACITY, page) };
                if !failure.is_null() {
                    // SAFETY: A non-null result points to an immutable, null-terminated C string literal.
                    let reason = unsafe { CStr::from_ptr(failure) };
                    return Err(reason.to_str().expect("the C shim returns ASCII"));
                }
                Ok(Arena {
                    occupied_pages: Mutex::new(vec![false; CAPACITY / page]),
                    page,
                })
            })
            .as_ref()
            .map_err(|reason| {
                backend(format!(
                    "macOS Hardened Runtime JIT arena is unavailable: {reason}"
                ))
            })?;
        let pages = bytes.len().div_ceil(arena.page);
        let mut occupied = arena.occupied_pages.lock().unwrap();
        let start_page = occupied
            .windows(pages)
            .position(|range| range.iter().all(|&used| !used))
            .ok_or_else(|| backend("macOS JIT arena has no free contiguous pages"))?;
        // SAFETY: We hold the process-wide arena lock throughout publication.
        // The selected span is unoccupied, aligned, and large enough; the C shim
        // seals the compiler-owned input, then uses it only in its scoped callback.
        let address = unsafe {
            rustia_hardened_publish(
                start_page * arena.page,
                pages * arena.page,
                bytes.as_ptr(),
                bytes.len(),
            )
        };
        if address.is_null() {
            return Err(backend("macOS JIT writer rejected a code allocation"));
        }
        occupied[start_page..start_page + pages].fill(true);
        Ok((
            Self {
                arena,
                start_page,
                pages,
            },
            address,
        ))
    }
}

impl Drop for HardenedCode {
    fn drop(&mut self) {
        self.arena.occupied_pages.lock().unwrap()[self.start_page..self.start_page + self.pages]
            .fill(false);
    }
}

/// Synchronize the executing core before entering a newly published or recycled slot.
#[inline]
pub(super) fn synchronize_entry() {
    // SAFETY: This only synchronizes the local instruction stream.
    unsafe {
        core::arch::asm!("isb", options(nostack, preserves_flags));
    }
}
