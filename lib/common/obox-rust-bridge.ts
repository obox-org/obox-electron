/**
 * obox-electron v1.0.0 — Direct Electron JS-to-Rust Native Runtime Bridge
 *
 * Lazily loads `obox_electron_fast*.node` (Rust + runtime-detected SSE2/SSE4.2/
 * AVX2/NEON + inline ASM + branch-predicted kernels) bundled inside the
 * obox-electron distribution.
 *
 * Runtime kill switches:
 *   OBOX_RUST_ACCEL=0        -> Disable Rust JS replacements and use pure JS fallback
 *   OBOX_SIMD_MODE=scalar    -> Force SWAR scalar fallback (or sse2|sse42|avx2|neon|auto)
 *   OBOX_ASM_ACCEL=0         -> Disable inline assembly kernels while keeping SIMD intrinsics
 */

import * as fs from 'fs';
import * as path from 'path';

export interface OboxCpuFeaturesInfo {
  version: string;
  arch: string;
  activeSimd: string;
  maxSimd: string;
  simdCompiled: boolean;
  inlineAsmCompiled: boolean;
  asmEnabled: boolean;
  rustAccelEnabled: boolean;
  sse2: boolean;
  sse42: boolean;
  avx2: boolean;
  bmi1: boolean;
  popcnt: boolean;
  neon: boolean;
}

export interface OboxAsarSplitResult {
  isAsar: boolean;
  asarPath: string;
  filePath: string;
}

export interface OboxRustFastAddon {
  getCpuFeatures: () => OboxCpuFeaturesInfo;
  setSimdMode: (mode: string) => string;
  setAsmEnabled: (enabled: boolean) => boolean;
  splitAsarPathFast: (rawPath: string, isWindows?: boolean) => OboxAsarSplitResult;
  parseFeaturesStringFast: (features: string) => {
    options: Record<string, any>;
    webPreferences: Record<string, any>;
  };
  parseKvFeaturesFast: (source: string) => Record<string, any>;
  parseHttpHeadersFast: (raw: string) => Record<string, string>;
  minifyJsonFast: (input: string) => string;
  fastIpcChannelHash: (channel: string) => string;
  isValidAscii: (input: string) => boolean;
  rewriteViteHtmlAssets: (html: string, basePrefix: string) => string;
  resolveConfinedStaticFile: (rootDir: string, relRequestPath: string) => string | null;
  computeExtensionsDirSignature: (dir: string) => string;
  trimProcessMemory: (pids?: number[]) => number;
  benchmarkSimdScan: (iterations?: number) => {
    simdLevel: string;
    asmEnabled: boolean;
    bytesScanned: number;
    elapsedMs: number;
    throughputGbps: number;
    checksum: number;
  };
}

let attemptedLoad = false;
let cachedAddon: OboxRustFastAddon | null = null;

function isRustAccelDisabledByEnv(): boolean {
  const val = (process.env.OBOX_RUST_ACCEL || '1').trim().toLowerCase();
  return val === '0' || val === 'false' || val === 'off' || val === 'no';
}

function getCandidateBinaryNames(): string[] {
  const plat = process.platform;
  const arch = process.arch;
  const names: string[] = [];
  if (plat === 'win32') {
    names.push(`obox_electron_fast.win32-${arch}.node`);
  } else if (plat === 'darwin') {
    names.push(`obox_electron_fast.darwin-${arch}.node`);
  } else if (plat === 'linux') {
    names.push(`obox_electron_fast.linux-${arch}.node`);
  }
  names.push('obox_electron_fast.node');
  return names;
}

function getCandidateDirs(): string[] {
  const dirs: string[] = [];
  const resPath = (process as NodeJS.Process & { resourcesPath?: string }).resourcesPath;
  if (resPath) {
    dirs.push(resPath, path.join(resPath, 'obox-runtime'));
  }
  if (process.execPath) {
    const execDir = path.dirname(process.execPath);
    dirs.push(execDir, path.join(execDir, 'resources'));
  }
  return dirs;
}

/**
 * Returns the loaded `obox_electron_fast` Rust+SIMD/ASM N-API module if available
 * and enabled; returns `null` cleanly otherwise so callers always stay safe.
 */
export function getOboxRustBridge(): OboxRustFastAddon | null {
  if (isRustAccelDisabledByEnv()) return null;
  if (attemptedLoad) return cachedAddon;
  attemptedLoad = true;

  // Use native `process.dlopen` or Node `require` safely without touching ASAR wrapper recursion
  const dirs = getCandidateDirs();
  const names = getCandidateBinaryNames();
  for (const dir of dirs) {
    for (const name of names) {
      const candidate = path.join(dir, name);
      try {
        if (!fs.existsSync(candidate)) continue;
        // eslint-disable-next-line @typescript-eslint/no-var-requires
        const loaded = require(candidate) as OboxRustFastAddon;
        if (loaded && typeof loaded.splitAsarPathFast === 'function') {
          cachedAddon = loaded;
          try {
            Object.defineProperty(process, 'oboxFast', {
              value: loaded,
              writable: false,
              enumerable: false,
              configurable: true
            });
          } catch {
            // Non-fatal if process object is frozen
          }
          return cachedAddon;
        }
      } catch {
        // Ignore incompatible/missing binary and continue fallback search
      }
    }
  }
  return null;
}
