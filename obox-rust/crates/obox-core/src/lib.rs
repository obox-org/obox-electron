//! obox-core v1.0.0 — Shared Rust + 4x-Unrolled AVX2/SSE2/NEON + Inline ASM
//! + Branch-Predicted core used by BOTH Electron C++ (`shell/`) via C-ABI FFI
//! and Electron JS/Node (`lib/`) via `obox-napi`.

pub mod cpu;
pub mod electron_js_replace;
pub mod ffi_c;
pub mod html_fast;
pub mod macos_opt;
pub mod mem_trim;
pub mod simd_scan;
pub mod static_guard;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Instant;

    static SIMD_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn naive_find_byte(haystack: &[u8], needle: u8) -> Option<usize> {
        haystack.iter().position(|&b| b == needle)
    }

    fn naive_find_any2(haystack: &[u8], a: u8, b: u8) -> Option<usize> {
        haystack.iter().position(|&c| c == a || c == b)
    }

    fn naive_find_any4(haystack: &[u8], a: u8, b: u8, c: u8, d: u8) -> Option<usize> {
        haystack
            .iter()
            .position(|&ch| ch == a || ch == b || ch == c || ch == d)
    }

    #[test]
    fn test_simd_and_asm_parity_across_all_lengths_and_alignments() {
        let _guard = SIMD_TEST_LOCK.lock().unwrap();
        let caps = cpu::hardware_caps();
        eprintln!(
            "[obox-core] arch={} max_simd={} active={} asm_compiled={}",
            caps.arch,
            caps.max_level.as_str(),
            cpu::active_simd_level().as_str(),
            caps.inline_asm_compiled
        );

        let modes = ["scalar", "sse2", "sse42", "avx2", "neon", "auto"];
        for asm_flag in [false, true] {
            cpu::set_asm_enabled(asm_flag);
            for mode in modes {
                cpu::set_simd_mode(mode);

                for len in [
                    0usize, 1, 2, 7, 8, 9, 15, 16, 17, 31, 32, 33, 63, 64, 65, 127, 128, 129, 255,
                    256, 257, 513,
                ] {
                    let mut buf = vec![b'x'; len + 32];
                    for align in [0usize, 1, 3, 7, 15, 31] {
                        let slice = &mut buf[align..align + len];
                        slice.fill(b'x');
                        assert_eq!(simd_scan::find_byte(slice, b'.'), None);
                        assert_eq!(simd_scan::find_any2(slice, b',', b'='), None);
                        assert_eq!(simd_scan::find_any4(slice, b'{', b'}', b'"', b':'), None);
                        assert!(simd_scan::is_valid_ascii(slice));
                        if len > 0 {
                            slice[len - 1] = 0x80;
                            assert!(!simd_scan::is_valid_ascii(slice));
                            slice[len - 1] = b'x';
                        }

                        if len > 0 {
                            for pos in [0, len / 2, len - 1] {
                                slice[pos] = b'.';
                                assert_eq!(
                                    simd_scan::find_byte(slice, b'.'),
                                    naive_find_byte(slice, b'.'),
                                    "find_byte mismatch mode={mode} asm={asm_flag} len={len} align={align} pos={pos}"
                                );
                                slice[pos] = b'=';
                                assert_eq!(
                                    simd_scan::find_any2(slice, b',', b'='),
                                    naive_find_any2(slice, b',', b'='),
                                    "find_any2 mismatch mode={mode} asm={asm_flag} len={len} align={align} pos={pos}"
                                );
                                slice[pos] = b':';
                                assert_eq!(
                                    simd_scan::find_any4(slice, b'{', b'}', b'"', b':'),
                                    naive_find_any4(slice, b'{', b'}', b'"', b':'),
                                    "find_any4 mismatch mode={mode} asm={asm_flag} len={len} align={align} pos={pos}"
                                );
                                slice[pos] = b'x';
                            }
                        }
                    }
                }
            }
        }
        cpu::set_simd_mode("auto");
        cpu::set_asm_enabled(true);
    }

    #[test]
    fn test_c_abi_ffi_asar_lexical_and_scan() {
        let _guard = SIMD_TEST_LOCK.lock().unwrap();
        unsafe {
            let p1 = b"/usr/local/lib/node_modules/electron/index.js";
            assert_eq!(ffi_c::obox_rust_scan_asar_lexical(p1.as_ptr(), p1.len(), false, true), -1);

            let p2 = b"/opt/obox/resources/app.asar/out/main.js";
            assert_eq!(ffi_c::obox_rust_scan_asar_lexical(p2.as_ptr(), p2.len(), false, true), 28);

            let p3 = b"/opt/obox/../resources/app.asar/out/main.js";
            assert_eq!(ffi_c::obox_rust_scan_asar_lexical(p3.as_ptr(), p3.len(), false, true), -2);

            let p4 = b"/opt/obox/resources/app.asar.unpacked/bin.node";
            assert_eq!(ffi_c::obox_rust_scan_asar_lexical(p4.as_ptr(), p4.len(), false, true), -1);

            assert_eq!(ffi_c::obox_rust_find_byte(p2.as_ptr(), p2.len(), b'.'), 23);
            assert!(ffi_c::obox_rust_is_valid_ascii(p2.as_ptr(), p2.len()));
            assert_ne!(ffi_c::obox_rust_fast_hash64(p2.as_ptr(), p2.len()), 0);
        }
    }

    #[test]
    fn test_simd_tier_benchmarks() {
        let _guard = SIMD_TEST_LOCK.lock().unwrap();
        let mut payload = vec![b'a'; 64 * 1024];
        payload[64 * 1024 - 1] = b'<';

        for (mode, asm) in [
            ("scalar", false),
            ("sse2", false),
            ("sse2", true),
            ("avx2", false),
            ("avx2", true),
            ("neon", false),
            ("neon", true),
        ] {
            let eff = cpu::set_simd_mode(mode);
            let eff_asm = cpu::set_asm_enabled(asm);
            if mode != "scalar" && eff == cpu::SimdLevel::Scalar {
                continue;
            }
            for _ in 0..100 {
                let _ = simd_scan::find_byte(&payload, b'<');
            }
            let t0 = Instant::now();
            let mut acc = 0usize;
            for _ in 0..2000 {
                acc = acc.wrapping_add(simd_scan::find_byte(&payload, b'<').unwrap_or(0));
            }
            let dt = t0.elapsed().as_secs_f64().max(1e-9);
            let gbps = ((payload.len() as f64 * 2000.0) / dt) / 1e9;
            assert!(acc > 0);
            eprintln!(
                "[bench] requested={mode} active={} asm={eff_asm} throughput={gbps:.2} GB/s elapsed={:.3}ms",
                eff.as_str(),
                dt * 1000.0
            );
        }
        cpu::set_simd_mode("auto");
        cpu::set_asm_enabled(true);
    }
}
