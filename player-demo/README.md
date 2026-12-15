# Offline player demo

![Wide monitor showing the sample clip at an angle](preview.jpg)

Open [nyan.html](nyan.html) on GitHub, click **Download raw file**, then
open the saved file in a browser. The recording, player and artwork are all
inside it. The demo loops a 34-second clip rebuilt from the visible terminal
cells of the supplied recording at 16 frames per second.

Drag the monitor horizontally to see either side. Use the magnifier with
a plus to move in to the glass and back out again. The display icon switches
between Terminal, Classic, Studio and Wide. Open Settings for finer control
over the angle, zoom and signal. Wheel through recorded history on the image.

## Choose what to ship

```sh
backmux manager export NAME html small.html --views terminal --no-filter
backmux manager export NAME html wide.html --views terminal,wide --aspect 16:9
```

On the same [input](nyan.th5), using the libth exporter with default playback
settings, the complete files measured as follows.

| Included views | Search | Bytes |
| --- | --- | ---: |
| Terminal | Off | 69,839 |
| Terminal | On | 80,649 |
| Terminal and Classic | On | 99,661 |
| All four | On | 101,950 |

The demo also includes a [starting camera position](scene.json), autoplay
and looping. To rebuild it from the repository root with the libth submodule
checked out, run

```sh
cargo run --locked --release -p libth --example th -- export player-demo/nyan.th5 \
  --views all --aspect 16:9 --loop --autoplay --presentation player-demo/scene.json \
  -o player-demo/nyan.html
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

To run the browser checks with Playwright and Chromium installed, use
`CHROMIUM=/usr/bin/chromium node tests/check_html_views.cjs player-demo/nyan.html`.
