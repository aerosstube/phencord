use crate::{HookError, Result};

/// Owned executable page holding relocated trampoline code.
pub struct TrampolinePage {
    ptr: *mut u8,
    len: usize,
}

unsafe impl Send for TrampolinePage {}
unsafe impl Sync for TrampolinePage {}

impl TrampolinePage {
    pub fn as_ptr(&self) -> *const u8 {
        self.ptr
    }

    /// Allocates an executable page, writes `code`, seals it executable, and flushes icache.
    pub fn from_code(code: &[u8]) -> Result<Self> {
        let ps = page_size();
        let alloc_len = code.len().div_ceil(ps).max(1) * ps;
        let ptr = os::alloc_and_write_trampoline(code, alloc_len)?;
        flush_icache(ptr as usize, code.len());
        Ok(Self {
            ptr,
            len: alloc_len,
        })
    }
}

impl Drop for TrampolinePage {
    fn drop(&mut self) {
        os::free_trampoline(self.ptr, self.len);
    }
}

#[cfg(target_os = "macos")]
mod os {
    use super::*;
    use std::sync::Mutex;
    #[cfg(target_arch = "aarch64")]
    use std::sync::OnceLock;

    #[cfg(target_arch = "x86_64")]
    const VM_PROT_READ: i32 = 0x01;
    #[cfg(target_arch = "x86_64")]
    const VM_PROT_WRITE: i32 = 0x02;
    #[cfg(target_arch = "x86_64")]
    const VM_PROT_EXECUTE: i32 = 0x04;
    #[cfg(target_arch = "x86_64")]
    const VM_PROT_COPY: i32 = 0x10;
    #[cfg(target_arch = "aarch64")]
    const MAP_JIT: i32 = 0x0800;

    static PATCH_LOCK: Mutex<()> = Mutex::new(());

    extern "C" {
        static mach_task_self_: u32;
        fn mach_thread_self() -> u32;
        fn task_threads(
            target_task: u32,
            act_list: *mut *mut u32,
            act_list_cnt: *mut u32,
        ) -> i32;
        fn thread_suspend(target_act: u32) -> i32;
        fn thread_resume(target_act: u32) -> i32;
        fn thread_get_state(
            target_act: u32,
            flavor: i32,
            old_state: *mut u32,
            old_state_cnt: *mut u32,
        ) -> i32;
        fn mach_port_deallocate(task: u32, name: u32) -> i32;
        fn vm_deallocate(target_task: u32, address: usize, size: usize) -> i32;
        fn sys_icache_invalidate(start: *mut std::ffi::c_void, len: usize);
        #[cfg(target_arch = "aarch64")]
        fn pthread_jit_write_protect_np(enabled: i32);
    }

    #[cfg(target_arch = "aarch64")]
    unsafe fn thread_pc(th: u32) -> Option<usize> {
        const ARM_THREAD_STATE64: i32 = 6;
        #[repr(C)]
        struct ArmThreadState64 {
            x: [u64; 29],
            fp: u64,
            lr: u64,
            sp: u64,
            pc: u64,
            cpsr: u32,
            pad: u32,
        }
        let mut state: ArmThreadState64 = unsafe { std::mem::zeroed() };
        let mut count = (std::mem::size_of::<ArmThreadState64>() / std::mem::size_of::<u32>()) as u32;
        let kr = unsafe {
            thread_get_state(
                th,
                ARM_THREAD_STATE64,
                (&mut state as *mut ArmThreadState64).cast::<u32>(),
                &mut count,
            )
        };
        if kr != 0 {
            return None;
        }
        Some((state.pc & 0x0000_ffff_ffff_ffff) as usize)
    }

    #[cfg(target_arch = "x86_64")]
    unsafe fn thread_pc(th: u32) -> Option<usize> {
        const X86_THREAD_STATE64: i32 = 4;
        #[repr(C)]
        struct X86ThreadState64 {
            rax: u64,
            rbx: u64,
            rcx: u64,
            rdx: u64,
            rdi: u64,
            rsi: u64,
            rbp: u64,
            rsp: u64,
            r8: u64,
            r9: u64,
            r10: u64,
            r11: u64,
            r12: u64,
            r13: u64,
            r14: u64,
            r15: u64,
            rip: u64,
            rflags: u64,
            cs: u64,
            fs: u64,
            gs: u64,
        }
        let mut state: X86ThreadState64 = unsafe { std::mem::zeroed() };
        let mut count = (std::mem::size_of::<X86ThreadState64>() / std::mem::size_of::<u32>()) as u32;
        let kr = unsafe {
            thread_get_state(
                th,
                X86_THREAD_STATE64,
                (&mut state as *mut X86ThreadState64).cast::<u32>(),
                &mut count,
            )
        };
        if kr != 0 {
            return None;
        }
        Some(state.rip as usize)
    }

    struct ParkedThreads {
        task: u32,
        threads: Vec<u32>,
    }

    impl ParkedThreads {
        /// Suspends all other threads in the task while a `__TEXT` page briefly loses `X` and
        /// verifies no parked thread's PC lies inside `[target, target + patch_len)`.
        ///
        /// Pre-allocates `Vec` storage *before* suspending any sibling thread (and `Drop` resumes
        /// all threads *before* `Vec` deallocates), preventing heap-lock deadlocks.
        unsafe fn suspend_others(task: u32, target: usize, patch_len: usize) -> Result<Self> {
            let patch_end = target.saturating_add(patch_len);

            for _attempt in 0..8 {
                let me = unsafe { mach_thread_self() };
                let mut list: *mut u32 = std::ptr::null_mut();
                let mut count: u32 = 0;

                let kr = unsafe { task_threads(task, &mut list, &mut count) };
                if kr != 0 {
                    unsafe { mach_port_deallocate(task, me) };
                    return Err(HookError::MemoryProtect {
                        addr: target,
                        code: kr,
                    });
                }

                // Allocate full capacity BEFORE suspending any thread so `push` never calls malloc.
                let mut threads = Vec::with_capacity(count as usize);
                if !list.is_null() && count > 0 {
                    let slice = unsafe { std::slice::from_raw_parts(list, count as usize) };
                    for &th in slice {
                        if th != me && unsafe { thread_suspend(th) } == 0 {
                            threads.push(th);
                        } else {
                            unsafe { mach_port_deallocate(task, th) };
                        }
                    }
                    unsafe {
                        vm_deallocate(
                            task,
                            list as usize,
                            (count as usize) * std::mem::size_of::<u32>(),
                        );
                    }
                }
                unsafe { mach_port_deallocate(task, me) };

                let parked = Self { task, threads };
                let conflict = parked.threads.iter().any(|&th| {
                    unsafe { thread_pc(th) }
                        .is_some_and(|pc| pc >= target && pc < patch_end)
                });
                if !conflict {
                    return Ok(parked);
                }
                // Resume all threads before yielding and retrying.
                drop(parked);
                std::thread::yield_now();
            }

            Err(HookError::MemoryProtect {
                addr: target,
                code: libc::EBUSY,
            })
        }
    }

    impl Drop for ParkedThreads {
        fn drop(&mut self) {
            // Runs before `self.threads` drops, so every sibling thread is resumed before `free`.
            for &th in &self.threads {
                unsafe {
                    thread_resume(th);
                    mach_port_deallocate(self.task, th);
                }
            }
        }
    }

    pub fn page_size() -> usize {
        unsafe { libc::sysconf(libc::_SC_PAGESIZE) as usize }
    }

    #[cfg(target_arch = "aarch64")]
    type PatcherFn = unsafe extern "C" fn(
        task: u64,
        page_start: u64,
        page_len: u64,
        dst: *mut u8,
        src: *const u8,
        nbytes: usize,
    ) -> i32;

    /// Tiny standalone machine-code patcher placed on its own separate executable page so
    /// patching code on the caller's own 16KB `__TEXT` page never faults while RX is stripped.
    #[cfg(target_arch = "aarch64")]
    fn isolated_patcher() -> Result<PatcherFn> {
        static PATCHER: OnceLock<usize> = OnceLock::new();
        if let Some(&addr) = PATCHER.get() {
            return Ok(unsafe { std::mem::transmute::<usize, PatcherFn>(addr) });
        }

        // ABI args: x0=task, x1=page_start, x2=page_len, x3=dst, x4=src, x5=nbytes
        // Uses callee-saved-free scratch regs x9..x15 + saves x19..x24 on stack? No, pure leaf using x9..x15!
        // Note: svc #0x80 on XNU preserves x9..x15? No, caller-saved registers x0..x17 can be clobbered by syscall?
        // Actually Darwin syscall preserves x19..x28, so save x19..x24 on stack cleanly!
        let insns: &[u32] = &[
            0xa9bd_53f3, // stp x19, x20, [sp, #-48]!
            0xa901_5bf5, // stp x21, x22, [sp, #16]
            0xa902_63f7, // stp x23, x24, [sp, #32]
            0xaa00_03f3, // mov x19, x0 (task)
            0xaa01_03f4, // mov x20, x1 (page_start)
            0xaa02_03f5, // mov x21, x2 (page_len)
            0xaa03_03f6, // mov x22, x3 (dst)
            0xaa04_03f7, // mov x23, x4 (src)
            0xaa05_03f8, // mov x24, x5 (nbytes)
            // Trap 1: _kernelrpc_mach_vm_protect_trap(task, page_start, page_len, 0, RW|COPY=0x13)
            0xd280_0003, // mov x3, #0
            0xd280_0264, // mov x4, #0x13 (VM_PROT_READ|VM_PROT_WRITE|VM_PROT_COPY)
            0x9280_01b0, // mov x16, #-14
            0xd400_1001, // svc #0x80
            0x3500_01a0, // cbnz w0, done (+13 insns -> index 26)
            // Copy loop (index 14): byte-by-byte from x23 to x22 for x24 bytes
            0xd280_0009, // mov x9, #0
            // loop (index 15):
            0xeb18_013f, // cmp x9, x24
            0x5400_00a2, // b.hs after_loop (+5 insns -> index 21)
            0x3869_6aea, // ldrb w10, [x23, x9]
            0x3829_6aca, // strb w10, [x22, x9]
            0x9100_0529, // add x9, x9, #1
            0x17ff_fffb, // b loop (-5 insns -> index 15)
            // after_loop (index 21): dsb ish; Trap 2: restore RX (0x05)
            0xd503_3b9f, // dsb ish
            0xaa13_03e0, // mov x0, x19
            0xaa14_03e1, // mov x1, x20
            0xaa15_03e2, // mov x2, x21
            0xd280_0003, // mov x3, #0
            0xd280_00a4, // mov x4, #0x05 (VM_PROT_READ|VM_PROT_EXECUTE)
            0x9280_01b0, // mov x16, #-14
            0xd400_1001, // svc #0x80
            // done (index 29): wait - index check!
            // Let's count exact indices:
            // 0: stp x19,x20  1: stp x21,x22  2: stp x23,x24
            // 3..8: mov x19..x24
            // 9: mov x3,#0   10: mov x4,#0x13  11: mov x16,#-14  12: svc
            // 13: cbnz w0, done -> done is at index 29 -> delta = 29 - 13 = 16 -> imm19=16 -> 16<<5 = 0x200!
            // 14: mov x9,#0
            // 15: cmp x9,x24  16: b.hs 21 (delta=5 -> 5<<5=0xa0)
            // 17: ldrb  18: strb  19: add  20: b 15 (delta=-5)
            // 21: dsb ish  22..24: mov x0..x2  25: mov x3,#0  26: mov x4,#5  27: mov x16,#-14  28: svc
            // 29: ldp x23, x24  30: ldp x21, x22  31: ldp x19, x20  32: ret
            0xa942_63f7, // ldp x23, x24, [sp, #32]
            0xa941_5bf5, // ldp x21, x22, [sp, #16]
            0xa8c3_53f3, // ldp x19, x20, [sp], #48
            0xd65f_03c0, // ret
        ];

        // Fix cbnz delta at index 13: 29 - 13 = 16 (0x10 << 5 = 0x200).
        let mut code = Vec::with_capacity(insns.len() * 4);
        for (i, &w) in insns.iter().enumerate() {
            let word = if i == 13 { 0x3500_0200 } else { w };
            code.extend_from_slice(&word.to_le_bytes());
        }

        let ps = page_size();
        let ptr = alloc_and_write_trampoline(&code, ps)?;
        flush_icache(ptr as usize, code.len());
        let addr = *PATCHER.get_or_init(|| ptr as usize);
        Ok(unsafe { std::mem::transmute::<usize, PatcherFn>(addr) })
    }

    #[cfg(target_arch = "x86_64")]
    #[inline(never)]
    unsafe fn vm_protect_trap(task: u32, addr: usize, len: usize, prot: i32) -> i32 {
        let mut rax: usize = 0x0100_0000 | 14;
        unsafe {
            core::arch::asm!(
                "syscall",
                inout("rax") rax,
                in("rdi") task as usize,
                in("rsi") addr,
                inout("rdx") len => _,
                inout("r10") 0usize => _,
                inout("r8") prot as usize => _,
                out("rcx") _,
                out("r11") _,
                options(nostack)
            );
        }
        rax as i32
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
        let task = unsafe { mach_task_self_ };

        #[cfg(target_arch = "aarch64")]
        let patcher = isolated_patcher()?;

        // Park sibling threads so none execute from the target __TEXT page while X is removed
        // and verify no thread's PC lies inside `[target, target + bytes.len())`.
        let _parked = unsafe { ParkedThreads::suspend_others(task, target, bytes.len())? };

        #[cfg(target_arch = "aarch64")]
        {
            let kr = unsafe {
                patcher(
                    task as u64,
                    start as u64,
                    len as u64,
                    target as *mut u8,
                    bytes.as_ptr(),
                    bytes.len(),
                )
            };
            if kr != 0 {
                return Err(HookError::MemoryProtect {
                    addr: target,
                    code: kr,
                });
            }
        }

        #[cfg(target_arch = "x86_64")]
        {
            let kr = unsafe {
                vm_protect_trap(
                    task,
                    start,
                    len,
                    VM_PROT_READ | VM_PROT_WRITE | VM_PROT_COPY,
                )
            };
            if kr != 0 {
                return Err(HookError::MemoryProtect {
                    addr: target,
                    code: kr,
                });
            }
            for (i, &b) in bytes.iter().enumerate() {
                unsafe {
                    std::ptr::write_volatile((target + i) as *mut u8, b);
                }
            }
            let kr = unsafe { vm_protect_trap(task, start, len, VM_PROT_READ | VM_PROT_EXECUTE) };
            if kr != 0 {
                return Err(HookError::MemoryProtect {
                    addr: target,
                    code: kr,
                });
            }
        }

        flush_icache(target, bytes.len());
        Ok(())
    }

    pub fn alloc_and_write_trampoline(code: &[u8], alloc_len: usize) -> Result<*mut u8> {
        #[cfg(target_arch = "aarch64")]
        {
            let ptr = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    alloc_len,
                    libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
                    libc::MAP_PRIVATE | libc::MAP_ANON | MAP_JIT,
                    -1,
                    0,
                )
            };
            if ptr != libc::MAP_FAILED {
                unsafe {
                    pthread_jit_write_protect_np(0);
                    for (i, &b) in code.iter().enumerate() {
                        std::ptr::write_volatile(ptr.cast::<u8>().add(i), b);
                    }
                    pthread_jit_write_protect_np(1);
                }
                return Ok(ptr.cast::<u8>());
            }
        }

        // Fallback (x86_64 or if MAP_JIT is unavailable): RW -> RX.
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                alloc_len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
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

    pub fn flush_icache(addr: usize, len: usize) {
        unsafe {
            sys_icache_invalidate(addr as *mut std::ffi::c_void, len);
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod os {
    use super::*;
    use std::sync::Mutex;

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

        let rc = unsafe {
            libc::mprotect(
                start as *mut std::ffi::c_void,
                len,
                libc::PROT_READ | libc::PROT_EXEC,
            )
        };
        flush_icache(target, bytes.len());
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

    pub fn flush_icache(addr: usize, len: usize) {
        #[cfg(target_arch = "aarch64")]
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
}

#[cfg(target_os = "windows")]
mod os {
    use super::*;
    use std::sync::Mutex;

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
        let restore_ok = unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), target as *mut u8, bytes.len());
            VirtualProtect(target as *mut std::ffi::c_void, bytes.len(), old, &mut old)
        };
        flush_icache(target, bytes.len());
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

    pub fn flush_icache(addr: usize, len: usize) {
        unsafe {
            FlushInstructionCache(GetCurrentProcess(), addr as *const std::ffi::c_void, len);
        }
    }
}

pub use os::{flush_icache, page_size, write_code};
