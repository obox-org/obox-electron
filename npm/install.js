#!/usr/bin/env node
'use strict';

const { execFileSync, spawnSync } = require('node:child_process');
const crypto = require('node:crypto');
const fs = require('node:fs');
const http = require('node:http');
const https = require('node:https');
const os = require('node:os');
const path = require('node:path');

const pkg = require('./package.json');
const meta = pkg.oboxElectron || {};
const RELEASE_TAG = process.env.OBOX_ELECTRON_TAG || process.env.ELECTRON_CUSTOM_DIR || meta.releaseTag || `v${pkg.version}`;
const ELECTRON_VERSION = meta.electronVersion || '45.8.3';
const MIRROR_BASE = (
  process.env.OBOX_ELECTRON_MIRROR ||
  process.env.ELECTRON_MIRROR ||
  meta.mirror ||
  'https://github.com/obox-org/obox-electron/releases/download/'
).replace(/\/+$/, '');

if (
  process.env.OBOX_ELECTRON_SKIP_DOWNLOAD === '1' ||
  process.env.ELECTRON_SKIP_BINARY_DOWNLOAD === '1'
) {
  console.log('[obox-electron] Skipping binary download due to SKIP_DOWNLOAD env flag.');
  process.exit(0);
}

const platform =
  process.env.ELECTRON_INSTALL_PLATFORM ||
  process.env.npm_config_platform ||
  process.platform;

let arch =
  process.env.ELECTRON_INSTALL_ARCH ||
  process.env.npm_config_arch ||
  process.arch;

if (
  platform === 'darwin' &&
  process.platform === 'darwin' &&
  arch === 'x64' &&
  process.env.npm_config_arch === undefined
) {
  try {
    const out = execFileSync('sysctl', ['-in', 'sysctl.proc_translated'], { encoding: 'utf8' });
    if (out.trim() === '1') {
      arch = 'arm64';
    }
  } catch {
    // ignore non-Rosetta macOS hosts
  }
}

function getPlatformExecutableRelPath(plat) {
  switch (plat) {
    case 'mas':
    case 'darwin':
      return 'Electron.app/Contents/MacOS/Electron';
    case 'freebsd':
    case 'openbsd':
    case 'linux':
      return 'electron';
    case 'win32':
      return 'electron.exe';
    default:
      throw new Error(`obox-electron builds are not available on platform: ${plat}`);
  }
}

const platformPath = getPlatformExecutableRelPath(platform);
const distDir = process.env.ELECTRON_OVERRIDE_DIST_PATH || path.join(__dirname, 'dist');
const pathTxtFile = path.join(__dirname, 'path.txt');

function isInstalled() {
  try {
    const markerPath = path.join(distDir, 'obox-electron.json');
    if (fs.existsSync(markerPath)) {
      const marker = JSON.parse(fs.readFileSync(markerPath, 'utf8'));
      const expectedOboxVer = meta.version || '1.0.0';
      if (marker.oboxElectronVersion !== expectedOboxVer && marker.version !== expectedOboxVer) {
        return false;
      }
    } else if (fs.existsSync(path.join(distDir, 'version'))) {
      const ver = fs.readFileSync(path.join(distDir, 'version'), 'utf8').trim().replace(/^v/, '');
      if (ver !== ELECTRON_VERSION) return false;
    } else {
      return false;
    }
    if (!fs.existsSync(pathTxtFile) || fs.readFileSync(pathTxtFile, 'utf8').trim() !== platformPath) {
      return false;
    }
    return fs.existsSync(path.join(distDir, platformPath));
  } catch {
    return false;
  }
}

function sha256File(filePath) {
  const hash = crypto.createHash('sha256');
  const fd = fs.openSync(filePath, 'r');
  const buf = Buffer.allocUnsafe(1024 * 1024);
  try {
    let n = 0;
    while ((n = fs.readSync(fd, buf, 0, buf.length, null)) > 0) {
      hash.update(buf.subarray(0, n));
    }
  } finally {
    fs.closeSync(fd);
  }
  return hash.digest('hex');
}

function loadEmbeddedChecksums() {
  const file = path.join(__dirname, 'checksums.json');
  if (!fs.existsSync(file)) return {};
  try {
    return JSON.parse(fs.readFileSync(file, 'utf8'));
  } catch {
    return {};
  }
}

function downloadFile(urlStr, destPath, redirectsLeft = 10) {
  return new Promise((resolve, reject) => {
    const urlObj = new URL(urlStr);
    const client = urlObj.protocol === 'http:' ? http : https;
    const headers = { 'User-Agent': `obox-electron/${pkg.version}` };
    const token = process.env.GITHUB_TOKEN || process.env.GH_TOKEN;
    if (token && (urlObj.hostname === 'github.com' || urlObj.hostname === 'api.github.com')) {
      headers.Authorization = `Bearer ${token}`;
    }

    const req = client.get(urlObj, { headers }, (res) => {
      if (
        res.statusCode &&
        [301, 302, 303, 307, 308].includes(res.statusCode) &&
        res.headers.location
      ) {
        res.resume();
        if (redirectsLeft <= 0) {
          reject(new Error(`Too many redirects while downloading ${urlStr}`));
          return;
        }
        const nextUrl = new URL(res.headers.location, urlObj).toString();
        downloadFile(nextUrl, destPath, redirectsLeft - 1).then(resolve, reject);
        return;
      }

      if (res.statusCode !== 200) {
        res.resume();
        reject(new Error(`HTTP ${res.statusCode} downloading ${urlStr}`));
        return;
      }

      fs.mkdirSync(path.dirname(destPath), { recursive: true });
      const tmpPath = `${destPath}.part-${process.pid}`;
      const out = fs.createWriteStream(tmpPath);
      res.pipe(out);
      out.on('finish', () => {
        out.close(() => {
          fs.renameSync(tmpPath, destPath);
          resolve(destPath);
        });
      });
      out.on('error', (err) => {
        try { fs.unlinkSync(tmpPath); } catch {}
        reject(err);
      });
    });
    req.on('error', reject);
  });
}

function extractZip(zipPath, targetDir) {
  fs.rmSync(targetDir, { recursive: true, force: true });
  fs.mkdirSync(targetDir, { recursive: true });

  if (process.platform === 'win32') {
    const tarRes = spawnSync('tar', ['-xf', zipPath, '-C', targetDir], { stdio: 'inherit' });
    if (tarRes.status === 0) return;
    const psRes = spawnSync(
      'powershell',
      [
        '-NoProfile',
        '-NonInteractive',
        '-Command',
        `Expand-Archive -LiteralPath '${zipPath.replace(/'/g, "''")}' -DestinationPath '${targetDir.replace(/'/g, "''")}' -Force`,
      ],
      { stdio: 'inherit' }
    );
    if (psRes.status === 0) return;
    throw new Error('Failed to extract obox-electron archive on Windows (tar and Expand-Archive failed).');
  }

  // POSIX (macOS / Linux): prefer `unzip` so macOS .app symlinks & permissions stay intact
  const unzipRes = spawnSync('unzip', ['-oq', zipPath, '-d', targetDir], { stdio: 'inherit' });
  if (unzipRes.status === 0) return;

  const dittoRes = process.platform === 'darwin'
    ? spawnSync('ditto', ['-xk', zipPath, targetDir], { stdio: 'inherit' })
    : { status: 1 };
  if (dittoRes.status === 0) return;

  const pyRes = spawnSync(
    'python3',
    ['-c', 'import sys, zipfile; zipfile.ZipFile(sys.argv[1]).extractall(sys.argv[2])', zipPath, targetDir],
    { stdio: 'inherit' }
  );
  if (pyRes.status === 0) return;

  throw new Error('Failed to extract obox-electron archive (unzip/python3 unavailable).');
}

async function main() {
  if (isInstalled()) {
    return;
  }

  const zipName = `electron-v${ELECTRON_VERSION}-${platform}-${arch}.zip`;
  const downloadUrl = `${MIRROR_BASE}/${RELEASE_TAG}/${zipName}`;
  const cacheDir =
    process.env.OBOX_ELECTRON_CACHE ||
    process.env.electron_config_cache ||
    path.join(os.homedir(), '.cache', 'obox-electron', RELEASE_TAG);
  const cachedZip = path.join(cacheDir, zipName);

  const checksums = loadEmbeddedChecksums();
  const expectedSha = checksums[zipName];

  let needDownload = true;
  if (process.env.force_no_cache !== 'true' && fs.existsSync(cachedZip)) {
    if (!expectedSha || sha256File(cachedZip) === expectedSha) {
      needDownload = false;
    } else {
      fs.unlinkSync(cachedZip);
    }
  }

  if (needDownload) {
    console.log(`[obox-electron] Downloading ${downloadUrl}`);
    await downloadFile(downloadUrl, cachedZip);
  }

  if (expectedSha) {
    const actualSha = sha256File(cachedZip);
    if (actualSha !== expectedSha) {
      fs.unlinkSync(cachedZip);
      throw new Error(
        `SHA-256 mismatch for ${zipName}: expected ${expectedSha}, got ${actualSha}`
      );
    }
  }

  extractZip(cachedZip, distDir);

  const execFullPath = path.join(distDir, platformPath);
  if (process.platform !== 'win32' && fs.existsSync(execFullPath)) {
    try { fs.chmodSync(execFullPath, 0o755); } catch {}
  }

  const srcDts = path.join(distDir, 'electron.d.ts');
  if (fs.existsSync(srcDts)) {
    fs.renameSync(srcDts, path.join(__dirname, 'electron.d.ts'));
  }

  fs.writeFileSync(pathTxtFile, platformPath, 'utf8');
  console.log(
    `[obox-electron] Ready: obox-electron ${RELEASE_TAG} (Electron v${ELECTRON_VERSION}, ${platform}-${arch})`
  );
}

main().catch((err) => {
  console.error('[obox-electron] Install failed:', err && err.stack ? err.stack : err);
  process.exit(1);
});
