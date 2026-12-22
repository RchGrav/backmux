// Decode exported beats through the real HTML reader and history projection.
// tests/html_screens.py and tests/assert_html_recording.py run this under node.
'use strict';
const fs = require('fs'), path = require('path');

module.exports = (file, web, size) => {
    const thRecording = require(path.join(web, 'reader.js'));
    const thHistory = require(path.join(web, 'history.js'));
    const fzstd = require(path.join(web, 'fzstd.js'));
    const html = fs.readFileSync(file, 'utf8');
    const head = JSON.parse(/data-th-head>([^<]*)</.exec(html)[1]);
    if (head.format === 'pinot002') {
        const Pinot = require(path.join(web, 'pinot_reader.js'))(fzstd.decompress);
        const payload = /data-pinot-archive=[^>]*>([^<]+)</.exec(html);
        if (!payload || html.includes(' data-th-chunk=') || html.includes(' data-th-lines='))
            throw Error('expected a single Pinot recording');
        const recording = new Pinot(new Uint8Array(Buffer.from(payload[1], 'base64')));
        const [cols, rows] = (size || '80x25').split('x').map(Number);
        recording.resizeViewport(cols, rows);
        return {
            head, recording,
            show(seconds, smooth) {
                if (smooth) recording.show(seconds);
                else recording.seekBeat(Math.floor(seconds * 16));
                return recording;
            },
        };
    }
    const blocks = new Map();
    for (const [, start, data] of html.matchAll(/data-th-chunk="(\d+)">([^<]*)</g))
        blocks.set(Number(start), new Uint8Array(Buffer.from(data, 'base64')));
    const recording = blocks.size ?
        new (thRecording(fzstd.decompress))([...blocks.keys()].sort((a, b) => a - b), start => blocks.get(start)) : null;
    const history = recording && thHistory(recording);
    if (!recording) throw Error('the page holds no beats');
    recording.endNs = head.to * 1e9;
    if (html.includes(' data-th-lines="')) throw Error('unexpected second recording');
    return {
        head,recording,
        show(seconds,smooth) {
            recording.show(seconds,smooth);
            history.select(false);
            const [cols,rows] = (size || '80x25').split('x').map(Number);
            return history.view(rows,cols);
        },
    };
};
