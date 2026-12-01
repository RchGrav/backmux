(() => {
    const root = document.currentScript.parentElement;
    const selectors = ['figure', '[data-frame]', 'canvas', '[data-cursor]', 'button',
        'select', 'input', 'output', '[role=status]'];
    const [stage, frame, canvas, cursor, button, speed, seek, time, status] =
        selectors.map(selector => root.querySelector(selector));
    const ctx = canvas.getContext('2d');
    const utf8 = new TextDecoder();
    const bytes = base64 => Uint8Array.from(atob(base64), character => character.charCodeAt(0));
    const cssColor = rgb => '#' + rgb.toString(16).padStart(6, '0');
    const theme = bytes(root.querySelector('[data-palette]').textContent);
    const rgb = i => cssColor((theme[i] << 16) | (theme[i + 1] << 8) | theme[i + 2]);
    const palette = Array.from({length: 256}, (_, i) => rgb(6 + i * 3));
    const foreground = rgb(0);
    const background = rgb(3);
    root.style.setProperty('--terminal-bg', background);
    let wasm, viewport, elapsed = 0, duration = 0, last = 0, playing = false;
    let animation = 0;

    function color(value, defaultColor) {
        if (value === 0x02000000) return defaultColor;
        if (value & 0x01000000) return palette[value & 255];
        return cssColor(value);
    }

    function readViewport() {
        const ptr = wasm.viewport();
        const length = wasm.viewport_length();
        const memory = wasm.memory.buffer;
        const data = new DataView(memory, ptr, length);
        const [cols, rows, x, y] = [0, 2, 4, 6].map(i => data.getUint16(i, true));
        const shape = data.getUint8(8);
        const visible = data.getUint8(9);
        const blink = data.getUint8(10);
        const cells = [];
        for (let index = 11; index < length;) {
            const flags = data.getUint8(index + 8);
            const underline = data.getUint8(index + 9);
            const width = data.getUint8(index + 10);
            const size = data.getUint16(index + 11, true);
            let fg = color(data.getUint32(index, true), foreground);
            let bg = color(data.getUint32(index + 4, true), background);
            if (flags & 16) [fg, bg] = [bg, fg];
            const text = size ? utf8.decode(new Uint8Array(memory, ptr + index + 13, size)) : '';
            cells.push({fg, bg, flags, underline, width, text});
            index += 13 + size;
        }
        return {cols, rows, x, y, shape, visible, blink, cells};
    }

    ctx.font = '100px monospace';
    const cellRatio = ctx.measureText('M').width / 120;

    function draw() {
        if (!viewport) return;
        const {cols, rows, cells} = viewport;
        const height = Math.min(stage.clientHeight / rows, stage.clientWidth / (cols * cellRatio));
        if (!height) return;
        const width = height * cellRatio;
        const ratio = window.devicePixelRatio || 1;
        frame.style.width = cols * width + 'px';
        frame.style.height = rows * height + 'px';
        const pixelsWide = Math.max(1, Math.round(cols * width * ratio));
        const pixelsHigh = Math.max(1, Math.round(rows * height * ratio));
        if (canvas.width !== pixelsWide) canvas.width = pixelsWide;
        if (canvas.height !== pixelsHigh) canvas.height = pixelsHigh;
        ctx.setTransform(pixelsWide / (cols * width), 0, 0, pixelsHigh / (rows * height), 0, 0);
        ctx.textBaseline = 'middle';
        ctx.fillStyle = background;
        ctx.fillRect(0, 0, cols * width, rows * height);
        // Paint all backgrounds before glyphs so a wide glyph can draw
        // across the continuation cell.
        cells.forEach(({bg}, index) => {
            if (bg === background) return;
            ctx.fillStyle = bg;
            ctx.fillRect(index % cols * width, Math.floor(index / cols) * height, width, height);
        });
        cells.forEach(({fg, flags, underline, width: columns, text}, index) => {
            if (!columns || flags & 32 || (!text && !underline && !(flags & 192))) return;
            const x = index % cols * width;
            const y = Math.floor(index / cols) * height;
            ctx.fillStyle = fg;
            ctx.globalAlpha = flags & 2 ? 0.6 : 1;
            ctx.font = `${flags & 4 ? 'italic ' : ''}${flags & 1 ? 'bold ' : ''}${height / 1.2}px monospace`;
            if (text) ctx.fillText(text, x, y + height / 2, columns * width);
            const line = Math.max(1 / ratio, height / 16);
            if (underline) ctx.fillRect(x, y + height - 2 * line, columns * width, line);
            if (flags & 64) ctx.fillRect(x, y + height / 2, columns * width, line);
            if (flags & 128) ctx.fillRect(x, y + line, columns * width, line);
        });
        ctx.globalAlpha = 1;
    }

    function drawCursor() {
        const {cols, rows, x, y, shape, visible, blink} = viewport;
        cursor.hidden = !visible || x >= cols || y >= rows || (blink && elapsed % 1 >= 0.5);
        Object.assign(cursor.style, {
            left: 100 * x / cols + '%',
            top: (y + (shape === 1 ? 0.85 : 0)) * 100 / rows + '%',
            width: (shape === 2 ? 15 : 100) / cols + '%',
            height: (shape === 1 ? 15 : 100) / rows + '%',
        });
    }

    function update() {
        const changed = wasm.seek_recording(BigInt(Math.round(elapsed * 1e9)));
        if (changed < 0) throw new Error('Cannot read recording');
        if (changed) {
            viewport = readViewport();
            draw();
        }
        drawCursor();
        seek.value = elapsed;
        time.value = elapsed.toFixed(2) + ' / ' + duration.toFixed(2) + ' s';
    }

    function stop() {
        playing = false;
        cancelAnimationFrame(animation);
        button.textContent = 'Play';
    }

    function fail(error) {
        stop();
        seek.disabled = speed.disabled = button.disabled = true;
        status.hidden = false;
        status.textContent = 'Could not play this recording.';
        console.error(error);
    }

    function tick(now) {
        try {
            elapsed = Math.max(0, Math.min(duration, elapsed + (now - last) / 1000 * Number(speed.value)));
            last = now;
            update();
            if (elapsed === 0 || elapsed === duration) stop();
            if (playing) animation = requestAnimationFrame(tick);
        } catch (error) {
            fail(error);
        }
    }

    button.onclick = () => {
        if (playing) {
            stop();
            return;
        }
        if (elapsed === duration && Number(speed.value) > 0) elapsed = 0;
        if (elapsed === 0 && Number(speed.value) < 0) elapsed = duration;
        last = performance.now();
        playing = true;
        button.textContent = 'Pause';
        animation = requestAnimationFrame(tick);
    };
    seek.oninput = () => {
        stop();
        elapsed = Number(seek.value);
        try { update(); } catch (error) { fail(error); }
    };
    new ResizeObserver(draw).observe(stage);

    async function load() {
        const blocks = root.querySelectorAll('[data-archive-block]');
        const blockSize = 49152;
        const size = (blocks.length - 1) * blockSize + Number(blocks[blocks.length - 1].dataset.archiveBlock);
        const cache = new Map();
        const imports = {
            env: {
                read_archive(offset, ptr, count) {
                    let at = Number(offset);
                    const target = new Uint8Array(wasm.memory.buffer);
                    while (count > 0) {
                        const block = Math.floor(at / blockSize);
                        const local = at % blockSize;
                        let data = cache.get(block);
                        if (!data) {
                            if (cache.size === 16) cache.delete(cache.keys().next().value);
                            data = bytes(blocks[block].textContent);
                        }
                        cache.delete(block);
                        cache.set(block, data);
                        const copied = Math.min(data.length - local, count);
                        if (copied <= 0) return -1;
                        target.set(data.subarray(local, local + copied), ptr);
                        at += copied;
                        ptr += copied;
                        count -= copied;
                    }
                    return 0;
                }
            }
        };
        const compressed = bytes(root.querySelector('[data-decoder]').textContent);
        const stream = new Blob([compressed]).stream().pipeThrough(new DecompressionStream('gzip'));
        const module = await new Response(stream).arrayBuffer();
        wasm = (await WebAssembly.instantiate(module, imports)).instance.exports;
        if (wasm.open_recording(BigInt(size)) !== 0) throw new Error('Invalid terminal history archive');
        duration = Number(wasm.duration_ns()) / 1e9;
        seek.max = duration;
        update();
        status.hidden = true;
        seek.disabled = speed.disabled = button.disabled = duration === 0;
    }
    load().catch(fail);
})();
