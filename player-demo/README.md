# Offline player demo

Start with [record-manager.html](record-manager.html) to watch the export process or [regions.html](regions.html) to try the controls. Open the file on GitHub, click **Download raw file** and open the saved file in a browser. Each demo works offline, including the recording, controls, player and artwork.

| File | What to try | HTML bytes |
| --- | --- | ---: |
| [record-manager.html](record-manager.html) | Watch Backmux assemble and export two named chapters. Jump to 13 seconds for Save Export. | 71,911 |
| [regions.html](regions.html) | Click either pane and scroll it. Click the header to restore zoom. Right-click the left pane at five seconds, type `0004 capture frame` and press Enter. The second chapter shows terminal history. | 121,801 |
| [pivot.html](pivot.html) | Watch the pointer arc toward the first row, press, drag and release. At six seconds the LCD rises and turns to portrait. Drag the center to change height. | 98,529 |
| [nyan.html](nyan.html) | Use the display button to switch between Terminal, Classic, Studio, Wide, CRT Auto and LCD. Try the physical controls on each monitor. | 123,021 |

The walkthrough records the real Record Manager with two test jobs and scripted keystrokes. Regions and Pivot use synthetic data written by the libth Format 6 recorder. Nyan loops a 34-second clip rebuilt from visible terminal cells in the supplied recording at 16 frames per second. The [player specification](https://github.com/RchGrav/libth/blob/dfce0194a1ab0bd742d1a99312475a0b32f5a52a/PLAYER.md) covers export, controls, history, input, scripting and limitations.

![Two independent panes, with the left pane scrolled back five rows](panes.jpg)

## Record your mouse in Backmux

1. Press **Ctrl-Space**, then uppercase **R**. Move, click and drag anywhere in the mux. Both capture modes include movement with no button held.
2. Repeat **Ctrl-Space R** to include effects. Repeat it once more to stop.
3. Press **Ctrl-Space r** to open Record Manager. Select a recorded session and press **x**. In Clip Selection, press **c** to add the latest mux capture.
4. Press **Enter** on the chapter list. Keep **Pointer** checked in Save Export, type a name and press **Enter**.

A recording of one pane includes only mouse input sent to its program. Use the mux capture to follow the pointer between panes.

The recorder keeps one pointer position per active 62.5 ms beat. A press and release at the same cell within a beat form one click. The click stays at that cell. A later move or click takes the next available beat. The player draws a cubic Bézier curve between positions and shows the click at the end of its beat.

The page includes its own player. Export the recording again to use a newer player. A new export cannot restore input that the original capture missed.

## Export in Backmux

1. Press **Ctrl-Space**, then **r** to open Record Manager. Select a recording and press **x**.
2. Keep the whole run or use **Space** to switch endpoints and the arrows to trim. For one clip, press **Enter**, choose **HTML**, then press **Enter**.
3. For multiple clips, press **a** in Clip Selection. In HTML Chapters, use **r** to rename and **Enter** to apply. Press **a** to choose another recording, then **x** and **a** to add its range. Use **c** for the latest mux capture, **+** or **−** to reorder, and **Delete** to remove. Press **Enter** on the list to continue.
4. In **Save Export**, type the name before `.html`. Use **Tab** to move between fields and **Space** to toggle choices. Press **Enter** to save.

Use at least 54 columns and 20 available rows to see all options. **Include with terminal** selects displays, search, recorded pointer playback and the live client. Leave the live client off for offline playback. **CRT view** sets the starting view.

## Inspect the displays

The images link to the saved browser captures. The first pair uses the same recording time, −26° swivel and 8° pitch. Classic now tilts on a fixed base. Wide and Studio stay planted while the camera moves. The screenshots are separate from the exported HTML.

| Earlier Classic | Current Classic |
| --- | --- |
| [![Previous shell](before.jpg)](before.jpg) | [![Current shell](classic.jpg)](classic.jpg) |
| **Wide** | **Studio** |
| [![Wide CRT](preview.jpg)](preview.jpg) | [![Studio CRT](studio.jpg)](studio.jpg) |
| **Curved LCD** | **Portrait LCD** |
| [![Curved LCD](panel.jpg)](panel.jpg) | [![Portrait LCD](portrait.jpg)](portrait.jpg) |

Wheel to zoom around the pointer, from 0.5× to 4×. Click a scrolling pane to give it the wheel. Click outside it to zoom again. The magnifier doubles the default scale or resets the zoom. Manual tilt and rotation keep the same camera distance. Raise the LCD for clearance before a full turn.

In **Settings**, drag **Jog** left to reverse or right to play forward.
The center pauses. Move just past center for 0.0001×. The wide zones at
−1× and +1× hold normal speed. Both ends reach 100×. Below 0.01× the
clock shows elapsed time to six decimal places.

## Compare file sizes

```sh
backmux manager export NAME html small.html --views terminal --no-filter --no-pointer
backmux manager export NAME html wide.html --views terminal,wide --aspect 16:9
```

On the same [input](nyan.th5), using the libth exporter with default playback
settings, the complete files measured as follows.

| Included views | Search | Pointer | HTML bytes |
| --- | --- | --- | ---: |
| Terminal | Off | Off | 71,513 |
| Terminal | Off | On | 76,229 |
| Terminal | On | On | 87,499 |
| Terminal and Classic | On | On | 110,127 |
| All five | On | On | 122,772 |

These are whole files, including the recording. The raw source costs for
the optional pointer, LCD and live client are 9,815, 20,430 and 30,920
bytes respectively. All monitor views share 890 source bytes for the buttons. A terminal-only export omits them. The live client requires `--stream` and a host
transport. The screenshots add zero bytes to the exports.

The nyan demo also includes a [starting camera position](scene.json), autoplay
and looping. To rebuild it from the repository root with the libth submodule
checked out, run

```sh
cargo run --locked --release -p libth --example th -- export player-demo/nyan.th5 \
  --views all --aspect 16:9 --loop --autoplay --presentation player-demo/scene.json \
  -o player-demo/nyan.html
```

## Rebuild the chapter examples

To reproduce the pivot demo from the root,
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
node tests/check_crt_ground.cjs
node tests/check_html_surface.cjs
node tests/check_html_chapters.cjs
node tests/check_html_views.cjs player-demo/nyan.html
node tests/check_player_controls.cjs
```
