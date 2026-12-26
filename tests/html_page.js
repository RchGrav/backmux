// Decode exported Pinot v7 HTML recordings through the real web reader.
// tests/html_screens.py and tests/assert_html_recording.py run this under node.
'use strict';
const fs = require('fs'), path = require('path');

module.exports = (file, web, size) => {
    const fzstd = require(path.join(web, 'fzstd.js'));
    const html = fs.readFileSync(file, 'utf8');
    const head = JSON.parse(/data-th-head>([^<]*)</.exec(html)[1]);
    if (head.format !== 'pinot002') {
        throw Error('expected pinot002 format, got ' + head.format);
    }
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
};
