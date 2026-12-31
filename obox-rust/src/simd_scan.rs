//! Multi-tier SIMD (AVX2 / SSE4.2 / SSE2 / AArch64 NEON), inline assembly
//! (`core::arch::asm!`), and 64-bit SWAR scalar fallback kernels for Electron &
//! obox hot-path scanning (HTML tags, `.asar` paths, window features, JSON/HTTP).

use crate::cpu::{active_simd_level, is_asm_enabled, likely, prefetch_l1, unlikely, SimdLevel};

// ============================================================================
// 1. Universal 64-bit SWAR (SIMD Within A Register) scalar fallback
// ============================================================================

const LO_U64: u64 = 0x0101_0101_0101_0101;
const HI_U64: u64 = 0x8080_8080_8080_8080;

#[inline(always)]
const fn splat_u64(b: u8) -> u64 {
    (b as u64).wrapping_mul(LO_U64)
}

#[inline(always)]
const fn has_zero_byte_u64(x: u64) -> u64 {
    x.wrapping_sub(LO_U64) & !x & HI_U64
}

#[inline]
pub fn find_byte_scalar_swar(haystack: &[u8], needle: u8) -> Option<usize> {
    let len = haystack.len();
    let ptr = haystack.as_ptr();
    let mut i = 0usize;

    if likely(len >= 8) {
        let mask_needle = splat_u64(needle);
        let limit = len - 7;
        while i < limit {
            // SAFETY: i + 8 <= len; unaligned read is valid on all targets.
            let word = unsafe { (ptr.add(i) as *const u64).read_unaligned() };
            let eq = has_zero_byte_u64(word ^ mask_needle);
            if unlikely(eq != 0) {
                #[cfg(target_endian = "little")]
                let offset = (eq.trailing_zeros() >> 3) as usize;
                #[cfg(target_endian = "big")]
                let offset = (eq.leading_zeros() >> 3) as usize;
                return Some(i + offset);
            }
            i += 8;
        }
    }

    while i < len {
        // SAFETY: i < len
        if unlikely(unsafe { *ptr.add(i) } == needle) {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[inline]
pub fn find_any2_scalar(haystack: &[u8], a: u8, b: u8) -> Option<usize> {
    let len = haystack.len();
    let ptr = haystack.as_ptr();
    let mut i = 0usize;

    if likely(len >= 8) {
        let ma = splat_u64(a);
        let mb = splat_u64(b);
        let limit = len - 7;
        while i < limit {
            let word = unsafe { (ptr.add(i) as *const u64).read_unaligned() };
            let eq = has_zero_byte_u64(word ^ ma) | has_zero_byte_u64(word ^ mb);
            if unlikely(eq != 0) {
                #[cfg(target_endian = "little")]
                let offset = (eq.trailing_zeros() >> 3) as usize;
                #[cfg(target_endian = "big")]
                let offset = (eq.leading_zeros() >> 3) as usize;
                return Some(i + offset);
            }
            i += 8;
        }
    }

    while i < len {
        let c = unsafe { *ptr.add(i) };
        if unlikely(c == a || c == b) {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[inline]
pub fn find_any4_scalar(haystack: &[u8], a: u8, b: u8, c: u8, d: u8) -> Option<usize> {
    let len = haystack.len();
    let ptr = haystack.as_ptr();
    let mut i = 0usize;

    if likely(len >= 8) {
        let ma = splat_u64(a);
        let mb = splat_u64(b);
        let mc = splat_u64(c);
        let md = splat_u64(d);
        let limit = len - 7;
        while i < limit {
            let word = unsafe { (ptr.add(i) as *const u64).read_unaligned() };
            let eq = has_zero_byte_u64(word ^ ma)
                | has_zero_byte_u64(word ^ mb)
                | has_zero_byte_u64(word ^ mc)
                | has_zero_byte_u64(word ^ md);
            if unlikely(eq != 0) {
                #[cfg(target_endian = "little")]
                let offset = (eq.trailing_zeros() >> 3) as usize;
                #[cfg(target_endian = "big")]
                let offset = (eq.leading_zeros() >> 3) as usize;
                return Some(i + offset);
            }
            i += 8;
        }
    }

    while i < len {
        let ch = unsafe { *ptr.add(i) };
        if unlikely(ch == a || ch == b || ch == c || ch == d) {
            return Some(i);
        }
        i += 1;
    }
    None
}

// ============================================================================
// 2. x86_64 Inline Assembly Kernels (AVX2 32B/iter & SSE2 16B/iter)
// ============================================================================

/// Pure x86_64 AVX2 inline assembly 32-byte/iteration byte scanner.
/// Uses caller-saved `ymm0`/`ymm1` (safe across Windows MSVC, Linux SysV, macOS)
/// and executes `vzeroupper` before returning to prevent AVX-SSE transition stalls.
#[cfg(all(feature = "inline-asm", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
pub unsafe fn find_byte_avx2_asm(haystack: &[u8], needle: u8) -> Option<usize> {
    let len = haystack.len();
    let limit = len & !31usize;
    if unlikely(limit == 0) {
        return find_byte_scalar_swar(haystack, needle);
    }

    let ptr = haystack.as_ptr();
    let mut idx: usize = 0;
    let mut mask: u32 = 0;
    let needle_u32 = needle as u32;

    core::arch::asm!(
        "vmovd xmm0, {needle:e}",
        "vpbroadcastb ymm0, xmm0",
        "2:",
        "vmovdqu ymm1, [{ptr} + {idx}]",
        "vpcmpeqb ymm1, ymm1, ymm0",
        "vpmovmskb {mask:e}, ymm1",
        "test {mask:e}, {mask:e}",
        "jnz 3f",
        "add {idx}, 32",
        "cmp {idx}, {limit}",
        "jb 2b",
        "3:",
        "vzeroupper",
        ptr = in(reg) ptr,
        limit = in(reg) limit,
        needle = in(reg) needle_u32,
        idx = inout(reg) idx,
        mask = inout(reg) mask,
        out("ymm0") _,
        out("ymm1") _,
        options(readonly, nostack)
    );

    if likely(mask != 0) {
        return Some(idx + (mask.trailing_zeros() as usize));
    }

    find_byte_scalar_swar(&haystack[limit..], needle).map(|off| limit + off)
}

/// Pure x86_64 SSE2 inline assembly 16-byte/iteration byte scanner.
#[cfg(all(feature = "inline-asm", target_arch = "x86_64"))]
#[target_feature(enable = "sse2")]
pub unsafe fn find_byte_sse2_asm(haystack: &[u8], needle: u8) -> Option<usize> {
    let len = haystack.len();
    let limit = len & !15usize;
    if unlikely(limit == 0) {
        return find_byte_scalar_swar(haystack, needle);
    }

    let ptr = haystack.as_ptr();
    let mut idx: usize = 0;
    let mut mask: u32 = 0;
    let needle_u32 = needle as u32;

    core::arch::asm!(
        "movd xmm0, {needle:e}",
        "punpcklbw xmm0, xmm0",
        "punpcklwd xmm0, xmm0",
        "pshufd xmm0, xmm0, 0",
        "2:",
        "movdqu xmm1, [{ptr} + {idx}]",
        "pcmpeqb xmm1, xmm0",
        "pmovmskb {mask:e}, xmm1",
        "test {mask:e}, {mask:e}",
        "jnz 3f",
        "add {idx}, 16",
        "cmp {idx}, {limit}",
        "jb 2b",
        "3:",
        ptr = in(reg) ptr,
        limit = in(reg) limit,
        needle = in(reg) needle_u32,
        idx = inout(reg) idx,
        mask = inout(reg) mask,
        out("xmm0") _,
        out("xmm1") _,
        options(readonly, nostack)
    );

    if likely(mask != 0) {
        return Some(idx + (mask.trailing_zeros() as usize));
    }

    find_byte_scalar_swar(&haystack[limit..], needle).map(|off| limit + off)
}

// ============================================================================
// 3. x86_64 SIMD Intrinsics Kernels (AVX2 32B/iter & SSE2 16B/iter)
// ============================================================================

#[cfg(all(feature = "simd", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
pub unsafe fn find_byte_avx2(haystack: &[u8], needle: u8) -> Option<usize> {
    use std::arch::x86_64::*;

    let len = haystack.len();
    let ptr = haystack.as_ptr();
    let v_needle = _mm256_set1_epi8(needle as i8);
    let mut i = 0usize;

    while i + 32 <= len {
        if unlikely(i + 256 < len) {
            prefetch_l1(ptr.add(i + 256));
        }
        let chunk = _mm256_loadu_si256(ptr.add(i) as *const __m256i);
        let eq = _mm256_cmpeq_epi8(chunk, v_needle);
        let mask = _mm256_movemask_epi8(eq) as u32;
        if unlikely(mask != 0) {
            return Some(i + mask.trailing_zeros() as usize);
        }
        i += 32;
    }
    find_byte_scalar_swar(&haystack[i..], needle).map(|off| i + off)
}

#[cfg(all(feature = "simd", target_arch = "x86_64"))]
#[target_feature(enable = "sse2")]
pub unsafe fn find_byte_sse2(haystack: &[u8], needle: u8) -> Option<usize> {
    use std::arch::x86_64::*;

    let len = haystack.len();
    let ptr = haystack.as_ptr();
    let v_needle = _mm_set1_epi8(needle as i8);
    let mut i = 0usize;

    while i + 16 <= len {
        let chunk = _mm_loadu_si128(ptr.add(i) as *const __m128i);
        let eq = _mm_cmpeq_epi8(chunk, v_needle);
        let mask = _mm_movemask_epi8(eq) as u32;
        if unlikely(mask != 0) {
            return Some(i + mask.trailing_zeros() as usize);
        }
        i += 16;
    }
    find_byte_scalar_swar(&haystack[i..], needle).map(|off| i + off)
}

#[cfg(all(feature = "simd", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
pub unsafe fn find_any2_avx2(haystack: &[u8], a: u8, b: u8) -> Option<usize> {
    use std::arch::x86_64::*;

    let len = haystack.len();
    let ptr = haystack.as_ptr();
    let va = _mm256_set1_epi8(a as i8);
    let vb = _mm256_set1_epi8(b as i8);
    let mut i = 0usize;

    while i + 32 <= len {
        let chunk = _mm256_loadu_si256(ptr.add(i) as *const __m256i);
        let eq = _mm256_or_si256(_mm256_cmpeq_epi8(chunk, va), _mm256_cmpeq_epi8(chunk, vb));
        let mask = _mm256_movemask_epi8(eq) as u32;
        if unlikely(mask != 0) {
            return Some(i + mask.trailing_zeros() as usize);
        }
        i += 32;
    }
    find_any2_scalar(&haystack[i..], a, b).map(|off| i + off)
}

#[cfg(all(feature = "simd", target_arch = "x86_64"))]
#[target_feature(enable = "sse2")]
pub unsafe fn find_any2_sse2(haystack: &[u8], a: u8, b: u8) -> Option<usize> {
    use std::arch::x86_64::*;

    let len = haystack.len();
    let ptr = haystack.as_ptr();
    let va = _mm_set1_epi8(a as i8);
    let vb = _mm_set1_epi8(b as i8);
    let mut i = 0usize;

    while i + 16 <= len {
        let chunk = _mm_loadu_si128(ptr.add(i) as *const __m128i);
        let eq = _mm_or_si128(_mm_cmpeq_epi8(chunk, va), _mm_cmpeq_epi8(chunk, vb));
        let mask = _mm_movemask_epi8(eq) as u32;
        if unlikely(mask != 0) {
            return Some(i + mask.trailing_zeros() as usize);
        }
        i += 16;
    }
    find_any2_scalar(&haystack[i..], a, b).map(|off| i + off)
}

#[cfg(all(feature = "simd", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
pub unsafe fn find_any4_avx2(haystack: &[u8], a: u8, b: u8, c: u8, d: u8) -> Option<usize> {
    use std::arch::x86_64::*;

    let len = haystack.len();
    let ptr = haystack.as_ptr();
    let va = _mm256_set1_epi8(a as i8);
    let vb = _mm256_set1_epi8(b as i8);
    let vc = _mm256_set1_epi8(c as i8);
    let vd = _mm256_set1_epi8(d as i8);
    let mut i = 0usize;

    while i + 32 <= len {
        let chunk = _mm256_loadu_si256(ptr.add(i) as *const __m256i);
        let m1 = _mm256_or_si256(_mm256_cmpeq_epi8(chunk, va), _mm256_cmpeq_epi8(chunk, vb));
        let m2 = _mm256_or_si256(_mm256_cmpeq_epi8(chunk, vc), _mm256_cmpeq_epi8(chunk, vd));
        let mask = _mm256_movemask_epi8(_mm256_or_si256(m1, m2)) as u32;
        if unlikely(mask != 0) {
            return Some(i + mask.trailing_zeros() as usize);
        }
        i += 32;
    }
    find_any4_scalar(&haystack[i..], a, b, c, d).map(|off| i + off)
}

#[cfg(all(feature = "simd", target_arch = "x86_64"))]
#[target_feature(enable = "sse2")]
pub unsafe fn find_any4_sse2(haystack: &[u8], a: u8, b: u8, c: u8, d: u8) -> Option<usize> {
    use std::arch::x86_64::*;

    let len = haystack.len();
    let ptr = haystack.as_ptr();
    let va = _mm_set1_epi8(a as i8);
    let vb = _mm_set1_epi8(b as i8);
    let vc = _mm_set1_epi8(c as i8);
    let vd = _mm_set1_epi8(d as i8);
    let mut i = 0usize;

    while i + 16 <= len {
        let chunk = _mm_loadu_si128(ptr.add(i) as *const __m128i);
        let m1 = _mm_or_si128(_mm_cmpeq_epi8(chunk, va), _mm_cmpeq_epi8(chunk, vb));
        let m2 = _mm_or_si128(_mm_cmpeq_epi8(chunk, vc), _mm_cmpeq_epi8(chunk, vd));
        let mask = _mm_movemask_epi8(_mm_or_si128(m1, m2)) as u32;
        if unlikely(mask != 0) {
            return Some(i + mask.trailing_zeros() as usize);
        }
        i += 16;
    }
    find_any4_scalar(&haystack[i..], a, b, c, d).map(|off| i + off)
}

#[cfg(all(feature = "simd", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn is_ascii_avx2(haystack: &[u8]) -> bool {
    use std::arch::x86_64::*;

    let len = haystack.len();
    let ptr = haystack.as_ptr();
    let mut i = 0usize;
    while i + 32 <= len {
        let chunk = _mm256_loadu_si256(ptr.add(i) as *const __m256i);
        if unlikely(_mm256_movemask_epi8(chunk) != 0) {
            return false;
        }
        i += 32;
    }
    haystack[i..].iter().all(|&b| b < 0x80)
}

#[cfg(all(feature = "simd", target_arch = "x86_64"))]
#[target_feature(enable = "sse2")]
unsafe fn is_ascii_sse2(haystack: &[u8]) -> bool {
    use std::arch::x86_64::*;

    let len = haystack.len();
    let ptr = haystack.as_ptr();
    let mut i = 0usize;
    while i + 16 <= len {
        let chunk = _mm_loadu_si128(ptr.add(i) as *const __m128i);
        if unlikely(_mm_movemask_epi8(chunk) != 0) {
            return false;
        }
        i += 16;
    }
    haystack[i..].iter().all(|&b| b < 0x80)
}

// ============================================================================
// 4. AArch64 NEON + Inline ASM Kernels (Apple Silicon, Linux ARM64, Win ARM64)
// ============================================================================

/// AArch64 NEON inline assembly 16-byte/iteration loop using `umaxv` + `umov`
/// (portable across macOS arm64, Linux aarch64, and Windows ARM64 LLVM).
#[cfg(all(feature = "inline-asm", target_arch = "aarch64"))]
#[target_feature(enable = "neon")]
pub unsafe fn find_byte_neon_asm(haystack: &[u8], needle: u8) -> Option<usize> {
    let len = haystack.len();
    let limit = len & !15usize;
    if unlikely(limit == 0) {
        return find_byte_scalar_swar(haystack, needle);
    }

    let ptr = haystack.as_ptr();
    let mut idx: usize = 0;
    let mut found: u32 = 0;
    let needle_u32 = needle as u32;

    core::arch::asm!(
        "dup v0.16b, {needle:w}",
        "2:",
        "ldr q1, [{ptr}, {idx}]",
        "cmeq v1.16b, v1.16b, v0.16b",
        "umaxv b2, v1.16b",
        "umov {found:w}, v2.b[0]",
        "cbnz {found:w}, 3f",
        "add {idx}, {idx}, #16",
        "cmp {idx}, {limit}",
        "b.lo 2b",
        "3:",
        ptr = in(reg) ptr,
        limit = in(reg) limit,
        needle = in(reg) needle_u32,
        idx = inout(reg) idx,
        found = inout(reg) found,
        out("v0") _,
        out("v1") _,
        out("v2") _,
        options(readonly, nostack)
    );

    if likely(found != 0) {
        // Locate exact byte within the matched 16-byte lane.
        let end = (idx + 16).min(len);
        for j in idx..end {
            if *ptr.add(j) == needle {
                return Some(j);
            }
        }
    }
    find_byte_scalar_swar(&haystack[limit..], needle).map(|off| limit + off)
}

#[cfg(all(feature = "simd", target_arch = "aarch64"))]
#[target_feature(enable = "neon")]
pub unsafe fn find_byte_neon(haystack: &[u8], needle: u8) -> Option<usize> {
    use std::arch::aarch64::*;

    let len = haystack.len();
    let ptr = haystack.as_ptr();
    let v_needle = vdupq_n_u8(needle);
    let mut i = 0usize;

    while i + 16 <= len {
        if unlikely(i + 256 < len) {
            prefetch_l1(ptr.add(i + 256));
        }
        let chunk = vld1q_u8(ptr.add(i));
        let eq = vceqq_u8(chunk, v_needle);
        // Compress 16x 8-bit masks into 64-bit 4-bit-per-lane mask via `shrn`.
        let narrowed = vshrn_n_u16(vreinterpretq_u16_u8(eq), 4);
        let bits = vget_lane_u64(vreinterpret_u64_u8(narrowed), 0);
        if unlikely(bits != 0) {
            return Some(i + (bits.trailing_zeros() >> 2) as usize);
        }
        i += 16;
    }
    find_byte_scalar_swar(&haystack[i..], needle).map(|off| i + off)
}

#[cfg(all(feature = "simd", target_arch = "aarch64"))]
#[target_feature(enable = "neon")]
pub unsafe fn find_any2_neon(haystack: &[u8], a: u8, b: u8) -> Option<usize> {
    use std::arch::aarch64::*;

    let len = haystack.len();
    let ptr = haystack.as_ptr();
    let va = vdupq_n_u8(a);
    let vb = vdupq_n_u8(b);
    let mut i = 0usize;

    while i + 16 <= len {
        let chunk = vld1q_u8(ptr.add(i));
        let eq = vorrq_u8(vceqq_u8(chunk, va), vceqq_u8(chunk, vb));
        let narrowed = vshrn_n_u16(vreinterpretq_u16_u8(eq), 4);
        let bits = vget_lane_u64(vreinterpret_u64_u8(narrowed), 0);
        if unlikely(bits != 0) {
            return Some(i + (bits.trailing_zeros() >> 2) as usize);
        }
        i += 16;
    }
    find_any2_scalar(&haystack[i..], a, b).map(|off| i + off)
}

#[cfg(all(feature = "simd", target_arch = "aarch64"))]
#[target_feature(enable = "neon")]
pub unsafe fn find_any4_neon(haystack: &[u8], a: u8, b: u8, c: u8, d: u8) -> Option<usize> {
    use std::arch::aarch64::*;

    let len = haystack.len();
    let ptr = haystack.as_ptr();
    let va = vdupq_n_u8(a);
    let vb = vdupq_n_u8(b);
    let vc = vdupq_n_u8(c);
    let vd = vdupq_n_u8(d);
    let mut i = 0usize;

    while i + 16 <= len {
        let chunk = vld1q_u8(ptr.add(i));
        let m1 = vorrq_u8(vceqq_u8(chunk, va), vceqq_u8(chunk, vb));
        let m2 = vorrq_u8(vceqq_u8(chunk, vc), vceqq_u8(chunk, vd));
        let narrowed = vshrn_n_u16(vreinterpretq_u16_u8(vorrq_u8(m1, m2)), 4);
        let bits = vget_lane_u64(vreinterpret_u64_u8(narrowed), 0);
        if unlikely(bits != 0) {
            return Some(i + (bits.trailing_zeros() >> 2) as usize);
        }
        i += 16;
    }
    find_any4_scalar(&haystack[i..], a, b, c, d).map(|off| i + off)
}

#[cfg(all(feature = "simd", target_arch = "aarch64"))]
#[target_feature(enable = "neon")]
unsafe fn is_ascii_neon(haystack: &[u8]) -> bool {
    use std::arch::aarch64::*;

    let len = haystack.len();
    let ptr = haystack.as_ptr();
    let hi = vdupq_n_u8(0x80);
    let mut i = 0usize;
    while i + 16 <= len {
        let chunk = vld1q_u8(ptr.add(i));
        let masked = vandq_u8(chunk, hi);
        if unlikely(vmaxvq_u8(masked) != 0) {
            return false;
        }
        i += 16;
    }
    haystack[i..].iter().all(|&b| b < 0x80)
}

// ============================================================================
// 5. Runtime-Dispatched Public Scanners
// ============================================================================

/// Finds the first occurrence of `needle` using the fastest runtime-verified
/// SIMD / inline-assembly / SWAR kernel allowed by hardware & switches.
#[inline]
pub fn find_byte(haystack: &[u8], needle: u8) -> Option<usize> {
    if unlikely(haystack.is_empty()) {
        return None;
    }
    let level = active_simd_level();

    #[cfg(target_arch = "x86_64")]
    {
        match level {
            SimdLevel::Avx2 => {
                #[cfg(feature = "inline-asm")]
                if likely(is_asm_enabled() && haystack.len() >= 32) {
                    // SAFETY: `active_simd_level()` only returns `Avx2` after CPUID check.
                    return unsafe { find_byte_avx2_asm(haystack, needle) };
                }
                #[cfg(feature = "simd")]
                {
                    return unsafe { find_byte_avx2(haystack, needle) };
                }
            }
            SimdLevel::Sse42 | SimdLevel::Sse2 => {
                #[cfg(feature = "inline-asm")]
                if likely(is_asm_enabled() && haystack.len() >= 16) {
                    return unsafe { find_byte_sse2_asm(haystack, needle) };
                }
                #[cfg(feature = "simd")]
                {
                    return unsafe { find_byte_sse2(haystack, needle) };
                }
            }
            _ => {}
        }
    }

    #[cfg(target_arch = "aarch64")]
    {
        if matches!(level, SimdLevel::Neon) {
            #[cfg(feature = "inline-asm")]
            if likely(is_asm_enabled() && haystack.len() >= 16) {
                return unsafe { find_byte_neon_asm(haystack, needle) };
            }
            #[cfg(feature = "simd")]
            {
                return unsafe { find_byte_neon(haystack, needle) };
            }
        }
    }

    let _ = (level, is_asm_enabled());
    find_byte_scalar_swar(haystack, needle)
}

#[inline]
pub fn find_any2(haystack: &[u8], a: u8, b: u8) -> Option<usize> {
    if unlikely(haystack.is_empty()) {
        return None;
    }
    let level = active_simd_level();

    #[cfg(all(feature = "simd", target_arch = "x86_64"))]
    match level {
        SimdLevel::Avx2 => return unsafe { find_any2_avx2(haystack, a, b) },
        SimdLevel::Sse42 | SimdLevel::Sse2 => return unsafe { find_any2_sse2(haystack, a, b) },
        _ => {}
    }

    #[cfg(all(feature = "simd", target_arch = "aarch64"))]
    if matches!(level, SimdLevel::Neon) {
        return unsafe { find_any2_neon(haystack, a, b) };
    }

    let _ = level;
    find_any2_scalar(haystack, a, b)
}

#[inline]
pub fn find_any4(haystack: &[u8], a: u8, b: u8, c: u8, d: u8) -> Option<usize> {
    if unlikely(haystack.is_empty()) {
        return None;
    }
    let level = active_simd_level();

    #[cfg(all(feature = "simd", target_arch = "x86_64"))]
    match level {
        SimdLevel::Avx2 => return unsafe { find_any4_avx2(haystack, a, b, c, d) },
        SimdLevel::Sse42 | SimdLevel::Sse2 => return unsafe { find_any4_sse2(haystack, a, b, c, d) },
        _ => {}
    }

    #[cfg(all(feature = "simd", target_arch = "aarch64"))]
    if matches!(level, SimdLevel::Neon) {
        return unsafe { find_any4_neon(haystack, a, b, c, d) };
    }

    let _ = level;
    find_any4_scalar(haystack, a, b, c, d)
}

/// Fast vectorized ASCII check (useful for skipping UTF-8 slow paths in IPC/URL/header parsers).
#[inline]
pub fn is_valid_ascii(haystack: &[u8]) -> bool {
    let level = active_simd_level();
    #[cfg(all(feature = "simd", target_arch = "x86_64"))]
    match level {
        SimdLevel::Avx2 => return unsafe { is_ascii_avx2(haystack) },
        SimdLevel::Sse42 | SimdLevel::Sse2 => return unsafe { is_ascii_sse2(haystack) },
        _ => {}
    }
    #[cfg(all(feature = "simd", target_arch = "aarch64"))]
    if matches!(level, SimdLevel::Neon) {
        return unsafe { is_ascii_neon(haystack) };
    }
    let _ = level;
    haystack.iter().all(|&b| b < 0x80)
}

/// Fast SIMD-accelerated case-insensitive `.asar` substring detector.
/// Jumps directly from `.` to `.` using AVX2/SSE2/NEON/ASM (`find_byte`), then
/// performs a branchless 4-byte ASCII lower-case check.
#[inline]
pub fn find_asar_extension_ci(haystack: &[u8], start_at: usize) -> Option<usize> {
    let len = haystack.len();
    if unlikely(len < 5 || start_at + 5 > len) {
        return None;
    }
    let mut pos = start_at;
    while pos + 5 <= len {
        let rel = find_byte(&haystack[pos..len - 4], b'.')?;
        let dot = pos + rel;
        // Branchless ASCII case-fold of the 4 bytes following `.`
        let b1 = haystack[dot + 1] | 0x20;
        let b2 = haystack[dot + 2] | 0x20;
        let b3 = haystack[dot + 3] | 0x20;
        let b4 = haystack[dot + 4] | 0x20;
        if unlikely(b1 == b'a' && b2 == b's' && b3 == b'a' && b4 == b'r') {
            return Some(dot);
        }
        pos = dot + 1;
    }
    None
}

/// Fast 64-bit FNV-1a / Wyhash-inspired unaligned word-at-a-time hash for IPC channel lookup.
#[inline]
pub fn fast_hash64(data: &[u8]) -> u64 {
    const PRIME1: u64 = 0x9E37_79B1_85EB_CA87;
    const PRIME2: u64 = 0xC2B2_AE3D_27D4_EB4F;
    let mut h: u64 = 0xCBF2_9CE4_8422_2325 ^ (data.len() as u64).wrapping_mul(PRIME1);
    let mut i = 0usize;
    let ptr = data.as_ptr();

    while i + 8 <= data.len() {
        let w = unsafe { (ptr.add(i) as *const u64).read_unaligned() };
        h ^= w.wrapping_mul(PRIME2);
        h = h.rotate_left(27).wrapping_mul(PRIME1);
        i += 8;
    }
    while i < data.len() {
        h ^= (unsafe { *ptr.add(i) } as u64).wrapping_mul(PRIME2);
        h = h.rotate_left(11).wrapping_mul(PRIME1);
        i += 1;
    }
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    h ^= h >> 33;
    h
}
