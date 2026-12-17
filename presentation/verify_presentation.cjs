#!/usr/bin/env node
'use strict';

const assert = require('assert');
const fs = require('fs');
const path = require('path');
const { chromium } = require('playwright-core');

const htmlPath = path.resolve(process.argv[2] || 'presentation/backmux-presentation.html');
const shotDir = process.argv[3] ? path.resolve(process.argv[3]) : null;
const executablePath = process.env.CHROMIUM || undefined;

const EXPECTED = [
  {
    idx: 0,
    name: '1. Backmux Platform',
    view: 'classic',
    preset: null,
    seekFrac: 0.85,
    mustContain: ['Terminal platform', 'Editor pages', 'Agents & MCP'],
    shot: 'scene1-classic-crt.png',
  },
  {
    idx: 1,
    name: '2. Write, Run & Editor Pages',
    view: 'wide',
    preset: null,
    seekFrac: 0.88,
    scanRange: [0.75, 0.98],
    mustContain: ['Edit process record: app_demo', '! not a folder:'],
    shot: 'scene2-wide-crt-editor.png',
  },
  {
    idx: 2,
    name: '3. Agents, ACP & MCP',
    view: 'lcd',
    preset: 'ark',
    seekFrac: 0.85,
    mustContain: ['SCENE 3', 'access.self', 'policy.list', 'scripted ACP fixture', 'Received 6 × 7 = 42'],
    shot: 'scene3-lcd-ark-agents.png',
  },
  {
    idx: 3,
    name: '4. Scripting & Automation',
    view: 'terminal',
    preset: null,
    seekFrac: 0.85,
    mustContain: ['SCENE 4', 'process.launch', 'delivery=sent', '385', 'logs.read', 'process.end'],
    shot: 'scene4-terminal-scripting.png',
  },
  {
    idx: 4,
    name: '5. Remote Systems',
    view: 'studio',
    preset: null,
    seekFrac: 0.85,
    mustContain: ['SCENE 5', 'remote add lab', 'REMOTE-OK  sum=42', 'Peer home'],
    shot: 'scene5-studio-remote.png',
  },
  {
    idx: 5,
    name: '6. Recording & Offline Export',
    view: 'lcd',
    preset: 'wide34',
    seekFrac: 0.95,
    scanRange: [0.85, 0.99],
    mustContain: ['[EXPORT-READY] Offline HTML verified'],
    shot: 'scene6-lcd-ultrawide-export.png',
  },
];

(async () => {
  if (shotDir) fs.mkdirSync(shotDir, { recursive: true });
  const browser = await chromium.launch({
    executablePath,
    headless: true,
    args: ['--no-sandbox', '--use-gl=angle', '--use-angle=swiftshader'],
  });
  const errors = [];
  try {
    // PASS 1: Untouched automatic orchestration verification (NO takeControl / NO manual setScene).
    const autoPage = await browser.newPage({ viewport: { width: 1280, height: 800 } });
    autoPage.on('pageerror', (e) => errors.push(`auto pageerror: ${e.message}`));
    autoPage.on('console', (m) => {
      if (m.type() === 'error') errors.push(`auto console.error: ${m.text()}`);
    });

    await autoPage.goto('file://' + htmlPath, { waitUntil: 'load' });
    await autoPage.waitForFunction(() => Boolean(window.THPlayer && window.THPlayer.first()), null, { timeout: 10000 });

    const autoInit = await autoPage.evaluate(() => {
      const p = window.THPlayer.first();
      const s = p.getState();
      const presEl = document.querySelector('[data-th-presentation]');
      const pres = presEl ? JSON.parse(presEl.textContent) : null;
      return {
        state: s,
        chapters: p.getChapters(),
        views: p.getViews(),
        pres,
      };
    });

    assert.strictEqual(autoInit.chapters.length, 6, `expected 6 chapters, got ${autoInit.chapters.length}`);
    for (const v of ['terminal', 'classic', 'studio', 'wide', 'lcd']) {
      assert(autoInit.views.includes(v), `missing view ${v} in ${autoInit.views}`);
    }
    assert.strictEqual(autoInit.state.view, 'classic', `expected initial auto view classic, got ${autoInit.state.view}`);
    assert.strictEqual(autoInit.state.crt, true, 'expected CRT enabled during automatic crt-power-on');
    assert.strictEqual(autoInit.state.orchestrating, true, 'expected orchestrating=true on initial load');
    assert.strictEqual(autoInit.state.playing, false, 'expected autoplay:false to hold playback during 2.0s CRT warm-up');

    // Verify CRT power-on ramps smoothly from partial beam to full power, and play begins after 2.0s.
    await autoPage.waitForTimeout(450);
    const midWarm = await autoPage.evaluate(() => window.THPlayer.first().getState());
    if (shotDir) {
      await autoPage.screenshot({ path: path.join(shotDir, 'scene0-crt-power-on.png') });
    }
    assert(midWarm.crtParams.power > 0.01 && midWarm.crtParams.power < 0.99,
      `expected mid-warmup power in (0.01, 0.99), got ${midWarm.crtParams.power}`);

    await autoPage.waitForTimeout(1850);
    const postWarm = await autoPage.evaluate(() => window.THPlayer.first().getState());
    assert(postWarm.crtParams.power >= 0.95, `expected power >= 0.95 after 2.0s warm-up, got ${postWarm.crtParams.power}`);
    assert.strictEqual(postWarm.playing, true, 'expected automatic play cue at t=2.0s to start playback');

    // Observe the UNTOUCHED initial player in real time (zero orchestrate/tick/takeControl/setScene)
    // all the way through every chapter transition until automatic handoff completes.
    const maxWaitMs = Math.ceil((autoInit.chapters[autoInit.chapters.length - 1].end + 8.0) * 1000);
    const autoTrace = await autoPage.evaluate((timeoutMs) => {
      return new Promise((resolve) => {
        const p = window.THPlayer.first();
        const start = performance.now();
        const samples = [];
        let lastKey = '';
        function record() {
          const st = p.getState();
          const key = `${st.chapter}|${st.view}|${st.lcd ? st.lcd.preset : ''}|${st.playing}|${st.orchestrating}`;
          if (key !== lastKey || samples.length === 0) {
            lastKey = key;
            samples.push({
              wallSec: Number(((performance.now() - start) / 1000).toFixed(2)),
              chapter: st.chapter,
              elapsed: Number((st.elapsed ?? 0).toFixed(2)),
              view: st.view,
              preset: st.lcd ? st.lcd.preset : null,
              power: Number((st.crtParams?.power ?? 1).toFixed(3)),
              playing: st.playing,
              orchestrating: st.orchestrating,
            });
          }
          if (!st.orchestrating || (performance.now() - start) >= timeoutMs) {
            resolve({
              samples,
              finalState: st,
              timedOut: st.orchestrating,
              wallSec: Number(((performance.now() - start) / 1000).toFixed(2)),
            });
            return;
          }
          requestAnimationFrame(record);
        }
        requestAnimationFrame(record);
      });
    }, maxWaitMs);

    assert.strictEqual(autoTrace.timedOut, false, `untouched real-time playback did not reach handoff within ${maxWaitMs}ms`);
    const observedViews = [...new Set(autoTrace.samples.map((s) => s.view))];
    for (const v of ['classic', 'wide', 'lcd', 'terminal', 'studio']) {
      assert(observedViews.includes(v), `untouched real-time playback never reached view ${v}; saw ${observedViews}`);
    }
    const observedPresets = [...new Set(autoTrace.samples.map((s) => s.preset).filter(Boolean))];
    for (const pr of ['ark', 'wide34']) {
      assert(observedPresets.includes(pr), `untouched real-time playback never reached LCD preset ${pr}; saw ${observedPresets}`);
    }
    const observedChapters = [...new Set(autoTrace.samples.map((s) => s.chapter))];
    for (let i = 0; i < 6; i++) {
      assert(observedChapters.includes(i), `untouched real-time playback never entered chapter ${i}; saw ${observedChapters}`);
    }
    assert.strictEqual(autoTrace.finalState.orchestrating, false, 'orchestrating remained true after automatic handoff');
    await autoPage.close();

    // PASS 2: Deterministic chapter content, interactive control & screenshot verification.
    const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
    page.on('pageerror', (e) => errors.push(`manual pageerror: ${e.message}`));
    page.on('console', (m) => {
      if (m.type() === 'error') errors.push(`manual console.error: ${m.text()}`);
    });

    await page.goto('file://' + htmlPath, { waitUntil: 'load' });
    await page.waitForFunction(() => Boolean(window.THPlayer && window.THPlayer.first()), null, { timeout: 10000 });

    const chapters = await page.evaluate(() => window.THPlayer.first().getChapters());
    const report = [];
    for (const exp of EXPECTED) {
      const ch = chapters[exp.idx];
      assert.strictEqual(ch.name, exp.name, `chapter ${exp.idx} name mismatch: ${ch.name}`);
      const dur = ch.end - ch.start;
      assert(dur > 0.2, `chapter ${exp.idx} duration too short: ${dur}`);

      const info = await page.evaluate(({ idx, view, preset, start, dur, seekFrac, scanRange, mustContain }) => {
        const p = window.THPlayer.first();
        p.takeControl();
        p.setParams({ power: 1 }, 0);
        const ok = p.goToChapter(idx);
        const readRows = () => {
          const rows = [];
          for (let r = 0; r < 60; r++) {
            const line = p.getRowText(r);
            if (line === null) break;
            rows.push(line);
          }
          return rows;
        };
        let chosenT = start + dur * seekFrac;
        let rows = [];
        if (scanRange) {
          let found = false;
          for (let f = scanRange[0]; f <= scanRange[1]; f += 0.02) {
            const candT = start + dur * f;
            p.seek(candT);
            const candRows = readRows();
            const txt = candRows.join('\n');
            if (mustContain.every((needle) => txt.includes(needle))) {
              chosenT = candT;
              rows = candRows;
              found = true;
              break;
            }
          }
          if (!found) {
            p.seek(chosenT);
            rows = readRows();
          }
        } else {
          p.seek(chosenT);
          rows = readRows();
        }
        if (view === 'lcd') {
          p.setScene({ view: 'lcd', preset: preset || 'ark', mode: 'manual', angle: 0, tilt: 0, zoom: 0.12, duration: 0 });
        } else {
          p.setScene({ view, angle: 0, tilt: 0, zoom: view === 'terminal' ? 0 : 0.12, duration: 0 });
        }
        return { ok, chosenT, state: p.getState(), rows, rowCount: rows.length };
      }, {
        idx: exp.idx,
        view: exp.view,
        preset: exp.preset,
        start: ch.start,
        dur,
        seekFrac: exp.seekFrac,
        scanRange: exp.scanRange || null,
        mustContain: exp.mustContain,
      });

      assert.strictEqual(info.ok, true, `goToChapter(${exp.idx}) failed`);
      assert.strictEqual(info.state.view, exp.view, `chapter ${exp.idx} view mismatch`);
      if (exp.preset) {
        assert.strictEqual(info.state.lcd && info.state.lcd.preset, exp.preset, `chapter ${exp.idx} preset mismatch`);
      }
      const screenText = info.rows.join('\n');
      for (const needle of exp.mustContain) {
        assert(
          screenText.includes(needle),
          `chapter ${exp.idx} (${exp.name}) missing "${needle}" at t=${(ch.start + dur * exp.seekFrac).toFixed(2)}s.\nScreen:\n${screenText}`
        );
      }
      await page.waitForTimeout(250);
      if (shotDir) {
        await page.screenshot({ path: path.join(shotDir, exp.shot) });
      }
      report.push({
        chapter: exp.idx + 1,
        name: exp.name,
        durationSec: Number(dur.toFixed(2)),
        view: exp.view,
        preset: exp.preset,
        rows: info.rowCount,
        matched: exp.mustContain,
      });
    }

    // Verify Scene 2 shows split pane: nano code on left AND BACKMUX_RUN_OK output on right.
    const ch1 = chapters[1];
    const splitCheck = await page.evaluate(({ start, end }) => {
      const p = window.THPlayer.first();
      p.goToChapter(1);
      for (let f = 0.20; f <= 0.78; f += 0.03) {
        p.seek(start + (end - start) * f);
        let text = '';
        for (let r = 0; r < 40; r++) {
          const line = p.getRowText(r);
          if (line === null) break;
          text += line + '\n';
        }
        if (text.includes('GNU nano') && text.includes('sum= 91')) {
          return { found: true, frac: Number(f.toFixed(2)) };
        }
      }
      return { found: false };
    }, { start: ch1.start, end: ch1.end });
    assert(splitCheck.found, 'Scene 2 did not show GNU nano and computed runtime output (sum= 91) side by side');
    if (shotDir) {
      await page.evaluate(({ t }) => {
        const p = window.THPlayer.first();
        p.seek(t);
        p.setScene({ view: 'wide', angle: 0, tilt: 0, zoom: 0.14, duration: 0 });
      }, { t: ch1.start + (ch1.end - ch1.start) * splitCheck.frac });
      await page.waitForTimeout(250);
      await page.screenshot({ path: path.join(shotDir, 'scene2a-split-nano-output.png') });
    }

    // Verify Scene 6 captured Record Manager TUI export stages (Clip Selection / HTML Chapters / Save Export).
    const ch5 = chapters[5];
    const exportTui = await page.evaluate(({ start, end }) => {
      const p = window.THPlayer.first();
      p.goToChapter(5);
      const found = { clip: null, chapters: null, save: null };
      for (let f = 0.15; f <= 0.85; f += 0.03) {
        p.seek(start + (end - start) * f);
        let text = '';
        for (let r = 0; r < 40; r++) {
          const line = p.getRowText(r);
          if (line === null) break;
          text += line + '\n';
        }
        if (found.clip === null && text.includes('Clip Selection')) found.clip = Number(f.toFixed(2));
        if (found.chapters === null && text.includes('HTML Chapters')) found.chapters = Number(f.toFixed(2));
        if (found.save === null && text.includes('Save Export')) found.save = Number(f.toFixed(2));
      }
      return found;
    }, { start: ch5.start, end: ch5.end });
    assert(exportTui.clip !== null && exportTui.chapters !== null && exportTui.save !== null,
      `Scene 6 missing TUI export stages: ${JSON.stringify(exportTui)}`);
    if (shotDir) {
      await page.evaluate(({ t }) => {
        const p = window.THPlayer.first();
        p.seek(t);
        p.setScene({ view: 'lcd', preset: 'wide34', mode: 'manual', angle: 0, tilt: 0, zoom: 0.12, duration: 0 });
      }, { t: ch5.start + (ch5.end - ch5.start) * exportTui.save });
      await page.waitForTimeout(250);
      await page.screenshot({ path: path.join(shotDir, 'scene6a-save-export-tui.png') });
    }

    assert.strictEqual(errors.length, 0, `Browser errors:\n${errors.join('\n')}`);
    console.log(JSON.stringify({
      status: 'PASS',
      htmlBytes: fs.statSync(htmlPath).size,
      autoPass: {
        initialPlaying: autoInit.state.playing,
        midWarmPower: Number(midWarm.crtParams.power.toFixed(3)),
        postWarmPower: Number(postWarm.crtParams.power.toFixed(3)),
        postWarmPlaying: postWarm.playing,
        observedViews,
        observedPresets,
        observedChapters,
        wallSec: autoTrace.wallSec,
        handoffCompleted: !autoTrace.finalState.orchestrating,
      },
      splitNanoAtFrac: splitCheck.frac,
      exportTuiFracs: exportTui,
      chapters: report,
    }, null, 2));
  } finally {
    await browser.close();
  }
})().catch((err) => {
  console.error('verify_presentation FAIL:', err);
  process.exit(1);
});
