// Run with playwright-core, CHROMIUM and the paused HTML export from
// test_primary_scrollback_wheel while the numbered rows are visible.
const assert = require('node:assert/strict');
const {pathToFileURL} = require('node:url');
const {chromium} = require('playwright-core');

async function check() {
    const browser = await chromium.launch({executablePath: process.env.CHROMIUM});
    try {
        const page = await browser.newPage();
        const errors = [];
        page.on('pageerror', error => errors.push(error.message));
        await page.addInitScript(() => {
            const original = CanvasRenderingContext2D.prototype.fillText;
            window.painted = [];
            CanvasRenderingContext2D.prototype.fillText = function (text, x, y, ...args) {
                painted.push([text, x, y]);
                return original.call(this, text, x, y, ...args);
            };
        });
        await page.goto(pathToFileURL(process.argv[2]).href);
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
        await expectText(process.argv[3] || 'ROW059');
        await page.locator('figure').hover();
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
