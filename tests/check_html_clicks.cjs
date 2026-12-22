// Two clicks and one final movement, followed by immediate exit and relaunch.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const web = require('node:path').resolve(__dirname, '../crates/libth/web');
const mouse = require(web+'/mouse.js');
const decode = mouse.decodeBeat;

function checkRecording(file) {
    const batches = [];
    mouse.decodeBeat = (...args) => {
        const events = decode(...args);
        batches.push(events.map(({ctrl,x,y})=>[ctrl,x,y]));
        return events;
    };
    try {
        const page = require('./html_page.js')(file,web);
        page.show(page.head.to,false);
        if (page.head.format==='pinot002') {
            const expected=[[5.5,3.5,1],[5.5,3.5,0],[11.5,6.5,1],[11.5,6.5,0],[19.5,8.5,0]];
            const at=[];
            for (const block of page.recording.arch.blocks) for (const [bit,rec] of block.map)
                for (const {reports:b} of rec.ops) if (b)
                    for(let i=0;i<b.length;i+=8) {
                        const time=(block.index*240+bit+(i+4)/b.length)/16;
                        at.push(time);
                        batches.push([[(b[i]===1?0:b[i]===2?4:8)+b[i+1],b[i+4]|b[i+5]<<8,b[i+6]|b[i+7]<<8]]);
                    }
            assert.deepEqual(batches.flat(),[[0,5,3],[4,5,3],[0,11,6],[4,11,6],[11,19,8]]);
            const view=t=>{const m=page.recording.pointerAt(t);return [m.x,m.y,m.held];};
            assert.deepEqual(at.map(view),expected);
            assert.deepEqual(at.slice().reverse().map(view),expected.slice().reverse());
            for(const i of [1,3]) assert.equal(page.recording.pointerAt(at[i]).sinceDiscreteSec,0);
            assert(Math.abs(page.recording.pointerAt(at[3]+1/16).sinceDiscreteSec-1/16)<1e-9);
            return at;
        }
    } finally {
        mouse.decodeBeat = decode;
    }
    assert.deepEqual(batches.flat(),[[0,5,3],[4,5,3],[0,11,6],[4,11,6],[11,19,8]]);
    for (const batch of batches) {
        if (batch.length===1) continue;
        const [,x,y] = batch[0];
        assert.deepEqual(batch,[[0,x,y],[4,x,y]]);
    }
}

async function checkDisplay(browser,file,sampleTimes) {
    const page = await browser.newPage({offline:true});
    const errors = [];
    page.on('pageerror',e=>errors.push(e.message));
    await page.setContent(fs.readFileSync(file,'utf8'));
    const {forward,reverse} = await page.evaluate(sampleTimes=>{
        const p = THPlayer.first();
        p.takeControl();
        p.pause();
        const len = p.getChapters()[0].end;
        const at = t=>{
            p.seek(t);
            const m = p.getPointer(), el = p.element.querySelector('[data-pointer]');
            return [m?.x,m?.y,m?.held,m?.sinceDiscreteSec,el.hidden,el.querySelector('circle').style.opacity];
        };
        const ticks = Math.ceil(Math.round(len*1e9)/62500000);
        const times = sampleTimes || Array.from({length:ticks},(_,i)=>Math.min(len,(i+1)/16));
        return {forward:times.map(at),reverse:times.reverse().map(at)};
    },sampleTimes);
    assert.deepEqual(errors,[]);
    assert.deepEqual(reverse,forward.slice().reverse());
    const releases = forward.filter(m=>m[2]===0 && m[3]===0 && !m[4] && m[5]==='1');
    assert.deepEqual(releases.map(m=>m.slice(0,2)),[[5.5,3.5],[11.5,6.5]]);
    assert.deepEqual(forward.at(-1).slice(0,3),[19.5,8.5,0]);
    // The next beat ages the last click by one interval. The application
    // may take additional beats to exit under load.
    const after = forward.indexOf(releases.at(-1))+1;
    const dt=sampleTimes?sampleTimes[after]-sampleTimes[after-1]:1/16;
    assert(Math.abs(forward[after][3]-dt)<1e-9);
    await page.close();
}

async function main() {
    const files = process.argv.slice(2);
    const times=files.map(checkRecording);
    if (!process.env.CHROMIUM) return;
    const {chromium} = require('playwright-core');
    const browser = await chromium.launch({executablePath:process.env.CHROMIUM});
    try {
        for (const [i,file] of files.entries()) await checkDisplay(browser,file,times[i]);
    } finally { await browser.close(); }
}

main().catch(e=>{console.error(e);process.exitCode=1;});
