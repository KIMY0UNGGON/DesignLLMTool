//! Record 199 S4, product checks (not Word values): the DOCX composers that lay a part out on its own page and draw it on a
//! page of the document (headers and footers, footnotes, text boxes) move the cell clips of that part (`RenderPage::node_clips`)
//! with its primitives, and an inline chart drawn over its placeholder keeps the clip of its run.
//!
//! The parts get no row heights (`flow::LayoutOptions::table_rows`), so their cells are automatic rows. A cell's text overflows
//! its box through an exact line spacing of 6 pt under 12 pt text: the glyph boxes are taller than the lines, so the cell's
//! content reaches outside the content area and the flow clips its run. The body's table has an exact row, which the body layout
//! reads, and an inline chart taller than the row.
use std::path::PathBuf;

use designllm_contracts::{
    AssetStore, ArtifactKind, EngineAdapter, EngineContext, NodeClip, OpenInput, Primitive, Rect, RenderPage, RenderProfile, RenderScene,
    EMU_PER_PT,
};
use designllm_package::Package;
use designllm_render::Renderer;

use crate::engine::DocxEngine;
use crate::template::DOCX_MIME;
use crate::word_axes::Assets;

const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const ROOT_NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart""#;
const NS_WPS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
const NS_CHART: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
/// The fill of the cell of each part, which finds the cell's rectangle on the page.
const HEADER_FILL: &str = "D0D0D0";
const NOTE_FILL: &str = "C0C0C0";
const BOX_FILL: &str = "B0B0B0";
const BODY_FILL: &str = "E0E0E0";
/// The exact height of the body's chart row: 20 pt.
const ROW_TWIPS: i64 = 400;

/// A one-cell table of `width` twips, no borders, cell margins 0 above and below, shaded `fill`, holding `content`.
fn table(fill: &str, width: u32, trpr: &str, content: &str) -> String {
    let nil = ["top", "left", "bottom", "right", "insideH", "insideV"].map(|e| format!(r#"<w:{e} w:val="nil"/>"#)).concat();
    format!(
        r#"<w:tbl><w:tblPr><w:tblW w:w="{width}" w:type="dxa"/><w:tblInd w:w="0" w:type="dxa"/><w:tblBorders>{nil}</w:tblBorders><w:tblLayout w:type="fixed"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tblGrid><w:gridCol w:w="{width}"/></w:tblGrid><w:tr>{trpr}<w:tc><w:tcPr><w:tcW w:w="{width}" w:type="dxa"/><w:shd w:val="clear" w:color="auto" w:fill="{fill}"/></w:tcPr>{content}</w:tc></w:tr></w:tbl>"#
    )
}

/// Two lines of 12 pt text `word one`, `word two` on an exact 6 pt line spacing: their glyphs reach outside the lines.
fn tight_lines(word: &str) -> String {
    [1, 2]
        .map(|k| format!(r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="120" w:lineRule="exact"/></w:pPr><w:r><w:rPr><w:sz w:val="24"/></w:rPr><w:t>{word} {k} gjpqy</w:t></w:r></w:p>"#))
        .concat()
}

/// A floating text box anchored in its run, 3 in wide and 1 in tall, 1 in right of the column and 4 in below the paragraph (below
/// the body table),
/// holding `content`.
fn text_box(content: &str) -> String {
    format!(
        r#"<w:r><w:drawing><wp:anchor behindDoc="0" distT="0" distB="0" distL="0" distR="0"><wp:positionH relativeFrom="column"><wp:posOffset>914400</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>3657600</wp:posOffset></wp:positionV><wp:extent cx="2743200" cy="914400"/><wp:wrapNone/><a:graphic><a:graphicData uri="{NS_WPS}"><wps:wsp><wps:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/></wps:spPr><wps:txbx><w:txbxContent>{content}</w:txbxContent></wps:txbx><wps:bodyPr lIns="91440" tIns="45720" rIns="91440" bIns="45720"/></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r>"#
    )
}

/// An inline chart 2 in wide and 1.5 in tall (its part is `rIdChart`).
fn inline_chart() -> String {
    format!(
        r#"<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="1828800" cy="1371600"/><wp:docPr id="9" name="Chart 1"/><a:graphic><a:graphicData uri="{NS_CHART}"><c:chart r:id="rIdChart"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
    )
}

/// A clustered column chart of one series with three values.
fn chart_part() -> String {
    let cats: String = ["Q1", "Q2", "Q3"].iter().enumerate().map(|(i, v)| format!(r#"<c:pt idx="{i}"><c:v>{v}</c:v></c:pt>"#)).collect();
    let values: String = ["4.3", "2.5", "3.5"].iter().enumerate().map(|(i, v)| format!(r#"<c:pt idx="{i}"><c:v>{v}</c:v></c:pt>"#)).collect();
    let series = format!(
        r#"<c:ser><c:idx val="0"/><c:order val="0"/><c:tx><c:strRef><c:f>Sheet1!A</c:f><c:strCache><c:ptCount val="1"/><c:pt idx="0"><c:v>North</c:v></c:pt></c:strCache></c:strRef></c:tx><c:cat><c:strRef><c:f>Sheet1!A</c:f><c:strCache><c:ptCount val="3"/>{cats}</c:strCache></c:strRef></c:cat><c:val><c:numRef><c:f>Sheet1!B</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val="3"/>{values}</c:numCache></c:numRef></c:val></c:ser>"#
    );
    let axes = r#"<c:catAx><c:axId val="1"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="b"/></c:catAx><c:valAx><c:axId val="2"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="l"/><c:majorGridlines/><c:crossBetween val="between"/></c:valAx>"#;
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><c:chartSpace xmlns:c="{NS_CHART}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="{R_NS}"><c:chart><c:autoTitleDeleted val="1"/><c:plotArea><c:layout/><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:varyColors val="0"/>{series}<c:gapWidth val="219"/><c:axId val="1"/><c:axId val="2"/></c:barChart>{axes}</c:plotArea></c:chart></c:chartSpace>"#
    )
}

/// The content type of a WordprocessingML part `kind` (`header`, `footer`, `footnotes`, `endnotes`, `settings`).
pub(crate) fn word_content_type(kind: &str) -> String {
    format!("application/vnd.openxmlformats-officedocument.wordprocessingml.{kind}+xml")
}

/// A part a test document adds to its package.
pub(crate) struct Part<'a> {
    /// The package name, under `word/`.
    pub(crate) name: &'a str,
    pub(crate) content_type: String,
    /// The type of the document part's relationship to it: the last segment under the officeDocument relationships namespace
    /// (`header`, `footnotes`, `chart`).
    pub(crate) rel_type: &'a str,
    /// The relationship id the document's XML uses for it.
    pub(crate) rel_id: &'a str,
    pub(crate) xml: String,
}

/// The package `base` (`word/document.xml` its main part) with `document_xml` as its main part, the parts `parts` added with their
/// relationships from the main part and their content types, and `settings`, when given, as `word/settings.xml` (with its
/// relationship and content type when `base` has none).
pub(crate) fn package_with_parts(base: &[u8], document_xml: &str, parts: &[Part<'_>], settings: Option<&str>) -> Vec<u8> {
    let mut package = Package::open(base).unwrap();
    package.set_part("word/document.xml", document_xml.as_bytes().to_vec()).unwrap();
    let mut relationships = String::new();
    let mut overrides = String::new();
    let mut add = |name: &str, content_type: &str, rel_type: &str, rel_id: &str| {
        let target = name.strip_prefix("word/").unwrap_or(name);
        relationships.push_str(&format!(r#"<Relationship Id="{rel_id}" Type="{R_NS}/{rel_type}" Target="{target}"/>"#));
        overrides.push_str(&format!(r#"<Override PartName="/{name}" ContentType="{content_type}"/>"#));
    };
    for part in parts {
        package.set_part(part.name, part.xml.clone().into_bytes()).unwrap();
        add(part.name, &part.content_type, part.rel_type, part.rel_id);
    }
    if let Some(settings) = settings {
        if package.part("word/settings.xml").is_err() {
            add("word/settings.xml", &word_content_type("settings"), "settings", "rIdSettings");
        }
        package.set_part("word/settings.xml", settings.as_bytes().to_vec()).unwrap();
    }
    let rels = String::from_utf8(package.part("word/_rels/document.xml.rels").unwrap().to_vec()).unwrap();
    package.set_part("word/_rels/document.xml.rels", rels.replace("</Relationships>", &format!("{relationships}</Relationships>")).into_bytes()).unwrap();
    let types = String::from_utf8(package.part("[Content_Types].xml").unwrap().to_vec()).unwrap();
    package.set_part("[Content_Types].xml", types.replace("</Types>", &format!("{overrides}</Types>")).into_bytes()).unwrap();
    package.encode().unwrap()
}

/// The laid-out test document (bundled fonts only): page 1 holds a paragraph with a footnote reference and a text box, then a
/// table whose exact 20 pt row holds an inline chart; page 2 a paragraph. Both pages take the default header. The header, the
/// footnote and the text box each hold a one-cell table whose text overflows its cell (see the module documentation).
fn laid_out() -> (RenderScene, Renderer, Assets) {
    let first = format!(
        r#"<w:p><w:r><w:t>BODY one</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r>{}</w:p>"#,
        text_box(&table(BOX_FILL, 3600, "", &tight_lines("BOXCELL")))
    );
    let chart_row = format!(r#"<w:trPr><w:trHeight w:val="{ROW_TWIPS}" w:hRule="exact"/></w:trPr>"#);
    let body_table = table(BODY_FILL, 4320, &chart_row, &format!("<w:p>{}</w:p>", inline_chart()));
    let second = r#"<w:p><w:pPr><w:pageBreakBefore/></w:pPr><w:r><w:t>BODY two</w:t></w:r></w:p>"#;
    let sect = r#"<w:sectPr><w:headerReference w:type="default" r:id="rIdHeader"/><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>"#;
    let document = format!(r#"<w:document {ROOT_NS}><w:body>{first}{body_table}<w:p/>{second}{sect}</w:body></w:document>"#);
    let header = format!(r#"<w:hdr xmlns:w="{W_NS}" xmlns:r="{R_NS}">{}<w:p/></w:hdr>"#, table(HEADER_FILL, 4320, "", &tight_lines("HDRCELL")));
    let footnotes = format!(
        r#"<w:footnotes xmlns:w="{W_NS}" xmlns:r="{R_NS}"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote><w:footnote w:id="1">{}<w:p><w:r><w:t>after the note table</w:t></w:r></w:p></w:footnote></w:footnotes>"#,
        table(NOTE_FILL, 4320, "", &tight_lines("NOTECELL"))
    );
    let parts = [
        Part { name: "word/header1.xml", content_type: word_content_type("header"), rel_type: "header", rel_id: "rIdHeader", xml: header },
        Part { name: "word/footnotes.xml", content_type: word_content_type("footnotes"), rel_type: "footnotes", rel_id: "rIdNotes", xml: footnotes },
        Part {
            name: "word/charts/chart1.xml",
            content_type: "application/vnd.openxmlformats-officedocument.drawingml.chart+xml".into(),
            rel_type: "chart",
            rel_id: "rIdChart",
            xml: chart_part(),
        },
    ];
    let bytes = package_with_parts(&crate::template::blank_package(None, "Clips").unwrap(), &document, &parts, None);
    let assets = Assets::default();
    let asset = assets.put(&bytes, DOCX_MIME).unwrap();
    let renderer = Renderer::bundled_only(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../assets/fonts")).unwrap();
    let scene = {
        let ctx = EngineContext { assets: &assets, renderer: &renderer };
        let artifact = DocxEngine.open(&OpenInput { kind: ArtifactKind::Docx, title: "Clips".into(), asset }, &ctx).unwrap();
        DocxEngine.layout(&artifact, &ctx).unwrap()
    };
    (scene, renderer, assets)
}

/// The box of a primitive.
fn primitive_box(primitive: &Primitive) -> Rect {
    match primitive {
        Primitive::Text { bounds, .. } | Primitive::Shape { bounds, .. } | Primitive::Image { bounds, .. } | Primitive::Path { bounds, .. } => *bounds,
        Primitive::Line { from, to, .. } => Rect { x: from.x.min(to.x), y: from.y.min(to.y), width: (from.x - to.x).abs().max(1), height: (from.y - to.y).abs().max(1) },
    }
}

fn node_of(primitive: &Primitive) -> &str {
    match primitive {
        Primitive::Text { node_id, .. } | Primitive::Shape { node_id, .. } | Primitive::Line { node_id, .. } | Primitive::Image { node_id, .. } | Primitive::Path { node_id, .. } => node_id,
    }
}

fn meets(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}

fn within(inner: Rect, outer: Rect) -> bool {
    inner.x >= outer.x && inner.y >= outer.y && inner.x + inner.width <= outer.x + outer.width && inner.y + inner.height <= outer.y + outer.height
}

/// The rectangle of the cell shaded `fill` on `page`.
fn cell(page: &RenderPage, fill: &str) -> Rect {
    let fill = format!("#{fill}");
    page.primitives
        .iter()
        .find_map(|p| match p {
            Primitive::Shape { bounds, style, .. } if style.fill.eq_ignore_ascii_case(&fill) => Some(*bounds),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{}: no cell shaded {fill}", page.id))
}

/// The clips on `page` of the nodes of the text lines that start with `word`. Each such node has its clip, and every primitive of
/// a clipped node on the page meets it.
fn clips_of_word(page: &RenderPage, word: &str) -> Vec<NodeClip> {
    let nodes: Vec<&str> = page
        .primitives
        .iter()
        .filter_map(|p| match p {
            Primitive::Text { node_id, text, .. } if text.starts_with(word) => Some(node_id.as_str()),
            _ => None,
        })
        .collect();
    assert!(!nodes.is_empty(), "{}: no line starts with {word}", page.id);
    let clips: Vec<NodeClip> = page.node_clips.iter().filter(|c| nodes.contains(&c.node_id.as_str())).cloned().collect();
    assert!(!clips.is_empty(), "{}: the lines starting with {word} have no clip", page.id);
    for clip in &clips {
        for primitive in page.primitives.iter().filter(|p| node_of(p) == clip.node_id) {
            assert!(meets(primitive_box(primitive), clip.rect), "{}: clip {:?} of {} misses {:?}", page.id, clip.rect, clip.node_id, primitive_box(primitive));
        }
    }
    clips
}

/// The clips of a part's cell lie on the cell's rectangle as the flow made them (`word_cell_clip`, cell margins 0 above): from
/// the cell's column edge over its width, from its top. A clip that did not move with the part's primitives misses the cell.
pub(crate) fn assert_clip_on_cell(page: &RenderPage, word: &str, fill: &str) {
    let cell = cell(page, fill);
    for clip in clips_of_word(page, word) {
        assert_eq!((clip.rect.x, clip.rect.width, clip.rect.y), (cell.x, cell.width, cell.y), "{}: clip of {word} against its cell {cell:?}", page.id);
        assert!(within(clip.rect, cell), "{}: the clip {:?} of {word} lies inside its cell {cell:?}", page.id, clip.rect);
    }
}

#[test]
fn a_header_moves_its_cell_clips_with_its_primitives_on_every_page() {
    let (scene, _, _) = laid_out();
    assert!(scene.pages.len() >= 2, "{} pages", scene.pages.len());
    for page in &scene.pages[..2] {
        assert_clip_on_cell(page, "HDRCELL", HEADER_FILL);
        // The header lies in the top margin: its clip was moved there from the part's own page.
        let clip = clips_of_word(page, "HDRCELL")[0].rect;
        assert!(clip.y > 0 && clip.y < 72 * EMU_PER_PT, "{}: header clip at {} EMU", page.id, clip.y);
    }
    assert_eq!(clips_of_word(&scene.pages[0], "HDRCELL"), clips_of_word(&scene.pages[1], "HDRCELL"), "each page has the header's clips");
}

#[test]
fn a_footnote_moves_its_cell_clips_with_its_lines() {
    let (scene, _, _) = laid_out();
    let page = &scene.pages[0];
    assert_clip_on_cell(page, "NOTECELL", NOTE_FILL);
    // The note area is at the bottom of the page. The template's settings give compatibility mode 15 (record 210), so a table
    // without a left border or indent starts at the margin (word-layout-model.md §4.6, record 205): the clip starts there.
    let clip = clips_of_word(page, "NOTECELL")[0].rect;
    assert!(clip.y > page.size.height / 2, "the footnote clip is in the note area at the page's foot ({} EMU)", clip.y);
    assert!((clip.x - 72 * EMU_PER_PT).abs() <= EMU_PER_PT, "the footnote clip starts at the left margin ({} EMU)", clip.x);
}

#[test]
fn a_text_box_moves_its_cell_clips_with_its_text() {
    let (scene, _, _) = laid_out();
    let page = &scene.pages[0];
    let cell = cell(page, BOX_FILL);
    // The box's own clip (record 207) also takes the lines whose glyphs rise above the box's top inset, where the cell starts. It
    // spans the box (no outline: from the box's edges), wider than the cell; the cell's clips lie on the cell.
    let (on_cell, on_box): (Vec<NodeClip>, Vec<NodeClip>) = clips_of_word(page, "BOXCELL").into_iter().partition(|c| c.rect.width == cell.width);
    assert!(!on_cell.is_empty(), "the cell clips its lines that reach outside it");
    for clip in &on_cell {
        assert_eq!((clip.rect.x, clip.rect.y), (cell.x, cell.y), "{}: clip of BOXCELL against its cell {cell:?}", page.id);
        assert!(within(clip.rect, cell), "{}: the clip {:?} of BOXCELL lies inside its cell {cell:?}", page.id, clip.rect);
    }
    for clip in &on_box {
        let r = clip.rect;
        assert!(r.x < cell.x && r.x + r.width > cell.x + cell.width && r.y == cell.y, "{}: the box clip {r:?} spans the cell {cell:?} from its top", page.id);
    }
    // The box is 1 in right of the column (the left margin, 1 in) plus its 0.1 in inset: the clip moved across with the text.
    let clip = on_cell[0].rect;
    assert!(clip.x >= 2 * 72 * EMU_PER_PT, "the text box clip moved right with the box ({} EMU)", clip.x);
}

/// The inline chart's placeholder reaches below its exact row (1.5 in in a 20 pt row): the flow clips its run, and the chart drawn
/// over the placeholder keeps the run's id (`chart::paint`), so the clip cuts the chart at the row's height. Below the row's
/// height nothing of the chart is dark over the cell's width; without the clip the chart's bars and axis are drawn there.
#[test]
fn an_inline_chart_in_an_exact_row_keeps_the_clip_of_its_run() {
    let (scene, renderer, assets) = laid_out();
    let page = &scene.pages[0];
    let cell = cell(page, BODY_FILL);
    let clip = page
        .node_clips
        .iter()
        .find(|c| page.primitives.iter().any(|p| node_of(p) == c.node_id && matches!(p, Primitive::Path { .. } | Primitive::Line { .. })))
        .expect("the chart's run has a clip");
    assert!(!page.primitives.iter().any(|p| node_of(p) == clip.node_id && matches!(p, Primitive::Image { .. })), "the chart replaced its placeholder");
    let chart: Vec<Rect> = page.primitives.iter().filter(|p| node_of(p) == clip.node_id).map(primitive_box).collect();
    assert!(chart.len() > 1, "the chart is drawn as several primitives of its run");
    assert!(chart.iter().any(|b| !within(*b, clip.rect)), "the chart reaches outside the clip");
    let row = ROW_TWIPS * EMU_PER_PT / 20;
    assert_eq!((clip.rect.x, clip.rect.width, clip.rect.y + clip.rect.height), (cell.x, cell.width, cell.y + row), "the clip ends at the row top + 20 pt");
    // 144 dpi: 2 px per pt. From one pixel below the clip's end to 40 pt below it, over the cell's width.
    let dark = |scene: &RenderScene| -> usize {
        let mut one = scene.clone();
        one.pages.truncate(1);
        let area = Rect { x: cell.x, y: clip.rect.y + clip.rect.height + EMU_PER_PT, width: cell.width, height: 40 * EMU_PER_PT };
        let pixels = renderer.raster_region(&one, &RenderProfile { dpi: 144, transparent: false }, Some(area), &assets).expect("the page draws");
        pixels
            .rgba_premultiplied
            .chunks(4)
            .filter(|p| 0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2]) < 128.0)
            .count()
    };
    assert_eq!(dark(&scene), 0, "dark pixels of the chart below the row's height");
    let mut unclipped = scene.clone();
    unclipped.pages[0].node_clips.retain(|c| c.node_id != clip.node_id);
    assert!(dark(&unclipped) > 0, "without the clip the chart is drawn below the row (the check would not see a missing clip)");
}
