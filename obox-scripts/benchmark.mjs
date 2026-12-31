#!/usr/bin/env node
/**
 * obox-electron v1.0.0 — Reproducible Empirical Benchmark Suite
 *
 * Benchmarks every optimization head-to-head against upstream Electron JS / Node.js:
 *   1. Raw 64KB SIMD/ASM scan throughput across all CPU tiers (JS loop vs Scalar SWAR
 *      vs SSE2 intrinsics vs SSE2 4x-ASM vs AVX2 intrinsics vs AVX2 4x-ASM / NEON 4x-ASM)
 *   2. Vite HTML asset rewriting (64KB): JS Regex vs Rust String vs Rust Zero-Copy Buffer
 *   3. JSON minification (64KB): JS JSON.stringify(JSON.parse) vs Rust String vs Zero-Copy Buffer
 *   4. Electron `lib/browser/parse-features-string.ts`: Upstream `.split().map()` vs obox single-pass
 *   5. Electron `lib/node/asar-fs-wrapper.ts`: Upstream `/\.asar/i` RegExp vs obox zero-alloc pre-check
 *      AND Batch 1,000-path Rust AVX2/NEON `findAsarOffsetsBatch`
 *   6. Extension directory signature scan (60 extensions): Node.js `fs` vs Rust `fs`
 *   7. Real V8 Heap + OS RSS Memory Savings (JS String/Regex pipeline vs Rust Zero-Copy Buffer + `trimProcessMemory`)
 */

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createRequire } from 'node:module';
import { performance } from 'node:perf_hooks';

const require = createRequire(import.meta.url);

function findAddonPath() {
  const cliArg = process.argv.find((a) => a.startsWith('--addon='))?.slice('--addon='.length);
  if (cliArg && fs.existsSync(cliArg)) return path.resolve(cliArg);

  const root = path.resolve(path.dirname(new URL(import.meta.url).pathname), '..');
  const plat = process.platform;
  const arch = process.arch;
  const rustTargetMap = {
    'linux-x64': ['x86_64-unknown-linux-gnu', 'libobox_electron_fast.so'],
    'linux-arm64': ['aarch64-unknown-linux-gnu', 'libobox_electron_fast.so'],
    'win32-x64': ['x86_64-pc-windows-msvc', 'obox_electron_fast.dll'],
    'win32-arm64': ['aarch64-pc-windows-msvc', 'obox_electron_fast.dll'],
    'darwin-x64': ['x86_64-apple-darwin', 'libobox_electron_fast.dylib'],
    'darwin-arm64': ['aarch64-apple-darwin', 'libobox_electron_fast.dylib'],
  };
  const pair = rustTargetMap[`${plat}-${arch}`];
  const candidates = [
    path.join(root, 'dist', `obox_electron_fast.${plat}-${arch}.node`),
    ...(pair ? [path.join(root, 'obox-rust', 'target', pair[0], 'release', pair[1])] : []),
    ...(pair ? [path.join(root, 'obox-rust', 'target', 'release', pair[1])] : []),
  ];
  for (const c of candidates) {
    if (fs.existsSync(c)) return c;
  }
  throw new Error(`Could not locate compiled obox_electron_fast binary. Tried:\n${candidates.join('\n')}`);
}

const addonPath = findAddonPath();
const addon = require(addonPath);
const cpu = addon.getCpuFeatures();

function bench(iters, fn) {
  const warm = Math.min(200, Math.max(5, Math.floor(iters / 10)));
  for (let i = 0; i < warm; i++) fn();
  const t0 = performance.now();
  let sink = 0;
  for (let i = 0; i < iters; i++) {
    const r = fn();
    if (typeof r === 'number') sink += r;
    else if (Buffer.isBuffer(r) || typeof r === 'string' || Array.isArray(r)) sink += r.length;
    else if (r) sink += 1;
  }
  const ms = performance.now() - t0;
  return {
    iters,
    ms: Number(ms.toFixed(3)),
    opsPerSec: Number(((iters / ms) * 1000).toFixed(1)),
    nsPerOp: Number(((ms * 1e6) / iters).toFixed(1)),
    sink,
  };
}

const report = {
  generatedAt: new Date().toISOString(),
  environment: {
    nodeVersion: process.version,
    platform: process.platform,
    arch: process.arch,
    cpuModel: os.cpus()[0]?.model || 'unknown',
    cpuCores: os.cpus().length,
    addonPath: path.basename(addonPath),
  },
  cpuCapabilities: cpu,
  macOsHardwareProfile: typeof addon.getMacosHardwareProfile === 'function' ? addon.getMacosHardwareProfile() : null,
  benchmarks: {},
};

// 1. Raw 64KB SIMD / Inline ASM scan throughput (256 MB total)
const scanBuf = Buffer.alloc(64 * 1024, 97);
scanBuf[scanBuf.length - 1] = 60; // '<'
const jsLoopRes = bench(200, () => {
  for (let i = 0; i < scanBuf.length; i++) if (scanBuf[i] === 60) return i;
  return -1;
});
const simdTiers = [];
simdTiers.push({
  tier: 'js-byte-loop',
  asmEnabled: false,
  throughputGbps: Number((((jsLoopRes.iters * 65536) / (jsLoopRes.ms / 1000)) / 1e9).toFixed(2)),
  elapsedMs: jsLoopRes.ms,
});

const candidateModes = process.arch === 'x64'
  ? [['scalar', false], ['sse2', false], ['sse2', true], ['avx2', false], ['avx2', true]]
  : [['scalar', false], ['neon', false], ['neon', true]];

for (const [mode, asm] of candidateModes) {
  const eff = addon.setSimdMode(mode);
  const effAsm = addon.setAsmEnabled(asm);
  if (mode !== 'scalar' && eff === 'scalar-swar') continue;
  addon.benchmarkSimdScan(200);
  const r = addon.benchmarkSimdScan(4000);
  simdTiers.push({
    tier: r.simdLevel,
    asmEnabled: effAsm,
    throughputGbps: Number(r.throughputGbps.toFixed(2)),
    elapsedMs: Number(r.elapsedMs.toFixed(2)),
  });
}
addon.setSimdMode('auto');
addon.setAsmEnabled(true);
report.benchmarks.raw64kSimdScan = simdTiers;

// 2. Vite HTML asset rewriting (64KB bundle)
const htmlChunk = '<div class="card"><img src="/assets/logo.png"><script type="module" src="/assets/chunk-abc123.js"></script><link rel="stylesheet" href="/assets/style-def456.css"><a href="//cdn.example.com/keep.js">link</a><p>' + 'Lorem ipsum dolor sit amet '.repeat(12) + '</p></div>\n';
const html64k = '<!doctype html><html><body>' + htmlChunk.repeat(120) + '</body></html>';
const html64kBuf = Buffer.from(html64k, 'utf-8');
const jsRewriteHtml = (html) => html.replace(/\b(src|href)=(["'])\/(?!\/|ext-web\/)([^"']*)\2/gi, (_m, a, q, t) => `${a}=${q}./${t}${q}`);

const htmlJs = bench(500, () => jsRewriteHtml(html64k));
const htmlRustStr = bench(500, () => addon.rewriteViteHtmlAssets(html64k, '.'));
const htmlRustBuf = bench(500, () => addon.rewriteViteHtmlBuffer(html64kBuf, '.'));
report.benchmarks.viteHtmlRewrite64k = {
  payloadBytes: html64kBuf.length,
  jsRegex: htmlJs,
  rustString: { ...htmlRustStr, speedupVsJs: Number((htmlJs.ms / htmlRustStr.ms).toFixed(2)) },
  rustZeroCopyBuffer: { ...htmlRustBuf, speedupVsJs: Number((htmlJs.ms / htmlRustBuf.ms).toFixed(2)) },
};

// 3. JSON minification (66KB pretty-printed manifest bundle)
const bigObj = {
  extensions: Array.from({ length: 220 }, (_, i) => ({
    id: `ext-${i}.author`,
    name: `Extension Number ${i}`,
    version: '1.2.3',
    permissions: ['fs.read', 'net.http', 'clipboard.read'],
    description: 'A realistic obox extension manifest entry with escaped \\"quotes\\" and spaces.',
  })),
};
const json64k = JSON.stringify(bigObj, null, 2);
const json64kBuf = Buffer.from(json64k, 'utf-8');
const jsonJs = bench(500, () => JSON.stringify(JSON.parse(json64k)));
const jsonRustStr = bench(500, () => addon.minifyJsonFast(json64k));
const jsonRustBuf = bench(500, () => addon.minifyJsonBuffer(json64kBuf));
report.benchmarks.jsonMinify66k = {
  payloadBytes: json64kBuf.length,
  jsParseStringify: jsonJs,
  rustString: { ...jsonRustStr, speedupVsJs: Number((jsonJs.ms / jsonRustStr.ms).toFixed(2)) },
  rustZeroCopyBuffer: { ...jsonRustBuf, speedupVsJs: Number((jsonJs.ms / jsonRustBuf.ms).toFixed(2)) },
};

// 4. Electron `lib/browser/parse-features-string.ts`: Upstream `.split().map()` vs obox single-pass
const featStr = 'left=120, top=80, width=1280, height=720, minWidth=800, minHeight=600, opacity=0.95, frame=no, transparent=yes, movable=1, closable=1, resizable=no, nodeIntegration=0, contextIsolation=1, webviewTag=0, title=obox-window, backgroundColor=#121417';
const keysNum = new Set(['top','left','innerWidth','innerHeight','x','y','width','height','minWidth','maxWidth','minHeight','maxHeight','opacity']);
function coerce(k, v) {
  if (k === 'opacity') return parseFloat(v);
  if (keysNum.has(k)) return parseInt(v, 10);
  if (v === 'true' || v === '1' || v === 'yes' || v === undefined) return true;
  if (v === 'false' || v === '0' || v === 'no') return false;
  return v;
}
function upstreamParseKv(source) {
  const parsed = {};
  for (const pair of source.split(',')) {
    const [k, v] = pair.split('=').map((s) => s.trim());
    if (k) parsed[k] = coerce(k, v);
  }
  return parsed;
}
function oboxSinglePassParseKv(source) {
  const parsed = {};
  const len = source.length;
  let pos = 0;
  while (pos < len) {
    let comma = source.indexOf(',', pos);
    if (comma === -1) comma = len;
    let eq = source.indexOf('=', pos);
    if (eq === -1 || eq >= comma) {
      const k = source.slice(pos, comma).trim();
      if (k) parsed[k] = coerce(k, undefined);
    } else {
      const k = source.slice(pos, eq).trim();
      if (k) parsed[k] = coerce(k, source.slice(eq + 1, comma).trim());
    }
    pos = comma + 1;
  }
  return parsed;
}
const featUpstream = bench(100000, () => upstreamParseKv(featStr));
const featObox = bench(100000, () => oboxSinglePassParseKv(featStr));
report.benchmarks.electronParseFeatures = {
  upstreamSplitMap: featUpstream,
  oboxZeroArraySinglePass: { ...featObox, speedupVsUpstream: Number((featUpstream.ms / featObox.ms).toFixed(2)) },
};

// 5. Electron `lib/node/asar-fs-wrapper.ts`: Upstream RegExp vs obox pre-check + Rust Batch SIMD
const asarRe = /\.asar/i;
const nonAsarLong = '/home/developer/workspace/projects/obox-desktop/node_modules/@scope/very-long-package-name/dist/esm/components/panels/settings/permissions/PermissionMatrixPanel.js';
const oboxHasAsar = (p) => p.length >= 5 && asarRe.test(p);
const asarUpstreamSingle = bench(300000, () => asarRe.test(nonAsarLong));
const asarOboxSingle = bench(300000, () => oboxHasAsar(nonAsarLong));

// Batch 500 paths (95% non-ASAR, 5% ASAR)
const batchPaths = [];
for (let i = 0; i < 475; i++) batchPaths.push(`/home/dev/obox/node_modules/@scope/pkg-${i}/dist/esm/module_${i}.js`);
for (let i = 0; i < 25; i++) batchPaths.push(`/opt/obox/resources/app.asar/out/main/ext_${i}/index.js`);
const batchBuf = Buffer.from(batchPaths.join('\n'), 'utf-8');
const asarBatchJs = bench(500, () => {
  const out = new Array(batchPaths.length);
  for (let i = 0; i < batchPaths.length; i++) out[i] = asarRe.test(batchPaths[i]) ? batchPaths[i].toLowerCase().indexOf('.asar') + 5 : -1;
  return out;
});
const asarBatchRust = bench(500, () => addon.findAsarOffsetsBatch(batchBuf, false));
report.benchmarks.electronAsarPathScan = {
  singlePathUpstreamRegex: asarUpstreamSingle,
  singlePathOboxFastCheck: { ...asarOboxSingle, speedupVsUpstream: Number((asarUpstreamSingle.ms / asarOboxSingle.ms).toFixed(2)) },
  batch500JsRegex: asarBatchJs,
  batch500RustSimd: { ...asarBatchRust, speedupVsJs: Number((asarBatchJs.ms / asarBatchRust.ms).toFixed(2)) },
};

// 6. Extension directory signature scan (60 extensions on disk)
const tmpExt = fs.mkdtempSync(path.join(os.tmpdir(), 'obox-ext-bench-'));
for (let i = 0; i < 60; i++) {
  const d = path.join(tmpExt, `ext-${String(i).padStart(3, '0')}.author`);
  fs.mkdirSync(d);
  fs.writeFileSync(path.join(d, 'manifest.json'), JSON.stringify({ id: `ext-${i}`, version: '1.0.0' }));
}
function jsDirSig(dir) {
  const entries = fs.readdirSync(dir, { withFileTypes: true });
  const parts = [];
  for (const entry of entries) {
    if (!entry.isDirectory()) continue;
    try {
      const st = fs.statSync(path.join(dir, entry.name, 'manifest.json'));
      parts.push(`${entry.name}:${Math.trunc(st.mtimeMs)}:${st.size}`);
    } catch { parts.push(`${entry.name}:none`); }
  }
  parts.sort();
  return parts.join('|');
}
const dirJs = bench(500, () => jsDirSig(tmpExt));
const dirRust = bench(500, () => addon.computeExtensionsDirSignature(tmpExt));
fs.rmSync(tmpExt, { recursive: true, force: true });
report.benchmarks.extensionsDirSignature60 = {
  nodeFs: dirJs,
  rustFs: { ...dirRust, speedupVsJs: Number((dirJs.ms / dirRust.ms).toFixed(2)) },
};


// 6b. 64KB ASCII validation (JS byte loop vs Rust AVX2 / NEON 64B Inline ASM)
const asciiBuf64k = Buffer.alloc(64 * 1024, 65);
const asciiJs = bench(500, () => {
  for (let i = 0; i < asciiBuf64k.length; i++) if (asciiBuf64k[i] >= 0x80) return false;
  return true;
});
const asciiRust = bench(500, () => addon.isValidAsciiBuffer(asciiBuf64k));
report.benchmarks.asciiValidate64k = {
  payloadBytes: asciiBuf64k.length,
  jsByteLoop: asciiJs,
  rustSimdAsm: { ...asciiRust, speedupVsJs: Number((asciiJs.ms / asciiRust.ms).toFixed(2)) },
};

// 7. Memory Allocation & OS RSS Footprint Comparison (JS Parse+Stringify vs Rust Zero-Copy Buffer + trimProcessMemory)
const heapBeforeJs = process.memoryUsage().heapUsed;
let jsPeakHeapDelta = 0;
for (let i = 0; i < 150; i++) {
  const out = JSON.stringify(JSON.parse(json64k));
  const h = process.memoryUsage().heapUsed - heapBeforeJs;
  if (h > jsPeakHeapDelta) jsPeakHeapDelta = h;
  if (out.length === 0) throw new Error('unreachable');
}

const heapBeforeRust = process.memoryUsage().heapUsed;
let rustPeakHeapDelta = 0;
for (let i = 0; i < 150; i++) {
  const out = addon.minifyJsonBuffer(json64kBuf);
  const h = process.memoryUsage().heapUsed - heapBeforeRust;
  if (h > rustPeakHeapDelta) rustPeakHeapDelta = h;
  if (out.length === 0) throw new Error('unreachable');
}

const rssBeforeTrim = process.memoryUsage().rss;
const trimmedCount = addon.trimProcessMemory([process.pid]);
const rssAfterTrim = process.memoryUsage().rss;

report.benchmarks.memoryFootprint = {
  workload: '150x 66KB JSON minify iterations',
  jsPeakV8HeapDeltaMB: Number((jsPeakHeapDelta / 1024 / 1024).toFixed(2)),
  rustZeroCopyPeakV8HeapDeltaMB: Number((Math.max(0, rustPeakHeapDelta) / 1024 / 1024).toFixed(2)),
  rssBeforeTrimMB: Number((rssBeforeTrim / 1024 / 1024).toFixed(2)),
  rssAfterTrimMB: Number((rssAfterTrim / 1024 / 1024).toFixed(2)),
  rssReclaimedMB: Number(((rssBeforeTrim - rssAfterTrim) / 1024 / 1024).toFixed(2)),
  trimmedProcesses: trimmedCount,
};

const outJsonArg = process.argv.find((a) => a.startsWith('--json='))?.slice('--json='.length);
if (outJsonArg) {
  fs.mkdirSync(path.dirname(path.resolve(outJsonArg)), { recursive: true });
  fs.writeFileSync(path.resolve(outJsonArg), JSON.stringify(report, null, 2) + '\n', 'utf-8');
}

console.log(JSON.stringify(report, null, 2));
