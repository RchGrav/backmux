// Run after check_search.py with the same artifact directory.
const {chromium} = require('playwright-core');
const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const folder = path.resolve(process.argv[2]);
const oracle = JSON.parse(fs.readFileSync(path.join(folder, 'oracle.json')));

(async () => {
    const browser = await chromium.launch({executablePath: process.env.CHROMIUM});
    try {
        const p = await browser.newPage({viewport: {width: 1080, height: 720}, offline: true});
        const errors = [];
        p.on('pageerror', e => errors.push(e.message));
        p.on('console', c => { if (c.type() === 'error') errors.push(c.text()); });
        await p.addInitScript(() => {
            const original = CanvasRenderingContext2D.prototype.fillText;
            window.painted = [];
            CanvasRenderingContext2D.prototype.fillText = function (text, ...rest) {
                painted.push(text);
                return original.call(this, text, ...rest);
            };
        });
        const open = async name => {
            await p.goto('about:blank');
            await p.setContent(fs.readFileSync(path.join(folder,name+'.html'),'utf8'));
            await p.locator('[data-th-recording]').focus();
        };
        const press = key => p.keyboard.press(key);
        const shot = name => p.screenshot({path: path.join(folder, name + '.png')});
        const ready = async (query, exclusions, count) => {
            const state = count ? 'Ready' : 'No matches';
            await p.waitForSelector(`[data-search="${state}"][data-query="${query}"][data-exclusions="${exclusions}"][data-matches="${count}"]`,
                {timeout: 8000});
            console.log(state, query, exclusions, count);
        };
        const cache = () => p.locator('[data-search]').evaluate(({dataset: d}) =>
            ({scans: Number(d.scans), retained: Number(d.retained), prefix: Number(d.prefixChars)}));
        const seek = async part => {
            await p.locator('[data-scrub]').evaluate((e, part) => new Promise(resolve => {
                e.value = part * e.max;
                e.dispatchEvent(new Event('input'));
                requestAnimationFrame(() => resolve());
            }), part);
        };
        const click = async (x, y, button) => {
            const box = await p.locator('[data-frame]').boundingBox();
            await p.mouse.click(box.x + x * box.width, box.y + y * box.height, {button});
        };
        const clear = () => p.evaluate(() => {painted = [];});
        const text = () => p.evaluate(() => painted.join(''));
        const errorsInSource = oracle.filter(t => t.includes('error'));
        const afterFirst = errorsInSource.filter(t => !t.includes('worker retry'));
        for (const part of [0, 0.5, 1]) {
            await open('audit');
            await seek(part);
            await press('f');
            await p.keyboard.type('marker');
            const markers = oracle.filter(t => t.includes('marker'));
            await ready('marker', 0, markers.length);
            const screen = await text();
            for (const row of markers) assert.ok(screen.includes(row.replaceAll(' ', '')), row);
            await press('Control+r');
            await p.keyboard.type('errors');
            await ready('errors', 0, 0);
            await press('Backspace');
            await press('Backspace');
            await press('r');
            await ready('error', 0, errorsInSource.length);
            const initial = await cache();
            assert.equal(initial.prefix, 3);
            assert.equal(initial.retained, errorsInSource.length);
            await press('Backspace');
            await ready('erro', 0, errorsInSource.length);
            assert.deepEqual(await cache(), initial);
            await press('r');
            await ready('error', 0, errorsInSource.length);
            await press('Home');
            await press('Insert');
            await ready('error', 1, afterFirst.length);
            await click(.1, .02, 'left');
            await ready('error', 2, 1);
            assert.deepEqual(await cache(), initial);
            for (let i = 0; i < 4; i++) await press('Backspace');
            await ready('e', 2, oracle.length - errorsInSource.length + 1);
            assert.equal((await cache()).scans, initial.scans + 1);
            await p.keyboard.type('rror');
            await ready('error', 2, 1);
            assert.deepEqual(await cache(), {...initial, scans: initial.scans + 1});
            await clear();
            await press('Enter');
            assert.ok((await text()).includes('comparingdestinationandsourceerror#2783checksummismatch'));
            await press('f');
            await ready('error', 2, 1);
            await press('Delete');
            await ready('error', 1, afterFirst.length);
            await press('Delete');
            await ready('error',0,errorsInSource.length);
            await press('Control+r');
            await p.keyboard.type('CHECKSUM, mismatch');
            await ready('CHECKSUM, mismatch',0,1);
            await press('Insert');
            await ready('CHECKSUM, mismatch',1,0);
            await press('Delete');
            await ready('CHECKSUM, mismatch',0,1);
            await press('Control+c');
            await p.waitForSelector('[data-search]',{state:'detached'});
        }
        await open('audit');
        await seek(1);
        await click(.3,.35,'right');
        await p.keyboard.type('complete');
        await ready('complete',0,1);
        await seek(0);
        await ready('complete',0,0);
        await seek(1);
        await ready('complete',0,1);
        await press('Control+f');
        await seek(0);
        await ready('complete',0,1);
        await press('Escape');
        await p.locator('[data-find]').click();
        await ready('complete',0,1);
        await open('side');
        await press('f');
        await press('Control+z');
        await p.waitForSelector('[data-search-issue="Nothing to undo"]', {timeout: 5000});
        await press('Control+g');
        await p.keyboard.type('999999');
        await press('Enter');
        await p.waitForSelector('[data-search-issue="Match unavailable"]', {timeout: 5000});
        for (const prefix of ['L0','L1','L2','L3','R0','R1','R2','R3']) {
            await press('Control+r');
            await p.keyboard.type(prefix);
            await ready(prefix,0,prefix.endsWith('3')?10:0);
        }
        await press('Escape');
        await seek(1);
        await clear();
        await click(.9, .8, 'right');
        await p.waitForSelector('[data-search="Ready"]', {timeout: 5000});
        await shot('web-full-screen');
        await press('Control+f');
        await p.waitForSelector('[data-search="Ready"]', {timeout: 5000});
        await press('Escape');
        await click(.1, .25, 'right');
        // Ten populated rows, a heading and the completion message.
        await ready('', 0, 12);
        await clear();
        await p.keyboard.type('L35');
        await ready('L35', 0, 1);
        assert.ok((await text()).includes('L35R35'));
        await shot('web-region');
        await clear();
        await press('Enter');
        assert.ok((await text()).includes('L30R30L31R31L32R32L33R33L34R34L35R35'));
        await press('f');
        await ready('L35', 0, 1);
        await open('guide');
        await ready('error', 0, errorsInSource.length);
        await shot('web-results');
        await ready('errors', 0, 0);
        await ready('error', 1, afterFirst.length);
        await ready('error', 2, 1);
        await shot('web-filter');
        await clear();
        await p.waitForSelector('[data-search]', {state: 'detached', timeout: 6000});
        assert.ok((await text()).includes('checksummismatch'));
        await shot('web-seek');
        await ready('error', 2, 1);
        await p.locator('nav').waitFor({state:'visible', timeout: 5000});
        await press('Control+z');
        await ready('error', 1, afterFirst.length);
        await press('Control+r');
        await ready('', 0, oracle.length);
        assert.deepEqual(errors, []);
    } finally {
        await browser.close();
    }
})().catch(error => { console.error(error); process.exitCode = 1; });
