//! Cross-platform OS working-set & allocator memory trimmer for low-RAM Electron.

#[cfg(target_os = "windows")]
mod os_impl {
    use std::ffi::c_void;

    const PROCESS_SET_QUOTA: u32 = 0x0100;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn SetProcessWorkingSetSizeEx(
            h_process: *mut c_void,
            dw_minimum_working_set_size: usize,
            dw_maximum_working_set_size: usize,
            flags: u32,
        ) -> i32;
        fn K32EmptyWorkingSet(h_process: *mut c_void) -> i32;
    }

    fn trim_handle(handle: *mut c_void) -> bool {
        if handle.is_null() {
            return false;
        }
        unsafe {
            let r1 = SetProcessWorkingSetSizeEx(handle, usize::MAX, usize::MAX, 0);
            let r2 = K32EmptyWorkingSet(handle);
            r1 != 0 || r2 != 0
        }
    }

    pub fn trim_pids(pids: &[u32]) -> u32 {
        let mut count = 0u32;
        let current_pid = std::process::id();
        unsafe {
            if trim_handle(GetCurrentProcess()) {
                count += 1;
            }
            for &pid in pids {
                if pid == 0 || pid == current_pid {
                    continue;
                }
                let h = OpenProcess(PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                if !h.is_null() {
                    if trim_handle(h) {
                        count += 1;
                    }
                    CloseHandle(h);
                }
            }
        }
        count
    }
}

#[cfg(target_os = "linux")]
mod os_impl {
    #[cfg(target_env = "gnu")]
    extern "C" {
        fn malloc_trim(pad: usize) -> i32;
    }

    pub fn trim_pids(_pids: &[u32]) -> u32 {
        #[cfg(target_env = "gnu")]
        unsafe {
            let _ = malloc_trim(0);
        }
        1
    }
}

#[cfg(target_os = "macos")]
mod os_impl {
    use std::ffi::c_void;

    extern "C" {
        fn malloc_zone_pressure_relief(zone: *mut c_void, goal: usize) -> usize;
    }

    pub fn trim_pids(_pids: &[u32]) -> u32 {
        unsafe {
            let _ = malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
        }
        1
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
mod os_impl {
    pub fn trim_pids(_pids: &[u32]) -> u32 {
        0
    }
}

pub fn trim_process_memory(pids: &[u32]) -> u32 {
    os_impl::trim_pids(pids)
}
