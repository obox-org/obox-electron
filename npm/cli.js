#!/usr/bin/env node
'use strict';

const proc = require('node:child_process');
const electron = require('./');

const child = proc.spawn(electron, process.argv.slice(2), {
  stdio: 'inherit',
  windowsHide: false,
});

let childClosed = false;

child.on('close', (code, signal) => {
  childClosed = true;
  if (code === null) {
    console.error(electron, 'exited with signal', signal);
    process.exit(1);
  }
  process.exit(code);
});

for (const sig of ['SIGINT', 'SIGTERM', 'SIGUSR2']) {
  process.on(sig, () => {
    if (!childClosed) {
      child.kill(sig);
    }
  });
}
