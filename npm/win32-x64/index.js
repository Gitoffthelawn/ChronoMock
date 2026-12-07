'use strict';

// The Chrono Mock program for Windows on x64, which the sessions of the chronomock package run. program is
// the path of its chrono.exe. The release lays the program out beside this file, from the same zip and by
// the same rule as the PyPI package chronomock-win32-x64 (python/chronomock-win32-x64/release/wheel.py --tree).

const path = require('node:path');

exports.program = path.join(__dirname, 'program', 'chrono.exe');
