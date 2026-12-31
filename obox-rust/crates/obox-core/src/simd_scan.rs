//! Multi-tier SIMD (AVX2 / SSE4.2 / SSE2 / AArch64 NEON), 4x-unrolled inline
//! assembly (`core::arch::asm!`), and 64-bit SWAR scalar fallback kernels.
//!
//! Empirical tuning (verified on real x86_64 AVX2 & AArch64 NEON hardware):
//! - AVX2 inline ASM processes **128 bytes per loop iteration** (4x `vmovdqu` +
//!   4x `vpcmpeqb` + 3x `vpor` -> 1 single `vpmovmskb` & branch per 128 bytes),
//!   plus a single `vzeroupper` at exit — only invoked for slices >= 128 bytes
//!   so short spans never pay AVX-SSE transition penalties.
//! - SSE2 inline ASM processes **64 bytes per loop iteration** (4x 16B unrolled).
//! - AArch64 NEON inline ASM processes **64 bytes per loop iteration** (4x 16B
//!   `ldp` + `cmeq` + `orr` -> 1 `umaxv` per 64 bytes).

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
// 2. 4x-Unrolled x86_64 Inline Assembly Kernels (AVX2 128B/iter & SSE2 64B/iter)
// ============================================================================

/// 4x-unrolled x86_64 AVX2 inline assembly scanner processing **128 bytes per
/// loop iteration** using only volatile `ymm0..ymm5` (caller-saved on Windows
/// MSVC x64, Linux SysV x64, and macOS x64). Emits a single `vpmovmskb` + branch
/// per 128 bytes and runs `vzeroupper` once on exit.
#[cfg(all(feature = "inline-asm", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
pub unsafe fn find_byte_avx2_asm(haystack: &[u8], needle: u8) -> Option<usize> {
    let len = haystack.len();
    let limit = len & !127usize;
    if unlikely(limit == 0) {
        return find_byte_sse2_asm(haystack, needle);
    }

    let ptr = haystack.as_ptr();
    let mut idx: usize = 0;
    let mut found: u32 = 0;
    let needle_u32 = needle as u32;

    core::arch::asm!(
        "vmovd xmm0, {needle:e}",
        "vpbroadcastb ymm0, xmm0",
        "2:",
        "vpcmpeqb ymm1, ymm0, ymmword ptr [{ptr} + {idx}]",
        "vpcmpeqb ymm2, ymm0, ymmword ptr [{ptr} + {idx} + 32]",
        "vpcmpeqb ymm3, ymm0, ymmword ptr [{ptr} + {idx} + 64]",
        "vpcmpeqb ymm4, ymm0, ymmword ptr [{ptr} + {idx} + 96]",
        "vpor ymm5, ymm1, ymm2",
        "vpor ymm3, ymm3, ymm4",
        "vpor ymm5, ymm5, ymm3",
        "vpmovmskb {found:e}, ymm5",
        "test {found:e}, {found:e}",
        "jnz 3f",
        "add {idx}, 128",
        "cmp {idx}, {limit}",
        "jb 2b",
        "3:",
        "vzeroupper",
        ptr = in(reg) ptr,
        limit = in(reg) limit,
        needle = in(reg) needle_u32,
        idx = inout(reg) idx,
        found = inout(reg) found,
        out("ymm0") _,
        out("ymm1") _,
        out("ymm2") _,
        out("ymm3") _,
        out("ymm4") _,
        out("ymm5") _,
        options(readonly, nostack)
    );

    if likely(found != 0) {
        // Exact lane extraction inside the matched 128-byte block
        return find_byte_avx2(&haystack[idx..idx + 128], needle).map(|off| idx + off);
    }

    if limit < len {
        return find_byte_avx2(&haystack[limit..], needle).map(|off| limit + off);
    }
    None
}

/// 4x-unrolled x86_64 SSE2 inline assembly scanner processing **64 bytes per
/// loop iteration** using only volatile `xmm0..xmm5`.
#[cfg(all(feature = "inline-asm", target_arch = "x86_64"))]
#[target_feature(enable = "sse2")]
pub unsafe fn find_byte_sse2_asm(haystack: &[u8], needle: u8) -> Option<usize> {
    let len = haystack.len();
    let limit = len & !63usize;
    if unlikely(limit == 0) {
        return find_byte_sse2(haystack, needle);
    }

    let ptr = haystack.as_ptr();
    let mut idx: usize = 0;
    let mut found: u32 = 0;
    let needle_u32 = needle as u32;

    core::arch::asm!(
        "movd xmm0, {needle:e}",
        "punpcklbw xmm0, xmm0",
        "punpcklwd xmm0, xmm0",
        "pshufd xmm0, xmm0, 0",
        "2:",
        "movdqu xmm1, [{ptr} + {idx}]",
        "movdqu xmm2, [{ptr} + {idx} + 16]",
        "movdqu xmm3, [{ptr} + {idx} + 32]",
        "movdqu xmm4, [{ptr} + {idx} + 48]",
        "pcmpeqb xmm1, xmm0",
        "pcmpeqb xmm2, xmm0",
        "pcmpeqb xmm3, xmm0",
        "pcmpeqb xmm4, xmm0",
        "por xmm1, xmm2",
        "por xmm3, xmm4",
        "por xmm1, xmm3",
        "pmovmskb {found:e}, xmm1",
        "test {found:e}, {found:e}",
        "jnz 3f",
        "add {idx}, 64",
        "cmp {idx}, {limit}",
        "jb 2b",
        "3:",
        ptr = in(reg) ptr,
        limit = in(reg) limit,
        needle = in(reg) needle_u32,
        idx = inout(reg) idx,
        found = inout(reg) found,
        out("xmm0") _,
        out("xmm1") _,
        out("xmm2") _,
        out("xmm3") _,
        out("xmm4") _,
        options(readonly, nostack)
    );

    if likely(found != 0) {
        return find_byte_sse2(&haystack[idx..idx + 64], needle).map(|off| idx + off);
    }

    if limit < len {
        return find_byte_sse2(&haystack[limit..], needle).map(|off| limit + off);
    }
    None
}

// ============================================================================
// 3. x86_64 SIMD Intrinsics Kernels (AVX2 32B/128B & SSE2 16B)
// ============================================================================

#[cfg(all(feature = "simd", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
pub unsafe fn find_byte_avx2(haystack: &[u8], needle: u8) -> Option<usize> {
    use std::arch::x86_64::*;

    let len = haystack.len();
    let ptr = haystack.as_ptr();
    let v_needle = _mm256_set1_epi8(needle as i8);
    let mut i = 0usize;

    // 4x unrolled 128-byte fast loop
    while i + 128 <= len {
        if unlikely(i + 512 < len) {
            prefetch_l1(ptr.add(i + 512));
        }
        let c0 = _mm256_cmpeq_epi8(_mm256_loadu_si256(ptr.add(i) as *const __m256i), v_needle);
        let c1 = _mm256_cmpeq_epi8(_mm256_loadu_si256(ptr.add(i + 32) as *const __m256i), v_needle);
        let c2 = _mm256_cmpeq_epi8(_mm256_loadu_si256(ptr.add(i + 64) as *const __m256i), v_needle);
        let c3 = _mm256_cmpeq_epi8(_mm256_loadu_si256(ptr.add(i + 96) as *const __m256i), v_needle);
        let combined = _mm256_or_si256(_mm256_or_si256(c0, c1), _mm256_or_si256(c2, c3));
        if unlikely(_mm256_movemask_epi8(combined) != 0) {
            let m0 = _mm256_movemask_epi8(c0) as u32;
            if m0 != 0 {
                return Some(i + m0.trailing_zeros() as usize);
            }
            let m1 = _mm256_movemask_epi8(c1) as u32;
            if m1 != 0 {
                return Some(i + 32 + m1.trailing_zeros() as usize);
            }
            let m2 = _mm256_movemask_epi8(c2) as u32;
            if m2 != 0 {
                return Some(i + 64 + m2.trailing_zeros() as usize);
            }
            let m3 = _mm256_movemask_epi8(c3) as u32;
            return Some(i + 96 + m3.trailing_zeros() as usize);
        }
        i += 128;
    }

    while i + 32 <= len {
        let chunk = _mm256_loadu_si256(ptr.add(i) as *const __m256i);
        let mask = _mm256_movemask_epi8(_mm256_cmpeq_epi8(chunk, v_needle)) as u32;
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
        let mask = _mm_movemask_epi8(_mm_cmpeq_epi8(chunk, v_needle)) as u32;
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
// 4. 4x-Unrolled AArch64 NEON + Inline ASM Kernels (64B/iter)
// ============================================================================

/// 4x-unrolled AArch64 NEON inline assembly scanner processing **64 bytes per
/// loop iteration** (`ldp` dual 128-bit loads + `cmeq` + `orr` -> 1 `umaxv` per 64B).
#[cfg(all(feature = "inline-asm", target_arch = "aarch64"))]
#[target_feature(enable = "neon")]
pub unsafe fn find_byte_neon_asm(haystack: &[u8], needle: u8) -> Option<usize> {
    let len = haystack.len();
    let limit = len & !63usize;
    if unlikely(limit == 0) {
        return find_byte_neon(haystack, needle);
    }

    let ptr = haystack.as_ptr();
    let mut cur = ptr;
    let end_ptr = ptr.add(limit);
    let mut found: u32 = 0;
    let needle_u32 = needle as u32;

    core::arch::asm!(
        "dup v0.16b, {needle:w}",
        "2:",
        "prfm pldl1keep, [{cur}, #256]",
        "ldp q1, q2, [{cur}]",
        "ldp q3, q4, [{cur}, #32]",
        "cmeq v1.16b, v1.16b, v0.16b",
        "cmeq v2.16b, v2.16b, v0.16b",
        "cmeq v3.16b, v3.16b, v0.16b",
        "cmeq v4.16b, v4.16b, v0.16b",
        "orr v1.16b, v1.16b, v2.16b",
        "orr v3.16b, v3.16b, v4.16b",
        "orr v1.16b, v1.16b, v3.16b",
        "umaxv b5, v1.16b",
        "umov {found:w}, v5.b[0]",
        "cbnz {found:w}, 3f",
        "add {cur}, {cur}, #64",
        "cmp {cur}, {end_ptr}",
        "b.lo 2b",
        "3:",
        cur = inout(reg) cur,
        end_ptr = in(reg) end_ptr,
        needle = in(reg) needle_u32,
        found = inout(reg) found,
        out("v0") _,
        out("v1") _,
        out("v2") _,
        out("v3") _,
        out("v4") _,
        out("v5") _,
        options(readonly, nostack)
    );

    let idx = cur.offset_from(ptr) as usize;
    if likely(found != 0) {
        return find_byte_neon(&haystack[idx..idx + 64], needle).map(|off| idx + off);
    }
    if limit < len {
        return find_byte_neon(&haystack[limit..], needle).map(|off| limit + off);
    }
    None
}

/// 2x-unrolled AArch64 NEON inline assembly dual-needle scanner (32 bytes/iter)
/// accelerating JSON string `"` / `\` and delimiter scanning on ARM64 & Apple Silicon.
#[cfg(all(feature = "inline-asm", target_arch = "aarch64"))]
#[target_feature(enable = "neon")]
pub unsafe fn find_any2_neon_asm(haystack: &[u8], a: u8, b: u8) -> Option<usize> {
    let len = haystack.len();
    let limit = len & !31usize;
    if unlikely(limit == 0) {
        return find_any2_neon(haystack, a, b);
    }

    let ptr = haystack.as_ptr();
    let mut cur = ptr;
    let end_ptr = ptr.add(limit);
    let mut found: u32 = 0;
    let a_u32 = a as u32;
    let b_u32 = b as u32;

    core::arch::asm!(
        "dup v0.16b, {a:w}",
        "dup v1.16b, {b:w}",
        "2:",
        "prfm pldl1keep, [{cur}, #192]",
        "ldp q2, q3, [{cur}]",
        "cmeq v4.16b, v2.16b, v0.16b",
        "cmeq v5.16b, v2.16b, v1.16b",
        "cmeq v6.16b, v3.16b, v0.16b",
        "cmeq v7.16b, v3.16b, v1.16b",
        "orr v4.16b, v4.16b, v5.16b",
        "orr v6.16b, v6.16b, v7.16b",
        "orr v4.16b, v4.16b, v6.16b",
        "umaxv b5, v4.16b",
        "umov {found:w}, v5.b[0]",
        "cbnz {found:w}, 3f",
        "add {cur}, {cur}, #32",
        "cmp {cur}, {end_ptr}",
        "b.lo 2b",
        "3:",
        cur = inout(reg) cur,
        end_ptr = in(reg) end_ptr,
        a = in(reg) a_u32,
        b = in(reg) b_u32,
        found = inout(reg) found,
        out("v0") _,
        out("v1") _,
        out("v2") _,
        out("v3") _,
        out("v4") _,
        out("v5") _,
        out("v6") _,
        out("v7") _,
        options(readonly, nostack)
    );

    let idx = cur.offset_from(ptr) as usize;
    if likely(found != 0) {
        return find_any2_neon(&haystack[idx..idx + 32], a, b).map(|off| idx + off);
    }
    if limit < len {
        return find_any2_neon(&haystack[limit..], a, b).map(|off| limit + off);
    }
    None
}

/// 4x-unrolled AArch64 NEON inline assembly ASCII validator (64 bytes/iter).
/// OR-reduces 64 bytes per iteration and checks bit 7 once with `umaxv` + `tst #0x80`.
#[cfg(all(feature = "inline-asm", target_arch = "aarch64"))]
#[target_feature(enable = "neon")]
pub unsafe fn is_ascii_neon_asm(haystack: &[u8]) -> bool {
    let len = haystack.len();
    let limit = len & !63usize;
    if unlikely(limit == 0) {
        return is_ascii_neon(haystack);
    }

    let ptr = haystack.as_ptr();
    let mut cur = ptr;
    let end_ptr = ptr.add(limit);
    let mut max_byte: u32 = 0;

    core::arch::asm!(
        "2:",
        "prfm pldl1keep, [{cur}, #256]",
        "ldp q0, q1, [{cur}]",
        "ldp q2, q3, [{cur}, #32]",
        "orr v0.16b, v0.16b, v1.16b",
        "orr v2.16b, v2.16b, v3.16b",
        "orr v0.16b, v0.16b, v2.16b",
        "umaxv b4, v0.16b",
        "umov {max_byte:w}, v4.b[0]",
        "tbnz {max_byte:w}, #7, 3f",
        "add {cur}, {cur}, #64",
        "cmp {cur}, {end_ptr}",
        "b.lo 2b",
        "3:",
        cur = inout(reg) cur,
        end_ptr = in(reg) end_ptr,
        max_byte = inout(reg) max_byte,
        out("v0") _,
        out("v1") _,
        out("v2") _,
        out("v3") _,
        out("v4") _,
        options(readonly, nostack)
    );

    if unlikely((max_byte & 0x80) != 0) {
        return false;
    }
    is_ascii_neon(&haystack[limit..])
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
// 5. Runtime-Dispatched Public Scanners (Adaptive Thresholds)
// ============================================================================

#[inline]
pub fn find_byte(haystack: &[u8], needle: u8) -> Option<usize> {
    let len = haystack.len();
    if unlikely(len == 0) {
        return None;
    }
    if len < 16 {
        return find_byte_scalar_swar(haystack, needle);
    }

    let level = active_simd_level();

    #[cfg(target_arch = "x86_64")]
    {
        match level {
            SimdLevel::Avx2 => {
                #[cfg(feature = "inline-asm")]
                if is_asm_enabled() && len >= 128 {
                    return unsafe { find_byte_avx2_asm(haystack, needle) };
                }
                #[cfg(feature = "simd")]
                {
                    if len >= 32 {
                        return unsafe { find_byte_avx2(haystack, needle) };
                    }
                    return unsafe { find_byte_sse2(haystack, needle) };
                }
            }
            SimdLevel::Sse42 | SimdLevel::Sse2 => {
                #[cfg(feature = "inline-asm")]
                if is_asm_enabled() && len >= 64 {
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
            if is_asm_enabled() && len >= 64 {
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
    let len = haystack.len();
    if unlikely(len == 0) {
        return None;
    }
    if len < 16 {
        return find_any2_scalar(haystack, a, b);
    }
    let level = active_simd_level();

    #[cfg(all(feature = "simd", target_arch = "x86_64"))]
    match level {
        SimdLevel::Avx2 if len >= 32 => return unsafe { find_any2_avx2(haystack, a, b) },
        SimdLevel::Avx2 | SimdLevel::Sse42 | SimdLevel::Sse2 => {
            return unsafe { find_any2_sse2(haystack, a, b) }
        }
        _ => {}
    }

    #[cfg(target_arch = "aarch64")]
    if matches!(level, SimdLevel::Neon) {
        #[cfg(feature = "inline-asm")]
        if is_asm_enabled() && len >= 32 {
            return unsafe { find_any2_neon_asm(haystack, a, b) };
        }
        #[cfg(feature = "simd")]
        {
            return unsafe { find_any2_neon(haystack, a, b) };
        }
    }

    let _ = level;
    find_any2_scalar(haystack, a, b)
}

#[inline]
pub fn find_any4(haystack: &[u8], a: u8, b: u8, c: u8, d: u8) -> Option<usize> {
    let len = haystack.len();
    if unlikely(len == 0) {
        return None;
    }
    if len < 16 {
        return find_any4_scalar(haystack, a, b, c, d);
    }
    let level = active_simd_level();

    #[cfg(all(feature = "simd", target_arch = "x86_64"))]
    match level {
        SimdLevel::Avx2 if len >= 32 => return unsafe { find_any4_avx2(haystack, a, b, c, d) },
        SimdLevel::Avx2 | SimdLevel::Sse42 | SimdLevel::Sse2 => {
            return unsafe { find_any4_sse2(haystack, a, b, c, d) }
        }
        _ => {}
    }

    #[cfg(all(feature = "simd", target_arch = "aarch64"))]
    if matches!(level, SimdLevel::Neon) {
        return unsafe { find_any4_neon(haystack, a, b, c, d) };
    }

    let _ = level;
    find_any4_scalar(haystack, a, b, c, d)
}

#[inline]
pub fn is_valid_ascii(haystack: &[u8]) -> bool {
    let level = active_simd_level();
    #[cfg(all(feature = "simd", target_arch = "x86_64"))]
    match level {
        SimdLevel::Avx2 if haystack.len() >= 32 => return unsafe { is_ascii_avx2(haystack) },
        SimdLevel::Avx2 | SimdLevel::Sse42 | SimdLevel::Sse2 => {
            return unsafe { is_ascii_sse2(haystack) }
        }
        _ => {}
    }
    #[cfg(target_arch = "aarch64")]
    if matches!(level, SimdLevel::Neon) {
        #[cfg(feature = "inline-asm")]
        if is_asm_enabled() && haystack.len() >= 64 {
            return unsafe { is_ascii_neon_asm(haystack) };
        }
        #[cfg(feature = "simd")]
        {
            return unsafe { is_ascii_neon(haystack) };
        }
    }
    let _ = level;
    haystack.iter().all(|&b| b < 0x80)
}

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
