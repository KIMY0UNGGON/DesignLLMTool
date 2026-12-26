//! The shapes of Insert > Shapes beyond the rectangle, ellipse, line and arrow (`shape.rs` `PRESETS`): what is written, that it reads back, and
//! that the layout draws it. The expected markup is Word 16's (`word-oracle/preset_shape_cases.py`: each shape 144 x 72 pt).
//! `DLT_SHAPE_OUT=DIR` writes the file for the check in Word.

use designllm_contracts::{Artifact, EngineAdapter, EngineContext, Operation, PathCommand, Primitive, RenderPage, ShapeKind};
use designllm_package::Package;

use crate::engine::{self, DocxEngine};
use crate::paragraph_split_tests::docx;
use crate::shape::{insert, Place};
use crate::word_axes::{Assets, Product};
use crate::write;

const PT: i64 = 12_700;

struct Page {
    product: Product,
    assets: Assets,
    artifact: Artifact,
}

impl Page {
    fn open(body: &str) -> Self {
        let (product, assets) = (Product::new(), Assets::default());
        let artifact = product.open(&docx(body, false), &assets).unwrap();
        Page { product, assets, artifact }
    }

    fn insert(&mut self, kind: &str, (width, height): (i64, i64), (left, top): (i64, i64)) -> Result<(), String> {
        let context = EngineContext { assets: &self.assets, renderer: &self.product.renderer };
        let original = engine::load_original(&self.assets, &self.artifact.native.as_ref().unwrap().asset).unwrap();
        let mut first = None;
        designllm_flow::tree::for_each_paragraph(engine::document_of(&self.artifact).unwrap(), |p| first = first.take().or(Some(p.id.clone())));
        let at = Place { paragraph_id: first.as_ref().unwrap(), offset: 0, width, height, left, top };
        let next = insert(&DocxEngine, &self.artifact, &original, kind, &at, &context).map_err(|e| e.message)?.0;
        let blocking: Vec<_> = DocxEngine.validate(&next, &context).into_iter().filter(|d| d.blocking).collect();
        assert!(blocking.is_empty(), "{kind}: {blocking:?}");
        self.artifact = next;
        Ok(())
    }

    fn bytes(&self) -> Vec<u8> {
        self.product.save(&self.artifact, &self.assets).unwrap()
    }

    fn page(&self) -> RenderPage {
        self.product.layout(&self.artifact, &self.assets).unwrap().pages.remove(0)
    }
}

fn document(bytes: &[u8]) -> String {
    String::from_utf8(Package::open(bytes).unwrap().part(write::MAIN_DOCUMENT_PART).unwrap().to_vec()).unwrap()
}

/// Name of the kind, preset geometry, name Word gives the shape, `wp:effectExtent` and the fallback's VML.
const WORD: [(&str, &str, &str, &str, &str); 7] = [
    ("rounded_rectangle", "roundRect", "사각형: 둥근 모서리", r#"l="0" t="0" r="19050" b="19050""#, r#"arcsize="10923f""#),
    ("triangle", "triangle", "이등변 삼각형", r#"l="19050" t="19050" r="38100" b="19050""#, r##"type="#_x0000_t5""##),
    ("diamond", "diamond", "다이아몬드", r#"l="19050" t="19050" r="19050" b="38100""#, r##"type="#_x0000_t4""##),
    ("right_arrow", "rightArrow", "화살표: 오른쪽", r#"l="0" t="19050" r="38100" b="38100""#, r##"type="#_x0000_t13""##),
    ("left_arrow", "leftArrow", "화살표: 왼쪽", r#"l="19050" t="19050" r="19050" b="38100""#, r##"type="#_x0000_t66""##),
    ("rectangle_callout", "wedgeRectCallout", "말풍선: 사각형", r#"l="0" t="0" r="19050" b="152400""#, r#"adj="6300,24300""#),
    ("star5", "star5", "별: 꼭짓점 5개", r#"l="38100" t="19050" r="0" b="38100""#, r#"coordsize="1828800,914400" path="m"#),
];

/// Each shape twice: Word's geometry, name, effect extent and fallback; the VML shape type once per type and every drawing id
/// once; the saved file reads back and is saved again the same.
#[test]
fn preset_shapes_are_written_as_word_does() {
    let mut page = Page::open("<w:p><w:r><w:t>text</w:t></w:r></w:p>");
    for round in 0..2 {
        for (index, (kind, ..)) in WORD.iter().enumerate() {
            page.insert(kind, (144 * PT, 72 * PT), (round * 200 * PT, index as i64 * 95 * PT)).unwrap();
        }
    }
    let bytes = page.bytes();
    let xml = document(&bytes);
    if let Some(folder) = std::env::var_os("DLT_SHAPE_OUT") {
        std::fs::write(std::path::Path::new(&folder).join("preset_shapes.docx"), &bytes).unwrap();
    }
    for (index, (kind, geometry, name, effect, vml)) in WORD.iter().enumerate() {
        for id in [index + 1, index + 8] {
            assert!(xml.contains(&format!(r#"<wp:extent cx="1828800" cy="914400"/><wp:effectExtent {effect}/><wp:wrapNone/><wp:docPr id="{id}" name="{name} {id}"/>"#)), "{kind}: {xml}");
        }
        assert_eq!(xml.matches(&format!(r#"<a:prstGeom prst="{geometry}"><a:avLst/></a:prstGeom>"#)).count(), 2, "{kind}");
        assert_eq!(xml.matches(vml).count(), 2, "{kind}: {vml}");
    }
    for number in [4, 5, 13, 61, 66] {
        assert_eq!(xml.matches(&format!(r#"<v:shapetype id="_x0000_t{number}""#)).count(), 1, "shape type {number}");
    }
    let again = page.product.open(&bytes, &page.assets).unwrap();
    assert_eq!(document(&page.product.save(&again, &page.assets).unwrap()), xml);
}

/// The outline each shape is drawn with, in its own frame: the corners Word's preset gives a 144 x 72 pt shape.
#[test]
fn preset_shapes_are_drawn_with_their_outline() {
    let corners = |kind: &str| -> Vec<(i64, i64)> {
        let mut page = Page::open("<w:p><w:r><w:t>text</w:t></w:r></w:p>");
        page.insert(kind, (144 * PT, 72 * PT), (0, 0)).unwrap();
        let drawn = page.page();
        let paths: Vec<_> = drawn
            .primitives
            .iter()
            .filter_map(|p| match p {
                Primitive::Path { bounds, path, style, .. } => Some((bounds, path, style)),
                _ => None,
            })
            .collect();
        let [(bounds, path, style)] = paths.as_slice() else { panic!("{kind}: {} paths", paths.len()) };
        assert_eq!((bounds.width, bounds.height), (144 * PT, 72 * PT), "{kind}");
        assert_eq!((style.fill.as_str(), style.stroke_width), ("#4472C4", PT), "{kind}: accent 1 and 1 pt");
        path.commands
            .iter()
            .filter_map(|command| match command {
                PathCommand::MoveTo { x, y } | PathCommand::LineTo { x, y } => Some(((x + PT / 2) / PT, (y + PT / 2) / PT)),
                _ => None,
            })
            .collect()
    };
    let sorted = |mut points: Vec<(i64, i64)>| {
        points.sort_unstable();
        points.dedup();
        points
    };
    assert_eq!(sorted(corners("triangle")), [(0, 72), (72, 0), (144, 72)]);
    assert_eq!(sorted(corners("diamond")), [(0, 36), (72, 0), (72, 72), (144, 36)]);
    assert_eq!(sorted(corners("right_arrow")), [(0, 18), (0, 54), (108, 0), (108, 18), (108, 54), (108, 72), (144, 36)]);
    assert_eq!(sorted(corners("left_arrow")), [(0, 36), (36, 0), (36, 18), (36, 54), (36, 72), (144, 18), (144, 54)]);
    assert_eq!(sorted(corners("star5")).len(), 10);
    // The tail of the callout ends at (-20833, 62500) of 100000ths from the middle: 42 pt from the left, 81 pt down.
    assert!(corners("rectangle_callout").contains(&(42, 81)));
    let mut page = Page::open("<w:p><w:r><w:t>text</w:t></w:r></w:p>");
    page.insert("rounded_rectangle", (144 * PT, 72 * PT), (0, 0)).unwrap();
    let radius = page.page().primitives.iter().find_map(|p| match p {
        Primitive::Shape { shape, style, .. } if shape == "round_rect" => style.corner_radius,
        _ => None,
    });
    assert_eq!(radius, Some(152_403), "16667/100000 of the shorter side");
}

/// A preset of a Word file that is not one of the inserted ones is drawn too, turned and mirrored as its `a:xfrm` says and with its
/// own adjust values.
#[test]
fn a_turned_preset_shape_of_a_file_is_drawn_turned() {
    let mut page = Page::open("<w:p><w:r><w:t>text</w:t></w:r></w:p>");
    page.insert("right_arrow", (144 * PT, 72 * PT), (0, 0)).unwrap();
    let mut package = Package::open(&page.bytes()).unwrap();
    let xml = document(&page.bytes())
        .replacen("<a:xfrm>", r#"<a:xfrm rot="5400000" flipH="1">"#, 1)
        .replacen(r#"<a:prstGeom prst="rightArrow"><a:avLst/>"#, r#"<a:prstGeom prst="rightArrow"><a:avLst><a:gd name="adj1" fmla="val 100000"/><a:gd name="adj2" fmla="val 100000"/></a:avLst>"#, 1);
    package.set_part(write::MAIN_DOCUMENT_PART, xml.into_bytes()).unwrap();
    let artifact = page.product.open(&package.encode().unwrap(), &page.assets).unwrap();
    let drawn = page.product.layout(&artifact, &page.assets).unwrap().pages.remove(0);
    let turned: Vec<_> = drawn.node_transforms.iter().map(|t| (t.rotation_millidegrees, t.flip_h, t.flip_v)).collect();
    assert_eq!(turned, [(90_000, true, false)]);
    let Some(Primitive::Path { node_id, path, .. }) = drawn.primitives.iter().find(|p| matches!(p, Primitive::Path { .. })) else { panic!("no path") };
    assert_eq!(*node_id, drawn.node_transforms[0].node_id);
    // A shaft as high as the arrow and a head as long as the arrow is high.
    assert!(path.commands.contains(&PathCommand::MoveTo { x: 0, y: 0 }), "{:?}", path.commands);
}

/// `insert_shape` with each new kind writes the shape Word does.
#[test]
fn insert_shape_takes_the_preset_kinds() {
    for (name, geometry, ..) in WORD {
        let shape: ShapeKind = serde_json::from_value(serde_json::json!(name)).unwrap();
        let page = Page::open("<w:p><w:r><w:t>text</w:t></w:r></w:p>");
        let context = EngineContext { assets: &page.assets, renderer: &page.product.renderer };
        let mut paragraph_id = None;
        designllm_flow::tree::for_each_paragraph(engine::document_of(&page.artifact).unwrap(), |p| paragraph_id = paragraph_id.take().or(Some(p.id.clone())));
        let operation = Operation::InsertShape { paragraph_id: paragraph_id.unwrap(), offset: 0, shape, width: 144 * PT, height: 72 * PT, left: 0, top: 0 };
        let next = DocxEngine.prepare_change(&page.artifact, &[operation], &context).unwrap_or_else(|e| panic!("{name}: {}", e.message)).artifact;
        let xml = document(&page.product.save(&next, &page.assets).unwrap());
        assert!(xml.contains(&format!(r#"<a:prstGeom prst="{geometry}">"#)), "{name}: {xml}");
    }
}

/// Refused with a reason: a kind that is not inserted, and a size below Word's.
#[test]
fn a_shape_word_does_not_insert_so_is_refused() {
    let mut page = Page::open("<w:p><w:r><w:t>text</w:t></w:r></w:p>");
    assert!(page.insert("cloud", (144 * PT, 72 * PT), (0, 0)).unwrap_err().contains("cloud"));
    assert!(page.insert("triangle", (144 * PT, 0), (0, 0)).is_err());
    assert!(!document(&page.bytes()).contains("<w:drawing>"));
}

/// Word 16 PDF, word-shapes-insert.md. The shape keeps its full size around its smaller text rectangle.
#[test]
fn preset_text_follows_the_shapes_inner_rectangle_and_body_anchor() {
    let mut page = Page::open("<w:p><w:r><w:t>text</w:t></w:r></w:p>");
    for (i, (kind, ..)) in WORD.iter().enumerate() {
        page.insert(kind, (144 * PT, 72 * PT), (0, i as i64 * 95 * PT)).unwrap();
    }
    let bytes = page.bytes();
    let mut package = Package::open(&bytes).unwrap();
    let tx = r#"<wps:txbx><w:txbxContent><w:p><w:pPr><w:spacing w:after="0" w:before="0" w:line="240" w:lineRule="exact"/></w:pPr><w:r><w:rPr><w:rFonts w:ascii="Times New Roman"/><w:sz w:val="20"/></w:rPr><w:t>Q</w:t></w:r></w:p></w:txbxContent></wps:txbx>"#;
    let x = [11.18, 43.70, 43.70, 7.70, 25.70, 7.70, 52.22];
    let top = [17.21, 49.77, 31.72, 31.76, 31.82, 13.74, 41.29];
    let travel = [44.76, 15.72, 15.84, 15.84, 15.72, 51.84, 7.32];
    for (anchor, factor) in [("t", 0.0), ("ctr", 0.5), ("b", 1.0)] {
        let xml = document(&bytes).replace("<wps:bodyPr ", &format!("{tx}<wps:bodyPr ")).replace("anchor=\"ctr\"", &format!("anchor=\"{anchor}\""));
        package.set_part(write::MAIN_DOCUMENT_PART, xml.into_bytes()).unwrap();
        let artifact = page.product.open(&package.encode().unwrap(), &page.assets).unwrap();
        let drawn = page.product.layout(&artifact, &page.assets).unwrap().pages.remove(0);
        let mut shapes = Vec::new();
        let mut letters = Vec::new();
        for p in drawn.primitives {
            match p {
                Primitive::Shape { bounds, .. } | Primitive::Path { bounds, .. } if bounds.width == 144 * PT => shapes.push(bounds),
                Primitive::Text { origin, text, .. } if text == "Q" => letters.push(origin),
                _ => {}
            }
        }
        assert_eq!((shapes.len(), letters.len()), (7, 7));
        shapes.sort_by_key(|s| s.y);
        letters.sort_by_key(|p| p.y);
        for (i, (bounds, origin)) in shapes.iter().zip(letters).enumerate() {
            assert_eq!(bounds.height, 72 * PT);
            let dx = (origin.x - bounds.x) as f64 / PT as f64;
            let dy = (origin.y - bounds.y) as f64 / PT as f64;
            assert!((dx - x[i]).abs() < 0.5 && (dy - top[i] - factor * travel[i]).abs() < 0.5, "{} {anchor}: {dx} {dy}", WORD[i].1);
        }
        if let Some(folder) = std::env::var_os("DLT_SHAPE_OUT") {
            std::fs::write(std::path::Path::new(&folder).join(format!("text_{anchor}.docx")), page.product.save(&artifact, &page.assets).unwrap()).unwrap();
        }
    }
}

#[test]
fn a_collapsed_text_rect_keeps_the_outline_without_creating_an_invalid_page() {
    let mut page = Page::open("<w:p><w:r><w:t>text</w:t></w:r></w:p>");
    page.insert("diamond", (30 * PT, 72 * PT), (0, 0)).unwrap();
    let mut package = Package::open(&page.bytes()).unwrap();
    let xml = document(&page.bytes()).replace("<wps:bodyPr ", "<wps:txbx><w:txbxContent><w:p><w:r><w:t>hidden</w:t></w:r></w:p></w:txbxContent></wps:txbx><wps:bodyPr ");
    package.set_part(write::MAIN_DOCUMENT_PART, xml.into_bytes()).unwrap();
    let artifact = page.product.open(&package.encode().unwrap(), &page.assets).unwrap();
    let scene = page.product.layout(&artifact, &page.assets).unwrap();
    assert!(scene.diagnostics.iter().any(|d| d.code == designllm_flow::DOC_CONTENT_CLIPPED));
    assert!(!scene.diagnostics.iter().any(|d| d.blocking));
    assert!(scene.pages[0].primitives.iter().any(|p| matches!(p, Primitive::Path { .. })));
    assert!(!scene.pages[0].primitives.iter().any(|p| matches!(p, Primitive::Text { text, .. } if text == "hidden")));
}
