//! Word's page borders (record 437, `page_border.rs`): the `w:pgBorders` Word writes in every section, replaced and taken
//! away, and the lines drawn where Word's PDF draws them (docs/office/word-page-border.md B1–B7).

use designllm_contracts::{page_losses, Artifact, EngineAdapter, EngineContext, Operation, PageBorder, Primitive, RenderPage};
use designllm_package::Package;

use crate::engine::DocxEngine;
use crate::template;
use crate::word_axes::{Assets, Product};
use crate::write;

const ROOT: &str = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#;
const SETUP: &str = r#"<w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>"#;
const EMU_PER_PT: f64 = 12_700.0;

/// Two sections (A4, 1 in margins); the second's `w:sectPr` has a `w:cols` and a `w:docGrid` after the place of the border.
fn docx(borders: &str, track: bool) -> Vec<u8> {
    let mut package = Package::open(&template::blank_package(None, "Test").unwrap()).unwrap();
    let body = format!(
        r#"{ROOT}<w:body><w:p><w:r><w:t>First.</w:t></w:r></w:p><w:p><w:pPr><w:sectPr>{SETUP}{borders}</w:sectPr></w:pPr></w:p><w:p><w:r><w:t>Second.</w:t></w:r></w:p><w:sectPr>{SETUP}<w:cols w:space="720"/><w:docGrid w:linePitch="360"/></w:sectPr></w:body></w:document>"#
    );
    package.set_part(write::MAIN_DOCUMENT_PART, body.into_bytes()).unwrap();
    if track {
        let settings = r#"<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:trackRevisions/></w:settings>"#;
        package.set_part("word/settings.xml", settings.as_bytes().to_vec()).unwrap();
    }
    package.encode().unwrap()
}

fn change(product: &Product, assets: &Assets, artifact: &Artifact, border: Option<PageBorder>) -> Result<Artifact, String> {
    let ctx = EngineContext { assets, renderer: &product.renderer };
    let next = DocxEngine.prepare_change(artifact, &[Operation::SetPageBorders { border }], &ctx).map_err(|e| e.message)?.artifact;
    let blocking: Vec<_> = DocxEngine.validate(&next, &ctx).into_iter().filter(|d| d.blocking).collect();
    assert!(blocking.is_empty(), "{blocking:?}");
    Ok(next)
}

fn saved(product: &Product, assets: &Assets, artifact: &Artifact) -> String {
    let bytes = product.save(artifact, assets).unwrap();
    if let Ok(folder) = std::env::var("DLT_PAGE_BORDER_OUT") {
        let mut path = std::path::Path::new(&folder).join("page_border.docx");
        for k in 2.. {
            if !path.exists() {
                break;
            }
            path.set_file_name(format!("page_border_{k}.docx"));
        }
        std::fs::write(path, &bytes).unwrap();
    }
    String::from_utf8(Package::open(&bytes).unwrap().part("word/document.xml").unwrap().to_vec()).unwrap()
}

fn border(style: &str, size: u32, color: Option<&str>, space: u32, from_text: bool) -> PageBorder {
    PageBorder { style: style.into(), size, color: color.map(str::to_string), space, from_text }
}

/// The page-border rectangles of a page (no node, after the text): (x0, y0, x1, y1) in pt with their fill.
fn rings(page: &RenderPage) -> Vec<(f64, f64, f64, f64, String)> {
    let pt = |emu: i64| (emu as f64 / EMU_PER_PT * 100.0).round() / 100.0;
    page.primitives
        .iter()
        .filter_map(|p| match p {
            Primitive::Shape { node_id, bounds, style, .. } if node_id.is_empty() && (bounds.width != page.size.width || bounds.height != page.size.height) => {
                Some((pt(bounds.x), pt(bounds.y), pt(bounds.x + bounds.width), pt(bounds.y + bounds.height), style.fill.clone()))
            }
            _ => None,
        })
        .collect()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.13
}

/// B1, B2, B6, B7 and the refusals: the box Word writes goes into both sections in schema order, replaces the one there and
/// is taken away.
#[test]
fn a_page_border_is_written_in_every_section_as_word_writes_it_replaced_and_taken_away() {
    let product = Product::new();
    let assets = Assets::default();
    let artifact = product.open(&docx("", false), &assets).unwrap();

    let boxed = change(&product, &assets, &artifact, Some(border("single", 4, None, 24, false))).unwrap();
    let document = saved(&product, &assets, &boxed);
    let word = r#"<w:pgBorders w:offsetFrom="page"><w:top w:val="single" w:sz="4" w:space="24" w:color="auto"/><w:left w:val="single" w:sz="4" w:space="24" w:color="auto"/><w:bottom w:val="single" w:sz="4" w:space="24" w:color="auto"/><w:right w:val="single" w:sz="4" w:space="24" w:color="auto"/></w:pgBorders>"#;
    assert_eq!(document.matches(word).count(), 2, "{document}");
    assert!(document.contains(&format!(r#"w:gutter="0"/>{word}</w:sectPr>"#)), "{document}");
    assert!(document.contains(&format!(r#"w:gutter="0"/>{word}<w:cols w:space="720"/>"#)), "{document}");

    let red = change(&product, &assets, &boxed, Some(border("double", 12, Some("ff0000"), 24, false))).unwrap();
    let document = saved(&product, &assets, &red);
    assert_eq!(document.matches("<w:pgBorders").count(), 2, "{document}");
    assert_eq!(document.matches(r#"<w:top w:val="double" w:sz="12" w:space="24" w:color="FF0000"/>"#).count(), 2, "{document}");

    let text = change(&product, &assets, &red, Some(border("single", 4, None, 24, true))).unwrap();
    let document = saved(&product, &assets, &text);
    assert_eq!(document.matches(r#"<w:pgBorders><w:top w:val="single" w:sz="4" w:space="24" w:color="auto"/>"#).count(), 2, "{document}");

    let none = change(&product, &assets, &text, None).unwrap();
    let document = saved(&product, &assets, &none);
    assert!(!document.contains("pgBorders"), "{document}");

    let error = change(&product, &assets, &none, None).unwrap_err();
    assert!(error.contains("no page border"), "{error}");
    for (bad, said) in [(border("dotted", 4, None, 24, false), "single or double"), (border("single", 100, None, 24, false), "2 to 96"), (border("single", 4, None, 40, false), "0 to 31"), (border("single", 4, Some("red"), 24, false), "six hex digits")] {
        let error = change(&product, &assets, &artifact, Some(bad)).unwrap_err();
        assert!(error.contains(said), "{error}");
    }
    let tracked = product.open(&docx("", true), &assets).unwrap();
    let error = change(&product, &assets, &tracked, Some(border("single", 4, None, 24, false))).unwrap_err();
    assert!(error.contains("Track Changes"), "{error}");
}

/// B3, B4, B5: the rectangles are where Word's PDF draws them (A4 595.32 by 841.92 pt, 1 in margins), on every page of a
/// section that has the border and on no other; a border the preview does not draw keeps the open-time diagnostic.
#[test]
fn page_borders_are_drawn_where_word_draws_them() {
    let product = Product::new();
    let assets = Assets::default();
    let side = |name: &str, val: &str, sz: u32, space: u32, color: &str| format!(r#"<w:{name} w:val="{val}" w:sz="{sz}" w:space="{space}" w:color="{color}"/>"#);
    let boxed = |attrs: &str, val: &str, sz: u32, spaces: [u32; 4], color: &str| {
        let sides: String = ["top", "left", "bottom", "right"].iter().zip(spaces).map(|(name, space)| side(name, val, sz, space, color)).collect();
        format!("<w:pgBorders{attrs}>{sides}</w:pgBorders>")
    };
    let first_page = |borders: &str| {
        let artifact = product.open(&docx(borders, false), &assets).unwrap();
        let scene = product.layout(&artifact, &assets).unwrap();
        assert!(rings(&scene.pages[1]).is_empty(), "the second section has no border");
        (rings(&scene.pages[0]), scene.diagnostics.iter().any(|d| d.code == page_losses::PAGE_BORDER_NOT_RENDERED))
    };
    let expect = |got: &[(f64, f64, f64, f64, String)], want: &[(f64, f64, f64, f64, &str)]| {
        assert_eq!(got.len(), want.len(), "{got:?}");
        for (g, w) in got.iter().zip(want) {
            assert!(close(g.0, w.0) && close(g.1, w.1) && close(g.2, w.2) && close(g.3, w.3) && g.4 == w.4, "{got:?} against {want:?}");
        }
    };
    let (w, h) = (595.3, 841.9);

    // box_default: a ½ pt line, its outer edge 24 pt inside the page edge.
    let (got, reported) = first_page(&boxed(r#" w:offsetFrom="page""#, "single", 4, [24; 4], "auto"));
    expect(&got, &[(24.0, 24.0, w - 24.0, 24.5, "#000000"), (24.0, 24.0, 24.5, h - 24.0, "#000000"), (24.0, h - 24.5, w - 24.0, h - 24.0, "#000000"), (w - 24.5, 24.0, w - 24.0, h - 24.0, "#000000")]);
    assert!(!reported, "a drawn border is not reported");

    // box_thick: 3 pt inwards. box_space: 10/20/15/5 pt.
    let (got, _) = first_page(&boxed(r#" w:offsetFrom="page""#, "single", 24, [24; 4], "auto"));
    assert!(close(got[0].3, 27.0) && close(got[3].0, w - 27.0), "{got:?}");
    let (got, _) = first_page(&boxed(r#" w:offsetFrom="page""#, "single", 4, [10, 20, 15, 5], "auto"));
    expect(&got, &[(20.0, 10.0, w - 5.0, 10.5, "#000000"), (20.0, 10.0, 20.5, h - 15.0, "#000000"), (20.0, h - 15.5, w - 5.0, h - 15.0, "#000000"), (w - 5.5, 10.0, w - 5.0, h - 15.0, "#000000")]);

    // box_text: the inner edge 24 pt outside the 72 pt margins.
    let (got, _) = first_page(&boxed("", "single", 4, [24; 4], "auto"));
    expect(&got, &[(47.5, 47.5, w - 47.5, 48.0, "#000000"), (47.5, 47.5, 48.0, h - 47.5, "#000000"), (47.5, h - 48.0, w - 47.5, h - 47.5, "#000000"), (w - 48.0, 47.5, w - 47.5, h - 47.5, "#000000")]);

    // box_double: 1.5 pt red, white gap, red, each ring inside the last.
    let (got, _) = first_page(&boxed(r#" w:offsetFrom="page""#, "double", 12, [24; 4], "FF0000"));
    assert_eq!(got.len(), 12, "{got:?}");
    expect(&got[..1], &[(24.0, 24.0, w - 24.0, 25.5, "#FF0000")]);
    expect(&got[4..5], &[(25.5, 25.5, w - 25.5, 27.0, "#FFFFFF")]);
    expect(&got[8..9], &[(27.0, 27.0, w - 27.0, 28.5, "#FF0000")]);

    // An art border and a first-page-only border are not drawn and stay reported.
    for undrawn in [boxed(r#" w:offsetFrom="page""#, "apples", 20, [24; 4], "auto"), boxed(r#" w:display="firstPage""#, "single", 4, [24; 4], "auto")] {
        let (got, reported) = first_page(&undrawn);
        assert!(got.is_empty(), "{got:?}");
        assert!(reported, "{undrawn}");
    }
}
