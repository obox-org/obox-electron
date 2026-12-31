'use strict';

const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');

const pathFile = path.join(__dirname, 'path.txt');

function downloadOboxElectron() {
  console.log('[obox-electron] Downloading prebuilt obox-electron binary...');
  const result = spawnSync(process.execPath, [path.join(__dirname, 'install.js')], {
    stdio: 'inherit',
  });
  if (result.status !== 0) {
    throw new Error(
      'obox-electron failed to install correctly. Please reinstall or run "npx install-electron".'
    );
  }
}

function getElectronPath() {
  let executablePath = '';
  if (fs.existsSync(pathFile)) {
    executablePath = fs.readFileSync(pathFile, 'utf-8').trim();
  }
  if (process.env.ELECTRON_OVERRIDE_DIST_PATH) {
    return path.join(process.env.ELECTRON_OVERRIDE_DIST_PATH, executablePath || 'electron');
  }
  if (executablePath) {
    const fullPath = path.join(__dirname, 'dist', executablePath);
    if (!fs.existsSync(fullPath)) {
      downloadOboxElectron();
    }
    return fullPath;
  }
  downloadOboxElectron();
  executablePath = fs.readFileSync(pathFile, 'utf-8').trim();
  return path.join(__dirname, 'dist', executablePath);
}

module.exports = getElectronPath();
