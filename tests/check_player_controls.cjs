// Run against the full export and exercise the actual controls in Chromium.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const { chromium } = require('playwright-core');

// Exercise the projected controls at an angle. The cap recedes around
// its center while the socket and the hit rectangle remain stationary.
async function checkPress(page, key) {
    const inspect=()=>key.evaluate(el=>{
        const cap=el.querySelector('g'), style=getComputedStyle(el);
        const m=new DOMMatrix(getComputedStyle(cap).transform);
        return [el.getBoundingClientRect().toJSON(),m.a,m.f,style.outlineStyle,
            style.filter,style.webkitTapHighlightColor,getComputedStyle(cap.firstChild).opacity];
    });
    const [box]=await inspect();
    await page.mouse.move(box.x+box.width/2,box.y+box.height/2);
    await page.mouse.down();
    const [down,scale,y,outline,filter,tap,opacity]=await inspect();
    assert.deepEqual(down,box);
    assert(scale>0 && scale<1 && y===0 && +opacity<1);
    assert.deepEqual([outline,filter,tap],['none','none','rgba(0, 0, 0, 0)']);
    await page.mouse.up();
    await key.evaluate(async el=>Promise.all(el.getAnimations({subtree:true}).map(a=>a.finished)));
    assert.equal((await inspect())[1],1);
}

async function check() {
    const browser = await chromium.launch({executablePath:process.env.CHROMIUM,args:['--enable-unsafe-swiftshader']});
    try {
        const page=await browser.newPage({viewport:{width:980,height:720},offline:true});
        const errors=[];
        page.on('pageerror',e=>errors.push(e.message));
        await page.setContent(fs.readFileSync(process.argv[2] || 'player-demo/nyan.html','utf8'));
        const call=(m,...args)=>page.evaluate(([m,args])=>THPlayer.first()[m](...args),[m,args]);
        const state=()=>call('getState');
        const hw=id=>page.locator('[data-hw="'+id+'"]:visible');
        const click=id=>page.locator('[data-'+id+']').click();
        const wait=(key,value)=>page.waitForFunction(([key,value])=>{
            const s=THPlayer.first().getState();
            return (key==='power'?s.crtParams.power:s[key])===value;
        },[key,value],{timeout:5000});
        await call('takeControl');
        await call('seek',7);
        await call('setLoop',false);
        for(const view of ['classic','wide','studio']){
            await call('setScene',{view,angle:0,tilt:0,zoom:0});
            assert.equal((await state()).view,view);
            await hw('next').click();
            assert.equal((await state()).elapsed,12);
            await hw('previous').click();
            assert.equal((await state()).elapsed,7);
            await call('setScene',{angle:-17});
            await checkPress(page,hw('power'));
            await wait('power',0);
            await page.keyboard.down('Enter');
            await page.keyboard.down('Enter');
            assert.equal(await hw('power').getAttribute('data-down'),'');
            await page.keyboard.up('Enter');
            assert.equal(await hw('power').getAttribute('data-down'),null);
            await wait('power',1);
            await call('setScene',{angle:0});
            if(view!=='studio'){
                const initial=(await state()).crtParams.brightness;
                await hw('dimmer').click();
                assert((await state()).crtParams.brightness<initial);
                await hw('brighter').click();
                assert(Math.abs((await state()).crtParams.brightness-initial)<.001);
            }
            console.log(view,'buttons passed');
        }
        await hw('play').click();
        await wait('playing',true);
        await hw('play').click();
        await wait('playing',false);
        const before=(await state()).crtParams;
        for(const id of ['brightness','saturation','contrast','vsyncDrift']){
            await hw(id).press('ArrowUp');
            assert((await state()).crtParams[id]>before[id],id);
        }
        await hw('reset').click();
        assert.deepEqual((await state()).crtParams,before);
        for (const id of ['brightness','contrast','saturation','vsyncDrift'])
            assert.equal(await hw(id).getAttribute('aria-valuenow'), before[id].toFixed(2));
        await call('setParams',{contrast:1.45});
        assert.equal(await hw('contrast').getAttribute('aria-valuenow'),'1.45');
        await hw('reset').click();
        await hw('fit').click();
        await wait('zoom',1);
        await click('fit-toggle');
        await wait('zoom',0);
        await click('settings');
        await page.locator('[data-crt-profile]').selectOption('amber');
        assert.equal((await state()).profile,'amber');
        await click('crt-tune');
        for (const slider of await page.locator('[data-crt-slider]').all()){
            const old=(await state()).crtParams;
            await slider.press('End');
            assert.notDeepEqual((await state()).crtParams,old,await slider.getAttribute('data-crt-slider'));
        }
        await click('crt-reset');
        await click('crt-close');
        await page.locator('[data-crt-body] input').uncheck();
        assert.equal((await state()).monitorBody,false);
        await page.locator('[data-crt-body] input').check();
        await page.locator('[data-aspect]').selectOption('16:9');
        assert.equal((await state()).view,'wide');
        await page.keyboard.press('Escape');
        await page.locator('[data-view]').selectOption('terminal');
        await click('playback');
        await click('playback');
        assert.equal(await page.locator('[data-playback] svg').count(),1);
        await click('find');
        await click('find');
        assert.equal(await page.locator('[data-find] svg').count(),1);
        console.log('Studio dials, CRT settings and toolbar passed');
        await call('setScene',{view:'lcd',mode:'manual',preset:'ark'});
        await checkPress(page,hw('power'));
        await page.waitForFunction(()=>THPlayer.first().getState().lcd.power===0);
        await hw('power').press('Space');
        await page.waitForFunction(()=>THPlayer.first().getState().lcd.power===1);
        await hw('pivot').click();
        await page.waitForFunction(()=>THPlayer.first().getState().lcd.pivot===90,null,{timeout:5000});
        await click('settings');
        for (const [name,n] of Object.entries({radius:1800,height:125,tilt:-10,pivot:-60,content:90})){
            const slider=page.locator('[data-geometry] input[aria-label="'+name+'"]');
            await slider.fill(String(n));
            assert.equal((await state()).lcd[name],n);
        }
        await page.keyboard.press('Escape');
        await call('orchestrate',{autoplay:false,actions:[
            {at:0,action:'scene',view:'classic',angle:15},
            {at:0,action:'handoff'}
        ]});
        assert.equal((await state()).orchestrating,false);
        assert.equal((await state()).view,'classic');
        await call('orchestrate',{actions:[{at:10,action:'scene',view:'wide'}]});
        await call('takeControl');
        assert.equal((await state()).orchestrating,false);
        await call('pause');
        await hw('next').click();
        assert.deepEqual(errors,[]);
        console.log('LCD settings and script handoff passed');
    } finally {await browser.close();}
}
check().catch(e=>{console.error(e);process.exitCode=1;});
