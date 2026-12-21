//! Generate the public interface help rows from the command-line help pages.
use std::{env, fs, path::PathBuf};

fn main() {
    let page = "../../src/cli/help/keys/interface-keyboard.txt";
    println!("cargo:rerun-if-changed={page}");
    println!("cargo:rerun-if-changed=../../scripts/recipes");
    let text = fs::read_to_string(page).expect("read interface shortcuts");
    let mut rows = String::from("&[\n");
    for line in text.lines().skip(1) {
        let (key, action) = line.trim().split_once("  ").expect("shortcut and action");
        rows.push_str(&format!(
            "KeyHelpRow {{ key: {key:?}, action: {:?} }},\n",
            action.trim()
        ));
    }
    rows.push_str("]\n");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("interface_shortcuts.rs"), rows).expect("write interface shortcuts");
}
