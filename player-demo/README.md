# Offline player demo

Start with [regions.html](regions.html). Open the file on GitHub, click **Download raw file** and open the saved file in a browser. Each demo works offline, including the recording, controls, player and artwork.

| File | What to try | HTML bytes |
| --- | --- | ---: |
| [regions.html](regions.html) | Scroll the two panes separately. Right-click the left pane at five seconds, type `0004 capture frame` and press Enter. The second chapter shows terminal history. | 118,035 |
| [pivot.html](pivot.html) | Watch the recorded pointer press, select rows and release. At six seconds the LCD rises and turns to portrait. Drag the center to change height. | 93,619 |
| [nyan.html](nyan.html) | Use the display button to switch between Terminal, Classic, Studio, Wide, CRT Auto and LCD. Try the physical controls on each monitor. | 119,519 |

The first two examples use synthetic data written by the libth Format 6 recorder. The third loops a 34-second clip rebuilt from visible terminal cells in the supplied recording at 16 frames per second. The [player specification](https://github.com/RchGrav/libth/blob/898ffce1dcafaaaef54afcbe08b66d545cd41abe/PLAYER.md) covers export, controls, history, input, scripting and limitations.

![Two independent panes, with the left pane scrolled back five rows](panes.jpg)

## Inspect the displays

The images link to the saved browser captures. The first pair uses the same recording time, −13° swivel and 6° pitch. The case now exposes its side at shallow angles and has continuous surfaces between the front, back and base. The screenshots are separate from the exported HTML.

| Earlier Classic | Current Classic |
| --- | --- |
| [![Previous shell](before.jpg)](before.jpg) | [![Current shell](classic.jpg)](classic.jpg) |
| **Wide** | **Studio** |
| [![Wide CRT](preview.jpg)](preview.jpg) | [![Studio CRT](studio.jpg)](studio.jpg) |
| **Curved LCD** | **Portrait LCD** |
| [![Curved LCD](panel.jpg)](panel.jpg) | [![Portrait LCD](portrait.jpg)](portrait.jpg) |

Use the plus magnifier to move to the glass or back out. Open Settings for finer control over the angle, zoom and signal. The wheel scrolls recorded history under the pointer.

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
| Terminal | Off | Off | 70,299 |
| Terminal | Off | On | 74,239 |
| Terminal | On | On | 85,505 |
| Terminal and Classic | On | On | 106,981 |
| All five | On | On | 119,270 |

These are whole files, including the recording. The raw source costs for
the optional pointer, LCD and live client are 9,239, 19,731 and 30,920
bytes respectively. The live client requires `--stream` and a host
transport. The screenshots add zero bytes to the exports.

The nyan demo also includes a [starting camera position](scene.json), autoplay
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

To rebuild the region and terminal chapters, run

```sh
mkdir -p target/demo
cargo run -p libth --example panes -- target/demo
cargo run -p libth --example th -- export target/demo/panes.th5 --chapter 'Independent panes' \
  --clip target/demo/shell.th5 --chapter 'Terminal history' --loop --autoplay --no-crt \
  --views all -o player-demo/regions.html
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
p.setScene({view:'lcd', preset:'ark', mode:'transition', reveal:true})
const restore = p.bind('power', () => p.goToChapter((p.getState().chapter + 1) % p.getChapters().length))
// Call restore() to return the power button to the monitor.
```

Drag the LCD center or stand vertically to change height. On 16:9 panels,
drag along any edge to pivot. Drag across the left or right edge to swivel
and across the top or bottom edge to tilt. Pinch to zoom. The two keys on
the lower bezel control rotation and power. On fixed stands the rotation
key turns the image inside the panel. Try `p.setScene({mode:'manual', pivot:90, content:-90, radius:1000, height:170, tilt:8, duration:1})`.
Radius and height use millimeters. A radius of zero makes the panel flat.
For a side view, try `p.setScene({view:'lcd', preset:'ark', mode:'manual', angle:-39, tilt:12, pivot:90, content:-90})`.
The casing, text and pointer follow the same curve.
Auto picks a preset for the recorded grid. Transition mode keeps a 16:9
panel and turns it for portrait. Use `view:'auto'` for automatic CRT cuts.
On Studio, drag the dials for brightness, contrast, saturation and vertical
hold. Any control can be remapped by its `data-hw` name.

Try these calls in the console of `regions.html` to inspect one pane.

```js
const session = THPlayer.first()
session.seek(5)
session.scrollAt(8, 11, 3)
console.log(session.getRegions(), session.getRowText(5))
```

## Verify the exports

With Playwright Core and Chromium installed, run these from the repository root.

```sh
export CHROMIUM=/usr/bin/chromium
node tests/check_html_surface.cjs
node tests/check_html_chapters.cjs
node tests/check_html_views.cjs player-demo/nyan.html
node tests/check_player_controls.cjs
```
