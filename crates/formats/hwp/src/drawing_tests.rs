//! Drawing objects of HWP files against what Hangul 11 draws (docs/office/hangul-drawing-objects-model.md §4.5), and what editing and
//! saving keeps of them. Hangul saved `tests/fixtures/drawing/D*.hwp` from the HWPX files of the cases in
//! `docs/office/hangul-drawing-objects.jsonl`; the PDF it made of each has the boxes and lines of that file.
use std::path::Path;

use designllm_contracts::{page_losses::OBJECT_NOT_RENDERED, Artifact, ArtifactBody, EngineAdapter, Operation, Primitive, TextRange, EMU_PER_HWPUNIT};
use designllm_flow::LogicalParagraph;
use rhwp::model::{control::Control, style::HeadType};
use serde_json::Value;

use crate::paragraph_keys_tests::Product;

const HANGUL: &str = include_str!("../../../../docs/office/hangul-drawing-objects.jsonl");
const CASES: [&str; 11] = ["D06", "D07", "D09", "D11", "D12", "D14", "D15", "D17", "D19", "D20", "D21"];
/// The PDF is up to 0.1 % smaller than the page.
const NEAR: i64 = 70;

fn fixture(case: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/drawing").join(format!("{case}.hwp"))).unwrap()
}

/// The outlines (left, top, right, bottom), slot by slot, and the lines of text (text, left, baseline) but the first.
type Drawn = (Vec<[i64; 4]>, Vec<(String, i64, i64)>);

fn drawn(product: &Product, artifact: &Artifact) -> Drawn {
    let hu = |emu: i64| (emu as f64 / EMU_PER_HWPUNIT as f64).round() as i64;
    let scene = product.engine.layout(artifact, &product.ctx()).unwrap();
    assert_eq!(scene.pages.len(), 1);
    let (mut boxes, mut lines) = (Vec::new(), Vec::new());
    for primitive in &scene.pages[0].primitives {
        match primitive {
            Primitive::Text { origin, text, .. } if !text.trim().is_empty() => lines.push((text.trim().to_string(), hu(origin.x), hu(origin.y))),
            Primitive::Shape { bounds: b, style, .. } | Primitive::Path { bounds: b, style, .. } if style.stroke != "none" && style.stroke_width > 0 => {
                boxes.push([hu(b.x), hu(b.y), hu(b.x + b.width), hu(b.y + b.height)]);
            }
            _ => {}
        }
    }
    (by_slot(boxes), lines)
}

fn by_slot(mut boxes: Vec<[i64; 4]>) -> Vec<[i64; 4]> {
    boxes.sort_by_key(|b| ((b[1] + b[3]) / 44000, b[0] > 28000));
    boxes
}

fn measured(case: &str) -> Drawn {
    let row = HANGUL.lines().map(|line| serde_json::from_str::<Value>(line).unwrap()).find(|row| row["case"] == case).unwrap();
    let n = |v: &Value| v.as_i64().unwrap();
    let page = &row["pages"][0];
    let boxes = page["drawings"].as_array().unwrap().iter().filter(|d| !d["stroke"].is_null()).map(|d| [0, 1, 2, 3].map(|i| n(&d["box"][i])));
    let lines = page["lines"].as_array().unwrap().iter().filter(|l| l["t"] != "");
    // The first line is the same in every file: its baseline is at 9921 + 850, the top of its box in the PDF at 9938.
    (by_slot(boxes.collect()), lines.map(|l| (l["t"].as_str().unwrap().to_string(), n(&l["x0"]), n(&l["top"]) + 833)).collect())
}

/// The boxes and the baselines; the lines break where the font of the test has them, so running text counts by its first line.
#[test]
fn drawing_objects_stand_where_hangul_puts_them() {
    let product = Product::new();
    let mut wrong = Vec::new();
    for case in CASES {
        let (mut boxes, lines) = drawn(&product, &product.open(&fixture(case)));
        let (mut their_boxes, their_lines) = measured(case);
        if case >= "D19" {
            // What stands after text in a line moves with the widths of the font.
            boxes.iter_mut().chain(&mut their_boxes).for_each(|b| (b[0], b[2]) = (0, b[2] - b[0]));
        }
        let far = |a: i64, b: i64| (a - b).abs() > NEAR;
        // The text of these boxes is centred, or makes the box higher: both depend on the number of its lines.
        let counted = !matches!(case, "D11" | "D12" | "D14") || lines.len() == their_lines.len();
        if counted && (boxes.len() != their_boxes.len() || boxes.iter().zip(&their_boxes).any(|(a, b)| a.iter().zip(b).any(|(a, b)| far(*a, *b)))) {
            wrong.push(format!("{case} boxes {boxes:?}\n      Hangul {their_boxes:?}"));
        }
        for mark in ["BEFORE", "AFTER", "IN-A", "IN-B", "CAP", "가나다라"] {
            let first = |lines: &[(String, i64, i64)]| lines.iter().find(|line| line.0.starts_with(mark)).map(|line| (line.1, line.2));
            match (first(&lines), first(&their_lines)) {
                (None, None) => {}
                (Some(a), Some(b)) if (case >= "D19" || !far(a.0, b.0)) && (!counted || !far(a.1, b.1)) => {}
                (a, b) => wrong.push(format!("{case} {mark} {a:?}, Hangul {b:?}")),
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn paragraphs(artifact: &Artifact) -> Vec<(String, String)> {
    let ArtifactBody::Flow(flow) = &artifact.body else { panic!("a flow document") };
    let mut out = Vec::new();
    designllm_flow::tree::for_each_paragraph(flow, |p| out.push((p.id.clone(), LogicalParagraph::new(p).text)));
    out
}

#[test]
fn drawing_objects_stay_where_they_are_when_the_text_around_them_changes() {
    let product = Product::new();
    // A shape in its line, with a caption; floating text boxes; a group.
    for (case, text, at) in [("D20", "IN-A \u{FFFC} IN-B", 0), ("D20", "IN-A \u{FFFC} IN-B", 8), ("D11", "BEFORE", 6), ("D09", "AFTER", 0)] {
        let artifact = product.open(&fixture(case));
        let (id, _) = paragraphs(&artifact).into_iter().find(|(_, t)| t == text).unwrap_or_else(|| panic!("{case}: {:?}", paragraphs(&artifact)));
        let op = Operation::ReplaceText { range: TextRange { paragraph_id: id, start: at, end: at }, text: "새 ".into() };
        let edited = product.apply(&artifact, vec![op]).unwrap();
        let again = product.open(&product.save(&edited));
        let wanted: String = text.chars().take(at as usize).chain("새 ".chars()).chain(text.chars().skip(at as usize)).collect();
        assert!(paragraphs(&again).iter().any(|(_, t)| *t == wanted), "{case}: {:?}", paragraphs(&again));
        assert_eq!(drawn(&product, &edited), drawn(&product, &again), "{case}");
        let boxes = |artifact: &Artifact| -> Vec<i64> { drawn(&product, artifact).0.iter().map(|b| b[1]).collect() };
        assert_eq!(boxes(&artifact), boxes(&again), "{case}: the objects stay");
    }
}

/// An object drawn as Hangul draws it is no loss; one with a part that is not measured is.
#[test]
fn only_objects_that_are_not_drawn_whole_are_losses() {
    let product = Product::new();
    let losses = |case: &str| product.open(&fixture(case)).diagnostics.iter().filter(|d| d.code == OBJECT_NOT_RENDERED).count();
    // Two of the six rectangles of D06 are filled with a picture.
    assert_eq!(CASES.map(losses), [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
}

/// The texts of objects are drawn without the numbers and bullets of their paragraphs.
#[test]
fn a_text_box_with_numbered_paragraphs_is_a_loss() {
    let mut document = rhwp::parse_document(&fixture("D11")).unwrap();
    let whole = |document: &rhwp::model::document::Document| -> Vec<bool> {
        let controls = document.sections[0].paragraphs.iter().flat_map(|p| &p.controls);
        controls.filter_map(|c| if let Control::Shape(shape) = c { Some(crate::drawings::drawn_whole(document, shape)) } else { None }).collect()
    };
    assert!(whole(&document).iter().all(|whole| *whole));
    for shape in &mut document.doc_info.para_shapes {
        shape.head_type = HeadType::Number;
    }
    assert!(whole(&document).iter().all(|whole| !whole));
}
