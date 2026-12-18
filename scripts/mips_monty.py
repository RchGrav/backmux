"""Prepare an isolated Cargo path override for Monty on 32-bit MIPS."""

import json
from pathlib import Path
import shutil
import sys


# Monty 1.7 caches immutable string hashes using AtomicU64. MIPS32 lacks
# 64-bit atomics. OnceLock publishes the same Copy value once per slot.
# Keep Cargo's registry and the locked sources for other targets intact.
out = Path(sys.argv[1])
packages = json.load(sys.stdin)["packages"]
monty, = (p for p in packages if p["name"] == "monty")
if monty["version"] != "1.7.0":
    sys.exit("Check whether the new Monty hash cache still needs the MIPS override.")
source = Path(monty["manifest_path"]).parent
copy = out / "monty"
shutil.copytree(source, copy)
path = copy / "src/hash.rs"
text = path.read_text()
start = text.index("/// Per-slot lazy `static` hash table.")
end = text.index("/// Per-slot lazy hashes for ASCII IDs", start)
text = text[:start] + """pub(crate) struct LazyHashTable<const N: usize> {
    cells: [OnceLock<HashValue>; N],
}

impl<const N: usize> LazyHashTable<N> {
    pub const fn new() -> Self {
        Self { cells: [const { OnceLock::new() }; N] }
    }

    #[inline]
    pub fn get_or_compute(&self, index: usize, compute: impl FnOnce() -> HashValue) -> HashValue {
        *self.cells[index].get_or_init(compute)
    }
}

""" + text[end:]
path.write_text(text.replace("sync::atomic::{AtomicU64, Ordering}", "sync::OnceLock"))
(out / "config.toml").write_text("paths = " + json.dumps([str(copy.resolve())]) + "\n")
