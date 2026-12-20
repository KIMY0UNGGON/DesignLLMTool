# ttf-parser 0.25.1 (DesignLLMTool fork)

Source: crates.io `ttf-parser` 0.25.1 (https://github.com/harfbuzz/ttf-parser), MIT OR Apache-2.0 (see LICENSE-MIT,
LICENSE-APACHE). Used through `[patch.crates-io]` in the workspace `Cargo.toml`, so `designllm-render` and `rustybuzz` read fonts
with the same patched crate. Only `src/`, the licenses, README and CHANGELOG are kept; the published examples, tests and
dev-dependencies are left out of `Cargo.toml`.

Changes from the published crate:
- `src/tables/cmap/format4.rs` `Subtable4::glyph_index`: a glyph id read from `glyphIdArray` takes `idDelta` modulo 65536, as the
  OpenType cmap format 4 specification says. Why: the published crate added `idDelta` as `i16` and returned `None` for a negative
  result, so every glyph id above 32767 reached through `idRangeOffset` was lost. Batang and Gulim (`batang.ttc`, `gulim.ttc`) map
  their Han ideographs that way (U+4E00 to glyph 34704): the renderer drew them in a fallback font, and a Batang line holding
  Han took that font's line height (bugs/font-cmap-high-glyph-ids.md, record 227).
- `Cargo.toml` `[lints.rust]`: `mismatched_lifetime_syntaxes` is allowed. The published code predates the lint (Rust 1.89), and a path
  dependency's warnings are not capped as a registry crate's are.
