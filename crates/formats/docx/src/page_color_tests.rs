//! Word's page colour (record 436, `page_color.rs`): a colour is the document's first child `w:background w:color`, a new
//! colour replaces it, 색 없음 takes it out; every page is painted with it; the settings part is left as it is.

use designllm_contracts::{Artifact, EngineAdapter, EngineContext, Operation, Primitive};
use designllm_package::Package;

use crate::engine::DocxEngine;
use crate::template;
use crate::word_axes::{Assets, Product};
use crate::write;

const ROOT: &str = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#;
const SECT: &str = r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>"#;

fn docx(track: bool) -> Vec<u8> {
    let mut package = Package::open(&template::blank_package(None, "Test").unwrap()).unwrap();
    let body = format!(r#"{ROOT}<w:body><w:p><w:r><w:t>Alpha beta.</w:t></w:r></w:p><w:p><w:r><w:br w:type="page"/></w:r><w:r><w:t>Two.</w:t></w:r></w:p>{SECT}</w:body></w:document>"#);
    package.set_part(write::MAIN_DOCUMENT_PART, body.into_bytes()).unwrap();
    if track {
        let settings = r#"<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:trackRevisions/></w:settings>"#;
        package.set_part("word/settings.xml", settings.as_bytes().to_vec()).unwrap();
    }
    package.encode().unwrap()
}

fn change(product: &Product, assets: &Assets, artifact: &Artifact, color: Option<&str>) -> Result<Artifact, String> {
    let ctx = EngineContext { assets, renderer: &product.renderer };
    let operation = Operation::SetPageColor { color: color.map(str::to_string) };
    let next = DocxEngine.prepare_change(artifact, &[operation], &ctx).map_err(|e| e.message)?.artifact;
    let blocking: Vec<_> = DocxEngine.validate(&next, &ctx).into_iter().filter(|d| d.blocking).collect();
    assert!(blocking.is_empty(), "{blocking:?}");
    Ok(next)
}

/// The saved document and settings parts.
fn saved(product: &Product, assets: &Assets, artifact: &Artifact) -> (String, String) {
    let bytes = product.save(artifact, assets).unwrap();
    if let Ok(folder) = std::env::var("DLT_PAGE_COLOR_OUT") {
        let mut path = std::path::Path::new(&folder).join("page_color.docx");
        for k in 2.. {
            if !path.exists() {
                break;
            }
            path.set_file_name(format!("page_color_{k}.docx"));
        }
        std::fs::write(path, &bytes).unwrap();
    }
    let package = Package::open(&bytes).unwrap();
    let part = |name: &str| String::from_utf8(package.part(name).unwrap().to_vec()).unwrap();
    (part("word/document.xml"), part("word/settings.xml"))
}

/// The fill of the first primitive of each page when it is a page-size rectangle with no node.
fn page_fills(product: &Product, assets: &Assets, artifact: &Artifact) -> Vec<Option<String>> {
    let scene = product.layout(artifact, assets).unwrap();
    scene
        .pages
        .iter()
        .map(|page| match page.primitives.first() {
            Some(Primitive::Shape { node_id, bounds, style, .. }) if node_id.is_empty() && bounds.width == page.size.width && bounds.height == page.size.height => Some(style.fill.clone()),
            _ => None,
        })
        .collect()
}

/// 노랑, then 진한 빨강 over it, then 색 없음 (P1, P3); both pages are painted; the settings part is the same; nothing to take
/// away, a colour that is not six hex digits and Track Changes on are refused.
#[test]
fn a_page_color_is_written_as_word_writes_it_replaced_and_taken_away() {
    let product = Product::new();
    let assets = Assets::default();
    let artifact = product.open(&docx(false), &assets).unwrap();
    let (_, settings_before) = saved(&product, &assets, &artifact);

    let yellow = change(&product, &assets, &artifact, Some("ffff00")).unwrap();
    let (document, settings) = saved(&product, &assets, &yellow);
    assert!(document.contains(r#"<w:background w:color="FFFF00"/><w:body>"#), "{document}");
    assert_eq!(settings, settings_before, "the settings part is left as it is");
    assert_eq!(page_fills(&product, &assets, &yellow), [Some("#FFFF00".to_string()), Some("#FFFF00".to_string())]);

    let red = change(&product, &assets, &yellow, Some("#C00000")).unwrap();
    let (document, _) = saved(&product, &assets, &red);
    assert_eq!(document.matches("<w:background").count(), 1, "{document}");
    assert!(document.contains(r#"<w:background w:color="C00000"/><w:body>"#), "{document}");

    let none = change(&product, &assets, &red, None).unwrap();
    let (document, _) = saved(&product, &assets, &none);
    assert!(!document.contains("w:background"), "{document}");
    assert_eq!(page_fills(&product, &assets, &none), [None, None]);

    let error = change(&product, &assets, &none, None).unwrap_err();
    assert!(error.contains("no page colour"), "{error}");
    let error = change(&product, &assets, &artifact, Some("yellow")).unwrap_err();
    assert!(error.contains("six hex digits"), "{error}");
    let tracked = product.open(&docx(true), &assets).unwrap();
    let error = change(&product, &assets, &tracked, Some("FFFF00")).unwrap_err();
    assert!(error.contains("Track Changes"), "{error}");

    let reopened = product.open(&product.save(&red, &assets).unwrap(), &assets).unwrap();
    assert_eq!(page_fills(&product, &assets, &reopened)[0], Some("#C00000".to_string()));
}
