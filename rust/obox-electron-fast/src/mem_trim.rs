/// Cross-platform OS heap compaction and working-set trimming.
pub fn trim_process_memory(pids: &[u32]) -> u32 {
    #[cfg(windows)]
    {
        win_impl::trim(pids)
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        let _ = pids;
        unsafe {
            extern "C" {
                fn malloc_trim(pad: usize) -> i32;
            }
            if malloc_trim(0) != 0 { 1 } else { 0 }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = pids;
        unsafe {
            extern "C" {
                fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
            }
            let _ = malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
        }
        1
    }
    #[cfg(not(any(
        windows,
        all(target_os = "linux", target_env = "gnu"),
        target_os = "macos"
    )))]
    {
        let _ = pids;
        0
    }
}

#[cfg(windows)]
mod win_impl {
    use std::ffi::c_void;

    const PROCESS_SET_QUOTA: u32 = 0x0100;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn GetProcessHeap() -> *mut c_void;
        fn HeapCompact(h_heap: *mut c_void, dw_flags: u32) -> usize;
        fn SetProcessWorkingSetSize(
            h_process: *mut c_void,
            dw_minimum_working_set_size: usize,
            dw_maximum_working_set_size: usize,
        ) -> i32;
        fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32) -> *mut c_void;
        fn CloseHandle(h_object: *mut c_void) -> i32;
    }

    pub fn trim(pids: &[u32]) -> u32 {
        let mut trimmed = 0u32;
        let current_pid = std::process::id();
        unsafe {
            let heap = GetProcessHeap();
            if !heap.is_null() {
                let _ = HeapCompact(heap, 0);
            }
            if SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) != 0 {
                trimmed += 1;
            }
            for &pid in pids {
                if pid == 0 || pid == current_pid {
                    continue;
                }
                let h = OpenProcess(PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                if !h.is_null() {
                    if SetProcessWorkingSetSize(h, usize::MAX, usize::MAX) != 0 {
                        trimmed += 1;
                    }
                    let _ = CloseHandle(h);
                }
            }
        }
        trimmed
    }
}
