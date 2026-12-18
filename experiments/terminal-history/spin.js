// Exercise the exported player's frame selection on the same long
// recording used for the byte count. Time is relative to the export.
'use strict';
const assert = require('node:assert/strict');
const path = require('node:path');
const read = require('../../tests/html_page.js');
const [file, name, steps] = process.argv.slice(2);
const page = read(file, path.resolve(__dirname, '../../crates/libth/web'), '80x16');
const expected = require('node:fs').readFileSync(steps, 'ascii');
const [start, finish, screen] = page.lines.spans.at(-1);
assert.equal(screen, Number(name.startsWith('screen')));
assert(finish > start);
const times = [];
for (let t = start; t < finish;) {
    const end = Math.min(finish, page.lines.beat(t) + 62500000);
    assert(end > t);
    // At least two frames per change even when all writes fit in one beat.
    for (let i = 0; i < 3072; i++) times.push((t + i * (end - t) / 3072) / 1e9);
    t = end;
}
times.push(finish / 1e9);
for (const reverse of [false, true]) {
    let seen = '';
    for (const time of reverse ? times.reverse() : times) {
        const {f, glyphs} = page.show(time, time < finish / 1e9);
        const ch = glyphs[f.s[f.active][0][0]] || ' ';
        if (ch !== seen.at(-1)) seen += ch;
    }
    assert.equal(seen.trim().length, expected.length);
    assert.equal(seen.trim(), reverse ? [...expected].reverse().join('') : expected);
}
console.log(name + ' HTML verified forward and backward, ' + expected.length + ' steps');
