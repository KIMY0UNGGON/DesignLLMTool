//! The text columns and the right paragraph margin of HWP files (docs/office/hangul-columns-margin-model.md). Hangul drew the nine cases
//! it was given as HWP too as it drew the HWPX files; the names and numbers (pt) are those of the measured cases. The readers of the two
//! formats differ, the layout does not: crates/formats/hwpx/src/columns_margin_tests.rs has the other cases.
use designllm_contracts::{EngineAdapter, FlowBlock, Operation, Primitive, RenderPage, RenderScene, TextRange};
use rhwp::model::control::Control;
use rhwp::model::document::Document;
use rhwp::model::footnote::FootnotePlacement;
use rhwp::model::page::{ColumnDef, ColumnDirection, ColumnType};
use rhwp::model::paragraph::{ColumnBreakType, Paragraph};

use crate::paragraph_keys_tests::Product;

/// A document of the page story matrix: A4, a text area from (85.04, 90) of 435.2 × 685.86 pt, 10 pt text with lines 16 pt apart.
const BASE: &[u8] = include_bytes!("../../hwpx/tests/fixtures/page_stories/para_left.hwpx");
const LEFT: f64 = 85.04;

/// The HWP file of `count` paragraphs `P00`, `P01` and so on. `zones` has the paragraphs with a column definition; `edit` changes the
/// document.
fn file(count: usize, zones: &[(usize, ColumnDef)], edit: impl Fn(&mut Document)) -> Vec<u8> {
    let mut document = crate::convert::read_hwpx(BASE).unwrap();
    let section = &mut document.sections[0];
    let first = section.paragraphs[0].clone();
    section.paragraphs = (0..count).map(|n| {
        let mut p = Paragraph { para_shape_id: 0, style_id: 0, char_shapes: first.char_shapes[..1].to_vec(), ..Paragraph::default() };
        // The first paragraph keeps the section definition.
        p.controls = first.controls.iter().filter(|control| n == 0 && matches!(control, Control::SectionDef(_))).cloned().collect();
        if let Some((_, zone)) = zones.iter().find(|zone| zone.0 == n) {
            p.controls.push(Control::ColumnDef(zone.clone()));
        }
        // Each control takes eight characters of the stored text.
        let before = 8 * p.controls.len() as u32;
        p.text = format!("P{n:02}");
        p.char_offsets = (0..p.text.len() as u32).map(|k| before + k).collect();
        p.char_count = before + p.text.len() as u32 + 1;
        p
    }).collect();
    edit(&mut document);
    let bytes = rhwp::serializer::serialize_hwp_with_report(&document).unwrap().into_bytes();
    crate::compressed::add_trailers(bytes).unwrap()
}

fn equal(count: u16, spacing: i16) -> ColumnDef {
    ColumnDef { column_count: count, same_width: true, spacing, ..ColumnDef::default() }
}

fn scene(bytes: &[u8]) -> RenderScene {
    let product = Product::new();
    product.engine.layout(&product.open(bytes), &product.ctx()).unwrap()
}

fn pt(emu: i64) -> f64 {
    emu as f64 / 12_700.0
}

#[track_caller]
fn expect(scene: &RenderScene, text: &str, page: usize, x: f64, baseline: f64) {
    let found: Vec<(usize, f64, f64)> = scene.pages.iter().enumerate().flat_map(|(n, page)| {
        page.primitives.iter().filter_map(move |p| match p {
            Primitive::Text { origin, text: drawn, .. } if drawn == text => Some((n + 1, pt(origin.x), pt(origin.y))),
            _ => None,
        })
    }).collect();
    assert!(found.len() == 1 && found[0].0 == page && (found[0].1 - x).abs() < 0.25 && (found[0].2 - baseline).abs() < 0.25, "{text}: {found:?}, Hangul ({page}, {x}, {baseline})");
}

fn upright(page: &RenderPage) -> Vec<(f64, f64, f64, String, i64)> {
    page.primitives.iter().filter_map(|p| match p {
        Primitive::Line { from, to, style, .. } if from.x == to.x => Some((pt(from.x), pt(from.y), pt(to.y), style.stroke.clone(), style.stroke_width)),
        _ => None,
    }).collect()
}

#[test]
fn columns_are_laid_out_as_in_the_hwpx_file() {
    // col/equal/2-1134, col/equal/3-2268
    let two = scene(&file(100, &[(0, equal(2, 1134))], |_| {}));
    expect(&two, "P43", 1, 308.31, 98.52);
    expect(&two, "P86", 2, LEFT, 98.52);
    expect(&scene(&file(50, &[(0, equal(3, 2268))], |_| {})), "P43", 1, 237.67, 98.52);
    // col/widths/fit: shares of the text area.
    let fit = ColumnDef { column_count: 2, widths: vec![14000, 16768], gaps: vec![2000, 0], proportional_widths: true, ..ColumnDef::default() };
    expect(&scene(&file(50, &[(0, fit)], |_| {})), "P43", 1, 297.54, 98.52);
    // col/layout/right, col/layout/mirror
    for (direction, one, two) in [(ColumnDirection::RightToLeft, 308.4, 308.4), (ColumnDirection::Mirror, LEFT, 308.4)] {
        let scene = scene(&file(100, &[(0, ColumnDef { direction, ..equal(2, 1134) })], |_| {}));
        expect(&scene, "P00", 1, one, 98.52);
        expect(&scene, "P86", 2, two, 98.52);
    }
}

#[test]
fn column_breaks_and_zones() {
    let broken = |at: &'static [usize]| move |document: &mut Document| at.iter().for_each(|&n| document.sections[0].paragraphs[n].column_type = ColumnBreakType::Column);
    // col/break/first, col/break/last, col/break/one-column
    expect(&scene(&file(20, &[(0, equal(2, 1134))], broken(&[10]))), "P10", 1, 308.4, 98.52);
    expect(&scene(&file(20, &[(0, equal(2, 1134))], broken(&[5, 10]))), "P10", 2, LEFT, 98.52);
    expect(&scene(&file(20, &[(0, equal(1, 0))], broken(&[10]))), "P10", 2, LEFT, 98.52);
    // col/mid/short
    let zones = [(0, equal(1, 0)), (10, equal(2, 1134)), (20, equal(1, 0))];
    let short = scene(&file(22, &zones, |_| {}));
    expect(&short, "P10", 1, LEFT, 263.88);
    expect(&short, "P15", 1, 308.4, 263.88);
    expect(&short, "P20", 1, LEFT, 349.2);
    // col/mid/break
    expect(&scene(&file(21, &zones, broken(&[16]))), "P20", 1, LEFT, 365.16);
    // z2/space/3000
    expect(&scene(&file(8, &[(0, equal(1, 0)), (4, equal(2, 1134))], |document| {
        document.sections[0].section_def.column_spacing = 3000;
        for control in &mut document.sections[0].paragraphs[0].controls {
            if let Control::SectionDef(def) = control { def.column_spacing = 3000; }
        }
    })), "P04", 1, LEFT, 186.48);
    // col/type/balanced_newspaper/20, col/type/parallel/break
    expect(&scene(&file(20, &[(0, ColumnDef { column_type: ColumnType::Distribute, ..equal(2, 1134) })], |_| {})), "P10", 1, 308.4, 98.52);
    expect(&scene(&file(10, &[(0, ColumnDef { column_type: ColumnType::Parallel, ..equal(2, 1134) })], broken(&[4, 7]))), "P07", 1, LEFT, 167.88);
}

#[test]
fn a_line_between_columns() {
    // col/line/half
    let lined = ColumnDef { separator_type: 1, separator_width: 6, separator_color: 0x0000FF, ..equal(2, 1134) };
    let lines = upright(&scene(&file(20, &[(0, lined)], |_| {})).pages[0]);
    assert_eq!(lines.len(), 1, "{lines:?}");
    let (x, top, bottom, color, width) = &lines[0];
    assert!((x - 302.64).abs() < 0.25 && (top - 90.0).abs() < 0.25 && (bottom - 404.0).abs() < 0.25, "{lines:?}");
    assert_eq!((color.to_uppercase().as_str(), *width), ("#FF0000", 14_400));
}

#[test]
fn note_places_are_read() {
    use designllm_flow::NotePlace;
    let places = [FootnotePlacement::EachColumn, FootnotePlacement::BelowText, FootnotePlacement::RightColumn].map(crate::columns::note_place);
    assert_eq!(places, [NotePlace::EachColumn, NotePlace::Merged, NotePlace::RightMost]);
}

/// The file of `rm/2000` and of `rm/neg1000`: `P01` has the margin `right` (HWPUNIT).
fn with_right_margin(right: i32) -> Vec<u8> {
    file(3, &[(0, equal(1, 0))], |document| {
        let mut shape = document.doc_info.para_shapes[0].clone();
        // HWP stores the margins of a paragraph doubled.
        shape.margin_right = right * 2;
        document.doc_info.para_shapes.push(shape);
        let id = document.doc_info.para_shapes.len() as u16 - 1;
        let p = &mut document.sections[0].paragraphs[1];
        p.para_shape_id = id;
        p.text = "가나다라 ".repeat(40).trim_end().to_string();
        p.char_offsets = (0..p.text.chars().count() as u32).collect();
        p.char_count = p.char_offsets.len() as u32 + 1;
    })
}

#[test]
fn the_right_margin_narrows_the_lines() {
    for (right, edge) in [(0, 520.24), (2000, 500.24), (-1000, 530.24)] {
        let scene = scene(&with_right_margin(right));
        let mut rows = std::collections::BTreeMap::new();
        for primitive in &scene.pages[0].primitives {
            let Primitive::Text { origin, shaped, .. } = primitive else { continue };
            let row = rows.entry(origin.y).or_insert(0);
            *row = (origin.x + shaped.size.width).max(*row);
        }
        // `P00`, the lines of `P01`, `P02`; the last line of a paragraph is not justified.
        let rows: Vec<f64> = rows.into_values().map(pt).collect();
        assert!(rows.len() > 5 && rows[1..rows.len() - 2].iter().all(|row| (row - edge).abs() < 0.25), "{right}: {rows:?}");
        let opened = Product::new().open(&with_right_margin(right)).diagnostics;
        assert!(scene.diagnostics.iter().chain(&opened).all(|d| d.code != "hwp_paragraph_margin_not_rendered"), "the margin is drawn");
    }
}

/// The writer cannot store a right indent of the document model: the margin must not come in there, and the file keeps its own. The same
/// holds for the columns.
#[test]
fn margins_and_columns_stay_in_the_file() {
    let product = Product::new();
    let bytes = with_right_margin(2000);
    let artifact = product.open(&bytes);
    let designllm_contracts::ArtifactBody::Flow(body) = &artifact.body else { panic!("a flow document") };
    let FlowBlock::Paragraph(p) = &body.sections[0].blocks[1] else { panic!() };
    assert_eq!(p.format.right_indent, crate::project::hu(2000));
    assert_eq!(product.save(&artifact), bytes, "an unedited document keeps its bytes");

    let zones = [(0, equal(1, 0)), (10, equal(2, 1134)), (20, equal(1, 0))];
    for (bytes, block) in [(bytes, 1), (file(22, &zones, |document| document.sections[0].paragraphs[16].column_type = ColumnBreakType::Column), 10)] {
        let artifact = product.open(&bytes);
        let designllm_contracts::ArtifactBody::Flow(body) = &artifact.body else { panic!("a flow document") };
        let FlowBlock::Paragraph(p) = &body.sections[0].blocks[block] else { panic!("a paragraph") };
        let edit = Operation::ReplaceText { range: TextRange { paragraph_id: p.id.clone(), start: 0, end: 0 }, text: "!".into() };
        let saved = product.save(&product.apply(&artifact, vec![edit]).unwrap());
        let shape = |bytes: &[u8]| {
            let core = crate::edit::open_core(bytes).unwrap();
            let document = core.document();
            let margins: Vec<i32> = document.sections[0].paragraphs.iter().map(|p| document.doc_info.para_shapes[usize::from(p.para_shape_id)].margin_right).collect();
            let breaks: Vec<bool> = document.sections[0].paragraphs.iter().map(|p| p.column_type == ColumnBreakType::Column).collect();
            let columns: Vec<(usize, u16, i16)> = document.sections[0].paragraphs.iter().enumerate().flat_map(|(n, p)| {
                p.controls.iter().filter_map(move |c| if let Control::ColumnDef(d) = c { Some((n, d.column_count, d.spacing)) } else { None })
            }).collect();
            (margins, breaks, columns)
        };
        assert_eq!(shape(&saved), shape(&bytes));
    }
}
