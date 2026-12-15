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
        if (process.argv[3] === '--adjacent') {
            const frame = await page.locator('[data-frame]').boundingBox();
            const wheel = async (column, delta, expected) => {
                await page.mouse.click(frame.x + frame.width * (column + 0.5) / 60, frame.y + frame.height * 4.5 / 16);
                await page.mouse.wheel(0, delta);
                await expectText(expected);
            };
            await expectText('L30R30');
            await wheel(9, -100, 'L27R30');
            await wheel(35, -100, 'L27R27');
            await wheel(9, 100, 'L30R27');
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
