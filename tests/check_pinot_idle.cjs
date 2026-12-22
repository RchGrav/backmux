// Exercise the offline export, including controls, history and canvas.
const { chromium } = require('playwright-core');
const assert = require('node:assert/strict');
const { pathToFileURL } = require('node:url');

async function check(file) {
    const browser = await chromium.launch({executablePath: process.env.CHROMIUM});
    try {
        const page = await browser.newPage({viewport: {width:980,height:700}, offline:true});
        const errors = [];
        page.on('pageerror', e => errors.push(e.message));
        await page.goto(pathToFileURL(file).href);
        await page.waitForFunction(() => window.THPlayer?.first(), null, {timeout:5000});
        const call = (m, ...args) => page.evaluate(([m,args]) => window.THPlayer.first()[m](...args), [m,args]);
        await call('takeControl');
        await call('pause');
        await call('seek', 6);
        assert.equal(await call('getRowText', 0), 'BEGIN');
        assert.equal(await call('getRowText', 1), 'MIDDLE');
        await page.locator('[data-settings]').click({timeout:3000});
        await page.locator('[data-idle]').focus({timeout:2000});
        const labels = ['1/16s','1/8s','1/4s','1/2s','1s','2s','4s','8s','15s','Off'];
        for (const [i,label] of labels.entries()) {
            await page.keyboard.press(i ? 'ArrowRight' : 'Home');
            assert.equal(await page.locator('[data-idle-value]').textContent(), label);
        }
        await page.keyboard.press('Home');
        for (let i = 0; i < labels.indexOf('2s'); i++) await page.keyboard.press('ArrowRight');
        for (const speed of [1, -1]) {
            await call('pause');
            await call('seek', speed === 1 ? 0 : 8);
            await call('setSpeed', speed);
            await call('play');
            // If the player waits out the threshold on either gap, this fails.
            await page.waitForFunction(dir => {
                const elapsed = window.THPlayer.first().getState().elapsed;
                return dir > 0 ? elapsed >= 8 : elapsed === 0;
            }, speed, {timeout:1800});
        }
        assert.deepEqual(errors, []);
    } finally {
        await browser.close();
    }
}
check(process.argv[2]).catch(error => { console.error(error); process.exitCode = 1; });
