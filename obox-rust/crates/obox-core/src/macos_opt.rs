//! macOS & Apple Silicon (M1/M2/M3/M4) Extreme Optimization Module.
//!
//! All macOS-specific Darwin/Mach APIs are strictly gated by `#[cfg(target_os = "macos")]`
//! with zero-cost no-op fallbacks on Windows and Linux so every platform builds cleanly.

#[derive(Debug, Clone)]
pub struct MacOsHardwareProfile {
    pub is_macos: bool,
    pub is_apple_silicon: bool,
    pub cache_line_bytes: u32,
    pub page_size_bytes: u32,
    pub p_core_count: u32,
    pub e_core_count: u32,
    pub phys_footprint_bytes: u64,
    pub recommended_raster_threads: u32,
}

#[cfg(target_os = "macos")]
mod darwin {
    use super::MacOsHardwareProfile;
    use std::ffi::{c_char, c_int, c_void};

    // Apple QoS classes (`<sys/qos.h>`)
    const QOS_CLASS_USER_INTERACTIVE: u32 = 0x21;
    const QOS_CLASS_UTILITY: u32 = 0x11;

    extern "C" {
        fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: c_int) -> c_int;
        fn sysctlbyname(
            name: *const c_char,
            oldp: *mut c_void,
            oldlenp: *mut usize,
            newp: *mut c_void,
            newlen: usize,
        ) -> c_int;
        fn malloc_zone_pressure_relief(zone: *mut c_void, goal: usize) -> usize;
    }

    fn sysctl_u32(name: &[u8]) -> u32 {
        let mut val: u32 = 0;
        let mut size = std::mem::size_of::<u32>();
        let rc = unsafe {
            sysctlbyname(
                name.as_ptr() as *const c_char,
                &mut val as *mut u32 as *mut c_void,
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc == 0 {
            val
        } else {
            0
        }
    }

    /// Promotes the current thread to `QOS_CLASS_USER_INTERACTIVE` so macOS
    /// schedules latency-critical parse/render/startup work on Apple Silicon
    /// Performance Cores (P-cores) rather than Efficiency Cores (E-cores).
    pub fn set_qos_user_interactive() -> bool {
        unsafe { pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0) == 0 }
    }

    /// Demotes background cleanup/indexing threads to `QOS_CLASS_UTILITY` (E-cores)
    /// to save battery & keep P-cores free for UI rendering.
    pub fn set_qos_utility() -> bool {
        unsafe { pthread_set_qos_class_self_np(QOS_CLASS_UTILITY, 0) == 0 }
    }

    /// Aggressive Darwin allocator & compressed-memory pressure relief.
    pub fn purge_memory_zones() -> usize {
        unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) }
    }

    pub fn hardware_profile() -> MacOsHardwareProfile {
        let cache_line = sysctl_u32(b"hw.cachelinesize\0").max(64);
        let page_size = sysctl_u32(b"hw.pagesize\0").max(4096);
        let p_cores = sysctl_u32(b"hw.perflevel0.physicalcpu\0");
        let e_cores = sysctl_u32(b"hw.perflevel1.physicalcpu\0");
        let total_cpus = sysctl_u32(b"hw.physicalcpu\0").max(2);
        let is_apple_silicon = cfg!(target_arch = "aarch64");
        // Size Chromium raster threads to P-cores (clamped 2..4) to avoid oversubscribing E-cores
        let raster = if p_cores > 0 {
            (p_cores / 2).clamp(2, 4)
        } else {
            (total_cpus / 2).clamp(2, 4)
        };

        MacOsHardwareProfile {
            is_macos: true,
            is_apple_silicon,
            cache_line_bytes: cache_line,
            page_size_bytes: page_size,
            p_core_count: if p_cores > 0 { p_cores } else { total_cpus },
            e_core_count: e_cores,
            phys_footprint_bytes: 0,
            recommended_raster_threads: raster,
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod darwin {
    use super::MacOsHardwareProfile;

    pub fn set_qos_user_interactive() -> bool {
        false
    }

    pub fn set_qos_utility() -> bool {
        false
    }

    pub fn purge_memory_zones() -> usize {
        0
    }

    pub fn hardware_profile() -> MacOsHardwareProfile {
        MacOsHardwareProfile {
            is_macos: false,
            is_apple_silicon: false,
            cache_line_bytes: 64,
            page_size_bytes: 4096,
            p_core_count: 0,
            e_core_count: 0,
            phys_footprint_bytes: 0,
            recommended_raster_threads: 4,
        }
    }
}

pub fn set_qos_user_interactive() -> bool {
    darwin::set_qos_user_interactive()
}

pub fn set_qos_utility() -> bool {
    darwin::set_qos_utility()
}

pub fn purge_memory_zones() -> usize {
    darwin::purge_memory_zones()
}

pub fn hardware_profile() -> MacOsHardwareProfile {
    darwin::hardware_profile()
}
