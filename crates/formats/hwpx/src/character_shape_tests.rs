//! 자간, 장평, 상대 크기 and 글자 위치 (docs/office/hangul-character-shape-model.md). `character_shape_replay` lays out the measured matrix and
//! compares it with what Hangul drew; it needs Hangul's fonts (`DLT_HANGUL_SYSTEM_FONTS=1`). The other tests run with the repository's
//! fonts, whose widths differ, and compare with the same text without the setting.
use designllm_contracts::{Artifact, EngineAdapter, FlowBlock, Operation, Primitive, RenderScene, StylePatch, TextRange};
use serde_json::Value;

use crate::character_spacing_tests::{header_xml, replace_part};
use crate::hangul_axes::Product;
use crate::page_stories_tests::pt;
use crate::HwpxEngine;

const BASE: &[u8] = include_bytes!("../tests/fixtures/page_stories/para_left.hwpx");
const MATRIX: &str = include_str!("../../../../docs/office/hangul-character-shape.jsonl");
/// The character kinds of the matrix (`RUNS` of tests/hangul-oracle/character_shape.py), each eight times in a run.
const KINDS: [(&str, &str); 22] = [
    ("ko", "가"), ("ko_sp", "가 "), ("en_i", "i"), ("en_W", "W"), ("en_i_sp", "i "), ("digit", "1"), ("period", "."), ("comma", ","), ("paren", "("), ("excl", "!"),
    ("dquote", "&quot;"), ("ideo_period", "。"), ("hanja", "漢"), ("kana", "あ"), ("kata", "ア"), ("dot", "ㆍ"), ("refmark", "※"), ("quote", "“"), ("greek", "α"),
    ("cyr", "Ж"), ("dash", "—"), ("fullA", "Ａ"),
];
const NAT: &str = "한글 문서의 자간과 장평을 비교한다. 가나다라마바사아자차카타파하 갸냐더려묘뵤슈츄 Layout page break 2026년 HWPX 표와 단락이 이어진다.";
const CLASSES: [&str; 7] = ["HANGUL", "LATIN", "HANJA", "JAPANESE", "OTHER", "SYMBOL", "USER"];
const LEFT: f64 = 85.04;

/// A character shape: size (HWPUNIT), 장평, 자간, 상대 크기 and 글자 위치 by class.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Shape {
    height: i64,
    ratio: [i64; 7],
    spacing: [i64; 7],
    size: [i64; 7],
    offset: [i64; 7],
}

const PLAIN: Shape = Shape { height: 1000, ratio: [100; 7], spacing: [0; 7], size: [100; 7], offset: [0; 7] };

/// The setting `name` of the matrix (`CONFIGS`).
fn config(name: &str, height: i64) -> Shape {
    let plain = Shape { height, ..PLAIN };
    let parts: Vec<&str> = name.split('_').collect();
    let number = |text: &str| text.parse::<i64>().unwrap();
    let by = |class: &str, value: i64, other: i64| if class == "all" { [value; 7] } else { CLASSES.map(|name| if name == class { value } else { other }) };
    match parts[..] {
        ["ctrl"] => plain,
        ["sp", class, value] => Shape { spacing: by(class, number(value), 0), ..plain },
        ["rt", class, value] => Shape { ratio: by(class, number(value), 100), ..plain },
        ["rel", "all", value] => Shape { size: [number(value); 7], ..plain },
        ["off", "all", value] => Shape { offset: [number(value); 7], ..plain },
        [ratio, spacing] => Shape { ratio: [number(&ratio[2..]); 7], spacing: [number(&spacing[2..]); 7], ..plain },
        _ => panic!("{name}"),
    }
}

/// A document of 425.2 pt wide lines: each paragraph has an alignment and runs of a text (XML) and a shape. `font` stands in for 함초롬바탕.
fn document(font: &str, paragraphs: &[(&str, Vec<(String, Shape)>)]) -> Vec<u8> {
    let mut shapes: Vec<Shape> = Vec::new();
    for (_, shape) in paragraphs.iter().flat_map(|p| &p.1) {
        if !shapes.contains(shape) { shapes.push(*shape); }
    }
    let element = |xml: &str, open: &str, close: &str| {
        let start = xml.find(open).unwrap();
        xml[start..start + xml[start..].find(close).unwrap() + close.len()].to_string()
    };
    let values = |name: &str, values: [i64; 7]| {
        let attributes: String = CLASSES.iter().zip(values).map(|(class, value)| format!(r#" {}="{value}""#, class.to_lowercase())).collect();
        format!("<hh:{name}{attributes}/>")
    };
    let header = replace_part(BASE, "Contents/header.xml", |xml| {
        let plain = element(&xml, r#"<hh:charPr id="0""#, "</hh:charPr>");
        let added: String = shapes.iter().enumerate().map(|(n, shape)| {
            let mut own = plain.replacen(r#"id="0" height="1000""#, &format!(r#"id="{}" height="{}""#, 100 + n, shape.height), 1);
            for (name, set) in [("ratio", shape.ratio), ("spacing", shape.spacing), ("relSz", shape.size), ("offset", shape.offset)] {
                own = own.replacen(&element(&plain, &format!("<hh:{name} "), "/>"), &values(name, set), 1);
            }
            own
        }).collect();
        let paragraph = element(&xml, r#"<hh:paraPr id="0""#, "</hh:paraPr>");
        let aligned: String = ["LEFT", "RIGHT"].iter().enumerate().map(|(n, align)| {
            paragraph.replacen(r#"id="0""#, &format!(r#"id="{}""#, 100 + n), 1).replacen("JUSTIFY", align, 1)
        }).collect();
        let xml = xml.replace("함초롬바탕", font).replacen("</hh:charProperties>", &format!("{added}</hh:charProperties>"), 1).replacen("</hh:paraProperties>", &format!("{aligned}</hh:paraProperties>"), 1);
        ["char", "para"].iter().fold(xml, |xml, kind| {
            let count = xml.matches(&format!("<hh:{kind}Pr ")).count();
            let start = xml.find(&format!("<hh:{kind}Properties ")).unwrap();
            let end = start + xml[start..].find('>').unwrap();
            format!(r#"{}<hh:{kind}Properties itemCnt="{count}"{}"#, &xml[..start], &xml[end..])
        })
    });
    replace_part(&header, "Contents/section0.xml", |xml| {
        let root = xml.find("<hp:p ").unwrap();
        let properties = element(&xml, "<hp:secPr", "</hp:secPr>").replacen(r#"right="7504""#, r#"right="8504""#, 1);
        let body: String = paragraphs.iter().enumerate().map(|(n, (align, runs))| {
            let align = match *align { "LEFT" => 100, "RIGHT" => 101, _ => 0 };
            let runs: String = runs.iter().enumerate().map(|(k, (text, shape))| {
                let first = if n + k == 0 { properties.as_str() } else { "" };
                format!(r#"<hp:run charPrIDRef="{}">{first}<hp:t>{text}</hp:t></hp:run>"#, 100 + shapes.iter().position(|s| s == shape).unwrap())
            }).collect();
            format!(r#"<hp:p id="0" paraPrIDRef="{align}" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0">{runs}</hp:p>"#)
        }).collect();
        format!("{}{body}</hs:sec>", &xml[..root])
    })
}

/// A laid out document and the ids of the runs of its paragraphs.
struct Laid {
    scene: RenderScene,
    runs: Vec<Vec<String>>,
}

fn lay(bytes: &[u8]) -> Laid {
    let product = Product::new();
    laid(&product, &product.open(bytes).unwrap())
}

fn laid(product: &Product, artifact: &Artifact) -> Laid {
    let runs = crate::body(artifact).unwrap().sections[0].blocks.iter().map(|block| match block {
        FlowBlock::Paragraph(p) => p.runs.iter().map(|run| run.id.clone()).collect(),
        _ => Vec::new(),
    }).collect();
    Laid { scene: HwpxEngine.layout(artifact, &product.ctx()).unwrap(), runs }
}

/// A drawn piece of a run: the edges of its graphemes from the left, its base line and its font size (pt), and its text.
#[derive(Debug)]
struct Piece {
    x: Vec<f64>,
    baseline: f64,
    size: f64,
    text: String,
}

impl Laid {
    /// One piece per source run and line, even when the outline scale changes inside it.
    fn pieces(&self, n: usize) -> Vec<Piece> {
        let mut pieces = Vec::<Piece>::new();
        for page in &self.scene.pages {
            let mut previous = None;
            for primitive in &page.primitives {
                let Primitive::Text { node_id, origin, text, style, shaped, .. } = primitive else { continue };
                if !self.runs[n].contains(node_id) { continue; }
                let key = (node_id, origin.y);
                let mut x = shaped.caret_x.iter().map(|x| pt(origin.x + x));
                if previous == Some(key) {
                    let last = pieces.last_mut().unwrap();
                    assert_eq!(last.x.last().copied(), x.next());
                    last.x.extend(x);
                    last.text.push_str(text);
                } else {
                    pieces.push(Piece { x: x.collect(), baseline: pt(origin.y), size: pt(style.font_size), text: text.clone() });
                }
                previous = Some(key);
            }
        }
        pieces
    }
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

/// The distance between two characters of the run `text`, a unit repeated, whose graphemes start at `x`.
fn step(x: &[f64], unit: usize) -> f64 {
    median(x.windows(unit + 1).step_by(unit).map(|w| w[unit] - w[0]).collect())
}

/// Every setting of the matrix: the distance between equal characters, the move of the base line, the size, the line breaks and the
/// line ends, against Hangul's.
#[test]
#[ignore = "DLT_HANGUL_SYSTEM_FONTS=1 with 함초롬바탕 and 맑은 고딕"]
fn character_shape_replay() {
    let records: Vec<Value> = MATRIX.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let mut differ = Vec::new();
    let (mut compared, mut largest, mut doubled) = (0, 0.0f64, 0);
    for (font, face) in [("batang", "함초롬바탕"), ("malgun", "맑은 고딕")] {
        for size in [10i64, 20] {
            let mine = |kind: &str| records.iter().filter(move |r| r["font"] == font && r["size"] == size).filter(|r| r["kind"] == kind).collect::<Vec<_>>();
            let (runs, lines) = (mine("run"), [mine("nat"), mine("just"), mine("tail")].concat());
            let kind_of = |r: &Value| KINDS.iter().find(|kind| r["rt"] == kind.0).unwrap().1;
            let shape = |r: &Value| config(r["config"].as_str().unwrap(), size * 100);
            let reference = Shape { height: size * 100, ..PLAIN };
            let mut paragraphs: Vec<(&str, Vec<(String, Shape)>)> = runs.iter().map(|r| ("LEFT", vec![("가가".to_string(), reference), (kind_of(r).repeat(8), shape(r))])).collect();
            paragraphs.extend(lines.iter().map(|r| match r["kind"].as_str().unwrap() {
                "nat" => ("LEFT", vec![(NAT.to_string(), shape(r))]),
                "just" => ("JUSTIFY", vec![(NAT.to_string(), shape(r))]),
                _ => ("RIGHT", vec![("가i1。".to_string(), shape(r))]),
            }));
            let laid = lay(&document(face, &paragraphs));
            for (n, r) in runs.iter().enumerate() {
                let what = format!("{font} {size} {} {}", r["config"].as_str().unwrap(), r["rt"].as_str().unwrap());
                let steps: Vec<f64> = r["steps_pt"].as_array().unwrap().iter().filter_map(Value::as_f64).collect();
                let drawn = laid.pieces(n);
                // Without a setting the run and the two letters before it are one run.
                let (reference, run) = (&drawn[0], drawn.last().unwrap());
                let x = if drawn.len() == 1 { &run.x[2..] } else { &run.x[..] };
                // Hangul left letters out of the PDF with a ratio of 50 and a spacing of -50 (§그려지지 않은 글자).
                if steps.len() < 4 || r["drawn_of_expected"][0][0] != r["drawn_of_expected"][0][1] {
                    continue;
                }
                let unit = kind_of(r).replace("&quot;", "\"").chars().count();
                let (ours, theirs) = (step(x, unit), median(steps));
                // Hangul puts two of three characters one em wide at twice the distance with a ratio of 200 and a spacing of -50, and the
                // same characters with a space between them at the right one (§자간과 장평의 순서): not a rule the layout follows.
                if r["config"] == "rt200_sp-50" && (ours - size as f64).abs() < 0.01 && (theirs - 2.0 * ours).abs() < 0.2 {
                    doubled += 1;
                    continue;
                }
                compared += 1;
                largest = largest.max((ours - theirs).abs());
                // The PDF has units of 0.12 pt, and a character's place an error of half of it.
                if (ours - theirs).abs() > 0.13 {
                    differ.push(format!("{what}: {ours:.3}, Hangul {theirs:.3}"));
                }
                // The two letters before the run ended the line above in some of the measured paragraphs, which held several runs: the
                // record then has the pitch of the lines, 1.6 of the size, in it.
                let (moved, pitch) = (run.baseline - reference.baseline, 1.6 * size as f64);
                if let Some(theirs) = r["dy_pt"][0].as_f64().filter(|theirs| [0.0, pitch].iter().all(|above| (moved + above - theirs).abs() > 0.13)) {
                    differ.push(format!("{what}: base line {moved:.3}, Hangul {theirs:.3}"));
                }
            }
            for (n, r) in lines.iter().enumerate() {
                let what = format!("{font} {size} {} {}", r["kind"].as_str().unwrap(), r["config"].as_str().unwrap());
                let rows = laid.pieces(runs.len() + n);
                let count = |text: &str| text.chars().filter(|c| !c.is_whitespace()).count() as u64;
                let ours: Vec<u64> = rows.iter().map(|row| count(&row.text)).collect();
                let theirs: Vec<u64> = r["lines"].as_array().unwrap().iter().map(|line| line["n"].as_u64().unwrap()).collect();
                compared += 1;
                if ours != theirs {
                    differ.push(format!("{what}: lines of {ours:?}, Hangul {theirs:?}"));
                }
                if r["kind"] == "tail" {
                    let theirs = r["lines"][0]["x_first"].as_f64().unwrap();
                    if (rows[0].x[0] - theirs).abs() > 0.25 {
                        differ.push(format!("{what}: starts at {:.3}, Hangul {theirs:.3}", rows[0].x[0]));
                    }
                }
            }
        }
    }
    println!("{compared} compared, {} differ, the largest distance {largest:.3} pt, {doubled} doubled", differ.len());
    assert_eq!(doubled, 16);
    assert!(differ.is_empty(), "{}", differ.join("\n"));
}

fn close(ours: &[f64], expected: &[f64]) -> bool {
    ours.len() == expected.len() && ours.iter().zip(expected).all(|(a, b)| (a - b).abs() < 0.02)
}

/// `text` in each of `shapes`, one paragraph each after two plain letters: the widths of its characters, how far below the base line of
/// the letters it is drawn, and its size.
fn after_letters(text: &str, shapes: &[Shape]) -> (Vec<(Vec<f64>, f64, f64)>, Laid) {
    let paragraphs: Vec<_> = shapes.iter().map(|shape| ("LEFT", vec![("가가".to_string(), PLAIN), (text.to_string(), *shape)])).collect();
    let laid = lay(&document("함초롬바탕", &paragraphs));
    let runs = (0..shapes.len()).map(|n| {
        let pieces = laid.pieces(n);
        let (letters, run) = (&pieces[0], pieces.last().unwrap());
        let edges = if pieces.len() == 1 { &run.x[2..] } else { &run.x[..] };
        (edges.windows(2).map(|x| x[1] - x[0]).collect(), run.baseline - letters.baseline, run.size)
    }).collect();
    (runs, laid)
}

fn times(widths: &[f64], factors: &[f64]) -> Vec<f64> {
    widths.iter().zip(factors).map(|(width, factor)| width * factor).collect()
}

/// §장평: each character takes the ratio of its class, after its 자간 (§자간과 장평의 순서); the size stays.
#[test]
fn the_ratio_multiplies_the_widths_by_class() {
    let ratio = [50, 200, 80, 70, 100, 150, 100];
    let (runs, laid) = after_letters("가i漢あ。", &[PLAIN, Shape { ratio, ..PLAIN }, Shape { ratio: [50; 7], spacing: [50; 7], ..PLAIN }, Shape { ratio: [200; 7], spacing: [-50; 7], ..PLAIN }]);
    let plain = &runs[0].0;
    assert!(close(&runs[1].0, &times(plain, &[0.5, 2.0, 0.8, 0.7, 1.5])), "{runs:?}");
    assert!(close(&runs[2].0, &times(plain, &[0.75; 5])), "{runs:?}");
    assert!(close(&runs[3].0, plain), "{runs:?}");
    assert!(runs.iter().all(|run| run.1 == 0.0 && run.2 == 10.0), "{runs:?}");
    let scales: Vec<_> = laid.scene.pages[0].primitives.iter().filter_map(|p| match p {
        Primitive::Text { node_id, text, style, .. } if laid.runs[1].contains(node_id) => Some((text.as_str(), style.char_scale_x_milli)),
        _ => None,
    }).collect();
    assert_eq!(scales, [("가가", None), ("가", Some(500)), ("i", Some(2000)), ("漢", Some(800)), ("あ", Some(700)), ("。", Some(1500))]);
    assert!(laid.scene.diagnostics.iter().all(|d| d.code != "char_ratio_outline_not_scaled"));
}

/// A space is half the font size wide, with the 자간 of the Latin class and the 장평 of the Hangul class.
#[test]
fn a_space_takes_the_latin_spacing_and_the_hangul_ratio() {
    let set = |ratio: &str, spacing: &str| Shape { ratio: config(ratio, 1000).ratio, spacing: config(spacing, 1000).spacing, ..PLAIN };
    let shapes = [("ctrl", "ctrl", 5.0), ("rt_HANGUL_200", "ctrl", 10.0), ("rt_HANGUL_50", "ctrl", 2.5), ("rt_LATIN_200", "ctrl", 5.0), ("ctrl", "sp_LATIN_-50", 2.5), ("ctrl", "sp_HANGUL_-50", 5.0)];
    let paragraphs: Vec<_> = shapes.iter().map(|(ratio, spacing, _)| ("LEFT", vec![("가 가".to_string(), set(ratio, spacing))])).collect();
    let laid = lay(&document("함초롬바탕", &paragraphs));
    for (n, (ratio, spacing, width)) in shapes.iter().enumerate() {
        let edges: Vec<f64> = laid.pieces(n).iter().flat_map(|piece| piece.x.windows(2).zip(piece.text.chars()).map(|(x, c)| (c, x[1] - x[0])).collect::<Vec<_>>()).filter(|(c, _)| *c == ' ').map(|(_, width)| width).collect();
        assert!(close(&edges, &[*width]), "{ratio} {spacing}: {edges:?}");
    }
}

/// §상대 크기 and §글자 위치: the size and the base line change; the letters before the run, the other of the two values and the pitch of
/// the lines, 1.6 of the font size, do not.
#[test]
fn the_relative_size_and_the_offset_leave_the_lines_where_they_are() {
    let (runs, laid) = after_letters("가i", &[PLAIN, config("rel_all_250", 1000), config("rel_all_50", 1000), config("off_all_50", 1000), config("off_all_-100", 1000)]);
    let plain = &runs[0].0;
    for (n, (factor, below, size)) in [(1.0, 0.0, 10.0), (2.5, 0.0, 25.0), (0.5, 0.0, 5.0), (1.0, 5.0, 10.0), (1.0, -10.0, 10.0)].into_iter().enumerate() {
        let (widths, moved, drawn) = &runs[n];
        assert!(close(widths, &times(plain, &[factor; 2])) && close(&[*moved, *drawn], &[below, size]), "{n}: {runs:?}");
        let letters = |n: usize| laid.pieces(n)[0].baseline;
        assert!((letters(n) - letters(0) - 16.0 * n as f64).abs() < 0.13, "{n}: {}", letters(n));
    }
    // §글자 위치: a percentage of the size, not of the 상대 크기 (20 pt: +9.96 for +50).
    let (runs, _) = after_letters("가", &[config("off_all_50", 2000)]);
    assert!((runs[0].1 - 10.0).abs() < 0.05, "{runs:?}");
}

/// §오른쪽 맞춤과 줄 끝: the 자간 of the last character of a line is not in the line, so that the character ends where it does without 자간.
#[test]
fn the_spacing_after_the_last_character_is_not_in_the_line() {
    let shapes = [PLAIN, config("sp_all_50", 1000), config("sp_all_-50", 1000)];
    let paragraphs: Vec<_> = shapes.iter().map(|shape| ("RIGHT", vec![("가i1。".to_string(), *shape)])).collect();
    let laid = lay(&document("함초롬바탕", &paragraphs));
    let edges: Vec<Vec<f64>> = (0..3).map(|n| laid.pieces(n)[0].x.clone()).collect();
    let (plain, before_last) = (&edges[0], edges[0][3] - edges[0][0]);
    assert!((plain[4] - LEFT - 425.2).abs() < 0.05, "{edges:?}");
    assert!((edges[1][0] - (plain[0] - before_last / 2.0)).abs() < 0.02 && (edges[2][0] - (plain[0] + before_last / 2.0)).abs() < 0.02, "{edges:?}");
}

/// §줄 나눔 in the repository's font, whose widths differ from those of the measured text.
#[test]
fn a_narrower_shape_puts_more_characters_in_a_line() {
    let names = ["ctrl", "rt_all_95", "sp_all_-50", "rt_all_200", "off_all_50"];
    let mut paragraphs: Vec<_> = names.iter().map(|name| ("LEFT", vec![(NAT.to_string(), config(name, 1000))])).collect();
    paragraphs.push(("LEFT", vec![(NAT.to_string(), config("ctrl", 2000))]));
    let laid = lay(&document("함초롬바탕", &paragraphs));
    let lines: Vec<Vec<usize>> = (0..paragraphs.len()).map(|n| laid.pieces(n).iter().map(|piece| piece.text.trim().chars().count()).collect()).collect();
    assert!(lines[0].len() == 2 && lines[0][0] < lines[1][0] && lines[2].len() == 1, "{lines:?}");
    assert_eq!(lines[3], lines[5], "a ratio of 200 breaks as the double size does");
    assert_eq!(lines[4], lines[0], "the offset has no width");
}

#[test]
fn range_metrics_change_the_advance_and_ink_once_and_survive_a_save() {
    use designllm_contracts::{RenderProfile, RenderProvider};
    let product = Product::new();
    let bytes = document("Pretendard", &[("LEFT", vec![("가가가가".into(), Shape { height: 3000, ..PLAIN })])]);
    let artifact = product.open(&bytes).unwrap();
    let FlowBlock::Paragraph(p) = &crate::body(&artifact).unwrap().sections[0].blocks[0] else { panic!() };
    let operation = |spacing, scale| Operation::SetTextStyleRange {
        range: TextRange { paragraph_id: p.id.clone(), start: 0, end: 4 },
        patch: StylePatch { letter_spacing: Some(spacing), char_scale_x_milli: Some(scale), ..Default::default() },
    };
    let ink = |laid: &Laid| {
        let png = product.renderer.encode(&laid.scene, "png", &RenderProfile::default(), product.ctx().assets).unwrap();
        let (width, _, pixels) = designllm_render::decode_image(&png.bytes).unwrap();
        let (mut left, mut right) = (width, 0);
        for (i, _) in pixels.chunks_exact(4).enumerate().filter(|(_, pixel)| pixel[0] < 128 && pixel[3] > 0) {
            let x = i as u32 % width;
            left = left.min(x);
            right = right.max(x);
        }
        right - left + 1
    };
    let original = laid(&product, &artifact);
    let width = step(&original.pieces(0)[0].x, 1);
    let ops = [operation(-19_050, 800)];
    let changed = HwpxEngine.prepare_change(&artifact, &ops, &product.ctx()).unwrap().artifact;
    let edited = laid(&product, &changed);
    let saved = product.change(&bytes, |_| ops.into()).unwrap();
    let reopened = lay(&saved);
    let corrupt = replace_part(&saved, "Contents/header.xml", |xml| xml.replacen(r#"latin="-5""#, r#"latin="-4""#, 1));
    let report = HwpxEngine.verify_saved(&changed, &corrupt, &product.ctx()).unwrap();
    assert!(report.diagnostics.iter().any(|d| d.blocking && d.message.contains("character spacing or width")));
    assert!((step(&edited.pieces(0)[0].x, 1) - width * 0.76).abs() < 0.01);
    assert_eq!(edited.pieces(0)[0].x, reopened.pieces(0)[0].x);
    let narrower = ink(&edited);
    assert!(narrower < ink(&original));
    assert_eq!(narrower, ink(&reopened));
    let reset = product.change(&saved, |_| vec![operation(0, 1000)]).unwrap();
    assert_eq!(ink(&lay(&reset)), ink(&original));
    assert_eq!(header_xml(&reset), header_xml(&saved), "reset reuses the old charPr");
}

#[test]
fn split_after_edit_keeps_metrics_and_font_size_changes_keep_the_percentage() {
    let product = Product::new();
    let bytes = document("Pretendard", &[("LEFT", vec![("가나다라".into(), PLAIN)])]);
    let saved = product.change(&bytes, |doc| {
        let FlowBlock::Paragraph(p) = &doc.sections[0].blocks[0] else { panic!() };
        let range = TextRange { paragraph_id: p.id.clone(), start: 0, end: 4 };
        vec![
            Operation::SetTextStyleRange { range: range.clone(), patch: StylePatch { letter_spacing: Some(12700), char_scale_x_milli: Some(800), ..Default::default() } },
            Operation::SetTextStyleRange { range, patch: StylePatch { font_size: Some(254000), ..Default::default() } },
            Operation::SplitParagraph { paragraph_id: p.id.clone(), offset: 2, new_paragraph_id: "tail".into() },
        ]
    }).unwrap();
    let reopened = product.open(&saved).unwrap();
    let blocks = &crate::body(&reopened).unwrap().sections[0].blocks;
    assert_eq!(blocks.len(), 2);
    for block in blocks {
        let FlowBlock::Paragraph(p) = block else { panic!() };
        assert_eq!(p.runs[0].style.letter_spacing, Some(25400));
        assert_eq!(p.runs[0].style.char_scale_x_milli, Some(800));
    }
}

#[test]
fn a_session_opened_before_uniform_scale_was_projected_still_saves_unchanged() {
    let product = Product::new();
    let bytes = document("Pretendard", &[("LEFT", vec![("가나다라".into(), Shape { ratio: [80; 7], size: [70; 7], offset: [-30; 7], ..PLAIN })])]);
    let mut old = product.open(&bytes).unwrap();
    let designllm_contracts::ArtifactBody::Flow(body) = &mut old.body else { panic!() };
    let FlowBlock::Paragraph(p) = &mut body.sections[0].blocks[0] else { panic!() };
    assert_eq!(p.runs[0].style.char_scale_x_milli.take(), Some(800));
    assert_eq!(p.runs[0].style.char_rel_size_percent.take(), Some(70));
    assert_eq!(p.runs[0].style.char_offset_percent.take(), Some(-30));
    let output = HwpxEngine.encode_native(&old, &product.ctx()).unwrap();
    assert_eq!(output.bytes.len(), bytes.len());
    assert!(output.bytes == bytes);
    let report = HwpxEngine.verify_saved(&old, &bytes, &product.ctx()).unwrap();
    assert!(report.diagnostics.iter().all(|d| !d.blocking), "{:?}", report.diagnostics);
}

#[test]
fn split_ranges_reuse_their_source_and_keep_unedited_character_properties() {
    let product = Product::new();
    let mixed = Shape { ratio: [90, 120, 110, 80, 70, 130, 140], offset: [10; 7], size: [150; 7], ..PLAIN };
    let bytes = document("Pretendard", &[("LEFT", vec![("가".into(), PLAIN), ("가가가가가가".into(), mixed)])]);
    let saved = product.change(&bytes, |doc| {
        let FlowBlock::Paragraph(p) = &doc.sections[0].blocks[0] else { panic!() };
        [2, 4].map(|start| Operation::SetTextStyleRange {
            range: TextRange { paragraph_id: p.id.clone(), start, end: start + 1 },
            patch: StylePatch { letter_spacing: Some(12700), char_scale_x_milli: Some(1200), ..Default::default() },
        }).into()
    }).unwrap();
    let loaded = crate::doc::load_bytes(&saved, product.ctx().assets).unwrap().1;
    let crate::section::PBlock::Para(p) = &loaded.sections[0].blocks[0] else { panic!() };
    assert_eq!(p.run_cps, [100, 101, 102, 101, 102, 101]);
    let shape = loaded.header.char_pr(102).unwrap();
    assert_eq!((shape.shape.ratio, shape.spacings), ([120; 7], [10; 7]));
    assert_eq!((shape.shape.size, shape.shape.offset), (mixed.size, mixed.offset));
    assert_eq!(loaded.header.char_pr(101).unwrap().shape.ratio, mixed.ratio);
}

#[test]
fn a_save_keeps_the_shape_and_an_edit_takes_it() {
    let shape = Shape { ratio: [50, 60, 70, 80, 90, 110, 120], spacing: [0; 7], size: [150, 150, 150, 140, 130, 120, 110], offset: [-20, -20, -20, 10, 20, 30, 40], ..PLAIN };
    let product = Product::new();
    let bytes = document("함초롬바탕", &[("LEFT", vec![("가가가가".to_string(), shape)])]);
    assert_eq!(product.change(&bytes, |_| Vec::new()).unwrap(), bytes);

    let id = |doc: &designllm_contracts::FlowDocument| match &doc.sections[0].blocks[0] { FlowBlock::Paragraph(p) => p.id.clone(), _ => panic!("a paragraph") };
    let edits = |doc: &designllm_contracts::FlowDocument| vec![
        Operation::ReplaceText { range: TextRange { paragraph_id: id(doc), start: 4, end: 4 }, text: "가가".into() },
        Operation::SetTextStyleRange { range: TextRange { paragraph_id: id(doc), start: 1, end: 3 }, patch: StylePatch { underline: Some(true), ..StylePatch::default() } },
    ];
    let artifact = product.open(&bytes).unwrap();
    let changed = HwpxEngine.prepare_change(&artifact, &edits(crate::body(&artifact).unwrap()), &product.ctx()).unwrap().artifact;
    let edited = laid(&product, &changed);
    let saved = product.change(&bytes, edits).unwrap();
    let edges = |laid: &Laid| {
        let pieces = laid.pieces(0);
        assert!(pieces.len() > 1 && pieces.iter().all(|piece| piece.size == 15.0 && piece.baseline == pieces[0].baseline), "{pieces:?}");
        pieces.iter().flat_map(|piece| piece.x.windows(2).map(|x| x[1] - x[0]).collect::<Vec<_>>()).collect::<Vec<f64>>()
    };
    let plain = lay(&document("함초롬바탕", &[("LEFT", vec![("가".to_string(), PLAIN)])])).pieces(0)[0].x.clone();
    let width = (plain[1] - plain[0]) * 0.75;
    for laid in [&edited, &lay(&saved)] {
        assert!(close(&edges(laid), &[width; 6]), "{width}: {:?}", laid.pieces(0));
    }
    let header = header_xml(&saved);
    let own = header.matches(r#"<hh:charPr "#).count();
    for (name, values) in [("ratio", shape.ratio), ("relSz", shape.size), ("offset", shape.offset)] {
        let xml = format!(r#"<hh:{name} hangul="{}" latin="{}" hanja="{}" japanese="{}" other="{}" symbol="{}" user="{}"/>"#, values[0], values[1], values[2], values[3], values[4], values[5], values[6]);
        assert!(own > 1 && header.matches(&xml).count() >= 2, "the shape of the file and that of the underlined text: {xml}");
    }
}

#[test]
fn relative_size_and_offset_preserve_mixed_slots_reuse_reset_and_verify_ink() {
    let product = Product::new();
    let mixed = Shape { ratio: [90, 120, 110, 80, 70, 130, 140], spacing: [-5, 1, 2, 3, 4, 5, 6], ..PLAIN };
    let bytes = document("Pretendard", &[("LEFT", vec![("가가나나다다라라".into(), mixed)])]);
    let original = product.open(&bytes).unwrap();
    let FlowBlock::Paragraph(p) = &crate::body(&original).unwrap().sections[0].blocks[0] else { panic!() };
    let set = |start, size, offset| Operation::SetTextStyleRange {
        range: TextRange { paragraph_id: p.id.clone(), start, end: start + 2 },
        patch: StylePatch { char_rel_size_percent: Some(size), char_offset_percent: Some(offset), ..Default::default() },
    };
    let ops = [set(2, 50, -20), set(6, 50, -20)];
    let changed = HwpxEngine.prepare_change(&original, &ops, &product.ctx()).unwrap().artifact;
    let saved = product.change(&bytes, |_| ops.into()).unwrap();
    let loaded = crate::doc::load_bytes(&saved, product.ctx().assets).unwrap().1;
    let crate::section::PBlock::Para(para) = &loaded.sections[0].blocks[0] else { panic!() };
    assert_eq!(para.run_cps, [100, 101, 100, 101]);
    let shape = loaded.header.char_pr(101).unwrap();
    assert_eq!((shape.shape.size, shape.shape.offset), ([50; 7], [-20; 7]));
    assert_eq!((shape.shape.ratio, shape.spacings), (mixed.ratio, mixed.spacing));
    let png = |a: &Artifact| {
        let ctx = product.ctx();
        let laid = laid(&product, a);
        let pieces = laid.pieces(0);
        assert!(close(&[pieces[1].size, pieces[1].baseline - pieces[0].baseline], &[5.0, -2.0]));
        ctx.renderer.encode(&laid.scene, "png", &Default::default(), ctx.assets).unwrap().bytes
    };
    assert!(png(&changed) == png(&product.open(&saved).unwrap()));
    for (from, to) in [(r#"user="50""#, r#"user="51""#), (r#"user="-20""#, r#"user="-21""#)] {
        let corrupt = replace_part(&saved, "Contents/header.xml", |xml| xml.replacen(from, to, 1));
        let report = HwpxEngine.verify_saved(&changed, &corrupt, &product.ctx()).unwrap();
        assert!(report.diagnostics.iter().any(|d| d.blocking && d.message.contains("relative size")));
    }
    let reset = product.change(&saved, |_| vec![set(2, 100, 0), set(6, 100, 0)]).unwrap();
    assert_eq!(header_xml(&reset), header_xml(&saved));
    let loaded = crate::doc::load_bytes(&reset, product.ctx().assets).unwrap().1;
    let crate::section::PBlock::Para(para) = &loaded.sections[0].blocks[0] else { panic!() };
    assert!(para.run_cps.iter().all(|id| *id == 100));
    for op in [set(2, 9, 0), set(2, 251, 0), set(2, 100, -101), set(2, 100, 101)] {
        assert!(HwpxEngine.prepare_change(&original, &[op], &product.ctx()).is_err());
    }
}

#[test]
fn reopened_metrics_follow_split_and_join_and_clear_with_direct_formatting() {
    let product = Product::new();
    let shape = Shape { size: [150; 7], offset: [-20; 7], ..PLAIN };
    let bytes = document("Pretendard", &[("LEFT", vec![("가".into(), PLAIN), ("나다라".into(), shape)])]);
    for offset in [1, 2, 4] {
        let split = product.change(&bytes, |doc| vec![Operation::SplitParagraph {
            paragraph_id: designllm_flow::tree::block_id(&doc.sections[0].blocks[0]).into(), offset, new_paragraph_id: "tail".into(),
        }]).unwrap();
        let loaded = crate::doc::load_bytes(&split, product.ctx().assets).unwrap().1;
        let crate::section::PBlock::Para(p) = &loaded.sections[0].blocks[1] else { panic!() };
        // Enter at the end leaves an empty paragraph whose first native run sets the caret shape.
        let cp = loaded.header.char_pr(p.base_char_pr).unwrap();
        assert_eq!((cp.shape.size, cp.shape.offset), ([150; 7], [-20; 7]));
        let joined = product.change(&split, |doc| {
            let id = |i: usize| designllm_flow::tree::block_id(&doc.sections[0].blocks[i]).to_owned();
            vec![Operation::MergeParagraphs { paragraph_id: id(0), next_id: id(1) }]
        }).unwrap();
        assert_eq!(lay(&joined).pieces(0).last().unwrap().size, 15.0);
    }
    let reset = product.change(&bytes, |doc| {
        let FlowBlock::Paragraph(p) = &doc.sections[0].blocks[0] else { panic!() };
        vec![Operation::SetParagraphStyle { paragraph_id: p.id.clone(), style: p.style_ref.clone().unwrap() }]
    }).unwrap();
    assert!(lay(&reset).pieces(0).iter().all(|piece| piece.size == 10.0));
}
