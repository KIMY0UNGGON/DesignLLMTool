//! Page setup round trip (X5-E): applies `edit_office_object` operations to a workbook through the engine, saves it as
//! xlsx, and prints the page setup of the first sheet as the engine reads it back. Excel's PageSetup properties are then
//! compared with this output by target/agile/x5/e/parity/com_pagesetup.ps1.
//! Usage: page_roundtrip <font_dir> <ops.json> <out.xlsx> [input.xlsx]

use designllm_contracts::{
    ArtifactBody, ArtifactKind, AssetRef, AssetStore, CreateRequest, DltError, DltResult, EngineAdapter, EngineContext,
    OpenInput, Operation, sha256,
};
use designllm_render::Renderer;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

const MIME: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

#[derive(Default)]
struct Mem(Mutex<HashMap<String, Vec<u8>>>);

impl AssetStore for Mem {
    fn put(&self, bytes: &[u8], mime: &str) -> DltResult<AssetRef> {
        let asset = AssetRef { sha256: sha256(bytes), mime: mime.into(), bytes: bytes.len() as u64 };
        self.0.lock().map_err(|_| DltError::invalid("asset lock"))?.insert(asset.sha256.clone(), bytes.to_vec());
        Ok(asset)
    }

    fn read(&self, asset: &AssetRef) -> DltResult<Vec<u8>> {
        self.0
            .lock()
            .map_err(|_| DltError::invalid("asset lock"))?
            .get(&asset.sha256)
            .cloned()
            .ok_or_else(|| DltError::invalid("asset is not in the example store"))
    }

    fn lookup(&self, hash: &str) -> DltResult<AssetRef> {
        let map = self.0.lock().map_err(|_| DltError::invalid("asset lock"))?;
        let bytes = map.get(hash).ok_or_else(|| DltError::invalid("asset is not in the example store"))?;
        Ok(AssetRef { sha256: hash.into(), mime: String::new(), bytes: bytes.len() as u64 })
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        eprintln!("usage: page_roundtrip <font_dir> <ops.json> <out.xlsx> [input.xlsx]");
        std::process::exit(2);
    }
    let renderer = Renderer::new(Path::new(&args[1])).expect("renderer");
    let assets = Mem::default();
    let ctx = EngineContext { assets: &assets, renderer: &renderer };
    let engine = designllm_xlsx::WorkbookEngine;
    let artifact = match args.get(4) {
        Some(input) => {
            let bytes = std::fs::read(input).expect("read input workbook");
            let asset = assets.put(&bytes, MIME).expect("store input");
            engine.open(&OpenInput { kind: ArtifactKind::Xlsx, title: "roundtrip".into(), asset }, &ctx).expect("open input")
        }
        None => engine
            .create(&CreateRequest { kind: ArtifactKind::Xlsx, title: "roundtrip".into(), size: None, template: None }, &ctx)
            .expect("create workbook"),
    };
    let ops: Vec<Operation> = serde_json::from_str(&std::fs::read_to_string(&args[2]).expect("read ops")).expect("parse ops");
    let changed = engine.prepare_change(&artifact, &ops, &ctx).expect("apply operations");
    let saved = engine.encode_native(&changed.artifact, &ctx).expect("save xlsx");
    std::fs::write(&args[3], &saved.bytes).expect("write xlsx");
    if let ArtifactBody::Workbook(sheets) = &changed.artifact.body {
        println!("{}", serde_json::to_string_pretty(&sheets[0].page_setup).expect("json"));
    }
}
