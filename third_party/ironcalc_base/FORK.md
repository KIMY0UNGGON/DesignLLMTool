# ironcalc_base 0.9.1 (DesignLLMTool fork)

Source: crates.io `ironcalc_base` 0.9.1 (https://github.com/ironcalc/ironcalc), MIT OR Apache-2.0 (see LICENSE-MIT,
LICENSE-Apache-2.0, THIRD-PARTY-NOTICES.md). Used through `[patch.crates-io]` in the workspace `Cargo.toml`.

Changes from the published crate:
- build.rs: GIT_VERSION fixed to "unknown" (the published build asks git, which inside this repository would return
  DesignLLMTool's tag and rebuild the engine on every commit).
