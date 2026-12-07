// Reads an exported HTML recording as its player does
// (crates/libth/web/player.js): the archive's lines for a moment the page
// holds as lines of text, laid out at 80 columns by 25 rows unless a size
// is given, and the screens for the rest. tests/html_screens.py and
// tests/assert_html_recording.py run it under node.
//
//     const page = require('./html_page.js')(PAGE, WEB_DIR);
//     page.show(seconds, smooth) -> {f, glyphs, lines: true if lines}
//     page.lines -> the page's lines block (web/lines.js), or null
'use strict';
const fs = require('fs'), path = require('path');

module.exports = (file, web, size) => {
    const thRecording = require(path.join(web, 'reader.js'));
    const thLines = require(path.join(web, 'lines.js'));
    const fzstd = require(path.join(web, 'fzstd.js'));
    const html = fs.readFileSync(file, 'utf8');
    const head = JSON.parse(/data-th-head>([^<]*)</.exec(html)[1]);
    const blocks = new Map();
    for (const [, start, data] of html.matchAll(/data-th-chunk="(\d+)">([^<]*)</g))
        blocks.set(Number(start), new Uint8Array(Buffer.from(data, 'base64')));
    const recording = blocks.size ?
        new (thRecording(fzstd.decompress))([...blocks.keys()].sort((a, b) => a - b), start => blocks.get(start)) : null;
    const block = /data-th-lines="(\w+)">([^<]*)</.exec(html);
    let lines = null;
    if (block) {
        const raw = new Uint8Array(Buffer.from(block[2], 'base64'));
        lines = new (thLines())(block[1] === 'zstd' ? fzstd.decompress(raw) : raw);
        if (size) lines.resize(...size.split('x').map(Number));
    }
    if (!recording && !lines) throw new Error('the page holds no recording');
    return {
        head,
        lines,
        show(seconds, smooth) {
            const place = lines ? lines.place(seconds, recording ? recording.starts : []) : {lines: false, at: seconds};
            const source = place.lines ? lines : recording;
            return {f: source.show(place.at, smooth), glyphs: source.glyphs, lines: place.lines};
        },
    };
};
