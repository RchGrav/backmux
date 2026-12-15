// Compare the actual CSS-transformed foot with the projected shadow of the same point.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const {chromium} = require('playwright-core');

async function check() {
    const browser = await chromium.launch({executablePath:process.env.CHROMIUM,args:['--disable-webgl']});
    try {
        const page = await browser.newPage({viewport:{width:1050,height:820},offline:true});
        const errors = [];
        page.on('pageerror',e=>errors.push(e.message));
        await page.setContent(fs.readFileSync(process.argv[2]||'player-demo/nyan.html','utf8'));
        const states = await page.evaluate(()=>{
            const p=THPlayer.first(), results=[];
            p.takeControl();
            p.seek(6);
            function mark(svg,x,y) {
                const point=document.createElementNS('http://www.w3.org/2000/svg','circle');
                for(const [k,v] of Object.entries({cx:x,cy:y,r:.01}))point.setAttribute(k,v);
                svg.append(point);
                const b=point.getBoundingClientRect();
                point.remove();
                return [b.x+b.width/2,b.y+b.height/2];
            }
            for(const [view,x,y,count] of [['classic',836,885,2],['studio',201,874,4],['wide',938,744,2]]) {
                p.setScene({view,zoom:0});
                const body=p.element.querySelector('[data-case]'), face=body.firstChild.firstChild;
                const foot=body.querySelector('[data-base]')||face;
                for(const angle of [-42,-17,0,17,42]) {
                    const poses=[];
                    for(const tilt of [-12,-4,0,4,8,12]){
                        p.setScene({angle,tilt});
                        const shadow=body.querySelector('[data-shadow] path:last-child');
                        const d=shadow.getAttribute('d'), points=d.match(/-?[\d.]+/g).map(Number);
                        const [ax,ay]=mark(foot,x,y), [bx,by]=mark(shadow.ownerSVGElement,points[0],points[1]);
                        poses.push({d,width:body.offsetWidth,top:mark(face,500,30),front:points[1],rear:points[7],
                            error:Math.hypot(ax-bx,ay-by),contacts:points.length/8,tilt});
                    }
                    results.push({view,angle,poses,count});
                }
            }
            return results;
        });
        let worst=0;
        for(const {view,angle,poses,count} of states){
            for(const pose of poses){
                const why=JSON.stringify({view,angle,...pose});
                worst=Math.max(worst,pose.error);
                assert(pose.error<1,why);
                assert.equal(pose.contacts,count,why);
                if(!angle)assert(pose.front>pose.rear,why);
            }
            assert.equal(new Set(poses.map(p=>p.width)).size,1);
            const stops=poses.slice(1,-1);
            assert.equal(new Set(stops.map(p=>p.d)).size,view==='classic'?1:4);
            assert.equal(new Set(stops.map(p=>p.top.join())).size,4);
            assert.notEqual(poses[0].d,poses[1].d);
            assert.notEqual(poses[4].d,poses[5].d);
        }
        assert.deepEqual(errors,[]);
        console.log('90 CRT poses, maximum front contact error',worst.toFixed(3),'CSS pixels');
    } finally {await browser.close();}
}
check().catch(e=>{console.error(e);process.exitCode=1;});
