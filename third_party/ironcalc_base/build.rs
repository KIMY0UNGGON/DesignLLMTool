// DesignLLMTool fork: the published crate asks git for a release tag at build time. Inside this repository that would be
// DesignLLMTool's own tag and would rebuild the engine on every commit, so the value the published crate gets from
// crates.io ("unknown") is fixed here. Read by INFO("release").
fn main() {
    println!("cargo:rustc-env=GIT_VERSION=unknown");
}
