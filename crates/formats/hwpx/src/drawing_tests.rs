//! Drawing objects against what Hangul 11 draws (docs/office/hangul-drawing-objects-model.md), and what editing and saving keeps of them.
//!
//! `tests/oracle/drawing-cases.jsonl` holds the paragraphs that `tests/hangul-oracle/drawing_objects.py` puts into its files,
//! `docs/office/hangul-drawing-objects.jsonl` the boxes and lines of the PDF Hangul made of them.
use std::collections::BTreeMap;

use designllm_contracts::{Artifact, EngineAdapter, Primitive};
use serde_json::Value;

use crate::floating_tests::{enter, hu, join, runs_text, typed, Change, PNG};
use crate::hangul_axes::Product;
use crate::HwpxEngine;

const CASES: &str = include_str!("../tests/oracle/drawing-cases.jsonl");
const HANGUL: &str = include_str!("../../../../docs/office/hangul-drawing-objects.jsonl");

/// The PDF is up to 0.1 % smaller than the page (62000 is at 61936), and dashes show the edges of the pen.
const NEAR: i64 = 70;
/// The marks at the ends of a line stand out of its box.
const MARKS: i64 = 650;

fn rows(text: &str) -> BTreeMap<String, Value> {
    text.lines().map(|line| serde_json::from_str::<Value>(line).unwrap()).map(|row| (row["case"].as_str().unwrap().to_string(), row)).collect()
}

/// A file with `body` after the first paragraph, which holds the section settings.
pub(crate) fn file(body: &str) -> Vec<u8> {
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/hangul-oracle/shape/base.hwpx");
    let mut pkg = designllm_package::Package::open(&std::fs::read(base).unwrap()).unwrap();
    let part = |pkg: &designllm_package::Package, name: &str| String::from_utf8(pkg.part(name).unwrap().to_vec()).unwrap();
    let section = part(&pkg, "Contents/section0.xml");
    let lead = section.find("</hp:p>").unwrap() + "</hp:p>".len();
    pkg.set_part("Contents/section0.xml", format!("{}{body}</hs:sec>", &section[..lead]).into_bytes()).unwrap();
    let item = r#"<opf:item id="image1" href="BinData/image1.png" media-type="image/png" isEmbeded="1"/></opf:manifest>"#;
    let hpf = part(&pkg, "Contents/content.hpf").replacen("</opf:manifest>", item, 1);
    pkg.set_part("Contents/content.hpf", hpf.into_bytes()).unwrap();
    pkg.set_part("BinData/image1.png", PNG.to_vec()).unwrap();
    pkg.encode().unwrap()
}

/// The outlines (left, top, right, bottom) from top to bottom, and the lines of text (text, left, baseline).
type Drawn = (Vec<[i64; 4]>, Vec<(String, i64, i64)>);

fn drawn(product: &Product, artifact: &Artifact) -> Drawn {
    let scene = HwpxEngine.layout(artifact, &product.ctx()).unwrap();
    assert_eq!(scene.pages.len(), 1);
    let (mut boxes, mut lines) = (Vec::new(), Vec::new());
    for primitive in &scene.pages[0].primitives {
        match primitive {
            Primitive::Text { origin, text, .. } if !text.trim().is_empty() => lines.push((text.trim().to_string(), hu(origin.x), hu(origin.y))),
            Primitive::Shape { bounds: b, style, .. } | Primitive::Path { bounds: b, style, .. } if style.stroke != "none" && style.stroke_width > 0 => {
                boxes.push([hu(b.x), hu(b.y), hu(b.x + b.width), hu(b.y + b.height)]);
            }
            Primitive::Line { from, to, .. } => boxes.push([hu(from.x.min(to.x)), hu(from.y.min(to.y)), hu(from.x.max(to.x)), hu(from.y.max(to.y))]),
            _ => {}
        }
    }
    (sorted(boxes), lines)
}

fn sorted(mut boxes: Vec<[i64; 4]>) -> Vec<[i64; 4]> {
    // The slots of the files are 22000 below and 30000 beside each other.
    boxes.sort_by_key(|b| ((b[1] + b[3]) / 44000, b[0] > 28000));
    boxes
}

fn measured(row: &Value) -> Drawn {
    let n = |v: &Value| v.as_i64().unwrap();
    let page = &row["pages"][0];
    let boxes = page["drawings"].as_array().unwrap().iter().filter(|d| !d["stroke"].is_null());
    let boxes = boxes.map(|d| [0, 1, 2, 3].map(|i| n(&d["box"][i]))).collect();
    let lines = page["lines"].as_array().unwrap().iter().filter(|l| l["t"] != "");
    // The first line is the same in every file: its baseline is at 9921 + 850, the top of its box in the PDF at 9938.
    (sorted(boxes), lines.map(|l| (l["t"].as_str().unwrap().to_string(), n(&l["x0"]), n(&l["top"]) + 833)).collect())
}

/// Every case but those with running text. With `DLT_HANGUL_SYSTEM_FONTS=1` on a computer with Hangul's fonts, those too.
#[test]
fn drawing_objects_stand_where_hangul_puts_them() {
    let product = Product::new();
    let hangul = rows(HANGUL);
    let fonts = std::env::var_os("DLT_HANGUL_SYSTEM_FONTS").is_some();
    let mut wrong = Vec::new();
    for (name, case) in rows(CASES).into_iter().filter(|(_, case)| fonts || !runs_text(case)) {
        let (mut boxes, mut lines) = drawn(&product, &product.open(&file(case["body"].as_str().unwrap())).unwrap());
        let (mut their_boxes, mut their_lines) = measured(&hangul[&name]);
        if name == "D08" {
            // The turned line; see the model document.
            their_boxes[3][1] -= 3000;
            their_boxes[3][3] -= 3000;
        }
        let near = if matches!(name.as_str(), "D05" | "D08") { MARKS } else { NEAR };
        let far = |a: i64, b: i64| (a - b).abs() > near;
        if matches!(name.as_str(), "D11" | "D12") {
            // Hangul breaks these lines a character earlier: it adds up the widths of characters rounded to 1/600 inch.
            lines.iter_mut().chain(&mut their_lines).for_each(|line| line.0.clear());
        }
        if !fonts {
            // What stands after text in a line moves with the widths of the bundled font.
            for x in boxes.iter_mut().chain(&mut their_boxes).filter(|_| name.as_str() >= "D19") {
                (x[0], x[2]) = (0, x[2] - x[0]);
            }
            lines.iter_mut().chain(&mut their_lines).filter(|_| name.as_str() >= "D19").for_each(|line| line.1 = 0);
        }
        if name == "D23" {
            // The PDF has the caption and the text before the object as one line.
            lines.remove(3);
            lines[2].0 = "IN-A CAP".into();
        }
        if boxes.len() != their_boxes.len() || boxes.iter().zip(&their_boxes).any(|(a, b)| a.iter().zip(b).any(|(a, b)| far(*a, *b))) {
            wrong.push(format!("{name} boxes {boxes:?}\n      Hangul {their_boxes:?}"));
        }
        if lines.len() != their_lines.len() || lines.iter().zip(&their_lines).any(|(a, b)| a.0 != b.0 || far(a.1, b.1) || far(a.2, b.2)) {
            wrong.push(format!("{name} lines {lines:?}\n      Hangul {their_lines:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

// ---------------------------------------------------------------------- editing and saving

/// The first `name` element of a case.
fn element(case: &str, name: &str) -> String {
    let cases = rows(CASES);
    let body = cases[case]["body"].as_str().unwrap();
    let (from, end) = (body.find(&format!("<hp:{name} ")).unwrap(), format!("</hp:{name}>"));
    body[from..from + body[from..].find(&end).unwrap() + end.len()].to_string()
}

fn run(content: &str) -> String {
    format!(r#"<hp:run charPrIDRef="0">{content}</hp:run>"#)
}

/// A paragraph with a shape in its line, a floating text box and a floating group: `앞 글`, the shape, ` 뒤`, the text box and the
/// group, ` 글`.
fn mixed() -> Vec<u8> {
    let paragraph = |id: u32, runs: &str| format!(r#"<hp:p id="{id}" paraPrIDRef="0" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0">{runs}</hp:p>"#);
    let text = |text: &str| run(&format!("<hp:t>{text}</hp:t>"));
    let objects = [run(&element("D20", "rect")), run(&element("D11", "rect")), run(&element("D09", "container"))];
    let line = [text("앞 글"), objects[0].clone(), text(" 뒤"), objects[1].clone(), objects[2].clone(), text(" 글")].concat();
    file(&[paragraph(1, &text("BEFORE")), paragraph(2, &line), paragraph(3, &text("AFTER"))].concat())
}

/// The runs of the file: their text, and `[name]` for an object.
fn line_of(bytes: &[u8], objects: &[String]) -> String {
    let pkg = designllm_package::Package::open(bytes).unwrap();
    let xml = String::from_utf8(pkg.part("Contents/section0.xml").unwrap().to_vec()).unwrap();
    for object in objects {
        assert_eq!(xml.matches(object.as_str()).count(), 1, "the object is kept byte for byte");
    }
    let doc = roxmltree::Document::parse(&xml).unwrap();
    let top = doc.root_element().children().filter(|n| n.tag_name().name() == "p").skip(1);
    let runs = |p: roxmltree::Node<'_, '_>| -> String {
        let items = p.children().filter(|n| n.tag_name().name() == "run").flat_map(|r| r.children().filter(|n| n.is_element()).collect::<Vec<_>>());
        items.map(|n| if n.tag_name().name() == "t" { n.text().unwrap_or_default().to_string() } else { format!("[{}]", n.tag_name().name()) }).collect()
    };
    top.map(runs).collect::<Vec<_>>().join("|")
}

#[test]
fn drawing_objects_stay_where_they_are_when_the_text_around_them_changes() {
    let product = Product::new();
    let source = mixed();
    let objects = [element("D20", "rect"), element("D11", "rect"), element("D09", "container")];
    // In the text of the paragraph the shape in the line is one character; the floating objects take none.
    let line = "앞 글\u{fffc} 뒤 글";
    let longer = "새 앞 글\u{fffc} 뒤 글";
    let cases: [(&[Change<'_>], &str); 5] = [
        (&[], "BEFORE|앞 글[rect] 뒤[rect][container] 글|AFTER"),
        (&[&typed(line, 0, 0, "새 ")], "BEFORE|새 앞 글[rect] 뒤[rect][container] 글|AFTER"),
        (&[&typed(line, 0, 0, "새 "), &typed(longer, 9, 9, "!")], "BEFORE|새 앞 글[rect] 뒤[rect][container] !글|AFTER"),
        (&[&enter(line, 3)], "BEFORE|앞 글|[rect] 뒤[rect][container] 글|AFTER"),
        (&[&join("BEFORE", line)], "BEFORE앞 글[rect] 뒤[rect][container] 글|AFTER"),
    ];
    for (changes, expected) in cases {
        let mut artifact = product.open(&source).unwrap();
        for change in changes {
            let operation = change(crate::body(&artifact).unwrap());
            artifact = HwpxEngine.prepare_change(&artifact, &[operation], &product.ctx()).unwrap().artifact;
        }
        let saved = HwpxEngine.encode_native(&artifact, &product.ctx()).unwrap().bytes;
        let report = HwpxEngine.verify_saved(&artifact, &saved, &product.ctx()).unwrap();
        assert!(report.diagnostics.iter().all(|d| !d.blocking), "{:?}", report.diagnostics);
        assert_eq!(line_of(&saved, &objects), expected);
        // An open paragraph that was joined still has its text in two runs, so in two pieces.
        let lines = |(boxes, pieces): Drawn| {
            let mut lines: BTreeMap<i64, String> = BTreeMap::new();
            pieces.into_iter().for_each(|(text, _, baseline)| lines.entry(baseline).or_default().push_str(&text));
            (boxes, lines)
        };
        let (open, again) = (lines(drawn(&product, &artifact)), lines(drawn(&product, &product.open(&saved).unwrap())));
        assert_eq!(open.0.len(), 4, "two boxes and the two rectangles of the group: {:?}", open.0);
        assert_eq!(open, again, "{expected}");
    }
}

/// An object drawn as Hangul draws it is no loss of an export; one with a part that is not measured is.
#[test]
fn only_objects_that_are_not_drawn_whole_are_losses() {
    let product = Product::new();
    let losses = |bytes: &[u8]| -> usize {
        let request = serde_json::from_value(serde_json::json!({"artifact_id": "a", "expected_revision": 0, "format": "pdf", "required_editability": "none"})).unwrap();
        let out = HwpxEngine.export(&product.open(bytes).unwrap(), &request, &product.ctx()).unwrap();
        out.diagnostics.iter().filter(|d| d.code == crate::diag::FLOATING_NOT_RENDERED).count()
    };
    assert_eq!(losses(&mixed()), 0);
    let cases = rows(CASES);
    // Two of the six rectangles of D06 are filled with a picture.
    assert_eq!(losses(&file(cases["D06"]["body"].as_str().unwrap())), 2);
    // Shape 2 of the file numbers its paragraphs; the texts of objects are drawn without numbers.
    let text = cases["D11"]["body"].as_str().unwrap();
    assert_eq!(losses(&file(text)), 0);
    let (before, inside) = text.split_once("<hp:drawText").unwrap();
    let numbered = format!("{before}<hp:drawText{}", inside.replacen(r#"paraPrIDRef="0""#, r#"paraPrIDRef="2""#, 1));
    assert_eq!(losses(&file(&numbered)), 1);
}
