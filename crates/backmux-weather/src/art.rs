//! Read the cropped textures and parent-relative hinges baked by build.rs.
use fluitty_scene_api::rig::{Asset, Part};
use std::collections::BTreeMap;

struct Layer {
    name: &'static str,
    parent: Option<usize>,
    offset: [f32; 3],
    size: [f32; 2],
    pivot: [f32; 2],
    min_pixels: f32,
    extent: [u32; 2],
    rgba: &'static [u8],
    light: &'static [u8],
}

pub(crate) fn rig(species: &str, width: f32, assets: &mut BTreeMap<String, Asset>) -> Vec<Part> {
    let layers: &[Layer] = include!(concat!(env!("OUT_DIR"), "/layers.rs"));
    layers
        .iter()
        .map(|layer| {
            let asset = format!("{species}/{}", layer.name);
            let [w, h] = layer.extent;
            assets.insert(
                asset.clone(),
                Asset::Rgba {
                    width: w,
                    height: h,
                    rgba: layer.rgba.to_vec(),
                    emissive: layer.light.to_vec(),
                },
            );
            Part {
                name: layer.name.into(),
                asset,
                parent: layer.parent,
                offset: layer.offset.map(|v| v * width),
                size: layer.size.map(|v| v * width),
                pivot: layer.pivot,
                min_pixels: layer.min_pixels,
                axis: [0., 0., 1.],
                ..Default::default()
            }
        })
        .collect()
}
