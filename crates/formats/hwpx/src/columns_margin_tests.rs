//! The text columns and the right paragraph margin (docs/office/hangul-columns-margin-model.md). The names in the tests are the measured
//! cases, and the numbers are the ones Hangul printed (pt). The repository's fonts have other widths than Hangul's, so the texts are
//! short and no case depends on where a line breaks.
use designllm_contracts::{EngineAdapter, Operation, Primitive, RenderPage, RenderScene};

use crate::character_spacing_tests::{header_xml, replace_part};
use crate::hangul_axes::Product;
use crate::page_stories_tests::{drawn_lines, pt};
use crate::HwpxEngine;

/// A document of the page story matrix: A4, a text area from (85.04, 90) of 435.2 × 685.86 pt, 10 pt text with lines 16 pt apart.
const BASE: &[u8] = include_bytes!("../tests/fixtures/page_stories/para_left.hwpx");
const SECTION: &str = "Contents/section0.xml";
const LEFT: f64 = 85.04;
/// Paragraph shapes of [`document`]: `hc:intent`, `left`, `right`, `prev`, `next`, and the alignment.
const SHAPES: [(i64, i64, i64, i64, i64, &str); 9] = [
    (0, 0, 2000, 0, 0, "JUSTIFY"),
    (0, 0, -1000, 0, 0, "JUSTIFY"),
    (1000, 2000, 3000, 0, 0, "JUSTIFY"),
    (0, -1000, 0, 0, 0, "JUSTIFY"),
    (0, 0, 2000, 0, 0, "RIGHT"),
    (0, 0, 2000, 0, 0, "CENTER"),
    (0, 0, 0, 500, 300, "JUSTIFY"),
    (0, 0, 0, 0, 0, "JUSTIFY"),
    (0, 0, 0, 500, 0, "JUSTIFY"),
];
const RIGHT_2000: usize = 100;
const RIGHT_NEG1000: usize = 101;
const LEFT_RIGHT_INDENT: usize = 102;
const LEFT_NEG1000: usize = 103;
const ALIGN_RIGHT: usize = 104;
const ALIGN_CENTER: usize = 105;
const SPACE_BEFORE_AFTER: usize = 106;
const SPACE_BEFORE: usize = 108;

/// A paragraph: its text, its shape, a control before the text, and the break before it.
#[derive(Clone, Default)]
struct P {
    text: String,
    shape: usize,
    control: String,
    column_break: bool,
    page_break: bool,
    /// 20 pt text.
    big: bool,
}

/// `P00`, `P01` and so on, `count` paragraphs; `edit` changes them.
fn paragraphs(count: usize, edit: impl Fn(usize, &mut P)) -> Vec<P> {
    (0..count).map(|n| {
        let mut p = P { text: format!("P{n:02}"), ..P::default() };
        edit(n, &mut p);
        p
    }).collect()
}

/// `hp:colPr` with columns of the same width. `more` are attributes that replace the usual ones, `inner` its children.
fn col_pr(kind: &str, layout: &str, count: usize, gap: i64, inner: &str) -> String {
    format!(r#"<hp:ctrl><hp:colPr id="" type="{kind}" layout="{layout}" colCount="{count}" sameSz="1" sameGap="{gap}">{inner}</hp:colPr></hp:ctrl>"#)
}

fn columns(count: usize) -> String {
    col_pr("NEWSPAPER", "LEFT", count, if count > 1 { 1134 } else { 0 }, "")
}

fn widths(shares: &[(i64, i64)]) -> String {
    let sizes: String = shares.iter().map(|(width, gap)| format!(r#"<hp:colSz width="{width}" gap="{gap}"/>"#)).collect();
    format!(r#"<hp:ctrl><hp:colPr id="" type="NEWSPAPER" layout="LEFT" colCount="{}" sameSz="0" sameGap="0">{sizes}</hp:colPr></hp:ctrl>"#, shares.len())
}

const LINE: &str = r##"<hp:colLine type="SOLID" width="0.4 mm" color="#FF0000"/>"##;

fn footnote() -> String {
    r#"<hp:ctrl><hp:footNote number="1" suffixChar="41" instId="1"><hp:subList id="" textDirection="HORIZONTAL" lineWrap="BREAK" vertAlign="TOP" linkListIDRef="0" linkListNextIDRef="0" textWidth="0" textHeight="0" hasTextRef="0" hasNumRef="0"><hp:p id="0" paraPrIDRef="0" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0"><hp:run charPrIDRef="0"><hp:ctrl><hp:autoNum num="1" numType="FOOTNOTE"><hp:autoNumFormat type="DIGIT" userChar="" prefixChar="" suffixChar=")" supscript="0"/></hp:autoNum></hp:ctrl><hp:t> Note</hp:t></hp:run></hp:p></hp:subList></hp:footNote></hp:ctrl>"#.to_string()
}

/// The package of `paragraphs`. The section starts with the control of the first one; `section` edits the section properties.
fn document(paragraphs: &[P], section: impl Fn(String) -> String) -> Vec<u8> {
    let with_shapes = replace_part(BASE, "Contents/header.xml", |xml| {
        let start = xml.find(r#"<hh:paraPr id="0""#).unwrap();
        let end = start + xml[start..].find("</hh:paraPr>").unwrap() + "</hh:paraPr>".len();
        let plain = &xml[start..end];
        let shapes: String = SHAPES.iter().enumerate().map(|(n, (intent, left, right, prev, next, align))| {
            let mut shape = plain.replacen(r#"id="0""#, &format!(r#"id="{}""#, RIGHT_2000 + n), 1).replace(r#"horizontal="JUSTIFY""#, &format!(r#"horizontal="{align}""#));
            for (name, value) in [("intent", intent), ("left", left), ("right", right), ("prev", prev), ("next", next)] {
                let zero = format!(r#"<hc:{name} value="0""#);
                assert!(shape.contains(&zero), "{shape}");
                shape = shape.replace(&zero, &format!(r#"<hc:{name} value="{value}""#));
            }
            shape
        }).collect();
        let xml = xml.replacen("</hh:paraProperties>", &format!("{shapes}</hh:paraProperties>"), 1);
        let start = xml.find(r#"<hh:charPr id="0""#).unwrap();
        let end = start + xml[start..].find("</hh:charPr>").unwrap() + "</hh:charPr>".len();
        let big = xml[start..end].replacen(r#"id="0""#, r#"id="100""#, 1).replacen(r#"height="1000""#, r#"height="2000""#, 1);
        assert!(big.contains(r#"height="2000""#));
        let xml = xml.replacen("</hh:charProperties>", &format!("{big}</hh:charProperties>"), 1);
        ["char", "para"].iter().fold(xml, |xml, kind| {
            let count = xml.matches(&format!("<hh:{kind}Pr ")).count();
            let start = xml.find(&format!("<hh:{kind}Properties ")).unwrap();
            let end = start + xml[start..].find('>').unwrap();
            format!(r#"{}<hh:{kind}Properties itemCnt="{count}"{}"#, &xml[..start], &xml[end..])
        })
    });
    replace_part(&with_shapes, SECTION, |xml| {
        let root = xml.find("<hp:p ").unwrap();
        let (props, end) = (xml.find("<hp:secPr").unwrap(), xml.find("</hp:secPr>").unwrap() + "</hp:secPr>".len());
        let properties = section(xml[props..end].to_string());
        let body: String = paragraphs.iter().enumerate().map(|(n, p)| {
            let first = if n == 0 { properties.as_str() } else { "" };
            format!(
                r#"<hp:p id="0" paraPrIDRef="{}" styleIDRef="0" pageBreak="{}" columnBreak="{}" merged="0"><hp:run charPrIDRef="{}">{first}{}<hp:t>{}</hp:t></hp:run></hp:p>"#,
                p.shape, u8::from(p.page_break), u8::from(p.column_break), if p.big { 100 } else { 0 }, p.control, p.text
            )
        }).collect();
        format!("{}{body}</hs:sec>", &xml[..root])
    })
}

fn scene(bytes: &[u8]) -> RenderScene {
    let product = Product::new();
    let artifact = product.open(bytes).unwrap();
    HwpxEngine.layout(&artifact, &product.ctx()).unwrap()
}

fn lay(paragraphs: &[P]) -> RenderScene {
    scene(&document(paragraphs, |section| section))
}

/// The page (from 1), left edge and baseline of the line `text`.
fn at(scene: &RenderScene, text: &str) -> (usize, f64, f64) {
    let found: Vec<_> = scene.pages.iter().enumerate().flat_map(|(n, page)| drawn_lines(page).into_iter().map(move |line| (n + 1, line))).filter(|(_, line)| line.2 == text).collect();
    assert_eq!(found.len(), 1, "{text} is drawn once: {found:?}");
    (found[0].0, found[0].1 .0, found[0].1 .1)
}

#[track_caller]
fn expect(scene: &RenderScene, text: &str, page: usize, x: f64, baseline: f64) {
    let found = at(scene, text);
    assert!(found.0 == page && (found.1 - x).abs() < 0.25 && (found.2 - baseline).abs() < 0.25, "{text}: {found:?}, Hangul ({page}, {x}, {baseline})");
}

/// The number of lines in each column of `page`, from the left.
fn counts(page: &RenderPage) -> Vec<usize> {
    let mut columns: Vec<(i64, usize)> = Vec::new();
    for line in drawn_lines(page) {
        let x = line.0.round() as i64;
        match columns.iter_mut().find(|column| column.0 == x) {
            Some(column) => column.1 += 1,
            None => columns.push((x, 1)),
        }
    }
    columns.sort();
    columns.into_iter().map(|column| column.1).collect()
}

/// The upright lines of `page`: x, top and bottom, from the left.
fn upright(page: &RenderPage) -> Vec<(f64, f64, f64)> {
    let mut lines: Vec<(f64, f64, f64)> = page.primitives.iter().filter_map(|p| match p {
        Primitive::Line { from, to, .. } if from.x == to.x => Some((pt(from.x), pt(from.y), pt(to.y))),
        _ => None,
    }).collect();
    lines.sort_by(|a, b| a.0.total_cmp(&b.0));
    lines
}

/// The left and right edges of each drawn line of text, from the top.
fn edges(page: &RenderPage) -> Vec<(f64, f64)> {
    let mut rows: Vec<(i64, i64, i64)> = Vec::new();
    for primitive in &page.primitives {
        let Primitive::Text { origin, shaped, .. } = primitive else { continue };
        let (left, right) = (origin.x, origin.x + shaped.size.width);
        match rows.iter_mut().find(|row| row.0 == origin.y) {
            Some(row) => (row.1, row.2) = (row.1.min(left), row.2.max(right)),
            None => rows.push((origin.y, left, right)),
        }
    }
    rows.sort();
    rows.into_iter().map(|row| (pt(row.1), pt(row.2))).collect()
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.25
}

// ------------------------------------------------------------------ margins

#[test]
fn the_right_margin_narrows_the_lines() {
    // Without a space no line is short of its edge by more than a letter, and a justified line fills it.
    let text = "가나다라 ".repeat(40);
    let lines = |shape: usize| edges(&lay(&[P { text: text.trim_end().to_string(), shape, ..P::default() }]).pages[0]);
    // rm/none, rm/2000, rm/neg1000: the edge moves by 0, -20 and +10 pt.
    for (shape, right) in [(0, 520.24), (RIGHT_2000, 500.24), (RIGHT_NEG1000, 530.24)] {
        let lines = lines(shape);
        assert!(lines.len() > 2 && lines[..lines.len() - 1].iter().all(|line| near(line.0, LEFT) && near(line.1, right)), "{shape}: {lines:?}");
    }
    // rm/left2000-right3000-indent1000
    let indented = lines(LEFT_RIGHT_INDENT);
    assert!(near(indented[0].0, 115.08) && indented[1..].iter().all(|line| near(line.0, 105.12)), "{indented:?}");
    assert!(indented[..indented.len() - 1].iter().all(|line| near(line.1, 490.24)), "{indented:?}");
    // rm/left-neg1000
    assert!(lines(LEFT_NEG1000).iter().all(|line| near(line.0, 75.12)));
}

#[test]
fn right_and_centre_alignment_use_the_right_margin() {
    let line = |shape: usize| edges(&lay(&[P { text: "가나다".into(), shape, ..P::default() }]).pages[0])[0];
    assert!(near(line(ALIGN_RIGHT).1, 500.24), "{:?}", line(ALIGN_RIGHT));
    let (left, right) = line(ALIGN_CENTER);
    assert!(near((left + right) / 2.0, (LEFT + 500.24) / 2.0), "{left} {right}");
}

/// z2/rm-cell: in a cell the margin narrows the lines too, and the cell grows by the lines it makes.
#[test]
fn the_right_margin_narrows_the_lines_of_a_cell() {
    let cell = |shape: usize| {
        let table = format!(
            r#"<hp:tbl id="1000" zOrder="0" numberingType="TABLE" textWrap="TOP_AND_BOTTOM" textFlow="BOTH_SIDES" lock="0" dropcapstyle="None" pageBreak="CELL" repeatHeader="0" rowCnt="1" colCnt="1" cellSpacing="0" borderFillIDRef="1" noAdjust="0"><hp:sz width="20000" widthRelTo="ABSOLUTE" height="1282" heightRelTo="ABSOLUTE" protect="0"/><hp:pos treatAsChar="1" affectLSpacing="0" flowWithText="1" allowOverlap="0" holdAnchorAndSO="0" vertRelTo="PARA" horzRelTo="COLUMN" vertAlign="TOP" horzAlign="LEFT" vertOffset="0" horzOffset="0"/><hp:outMargin left="283" right="283" top="283" bottom="283"/><hp:inMargin left="510" right="510" top="141" bottom="141"/><hp:tr><hp:tc name="" header="0" hasMargin="0" protect="0" editable="0" dirty="0" borderFillIDRef="1"><hp:subList id="" textDirection="HORIZONTAL" lineWrap="BREAK" vertAlign="TOP" linkListIDRef="0" linkListNextIDRef="0" textWidth="0" textHeight="0" hasTextRef="0" hasNumRef="0"><hp:p id="0" paraPrIDRef="{shape}" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0"><hp:run charPrIDRef="0"><hp:t>{}</hp:t></hp:run></hp:p></hp:subList><hp:cellAddr colAddr="0" rowAddr="0"/><hp:cellSpan colSpan="1" rowSpan="1"/><hp:cellSz width="20000" height="1282"/><hp:cellMargin left="510" right="510" top="141" bottom="141"/></hp:tc></hp:tr></hp:tbl>"#,
            "가".repeat(60)
        );
        let scene = lay(&[P { text: "P00".into(), ..P::default() }, P { control: table, ..P::default() }, P { text: "P02".into(), ..P::default() }]);
        (edges(&scene.pages[0])[1..].iter().filter(|line| line.0 > LEFT + 1.0).copied().collect::<Vec<_>>(), at(&scene, "P02").2)
    };
    // 189.8 and 169.8 pt.
    let ((plain, below), (narrow, further)) = (cell(0), cell(RIGHT_2000));
    assert_eq!((plain.len(), narrow.len()), (3, 4), "{plain:?} {narrow:?}");
    assert!(near(plain[0].1 - narrow[0].1, 20.0) && near(further - below, 16.0), "{plain:?} {narrow:?} {below} {further}");
}

#[test]
fn the_right_margin_is_in_the_document_and_stays_in_the_file() {
    let bytes = document(&paragraphs(3, |n, p| if n == 1 { p.shape = RIGHT_2000 }), |section| section);
    let product = Product::new();
    let artifact = product.open(&bytes).unwrap();
    let mut margins = Vec::new();
    designllm_flow::tree::for_each_paragraph(crate::body(&artifact).unwrap(), |p| margins.push(p.format.right_indent));
    assert_eq!(margins, [0, 2000 * designllm_contracts::EMU_PER_HWPUNIT, 0]);
    assert_eq!(HwpxEngine.encode_native(&artifact, &product.ctx()).unwrap().bytes, bytes, "an unedited document keeps its bytes");
    let saved = product.change(&bytes, |doc| vec![append_text(doc, 1, "!")]).unwrap();
    let kept = r#"<hc:right value="2000""#;
    assert!(header_xml(&saved).contains(kept));
    expect(&scene(&saved), "P01!", 1, LEFT, 114.52);
}

fn append_text(doc: &designllm_contracts::FlowDocument, block: usize, text: &str) -> Operation {
    let designllm_contracts::FlowBlock::Paragraph(p) = &doc.sections[0].blocks[block] else { panic!("a paragraph") };
    let end = designllm_flow::LogicalParagraph::new(p).len();
    Operation::ReplaceText { range: designllm_contracts::TextRange { paragraph_id: p.id.clone(), start: end, end }, text: text.into() }
}

/// z2/auto-space-before: paragraphs that go on to the next page keep the space before them.
#[test]
fn the_space_before_stays_at_the_top_of_a_page() {
    let scene = lay(&paragraphs(60, |_, p| p.shape = SPACE_BEFORE_AFTER));
    expect(&scene, "P28", 2, LEFT, 103.56);
    expect(&scene, "P56", 3, LEFT, 103.56);
}

// ------------------------------------------------------------------ columns

fn first(control: String) -> impl Fn(usize, &mut P) {
    move |n, p| if n == 0 { p.control.clone_from(&control) }
}

#[test]
fn columns_of_one_width() {
    // col/equal/2-1134
    let scene = lay(&paragraphs(100, first(columns(2))));
    assert_eq!(counts(&scene.pages[0]), [43, 43]);
    expect(&scene, "P43", 1, 308.31, 98.52);
    expect(&scene, "P86", 2, LEFT, 98.52);
    // col/equal/3-2268
    let scene = lay(&paragraphs(50, first(col_pr("NEWSPAPER", "LEFT", 3, 2268, ""))));
    expect(&scene, "P43", 1, 237.67, 98.52);
}

/// Widths and gaps are shares of the text area in 1/32768 in HWPX too.
#[test]
fn columns_of_different_widths() {
    // col/widths/fit
    let scene = lay(&paragraphs(50, first(widths(&[(14000, 2000), (16768, 0)]))));
    expect(&scene, "P43", 1, 297.54, 98.52);
    // col/widths/three
    let scene = lay(&paragraphs(90, first(widths(&[(10000, 1000), (12000, 1000), (8768, 0)]))));
    expect(&scene, "P43", 1, 231.13, 98.52);
    expect(&scene, "P86", 1, 403.79, 98.52);
}

/// col/widths/rewrap: the rest of a paragraph is broken again for the width of the next column.
#[test]
fn a_paragraph_is_broken_again_in_a_column_of_another_width() {
    let mut document = paragraphs(42, first(widths(&[(8000, 1000), (23768, 0)])));
    document.push(P { text: "가".repeat(60), ..P::default() });
    let edges: Vec<(f64, f64)> = lay(&document).pages[0].primitives.iter().filter_map(|p| match p {
        Primitive::Text { origin, shaped, text, .. } if text.starts_with('가') => Some((pt(origin.x), pt(origin.x + shaped.size.width))),
        _ => None,
    }).collect();
    let second = LEFT + 435.2 * 9000.0 / 32768.0;
    let (narrow, wide): (Vec<(f64, f64)>, Vec<(f64, f64)>) = edges.iter().copied().partition(|line: &(f64, f64)| line.0 < second - 1.0);
    assert_eq!(narrow.len(), 1, "{edges:?}");
    assert!(narrow[0].1 < LEFT + 106.5 && wide.iter().all(|line| near(line.0, second)) && wide[0].1 - wide[0].0 > 290.0, "{edges:?}");
}

#[test]
fn the_side_of_the_first_column() {
    let first_line = |layout: &str, section: &dyn Fn(String) -> String| {
        let scene = scene(&document(&paragraphs(100, first(col_pr("NEWSPAPER", layout, 2, 1134, ""))), section));
        (at(&scene, "P00").1, at(&scene, "P86").1)
    };
    let same = |section: String| section;
    let start2 = |section: String| section.replacen(r#"page="0""#, r#"page="2""#, 1);
    // col/layout/right, col/layout/mirror, z2/mirror/start2: pages 1 and 2.
    for (layout, section, one, two) in [("RIGHT", &same as &dyn Fn(String) -> String, 308.4, 308.4), ("MIRROR", &same, 85.08, 308.4), ("MIRROR", &start2, 308.4, 85.08)] {
        let found = first_line(layout, section);
        assert!(near(found.0, one) && near(found.1, two), "{layout}: {found:?}");
    }
}

#[test]
fn column_breaks() {
    let broken = |breaks: &'static [usize], count: usize| lay(&paragraphs(20, move |n, p| {
        first(columns(count))(n, p);
        p.column_break = breaks.contains(&n);
    }));
    // col/break/first, col/break/last, col/break/one-column
    expect(&broken(&[10], 2), "P10", 1, 308.4, 98.52);
    expect(&broken(&[5, 10], 2), "P10", 2, LEFT, 98.52);
    expect(&broken(&[10], 1), "P10", 2, LEFT, 98.52);
    // col/break/page
    let page = lay(&paragraphs(20, |n, p| {
        first(columns(2))(n, p);
        p.page_break = n == 10;
    }));
    expect(&page, "P10", 2, LEFT, 98.52);
    // col/break/space-before: 5 pt above the paragraph.
    let spaced = lay(&paragraphs(20, |n, p| {
        first(columns(2))(n, p);
        if n == 10 {
            (p.column_break, p.shape) = (true, SPACE_BEFORE);
        }
    }));
    expect(&spaced, "P10", 1, 308.4, 103.52);
}

/// A document of zones: each starts at a paragraph with a definition.
fn zones(count: usize, starts: &[(usize, String)], edit: impl Fn(usize, &mut P)) -> Vec<P> {
    paragraphs(count, |n, p| {
        if let Some((_, control)) = starts.iter().find(|start| start.0 == n) {
            p.control.clone_from(control);
        }
        edit(n, p);
    })
}

#[test]
fn a_zone_starts_under_the_one_before_it() {
    // col/mid/short
    let scene = lay(&zones(22, &[(0, columns(1)), (10, columns(2)), (20, columns(1))], |_, _| {}));
    expect(&scene, "P10", 1, LEFT, 263.88);
    expect(&scene, "P15", 1, 308.4, 263.88);
    expect(&scene, "P20", 1, LEFT, 349.2);
    // z2/space/0, z2/space/3000
    for (space, baseline) in [("0", 156.48), ("3000", 186.48)] {
        let bytes = document(&zones(8, &[(0, columns(1)), (4, columns(2))], |_, _| {}), |section| section.replacen(r#"spaceColumns="1134""#, &format!(r#"spaceColumns="{space}""#), 1));
        expect(&self::scene(&bytes), "P04", 1, LEFT, baseline);
    }
}

/// z2/late: with room for one line the zone starts on the page, without it at the top of the next one, not in the next column.
#[test]
fn a_zone_without_room_for_a_line_starts_on_the_next_page() {
    let start = |lines: usize| {
        let scene = lay(&zones(lines + 1, &[(0, columns(1)), (lines, columns(2))], |_, _| {}));
        at(&scene, &format!("P{lines}"))
    };
    assert_eq!(start(41).0, 1);
    let (page, x, baseline) = start(43);
    assert!(page == 2 && near(x, LEFT) && near(baseline, 98.52), "{page} {x} {baseline}");
}

#[test]
fn a_zone_is_balanced_by_height_where_another_follows() {
    // z2/balance/7of3: seven paragraphs of two lines in three columns.
    let scene = lay(&zones(10, &[(0, columns(1)), (2, columns(3)), (9, columns(1))], |n, p| if (2..9).contains(&n) { p.text = "가".repeat(20) }));
    expect(&scene, "P09", 1, LEFT, 221.16);
    let lines = |x: f64| scene.pages[0].primitives.iter().filter(|p| matches!(p, Primitive::Text { origin, text, .. } if text.starts_with('가') && near(pt(origin.x), x))).count();
    assert_eq!([lines(LEFT), lines(233.89), lines(382.73)], [5, 5, 4]);
    // z2/balance/big-first: the first paragraph has 20 pt letters.
    let scene = lay(&zones(10, &[(0, columns(1)), (2, columns(2)), (9, columns(1))], |n, p| p.big = n == 2));
    assert!(near(at(&scene, "P04").1, LEFT));
    expect(&scene, "P05", 1, 308.4, 135.86);
    expect(&scene, "P08", 1, 308.4, 183.86);
    expect(&scene, "P09", 1, LEFT, 205.2);
    // col/mid/break: a column break in the zone keeps its columns.
    let scene = lay(&zones(21, &[(0, columns(1)), (10, columns(2)), (20, columns(1))], |n, p| p.column_break = n == 16));
    expect(&scene, "P16", 1, 308.4, 263.88);
    expect(&scene, "P20", 1, LEFT, 365.16);
}

#[test]
fn only_balanced_columns_are_balanced_at_the_end() {
    // col/type/balanced_newspaper/20, col/line/half
    assert_eq!(counts(&lay(&paragraphs(20, first(col_pr("BALANCED_NEWSPAPER", "LEFT", 2, 1134, "")))).pages[0]), [10, 10]);
    assert_eq!(counts(&lay(&paragraphs(20, first(columns(2)))).pages[0]), [20]);
}

#[test]
fn parallel_columns_go_on_at_column_breaks_only() {
    let scene = lay(&paragraphs(10, |n, p| {
        first(col_pr("PARALLEL", "LEFT", 2, 1134, ""))(n, p);
        p.column_break = n == 4 || n == 7;
    }));
    // col/type/parallel/break
    expect(&scene, "P04", 1, 308.4, 98.52);
    expect(&scene, "P07", 1, LEFT, 167.88);
    let scene = lay(&paragraphs(50, first(col_pr("PARALLEL", "LEFT", 2, 1134, ""))));
    expect(&scene, "P43", 2, LEFT, 98.52);
}

#[test]
fn lines_between_columns() {
    // col/line/three
    let scene = lay(&paragraphs(180, first(col_pr("NEWSPAPER", "LEFT", 3, 2268, LINE))));
    let lines = upright(&scene.pages[1]);
    assert_eq!(lines.len(), 2, "{lines:?}");
    for (found, hangul) in lines.iter().zip([(226.32, 90.0, 772.08), (378.96, 90.0, 212.16)]) {
        assert!(near(found.0, hangul.0) && near(found.1, hangul.1) && near(found.2, hangul.2), "{found:?} {hangul:?}");
    }
    let style = scene.pages[1].primitives.iter().find_map(|p| if let Primitive::Line { style, .. } = p { Some(style) } else { None }).unwrap();
    assert_eq!((style.stroke.as_str(), style.stroke_width), ("#FF0000", 14_400));
    // col/line/half: also beside a column without text.
    let lines = upright(&lay(&paragraphs(20, first(col_pr("NEWSPAPER", "LEFT", 2, 1134, LINE)))).pages[0]);
    assert!(lines.len() == 1 && near(lines[0].0, 302.64) && near(lines[0].2, 404.0), "{lines:?}");
}

/// col/mid/note-above, z2/note/merged-above: no zone starts on a page with a note in a column.
#[test]
fn a_note_in_a_column_keeps_the_next_zone_off_the_page() {
    let paragraphs = zones(12, &[(0, columns(1)), (10, columns(2))], |n, p| if n == 3 { p.control = footnote() });
    expect(&lay(&paragraphs), "P10", 2, LEFT, 98.52);
    let merged = document(&paragraphs, |section| section.replacen(r#"place="EACH_COLUMN""#, r#"place="MERGED_COLUMN""#, 1));
    expect(&scene(&merged), "P10", 1, LEFT, 263.88);
}

/// The definitions and breaks go with their paragraphs, and the save leaves them in the file.
#[test]
fn an_edit_keeps_the_columns() {
    let bytes = document(&zones(22, &[(0, columns(1)), (10, columns(2)), (20, columns(1))], |n, p| p.column_break = n == 16), |section| section);
    let section = |bytes: &[u8]| String::from_utf8(designllm_package::Package::open(bytes).unwrap().part(SECTION).unwrap().to_vec()).unwrap();
    let product = Product::new();
    let artifact = product.open(&bytes).unwrap();
    assert_eq!(HwpxEngine.encode_native(&artifact, &product.ctx()).unwrap().bytes, bytes, "an unedited document keeps its bytes");
    // The paragraph with the second definition loses its text, and one is added before it.
    let saved = product.change(&bytes, |doc| vec![append_text(doc, 10, "!"), append_text(doc, 16, "?")]).unwrap();
    for (piece, count) in [("<hp:colPr", 3), (r#"columnBreak="1""#, 1), (r#"colCount="2""#, 1)] {
        assert_eq!((section(&bytes).matches(piece).count(), section(&saved).matches(piece).count()), (count, count), "{piece}");
    }
    let scene = scene(&saved);
    expect(&scene, "P10!", 1, LEFT, 263.88);
    expect(&scene, "P16?", 1, 308.4, 263.88);
    expect(&scene, "P20", 1, LEFT, 365.16);
}

#[test]
fn a_section_break_keeps_the_active_column_zone() {
    let bytes = document(&zones(22, &[(0, columns(1)), (10, columns(2)), (20, columns(1))], |_, _| {}), |section| section);
    let product = Product::new();
    let saved = product.change(&bytes, |doc| vec![Operation::InsertSectionBreak { section_id: doc.sections[0].id.clone(), index: 15 }]).unwrap();
    let package = designllm_package::Package::open(&saved).unwrap();
    let xml = std::str::from_utf8(package.part("Contents/section1.xml").unwrap()).unwrap();
    assert!(xml.find(r#"colCount="2""#).unwrap() < xml.find("P15").unwrap());
    assert!(xml.find("P19").unwrap() < xml.find(r#"colCount="1""#).unwrap());
}
