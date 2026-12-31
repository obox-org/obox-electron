// Real empirical C++ (-O3) vs Rust C-ABI (`libobox_core.a`) benchmark.
// Compares Electron's original C++ `FindArchivePrefixLength` Pass 1 lexical
// scanner against `obox_rust_scan_asar_lexical` (Rust 4x-unrolled AVX2/SSE2/
// NEON + Inline ASM) with ZERO N-API / V8 overhead.

#include "../shell/common/obox_rust_ffi.h"

#include <chrono>
#include <cstdio>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>

static inline bool is_sep_posix(char c) { return c == '/'; }

static inline bool ends_with_asar_ci(std::string_view s) {
  if (s.size() < 5) return false;
  const char* p = s.data() + (s.size() - 5);
  return p[0] == '.' &&
         (p[1] | 0x20) == 'a' &&
         (p[2] | 0x20) == 's' &&
         (p[3] | 0x20) == 'a' &&
         (p[4] | 0x20) == 'r';
}

// Exact replica of upstream Electron `shell/common/asar/asar_util.cc` Pass 1
static int32_t upstream_cpp_pass1_scan(std::string_view path, bool require_normalized) {
  size_t end = path.size();
  while (end > 0 && is_sep_posix(path[end - 1])) --end;
  path = path.substr(0, end);
  if (require_normalized) {
    bool has_candidate = false;
    bool needs_normalization = false;
    size_t component_start = 0;
    for (size_t i = 0; i <= path.size(); ++i) {
      if (i != path.size() && !is_sep_posix(path[i])) continue;
      const std::string_view component = path.substr(component_start, i - component_start);
      if (component.empty() ? component_start != 0 : (component == "." || component == ".."))
        needs_normalization = true;
      else if (ends_with_asar_ci(component))
        has_candidate = true;
      component_start = i + 1;
    }
    if (!has_candidate) return -1;
    if (needs_normalization) return -2;
  }
  return static_cast<int32_t>(path.size());
}

static const char* simd_name(uint8_t lvl) {
  switch (lvl) {
    case 1: return "sse2";
    case 2: return "sse4.2";
    case 3: return "avx2";
    case 4: return "neon";
    default: return "scalar-swar";
  }
}

int main() {
  using clk = std::chrono::steady_clock;

  // Realistic Electron module-loader & extension fs paths (95% non-ASAR, 5% ASAR)
  std::vector<std::string> paths;
  for (int i = 0; i < 95; ++i) {
    paths.push_back(
        "/home/developer/workspace/projects/obox-desktop/node_modules/@scope/pkg-" +
        std::to_string(i) + "/dist/esm/components/panels/settings/permissions/module_" +
        std::to_string(i) + ".mjs");
  }
  for (int i = 0; i < 5; ++i) {
    paths.push_back(
        "/opt/obox/resources/app.asar/out/main/extensions/ext_" + std::to_string(i) + "/index.js");
  }

  // Parity verification first
  for (const auto& p : paths) {
    int32_t cpp_r = upstream_cpp_pass1_scan(p, true);
    int32_t rust_r = obox_rust_scan_asar_lexical(
        reinterpret_cast<const uint8_t*>(p.data()), p.size(), false, true);
    bool cpp_hit = (cpp_r >= 0);
    bool rust_hit = (rust_r >= 0);
    if (cpp_hit != rust_hit) {
      std::fprintf(stderr, "PARITY MISMATCH on %s: cpp=%d rust=%d\n", p.c_str(), cpp_r, rust_r);
      return 1;
    }
  }

  const int rounds = 50000;
  volatile int64_t sink = 0;

  // 1. Upstream C++ -O3 Pass 1
  auto t0 = clk::now();
  int64_t acc_cpp = 0;
  for (int r = 0; r < rounds; ++r) {
    for (const auto& p : paths) {
      acc_cpp += upstream_cpp_pass1_scan(p, true);
    }
  }
  double ms_cpp = std::chrono::duration<double, std::milli>(clk::now() - t0).count();
  sink += acc_cpp;

  // 2. Rust C-ABI `obox_rust_scan_asar_lexical` (auto SIMD + ASM)
  uint8_t active = obox_rust_active_simd_level();
  auto t1 = clk::now();
  int64_t acc_rust = 0;
  for (int r = 0; r < rounds; ++r) {
    for (const auto& p : paths) {
      acc_rust += obox_rust_scan_asar_lexical(
          reinterpret_cast<const uint8_t*>(p.data()), p.size(), false, true);
    }
  }
  double ms_rust = std::chrono::duration<double, std::milli>(clk::now() - t1).count();
  sink += acc_rust;

  // 3. Large buffer scan (64KB x 4000 = 256MB): C++ memchr/loop vs Rust C-ABI SIMD/ASM
  std::vector<uint8_t> big(64 * 1024, 'a');
  big.back() = '<';

  auto t2 = clk::now();
  int64_t acc_cpp_scan = 0;
  for (int i = 0; i < 4000; ++i) {
    for (size_t j = 0; j < big.size(); ++j) {
      if (big[j] == '<') { acc_cpp_scan += static_cast<int64_t>(j); break; }
    }
  }
  double ms_cpp_scan = std::chrono::duration<double, std::milli>(clk::now() - t2).count();
  sink += acc_cpp_scan;

  auto t3 = clk::now();
  int64_t acc_rust_scan = 0;
  for (int i = 0; i < 4000; ++i) {
    acc_rust_scan += obox_rust_find_byte(big.data(), big.size(), '<');
  }
  double ms_rust_scan = std::chrono::duration<double, std::milli>(clk::now() - t3).count();
  sink += acc_rust_scan;

  double total_paths = static_cast<double>(rounds) * paths.size();
  std::printf("[cpp-ffi-bench] active_simd=%s paths=%.0f\n", simd_name(active), total_paths);
  std::printf("[cpp-ffi-bench] ASAR Pass1 C++(-O3):  %.2f ms (%.1f ns/path)\n",
              ms_cpp, (ms_cpp * 1e6) / total_paths);
  std::printf("[cpp-ffi-bench] ASAR Pass1 Rust-FFI:  %.2f ms (%.1f ns/path) -> %.2fx speedup\n",
              ms_rust, (ms_rust * 1e6) / total_paths, ms_cpp / ms_rust);
  std::printf("[cpp-ffi-bench] 256MB Scan C++(-O3):  %.2f ms (%.2f GB/s)\n",
              ms_cpp_scan, (256.0 * 1024.0 * 1024.0 / (ms_cpp_scan / 1000.0)) / 1e9);
  std::printf("[cpp-ffi-bench] 256MB Scan Rust-FFI:  %.2f ms (%.2f GB/s) -> %.2fx speedup\n",
              ms_rust_scan, (256.0 * 1024.0 * 1024.0 / (ms_rust_scan / 1000.0)) / 1e9,
              ms_cpp_scan / ms_rust_scan);
  return sink == 0 ? 1 : 0;
}
