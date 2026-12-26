//! Floating tables and pictures: where Hangul 11 puts them and the lines around them, against this engine's layout
//! (docs/office/hangul-floating-objects-model.md), and what editing and saving keeps of them.
//!
//! `floating-cases.jsonl` holds the paragraphs of each case; the files are built here as `floating_objects.py` builds them, from the
//! same file that Hangul saved. The answers are what Hangul's PDF of those files shows.
use std::collections::BTreeMap;

use designllm_contracts::{ArtifactBody, EngineAdapter, FlowBlock, FlowDocument, Operation, Primitive, Rect, TextRange, EMU_PER_HWPUNIT};
use serde_json::{json, Value};

use crate::hangul_axes::{esc, Product};
use crate::HwpxEngine;

const CASES: &str = include_str!("../tests/oracle/floating-cases.jsonl");
const HANGUL: [&str; 2] = [include_str!("../../../../docs/office/hangul-floating-objects.jsonl"), include_str!("../tests/oracle/floating-objects-more.jsonl")];
const FILLS: [&str; 6] = ["#FF0000", "#00AA00", "#0000FF", "#FF00FF", "#00AAAA", "#AAAA00"];
/// What the PDF's grid moves (HWPUNIT): the left of a line and the side of a box. It writes a baseline up to 60 low, and one in a table
/// cell up to 95 low.
const LINE: i64 = 30;
const LOW: i64 = 60;
const CELL_LOW: i64 = 95;
const BOX: i64 = 20;

fn rows(text: &str) -> Vec<Value> {
    text.lines().filter(|l| !l.trim().is_empty()).map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn hangul() -> BTreeMap<String, Value> {
    HANGUL.iter().flat_map(|text| rows(text)).map(|row| (row["case"].as_str().unwrap().to_string(), row)).collect()
}

// ---------------------------------------------------------------------- the files

/// The numbers of the objects written so far.
#[derive(Default)]
struct Written {
    objects: u32,
    tables: usize,
}

fn field(o: &Value, name: &str, default: i64) -> i64 {
    o[name].as_i64().unwrap_or(default)
}

fn word<'a>(o: &'a Value, name: &str, default: &'a str) -> &'a str {
    o[name].as_str().unwrap_or(default)
}

fn placing(o: &Value) -> String {
    let margin = |i: usize| o["om"][i].as_i64().unwrap_or(0);
    format!(
        r#"<hp:pos treatAsChar="{}" affectLSpacing="0" flowWithText="{}" allowOverlap="{}" holdAnchorAndSO="0" vertRelTo="{}" horzRelTo="{}" vertAlign="{}" horzAlign="{}" vertOffset="{}" horzOffset="{}"/><hp:outMargin left="{}" right="{}" top="{}" bottom="{}"/>"#,
        field(o, "treat", 0), field(o, "fwt", 1), field(o, "ao", 0), word(o, "vrel", "PARA"), word(o, "hrel", "PARA"), word(o, "va", "TOP"), word(o, "ha", "LEFT"),
        field(o, "vo", 0), field(o, "ho", 0), margin(0), margin(1), margin(2), margin(3)
    )
}

fn object(o: &Value, written: &mut Written) -> String {
    written.objects += 1;
    let id = written.objects;
    let head = format!(
        r#"id="{}" zOrder="{id}" textWrap="{}" textFlow="{}" lock="0" dropcapstyle="None""#,
        100_000_000 + id, word(o, "wrap", "TOP_AND_BOTTOM"), word(o, "flow", "BOTH_SIDES")
    );
    if o["kind"] == "pic" {
        let (w, h) = (field(o, "w", 12000), field(o, "h", 8000));
        // Hangul opens a picture without its matrices but fails when it saves it.
        let matrix = |name: &str| format!(r#"<hc:{name} e1="1" e2="0" e3="0" e4="0" e5="1" e6="0"/>"#);
        let turned = format!(
            r#"<hp:rotationInfo angle="0" centerX="{}" centerY="{}" rotateimage="1"/><hp:renderingInfo>{}</hp:renderingInfo>"#,
            w / 2, h / 2, ["transMatrix", "scaMatrix", "rotMatrix"].map(matrix).concat()
        );
        return format!(
            r#"<hp:pic {head} numberingType="PICTURE" href="" groupLevel="0" instid="{id}" reverse="0"><hp:offset x="0" y="0"/><hp:orgSz width="{w}" height="{h}"/><hp:curSz width="0" height="0"/><hp:flip horizontal="0" vertical="0"/>{turned}<hp:imgRect><hc:pt0 x="0" y="0"/><hc:pt1 x="{w}" y="0"/><hc:pt2 x="{w}" y="{h}"/><hc:pt3 x="0" y="{h}"/></hp:imgRect><hp:imgClip left="0" right="32" top="0" bottom="32"/><hp:inMargin left="0" right="0" top="0" bottom="0"/><hp:imgDim dimwidth="32" dimheight="32"/><hc:img binaryItemIDRef="image1" bright="0" contrast="0" effect="REAL_PIC" alpha="0"/><hp:effects/><hp:sz width="{w}" widthRelTo="ABSOLUTE" height="{h}" heightRelTo="ABSOLUTE" protect="0"/>{}</hp:pic>"#,
            placing(o)
        );
    }
    let fill = 3 + written.tables;
    written.tables += 1;
    let (count, cols, width, pad) = (field(o, "rows", 2), field(o, "cols", 2), field(o, "w", 20000), field(o, "pad", 0));
    let height = |r: i64| o["heights"][r as usize].as_i64().unwrap_or(field(o, "rh", 5000));
    let mut body = String::new();
    for r in 0..count {
        body.push_str("<hp:tr>");
        for c in 0..cols {
            let label = format!("{} R{r}C{c}", word(o, "tag", "T"));
            let paras = match o["cells"][format!("{r},{c}")].as_array() {
                Some(paras) => paras.iter().map(|p| paragraph(p, 0, written)).collect(),
                None => paragraph(&json!([label]), 0, written),
            };
            let header = i32::from(r == 0 && (o["hdr"] == true || o["hdr"] == 1));
            body.push_str(&format!(
                r#"<hp:tc name="" header="{header}" hasMargin="0" protect="0" editable="0" dirty="0" borderFillIDRef="{fill}"><hp:subList id="" textDirection="HORIZONTAL" lineWrap="BREAK" vertAlign="{}" linkListIDRef="0" linkListNextIDRef="0" textWidth="0" textHeight="0" hasTextRef="0" hasNumRef="0">{paras}</hp:subList><hp:cellAddr colAddr="{c}" rowAddr="{r}"/><hp:cellSpan colSpan="1" rowSpan="1"/><hp:cellSz width="{}" height="{}"/><hp:cellMargin left="141" right="141" top="141" bottom="141"/></hp:tc>"#,
                word(o, "valign", "TOP"), width / cols, height(r)
            ));
        }
        body.push_str("</hp:tr>");
    }
    format!(
        r#"<hp:tbl {head} numberingType="NONE" pageBreak="{}" repeatHeader="{}" rowCnt="{count}" colCnt="{cols}" cellSpacing="0" borderFillIDRef="{fill}" noAdjust="0"><hp:sz width="{width}" widthRelTo="ABSOLUTE" height="{}" heightRelTo="ABSOLUTE" protect="0"/>{}<hp:inMargin left="{pad}" right="{pad}" top="{pad}" bottom="{pad}"/>{body}</hp:tbl>"#,
        word(o, "pb", "CELL"), field(o, "rep", 0), (0..count).map(height).sum::<i64>(), placing(o)
    )
}

fn paragraph(items: &Value, id: usize, written: &mut Written) -> String {
    let runs: String = items
        .as_array()
        .unwrap()
        .iter()
        .map(|item| match item.as_str() {
            Some(text) => format!(r#"<hp:run charPrIDRef="0"><hp:t>{}</hp:t></hp:run>"#, esc(text)),
            None => format!(r#"<hp:run charPrIDRef="0">{}</hp:run>"#, object(item, written)),
        })
        .collect();
    let runs = if runs.is_empty() { r#"<hp:run charPrIDRef="0"><hp:t></hp:t></hp:run>"#.to_string() } else { runs };
    format!(r#"<hp:p id="{id}" paraPrIDRef="0" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0">{runs}</hp:p>"#)
}

/// A picture of 2 × 2 blue pixels.
pub(crate) const PNG: &[u8] = b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x00\x02\x00\x00\x00\x02\x08\x02\x00\x00\x00\xfd\xd4\x9a\x73\x00\x00\x00\x12\x49\x44\x41\x54\x78\x9c\x63\x88\xea\x39\x11\xd5\x73\x82\x01\x42\x01\x00\x2d\x5e\x06\xb9\x5f\x30\x1c\xc7\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60\x82";

/// The file of a case.
fn file(case: &Value) -> Vec<u8> {
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/hangul-oracle/shape/base.hwpx");
    let mut pkg = designllm_package::Package::open(&std::fs::read(base).unwrap()).unwrap();
    let part = |pkg: &designllm_package::Package, name: &str| String::from_utf8(pkg.part(name).unwrap().to_vec()).unwrap();
    let mut written = Written::default();
    let body: String = case["paras"].as_array().unwrap().iter().enumerate().map(|(i, p)| paragraph(p, 1001 + i, &mut written)).collect();
    let section = part(&pkg, "Contents/section0.xml");
    let lead = section.find("</hp:p>").unwrap() + "</hp:p>".len();
    pkg.set_part("Contents/section0.xml", format!("{}{body}</hs:sec>", &section[..lead]).into_bytes()).unwrap();
    let side = |name: &str| format!(r##"<hh:{name} type="SOLID" width="0.12 mm" color="#000000"/>"##);
    let sides: String = ["leftBorder", "rightBorder", "topBorder", "bottomBorder"].map(side).concat();
    let fills: String = FILLS
        .iter()
        .enumerate()
        .map(|(k, color)| format!(r##"<hh:borderFill id="{}" threeD="0" shadow="0" centerLine="NONE" breakCellSeparateLine="0"><hh:slash type="NONE" Crooked="0" isCounter="0"/><hh:backSlash type="NONE" Crooked="0" isCounter="0"/>{sides}<hh:diagonal type="SOLID" width="0.1 mm" color="#000000"/><hc:fillBrush><hc:winBrush faceColor="{color}" hatchColor="#999999" alpha="0"/></hc:fillBrush></hh:borderFill>"##, k + 3))
        .collect();
    let mut header = part(&pkg, crate::package::HEADER).replacen("</hh:borderFills>", &format!("{fills}</hh:borderFills>"), 1).replacen(r#"<hh:borderFills itemCnt="2">"#, r#"<hh:borderFills itemCnt="8">"#, 1);
    if let Some(size) = case["size"].as_i64() {
        // Hangul keeps the line of the first paragraph as the file has it, 1000 high, so only the paragraphs of the case take the size.
        let (from, to) = (header.find(r#"<hh:charPr id="0""#).unwrap(), header.find("</hh:charProperties>").unwrap());
        let shape = &header[from..from + header[from..].find("</hh:charPr>").unwrap() + "</hh:charPr>".len()];
        let count = header.matches("<hh:charPr ").count();
        let sized = shape.replacen(r#"id="0" height="1000""#, &format!(r#"id="{count}" height="{size}""#), 1);
        header.insert_str(to, &sized);
        header = header.replacen(&format!(r#"<hh:charProperties itemCnt="{count}">"#), &format!(r#"<hh:charProperties itemCnt="{}">"#, count + 1), 1);
        let body = part(&pkg, "Contents/section0.xml");
        let body = format!("{}{}", &body[..lead], body[lead..].replace(r#"charPrIDRef="0""#, &format!(r#"charPrIDRef="{count}""#)));
        pkg.set_part("Contents/section0.xml", body.into_bytes()).unwrap();
    }
    pkg.set_part(crate::package::HEADER, header.into_bytes()).unwrap();
    let hpf = part(&pkg, "Contents/content.hpf").replacen("</opf:manifest>", r#"<opf:item id="image1" href="BinData/image1.png" media-type="image/png" isEmbeded="1"/></opf:manifest>"#, 1);
    pkg.set_part("Contents/content.hpf", hpf.into_bytes()).unwrap();
    pkg.set_part("BinData/image1.png", PNG.to_vec()).unwrap();
    pkg.encode().unwrap()
}

// ---------------------------------------------------------------------- the layout

pub(crate) fn hu(emu: i64) -> i64 {
    (emu as f64 / EMU_PER_HWPUNIT as f64).round() as i64
}

fn grown(old: Option<Rect>, new: Rect) -> Rect {
    old.map_or(new, |old| {
        let (x, y) = (old.x.min(new.x), old.y.min(new.y));
        Rect { x, y, width: (old.x + old.width).max(new.x + new.width) - x, height: (old.y + old.height).max(new.y + new.height) - y }
    })
}

/// A page: its lines (text, left, baseline), the box of the cells of each table by colour, and the pictures.
#[derive(Default)]
struct Page {
    lines: Vec<(String, i64, i64)>,
    fills: BTreeMap<String, [i64; 4]>,
    pictures: Vec<[i64; 4]>,
}

fn drawn(product: &Product, bytes: &[u8]) -> Vec<Page> {
    let artifact = product.open(bytes).unwrap();
    let scene = HwpxEngine.layout(&artifact, &product.ctx()).unwrap();
    let edges = |r: Rect| [hu(r.x), hu(r.y), hu(r.x + r.width), hu(r.y + r.height)];
    scene
        .pages
        .iter()
        .map(|page| {
            let mut out = Page::default();
            let mut fills: BTreeMap<String, Rect> = BTreeMap::new();
            for primitive in &page.primitives {
                match primitive {
                    Primitive::Text { origin, text, .. } if !text.trim().is_empty() && origin.y < page.size.height => out.lines.push((text.trim().to_string(), hu(origin.x), hu(origin.y))),
                    Primitive::Shape { bounds, style, .. } => {
                        if let Some(color) = FILLS.iter().find(|c| style.fill.eq_ignore_ascii_case(c)) {
                            let old = fills.get(*color).copied();
                            fills.insert(color.to_string(), grown(old, *bounds));
                        }
                    }
                    Primitive::Image { bounds, .. } => out.pictures.push(edges(*bounds)),
                    _ => {}
                }
            }
            out.fills = fills.into_iter().map(|(color, rect)| (color, edges(rect))).collect();
            out
        })
        .collect()
}

fn measured(row: &Value) -> Vec<Page> {
    let n = |v: &Value| v.as_i64().unwrap();
    let edges = |v: &Value| ["x0", "y0", "x1", "y1"].map(|k| n(&v[k]));
    row["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|page| Page {
            lines: page["lines"].as_array().unwrap().iter().filter(|l| l["t"] != "").map(|l| (l["t"].as_str().unwrap().to_string(), n(&l["x0"]), n(&l["base"]))).collect(),
            fills: page["fills"].as_object().unwrap().iter().map(|(color, v)| (color.clone(), edges(v))).collect(),
            pictures: page["pics"].as_array().unwrap().iter().map(edges).collect(),
        })
        .collect()
}

fn far(a: &[i64; 4], b: &[i64; 4]) -> bool {
    a.iter().zip(b).any(|(a, b)| (a - b).abs() > BOX)
}

/// The PDF writes the labels of the narrow cells of a row as one line, `N R0C0 N R0C1`.
fn joined(lines: &[(String, i64, i64)]) -> Vec<(String, i64, i64)> {
    let mut out: Vec<(String, i64, i64)> = Vec::new();
    for line in lines {
        match out.last_mut() {
            Some(last) if last.2 == line.2 && last.0.starts_with("N R") && line.0.starts_with("N R") => last.0 = format!("{} {}", last.0, line.0),
            _ => out.push(line.clone()),
        }
    }
    out
}

/// The first differences of a case, page by page.
fn differences(ours: &[Page], theirs: &[Page]) -> Vec<String> {
    let mut out = Vec::new();
    if ours.len() != theirs.len() {
        out.push(format!("{} pages, Hangul {}", ours.len(), theirs.len()));
    }
    for (number, (a, b)) in ours.iter().zip(theirs).enumerate() {
        let number = number + 1;
        for color in FILLS {
            match (a.fills.get(color), b.fills.get(color)) {
                (Some(x), Some(y)) if far(x, y) => out.push(format!("p{number} table {color} {x:?}, Hangul {y:?}")),
                (Some(_), None) | (None, Some(_)) => out.push(format!("p{number} table {color} {:?}, Hangul {:?}", a.fills.get(color), b.fills.get(color))),
                _ => {}
            }
        }
        let sorted = |mut list: Vec<[i64; 4]>| {
            list.sort_by_key(|r| (r[1], r[0]));
            list
        };
        let (x, y) = (sorted(a.pictures.clone()), sorted(b.pictures.clone()));
        if x.len() != y.len() || x.iter().zip(&y).any(|(x, y)| far(x, y)) {
            out.push(format!("p{number} pictures {x:?}, Hangul {y:?}"));
        }
        // The marked lines by their text; the running text breaks elsewhere with other fonts, so its lines are compared by place.
        let marked = |line: &&(String, i64, i64)| line.0.is_ascii();
        let theirs = joined(&b.lines);
        let mut rest: Vec<_> = theirs.iter().filter(marked).collect();
        for line in joined(&a.lines).iter().filter(marked) {
            match rest.iter().position(|other| other.0 == line.0) {
                Some(at) => {
                    let other = rest.remove(at);
                    let cell = line.0.contains(" R") || line.0.starts_with(['C', 'D']) || line.0.starts_with("AFT");
                    if !(-LINE..=if cell { CELL_LOW } else { LOW }).contains(&(other.2 - line.2)) || (other.1 - line.1).abs() > LINE {
                        out.push(format!("p{number} {:?} at {},{}, Hangul {},{}", line.0, line.1, line.2, other.1, other.2));
                    }
                }
                None => out.push(format!("p{number} {:?} is not there in Hangul", line.0)),
            }
        }
        out.extend(rest.iter().map(|line| format!("p{number} {:?} is missing", line.0)));
        // The PDF cuts a line in pieces at wide gaps: each part of a line is where a piece starts, and no piece has a baseline of its own.
        let running = |lines: &[(String, i64, i64)]| -> Vec<(i64, i64)> { lines.iter().filter(|line| !marked(line)).map(|line| (line.2, line.1)).collect() };
        let low = |ours: i64, theirs: i64| (-LINE..=CELL_LOW).contains(&(theirs - ours));
        let (x, y) = (running(&a.lines), running(&b.lines));
        if let Some(line) = x.iter().find(|x| !y.iter().any(|y| low(x.0, y.0) && (x.1 - y.1).abs() <= LINE)) {
            out.push(format!("p{number} text at {line:?} is not there in Hangul"));
        }
        if let Some(line) = y.iter().find(|y| !x.iter().any(|x| low(x.0, y.0))) {
            out.push(format!("p{number} text at {line:?} is missing"));
        }
    }
    out
}

/// Whether a case has the running text, whose lines break elsewhere with other fonts than Hangul's.
pub(crate) fn runs_text(case: &Value) -> bool {
    case.to_string().contains("가나다라마바사")
}

/// Every case but those with running text. With `DLT_HANGUL_SYSTEM_FONTS=1` on a computer with Hangul's fonts, those too.
#[test]
fn floating_objects_stand_where_hangul_puts_them() {
    let hangul = hangul();
    let fonts = std::env::var_os("DLT_HANGUL_SYSTEM_FONTS").is_some();
    let cases: Vec<Value> = rows(CASES).into_iter().filter(|case| fonts || !runs_text(case)).collect();
    let only = std::env::var("DLT_FLOAT_CASE").ok();
    let cases: Vec<&Value> = cases.iter().filter(|case| only.as_deref().is_none_or(|only| case["id"].as_str().unwrap().starts_with(only))).collect();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    let found: BTreeMap<String, Vec<String>> = std::thread::scope(|scope| {
        let hangul = &hangul;
        let work: Vec<_> = (0..threads)
            .map(|k| {
                let mine: Vec<&Value> = cases.iter().copied().skip(k).step_by(threads).collect();
                scope.spawn(move || {
                    let product = Product::new();
                    mine.into_iter()
                        .map(|case| {
                            let id = case["id"].as_str().unwrap().to_string();
                            let found = differences(&drawn(&product, &file(case)), &measured(&hangul[&id]));
                            (id, found)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        work.into_iter().flat_map(|work| work.join().unwrap()).filter(|(_, found)| !found.is_empty()).collect()
    });
    let report: String = found.iter().map(|(id, found)| format!("{id}: {}\n", found.iter().take(3).cloned().collect::<Vec<_>>().join("; "))).collect();
    assert!(found.is_empty(), "{} of {} cases differ:\n{report}", found.len(), cases.len());
}

// ---------------------------------------------------------------------- editing and saving

/// The paragraphs of a saved file as Hangul reads them, each with its floating objects at their place in the text: the kind, the
/// vertical offset and the cells.
fn saved_paragraphs(bytes: &[u8]) -> Vec<String> {
    let package = designllm_package::Package::open(bytes).unwrap();
    let source = String::from_utf8(package.part("Contents/section0.xml").unwrap().to_vec()).unwrap();
    let doc = roxmltree::Document::parse(&source).unwrap();
    // The first paragraph holds the page setup.
    paragraphs_in(doc.root_element()).split_off(1)
}

fn paragraphs_in(parent: roxmltree::Node<'_, '_>) -> Vec<String> {
    let named = |n: roxmltree::Node<'_, '_>, name: &str| n.tag_name().name() == name;
    let mut out = Vec::new();
    for p in parent.children().filter(|n| named(*n, "p")) {
        let mut text = String::new();
        for item in p.children().filter(|n| named(*n, "run")).flat_map(|run| run.children()) {
            match item.tag_name().name() {
                "t" => text.push_str(item.text().unwrap_or("")),
                kind @ ("tbl" | "pic") => {
                    let pos = item.children().find(|n| named(*n, "pos")).unwrap();
                    assert_eq!(pos.attribute("treatAsChar"), Some("0"));
                    let cells: Vec<String> = item.descendants().filter(|n| named(*n, "subList")).map(|cell| paragraphs_in(cell).join("/")).collect();
                    text.push_str(&format!("{{{kind} {}: {}}}", pos.attribute("vertOffset").unwrap(), cells.join(", ")));
                }
                _ => {}
            }
        }
        out.push(text);
    }
    out
}

/// A paragraph with text around a floating table and one with a picture.
fn mixed() -> Vec<u8> {
    file(&json!({"paras": [
        ["BEFORE"],
        ["앞 글", {"kind": "tbl", "tag": "T", "cols": 1, "vo": 3000}, " 뒤 글"],
        ["AFTER"],
        [{"kind": "pic", "vo": 500}, "그림 글"],
        ["END"],
    ]}))
}

const TABLE: &str = "{tbl 3000: T R0C0, T R1C0}";

fn text_of(p: &designllm_contracts::Paragraph) -> String {
    p.runs.iter().map(|r| r.text.as_str()).collect()
}

/// The id of the paragraph with this text, in the body or in a cell.
fn id_of(doc: &FlowDocument, text: &str) -> String {
    let mut found = None;
    designllm_flow::tree::for_each_paragraph(doc, |p| {
        if text_of(p) == text {
            found = Some(p.id.clone());
        }
    });
    found.unwrap_or_else(|| panic!("no paragraph {text:?}"))
}

/// The top blocks: a paragraph's text, or the kind of an object.
fn blocks(doc: &FlowDocument) -> Vec<String> {
    let kind = |b: &FlowBlock| match b {
        FlowBlock::Paragraph(p) => text_of(p),
        FlowBlock::Table(_) => "<table>".into(),
        FlowBlock::Image(_) => "<picture>".into(),
        FlowBlock::Opaque { .. } => "<opaque>".into(),
    };
    doc.sections.iter().flat_map(|s| &s.blocks).map(kind).skip(1).collect()
}

fn object_id(doc: &FlowDocument, table: bool) -> String {
    doc.sections.iter().flat_map(|s| &s.blocks).find_map(|b| match b {
        FlowBlock::Table(t) if table => Some(t.id.clone()),
        FlowBlock::Image(n) if !table => Some(n.id.clone()),
        _ => None,
    }).unwrap()
}

pub(crate) type Change<'a> = &'a dyn Fn(&FlowDocument) -> Operation;

/// Makes the changes one after another, saves, and gives the blocks of the open document and the paragraphs of the file. The file
/// opened again has the same blocks.
fn changed(product: &Product, source: &[u8], changes: &[Change<'_>]) -> (Vec<String>, Vec<String>) {
    let mut artifact = product.open(source).unwrap();
    for change in changes {
        let operation = change(crate::body(&artifact).unwrap());
        artifact = HwpxEngine.prepare_change(&artifact, &[operation], &product.ctx()).unwrap().artifact;
    }
    let saved = HwpxEngine.encode_native(&artifact, &product.ctx()).unwrap().bytes;
    let report = HwpxEngine.verify_saved(&artifact, &saved, &product.ctx()).unwrap();
    let blocking: Vec<_> = report.diagnostics.iter().filter(|d| d.blocking).map(|d| &d.message).collect();
    assert!(blocking.is_empty(), "{blocking:?}");
    let ours = blocks(crate::body(&artifact).unwrap());
    let again = product.open(&saved).unwrap();
    assert_eq!(ours, blocks(crate::body(&again).unwrap()), "the blocks of the saved file");
    // The open document draws the objects where the saved file has them.
    let places = |artifact: &designllm_contracts::Artifact| -> Vec<Vec<[i64; 4]>> {
        let scene = HwpxEngine.layout(artifact, &product.ctx()).unwrap();
        let edge = |p: &Primitive| match p {
            Primitive::Image { bounds, .. } => Some([hu(bounds.x), hu(bounds.y), hu(bounds.width), hu(bounds.height)]),
            Primitive::Shape { bounds, style, .. } if FILLS.iter().any(|f| style.fill.eq_ignore_ascii_case(f)) => Some([hu(bounds.x), hu(bounds.y), hu(bounds.width), hu(bounds.height)]),
            _ => None,
        };
        scene.pages.iter().map(|page| page.primitives.iter().filter_map(edge).collect()).collect()
    };
    let (open, reopened) = (places(&artifact), places(&again));
    assert!(open.iter().any(|page| page.len() >= 3), "the table cells and the picture are drawn: {open:?}");
    assert_eq!(open, reopened, "the objects of the saved file");
    (ours, saved_paragraphs(&saved))
}

pub(crate) fn typed(text: &str, start: u32, end: u32, new: &str) -> impl Fn(&FlowDocument) -> Operation {
    let (text, new) = (text.to_string(), new.to_string());
    move |doc| Operation::ReplaceText { range: TextRange { paragraph_id: id_of(doc, &text), start, end }, text: new.clone() }
}

pub(crate) fn enter(text: &str, offset: u32) -> impl Fn(&FlowDocument) -> Operation {
    let text = text.to_string();
    move |doc| Operation::SplitParagraph { paragraph_id: id_of(doc, &text), offset, new_paragraph_id: "new".into() }
}

pub(crate) fn join(first: &str, second: &str) -> impl Fn(&FlowDocument) -> Operation {
    let (first, second) = (first.to_string(), second.to_string());
    move |doc| Operation::MergeParagraphs { paragraph_id: id_of(doc, &first), next_id: id_of(doc, &second) }
}

#[test]
fn a_floating_object_is_a_block_after_the_paragraph_that_holds_it() {
    let product = Product::new();
    let source = mixed();
    let artifact = product.open(&source).unwrap();
    assert_eq!(blocks(crate::body(&artifact).unwrap()), ["BEFORE", "앞 글 뒤 글", "<table>", "AFTER", "그림 글", "<picture>", "END"]);
    assert_eq!(saved_paragraphs(&source), ["BEFORE", &format!("앞 글{TABLE} 뒤 글"), "AFTER", "{pic 500: }그림 글", "END"]);
    // Where the objects stand is told for the keys around them, and follows the text.
    let floats = |artifact: &designllm_contracts::Artifact| artifact.native.as_ref().unwrap().preserved[designllm_contracts::HWPX_FLOATS_KEY].clone();
    let doc = crate::body(&artifact).unwrap();
    let (table, picture) = (object_id(doc, true), object_id(doc, false));
    let (host, other) = (id_of(doc, "앞 글 뒤 글"), id_of(doc, "그림 글"));
    assert_eq!(floats(&artifact), json!({ &table: [host, 3], &picture: [other, 0] }));
    let split = HwpxEngine.prepare_change(&artifact, &[enter("앞 글 뒤 글", 1)(doc)], &product.ctx()).unwrap().artifact;
    assert_eq!(floats(&split), json!({ &table: ["new", 2], &picture: [other, 0] }));
    let lost: Vec<_> = artifact.diagnostics.iter().filter(|d| d.message.contains("tbl") || d.message.contains("pic")).map(|d| &d.message).collect();
    assert!(lost.is_empty(), "{lost:?}");
}

#[test]
fn an_edited_floating_table_keeps_its_place() {
    let product = Product::new();
    let source = mixed();
    let (_, saved) = changed(&product, &source, &[&typed("T R0C0", 0, 6, "고친 칸")]);
    assert_eq!(saved[1], "앞 글{tbl 3000: 고친 칸, T R1C0} 뒤 글");
    let (_, saved) = changed(&product, &source, &[&typed("앞 글 뒤 글", 0, 1, "바로 앞의"), &typed("T R1C0", 6, 6, " 끝")]);
    assert_eq!(saved[1], "바로 앞의 글{tbl 3000: T R0C0, T R1C0 끝} 뒤 글");
    let (_, saved) = changed(&product, &source, &[&|doc| Operation::EditOfficeObject {
        object_id: object_id(doc, true),
        edit: designllm_contracts::OfficeEdit::InsertRows { row: 1, count: 1, above: false },
    }]);
    assert_eq!(saved[1], "앞 글{tbl 3000: T R0C0, , T R1C0} 뒤 글");
    let wide = file(&json!({"paras": [["BEFORE"], ["앞 글", {"kind": "tbl", "tag": "T", "cols": 2, "vo": 3000}, " 뒤 글"], ["AFTER"]]}));
    let (_, saved) = changed(&product, &wide, &[&|doc| Operation::EditOfficeObject {
        object_id: object_id(doc, true),
        edit: designllm_contracts::OfficeEdit::Merge { row: 0, column: 0, row_span: 1, column_span: 2 },
    }]);
    assert_eq!(saved[1], "앞 글{tbl 3000: T R0C0/T R0C1, T R1C0, T R1C1} 뒤 글");
}

/// A table with text beside it on the line is an inline object of its paragraph, not a table that can be edited.
#[test]
fn a_table_inside_a_line_of_text_is_preserved_only() {
    let product = Product::new();
    let source = mixed();
    let mut package = zip::ZipArchive::new(std::io::Cursor::new(&source)).unwrap();
    let mut inline = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for i in 0..package.len() {
        let mut entry = package.by_index(i).unwrap();
        let name = entry.name().unwrap().into_owned();
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut entry, &mut bytes).unwrap();
        if name.ends_with("section0.xml") {
            bytes = String::from_utf8(bytes).unwrap().replace("treatAsChar=\"0\"", "treatAsChar=\"1\"").into_bytes();
        }
        inline.start_file(name.as_str(), zip::write::SimpleFileOptions::default().compression_method(entry.compression())).unwrap();
        std::io::Write::write_all(&mut inline, &bytes).unwrap();
    }
    let artifact = product.open(&inline.finish().unwrap().into_inner()).unwrap();
    let doc = crate::body(&artifact).unwrap();
    assert!(doc.sections.iter().flat_map(|s| &s.blocks).all(|b| !matches!(b, FlowBlock::Table(_))), "{:?}", blocks(doc));
    let held = doc.sections.iter().flat_map(|s| &s.blocks).any(|b| matches!(b, FlowBlock::Paragraph(p) if text_of(p).contains("앞 글") && p.runs.iter().any(|r| r.protected)));
    assert!(held, "the table is a protected object of its paragraph");
}

#[test]
fn a_floating_object_follows_its_text_to_another_paragraph() {
    let product = Product::new();
    let source = mixed();
    // Enter before the table takes it along, also with an edited cell; after it, the table stays.
    let (ours, saved) = changed(&product, &source, &[&typed("T R0C0", 0, 6, "고친 칸"), &enter("앞 글 뒤 글", 1)]);
    assert_eq!(ours[..4], ["BEFORE", "앞", " 글 뒤 글", "<table>"]);
    assert_eq!(saved[1..3], ["앞", " 글{tbl 3000: 고친 칸, T R1C0} 뒤 글"]);
    let (_, saved) = changed(&product, &source, &[&enter("앞 글 뒤 글", 1), &typed("T R0C0", 0, 6, "고친 칸")]);
    assert_eq!(saved[1..3], ["앞", " 글{tbl 3000: 고친 칸, T R1C0} 뒤 글"]);
    let (ours, saved) = changed(&product, &source, &[&enter("앞 글 뒤 글", 5)]);
    assert_eq!(ours[..5], ["BEFORE", "앞 글 뒤", "<table>", " 글", "AFTER"]);
    assert_eq!(saved[1..3], [format!("앞 글{TABLE} 뒤"), " 글".into()]);
    // Joined again, the paragraph is the file's.
    let (_, saved) = changed(&product, &source, &[&enter("앞 글 뒤 글", 1), &join("앞", " 글 뒤 글")]);
    assert_eq!(saved, saved_paragraphs(&source));
    // Joins across the objects: the paragraph before the one with the picture, and the one after it.
    let (ours, saved) = changed(&product, &source, &[&join("앞 글 뒤 글", "AFTER"), &join("그림 글", "END")]);
    assert_eq!(ours, ["BEFORE", "앞 글 뒤 글AFTER", "<table>", "그림 글END", "<picture>"]);
    assert_eq!(saved, ["BEFORE", &format!("앞 글{TABLE} 뒤 글AFTER"), "{pic 500: }그림 글END"]);
}

#[test]
fn a_floating_object_stays_with_its_paragraph() {
    let product = Product::new();
    let source = mixed();
    // Nothing comes between the paragraph and its object: a paragraph put there goes after the object.
    let insert = |doc: &FlowDocument| {
        let section = &doc.sections[0];
        let Some(FlowBlock::Paragraph(like)) = section.blocks.first() else { unreachable!() };
        let mut new = like.clone();
        new.id = "new".into();
        new.runs = vec![designllm_contracts::TextRun { id: "new-run".into(), text: "사이".into(), style: Default::default(), protected: false }];
        Operation::InsertFlowBlock { section_id: section.id.clone(), index: 3, block: FlowBlock::Paragraph(new) }
    };
    let (ours, saved) = changed(&product, &source, &[&insert]);
    assert_eq!(ours[..5], ["BEFORE", "앞 글 뒤 글", "<table>", "사이", "AFTER"]);
    assert_eq!(saved[1..4], [format!("앞 글{TABLE} 뒤 글"), "사이".into(), "AFTER".into()]);
}

pub(crate) fn removed(id: impl Fn(&FlowDocument) -> String) -> impl Fn(&FlowDocument) -> Operation {
    move |doc| Operation::RemoveNode { node_id: id(doc) }
}

type Changes<'a> = &'a dyn Fn(&FlowDocument) -> Vec<Operation>;

/// Makes `changes` one after another and saves; the save is verified and reads back with the same blocks. Gives the blocks and the
/// file. `DLT_FLOAT_DUMP` names a folder that gets the file as `name`, to open it in Hangul.
fn edited(product: &Product, name: &str, source: &[u8], changes: &[Changes<'_>]) -> (Vec<String>, Vec<u8>) {
    let mut artifact = product.open(source).unwrap();
    for change in changes {
        let operations = change(crate::body(&artifact).unwrap());
        artifact = HwpxEngine.prepare_change(&artifact, &operations, &product.ctx()).unwrap_or_else(|e| panic!("{name}: {e:?}")).artifact;
    }
    let saved = HwpxEngine.encode_native(&artifact, &product.ctx()).unwrap_or_else(|e| panic!("{name}: {e:?}")).bytes;
    let report = HwpxEngine.verify_saved(&artifact, &saved, &product.ctx()).unwrap();
    let blocking: Vec<_> = report.diagnostics.iter().filter(|d| d.blocking).map(|d| &d.message).collect();
    assert!(blocking.is_empty(), "{name}: {blocking:?}");
    let ours = blocks(crate::body(&artifact).unwrap());
    let again = product.open(&saved).unwrap();
    assert_eq!(ours, blocks(crate::body(&again).unwrap()), "{name}: the blocks of the saved file");
    // The text of each page, whose runs a join can put together, and the boxes on it.
    let drawn = |artifact| {
        let pages = HwpxEngine.layout(artifact, &product.ctx()).unwrap().pages;
        let on_page = |page: &designllm_contracts::RenderPage| {
            page.primitives.iter().fold((String::new(), Vec::new()), |(mut text, mut boxes), primitive| {
                match primitive {
                    Primitive::Text { text: run, .. } => text.push_str(run),
                    Primitive::Shape { bounds, .. } | Primitive::Image { bounds, .. } => boxes.push([bounds.x, bounds.y, bounds.width, bounds.height]),
                    _ => {}
                }
                (text, boxes)
            })
        };
        pages.iter().map(on_page).collect::<Vec<_>>()
    };
    assert_eq!(drawn(&artifact), drawn(&again), "{name}: what the saved file draws");
    if let Ok(dir) = std::env::var("DLT_FLOAT_DUMP") {
        std::fs::write(std::path::Path::new(&dir).join(format!("{name}.hwpx")), &saved).unwrap();
    }
    (ours, saved)
}

fn section_of(bytes: &[u8]) -> String {
    let package = designllm_package::Package::open(bytes).unwrap();
    String::from_utf8(package.part("Contents/section0.xml").unwrap().to_vec()).unwrap()
}

/// `source` without its element that starts with `start` and ends with `end`.
fn without(source: &str, start: &str, end: &str) -> String {
    let from = source.find(start).unwrap();
    let to = from + source[from..].find(end).unwrap() + end.len();
    format!("{}{}", &source[..from], &source[to..])
}

/// A floating object goes on its own (record 488): its element leaves the paragraph, and every other byte of the section stays. The
/// file has no line caches after its first paragraph.
#[test]
fn a_floating_object_is_removed_from_its_paragraph() {
    let product = Product::new();
    let source = mixed();
    let xml = section_of(&source);
    let (ours, saved) = edited(&product, "remove_table", &source, &[&|doc| vec![removed(|doc| object_id(doc, true))(doc)]]);
    assert_eq!(ours, ["BEFORE", "앞 글 뒤 글", "AFTER", "그림 글", "<picture>", "END"]);
    assert_eq!(section_of(&saved), without(&xml, "<hp:tbl ", "</hp:tbl>"));
    let (ours, saved) = edited(&product, "remove_picture", &source, &[&|doc| vec![removed(|doc| object_id(doc, false))(doc)]]);
    assert_eq!(ours, ["BEFORE", "앞 글 뒤 글", "<table>", "AFTER", "그림 글", "END"]);
    assert_eq!(section_of(&saved), without(&xml, "<hp:pic ", "</hp:pic>"));
    // Both, one after another, with an edit of the text around the table between them.
    let (ours, saved) = edited(&product, "remove_both", &source, &[
        &|doc| vec![removed(|doc| object_id(doc, true))(doc)],
        &|doc| vec![typed("앞 글 뒤 글", 2, 3, "새 글")(doc)],
        &|doc| vec![removed(|doc| object_id(doc, false))(doc)],
    ]);
    assert_eq!(ours, ["BEFORE", "앞 새 글 뒤 글", "AFTER", "그림 글", "END"]);
    assert_eq!(saved_paragraphs(&saved), ours);
}

/// The other objects of the paragraph stay with their edits, also when the file gave them all one `id`, so that their anchors move up.
#[test]
fn the_objects_beside_a_removed_one_stay() {
    let product = Product::new();
    let source = file(&json!({"paras": [["앞", {"kind": "tbl", "tag": "A", "vo": 1}, "중", {"kind": "tbl", "tag": "B", "vo": 2}, {"kind": "tbl", "tag": "C", "treat": 1}, "뒤"]]}));
    let xml = section_of(&source);
    let one_id = ["100000001", "100000002", "100000003"].iter().fold(xml.clone(), |xml, id| xml.replacen(&format!("<hp:tbl id=\"{id}\""), "<hp:tbl id=\"0\"", 1));
    assert_eq!(one_id.matches("<hp:tbl id=\"0\"").count(), 3);
    let mut package = designllm_package::Package::open(&source).unwrap();
    package.set_part("Contents/section0.xml", one_id.into_bytes()).unwrap();
    for (name, bytes) in [("remove_beside", source), ("remove_beside_one_id", package.encode().unwrap())] {
        let (_, saved) = edited(&product, name, &bytes, &[&|doc| vec![removed(|doc| object_id(doc, true))(doc)]]);
        assert_eq!(section_of(&saved), without(&section_of(&bytes), "<hp:tbl ", "</hp:tbl>"), "{name}");
        // With a row more and another text in the table that stays.
        let (_, saved) = edited(&product, name, &bytes, &[
            &|doc| vec![removed(|doc| object_id(doc, true))(doc)],
            &|doc| vec![
                typed("B R0C0", 0, 6, "고친 칸")(doc),
                Operation::EditOfficeObject { object_id: object_id(doc, true), edit: designllm_contracts::OfficeEdit::InsertRows { row: 1, count: 1, above: false } },
            ],
        ]);
        let xml = section_of(&saved);
        assert!(!xml.contains("A R0C0") && xml.contains("고친 칸") && xml.contains("C R1C1"), "{name}: {xml}");
        assert_eq!(xml.matches("<hp:tr>").count(), 5, "{name}");
    }
}

/// An object in a table cell goes, and so does what stands in the cells of a removed table.
#[test]
fn a_floating_object_in_a_cell_is_removed() {
    let product = Product::new();
    let inner = json!({"kind": "tbl", "tag": "I", "cols": 1, "vo": 2});
    for treat in [0, 1] {
        let outer = json!({"kind": "tbl", "tag": "O", "treat": treat, "cells": {"0,0": [["안", inner, "쪽"]]}});
        // A table as a character is a block when it stands alone in its paragraph.
        let source = file(&if treat == 0 { json!({"paras": [["글", outer, "끝"], ["다음"]]}) } else { json!({"paras": [[outer], ["다음"]]}) });
        let within = |doc: &FlowDocument| {
            let mut found = Vec::new();
            crate::ops::visit_blocks(&doc.sections[0].blocks, &mut |b| if let FlowBlock::Table(t) = b { found.push(t.id.clone()) });
            found.pop().unwrap()
        };
        let (_, saved) = edited(&product, "remove_in_cell", &source, &[&|doc| vec![removed(within)(doc)]]);
        let xml = section_of(&saved);
        assert!(!xml.contains("I R0C0") && xml.contains("O R1C1"));
        assert_eq!(xml.matches("<hp:tbl ").count(), 1);
        if treat == 0 {
            let (ours, saved) = edited(&product, "remove_outer", &source, &[&|doc| vec![removed(|doc| object_id(doc, true))(doc)]]);
            assert_eq!(ours, ["글끝", "다음"]);
            assert_eq!(saved_paragraphs(&saved), ours);
        }
    }
}

/// A selection over the anchor: its delete takes the object out and then the text, as Hangul's does (`floating_edits.py`). A paragraph
/// goes with the object it holds.
#[test]
fn a_deleted_selection_or_paragraph_takes_its_floating_object() {
    let product = Product::new();
    let source = mixed();
    let table = |doc: &FlowDocument| Operation::RemoveNode { node_id: object_id(doc, true) };
    let (ours, saved) = edited(&product, "select_paragraph", &source, &[&|doc| vec![table(doc), typed("앞 글 뒤 글", 0, 7, "")(doc)]]);
    assert_eq!(ours[..3], ["BEFORE", "", "AFTER"]);
    assert_eq!(saved_paragraphs(&saved)[..3], ours[..3]);
    let across = |doc: &FlowDocument| {
        vec![typed("AFTER", 0, 1, "")(doc), table(doc), typed("앞 글 뒤 글", 1, 7, "")(doc), join("앞 글 뒤 글", "AFTER")(doc)]
    };
    let (ours, saved) = edited(&product, "select_across", &source, &[&across]);
    assert_eq!(ours, ["BEFORE", "앞FTER", "그림 글", "<picture>", "END"]);
    assert_eq!(saved_paragraphs(&saved)[..2], ours[..2]);
    let (ours, saved) = edited(&product, "remove_paragraph", &source, &[&|doc| vec![removed(|doc| id_of(doc, "앞 글 뒤 글"))(doc)]]);
    assert_eq!(ours, ["BEFORE", "AFTER", "그림 글", "<picture>", "END"]);
    assert!(!section_of(&saved).contains("<hp:tbl "));
    // The object went with its text to a new paragraph, and goes from there or with it.
    let (ours, _) = edited(&product, "remove_moved", &source, &[&|doc| vec![enter("앞 글 뒤 글", 1)(doc)], &|doc| vec![table(doc)]]);
    assert_eq!(ours[..4], ["BEFORE", "앞", " 글 뒤 글", "AFTER"]);
    let (ours, saved) = edited(&product, "remove_moved_paragraph", &source, &[&|doc| vec![enter("앞 글 뒤 글", 1)(doc)], &|doc| vec![removed(|_| "new".into())(doc)]]);
    assert_eq!(ours[..3], ["BEFORE", "앞", "AFTER"]);
    assert!(!section_of(&saved).contains("<hp:tbl "));
}

/// What a paragraph holds and the model does not show is not lost with it, and a cell keeps a paragraph.
#[test]
fn a_paragraph_with_other_hidden_content_is_not_removed() {
    let product = Product::new();
    let source = mixed();
    let refused = |bytes: &[u8], id: &dyn Fn(&FlowDocument) -> String| {
        let artifact = product.open(bytes).unwrap();
        let operation = Operation::RemoveNode { node_id: id(crate::body(&artifact).unwrap()) };
        assert!(HwpxEngine.prepare_change(&artifact, &[operation], &product.ctx()).is_err());
    };
    refused(&source, &|doc| id_of(doc, "T R0C0"));
    let noted = section_of(&source).replacen("<hp:t>AFTER</hp:t>", r#"<hp:t>AFTER</hp:t><hp:ctrl><hp:bookmark name="b"/></hp:ctrl>"#, 1);
    let mut package = designllm_package::Package::open(&source).unwrap();
    package.set_part("Contents/section0.xml", noted.into_bytes()).unwrap();
    let noted = package.encode().unwrap();
    refused(&noted, &|doc| id_of(doc, "AFTER"));
    // The bookmark came with the text of the next paragraph.
    let mut artifact = product.open(&noted).unwrap();
    let operation = join("앞 글 뒤 글", "AFTER")(crate::body(&artifact).unwrap());
    assert!(HwpxEngine.prepare_change(&artifact, &[operation], &product.ctx()).is_err(), "a bookmark does not move");
    let operation = removed(|doc| object_id(doc, true))(crate::body(&artifact).unwrap());
    artifact = HwpxEngine.prepare_change(&artifact, &[operation], &product.ctx()).unwrap().artifact;
    // An edit of the package takes the document over with the object gone.
    let note = Operation::InsertFootnote { paragraph_id: id_of(crate::body(&artifact).unwrap(), "앞 글 뒤 글"), offset: 2, text: "각주".into() };
    let artifact = HwpxEngine.prepare_change(&artifact, &[note], &product.ctx()).unwrap().artifact;
    assert_eq!(blocks(crate::body(&artifact).unwrap()), ["BEFORE", "앞 글 뒤 글", "AFTER", "그림 글", "<picture>", "END"]);
    let saved = HwpxEngine.encode_native(&artifact, &product.ctx()).unwrap().bytes;
    assert!(section_of(&saved).contains("<hp:footNote") && !section_of(&saved).contains("<hp:tbl "));
}

/// Backspace at the start of the second paragraph where one of the two holds a floating object, against what Hangul 11 leaves
/// (`tests/oracle/floating_edits.py`): the object stays at its place in the text, and a first paragraph with only an object keeps its
/// shape.
#[test]
fn a_paragraph_with_a_floating_object_joins_the_one_before_it() {
    let product = Product::new();
    let (t, p) = (json!({"kind": "tbl", "cols": 1, "rows": 1}), json!({"kind": "pic"}));
    let (table, picture) = ("{tbl 0: T R0C0}", "{pic 0: }");
    let cases = [
        ("join_object_only_first", json!([t]), json!(["다라"]), "center", format!("{table}다라")),
        ("join_text_first_object_second", json!(["가나"]), json!([t, "다라"]), "center", format!("가나{table}다라")),
        ("join_empty_first_object_second", json!([""]), json!([t, "다라"]), "right", format!("{table}다라")),
        ("join_both_object_only", json!([t]), json!([p]), "center", format!("{table}{picture}")),
        ("join_text_first_object_only_second", json!(["가나"]), json!([t]), "center", format!("가나{table}")),
        ("join_object_mid_second", json!(["가나"]), json!(["다", p, "라"]), "center", format!("가나다{picture}라")),
    ];
    for (name, first, second, align, text) in cases {
        let source = file(&json!({"paras": [first, second, ["끝"]]}));
        let top = |doc: &FlowDocument| -> Vec<designllm_contracts::Paragraph> {
            doc.sections[0].blocks.iter().filter_map(|b| if let FlowBlock::Paragraph(p) = b { Some(p.clone()) } else { None }).collect()
        };
        let aligned = |doc: &FlowDocument| {
            let shape = |p: &designllm_contracts::Paragraph, align: &str| {
                Operation::SetParagraphFormat { paragraph_id: p.id.clone(), format: designllm_contracts::ParagraphFormat { align: align.into(), ..p.format.clone() } }
            };
            let paragraphs = top(doc);
            vec![shape(&paragraphs[1], "center"), shape(&paragraphs[2], "right")]
        };
        let joined = |doc: &FlowDocument| {
            let paragraphs = top(doc);
            vec![Operation::MergeParagraphs { paragraph_id: paragraphs[1].id.clone(), next_id: paragraphs[2].id.clone() }]
        };
        // In one save, and with the shapes in the file already.
        let (ours, saved) = edited(&product, name, &source, &[&aligned, &joined]);
        let (_, shaped) = edited(&product, "shaped", &source, &[&aligned]);
        let (again, resaved) = edited(&product, name, &shaped, &[&joined]);
        assert_eq!(ours, again, "{name}");
        for bytes in [saved, resaved] {
            assert_eq!(saved_paragraphs(&bytes), [text.clone(), "끝".into()], "{name}");
            assert_eq!(top(crate::body(&product.open(&bytes).unwrap()).unwrap())[1].format.align, align, "{name}");
        }
    }
}

/// A document stored before floating objects were blocks has only the paragraphs; the objects come back.
#[test]
fn a_document_stored_without_the_floating_blocks_gets_them() {
    let product = Product::new();
    let mut artifact = product.open(&mixed()).unwrap();
    let whole = HwpxEngine.layout(&artifact, &product.ctx()).unwrap();
    let mut body = crate::body(&artifact).unwrap().clone();
    let table = object_id(&body, true);
    let picture = object_id(&body, false);
    for section in &mut body.sections {
        section.blocks.retain(|b| !matches!(b, FlowBlock::Table(t) if t.id == table) && !matches!(b, FlowBlock::Image(n) if n.id == picture));
    }
    artifact.body = ArtifactBody::Flow(body);
    let stored = HwpxEngine.layout(&artifact, &product.ctx()).unwrap();
    assert_eq!(json!(whole.pages), json!(stored.pages));
    let changed = HwpxEngine.prepare_change(&artifact, &[typed("AFTER", 0, 0, "x")(crate::body(&artifact).unwrap())], &product.ctx()).unwrap().artifact;
    assert_eq!(blocks(crate::body(&changed).unwrap()), ["BEFORE", "앞 글 뒤 글", "<table>", "xAFTER", "그림 글", "<picture>", "END"]);
    let saved = HwpxEngine.encode_native(&changed, &product.ctx()).unwrap().bytes;
    assert_eq!(saved_paragraphs(&saved), ["BEFORE", &format!("앞 글{TABLE} 뒤 글"), "xAFTER", "{pic 500: }그림 글", "END"]);
}

/// The files that Hangul users made: each floating object of a file is removed on its own, and all of them one after another. Every other
/// part of the file stays (`verify_saved`).
#[test]
fn every_floating_object_of_a_real_file_is_removed() {
    let product = Product::new();
    let mut count = 0;
    for name in ["hwpx/opaque-image-preserve.hwpx", "_sources/rhwp/test-image.hwpx"] {
        let source = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../fixtures").join(name)).unwrap();
        let opened = product.open(&source).unwrap();
        let (_, loaded) = crate::native::load(&opened, &product.ctx()).unwrap();
        let ids: Vec<String> = crate::floats::ids(&loaded.sections).into_iter().map(str::to_string).collect();
        count += ids.len();
        let mut all = opened.clone();
        for id in &ids {
            let remove = [Operation::RemoveNode { node_id: id.clone() }];
            let one = HwpxEngine.prepare_change(&opened, &remove, &product.ctx()).unwrap().artifact;
            all = HwpxEngine.prepare_change(&all, &remove, &product.ctx()).unwrap().artifact;
            for (artifact, left) in [(&one, ids.len() - 1), (&all, usize::MAX)] {
                let saved = HwpxEngine.encode_native(artifact, &product.ctx()).unwrap().bytes;
                let report = HwpxEngine.verify_saved(artifact, &saved, &product.ctx()).unwrap();
                let blocking: Vec<_> = report.diagnostics.iter().filter(|d| d.blocking).map(|d| &d.message).collect();
                assert!(blocking.is_empty(), "{name} {id}: {blocking:?}");
                let (_, saved) = crate::native::load(&product.open(&saved).unwrap(), &product.ctx()).unwrap();
                assert!(left == usize::MAX || crate::floats::ids(&saved.sections).len() == left, "{name} {id}");
            }
        }
        assert!(blocks(crate::body(&all).unwrap()).iter().filter(|b| *b == "<picture>").count() + ids.len() <= blocks(crate::body(&opened).unwrap()).len());
    }
    assert_eq!(count, 8, "floating objects");
}
