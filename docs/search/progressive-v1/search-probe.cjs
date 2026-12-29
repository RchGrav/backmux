#!/usr/bin/env node
// Run with Node 24 and the path to a trusted libth checkout. No package install.
// These small synthetic fixtures target the f8bf887 web interfaces. They check
// the requested behavior, so the old version is expected to exit with code 1.
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const web = path.resolve(process.argv[2] || '.', 'web');
const file = name => path.join(web, name + '.js');
const read = name => fs.readFileSync(file(name), 'utf8');
let failed = 0, total = 0;
function check(name, observed, expected) {
    const ok = JSON.stringify(observed) === JSON.stringify(expected);
    if (!ok) failed++;
    total++;
    console.log(JSON.stringify({ name, observed, expected, ok }));
}

// Supply a deterministic batch queue and a small DOM substitute. The input
// listener, matching, worker message handler and seek decision all come from libth.
function liveQueries() {
    const fields = {}, queue = [], jumps = [], self = {};
    let receiver;
    class Worker {
        constructor() { receiver = this; thSearchWorker(); }
        postMessage(data) { self.onmessage({ data }); }
    }
    class MessageChannel {
        constructor() {
            this.port1 = {};
            this.port2 = { postMessage: () => queue.push(() => this.port1.onmessage()) };
        }
    }
    function element() {
        return {
            events: {}, dataset: {},
            addEventListener(k, f) { this.events[k] = f; },
            append() {}, focus() {}, setSelectionRange() {},
            querySelector(k) { return fields[k] ??= element(); }
        };
    }
    const document = { currentScript: { textContent: '' }, createElement: element };
    Object.assign(globalThis, {
        self, document, Worker, MessageChannel,
        postMessage: data => receiver.onmessage({ data })
    });
    function trial(name, rows, endBeat, anchorBeat, expectedBeat) {
        jumps.length = queue.length = 0;
        const beat = 62500000;
        const snap = {
            sessionGen: 1, lines: [], endNs: endBeat * beat, activeBeats: rows.map(r => r[0]),
            spatial: rows.map(([t, text], line) => ({
                line, text, at: t * beat, startAt: t * beat, endAt: t * beat
            }))
        };
        const state = () => ({
            at: anchorBeat / 16, start: 0, end: endBeat / 16, liveSnapshot: () => snap
        });
        const player = thSearch(element(), {parentElement:element()}, null, state,
            () => {}, t => jumps.push(t), err => { throw err; });
        player.action({action:'search-open'});
        const input = fields['[data-search-input]'];
        input.value = 'error';
        input.events.input();
        while (queue.length) queue.shift()();
        check(name, jumps.slice(), [expectedBeat / 16]);
    }
    const long = (...hits) => Array.from({length:520}, (_, i) =>
        [i, hits.includes(i) ? 'error' : 'text']);
    const pair = [[16, 'error alpha'], [144, 'error beta']];
    trial('live edge', pair, 160, 160, 144);
    trial('empty first batch', long(518), 520, 520, 518);
    trial('closer in a later batch', long(3, 518), 520, 520, 518);
    trial('interior anchor', [...pair, [288, 'error gamma']], 320, 160, 144);
}
const worker = ['search_dedup', 'search_worker'].map(read).join('\n');
vm.runInNewContext(worker + '\n' + read('search') + '\n(' + liveQueries.toString() + ')()',
    { check, TextEncoder, TextDecoder, URL, Blob });

// Exercise the live reader's row history and the real search worker together.
// The only synthetic inputs here are the two terminal states and their clock.
function visibilityTests() {
    const Player = require(file('pinot_reader'))();
    const codec = require(file('pinot_codec'));
    const pages = [], self = {}, beat = 62500000;
    class OneBatch {
        constructor() {
            this.port1 = {};
            this.port2 = {postMessage() { throw Error('Unexpected second batch'); }};
        }
    }
    vm.runInNewContext(worker + '\nthSearchWorker()', {
        TextEncoder, MessageChannel: OneBatch, self, postMessage: page => pages.push(page)
    });
    const p = Player.createLive(3, 42);
    p.grid = codec.newGrid(3, 42);
    p.spH = 3;
    p.spFl = 1;
    p.received = [];
    for (const [i, msg] of [[11, 'fetch data from server 250ms'], [12, 'fetch data from server 1s']]) {
        const d = p.grid.data;
        d.fill(0);
        for (let j = 0; j < msg.length; j++) d[j * 6] = p.internGlyph(msg[j]);
        p.recordSpatialSearch(i);
        p.received.push({at:i});
        p.endNs = (i + 1) * beat;
        p.liveBeat = i;
    }
    const snap = p.exportSearchSnapshot();
    function frames(query) {
        self.onmessage({data: {
            source: {liveSnapshot:snap}, height: 20, generation: pages.length + 1,
            sessionGen: snap.sessionGen, query, scope: {start:0, center:snap.endNs, end:snap.endNs}
        }});
        return pages.at(-1).frames.map(fr => fr.at / beat);
    }
    check('duration present only on beat 11', frames('250ms'), [11]);
    check('replacement present only on beat 12', frames('1s'), [12]);
    check('unchanged phrase present throughout', frames('fetch data'), [11,12]);
}
visibilityTests();
console.log(JSON.stringify({checks:total, failed}));
process.exitCode = failed ? 1 : 0;
