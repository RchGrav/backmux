# Third-party components

| Component | Role | Source or license |
| --- | --- | --- |
| libvterm | Terminal emulation | [Source and license](libvterm/) |
| GNU Unifont | Glyphs for screen images | [Font data and license](unifont/) |
| Noto Emoji | Emoji glyphs for screen images | [Font data and license](noto-emoji/) |
| fzstd | Reading compressed chunks in the exported HTML page. It is in libth: `crates/libth/web/fzstd.js` | [License](../crates/libth/third_party/fzstd/LICENSE), version 0.1.1 |
| Zstandard | Recording compression | [License texts](zstd/), versions in [Cargo.lock](../Cargo.lock) |
| crossterm | Terminal input for `backmux interface`; 0.28.1 with one fix, see [BACKMUX.md](crossterm/BACKMUX.md) | [MIT license](crossterm/LICENSE) |
| Rust libc | C library bindings | [MIT license](rust-libc/LICENSE-MIT), version in [Cargo.lock](../Cargo.lock) |
| musl | C library in musl release builds | [Copyright and license](musl/COPYRIGHT) |
| LLVM libunwind | Unwinder in musl release builds | [License](llvm-libunwind/LICENSE.TXT) |
