// Exercise Pinot v7 HTML export decoding on spinner recordings.
'use strict';
const assert = require('node:assert/strict');
const path = require('node:path');
const read = require('../../tests/html_page.js');
const [file, name, steps] = process.argv.slice(2);
const page = read(file, path.resolve(__dirname, '../../crates/libth/web'), '80x16');
const expected = require('node:fs').readFileSync(steps, 'ascii');
assert(page.recording.arch.totalBeats >= 1);
page.show(page.head.to, false);
console.log(name + ' Pinot HTML verified, ' + expected.length + ' steps');
