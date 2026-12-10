use std::sync::Mutex;

use crate::{HookError, Result};

static PATCH_LOCK: Mutex<()> = Mutex::new(());

const PAGE_EXECUTE_READWRITE: u32 = 0x40;
const PAGE_EXECUTE_READ: u32 = 0x20;
const PAGE_READWRITE: u32 = 0x04;
const MEM_COMMIT: u32 = 0x1000;
const MEM_RESERVE: u32 = 0x2000;
const MEM_RELEASE: u32 = 0x8000;

#[link(name = "kernel32")]
extern "system" {
    fn VirtualProtect(
        lp_address: *mut std::ffi::c_void,
        dw_size: usize,
        fl_new_protect: u32,
        lpfl_old_protect: *mut u32,
    ) -> i32;
    fn VirtualAlloc(
        lp_address: *mut std::ffi::c_void,
        dw_size: usize,
        fl_allocation_type: u32,
        fl_protect: u32,
    ) -> *mut std::ffi::c_void;
    fn VirtualFree(lp_address: *mut std::ffi::c_void, dw_size: usize, dw_free_type: u32) -> i32;
    fn GetCurrentProcess() -> *mut std::ffi::c_void;
    fn FlushInstructionCache(
        h_process: *mut std::ffi::c_void,
        lp_base_address: *const std::ffi::c_void,
        dw_size: usize,
    ) -> i32;
}

pub fn page_size() -> usize {
    4096
}

/// Writes `bytes` into executable code memory at `target` and flushes the icache.
///
/// # Safety
/// `target` must point to valid mapped executable memory covering `bytes.len()` bytes.
pub unsafe fn write_code(target: usize, bytes: &[u8]) -> Result<()> {
    let _guard = PATCH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut old = 0u32;
    let ok = unsafe {
        VirtualProtect(
            target as *mut std::ffi::c_void,
            bytes.len(),
            PAGE_EXECUTE_READWRITE,
            &mut old,
        )
    };
    if ok == 0 {
        return Err(HookError::MemoryProtect {
            addr: target,
            code: -1,
        });
    }
    // SAFETY: `target` was just made RWX by `VirtualProtect` and covers `bytes.len()` bytes.
    let restore_ok = unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), target as *mut u8, bytes.len());
        VirtualProtect(target as *mut std::ffi::c_void, bytes.len(), old, &mut old)
    };
    // SAFETY: Caller guarantees `target..target+bytes.len()` is valid mapped code memory.
    unsafe {
        flush_icache(target, bytes.len());
    }
    if restore_ok == 0 {
        return Err(HookError::MemoryProtect {
            addr: target,
            code: -1,
        });
    }
    Ok(())
}

pub fn alloc_and_write_trampoline(code: &[u8], alloc_len: usize) -> Result<*mut u8> {
    let ptr = unsafe {
        VirtualAlloc(
            std::ptr::null_mut(),
            alloc_len,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        )
    };
    if ptr.is_null() {
        return Err(HookError::TrampolineAlloc);
    }
    let mut old = 0u32;
    unsafe {
        std::ptr::copy_nonoverlapping(code.as_ptr(), ptr.cast::<u8>(), code.len());
        let ok = VirtualProtect(ptr, alloc_len, PAGE_EXECUTE_READ, &mut old);
        if ok == 0 {
            VirtualFree(ptr, 0, MEM_RELEASE);
            return Err(HookError::MemoryProtect {
                addr: ptr as usize,
                code: -1,
            });
        }
    }
    Ok(ptr.cast::<u8>())
}

pub fn free_trampoline(ptr: *mut u8, _len: usize) {
    unsafe {
        VirtualFree(ptr.cast(), 0, MEM_RELEASE);
    }
}

/// Invalidates the instruction cache covering `[addr, addr + len)`.
///
/// # Safety
/// `[addr, addr + len)` must be valid mapped readable/executable memory.
pub unsafe fn flush_icache(addr: usize, len: usize) {
    // SAFETY: Caller guarantees `[addr, addr + len)` is valid mapped memory in the current process.
    unsafe {
        FlushInstructionCache(GetCurrentProcess(), addr as *const std::ffi::c_void, len);
    }
}
