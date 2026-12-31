//! Runtime CPU feature detection, compile-time architecture gating, runtime
//! switches (`OBOX_SIMD_MODE`, `OBOX_ASM_ACCEL`), and stable branch-prediction
//! hints (`likely` / `unlikely`).

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::OnceLock;

/// Stable branch-prediction cold marker: LLVM attaches branch weight metadata
/// (`branch_weights`) whenever a branch calls into a `#[cold]` function.
#[cold]
#[inline(never)]
fn cold_branch_hint() {}

/// Hints to the compiler & CPU branch predictor that `cond` is usually `true`.
#[inline(always)]
pub fn likely(cond: bool) -> bool {
    if !cond {
        cold_branch_hint();
    }
    cond
}

/// Hints to the compiler & CPU branch predictor that `cond` is usually `false`.
#[inline(always)]
pub fn unlikely(cond: bool) -> bool {
    if cond {
        cold_branch_hint();
    }
    cond
}

/// Active SIMD dispatch level (ordered by capability; universal fallback is `Scalar`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SimdLevel {
    Scalar = 0,
    Sse2 = 1,
    Sse42 = 2,
    Avx2 = 3,
    Neon = 4,
}

impl SimdLevel {
    #[inline(always)]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => SimdLevel::Sse2,
            2 => SimdLevel::Sse42,
            3 => SimdLevel::Avx2,
            4 => SimdLevel::Neon,
            _ => SimdLevel::Scalar,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            SimdLevel::Scalar => "scalar-swar",
            SimdLevel::Sse2 => "sse2",
            SimdLevel::Sse42 => "sse4.2",
            SimdLevel::Avx2 => "avx2",
            SimdLevel::Neon => "neon",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct HardwareCapabilities {
    pub arch: &'static str,
    pub simd_compiled: bool,
    pub inline_asm_compiled: bool,
    pub sse2: bool,
    pub sse42: bool,
    pub avx2: bool,
    pub bmi1: bool,
    pub popcnt: bool,
    pub neon: bool,
    pub max_level: SimdLevel,
}

/// Cache-line aligned dispatch state so hot atomic loads never false-share.
#[cfg_attr(all(target_arch = "aarch64", target_os = "macos"), repr(align(128)))]
#[cfg_attr(not(all(target_arch = "aarch64", target_os = "macos")), repr(align(64)))]
struct DispatchState {
    active_level: AtomicU8,
    asm_enabled: AtomicBool,
    rust_accel_enabled: AtomicBool,
}

static HW_CAPS: OnceLock<HardwareCapabilities> = OnceLock::new();
static DISPATCH: OnceLock<DispatchState> = OnceLock::new();

fn probe_hardware() -> HardwareCapabilities {
    let simd_compiled = cfg!(feature = "simd");
    let inline_asm_compiled = cfg!(feature = "inline-asm");

    #[cfg(target_arch = "x86_64")]
    {
        let sse2 = std::is_x86_feature_detected!("sse2");
        let sse42 = std::is_x86_feature_detected!("sse4.2");
        let avx2 = std::is_x86_feature_detected!("avx2");
        let bmi1 = std::is_x86_feature_detected!("bmi1");
        let popcnt = std::is_x86_feature_detected!("popcnt");

        let max_level = if !simd_compiled {
            SimdLevel::Scalar
        } else if avx2 {
            SimdLevel::Avx2
        } else if sse42 {
            SimdLevel::Sse42
        } else if sse2 {
            SimdLevel::Sse2
        } else {
            SimdLevel::Scalar
        };

        HardwareCapabilities {
            arch: "x86_64",
            simd_compiled,
            inline_asm_compiled,
            sse2,
            sse42,
            avx2,
            bmi1,
            popcnt,
            neon: false,
            max_level,
        }
    }

    #[cfg(target_arch = "aarch64")]
    {
        let neon = std::arch::is_aarch64_feature_detected!("neon");
        let max_level = if simd_compiled && neon {
            SimdLevel::Neon
        } else {
            SimdLevel::Scalar
        };

        HardwareCapabilities {
            arch: "aarch64",
            simd_compiled,
            inline_asm_compiled,
            sse2: false,
            sse42: false,
            avx2: false,
            bmi1: false,
            popcnt: false,
            neon,
            max_level,
        }
    }

    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        HardwareCapabilities {
            arch: std::env::consts::ARCH,
            simd_compiled,
            inline_asm_compiled,
            sse2: false,
            sse42: false,
            avx2: false,
            bmi1: false,
            popcnt: false,
            neon: false,
            max_level: SimdLevel::Scalar,
        }
    }
}

pub fn hardware_caps() -> HardwareCapabilities {
    *HW_CAPS.get_or_init(probe_hardware)
}

fn clamp_requested_level(requested: &str, caps: HardwareCapabilities) -> SimdLevel {
    if !caps.simd_compiled {
        return SimdLevel::Scalar;
    }
    match requested.trim().to_ascii_lowercase().as_str() {
        "scalar" | "swar" | "off" | "none" | "0" => SimdLevel::Scalar,
        "sse2" => {
            if caps.sse2 {
                SimdLevel::Sse2
            } else {
                SimdLevel::Scalar
            }
        }
        "sse42" | "sse4.2" | "sse" => {
            if caps.sse42 {
                SimdLevel::Sse42
            } else if caps.sse2 {
                SimdLevel::Sse2
            } else {
                SimdLevel::Scalar
            }
        }
        "avx2" | "avx" => {
            if caps.avx2 {
                SimdLevel::Avx2
            } else if caps.sse42 {
                SimdLevel::Sse42
            } else if caps.sse2 {
                SimdLevel::Sse2
            } else {
                SimdLevel::Scalar
            }
        }
        "neon" => {
            if caps.neon {
                SimdLevel::Neon
            } else {
                SimdLevel::Scalar
            }
        }
        _ => caps.max_level,
    }
}

fn init_dispatch() -> DispatchState {
    let caps = hardware_caps();
    let env_mode = std::env::var("OBOX_SIMD_MODE").unwrap_or_else(|_| "auto".to_string());
    let level = clamp_requested_level(&env_mode, caps);

    let env_asm = std::env::var("OBOX_ASM_ACCEL").unwrap_or_else(|_| "1".to_string());
    let asm_on = caps.inline_asm_compiled
        && !matches!(env_asm.trim().to_ascii_lowercase().as_str(), "0" | "false" | "off" | "no");

    let env_rust = std::env::var("OBOX_RUST_ACCEL").unwrap_or_else(|_| "1".to_string());
    let rust_on = !matches!(env_rust.trim().to_ascii_lowercase().as_str(), "0" | "false" | "off" | "no");

    DispatchState {
        active_level: AtomicU8::new(level as u8),
        asm_enabled: AtomicBool::new(asm_on),
        rust_accel_enabled: AtomicBool::new(rust_on),
    }
}

#[inline(always)]
fn dispatch_state() -> &'static DispatchState {
    DISPATCH.get_or_init(init_dispatch)
}

#[inline(always)]
pub fn active_simd_level() -> SimdLevel {
    SimdLevel::from_u8(dispatch_state().active_level.load(Ordering::Relaxed))
}

#[inline(always)]
pub fn is_asm_enabled() -> bool {
    dispatch_state().asm_enabled.load(Ordering::Relaxed)
}

#[inline(always)]
pub fn is_rust_accel_enabled() -> bool {
    dispatch_state().rust_accel_enabled.load(Ordering::Relaxed)
}

/// Safely switches SIMD mode at runtime (never exceeds actual CPU hardware caps).
pub fn set_simd_mode(mode: &str) -> SimdLevel {
    let caps = hardware_caps();
    let clamped = clamp_requested_level(mode, caps);
    dispatch_state()
        .active_level
        .store(clamped as u8, Ordering::Relaxed);
    clamped
}

/// Safely toggles inline assembly kernels at runtime.
pub fn set_asm_enabled(enabled: bool) -> bool {
    let caps = hardware_caps();
    let effective = enabled && caps.inline_asm_compiled;
    dispatch_state()
        .asm_enabled
        .store(effective, Ordering::Relaxed);
    effective
}

/// Software L1 cache prefetch hint for large streaming buffers.
#[inline(always)]
pub fn prefetch_l1(ptr: *const u8) {
    #[cfg(all(feature = "simd", target_arch = "x86_64"))]
    unsafe {
        std::arch::x86_64::_mm_prefetch::<{ std::arch::x86_64::_MM_HINT_T0 }>(ptr as *const i8);
    }
    #[cfg(all(feature = "inline-asm", target_arch = "aarch64"))]
    unsafe {
        core::arch::asm!(
            "prfm pldl1keep, [{p}]",
            p = in(reg) ptr,
            options(readonly, nostack, preserves_flags)
        );
    }
    #[cfg(not(any(
        all(feature = "simd", target_arch = "x86_64"),
        all(feature = "inline-asm", target_arch = "aarch64")
    )))]
    {
        let _ = ptr;
    }
}
