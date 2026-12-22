// CHROMIUM=/path/to/chromium node tests/check_html_views.cjs player-demo/nyan.html
const assert = require('node:assert/strict');
const fs = require('node:fs');
const { chromium } = require('playwright-core');

async function check() {
    const html = fs.readFileSync(process.argv[2], 'utf8');
    const browser = await chromium.launch({
        executablePath: process.env.CHROMIUM,
        args: ['--enable-unsafe-swiftshader'],
    });
    try {
        const page = await browser.newPage({ viewport: { width: 980, height: 700 }, offline: true });
        const errors = [];
        page.on('pageerror', (e) => errors.push(e.message));
        page.on('console', (m) => {
            if (m.type() === 'error') errors.push(m.text());
        });
        await page.setContent(html);
        const call = (method, ...args) => page.evaluate(([m, a]) => window.THPlayer.first()[m](...a), [method, args]);
        await call('takeControl');
        await call('seek', 2);
        assert.deepEqual(await call('getViews'), ['terminal', 'classic', 'studio', 'wide', 'lcd']);
        assert.equal(await call('setScene', { view: 'unknown' }), false);
        for (const view of ['classic', 'studio', 'wide']) {
            await call('setScene', { view, angle: 0, zoom: 0 });
            const frame = page.locator('[data-frame]');
            const box = await frame.boundingBox();
            assert(Math.abs(box.width / box.height - (view === 'wide' ? 16 / 9 : 4 / 3)) < 0.001);
            assert.equal(await page.locator('[data-history-track]').isVisible(), false);
            await call('setScene', { zoom: 1 });
            assert((await frame.boundingBox()).width > box.width);
            // Side details turn edge-on at the tangent. A four-degree
            // turn reveals a sliver. Pitch must not open the housing.
            for (const sign of [-1,1]){
                const widths=await page.evaluate(sign=>{
                    const p=THPlayer.first(),shell=p.element.querySelector('[data-case]');
                    return [4,6,8,10,12,14].map(yaw=>{
                        p.setScene({angle:sign*yaw,zoom:0,tilt:sign*7});
                        const edge=shell.querySelector(':scope > svg');
                        const skin=shell.lastElementChild;
                        if(getComputedStyle(edge).visibility==='hidden'||!skin.querySelector('path'))return -1;
                        return edge.getBoundingClientRect().width;
                    });
                },sign);
                assert(widths[0]>0&&widths[0]<12,JSON.stringify(widths));
                for(let i=1;i<widths.length;i++) assert(widths[i]>widths[i-1]);
            }
            await call('setScene',{tilt:0});
            for (const angle of [-38, 38]) {
                await call('setScene', { angle, zoom: 0 });
                const side = page.locator('[data-case]>svg').first();
                assert(await side.isVisible());
                const b = await side.boundingBox();
                assert(b.width > 45 && b.x >= 0 && b.x + b.width <= 980);
                const hit = await page.evaluate(() => {
                    const root = window.THPlayer.first().element;
                    const b = root.querySelector('[data-frame]').getBoundingClientRect();
                    return root._thCellAt(b.x + b.width / 2, b.y + b.height / 2);
                });
                assert(Math.abs(hit.row - 12) < 2 && Math.abs(hit.col - 40) < 6);
            }
        }
        await call('setScene', { view: 'studio', angle: 0, tilt: 0, zoom: 0 });
        const knob = page.locator('[data-hw=brightness]');
        const kb = await knob.boundingBox();
        const brightness = (await call('getState')).crtParams.brightness;
        await page.mouse.move(kb.x + kb.width/2, kb.y + kb.height/2);
        await page.mouse.down();
        await page.mouse.move(kb.x + kb.width/2, kb.y - 10);
        await page.mouse.up();
        assert((await call('getState')).crtParams.brightness > brightness);
        assert.equal(await page.locator('[data-case] title').count(), 0);
        await call('setScene',{view:'lcd',preset:'ark',mode:'manual',angle:0});
        assert.equal((await call('getState')).view,'lcd');
        await call('setScene',{view:'auto'});
        assert.equal((await call('getState')).view,'wide');
        await page.locator('[data-settings]').click();
        assert(await page.locator('[data-angle]').isVisible());
        await page.keyboard.press('Escape');
        await page.locator('[data-view]').selectOption('terminal');
        assert.equal((await call('getState')).crt, false);
        assert(!(await page.locator('[data-case]').isVisible()));
        // Exercise the real slider on both sides of pause, including its thumb width.
        await page.locator('[data-settings]').click();
        const jog = page.locator('[data-jog]');
        const track = await jog.boundingBox();
        await call('seek', 4);
        const x = track.x + track.width / 2, y = track.y + track.height / 2;
        await page.mouse.move(x, y);
        await page.mouse.down();
        const dragTo = async (offset, expected) => {
            await page.mouse.move(x + offset, y);
            const state = await call('getState');
            assert.equal(state.speed, expected);
            assert.equal(state.playing, expected !== 0);
        };
        await dragTo(0, 0);
        for (const sign of [1, -1]) {
            await dragTo(4 * sign, sign * 0.0078125);
            const start = (await call('getState')).elapsed;
            await page.waitForFunction(([at, dir]) =>
                (THPlayer.first().getState().elapsed - at) * dir > .000001, [start, sign], { timeout: 3000 });
            assert.match(await page.locator('[data-time]').textContent(), /\.\d{6}$/);
            assert.equal(await page.locator('[data-jog-speed]').textContent(), (sign > 0 ? '+' : '−') + '1/128×');
            await dragTo(0, 0);
            for (const pos of [.455, .5, .545]) {
                await dragTo((track.width - 16) / 2 * pos * sign, sign);
            }
            await dragTo(0, 0);
        }
        await page.mouse.up();
        await call('setJog', -0.0078125);
        assert.equal((await call('getState')).speed, -0.0078125);
        await call('setJog', 0);
        assert.equal((await call('getState')).playing, false);
        await page.keyboard.press('Escape');
        await call('setSpeed', 1);
        await page.locator('[data-find]').click();
        await page.keyboard.type('nyan');
        await page.waitForFunction(
            () => document.querySelector('[data-th-recording]').hasAttribute('data-search'),
            null,
            { timeout: 5000 }
        );
        await page.keyboard.press('Escape');
        await page.locator('[data-playback]').click();
        assert((await call('getState')).playing);
        await call('pause');
        await page.evaluate(() =>
            THPlayer.first().orchestrate({
                autoplay: false,
                actions: [{ at: 0, action: 'scene', view: 'wide', angle: 25 }],
            })
        );
        assert.equal((await call('getState')).angle, 25);
        await call('takeControl');
        await page.locator('[data-fit-toggle]').click();
        await page.waitForFunction(() => THPlayer.first().getState().zoom === 1, null, { timeout: 5000 });
        for (const width of [320, 390, 600, 640]) {
            await page.setViewportSize({ width, height: 550 });
            const n = await page.locator('nav').boundingBox();
            assert(n.x >= 0 && n.x + n.width <= width);
            assert(await page.locator('nav').evaluate((n) => n.scrollWidth <= n.clientWidth + 1));
        }
        const section = html.slice(html.indexOf('<section'), html.lastIndexOf('</section>') + 10);
        await page.goto('about:blank');
        await page.setContent(section + section);
        await page.evaluate(() => {
            for (const p of THPlayer.players) {
                p.takeControl();
                p.pause();
            }
            THPlayer.players[0].setScene({ view: 'terminal' });
            THPlayer.players[1].setScene({ view: 'wide' });
        });
        assert.deepEqual(await page.evaluate(() => THPlayer.players.map((p) => p.getState().view)), [
            'terminal',
            'wide',
        ]);
        assert.deepEqual(errors, []);
        console.log('HTML player views, controls, search, camera and embedding passed');
    } finally {
        await browser.close();
    }
}
check().catch((e) => {
    console.error(e);
    process.exitCode = 1;
});
