# Third-party components

The application depends on the versions pinned in `Cargo.lock`. Dependency
source and original license texts are available in Cargo's registry packages
or the pinned Git repositories. The Android reader builds its native library
from these sources; it does not package downloaded precompiled native libraries
or proprietary Android SDK libraries.

| Component | Role | License |
| --- | --- | --- |
| winit | Native windows and Android activity | Apache-2.0 |
| wgpu | GPU rendering | Apache-2.0 OR MIT |
| Comrak | CommonMark and GFM parser | BSD-2-Clause |
| dom_smoothie / dom_query | Web article extraction and HTML queries | MIT |
| cssparser / cssparser-macros / selectors / dtoa-short | CSS parsing and selector matching for web articles | MPL-2.0 |
| codex / chinese-number | Numbering patterns and numeral systems for ordered lists | Apache-2.0 (codex), MIT (chinese-number) |
| krilla / krilla-svg / pdf-writer | PDF content, font subsetting and serialization | MIT OR Apache-2.0 |
| Skrifa / read-fonts | OpenType tables and variable-font instances | Apache-2.0 OR MIT |
| subsetter | Font subsetting for embedded text | MIT OR Apache-2.0 |
| Parley / Fontique | Shaping, font matching and Unicode analysis | Apache-2.0 OR MIT |
| ICU4X | Unicode segmentation | Unicode-3.0 |
| hypher | English hyphenation patterns | MIT OR Apache-2.0 |
| RaTeX | LaTeX mathematics parsing and layout | MIT |
| Swash | Glyph rasterization | Apache-2.0 OR MIT |
| tiny-skia | Mathematical path rasterization | BSD-3-Clause |
| pele-rs | Mermaid diagram parsing, layout and SVG output | MIT OR Apache-2.0 OR BSD-3-Clause OR 0BSD |
| notify | Filesystem observation | CC0-1.0 |
| open | Opening links with the system browser | MIT |
| rfd | Native file dialogs | MIT |
| arboard / wl-clipboard-rs | Platform clipboard integration | MIT OR Apache-2.0 |
| jni | Android Java interoperability | MIT OR Apache-2.0 |
| windows-sys | Attaching to the console that launched the reader | MIT OR Apache-2.0 |
| clap | Command-line parsing and help | MIT OR Apache-2.0 |
| nucleo-matcher | Quick-open fuzzy matching | MPL-2.0 |
| zip / tar / flate2 / zstd | Reading the archives a font mirror publishes | MIT (zip), BSD-3-Clause (zstd), MIT OR Apache-2.0 (tar, flate2) |
| sha2 | Verifying a declared font digest | MIT OR Apache-2.0 |
| tokio / tokio-socks | Streaming downloads with a stall timeout, through SOCKS when asked | MIT |
| unicode-segmentation | Grapheme boundaries for reading selections | MIT OR Apache-2.0 |
| tempfile | Atomic settings replacement and tests | MIT OR Apache-2.0 |
| wuff / brotli-decompressor | Optional Web WOFF/WOFF2 decoding | MIT / BSD-3-Clause OR MIT |
| CodeMirror | Web editor state, input and Markdown editing | MIT |
| resvg / usvg | SVG rendering and compile-time parsing of icon sources | Apache-2.0 OR MIT |
| harfrust | OpenType shaping for SVG text | Apache-2.0 OR MIT |
| ttf-parser | OpenType glyph outlines for Mermaid text | Apache-2.0 OR MIT |
| Lucide | Geometry of the `folder-open`, `close`, `minus` and `plus` icons in `assets/ui` | ISC |
| [Visual Studio Code Codicons](https://github.com/microsoft/vscode-codicons/tree/eb2a45d37abba1cbfc55408f76d8936a8c40a76e/src/icons) by Microsoft and contributors | Unmodified `case-sensitive` and `whole-word` SVGs in `assets/ui` | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) |

KaTeX mathematical fonts are embedded by `ratex-katex-fonts`. Their SIL Open
Font License is reproduced in `licenses/KaTeX-OFL.txt`; keep that file with
redistributed binaries. Markview does not bundle the JavaScript KaTeX runtime.
Body/UI fonts are discovered from the operating system and are not distributed
with this repository. Unit tests shape with the pinned Noto subsets under
`crates/markview-layout/tests/fonts`; their SIL Open Font License is reproduced in
`licenses/Noto-OFL.txt`. The WOFF/WOFF2 and collection test fixtures under
`crates/markview-web/tests/fonts` derive from those same Noto subsets. The Lucide icon geometry under `assets/ui` is ISC
licensed; its license is reproduced in `licenses/Lucide-ISC.txt`.
The Codicons license is reproduced in `licenses/Codicons-CC-BY-4.0.txt`.
The Roboto Flex subset under `tests/fixtures/fonts` is test data; its SIL Open
Font License is reproduced in `licenses/RobotoFlex-OFL.txt`.

Before packaging a release, include notices for the complete dependency tree,
not only this architectural summary. `cargo metadata --locked` records that
tree and each crate's declared license.
Android APK builds generate notices for the selected Android targets, exclude
build-only and test-only dependencies, and package the result alongside this
summary, Markview's MIT license and resource license texts in `assets/licenses/`.
Supplementary dependency `NOTICE*` and `COPYRIGHT*` files are retained under
`assets/licenses/dependencies/<name>-<version>/`.

The MPL-2.0 components above are used without modifications. Generated
third-party notices include the MPL-2.0 text and download links to the exact
published source packages, including their original license files.
