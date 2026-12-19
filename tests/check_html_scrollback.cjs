// Run with playwright-core, CHROMIUM and the paused HTML export from
// test_primary_scrollback_wheel while the numbered rows are visible.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const {chromium} = require('playwright-core');

async function check() {
    const browser = await chromium.launch({executablePath: process.env.CHROMIUM});
    try {
        const page = await browser.newPage({offline:true});
        const errors = [];
        page.on('pageerror', error => errors.push(error.message));
        await page.evaluate(() => {
            const original = CanvasRenderingContext2D.prototype.fillText;
            window.painted = [];
            CanvasRenderingContext2D.prototype.fillText = function (text, x, y, ...args) {
                painted.push([text, x, y]);
                return original.call(this, text, x, y, ...args);
            };
        });
        await page.setContent(fs.readFileSync(process.argv[2],'utf8'));
        await page.locator('[data-scrub]').evaluate(input => {
            painted.length = 0;
            input.value = input.max;
            input.dispatchEvent(new Event('input'));
        });
        async function expectText(text) {
            await page.waitForFunction(needle => {
                const lines = new Map();
                for (const [ch, x, y] of painted) {
                    if (!lines.has(y)) lines.set(y, []);
                    lines.get(y).push([x, ch]);
                }
                return [...lines.values()].some(row =>
                    row.sort((a, b) => a[0] - b[0]).map(cell => cell[1]).join('').includes(needle));
            }, text, {timeout: 5000});
            await page.evaluate(() => { painted.length = 0; });
        }
        if (process.argv[3] === '--terminal') {
            const inspect = () => page.evaluate(() => {
                const p = THPlayer.first(), r = p.getViewport();
                const width = name => p.element.querySelector(name).clientWidth;
                return {rows:r.rows, top:p.getRowText(0).slice(0,7), last:p.getRowText(r.rows - 1).slice(0,7),
                    frame:width('[data-frame]'), stage:width('[data-stage]')};
            });
            await page.setViewportSize({width:1200,height:600});
            await page.waitForFunction(() => THPlayer.first().getViewport().rows < 80);
            const short = await inspect();
            assert.equal(short.frame, short.stage);
            assert.equal(short.last, 'ROW 149');
            assert(short.rows > 1 && short.rows < 80);
            await page.locator('[data-frame]').click();
            await page.mouse.wheel(0, -100);
            await page.waitForFunction(() => THPlayer.first().getViewport().up === 3);
            assert.equal((await inspect()).last, 'ROW 146');
            const top = await page.evaluate(() => {
                const p = THPlayer.first();
                const toGridTop = 80 - (p.getViewport().rows) - 3;
                return [toGridTop, 1, 69, -150].map(delta => {
                    p.scrollAt(0, 0, delta);
                    return p.getRowText(0).slice(0,7);
                });
            });
            assert.deepEqual(top, ['ROW 070','ROW 069','ROW 000', short.top]);
            await page.setViewportSize({width:1200,height:900});
            await page.waitForFunction(n => THPlayer.first().getViewport().rows > n, short.rows);
            const tall = await inspect();
            assert.equal(tall.last, 'ROW 149');
            assert.equal(tall.frame, short.frame);
            await page.evaluate(() => THPlayer.first().setCrt(true));
            await page.waitForFunction(() => THPlayer.first().getState().crt);
            const tube = await inspect();
            assert(tube.rows < 80 && tube.last === 'ROW 149');
            assert.deepEqual(errors, []);
            return;
        }
        if (process.argv[3] === '--adjacent') {
            const frame = await page.locator('[data-frame]').boundingBox();
            const wheel = async (column, delta, expected) => {
                await page.mouse.click(frame.x + frame.width * (column + 0.5) / 60, frame.y + frame.height * 4.5 / 16);
                await page.mouse.wheel(0, delta);
                assert.equal(await page.evaluate(()=>THPlayer.first().scrollAt(5,4,3)),false);
                const text=await page.evaluate(()=>THPlayer.first().getRowText(1));
                assert.equal(text.replaceAll(' ',''),expected);
            };
            await expectText('L30R30');
            await wheel(9, -100, 'L30R30');
            await wheel(35, -100, 'L30R30');
            await wheel(9, 100, 'L30R30');
            assert.equal(await page.locator('[data-history-track]').isVisible(), false);
            // A short recording can end between two browser calls. Start
            // reverse playback and dispatch the wheel in the same task.
            const moving = await page.evaluate(() => {
                const jog = document.querySelector('[data-jog]');
                jog.value = -0.5;
                jog.dispatchEvent(new Event('input'));
                const frame = document.querySelector('[data-frame]');
                const box = frame.getBoundingClientRect();
                frame.dispatchEvent(new WheelEvent('wheel', {bubbles: true, cancelable: true,
                    clientX: box.left + box.width / 6, clientY: box.top + box.height / 4, deltaY: -100}));
                return document.querySelector('[data-playback]').textContent;
            });
            assert.equal(moving, 'Pause');
            assert.deepEqual(errors, []);
            return;
        }
        await expectText(process.argv[3] || 'ROW059');
        await page.locator('figure').click();
        await page.mouse.wheel(0, -100);
        await expectText(process.argv[4] || 'ROW043');
        await page.mouse.wheel(0, 100);
        await expectText(process.argv[3] || 'ROW059');
        assert.deepEqual(errors, []);
        assert.equal(await page.locator('[role=status]').isVisible(), false);
    } finally {
        await browser.close();
    }
}
check().catch(error => { console.error(error); process.exitCode = 1; });
