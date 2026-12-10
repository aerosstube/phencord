use std::sync::Mutex;

use crate::{HookError, Result};

static PATCH_LOCK: Mutex<()> = Mutex::new(());

pub fn page_size() -> usize {
    unsafe { libc::sysconf(libc::_SC_PAGESIZE) as usize }
}

/// Writes `bytes` into executable code memory at `target` and invalidates the icache.
///
/// # Safety
/// `target` must point to valid mapped executable memory covering `bytes.len()` bytes.
pub unsafe fn write_code(target: usize, bytes: &[u8]) -> Result<()> {
    let _guard = PATCH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let ps = page_size();
    let start = target & !(ps - 1);
    let end = (target + bytes.len() + ps - 1) & !(ps - 1);
    let len = end - start;

    let rc = unsafe {
        libc::mprotect(
            start as *mut std::ffi::c_void,
            len,
            libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
        )
    };
    if rc != 0 {
        return Err(HookError::MemoryProtect {
            addr: target,
            code: rc,
        });
    }

    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), target as *mut u8, bytes.len());
    }

    // SAFETY: Restoring RX protection on the page range we just made RWX.
    let rc = unsafe {
        libc::mprotect(
            start as *mut std::ffi::c_void,
            len,
            libc::PROT_READ | libc::PROT_EXEC,
        )
    };
    // SAFETY: Caller guarantees `target..target+bytes.len()` is valid mapped code memory.
    unsafe {
        flush_icache(target, bytes.len());
    }
    if rc != 0 {
        return Err(HookError::MemoryProtect {
            addr: target,
            code: rc,
        });
    }

    Ok(())
}

pub fn alloc_and_write_trampoline(code: &[u8], alloc_len: usize) -> Result<*mut u8> {
    let ptr = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            alloc_len,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        )
    };
    if ptr == libc::MAP_FAILED {
        return Err(HookError::TrampolineAlloc);
    }
    unsafe {
        std::ptr::copy_nonoverlapping(code.as_ptr(), ptr.cast::<u8>(), code.len());
        let rc = libc::mprotect(ptr, alloc_len, libc::PROT_READ | libc::PROT_EXEC);
        if rc != 0 {
            libc::munmap(ptr, alloc_len);
            return Err(HookError::MemoryProtect {
                addr: ptr as usize,
                code: rc,
            });
        }
    }
    Ok(ptr.cast::<u8>())
}

pub fn free_trampoline(ptr: *mut u8, len: usize) {
    unsafe {
        libc::munmap(ptr.cast(), len);
    }
}

/// Invalidates the instruction cache covering `[addr, addr + len)`.
///
/// # Safety
/// `[addr, addr + len)` must be valid mapped readable/executable memory.
pub unsafe fn flush_icache(addr: usize, len: usize) {
    #[cfg(target_arch = "aarch64")]
    // SAFETY: Caller guarantees `[addr, addr + len)` is valid mapped memory; cache maintenance
    // instructions (`dc cvau`, `ic ivau`) only clean/invalidate cache lines covering that range.
    unsafe {
        if len == 0 {
            return;
        }
        let ctr: u64;
        core::arch::asm!(
            "mrs {0}, ctr_el0",
            out(reg) ctr,
            options(nomem, nostack, preserves_flags)
        );
        let dline = (4usize << ((ctr >> 16) & 0xf)).max(16);
        let iline = (4usize << (ctr & 0xf)).max(16);

        let end = addr.saturating_add(len);
        let mut cur = addr & !(dline - 1);
        while cur < end {
            core::arch::asm!("dc cvau, {0}", in(reg) cur, options(nostack, preserves_flags));
            cur = cur.saturating_add(dline);
        }
        core::arch::asm!("dsb ish", options(nostack, preserves_flags));
        cur = addr & !(iline - 1);
        while cur < end {
            core::arch::asm!("ic ivau, {0}", in(reg) cur, options(nostack, preserves_flags));
            cur = cur.saturating_add(iline);
        }
        core::arch::asm!("dsb ish; isb", options(nostack, preserves_flags));
    }
    #[cfg(not(target_arch = "aarch64"))]
    let _ = (addr, len);
}
