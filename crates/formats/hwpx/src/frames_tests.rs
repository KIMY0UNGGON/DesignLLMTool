//! Paragraph borders and background: what is read of them, and what is drawn against what Hangul 11 draws ([`crate::frames`]).
//!
//! `paragraph-borders.jsonl` holds the paragraphs of each case and what Hangul's PDF of it shows; the files are built here as
//! `paragraph_borders.py` builds them, from the same file that Hangul saved.
use std::collections::BTreeMap;

use designllm_contracts::{BorderMode, BorderSide, EngineAdapter, Operation, Primitive, RenderScene, EMU_PER_HWPUNIT};
use serde_json::Value;

use crate::floating_tests::hu;
use crate::hangul_axes::Product;
use crate::header::{BorderFill, BorderLine, ParaBorder};
use crate::section::PBlock;
use crate::HwpxEngine;

const CASES: &str = include_str!("../tests/oracle/paragraph-borders.jsonl");
const COLORS: [&str; 4] = ["#FF0000", "#0000FF", "#FFFF00", "#00FF00"];
/// What the PDF's grid of 12 moves (HWPUNIT): both ends of a side, and the end of a line. It writes a baseline up to 95 low.
const GRID: i64 = 36;
const LOW: i64 = 95;
/// A dash and the gap after it are up to this long for a line 1 mm wide; Hangul's line can end before the side does.
const DASH: i64 = 1060;

fn cases() -> Vec<Value> {
    CASES.lines().filter(|line| !line.trim().is_empty()).map(|line| serde_json::from_str(line).unwrap()).collect()
}

fn n(value: &Value) -> i64 {
    value.as_i64().unwrap()
}

// ---------------------------------------------------------------------- the files

fn border_fill(id: usize, p: &Value) -> String {
    let side = |name: &str, letter: char| {
        let kind = if p["sides"].as_str().unwrap().contains(letter) { p["kind"].as_str().unwrap() } else { "NONE" };
        format!(r#"<hh:{name} type="{kind}" width="{} mm" color="{}"/>"#, p["width"].as_str().unwrap(), p["color"].as_str().unwrap())
    };
    let brush = p["fill"].as_str().map_or(String::new(), |fill| format!(r##"<hc:fillBrush><hc:winBrush faceColor="{fill}" hatchColor="#999999" alpha="0"/></hc:fillBrush>"##));
    format!(
        r##"<hh:borderFill id="{id}" threeD="0" shadow="0" centerLine="NONE" breakCellSeparateLine="0"><hh:slash type="NONE" Crooked="0" isCounter="0"/><hh:backSlash type="NONE" Crooked="0" isCounter="0"/>{}{}{}{}<hh:diagonal type="SOLID" width="0.1 mm" color="#000000"/>{brush}</hh:borderFill>"##,
        side("leftBorder", 'L'), side("rightBorder", 'R'), side("topBorder", 'T'), side("bottomBorder", 'B')
    )
}

fn para_shape(id: usize, fill: usize, p: &Value) -> String {
    // `hp:default` holds twice the values of `hp:case`.
    let margin = |k: i64| {
        let value = |name: &str, v: &Value| format!(r#"<hc:{name} value="{}" unit="HWPUNIT"/>"#, n(v) * k);
        format!(
            r#"<hh:margin>{}{}{}{}{}</hh:margin><hh:lineSpacing type="PERCENT" value="{}" unit="HWPUNIT"/>"#,
            value("intent", &p["margins"][2]), value("left", &p["margins"][0]), value("right", &p["margins"][1]), value("prev", &p["space"][0]), value("next", &p["space"][1]), n(&p["line"])
        )
    };
    let o = &p["offsets"];
    format!(
        r#"<hh:paraPr id="{id}" tabPrIDRef="0" condense="0" fontLineHeight="0" snapToGrid="1" suppressLineNumbers="0" checked="0"><hh:align horizontal="JUSTIFY" vertical="BASELINE"/><hh:heading type="NONE" idRef="0" level="0"/><hh:breakSetting breakLatinWord="KEEP_WORD" breakNonLatinWord="KEEP_WORD" widowOrphan="0" keepWithNext="0" keepLines="0" pageBreakBefore="0" lineWrap="BREAK"/><hh:autoSpacing eAsianEng="0" eAsianNum="0"/><hp:switch><hp:case hp:required-namespace="http://www.hancom.co.kr/hwpml/2016/HwpUnitChar">{}</hp:case><hp:default>{}</hp:default></hp:switch><hh:border borderFillIDRef="{fill}" offsetLeft="{}" offsetRight="{}" offsetTop="{}" offsetBottom="{}" connect="{}" ignoreMargin="{}"/></hh:paraPr>"#,
        margin(1), margin(2), n(&o[0]), n(&o[1]), n(&o[2]), n(&o[3]), n(&p["connect"]), n(&p["ignore"])
    )
}

/// The file of a case: the lines A, the paragraphs of the case (of a cell, in a table of one cell), and Z.
fn file(case: &Value) -> Vec<u8> {
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/hangul-oracle/shape/base.hwpx");
    let mut package = designllm_package::Package::open(&std::fs::read(base).unwrap()).unwrap();
    let part = |package: &designllm_package::Package, name: &str| String::from_utf8(package.part(name).unwrap().to_vec()).unwrap();
    let header = part(&package, crate::package::HEADER);
    let shapes = header.matches("<hh:paraPr ").count();
    let paragraph = |shape: usize, content: &str| format!(r#"<hp:p id="0" paraPrIDRef="{shape}" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0"><hp:run charPrIDRef="0">{content}</hp:run></hp:p>"#);
    let line = |shape: usize, text: &str| paragraph(shape, &format!("<hp:t>{text}</hp:t>"));
    let paras = case["paras"].as_array().unwrap();
    let mut body: String = paras.iter().enumerate().map(|(i, p)| line(shapes + i, p["text"].as_str().unwrap())).collect();
    if case["case"].as_str().unwrap().starts_with("cell") {
        body = paragraph(0, &format!(
            r#"<hp:tbl id="100000001" zOrder="1" textWrap="TOP_AND_BOTTOM" textFlow="BOTH_SIDES" lock="0" dropcapstyle="None" numberingType="NONE" pageBreak="CELL" repeatHeader="0" rowCnt="1" colCnt="1" cellSpacing="0" borderFillIDRef="1" noAdjust="0"><hp:sz width="30000" widthRelTo="ABSOLUTE" height="1000" heightRelTo="ABSOLUTE" protect="0"/><hp:pos treatAsChar="1" affectLSpacing="0" flowWithText="1" allowOverlap="0" holdAnchorAndSO="0" vertRelTo="PARA" horzRelTo="PARA" vertAlign="TOP" horzAlign="LEFT" vertOffset="0" horzOffset="0"/><hp:outMargin left="0" right="0" top="0" bottom="0"/><hp:inMargin left="0" right="0" top="0" bottom="0"/><hp:tr><hp:tc name="" header="0" hasMargin="0" protect="0" editable="0" dirty="0" borderFillIDRef="1"><hp:subList id="" textDirection="HORIZONTAL" lineWrap="BREAK" vertAlign="TOP" linkListIDRef="0" linkListNextIDRef="0" textWidth="0" textHeight="0" hasTextRef="0" hasNumRef="0">{body}</hp:subList><hp:cellAddr colAddr="0" rowAddr="0"/><hp:cellSpan colSpan="1" rowSpan="1"/><hp:cellSz width="30000" height="1000"/><hp:cellMargin left="141" right="141" top="141" bottom="141"/></hp:tc></hp:tr></hp:tbl>"#
        ));
    }
    let section = part(&package, "Contents/section0.xml");
    let lead = section.find("</hp:p>").unwrap() + "</hp:p>".len();
    package.set_part("Contents/section0.xml", format!("{}{}{body}{}</hs:sec>", &section[..lead], line(0, "A"), line(0, "Z")).into_bytes()).unwrap();
    let fills: String = paras.iter().enumerate().map(|(i, p)| border_fill(3 + i, p)).collect();
    let new: String = paras.iter().enumerate().map(|(i, p)| para_shape(shapes + i, 3 + i, p)).collect();
    let header = header
        .replacen(r#"<hh:borderFills itemCnt="2">"#, &format!(r#"<hh:borderFills itemCnt="{}">"#, 2 + paras.len()), 1)
        .replacen("</hh:borderFills>", &format!("{fills}</hh:borderFills>"), 1)
        .replacen(&format!(r#"<hh:paraProperties itemCnt="{shapes}">"#), &format!(r#"<hh:paraProperties itemCnt="{}">"#, shapes + paras.len()), 1)
        .replacen("</hh:paraProperties>", &format!("{new}</hh:paraProperties>"), 1);
    package.set_part(crate::package::HEADER, header.into_bytes()).unwrap();
    package.encode().unwrap()
}

/// Two paragraphs without a frame.
fn plain() -> Vec<u8> {
    let mut case = cases().into_iter().find(|case| case["case"] == "none").unwrap();
    let p = case["paras"][0].clone();
    case["paras"].as_array_mut().unwrap().push(p);
    file(&case)
}

fn file_of(name: &str) -> Vec<u8> {
    file(cases().iter().find(|case| case["case"] == name).unwrap())
}

// ---------------------------------------------------------------------- what is drawn

/// A colour, and the left, top, right and bottom.
type ColorBox = (String, [i64; 4]);

/// A page: the left and the baseline of each line, and the boxes by colour.
#[derive(Default)]
struct Page {
    lines: Vec<(i64, i64)>,
    boxes: Vec<ColorBox>,
}

/// The boxes that touch above one another, or side by side, as one; `gap` is how far apart they may lie.
fn merged(mut boxes: Vec<ColorBox>, gap: i64) -> Vec<ColorBox> {
    boxes.sort();
    let same = |a: i64, b: i64| (a - b).abs() <= GRID;
    let meets = |a: &[i64; 4], b: &[i64; 4], low: usize| a[low] <= b[low + 2] + gap && b[low] <= a[low + 2] + gap;
    let joins = |a: &[i64; 4], b: &[i64; 4]| (same(a[0], b[0]) && same(a[2], b[2]) && meets(a, b, 1)) || (same(a[1], b[1]) && same(a[3], b[3]) && meets(a, b, 0));
    let mut out: Vec<ColorBox> = Vec::new();
    for (color, mut rect) in boxes {
        while let Some(at) = out.iter().position(|(other, old)| *other == color && joins(old, &rect)) {
            let (_, old) = out.remove(at);
            rect = [old[0].min(rect[0]), old[1].min(rect[1]), old[2].max(rect[2]), old[3].max(rect[3])];
        }
        out.push((color, rect));
    }
    out.sort();
    out
}

fn drawn(scene: &RenderScene) -> Vec<Page> {
    let page = |page: &designllm_contracts::RenderPage| {
        let mut out = Page::default();
        for primitive in &page.primitives {
            match primitive {
                Primitive::Text { origin, text, .. } if !text.trim().is_empty() => out.lines.push((hu(origin.x), hu(origin.y))),
                Primitive::Shape { bounds, style, .. } if COLORS.contains(&style.fill.as_str()) => {
                    out.boxes.push((style.fill.clone(), [hu(bounds.x), hu(bounds.y), hu(bounds.x + bounds.width), hu(bounds.y + bounds.height)]));
                }
                Primitive::Line { from, to, style, .. } if COLORS.contains(&style.stroke.as_str()) => {
                    assert!(style.stroke_dash.is_some());
                    let half = hu(style.stroke_width) / 2;
                    let (dx, dy) = if from.x == to.x { (half, 0) } else { (0, half) };
                    out.boxes.push((style.stroke.clone(), [hu(from.x) - dx, hu(from.y) - dy, hu(to.x) + dx, hu(to.y) + dy]));
                }
                _ => {}
            }
        }
        out.lines.dedup_by_key(|line| line.1);
        out
    };
    scene.pages.iter().map(page).collect()
}

fn measured(case: &Value) -> Vec<Page> {
    let page = |page: &Value| Page {
        lines: page["lines"].as_array().unwrap().iter().map(|line| (n(&line[1]), n(&line[2]))).collect(),
        boxes: page["boxes"].as_array().unwrap().iter().map(|b| {
            let mut rect = [1, 2, 3, 4].map(|i| n(&b[i]));
            let name = b[0].as_str().unwrap();
            let (color, width) = name.split_once('/').map_or((name, 0), |(color, width)| (color, width.parse().unwrap()));
            // The box of a line has no room for its width.
            let at = usize::from(rect[0] != rect[2]);
            (rect[at], rect[at + 2]) = (rect[at] - width / 2, rect[at + 2] + width / 2);
            (color.to_string(), rect)
        }).collect(),
    };
    case["pages"].as_array().unwrap().iter().map(page).collect()
}

fn differences(case: &Value, ours: &[Page]) -> Vec<String> {
    let theirs = measured(case);
    let dashed = case["paras"].as_array().unwrap().iter().any(|p| p["kind"] == "DASH");
    let (gap, off) = if dashed { (DASH, DASH) } else { (GRID, GRID) };
    let mut out = Vec::new();
    if ours.len() != theirs.len() {
        out.push(format!("{} pages, Hangul {}", ours.len(), theirs.len()));
    }
    for (number, (a, b)) in ours.iter().zip(&theirs).enumerate() {
        let line = |(a, b): (&(i64, i64), &(i64, i64))| (a.0 - b.0).abs() <= GRID && (-GRID..=LOW).contains(&(b.1 - a.1));
        if a.lines.len() != b.lines.len() || !a.lines.iter().zip(&b.lines).all(line) {
            out.push(format!("p{number} lines {:?}, Hangul {:?}", a.lines, b.lines));
        }
        let (a, b) = (merged(a.boxes.clone(), gap), merged(b.boxes.clone(), gap));
        let near = |(a, b): (&ColorBox, &ColorBox)| a.0 == b.0 && a.1.iter().zip(&b.1).all(|(a, b)| (a - b).abs() <= off);
        if a.len() != b.len() || !a.iter().zip(&b).all(near) {
            out.push(format!("p{number} boxes\n  ours   {a:?}\n  Hangul {b:?}"));
        }
    }
    out
}

/// Hangul 11 PDF baselines of the line after the table, in HWPUNIT (bugs/hwpx-cell-last-space-after.md).
#[test]
fn last_paragraph_spacing_does_not_grow_the_cell() {
    let product = Product::new();
    let template = cases().into_iter().find(|case| case["case"] == "cell_last").unwrap();
    for (count, margin, short) in [(1, 0, 16098), (1, 300, 16698), (2, 0, 17695), (2, 300, 18296)] {
        for (height, expected) in [(1000, short), (6500, 21095)] {
            let measured = [0, 1000].map(|after| {
                let mut case = template.clone();
                case["paras"][1]["space"][1] = after.into();
                case["paras"][1]["offsets"] = serde_json::json!([0, 0, 0, 0]);
                if count == 1 { case["paras"].as_array_mut().unwrap().remove(0); }
                let bytes = crate::character_spacing_tests::replace_part(&file(&case), "Contents/section0.xml", |xml| {
                    xml.replace(r#"width="30000" height="1000""#, &format!(r#"width="30000" height="{height}""#))
                       .replace(r#"widthRelTo="ABSOLUTE" height="1000""#, &format!(r#"widthRelTo="ABSOLUTE" height="{height}""#))
                       .replace(r#"<hp:inMargin left="0" right="0" top="0" bottom="0""#, &format!(r#"<hp:inMargin left="0" right="0" top="{margin}" bottom="{margin}""#))
                });
                let scene = HwpxEngine.layout(&product.open(&bytes).unwrap(), &product.ctx()).unwrap();
                let y = drawn(&scene)[0].lines.last().unwrap().1;
                assert!((-GRID..=LOW).contains(&(expected - y)), "{count} paragraphs, margin {margin}, height {height}, after {after}: {y} vs {expected}");
                y
            });
            assert_eq!(measured[0], measured[1]);
        }
    }
}

/// No line of text moves for a frame, and every line and background lies where Hangul 11 draws it.
#[test]
fn paragraph_borders_and_backgrounds_are_drawn_where_hangul_draws_them() {
    let product = Product::new();
    // The running text between margins breaks into one line less with the bundled fonts than with Hangul's.
    let fonts = std::env::var_os("DLT_HANGUL_SYSTEM_FONTS").is_some();
    let cases: Vec<Value> = cases().into_iter().filter(|case| fonts || !["indent", "hanging", "ignore_indent", "ignore_hanging"].contains(&case["case"].as_str().unwrap())).collect();
    let found: BTreeMap<&str, Vec<String>> = cases
        .iter()
        .map(|case| {
            let artifact = product.open(&file(case)).unwrap();
            let scene = HwpxEngine.layout(&artifact, &product.ctx()).unwrap();
            (case["case"].as_str().unwrap(), differences(case, &drawn(&scene)))
        })
        .filter(|(_, found)| !found.is_empty())
        .collect();
    let report: String = found.iter().map(|(name, found)| format!("{name}: {}\n", found.join("\n  "))).collect();
    assert!(found.is_empty(), "{} of {} cases differ:\n{report}", found.len(), cases.len());
}

#[test]
fn story_borders_and_shading_follow_the_text_to_its_page_position() {
    use crate::character_spacing_tests::replace_part;
    let product = Product::new();
    let case = cases().into_iter().find(|c| c["case"] == "box_fill").unwrap();
    let fill = border_fill(3, &case["paras"][0]);
    let drawing: Value = include_str!("../tests/oracle/drawing-cases.jsonl").lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()).find(|row| row["case"] == "D11").unwrap();
    let textbox = crate::drawing_tests::file(drawing["body"].as_str().unwrap());
    for (source, labels) in [
        (include_bytes!("../tests/fixtures/page_stories/hf_basic.hwpx").as_slice(), &["머리말 글", "꼬리말 글"][..]),
        (include_bytes!("../tests/fixtures/page_stories/en_with-footnote.hwpx").as_slice(), &["각주 내용", "미주 내용"][..]),
        (textbox.as_slice(), &["가나다라"][..]),
    ] {
        let bytes = replace_part(source, crate::package::HEADER, |xml| {
            xml.replace(r#"<hh:borderFills itemCnt="2">"#, r#"<hh:borderFills itemCnt="3">"#)
                .replace("</hh:borderFills>", &format!("{fill}</hh:borderFills>"))
                .replace(r#"<hh:border borderFillIDRef="1""#, r#"<hh:border borderFillIDRef="3""#)
                .replace(r#"<hh:border borderFillIDRef="2""#, r#"<hh:border borderFillIDRef="3""#)
        });
        let scene = HwpxEngine.layout(&product.open(&bytes).unwrap(), &product.ctx()).unwrap();
        for label in labels {
            let (items, index, origin) = scene.pages.iter().find_map(|page| {
                page.primitives.iter().enumerate().find_map(|(i, item)| match item {
                    Primitive::Text { text, origin, .. } if text.contains(label) => Some((&page.primitives, i, origin)),
                    _ => None,
                })
            }).unwrap_or_else(|| panic!("missing {label}"));
            let id = items[..index].iter().rev().find_map(|item| match item {
                Primitive::Shape { node_id, style, bounds: b, .. } if style.fill == "#FFFF00"
                    && (b.x..b.x + b.width).contains(&origin.x) && (b.y..b.y + b.height).contains(&origin.y) => Some(node_id),
                _ => None,
            }).unwrap_or_else(|| panic!("no background behind {label}"));
            assert_eq!(items.iter().filter(|p| matches!(p, Primitive::Shape { node_id, style, .. } if node_id == id && style.fill == "#FF0000")).count(), 4, "{label}");
        }
    }
}

/// The border fill, the offsets and the two switches of each paragraph as the file has them.
#[test]
fn the_border_and_the_background_of_a_paragraph_are_read() {
    let read = |name: &str| {
        let product = Product::new();
        let (_, loaded) = crate::doc::load_bytes(&file_of(name), &product.assets).unwrap();
        let mut found: Vec<(BorderFill, ParaBorder)> = Vec::new();
        crate::export::walk_blocks(&loaded.sections[0].blocks, &mut |block| {
            if let PBlock::Para(p) = block {
                let border = loaded.header.para_pr(p.para_pr).unwrap().border.clone().unwrap();
                found.push((loaded.header.border_fills[&border.fill].clone(), border));
            }
        });
        // Without the paragraph of the page setup, A and Z.
        found.drain(2..found.len() - 1).collect::<Vec<_>>()
    };
    let line = |kind: &str, mm: f64| Some(BorderLine { kind: kind.into(), width: (mm * 36_000.0) as i64, color: "#FF0000".into() });

    let (fill, border) = read("box_wide_offsets").remove(0);
    let sides = [(); 4].map(|()| line("SOLID", 1.0));
    assert_eq!(fill, BorderFill { sides, face: Some("#FFFF00".into()) });
    assert_eq!(border, ParaBorder { fill: 3, offsets: [300, 500, 700, 900].map(|v| v * EMU_PER_HWPUNIT), connect: false, ignore_margin: false });

    let (fill, _) = read("top_only").remove(0);
    assert_eq!(fill, BorderFill { sides: [None, None, line("SOLID", 0.12), None], face: None });
    assert_eq!(read("double").remove(0).0.sides[0], line("DOUBLE_SLIM", 1.0));
    let (fill, _) = read("none").remove(0);
    assert!(!fill.paints() && fill == BorderFill::default());

    let both = read("connect_ignore_one");
    assert_eq!(both.iter().map(|(_, border)| (border.connect, border.ignore_margin)).collect::<Vec<_>>(), [(true, true), (true, false)]);
}

/// The border and the background that an edit gives a paragraph are drawn at once, and the same after saving.
#[test]
fn an_edited_border_is_drawn_and_kept() {
    let product = Product::new();
    let edit = |doc: &designllm_contracts::FlowDocument, borders: Option<Vec<BorderSide>>, border_mode, shading: &str| {
        let paragraph_ids = doc.sections[0].blocks[2..4].iter().map(|b| designllm_flow::tree::block_id(b).to_string()).collect();
        Operation::SetBordersShading { paragraph_ids, range: None, borders, border_mode, shading: Some(shading.into()) }
    };
    let layout = |artifact: &designllm_contracts::Artifact| {
        let scene = HwpxEngine.layout(artifact, &product.ctx()).unwrap();
        let frames = scene.pages[0].primitives.iter().filter_map(|primitive| match primitive {
            Primitive::Shape { bounds, style, .. } => Some((style.fill.clone(), hu(bounds.y), hu(bounds.height))),
            _ => None,
        });
        (frames.collect::<Vec<_>>(), drawn(&scene).remove(0).lines)
    };
    let source = plain();
    let plain = product.open(&source).unwrap();
    let (none, lines) = layout(&plain);
    assert!(none.is_empty());

    let operation = edit(crate::body(&plain).unwrap(), Some(vec![BorderSide::Top, BorderSide::Bottom]), BorderMode::Add, "#DDEEFF");
    let framed = HwpxEngine.prepare_change(&plain, &[operation], &product.ctx()).unwrap().artifact;
    let (frames, moved) = layout(&framed);
    // A background and two lines for each of the two paragraphs, which are 1600 high; the text stays where it was.
    let top = 13_120;
    let faces: Vec<_> = frames.iter().filter(|frame| frame.0 == "#DDEEFF").map(|frame| (frame.1, frame.2)).collect();
    assert_eq!(faces, [(top, 1600), (top + 1600, 1600)]);
    assert_eq!((frames.len(), &moved), (6, &lines));

    let save = |changes: &[Operation]| product.change(&source, |_| changes.to_vec()).unwrap();
    let add = edit(crate::body(&plain).unwrap(), Some(vec![BorderSide::Top, BorderSide::Bottom]), BorderMode::Add, "#DDEEFF");
    let saved = save(std::slice::from_ref(&add));
    assert_eq!(layout(&product.open(&saved).unwrap()), (frames, moved));
    if let Some(dir) = std::env::var_os("DLT_FLOAT_DUMP") {
        std::fs::write(std::path::Path::new(&dir).join("paragraph_borders.hwpx"), &saved).unwrap();
    }

    let clear = edit(crate::body(&plain).unwrap(), Some(Vec::new()), BorderMode::Replace, "none");
    assert_eq!(layout(&product.open(&save(&[add, clear])).unwrap()), (Vec::new(), lines));
}
