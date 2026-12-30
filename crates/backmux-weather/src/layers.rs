//! The persistent world's material view, including the palette shared by its
//! projected foreground and transmitted background light.
use fluitty_scene_api::{EffectPlan, OpKind, ParamValue, PlanBuilder};
pub fn material_view() -> EffectPlan {
    let mut b = PlanBuilder::new("environment-layers");
    let sink = b.node("visible", OpKind::BlendCompose);
    for (channel, start, tones) in [
        (
            "surface",
            0,
            &[0x26bffa, 0x0798df, 0x072263, 0x9ad8f7, 0xbaf2ff, 0x6dc5f9][..],
        ),
        ("deposits", 6, &[0x9fdeff, 0xbeeeff][..]),
        (
            "discharge",
            8,
            &[0xa2baff, 0x7a5cd8, 0x6e85dc, 0xffd388, 0x262a36, 0x979fd8][..],
        ),
        ("bodies", 0, &[][..]),
        ("particles", 0, &[][..]),
        ("sprites", 0, &[][..]),
    ] {
        let n = b.node(channel, OpKind::MaterialRender);
        b.param(n, "channel", ParamValue::Text(channel.into()));
        for (i, tone) in tones.iter().enumerate() {
            b.param(n, format!("tone{}", start + i), ParamValue::Int(*tone));
        }
        b.bind_current(n, "layer", sink, "layer");
    }
    b.build()
}
