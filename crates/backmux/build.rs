//! Watch embedded Monty recipe scripts for rebuilds.
fn main() {
    println!("cargo:rerun-if-changed=../../scripts/recipes");
}
