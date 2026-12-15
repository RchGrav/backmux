# Offline player demo

![Wide monitor showing the sample clip at an angle](preview.jpg)

Open [nyan.html](nyan.html) on GitHub, click **Download raw file**, then
open the saved file in a browser. The recording, player and artwork are all
inside it. The demo loops a 34-second clip rebuilt from the visible terminal
cells of the supplied recording at 16 frames per second.

[pivot.html](pivot.html) is a 12-second demo made with the libth recorder.
A pointer crosses the screen, presses, drags down a column and releases.
The second chapter switches to a tall recording. The 55″ display raises
and rotates, then returns to landscape on the next loop. Turn off **OSD**
in Settings to suppress the green rotation cue.

Drag the monitor horizontally to see either side. Use the magnifier with
a plus to move in to the glass and back out again. The display icon switches
between Terminal, Classic, Studio, Wide, CRT Auto and LCD. Open Settings for finer control
over the angle, zoom and signal. Wheel through recorded history on the image.

In **Settings**, drag **Jog** left to reverse or right to play forward.
The center pauses. Move just past center for 0.0001×. The wide zones at
−1× and +1× hold normal speed. Both ends reach 100×. Below 0.01× the
clock shows elapsed time to six decimal places.

## Choose what to ship

```sh
backmux manager export NAME html small.html --views terminal --no-filter --no-pointer
backmux manager export NAME html wide.html --views terminal,wide --aspect 16:9
```

On the same [input](nyan.th5), using the libth exporter with default playback
settings, the complete files measured as follows.

| Included views | Search | Pointer | HTML bytes |
| --- | --- | --- | ---: |
| Terminal | Off | Off | 69,645 |
| Terminal | Off | On | 73,581 |
| Terminal | On | On | 84,807 |
| Terminal and Classic | On | On | 105,323 |
| All five | On | On | 115,312 |

These are whole files, including the recording. The raw source costs for
the optional pointer, LCD and live client are 9,239, 14,604 and 30,920
bytes respectively. The live client requires `--stream` and a host
transport. Both demos work offline.

The demo also includes a [starting camera position](scene.json), autoplay
and looping. To rebuild it from the repository root with the libth submodule
checked out, run

```sh
cargo run --locked --release -p libth --example th -- export player-demo/nyan.th5 \
  --views all --aspect 16:9 --loop --autoplay --presentation player-demo/scene.json \
  -o player-demo/nyan.html
```

## Build a chapter list

In Record Manager, choose a range with `x` and add it with `a`. In the list,
press `r` to rename it or leave the name blank for automatic numbering.
Use `a` to choose another recording, `c` for the latest mux capture, `+`
and `-` to reorder, Delete to remove and Enter to save. Use `l` from clip
selection to reopen the list. To reproduce the pivot demo from the root,
run the following with the libth submodule checked out.

```sh
mkdir -p target/demo
cargo run -p libth --example pointer -- target/demo
cargo run -p libth --example th -- export target/demo/landscape.th5 --chapter 'Mouse path' \
  --clip target/demo/portrait.th5 --chapter 'Portrait' --loop --autoplay --no-crt \
  --views terminal,lcd --presentation player-demo/pivot.json -o player-demo/pivot.html
```

## Embed and direct a scene

```html
<iframe src="nyan.html" title="Terminal recording" width="800" height="600" allowfullscreen></iframe>
```

Inside the player document, or after inserting a libth HTML fragment at page
load, each recording has its own controller. For example, turn the monitor
and then move back to a centered close-up.

```js
const player = document.querySelector('[data-th-recording]').thPlayer
player.setScene({view: 'classic', angle: 32, zoom: 0, duration: 0.6})
setTimeout(() => player.setScene({angle: 0, zoom: 1, duration: 0.8}), 2000)
```

The chapter menu and scrub bar share one clock. `seek` uses global seconds
and `goToChapter` uses a zero-based index. A host can replace a hardware
action and later restore it.

```js
const p = THPlayer.first()
p.setScene({view:'lcd', preset:'ark', mode:'transition', reveal:true, osd:false})
const restore = p.bind('power', () => p.goToChapter((p.getState().chapter + 1) % p.getChapters().length))
// Call restore() to return the power button to the monitor.
```

In LCD Manual mode, drag the center to turn or tilt the display and
drag the stand to lift it. On 16:9 panels, drag along either side edge
to pivot. Try `p.setScene({mode:'manual', pivot:90, content:-90, radius:1000, height:170, tilt:8, duration:1})`.
Radius and height use millimeters. A radius of zero makes the panel flat.
Auto picks a preset for the recorded grid. Transition mode keeps a 16:9
panel and turns it for portrait. Use `view:'auto'` for automatic CRT cuts.
On Studio, drag the dials for brightness, contrast, saturation and vertical
hold. Any control can be remapped by its `data-hw` name.

To run the browser checks with Playwright and Chromium installed, use
`CHROMIUM=/usr/bin/chromium node tests/check_html_views.cjs player-demo/nyan.html`
and `CHROMIUM=/usr/bin/chromium node tests/check_html_chapters.cjs`.
