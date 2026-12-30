//! Bake each vector layer once, at build time, with a transparent gutter.
//! The engine receives only cropped straight-alpha texels and joint transforms.
use resvg::{tiny_skia, usvg};
use std::collections::BTreeMap;
use std::{fmt::Write, fs, path::Path};

const TEXELS: f32 = 0.5; // 256 samples across a 512-unit source, about 5 per near dot
const GUTTER: f32 = 1.0;

struct Layer<'a> {
    name: &'a str,
    parent: Option<&'a str>,
    anchor: [f32; 3],
    emits: bool,
}

fn layers(svg: &str) -> Vec<Layer<'_>> {
    let document = usvg::roxmltree::Document::parse(svg).expect("well-formed rig SVG");
    document
        .root_element()
        .children()
        .filter(|n| n.has_tag_name("g"))
        .map(|node| {
            let attr = |name: &str| {
                node.attributes().find(|a| a.name() == name).map(|a| {
                    let range = a.range_value();
                    &svg[range]
                })
            };
            let name = attr("id").expect("bone id");
            let (x, y) = attr("data-pivot")
                .expect("pivot")
                .split_once(' ')
                .expect("x y");
            Layer {
                name,
                parent: attr("data-parent"),
                anchor: [
                    x.parse().unwrap(),
                    y.parse().unwrap(),
                    attr("data-depth").unwrap().parse().unwrap(),
                ],
                emits: attr("data-emissive") == Some("1"),
            }
        })
        .collect()
}

fn bake(node: &usvg::Node, layer: &Layer, unit: f32, dst: &Path) -> ([u32; 2], [f32; 2], [f32; 2]) {
    let bounds = node.abs_layer_bounding_box().expect("nonempty artwork");
    let [x, y, _] = layer.anchor;
    let left = bounds.left().min(x) - GUTTER / TEXELS;
    let top = bounds.top().min(y) - GUTTER / TEXELS;
    let width = ((bounds.right().max(x) - left) * TEXELS).ceil() as u32 + 1;
    let height = ((bounds.bottom().max(y) - top) * TEXELS).ceil() as u32 + 1;
    let mut pix = tiny_skia::Pixmap::new(width, height).expect("bounded part dimensions");
    let transform = tiny_skia::Transform::from_scale(TEXELS, TEXELS)
        .pre_translate(bounds.left() - left, bounds.top() - top);
    resvg::render_node(node, transform, &mut pix.as_mut()).expect("visible part");
    let mut rgba = Vec::with_capacity(pix.data().len());
    // FluiTTY adds emission to all channels. Keep coloured lights below white clipping.
    let divisor = if layer.name.ends_with("strobe") { 2 } else { 7 };
    let mut emissive = Vec::new();
    for px in pix.pixels() {
        let c = px.demultiply();
        rgba.extend([c.red(), c.green(), c.blue(), c.alpha()]);
        if layer.emits {
            emissive.push(c.alpha() / divisor);
        }
    }
    let size = [width as f32 * unit / TEXELS, height as f32 * unit / TEXELS];
    let pivot = [(x - left) * unit / size[0], (y - top) * unit / size[1]];
    fs::write(dst.with_extension("rgba"), rgba).unwrap();
    fs::write(dst.with_extension("light"), emissive).unwrap();
    ([width, height], size, pivot)
}

fn rig(species: &str, svg: &str, dir: &Path, code: &mut String) {
    writeln!(code, "{species:?} => &[").unwrap();
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).expect("renderable source");
    let unit = 1. / tree.size().width();
    let mut pending = layers(svg);
    let mut anchors: BTreeMap<&str, (usize, [f32; 3])> = BTreeMap::new();

    // SVG paints rear limbs before the torso. Engine indices require parents first.
    while !pending.is_empty() {
        let next = pending
            .iter()
            .position(|l| l.parent.is_none_or(|id| anchors.contains_key(id)))
            .expect("missing parent or cyclic skeleton");
        let layer = pending.remove(next);
        let [x, y, depth] = layer.anchor;
        let parent = layer.parent.map(|id| anchors[id]);
        let (parent, offset) = match parent {
            Some((idx, [px, py, _])) => {
                (Some(idx), [(x - px) * unit, (py - y) * unit, -depth * unit])
            }
            None => (None, [0.; 3]),
        };
        let name = layer.name;
        let file = format!("{species}-{name}");
        let node = tree.node_by_id(layer.name).expect("visible named layer");
        let (extent, size, pivot) = bake(node, &layer, unit, &dir.join(&file));
        assert!(anchors
            .insert(name, (anchors.len(), layer.anchor))
            .is_none());
        let min_pixels = match layer.name {
            "body" | "near-wing" | "far-wing" | "near-wrist" | "far-wrist" => 0.,
            name if name.contains("eye") => 0.75,
            name if name.ends_with("strobe") => 1.25,
            _ if layer.emits => 0.7,
            _ => 0.45,
        };
        writeln!(
            code,
            r#"Layer {{
            name: {name:?}, parent:{parent:?}, offset:{offset:?}, size:{size:?},
            pivot:{pivot:?}, min_pixels:{min_pixels:?}, extent:{extent:?},
            rgba: include_bytes!("{file}.rgba"), light:include_bytes!("{file}.light")
        }},"#
        )
        .unwrap();
    }
    code.push_str("],\n");
}

fn main() {
    println!("cargo:rerun-if-changed=assets");
    let dir = std::env::var_os("OUT_DIR").unwrap();
    let dir = Path::new(&dir);
    let mut code = String::from("match species {\n");
    let mut files = fs::read_dir("assets")
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    files.sort();
    for file in files {
        if file.extension().is_some_and(|ext| ext == "svg") {
            let name = file.file_stem().unwrap().to_str().unwrap();
            rig(
                name,
                &fs::read_to_string(file.as_path()).unwrap(),
                dir,
                &mut code,
            );
        }
    }
    code.push_str("_=>panic!(\"missing SVG for {species}\"),}");
    fs::write(dir.join("layers.rs"), code).unwrap();
}
