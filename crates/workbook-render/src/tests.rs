//! Layout tests. A stub renderer gives every glyph half an em of advance, so widths are easy to predict:
//! at 11 pt one character is 5.5 pt wide.

use crate::{charts, layout, select_pages, LayoutOptions};
use designllm_contracts::{
    AssetStore, DltError, DltResult, EncodedOutput, GlyphMetric, HitTestResult, Point, Primitive, Rect, RenderPage, RenderProfile,
    RenderProvider, RenderScene, ShapedText, Size, Style, TextPosition, TextRange, WorkbookCell, WorkbookPageSetup,
    Worksheet,
};
use std::collections::{BTreeMap, BTreeSet};

struct Stub;

impl RenderProvider for Stub {
    fn shape_text(&self, text: &str, style: &Style) -> DltResult<ShapedText> {
        let em = style.font_size;
        let chars = text.chars().count() as i64;
        let ascent = em * 9 / 10;
        let descent = em / 5;
        Ok(ShapedText { win_descent: 0, east_asian_line: 0, east_asian_depth: 0, scripts: None, east_asian_spacing: Vec::new(),
            size: Size { width: chars * em / 2, height: ascent + descent },
            baseline: ascent,
            ascent,
            descent,
            line_gap: 0,
            cap_height: em * 7 / 10,
            glyphs: Vec::new(),
            caret_x: Vec::new(),
            grapheme_rects: Vec::new(),
            fonts_used: Vec::new(),
            missing_glyphs: Vec::new(),
        })
    }

    fn encode(&self, _scene: &RenderScene, _format: &str, _profile: &RenderProfile, _assets: &dyn AssetStore) -> DltResult<EncodedOutput> {
        Err(DltError::unsupported("the stub renderer does not encode"))
    }

    fn font_catalog_fingerprint(&self) -> String {
        "stub".into()
    }

    fn available_fonts(&self) -> Vec<String> {
        Vec::new()
    }

    fn hit_test(&self, _page: &RenderPage, _point: Point) -> DltResult<Option<HitTestResult>> {
        Ok(None)
    }

    fn caret_rect(&self, _page: &RenderPage, _position: &TextPosition) -> DltResult<Rect> {
        Err(DltError::unsupported("the stub renderer has no carets"))
    }

    fn selection_rects(&self, _page: &RenderPage, _range: &TextRange) -> DltResult<Vec<Rect>> {
        Ok(Vec::new())
    }
}

fn sheet(name: &str) -> Worksheet {
    Worksheet {
        name: name.into(),
        sheet_kind: None,
        visible: true,
        very_hidden: false,
        rows: 0,
        columns: 0,
        cells: BTreeMap::new(),
        notes: BTreeMap::new(),
        threads: BTreeMap::new(),
        merges: Vec::new(),
        column_widths: Vec::new(),
        row_heights: BTreeMap::new(),
        frozen_panes: None,
        default_column_width: None,
        default_row_height: None,
        hidden_rows: BTreeSet::new(),
        auto_filter: None,
        normal_font_family: None,
        normal_font_size: None,
        page_setup: None,
        conditional_formats: Vec::new(),
        data_validations: Vec::new(),
        tables: Vec::new(),
        drawings: Vec::new(),
        pivot_tables: Vec::new(),
        show_grid_lines: true,
        show_headers: true,
        zoom_scale: None,
        split_panes: None,
        cell_styles: Vec::new(),
        ignored_errors: Vec::new(),
    }
}

fn text_cell(display: &str) -> WorkbookCell {
    WorkbookCell {
        unlocked: false,
        input: display.into(),
        display: display.into(),
        bold: false,
        italic: false,
        color: None,
        fill: None,
        number_format: String::new(),
        font_family: String::new(),
        font_size: 0.0,
        underline: false,
        underline_kind: None,
        value_kind: Some("text".into()),
        numeric_value: None,
        strikethrough: false,
        align: "general".into(),
        vertical_align: String::new(),
        wrap: false,
        indent: 0,
        text_rotation: 0,
        border: serde_json::Value::Null,
    }
}

fn number_cell(display: &str, value: f64) -> WorkbookCell {
    WorkbookCell { value_kind: Some("number".into()), numeric_value: Some(value), ..text_cell(display) }
}

/// Column 1 with the stored OOXML width `stored`. The model keeps the displayed width (stored minus the Calibri padding).
fn column(stored: f64) -> designllm_contracts::WorkbookColumnWidth {
    designllm_contracts::WorkbookColumnWidth { min: 1, max: 1, width: stored - 5.0 / 7.0, hidden: false }
}

/// Texts of the text primitives on a page, in drawing order.
fn texts(page: &RenderPage) -> Vec<String> {
    page.primitives
        .iter()
        .filter_map(|p| match p {
            Primitive::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn layout_one(ws: &Worksheet) -> Vec<RenderPage> {
    layout(std::slice::from_ref(ws), &Stub, &LayoutOptions::default()).expect("layout").pages
}

#[test]
fn column_letters_map_to_one_based_indices() {
    use crate::a1::column_index;
    assert_eq!(column_index("A"), Some(1));
    assert_eq!(column_index("Z"), Some(26));
    assert_eq!(column_index("AA"), Some(27));
    assert_eq!(column_index("XFD"), Some(16_384));
    assert_eq!(column_index("XFE"), None);
}

#[test]
fn a_default_column_prints_at_the_measured_device_width_and_a_range_parses_with_a_sheet_prefix() {
    use crate::{parse_range, Span};
    let font = designllm_contracts::workbook_metrics::print_metrics("Malgun Gothic", 11.0, Some(17.0));
    let default_pt = designllm_contracts::workbook_metrics::column_device_px(font.default_width, &font) * crate::geometry::DEVICE_PT;
    assert!((default_pt - 53.04).abs() < 1e-9);
    assert_eq!(parse_range("Sheet1!$B$2:$D$5"), Some(Span { r0: 2, r1: 5, c0: 2, c1: 4 }));
}

#[test]
fn a_number_too_wide_for_its_cell_shows_number_signs() {
    let mut ws = sheet("S");
    ws.column_widths.push(column(3.0));
    ws.cells.insert("A1".into(), number_cell("1234567", 1_234_567.0));
    let pages = layout_one(&ws);
    assert_eq!(texts(&pages[0]), vec!["##".to_string()]);
}

#[test]
fn text_spills_into_blank_neighbours_and_is_cut_at_a_filled_one() {
    let mut blank_right = sheet("S");
    blank_right.column_widths.push(column(3.0));
    blank_right.cells.insert("A1".into(), text_cell("abcdefghijklmnop"));
    // An empty B1 keeps column B inside the used range. The text runs past B into the blank column C, and the print range
    // takes the columns the overflow reaches (Excel 16, H05), so the whole text prints.
    blank_right.cells.insert("B1".into(), text_cell(""));
    assert_eq!(texts(&layout_one(&blank_right)[0]), vec!["abcdefghijklmnop".to_string()]);

    let mut filled_right = blank_right.clone();
    filled_right.cells.insert("B1".into(), text_cell("x"));
    // B1 holds a value, so the text stays in A and 12.75 pt fits 2 characters.
    assert_eq!(texts(&layout_one(&filled_right)[0]), vec!["ab".to_string(), "x".to_string()]);
}

#[test]
fn wrapped_text_breaks_at_spaces_into_lines() {
    let mut ws = sheet("S");
    ws.column_widths.push(column(10.0));
    ws.row_heights.insert("1".into(), 60.0);
    let mut cell = text_cell("alpha beta gamma");
    cell.wrap = true;
    ws.cells.insert("A1".into(), cell);
    assert_eq!(texts(&layout_one(&ws)[0]), vec!["alpha", "beta", "gamma"]);
}

#[test]
fn wrapped_lines_that_do_not_fit_the_row_are_clipped() {
    let mut ws = sheet("S");
    ws.column_widths.push(column(10.0));
    let mut cell = text_cell("alpha beta gamma");
    cell.wrap = true;
    ws.cells.insert("A1".into(), cell);
    // Excel shows the first ceil(inner height / line height) lines (cal_clip). A 15 pt row holds fewer lines than the
    // three the column wraps to, so the shown lines are a prefix of them and fewer than all three.
    let shown = texts(&layout_one(&ws)[0]);
    assert!(!shown.is_empty() && shown.len() < 3, "shown {shown:?}");
    assert_eq!(shown[0], "alpha");
}

#[test]
fn indent_moves_left_aligned_text_and_rotation_adds_a_node_transform() {
    let mut ws = sheet("S");
    ws.column_widths.push(column(10.0));
    let mut indented = text_cell("x");
    indented.align = "left".into();
    indented.indent = 2;
    ws.cells.insert("A1".into(), indented);
    let page = &layout_one(&ws)[0];
    let x_of = |page: &designllm_contracts::RenderPage| match &page.primitives[0] {
        designllm_contracts::Primitive::Text { bounds, .. } => bounds.x,
        other => panic!("expected text, got {other:?}"),
    };
    let mut plain = text_cell("x");
    plain.align = "left".into();
    ws.cells.insert("A1".into(), plain);
    let plain_x = x_of(&layout_one(&ws)[0]);
    assert!(x_of(page) > plain_x, "an indent moves the text right");
    let mut turned = text_cell("x");
    turned.text_rotation = 90;
    ws.cells.insert("A1".into(), turned);
    let rotated = &layout_one(&ws)[0];
    assert_eq!(rotated.node_transforms.len(), 1);
    assert_eq!(rotated.node_transforms[0].rotation_millidegrees, -90_000, "text turned up is turned back clockwise by 90 degrees");
}

#[test]
fn print_break_reserves_the_grid_edges_above_and_below_the_rows() {
    let mut ws = sheet("Data");
    ws.normal_font_family = Some("Gulim".into());
    ws.normal_font_size = Some(9.0);
    ws.row_heights.insert("1".into(), 30.0);
    ws.row_heights.insert("2".into(), 30.0);
    for row in 1..=65 {
        ws.cells.insert(format!("A{row}"), text_cell(&row.to_string()));
    }
    let pages = layout_one(&ws);
    assert_eq!(pages.len(), 2);
    assert_eq!(texts(&pages[0]).last().unwrap(), "61");
    assert_eq!(texts(&pages[1])[0], "62");
}

#[test]
fn a_tall_sheet_splits_at_100_percent_and_fits_on_one_page_when_asked() {
    let mut ws = sheet("S");
    for row in 1..=60 {
        ws.cells.insert(format!("A{row}"), text_cell("x"));
    }
    // 60 rows of 15 pt are 900 pt; A4 has 733.9 pt between the margins.
    assert_eq!(layout_one(&ws).len(), 2);

    ws.page_setup = Some(WorkbookPageSetup { fit_to_page: true, fit_to_width: 1, fit_to_height: 1, ..WorkbookPageSetup::default() });
    assert_eq!(layout_one(&ws).len(), 1);
}

#[test]
fn page_indices_run_across_sheets_and_selection_keeps_the_order_asked() {
    let mut first = sheet("One");
    first.cells.insert("A1".into(), text_cell("a"));
    let mut second = sheet("Two");
    second.cells.insert("A1".into(), text_cell("b"));
    let scene = layout(&[first, second], &Stub, &LayoutOptions::default()).expect("layout");
    let indices: Vec<u32> = scene.pages.iter().map(|p| p.page_index).collect();
    assert_eq!(indices, vec![0, 1]);
    let picked = select_pages(&scene, Some(&[1, 0]));
    assert_eq!(picked.pages.iter().map(|p| p.page_index).collect::<Vec<_>>(), vec![1, 0]);
}

#[test]
fn scale_audit_selecting_one_page_of_a_long_workbook_preserves_the_scene() {
    let mut ws = sheet("One");
    ws.cells.insert("A1".into(), text_cell("a"));
    let mut scene = layout(&[ws], &Stub, &LayoutOptions::default()).unwrap();
    scene.metadata.insert("source".into(), "book".into());
    scene.pages = (0..10_000).map(|page_index| RenderPage { page_index, ..scene.pages[0].clone() }).collect();
    let picked = select_pages(&scene, Some(&[9999]));
    assert_eq!(picked.pages.len(), 1);
    assert_eq!(picked.pages[0].page_index, 9999);
    assert_eq!(picked.metadata, scene.metadata);
    assert_eq!(picked.font_fingerprint, scene.font_fingerprint);
    let repeated = select_pages(&picked, Some(&[9999, 0, 9999]));
    assert_eq!(repeated.pages.len(), 2);
}

#[test]
fn a_hidden_sheet_and_an_empty_sheet_print_nothing() {
    let mut hidden = sheet("Hidden");
    hidden.visible = false;
    hidden.cells.insert("A1".into(), text_cell("x"));
    assert!(layout_one(&hidden).is_empty());
    assert!(layout_one(&sheet("Empty")).is_empty());
}

#[test]
fn separate_print_areas_have_distinct_pages_in_order_with_continuous_numbers() {
    let mut ws = sheet("Areas");
    for (address, label) in [("A1","TOP"), ("A5","GAP"), ("A8","BOTTOM"), ("D1","OUTSIDE")] {
        ws.cells.insert(address.into(), text_cell(label));
    }
    ws.page_setup = Some(WorkbookPageSetup {
        print_area: Some("A8:B10,A1:B3".into()),
        use_first_page_number: true, first_page_number: 7,
        footer: designllm_contracts::WorkbookHeaderFooter { left: String::new(), center: "&P of &N".into(), right: String::new() },
        ..Default::default()
    });
    let scene = layout(std::slice::from_ref(&ws), &Stub, &LayoutOptions::default()).unwrap();
    assert_eq!(scene.pages.iter().map(|p| texts(p).join("|")).collect::<Vec<_>>(), ["BOTTOM|7 of 2", "TOP|8 of 2"]);
    assert_ne!(scene.pages[0].id, scene.pages[1].id);
    assert_eq!(texts(&select_pages(&scene, Some(&[1])).pages[0])[0], "TOP");
    ws.page_setup.as_mut().unwrap().print_area = Some("A1:B3,#REF!".into());
    assert!(layout(&[ws], &Stub, &LayoutOptions::default()).is_err());
}

#[test]
fn page_numbers_and_totals_run_across_the_sheets_of_one_job() {
    use designllm_contracts::WorkbookHeaderFooter;
    let footer = WorkbookHeaderFooter { left: String::new(), center: "&P of &N".into(), right: String::new() };
    let setup = WorkbookPageSetup { footer, ..WorkbookPageSetup::default() };
    let mut first = sheet("One");
    first.cells.insert("A1".into(), text_cell("a"));
    first.page_setup = Some(setup.clone());
    let mut second = sheet("Two");
    second.cells.insert("A1".into(), text_cell("b"));
    second.page_setup = Some(setup);
    let scene = layout(&[first, second], &Stub, &LayoutOptions::default()).expect("layout");
    let pages: Vec<String> = scene.pages.iter().map(|p| texts(p).join("|")).collect();
    assert_eq!(pages, vec!["a|1 of 2", "b|2 of 2"]);
}

// Drawings (X5-E): placed by their anchors, cut at page edges, shapes printed once.

fn anchor(col: u32, row: u32) -> designllm_contracts::WorkbookAnchor {
    designllm_contracts::WorkbookAnchor { col, col_off: 0, row, row_off: 0 }
}

/// A drawing from the zero-based corner `from` to `to` (both cell corners, no offsets).
fn drawing(from: (u32, u32), to: (u32, u32), kind: designllm_contracts::WorkbookDrawingKind) -> designllm_contracts::WorkbookDrawing {
    designllm_contracts::WorkbookDrawing {
        name: String::new(),
        from: anchor(from.0, from.1),
        to: Some(anchor(to.0, to.1)),
        size_emu: (0, 0),
        flip_h: false,
        flip_v: false,
        kind,
    }
}

/// A sheet of 60 rows with text in column A: it prints on two pages.
fn tall_sheet() -> Worksheet {
    let mut ws = sheet("S");
    for row in 1..=60 {
        ws.cells.insert(format!("A{row}"), text_cell("x"));
    }
    ws
}

/// The node of a drawn object (its id has `-obj`), when the primitive is one.
fn drawn_node(primitive: &Primitive) -> Option<&str> {
    let node = match primitive {
        Primitive::Text { node_id, .. } | Primitive::Shape { node_id, .. } | Primitive::Line { node_id, .. } | Primitive::Image { node_id, .. } => node_id,
        _ => return None,
    };
    node.contains("-obj").then_some(node.as_str())
}

#[test]
fn a_chart_without_a_picture_is_a_bordered_frame_with_its_title() {
    use designllm_contracts::WorkbookDrawingKind;
    let mut ws = tall_sheet();
    ws.drawings.push(drawing((1, 2), (4, 8), WorkbookDrawingKind::Chart { title: "Sales".into(), media: None, part: String::new(), spec: None }));
    let scene = layout(&[ws], &Stub, &LayoutOptions::default()).unwrap();
    assert_eq!(scene.diagnostics[0].code, "WORKBOOK_CHART_PLACEHOLDER");
    let pages = scene.pages;
    let frames = pages.iter().flat_map(|p| p.primitives.iter()).filter(|p| matches!(p, Primitive::Shape { shape, .. } if shape == "rect") && drawn_node(p).is_some()).count();
    assert_eq!(frames, 1);
    assert!(texts(&pages[0]).contains(&"Sales".to_string()));
}

#[test]
fn a_picture_crossing_a_page_break_prints_each_part_on_its_page_and_the_parts_add_up() {
    use designllm_contracts::{AssetRef, PixelRect, WorkbookDrawingKind};
    let mut ws = tall_sheet();
    ws.drawings.push(drawing((0, 45), (2, 55), WorkbookDrawingKind::Picture { media: "xl/media/image1.png".into(), crop: [0.0; 4] }));
    let mut options = LayoutOptions::default();
    let asset = AssetRef { sha256: "00".into(), mime: "image/png".into(), bytes: 1 };
    options.images.insert("xl/media/image1.png".into(), crate::WorkbookImage { asset, width_px: 80, height_px: 100 });
    let pages = layout(std::slice::from_ref(&ws), &Stub, &options).expect("layout").pages;
    assert_eq!(pages.len(), 2);
    let crops: Vec<PixelRect> = pages
        .iter()
        .flat_map(|p| p.primitives.iter())
        .filter_map(|p| match p {
            Primitive::Image { image_crop_pixel_rect: Some(rect), .. } => Some(*rect),
            _ => None,
        })
        .collect();
    assert_eq!(crops.len(), 2, "one piece on each page");
    assert!(crops.iter().all(|r| r.x == 0 && r.width == 80));
    assert_eq!(crops[0].y, 0, "the first piece starts at the top of the picture");
    let total: u32 = crops.iter().map(|r| r.height).sum();
    assert!((i64::from(total) - 100).abs() <= 1, "the pieces add up to the picture: {total} of 100 px");
}

#[test]
fn a_picture_without_its_part_prints_nothing() {
    use designllm_contracts::WorkbookDrawingKind;
    let mut ws = tall_sheet();
    ws.drawings.push(drawing((0, 2), (2, 4), WorkbookDrawingKind::Picture { media: "xl/media/missing.png".into(), crop: [0.0; 4] }));
    let pages = layout_one(&ws);
    assert!(pages.iter().flat_map(|p| p.primitives.iter()).all(|p| !matches!(p, Primitive::Image { .. })));
}

#[test]
fn a_shape_prints_once_on_the_page_of_its_top_left_corner() {
    use designllm_contracts::WorkbookDrawingKind;
    let mut ws = tall_sheet();
    let kind = WorkbookDrawingKind::Shape {
        preset: "rect".into(),
        fill: Some("#FFFF00".into()),
        line: None,
        line_width_emu: 0,
        arrow_end: false,
        text: vec!["Box".into()],
        text_size_pt: 11.0,
        text_color: None,
        bold: false,
        align: "ctr".into(),
        anchor_middle: true,
    };
    ws.drawings.push(drawing((0, 45), (2, 55), kind));
    let pages = layout_one(&ws);
    let shapes = pages.iter().flat_map(|p| p.primitives.iter()).filter(|p| matches!(p, Primitive::Shape { .. }) && drawn_node(p).is_some()).count();
    assert_eq!(shapes, 1, "a shape is printed whole, once");
    let boxes = pages.iter().map(|p| texts(p).iter().filter(|t| *t == "Box").count()).sum::<usize>();
    assert_eq!(boxes, 1);
}

#[test]
fn a_connector_runs_corner_to_corner_and_its_flips_mirror_it() {
    use designllm_contracts::{Point, WorkbookDrawingKind};
    let kind = WorkbookDrawingKind::Shape {
        preset: "straightConnector1".into(),
        fill: None,
        line: Some("#000000".into()),
        line_width_emu: 12_700,
        arrow_end: true,
        text: Vec::new(),
        text_size_pt: 11.0,
        text_color: None,
        bold: false,
        align: "l".into(),
        anchor_middle: false,
    };
    let mut ws = tall_sheet();
    ws.drawings.push(drawing((0, 2), (2, 4), kind.clone()));
    let mut flipped = drawing((0, 2), (2, 4), kind);
    flipped.flip_h = true;
    ws.drawings.push(flipped);
    let pages = layout_one(&ws);
    let lines: Vec<(Point, Point, bool)> = pages[0]
        .primitives
        .iter()
        .filter_map(|p| match p {
            Primitive::Line { from, to, arrow, .. } if drawn_node(p).is_some() => Some((*from, *to, *arrow)),
            _ => None,
        })
        .collect();
    assert_eq!(lines.len(), 2);
    let (from, to, arrow) = lines[0];
    assert!(from.x < to.x && from.y < to.y && arrow, "top-left to bottom-right, with its arrowhead");
    let (from, to, _) = lines[1];
    assert!(from.x > to.x && from.y < to.y, "a horizontal flip runs top-right to bottom-left");
}

#[test]
fn a_drawing_alone_gives_a_printed_page() {
    use designllm_contracts::WorkbookDrawingKind;
    let mut ws = sheet("S");
    ws.drawings.push(drawing((2, 4), (5, 9), WorkbookDrawingKind::Chart { title: String::new(), media: None, part: String::new(), spec: None }));
    let pages = layout_one(&ws);
    assert_eq!(pages.len(), 1);
    assert!(pages[0].primitives.iter().any(|p| matches!(p, Primitive::Shape { .. })));
}

#[test]
fn a_data_bar_is_a_gradient_as_wide_as_its_share_of_the_cell() {
    use designllm_contracts::{WorkbookCfKind, WorkbookCfPoint, WorkbookCfRule, WorkbookConditionalFormat};
    let mut ws = sheet("S");
    for (row, value) in [10.0, 20.0, 30.0, 40.0].into_iter().enumerate() {
        ws.cells.insert(format!("A{}", row + 1), number_cell(&format!("{value}"), value));
    }
    let point = |kind: &str| WorkbookCfPoint { kind: kind.into(), value: String::new(), gte: true };
    let kind = WorkbookCfKind::DataBar { min: point("min"), max: point("max"), color: "#638EC6".into(), show_value: true, options: None };
    ws.conditional_formats.push(WorkbookConditionalFormat {
        ranges: vec!["A1:A4".into()],
        rules: vec![WorkbookCfRule { priority: 1, stop_if_true: false, kind, format: None }],
    });
    let pages = layout_one(&ws);
    // Shares 0, 1/3, 2/3 and 1 of the cell: the lowest value's bar is empty and prints nothing.
    let bars: Vec<(i64, bool)> = pages[0]
        .primitives
        .iter()
        .filter_map(|p| match p {
            Primitive::Shape { node_id, bounds, style, .. } if node_id.contains("databar") => Some((bounds.width, style.gradient.is_some())),
            _ => None,
        })
        .collect();
    assert_eq!(bars.len(), 3, "bars for 20, 30 and 40");
    assert!(bars.iter().all(|(_, gradient)| *gradient), "each bar is a gradient");
    let (w1, w2, w3) = (bars[0].0 as f64, bars[1].0 as f64, bars[2].0 as f64);
    assert!((w2 / w1 - 2.0).abs() < 0.01 && (w3 / w1 - 3.0).abs() < 0.01, "widths 1 : 2 : 3, got {w1} {w2} {w3}");
}

#[test]
fn printed_headings_give_the_column_letters_and_row_numbers() {
    let mut ws = sheet("S");
    ws.cells.insert("B2".into(), text_cell("x"));
    ws.page_setup = Some(WorkbookPageSetup { print_headings: true, ..WorkbookPageSetup::default() });
    let pages = layout_one(&ws);
    let labels = texts(&pages[0]);
    for label in ["A", "B", "1", "2"] {
        assert!(labels.contains(&label.to_string()), "{label} is printed among {labels:?}");
    }
    ws.page_setup = Some(WorkbookPageSetup::default());
    let plain = texts(&layout_one(&ws)[0]);
    assert!(!plain.contains(&"A".to_string()), "no headings unless they are asked for");
}

// X5-F: chart references are read from the current cells.

fn chart_xml(category: &str, value: &str) -> Vec<u8> {
    format!(
        r#"<?xml version="1.0"?><c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:ser><c:idx val="0"/><c:order val="0"/><c:cat><c:strRef><c:f>{category}</c:f></c:strRef></c:cat><c:val><c:numRef><c:f>{value}</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val="4"/><c:pt idx="0"><c:v>1</c:v></c:pt><c:pt idx="1"><c:v>2</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser><c:axId val="1"/><c:axId val="2"/></c:barChart></c:plotArea></c:chart></c:chartSpace>"#
    )
    .into_bytes()
}

#[test]
fn a_chart_reads_its_values_from_the_current_cells_with_blanks_as_gaps_and_text_as_zero() {
    let mut data = sheet("Data");
    data.cells.insert("B2".into(), number_cell("4.5", 4.5));
    data.cells.insert("B3".into(), text_cell("n/a"));
    data.cells.insert("B5".into(), number_cell("7", 7.0));
    let parts = BTreeMap::from([("xl/charts/chart1.xml".to_string(), chart_xml("Data!$A$2:$A$5", "Data!$B$2:$B$5"))]);
    let sheets = [data];
    let source = charts::ChartSource { parts: &parts, sheets: &sheets };
    let chart = charts::drawn_chart(&source, "xl/charts/chart1.xml").expect("the chart is drawn");
    assert_eq!(chart.series[0].values, vec![Some(4.5), Some(0.0), None, Some(7.0)]);
}

#[test]
fn a_quoted_sheet_name_gives_the_categories_and_a_missing_sheet_keeps_the_cached_values() {
    let mut sales = sheet("Sales 2026");
    sales.cells.insert("A2".into(), text_cell("Q1"));
    sales.cells.insert("A3".into(), text_cell("Q2"));
    let parts = BTreeMap::from([
        ("xl/charts/chart1.xml".to_string(), chart_xml("'Sales 2026'!$A$2:$A$3", "Other!$B$2:$B$3")),
    ]);
    let sheets = [sales];
    let source = charts::ChartSource { parts: &parts, sheets: &sheets };
    let chart = charts::drawn_chart(&source, "xl/charts/chart1.xml").expect("the chart is drawn");
    assert_eq!(chart.categories[..2], ["Q1".to_string(), "Q2".to_string()]);
    assert_eq!(chart.series[0].values, vec![Some(1.0), Some(2.0), None, None], "a sheet the workbook lacks keeps the cached values");
}

// X5-F: chart frames for the visual check. Ignored by default; run with `-- --ignored chart_frames`.

struct NoAssets;

impl designllm_contracts::AssetStore for NoAssets {
    fn put(&self, _bytes: &[u8], _mime: &str) -> designllm_contracts::DltResult<designllm_contracts::AssetRef> {
        Err(designllm_contracts::DltError::invalid("no assets in the chart frames"))
    }
    fn read(&self, _asset: &designllm_contracts::AssetRef) -> designllm_contracts::DltResult<Vec<u8>> {
        Err(designllm_contracts::DltError::invalid("no assets in the chart frames"))
    }
    fn lookup(&self, _hash: &str) -> designllm_contracts::DltResult<designllm_contracts::AssetRef> {
        Err(designllm_contracts::DltError::invalid("no assets in the chart frames"))
    }
}

/// A sheet with four quarters and two series, and the chart part written from `spec` over it.
fn chart_fixture(spec: &designllm_contracts::WorkbookChartSpec) -> (Worksheet, BTreeMap<String, Vec<u8>>) {
    let mut ws = sheet("Data");
    ws.cells.insert("B1".into(), text_cell("North"));
    ws.cells.insert("C1".into(), text_cell("South"));
    let rows = [("Q1", 4.3, 2.4), ("Q2", 2.5, 4.4), ("Q3", 3.5, 1.8), ("Q4", 4.5, 2.8)];
    for (i, (label, a, b)) in rows.iter().enumerate() {
        let row = i + 2;
        ws.cells.insert(format!("A{row}"), text_cell(label));
        ws.cells.insert(format!("B{row}"), number_cell(&a.to_string(), *a));
        ws.cells.insert(format!("C{row}"), number_cell(&b.to_string(), *b));
    }
    let cache = designllm_drawingml_chart::write::ChartCache {
        categories: rows.iter().map(|r| r.0.to_string()).collect(),
        series: vec![
            designllm_drawingml_chart::write::SeriesCache { name: "North".into(), values: rows.iter().map(|r| Some(r.1)).collect(), x_values: rows.iter().map(|r| Some(r.1)).collect() },
            designllm_drawingml_chart::write::SeriesCache { name: "South".into(), values: rows.iter().map(|r| Some(r.2)).collect(), x_values: rows.iter().map(|r| Some(r.2)).collect() },
        ],
    };
    let xml = designllm_drawingml_chart::write::write(spec, &cache);
    (ws, BTreeMap::from([("xl/charts/chart1.xml".to_string(), xml.into_bytes())]))
}

/// The printed page of a chart drawn from `spec` over the four quarters of `chart_fixture`.
fn chart_page(spec: &designllm_contracts::WorkbookChartSpec) -> RenderPage {
    let (mut ws, parts) = chart_fixture(spec);
    ws.drawings.push(drawing((0, 6), (8, 24), designllm_contracts::WorkbookDrawingKind::Chart {
        title: String::new(),
        media: None,
        part: "xl/charts/chart1.xml".into(),
        spec: Some(spec.clone()),
    }));
    let options = LayoutOptions { charts: parts, ..LayoutOptions::default() };
    let scene = layout(&[ws], &Stub, &options).expect("layout");
    scene.pages.into_iter().next().expect("a page")
}

fn titled_spec(chart_type: designllm_contracts::WorkbookChartType) -> designllm_contracts::WorkbookChartSpec {
    use designllm_contracts::WorkbookChartSeries;
    designllm_contracts::WorkbookChartSpec {
        chart_type,
        series: vec![WorkbookChartSeries { chart_type: None, name_ref: Some("Data!$B$1".into()), name: None, values: "Data!$B$2:$B$5".into(), x_values: None, color: None }],
        categories: Some("Data!$A$2:$A$5".into()),
        title: None,
        x_axis_title: Some("Quarter".into()),
        y_axis_title: Some("Units".into()),
        legend: None,
        data_labels: false,
    }
}

/// The text primitive that shows `text`: its node and bounds.
fn text_of<'p>(page: &'p RenderPage, text: &str) -> Option<(&'p str, Rect)> {
    page.primitives.iter().find_map(|p| match p {
        Primitive::Text { node_id, bounds, text: shown, .. } if shown == text => Some((node_id.as_str(), *bounds)),
        _ => None,
    })
}

#[test]
fn a_column_charts_value_axis_title_is_turned_up_at_its_left_and_its_category_title_sits_below() {
    let page = chart_page(&titled_spec(designllm_contracts::WorkbookChartType::ColumnClustered));
    let (units_node, units) = text_of(&page, "Units").expect("the value axis title is drawn");
    let turn = page.node_transforms.iter().find(|t| t.node_id == units_node).expect("the value axis title is turned");
    assert_eq!(turn.rotation_millidegrees, -90_000, "read from bottom to top, as Excel's rot=-5400000");
    assert_eq!(turn.bounds, units, "turned about the centre of its own line");
    let (quarter_node, quarter) = text_of(&page, "Quarter").expect("the category axis title is drawn");
    assert!(page.node_transforms.iter().all(|t| t.node_id != quarter_node), "the horizontal title is not turned");
    let (_, q1) = text_of(&page, "Q1").expect("a category label");
    assert!(quarter.y > q1.y, "the category title is below the category labels");
    let (_, zero) = text_of(&page, "0").expect("the zero tick label");
    assert!(units.x + units.width / 2 < zero.x, "the turned title is left of the tick labels");
}

#[test]
fn a_bar_charts_category_title_is_the_turned_one() {
    let page = chart_page(&titled_spec(designllm_contracts::WorkbookChartType::BarClustered));
    let (quarter_node, _) = text_of(&page, "Quarter").expect("the category axis title is drawn");
    assert!(page.node_transforms.iter().any(|t| t.node_id == quarter_node && t.rotation_millidegrees == -90_000));
    let (units_node, _) = text_of(&page, "Units").expect("the value axis title is drawn");
    assert!(page.node_transforms.iter().all(|t| t.node_id != units_node));
}

#[test]
fn a_tall_chart_of_data_up_to_four_and_a_half_ticks_by_half_units() {
    // X10: the S5 comparison (data up to 4.5, Excel drew 0 to 5 by 0.5); the fixture's top value is 4.5.
    let page = chart_page(&designllm_contracts::WorkbookChartSpec { x_axis_title: None, y_axis_title: None, ..titled_spec(designllm_contracts::WorkbookChartType::ColumnClustered) });
    for label in ["0", "0.5", "4.5", "5"] {
        assert!(text_of(&page, label).is_some(), "tick {label} drawn: {:?}", texts(&page));
    }
    assert!(text_of(&page, "5.5").is_none());
}

#[test]
#[ignore = "writes chart frames for the X5-F visual check"]
fn chart_frames() {
    use designllm_contracts::{RenderProfile, WorkbookChartSeries, WorkbookChartSpec, WorkbookChartType};
    let dir = designllm_render::bundled_font_directory().expect("bundled fonts");
    let renderer = designllm_render::Renderer::new(&dir).expect("renderer");
    let out = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/agile/x5/frames"));
    std::fs::create_dir_all(out).unwrap();
    let kinds = [
        ("column_clustered", WorkbookChartType::ColumnClustered),
        ("column_stacked", WorkbookChartType::ColumnStacked),
        ("bar_clustered", WorkbookChartType::BarClustered),
        ("bar_stacked", WorkbookChartType::BarStacked),
        ("line", WorkbookChartType::Line),
        ("area", WorkbookChartType::Area),
        ("area_stacked", WorkbookChartType::AreaStacked),
        ("pie", WorkbookChartType::Pie),
        ("doughnut", WorkbookChartType::Doughnut),
        ("scatter", WorkbookChartType::Scatter),
    ];
    for (name, chart_type) in kinds {
        let scatter = chart_type == WorkbookChartType::Scatter;
        let pie = matches!(chart_type, WorkbookChartType::Pie | WorkbookChartType::Doughnut);
        let series = if pie {
            vec![WorkbookChartSeries { chart_type: None, name_ref: Some("Data!$B$1".into()), name: None, values: "Data!$B$2:$B$5".into(), x_values: None, color: None }]
        } else {
            vec![
                WorkbookChartSeries { chart_type: None, name_ref: Some("Data!$B$1".into()), name: None, values: "Data!$B$2:$B$5".into(), x_values: scatter.then(|| "Data!$B$2:$B$5".to_string()), color: None },
                WorkbookChartSeries { chart_type: None, name_ref: Some("Data!$C$1".into()), name: None, values: "Data!$C$2:$C$5".into(), x_values: scatter.then(|| "Data!$C$2:$C$5".to_string()), color: None },
            ]
        };
        let spec = WorkbookChartSpec {
            chart_type,
            series,
            categories: (!scatter).then(|| "Data!$A$2:$A$5".to_string()),
            title: Some(name.replace('_', " ")),
            x_axis_title: None,
            y_axis_title: Some("Units".into()),
            legend: Some("b".into()),
            data_labels: true,
        };
        let (ws, parts) = chart_fixture(&spec);
        let mut sheet_ws = ws;
        sheet_ws.drawings.push(drawing((0, 6), (8, 24), designllm_contracts::WorkbookDrawingKind::Chart {
            title: String::new(),
            media: None,
            part: "xl/charts/chart1.xml".into(),
            spec: Some(spec.clone()),
        }));
        let options = LayoutOptions { charts: parts, ..LayoutOptions::default() };
        let scene = layout(&[sheet_ws], &renderer, &options).expect("layout");
        assert!(!scene.pages.is_empty(), "{name} lays out a page");
        let bytes = renderer
            .encode_region(&scene, "png", &RenderProfile { dpi: 144, transparent: false }, None, &NoAssets)
            .expect("png")
            .bytes;
        std::fs::write(out.join(format!("c_render_{name}.png")), bytes).unwrap();
    }
}

/// Glyphs with exact advances: one glyph per character, advancing by Arial's unhinted width (`hmtx` units of 2048 per em) at
/// the style's size. Unlike `Stub`, it fills `glyphs`, so the print grid has real advances to place.
struct ExactArial;

impl ExactArial {
    /// Arial `hmtx` widths of the few characters the print-grid tests use.
    fn units(c: char) -> i64 {
        match c {
            'y' => 1024,
            'w' => 1479,
            'b' => 1139,
            ' ' => 569,
            _ => 1139,
        }
    }
}

impl RenderProvider for ExactArial {
    fn shape_text(&self, text: &str, style: &Style) -> DltResult<ShapedText> {
        let em = style.font_size;
        let mut glyphs = Vec::new();
        let mut x = 0i64;
        for (index, c) in text.chars().enumerate() {
            let advance = Self::units(c) * em / 2048;
            let index = index as u32;
            glyphs.push(GlyphMetric {
                glyph_id: index,
                font_key: "arial".into(),
                position: Point { x, y: 0 },
                advance_x: advance,
                grapheme_start: index,
                grapheme_end: index + 1,
            });
            x += advance;
        }
        let ascent = em * 9 / 10;
        let descent = em / 5;
        Ok(ShapedText { win_descent: 0, east_asian_line: 0, east_asian_depth: 0, scripts: None, east_asian_spacing: Vec::new(),
            size: Size { width: x, height: ascent + descent },
            baseline: ascent,
            ascent,
            descent,
            line_gap: 0,
            cap_height: em * 7 / 10,
            glyphs,
            caret_x: Vec::new(),
            grapheme_rects: Vec::new(),
            fonts_used: Vec::new(),
            missing_glyphs: Vec::new(),
        })
    }

    fn encode(&self, _scene: &RenderScene, _format: &str, _profile: &RenderProfile, _assets: &dyn AssetStore) -> DltResult<EncodedOutput> {
        Err(DltError::unsupported("the exact-advance stub does not encode"))
    }

    fn font_catalog_fingerprint(&self) -> String {
        "exact-arial".into()
    }

    fn available_fonts(&self) -> Vec<String> {
        Vec::new()
    }

    fn hit_test(&self, _page: &RenderPage, _point: Point) -> DltResult<Option<HitTestResult>> {
        Ok(None)
    }

    fn caret_rect(&self, _page: &RenderPage, _position: &TextPosition) -> DltResult<Rect> {
        Err(DltError::unsupported("the exact-advance stub has no carets"))
    }

    fn selection_rects(&self, _page: &RenderPage, _range: &TextRange) -> DltResult<Vec<Rect>> {
        Ok(Vec::new())
    }
}

/// Excel's 10 pt on the 600 dpi print grid: 9.96 pt (83 device px per em). One device px is 1524 EMU.
const TEN_PT_GRID: i64 = 126_492;
const DEVICE_PX: i64 = 1_524;

fn grid_style(family: &str, bold: bool) -> Style {
    Style { font_family: family.into(), font_size: TEN_PT_GRID, bold, ..Style::default() }
}

#[test]
fn print_grid_arial_uses_gdi_device_widths() {
    // Exact 'y' is 41.5 device px at 83 px per em. Excel prints it at 39 px (Arial hdmx); nearest rounding gives 42.
    let shaped = crate::draw::shape(&ExactArial, "y", &grid_style("Arial", false)).unwrap();
    assert_eq!(shaped.size.width, 39 * DEVICE_PX);
}

#[test]
fn print_grid_arial_run_sums_gdi_device_widths() {
    // 'w' is 59 px (exact 59.9) and 'y' 39 px (exact 41.5), so the second glyph starts at 59 px.
    let shaped = crate::draw::shape(&ExactArial, "wy", &grid_style("Arial", false)).unwrap();
    assert_eq!(shaped.glyphs[1].position.x, 59 * DEVICE_PX);
    assert_eq!(shaped.size.width, 98 * DEVICE_PX);
}

#[test]
fn print_grid_arial_bold_uses_the_bold_widths() {
    let shaped = crate::draw::shape(&ExactArial, "y", &grid_style("Arial", true)).unwrap();
    assert_eq!(shaped.size.width, 45 * DEVICE_PX);
}

#[test]
fn print_grid_other_fonts_round_to_the_nearest_device_px() {
    // Calibri has no table here, so its exact 41.5 px rounds to 42 px as before.
    let shaped = crate::draw::shape(&ExactArial, "y", &grid_style("Calibri", false)).unwrap();
    assert_eq!(shaped.size.width, 42 * DEVICE_PX);
}

#[test]
fn wrapping_stops_at_the_lines_a_cell_shows() {
    // Every character of the stub is 5 pt wide at 10 pt, so 40 pt holds one of these words.
    let style = Style { font_size: crate::draw::emu(10.0), ..Style::default() };
    let wrap = |limit: usize| crate::draw::wrap_lines(&Stub, "alpha beta gamma delta", &style, crate::draw::emu(40.0), limit).unwrap();
    assert_eq!(wrap(usize::MAX), vec!["alpha", "beta", "gamma", "delta"]);
    assert_eq!(wrap(2), vec!["alpha", "beta"]);
}

// References that reach the edge of the sheet print in bounded time and memory.

#[test]
fn print_titles_past_the_print_range_neither_panic_nor_repeat() {
    let mut ws = sheet("S");
    for address in ["A1", "B1", "A2", "B2", "A3", "B3"] {
        ws.cells.insert(address.into(), text_cell("x"));
    }
    let rows = WorkbookPageSetup { print_title_rows: Some("$5:$5".into()), ..WorkbookPageSetup::default() };
    let columns = WorkbookPageSetup {
        print_area: Some("A1:B3".into()),
        print_title_columns: Some("$XFD:$XFD".into()),
        ..WorkbookPageSetup::default()
    };
    for setup in [rows, columns] {
        assert_eq!(crate::page_breaks(&ws, &setup, &Stub), (Vec::new(), Vec::new()));
        ws.page_setup = Some(setup);
        assert_eq!(layout_one(&ws).len(), 1);
    }
}

#[test]
fn a_whole_sheet_print_range_stops_at_the_page_limit_and_its_breaks_are_strips_only() {
    let mut ws = sheet("S");
    ws.cells.insert("XFD1048576".into(), text_cell("x"));
    let setup = WorkbookPageSetup::default();
    let grid = crate::geometry::Grid::new_measured(&ws, &setup, &Stub).expect("a printable sheet");
    let plan = crate::paginate::plan(&grid, &setup, 25);
    assert_eq!(plan.tiles.len(), 25);
    assert!(plan.truncated, "tens of millions of pages are cut");
    assert!(plan.tiles.iter().all(|tile| tile.cols == plan.tiles[0].cols), "down, then over");
    let (rows, cols) = crate::page_breaks(&ws, &setup, &Stub);
    assert!(rows.len() > 10_000 && cols.len() > 1_000, "{} row and {} column boundaries", rows.len(), cols.len());
}

#[test]
fn a_drawing_anchored_past_the_sheet_is_placed_without_walking_to_its_anchor() {
    use designllm_contracts::WorkbookDrawingKind;
    let mut ws = sheet("S");
    ws.cells.insert("A1".into(), text_cell("x"));
    ws.page_setup = Some(WorkbookPageSetup { print_area: Some("A1:B2".into()), ..WorkbookPageSetup::default() });
    let kind = WorkbookDrawingKind::Shape {
        preset: "rect".into(),
        fill: Some("#FFFF00".into()),
        line: None,
        line_width_emu: 0,
        arrow_end: false,
        text: Vec::new(),
        text_size_pt: 11.0,
        text_color: None,
        bold: false,
        align: "ctr".into(),
        anchor_middle: false,
    };
    ws.drawings.push(drawing((u32::MAX - 1, u32::MAX - 1), (u32::MAX, u32::MAX), kind));
    let pages = layout_one(&ws);
    assert_eq!(pages.len(), 1);
    assert!(pages[0].primitives.iter().all(|p| drawn_node(p).is_none()), "the shape lies past the printed cells");
}

#[test]
fn secondary_axes_follow_group_ids_on_screen_and_in_print() {
    for kind in ["lineChart", "barChart"] {
        let xml = format!(r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart><c:plotArea>
          <c:barChart><c:ser><c:idx val="0"/><c:val><c:numLit><c:pt idx="0"><c:v>30</c:v></c:pt></c:numLit></c:val></c:ser><c:axId val="1"/><c:axId val="2"/></c:barChart>
          <c:{kind}><c:ser><c:idx val="1"/><c:cat><c:strLit><c:pt idx="0"><c:v>Top</c:v></c:pt></c:strLit></c:cat><c:val><c:numLit><c:pt idx="0"><c:v>3</c:v></c:pt><c:pt idx="1"><c:v>6</c:v></c:pt></c:numLit></c:val></c:ser><c:axId val="3"/><c:axId val="4"/></c:{kind}>
          <c:valAx><c:axId val="4"/><c:scaling><c:min val="0"/><c:max val="6"/></c:scaling><c:axPos val="r"/><c:crossAx val="3"/><c:majorUnit val="1.5"/><c:numFmt formatCode="0.00" sourceLinked="0"/></c:valAx>
          <c:catAx><c:axId val="1"/><c:axPos val="b"/></c:catAx><c:catAx><c:axId val="3"/><c:axPos val="t"/></c:catAx>
          <c:valAx><c:axId val="2"/><c:scaling><c:min val="0"/><c:max val="60"/></c:scaling><c:axPos val="l"/><c:crossAx val="1"/><c:majorUnit val="15"/></c:valAx>
        </c:plotArea></c:chart></c:chartSpace>"#);
        let mut ws = sheet("Data");
        ws.drawings.push(drawing((0, 1), (8, 20), designllm_contracts::WorkbookDrawingKind::Chart {
            title: String::new(), part: "chart".into(), media: None, spec: None,
        }));
        let options = LayoutOptions { charts: BTreeMap::from([("chart".into(), xml.into_bytes())]), ..Default::default() };
        let sheets = [ws];
        let screen = charts::chart_scene(&sheets, 0, 0, &options.charts, &Stub).unwrap().unwrap();
        let print = layout(&sheets, &Stub, &options).unwrap();
        assert!(print.diagnostics.is_empty());
        for page in [&screen.pages[0], &print.pages[0]] {
            let left = text_of(page, "30").unwrap().1;
            let right = text_of(page, "3.00").unwrap().1;
            assert!(left.x < right.x && left.y == right.y);
            assert!(text_of(page, "Top").unwrap().1.y < right.y);
            assert!(page.primitives.iter().any(|p| matches!(p, Primitive::Shape { style, .. } if style.fill == "#4472C4")));
            assert!(page.primitives.iter().any(|p| matches!(p, Primitive::Shape { style, .. } if style.fill == "#ED7D31")));
        }
    }
}

#[test]
fn one_page_wide_ignores_only_the_column_break() {
    let mut ws = sheet("Data");
    ws.cells.insert("N90".into(), text_cell("end"));
    let mut setup = WorkbookPageSetup { fit_to_page: true, fit_to_width: 1, fit_to_height: 0,
        column_breaks: vec![5], row_breaks: vec![31], ..Default::default() };
    let (rows, cols) = crate::page_breaks(&ws, &setup, &Stub);
    assert!(cols.is_empty() && rows.contains(&31));
    setup.fit_to_page = false;
    assert!(crate::page_breaks(&ws, &setup, &Stub).1.contains(&5));
}

#[test]
fn a_screen_only_chart_does_not_extend_print_or_leave_a_title() {
    let (mut ws, charts) = chart_fixture(&titled_spec(designllm_contracts::WorkbookChartType::Line));
    let mut item = drawing((0, 80), (6, 105), designllm_contracts::WorkbookDrawingKind::Chart {
        title: "secret".into(), part: "xl/charts/chart1.xml".into(), media: None, spec: None,
    });
    ws.cells.clear();
    item.size_emu = designllm_drawingml_chart::workbook::SCREEN_ONLY_EXTENT;
    ws.drawings.push(item);
    let sheets = [ws];
    assert!(charts::chart_scene(&sheets, 0, 0, &charts, &Stub).unwrap().is_some());
    let scene = layout(&sheets, &Stub, &LayoutOptions { charts, ..Default::default() }).unwrap();
    assert!(scene.pages.is_empty());
}

#[test]
fn a_chart_crossing_both_breaks_keeps_one_scale_and_four_clipped_slices() {
    let mut spec = titled_spec(designllm_contracts::WorkbookChartType::ColumnClustered);
    spec.title = Some("CHTXON".into());
    let (mut ws, charts) = chart_fixture(&spec);
    ws.page_setup = Some(WorkbookPageSetup { row_breaks: vec![14], column_breaks: vec![3], ..Default::default() });
    ws.drawings.push(drawing((0, 6), (8, 24), designllm_contracts::WorkbookDrawingKind::Chart {
        title: String::new(), part: "xl/charts/chart1.xml".into(), media: None, spec: None,
    }));
    let pages = layout(&[ws], &Stub, &LayoutOptions { charts, ..Default::default() }).unwrap().pages;
    assert_eq!(pages.len(), 4);
    let mut widths = BTreeSet::new();
    for page in &pages {
        let clip = &page.node_clips[0];
        let frame = page.primitives.iter().find_map(|p| match p {
            Primitive::Shape { bounds, node_id, .. } if *node_id == clip.node_id => Some(*bounds),
            _ => None,
        }).unwrap();
        widths.insert(frame.width);
        assert!(clip.rect.width < frame.width && clip.rect.height < frame.height);
    }
    assert_eq!(widths.len(), 1);
    assert!(text_of(&pages[2], "CHTXON").is_some() && text_of(&pages[3], "CHTXON").is_none());
    assert!(text_of(&pages[3], "Quarter").is_some());
}

#[test]
fn empty_sections_never_reach_a_text_node_even_with_a_stale_display() {
    let mut ws = sheet("S");
    for (i, (fmt, num)) in [(";;;", None), ("0;0;0;", None), (";", Some(1.0)), (";", Some(-1.0)),
        (";0;0", Some(1.0)), ("0;;0;@", Some(-1.0)), ("0;0;;@", Some(0.0)), (";;;", Some(0.0))].into_iter().enumerate() {
        let mut cell = num.map_or_else(|| text_cell("secret"), |v| number_cell("secret", v));
        cell.number_format = fmt.into();
        ws.cells.insert(format!("A{}", i + 1), cell);
    }
    for (i, fmt) in [";", "0;0;0", r#""a;b";0;0"#, r#"0\;;0;0"#, ";;;@"].into_iter().enumerate() {
        ws.cells.insert(format!("B{}", i + 1), WorkbookCell { number_format: fmt.into(), ..text_cell("ok") });
    }
    let pages = layout_one(&ws);
    assert_eq!(texts(&pages[0]), vec!["ok"; 5]);
    assert_eq!(ws.cells["A1"].input, "secret");
}

#[test]
fn spill_runs_continue_both_ways_and_stop_at_a_value() {
    for (source, align) in [("A1", "left"), ("C1", "center"), ("D1", "right")] {
        let mut ws = sheet("S");
        ws.page_setup = Some(WorkbookPageSetup { print_area: Some("A1:D1".into()), column_breaks: vec![3], ..Default::default() });
        ws.cells.insert(source.into(), WorkbookCell { align: align.into(), ..text_cell("abcdefghijklmnopqrstuvwxyz") });
        let pages = layout_one(&ws);
        assert_eq!(pages.len(), 2);
        assert!(texts(&pages[0])[0].starts_with("abc") && texts(&pages[1])[0].ends_with("xyz"));
        if align == "right" {
            ws.cells.insert("C1".into(), text_cell("stop"));
            let pages = layout_one(&ws);
            assert!(texts(&pages[0]).is_empty());
            assert!(texts(&pages[1])[1].ends_with("xyz"));
        }
    }
    let style = Style { font_size: crate::draw::emu(10.0), ..Default::default() };
    let lines = crate::draw::wrap_lines(&Stub, "WRAPPEDTEXT FILLS", &style, crate::draw::emu(40.0), 3).unwrap();
    assert_eq!(lines, ["WRAPPEDT", "EXT", "FILLS"]);
}

#[test]
fn general_uses_scientific_notation_before_hashes() {
    let mut ws = sheet("S");
    let mut value = number_cell("123456789012", 123456789012.0);
    value.number_format = "General".into();
    ws.cells.insert("A1".into(), value.clone());
    value.number_format = "0".into();
    ws.cells.insert("A2".into(), value);
    ws.column_widths.push(column(11.5));
    let shown = texts(&layout_one(&ws)[0]);
    assert_eq!(shown[0], "1.2346E+11");
    assert!(shown[1].chars().all(|ch| ch == '#'));
}

#[test]
fn conditional_fill_needs_no_cell_record_and_respects_merges() {
    use designllm_contracts::{WorkbookCfKind, WorkbookCfRule, WorkbookConditionalFormat, WorkbookDxf};
    let mut ws = sheet("Main");
    ws.merges.push("A1:B1".into());
    ws.conditional_formats.push(WorkbookConditionalFormat {
        ranges: vec!["A1:B1".into(), "C2".into()],
        rules: vec![WorkbookCfRule {
            priority: 1, stop_if_true: true, kind: WorkbookCfKind::Expression { formula: "ISBLANK(A1)".into() },
            format: Some(WorkbookDxf { fill: Some("#FFC7CE".into()), ..Default::default() }),
        }],
    });
    let pages = layout_one(&ws);
    let filled: Vec<_> = pages[0].primitives.iter().filter_map(|p| match p {
        Primitive::Shape { node_id, style, .. } if style.fill == "#FFC7CE" => Some(node_id.as_str()),
        _ => None,
    }).collect();
    assert_eq!(filled, ["s0-fill-1-1", "s0-fill-2-3"]);
    assert!(ws.cells.is_empty());
}

#[test]
fn an_absolute_chart_on_a_blank_sheet_prints_at_full_size() {
    let (mut ws, charts) = chart_fixture(&titled_spec(designllm_contracts::WorkbookChartType::Line));
    ws.cells.clear();
    let mut item = drawing((0, 0), (1, 1), designllm_contracts::WorkbookDrawingKind::Chart {
        title: String::new(), part: "xl/charts/chart1.xml".into(), media: None, spec: None,
    });
    item.to = None;
    item.size_emu = (crate::draw::emu(360.0), crate::draw::emu(210.0));
    ws.drawings.push(item);
    let options = LayoutOptions { charts, ..Default::default() };
    let scene = layout(&[ws], &Stub, &options).unwrap();
    assert_eq!(scene.pages.len(), 1);
    assert!(scene.pages[0].node_clips.is_empty());
    assert!(text_of(&scene.pages[0], "Quarter").is_some());
}
