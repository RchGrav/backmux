//! Watch embedded Monty recipe scripts and hybrid font pack for rebuilds.
fn main() {
    println!("cargo:rerun-if-changed=../../scripts/recipes");
    println!("cargo:rerun-if-changed=assets/font_pack.zst");
}
