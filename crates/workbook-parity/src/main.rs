//! Parity export (X5-E): opens each xlsx file through the workbook engine, lays it out with the workbook layout,
//! and writes one PDF per file. Usage: export_corpus <font_dir> <out_dir> <xlsx>...

use designllm_contracts::{
    sha256, ArtifactBody, ArtifactKind, AssetRef, AssetStore, DltError, DltResult, EngineAdapter, EngineContext,
    OpenInput, RenderProfile, RenderProvider,
};
use designllm_render::Renderer;
use designllm_workbook_render::{layout, LayoutOptions};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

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
        eprintln!("usage: export_corpus <font_dir> <out_dir> <xlsx>...");
        std::process::exit(2);
    }
    let renderer = Renderer::new(Path::new(&args[1])).expect("renderer");
    let out_dir = PathBuf::from(&args[2]);
    std::fs::create_dir_all(&out_dir).expect("out dir");
    let engine = designllm_xlsx::WorkbookEngine;
    for path in &args[3..] {
        let assets = Mem::default();
        let stem = Path::new(path).file_stem().and_then(|s| s.to_str()).unwrap_or("book").to_string();
        let bytes = std::fs::read(path).expect("read xlsx");
        let asset = assets
            .put(&bytes, "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet")
            .expect("store asset");
        let ctx = EngineContext { assets: &assets, renderer: &renderer };
        let input = OpenInput { kind: ArtifactKind::Xlsx, title: stem.clone(), asset };
        let artifact = match engine.open(&input, &ctx) {
            Ok(a) => a,
            Err(e) => {
                println!("{stem}\tOPEN_FAILED\t{e:?}");
                continue;
            }
        };
        let ArtifactBody::Workbook(sheets) = &artifact.body else {
            println!("{stem}\tNOT_A_WORKBOOK");
            continue;
        };
        // The reference PDFs were printed once; DLT_PARITY_DATE and DLT_PARITY_TIME pass the same strings so &D and &T match.
        let options = LayoutOptions {
            file_name: format!("{stem}.xlsx"),
            print_date: std::env::var("DLT_PARITY_DATE").unwrap_or_default(),
            print_time: std::env::var("DLT_PARITY_TIME").unwrap_or_default(),
            ..Default::default()
        };
        let scene = match layout(sheets, &renderer, &options) {
            Ok(s) => s,
            Err(e) => {
                println!("{stem}\tLAYOUT_FAILED\t{e:?}");
                continue;
            }
        };
        let profile = RenderProfile { dpi: 144, transparent: false };
        match renderer.encode(&scene, "pdf", &profile, &assets) {
            Ok(out) => {
                std::fs::write(out_dir.join(format!("{stem}.pdf")), &out.bytes).expect("write pdf");
                println!("{stem}\tpages={}\tsheets={}", scene.pages.len(), sheets.len());
            }
            Err(e) => println!("{stem}\tENCODE_FAILED\t{e:?}"),
        }
        let png_dir = out_dir.with_file_name("ours_png");
        std::fs::create_dir_all(&png_dir).expect("png dir");
        // PNG holds exactly one page, so the harness writes page 1 (the export route asks for page_indices the same way).
        let first_page = designllm_workbook_render::select_pages(&scene, Some(&[0]));
        match renderer.encode(&first_page, "png", &profile, &assets) {
            Ok(out) => {
                let is_png = out.bytes.starts_with(&[0x89, b'P', b'N', b'G']);
                std::fs::write(png_dir.join(format!("{stem}.png")), &out.bytes).expect("write png");
                println!("{stem}\tpng_bytes={}\tpng_signature={is_png}", out.bytes.len());
            }
            Err(e) => println!("{stem}\tPNG_FAILED\t{e:?}"),
        }
    }
}
