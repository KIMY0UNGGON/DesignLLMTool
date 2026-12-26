//! X10 through the workbook engine: chart sheets made from a worksheet range and edited, and combination charts (columns with a
//! line) written, saved and read back. The fixture is `08_charts_chartsheet.xlsx`: a `Data` worksheet with charts and one chart
//! sheet.
use super::*;
use designllm_contracts::{WorkbookChartSpec, WorkbookChartType};

#[derive(Default)]
struct Assets(std::sync::Mutex<BTreeMap<String, Vec<u8>>>);
impl AssetStore for Assets {
    fn put(&self, bytes: &[u8], mime: &str) -> DltResult<AssetRef> {
        let asset = AssetRef { sha256: sha256(bytes), mime: mime.into(), bytes: bytes.len() as u64 };
        self.0.lock().unwrap().insert(asset.sha256.clone(), bytes.to_vec());
        Ok(asset)
    }
    fn read(&self, asset: &AssetRef) -> DltResult<Vec<u8>> {
        Ok(self.0.lock().unwrap()[&asset.sha256].clone())
    }
    fn lookup(&self, _: &str) -> DltResult<AssetRef> {
        unreachable!()
    }
}

struct NoRenderer;
impl RenderProvider for NoRenderer {
    fn shape_text(&self, _: &str, _: &Style) -> DltResult<ShapedText> { unreachable!() }
    fn encode(&self, _: &RenderScene, _: &str, _: &RenderProfile, _: &dyn AssetStore) -> DltResult<EncodedOutput> { unreachable!() }
    fn font_catalog_fingerprint(&self) -> String { String::new() }
    fn available_fonts(&self) -> Vec<String> { Vec::new() }
    fn hit_test(&self, _: &RenderPage, _: Point) -> DltResult<Option<HitTestResult>> { unreachable!() }
    fn caret_rect(&self, _: &RenderPage, _: &TextPosition) -> DltResult<Rect> { unreachable!() }
    fn selection_rects(&self, _: &RenderPage, _: &TextRange) -> DltResult<Vec<Rect>> { unreachable!() }
}

const FIXTURE: &[u8] = include_bytes!("../testdata/08_charts_chartsheet.xlsx");

fn ctx(assets: &Assets) -> EngineContext<'_> {
    EngineContext { assets, renderer: &NoRenderer }
}

fn open_bytes(bytes: &[u8], assets: &Assets) -> Artifact {
    let asset = assets.put(bytes, MIME).unwrap();
    WorkbookEngine.open(&OpenInput { kind: ArtifactKind::Xlsx, title: "x10".into(), asset }, &ctx(assets)).unwrap()
}

fn edit(artifact: &Artifact, assets: &Assets, object_id: &str, edit: OfficeEdit) -> DltResult<Artifact> {
    let op = Operation::EditOfficeObject { object_id: object_id.into(), edit };
    Ok(WorkbookEngine.prepare_change(artifact, &[op], &ctx(assets))?.artifact)
}

/// The artifact saved and opened again, and the saved package.
fn reopen(artifact: &Artifact, assets: &Assets) -> (Artifact, Package) {
    let saved = WorkbookEngine.encode_native(artifact, &ctx(assets)).unwrap().bytes;
    (open_bytes(&saved, assets), Package::open(&saved).unwrap())
}

fn data_object(artifact: &Artifact) -> (usize, String) {
    let index = sheets(artifact).unwrap().iter().position(|s| s.name == "Data").expect("the Data sheet");
    (index, (index + 1).to_string())
}

fn chart_sheet_index(artifact: &Artifact, from: usize) -> usize {
    sheets(artifact).unwrap().iter().enumerate().skip(from).find(|(_, s)| s.sheet_kind.as_deref() == Some("chartsheet")).map(|(i, _)| i).expect("a chart sheet")
}

fn spec_at(artifact: &Artifact, sheet: usize, index: usize) -> WorkbookChartSpec {
    match &sheets(artifact).unwrap()[sheet].drawings[index].kind {
        WorkbookDrawingKind::Chart { spec: Some(spec), .. } => spec.clone(),
        other => panic!("a chart with a spec, got {other:?}"),
    }
}

#[test]
fn a_chart_sheet_is_made_after_the_last_sheet_from_a_worksheet_range() {
    let assets = Assets::default();
    let original = open_bytes(FIXTURE, &assets);
    let count = sheets(&original).unwrap().len();
    let (_, object) = data_object(&original);
    let made = edit(&original, &assets, &object, OfficeEdit::InsertChartSheet { data: "A1:B7".into(), chart_type: WorkbookChartType::ColumnClustered, name: String::new() }).unwrap();
    let (reopened, package) = reopen(&made, &assets);
    let all = sheets(&reopened).unwrap();
    assert_eq!(all.len(), count + 1, "one sheet more");
    let new = &all[count];
    assert_eq!(new.sheet_kind.as_deref(), Some("chartsheet"));
    assert!(new.name.starts_with("Chart"), "an automatic Chart<n> name: {}", new.name);
    assert!(all[..count].iter().all(|s| !s.name.eq_ignore_ascii_case(&new.name)), "the name is free");
    assert_eq!(new.drawings.len(), 1);
    let spec = spec_at(&reopened, count, 0);
    assert_eq!(spec.chart_type, WorkbookChartType::ColumnClustered);
    assert_eq!(spec.categories.as_deref(), Some("Data!$A$2:$A$7"));
    assert_eq!(spec.series[0].values, "Data!$B$2:$B$7");
    // The parts Excel needs: the chart sheet with its content type, its drawing with an absolute anchor, and the chart.
    let part = sheet::parts(&package).unwrap()[count].clone();
    assert!(part.starts_with("xl/chartsheets/"), "{part}");
    let types = String::from_utf8(package.part("[Content_Types].xml").unwrap().to_vec()).unwrap();
    let entry = types.split("<Override").find(|e| e.contains(&format!("\"/{part}\""))).expect("the chart sheet's content type");
    assert!(entry.contains("spreadsheetml.chartsheet+xml"), "{entry}");
    let sheet_xml = String::from_utf8(package.part(&part).unwrap().to_vec()).unwrap();
    assert!(sheet_xml.contains("zoomToFit=\"1\"") && sheet_xml.contains("<drawing r:id="), "{sheet_xml}");
}

#[test]
fn a_named_chart_sheet_takes_its_name_and_a_taken_name_is_refused() {
    let assets = Assets::default();
    let original = open_bytes(FIXTURE, &assets);
    let (_, object) = data_object(&original);
    let made = edit(&original, &assets, &object, OfficeEdit::InsertChartSheet { data: "A1:B7".into(), chart_type: WorkbookChartType::Line, name: "Trend".into() }).unwrap();
    let all = sheets(&made).unwrap();
    assert_eq!(all.last().map(|s| s.name.as_str()), Some("Trend"));
    let taken = edit(&made, &assets, &object, OfficeEdit::InsertChartSheet { data: "A1:B7".into(), chart_type: WorkbookChartType::Line, name: "trend".into() });
    assert!(taken.is_err(), "names are compared without case, as Excel does");
    let data = edit(&made, &assets, &object, OfficeEdit::InsertChartSheet { data: "Other!A1:B7".into(), chart_type: WorkbookChartType::Line, name: String::new() });
    assert!(data.is_err(), "the data comes from the worksheet the edit names");
}

#[test]
fn a_chart_sheets_chart_is_edited_and_pointed_at_a_named_range() {
    let assets = Assets::default();
    let original = open_bytes(FIXTURE, &assets);
    let at = chart_sheet_index(&original, 0);
    let object = (at + 1).to_string();
    let mut spec = spec_at(&original, at, 0);
    spec.title = Some("Pie by region".into());
    let retitled = edit(&original, &assets, &object, OfficeEdit::EditChart { index: 0, spec }).unwrap();
    let (reopened, _) = reopen(&retitled, &assets);
    assert_eq!(spec_at(&reopened, at, 0).title.as_deref(), Some("Pie by region"));
    let pointed = edit(&reopened, &assets, &object, OfficeEdit::SetChartData { index: 0, data: "Data!A1:B5".into() }).unwrap();
    let spec = spec_at(&pointed, at, 0);
    assert_eq!(spec.series[0].values, "Data!$B$2:$B$5");
    assert_eq!(spec.title.as_deref(), Some("Pie by region"), "the title is kept");
    assert!(edit(&reopened, &assets, &object, OfficeEdit::SetChartData { index: 0, data: "A1:B5".into() }).is_err(), "a chart sheet has no cells of its own");
    let moved = edit(&reopened, &assets, &object, OfficeEdit::DeleteDrawing { index: 0 });
    assert!(moved.is_err(), "a chart sheet takes only the edits of its chart");
}

#[test]
fn changing_chart_range_keeps_axis_xml_and_replaces_series_caches() {
    let assets = Assets::default();
    let original = open_bytes(FIXTURE, &assets);
    let (sheet, object) = data_object(&original);
    let index = sheets(&original).unwrap()[sheet].drawings.len();
    let made = edit(&original, &assets, &object, OfficeEdit::InsertChart {
        data: "A1:B4".into(), place: "E40:M56".into(), chart_type: WorkbookChartType::ColumnClustered,
    }).unwrap();
    let WorkbookDrawingKind::Chart { part, .. } = &sheets(&made).unwrap()[sheet].drawings[index].kind else { panic!("chart") };
    let (_, mut package) = reopen(&made, &assets);
    let chart = std::str::from_utf8(package.part(part).unwrap()).unwrap();
    let (before, rest) = chart.split_once("<c:valAx>").unwrap();
    let (axis, after) = rest.split_once("</c:valAx>").unwrap();
    let custom = axis.replace("</c:scaling>", r#"<c:max val="100"/><c:min val="10"/></c:scaling>"#)
        .replace(r#"formatCode="General" sourceLinked="1""#, r#"formatCode="0.00" sourceLinked="0""#);
    let custom = format!(r#"<c:valAx>{custom}<c:majorUnit val="10"/></c:valAx>"#);
    let xml = format!("{before}{custom}{after}");
    package.set_part(part, xml.into_bytes()).unwrap();
    let mut book = open_bytes(&package.encode().unwrap(), &assets);
    for (range, count, rows) in [("A1:B5", 1, 4), ("A1:C7", 2, 6), ("A1:B3", 1, 2)] {
        let changed = edit(&book, &assets, &object, OfficeEdit::SetChartData { index: index as u32, data: range.into() }).unwrap();
        let (next, saved) = reopen(&changed, &assets);
        let xml = std::str::from_utf8(saved.part(part).unwrap()).unwrap();
        assert!(xml.contains(&custom), "range edit changed the original axis");
        let doc = roxmltree::Document::parse(xml).unwrap();
        let caches: Vec<_> = doc.descendants().filter(|n| n.has_tag_name("numCache")).collect();
        assert_eq!(caches.len(), count);
        for cache in caches { assert_eq!(cache.children().filter(|n| n.has_tag_name("pt")).count(), rows); }
        assert_eq!(spec_at(&next, sheet, index).series[0].values, format!("Data!$B$2:$B${}", rows + 1));
        book = next;
    }
}

#[test]
fn a_series_turned_into_a_line_makes_a_combination_chart_that_survives_a_save() {
    let assets = Assets::default();
    let original = open_bytes(FIXTURE, &assets);
    let (sheet, object) = data_object(&original);
    let before = sheets(&original).unwrap()[sheet].drawings.len();
    let inserted = edit(&original, &assets, &object, OfficeEdit::InsertChart { data: "A1:C5".into(), place: "E40:M56".into(), chart_type: WorkbookChartType::ColumnClustered }).unwrap();
    let mut spec = spec_at(&inserted, sheet, before);
    assert!(spec.series.len() >= 2, "two value columns: {spec:?}");
    spec.series[1].chart_type = Some(WorkbookChartType::Line);
    let combined = edit(&inserted, &assets, &object, OfficeEdit::EditChart { index: before as u32, spec: spec.clone() }).unwrap();
    let (reopened, _) = reopen(&combined, &assets);
    let back = spec_at(&reopened, sheet, before);
    assert_eq!(back.chart_type, WorkbookChartType::ColumnClustered);
    assert_eq!(back.series[0].chart_type, None);
    assert_eq!(back.series[1].chart_type, Some(WorkbookChartType::Line));
    // The data range is set again: the line stays a line.
    let pointed = edit(&reopened, &assets, &object, OfficeEdit::SetChartData { index: before as u32, data: "A1:C7".into() }).unwrap();
    assert_eq!(spec_at(&pointed, sheet, before).series[1].chart_type, Some(WorkbookChartType::Line));
    spec.series[1].chart_type = Some(WorkbookChartType::Pie);
    let refused = edit(&inserted, &assets, &object, OfficeEdit::EditChart { index: before as u32, spec });
    assert!(refused.is_err(), "a pie does not combine with columns");
}

#[test]
fn a_scatter_changed_to_a_line_keeps_its_x_values_as_categories() {
    // Excel (measured 2026-12-13): a scatter of Data!B1:D7 changed to a line reads its categories from the x range, and both
    // series keep that range as their categories. A line that names its categories keeps them.
    let assets = Assets::default();
    let original = open_bytes(FIXTURE, &assets);
    let (sheet, object) = data_object(&original);
    let index = sheets(&original).unwrap()[sheet].drawings.len();
    let made = edit(&original, &assets, &object, OfficeEdit::InsertChart { data: "A1:C5".into(), place: "E40:M56".into(), chart_type: WorkbookChartType::Scatter }).unwrap();
    let mut spec = spec_at(&made, sheet, index);
    let x = spec.series[0].x_values.clone().expect("a scatter series has x values");
    spec.chart_type = WorkbookChartType::Line;
    spec.categories = None;
    let changed = edit(&made, &assets, &object, OfficeEdit::EditChart { index: index as u32, spec: spec.clone() }).unwrap();
    let back = spec_at(&changed, sheet, index);
    assert_eq!(back.chart_type, WorkbookChartType::Line);
    assert_eq!(back.categories.as_deref(), Some(x.as_str()));
    spec.categories = Some("Data!$A$2:$A$3".into());
    let named = edit(&made, &assets, &object, OfficeEdit::EditChart { index: index as u32, spec }).unwrap();
    assert_eq!(spec_at(&named, sheet, index).categories.as_deref(), Some("Data!$A$2:$A$3"));
}

#[test]
fn a_pie_whose_range_grows_keeps_a_series_for_each_column() {
    // Excel (measured 2026-12-13): a pie of Data!B1:B7 whose range is widened to A1:C7 saves two series, and the pie draws
    // the first only. The insert of a pie keeps one series.
    let assets = Assets::default();
    let original = open_bytes(FIXTURE, &assets);
    let (sheet, object) = data_object(&original);
    let index = sheets(&original).unwrap()[sheet].drawings.len();
    let made = edit(&original, &assets, &object, OfficeEdit::InsertChart { data: "A1:B5".into(), place: "E40:M56".into(), chart_type: WorkbookChartType::Pie }).unwrap();
    assert_eq!(spec_at(&made, sheet, index).series.len(), 1);
    let widened = edit(&made, &assets, &object, OfficeEdit::SetChartData { index: index as u32, data: "A1:C5".into() }).unwrap();
    let (reopened, _) = reopen(&widened, &assets);
    let back = spec_at(&reopened, sheet, index);
    assert_eq!(back.chart_type, WorkbookChartType::Pie);
    assert_eq!(back.series.len(), 2);
    assert_eq!(back.series[1].values, "Data!$C$2:$C$5");
}

#[test]
fn a_series_a_widened_range_adds_takes_the_type_of_the_last_plot_group() {
    // Excel (measured 2026-12-13): columns B (bar), C (line) widened to A1:D7 give D a line. With B and D bars and C a line,
    // widened to A1:E7, E is a line: the last plot group decides, not the last series.
    let assets = Assets::default();
    let original = open_bytes(FIXTURE, &assets);
    let (sheet, object) = data_object(&original);
    let index = sheets(&original).unwrap()[sheet].drawings.len();
    let made = edit(&original, &assets, &object, OfficeEdit::InsertChart { data: "A1:C5".into(), place: "E40:M56".into(), chart_type: WorkbookChartType::ColumnClustered }).unwrap();
    let mut spec = spec_at(&made, sheet, index);
    spec.series[1].chart_type = Some(WorkbookChartType::Line);
    let combined = edit(&made, &assets, &object, OfficeEdit::EditChart { index: index as u32, spec }).unwrap();
    let widened = edit(&combined, &assets, &object, OfficeEdit::SetChartData { index: index as u32, data: "A1:D5".into() }).unwrap();
    let (reopened, _) = reopen(&widened, &assets);
    let back = spec_at(&reopened, sheet, index);
    assert_eq!(back.series.len(), 3);
    assert_eq!(back.series[1].chart_type, Some(WorkbookChartType::Line));
    assert_eq!(back.series[2].chart_type, Some(WorkbookChartType::Line), "D takes the line of the last group");
}

#[test]
fn a_widened_range_after_bars_then_a_line_gives_the_new_series_the_line() {
    let assets = Assets::default();
    let original = open_bytes(FIXTURE, &assets);
    let (sheet, object) = data_object(&original);
    let index = sheets(&original).unwrap()[sheet].drawings.len();
    let made = edit(&original, &assets, &object, OfficeEdit::InsertChart { data: "A1:D5".into(), place: "E40:M56".into(), chart_type: WorkbookChartType::ColumnClustered }).unwrap();
    let mut spec = spec_at(&made, sheet, index);
    assert_eq!(spec.series.len(), 3, "three value columns");
    spec.series[1].chart_type = Some(WorkbookChartType::Line);
    let combined = edit(&made, &assets, &object, OfficeEdit::EditChart { index: index as u32, spec }).unwrap();
    let widened = edit(&combined, &assets, &object, OfficeEdit::SetChartData { index: index as u32, data: "A1:E5".into() }).unwrap();
    let (reopened, _) = reopen(&widened, &assets);
    let back = spec_at(&reopened, sheet, index);
    assert_eq!(back.series.len(), 4);
    assert_eq!(back.series[2].chart_type, None, "the added bar column keeps the bar type");
    assert_eq!(back.series[3].chart_type, Some(WorkbookChartType::Line), "E takes the line of the last group");
}

#[test]
fn an_edit_of_title_or_type_keeps_the_manual_value_axis_settings() {
    // Excel (measured 2026-12-13): a title change, a change to a line and an added series keep the value axis's minimum, maximum,
    // major unit and number format. The product's edit used to write the axis back to automatic.
    let assets = Assets::default();
    let original = open_bytes(FIXTURE, &assets);
    let (sheet, object) = data_object(&original);
    let index = sheets(&original).unwrap()[sheet].drawings.len();
    let made = edit(&original, &assets, &object, OfficeEdit::InsertChart { data: "A1:B4".into(), place: "E40:M56".into(), chart_type: WorkbookChartType::ColumnClustered }).unwrap();
    let WorkbookDrawingKind::Chart { part, .. } = &sheets(&made).unwrap()[sheet].drawings[index].kind else { panic!("chart") };
    let (_, mut package) = reopen(&made, &assets);
    let chart = std::str::from_utf8(package.part(part).unwrap()).unwrap();
    let (before, rest) = chart.split_once("<c:valAx>").unwrap();
    let (axis, after) = rest.split_once("</c:valAx>").unwrap();
    let custom = axis.replace("</c:scaling>", r#"<c:max val="100"/><c:min val="10"/></c:scaling>"#)
        .replace(r#"formatCode="General" sourceLinked="1""#, r#"formatCode="0.00" sourceLinked="0""#);
    let custom = format!(r#"<c:valAx>{custom}<c:majorUnit val="10"/></c:valAx>"#);
    package.set_part(part, format!("{before}{custom}{after}").into_bytes()).unwrap();
    let book = open_bytes(&package.encode().unwrap(), &assets);
    let mut spec = spec_at(&book, sheet, index);
    spec.title = Some("Renamed".into());
    let titled = edit(&book, &assets, &object, OfficeEdit::EditChart { index: index as u32, spec: spec.clone() }).unwrap();
    spec.chart_type = WorkbookChartType::Line;
    let lined = edit(&titled, &assets, &object, OfficeEdit::EditChart { index: index as u32, spec }).unwrap();
    for changed in [&titled, &lined] {
        let (_, saved) = reopen(changed, &assets);
        let xml = std::str::from_utf8(saved.part(part).unwrap()).unwrap();
        let value_axis = &xml[xml.find("<c:valAx>").unwrap()..];
        assert!(value_axis.contains(r#"<c:max val="100"/><c:min val="10"/>"#), "the maximum and minimum stay");
        assert!(value_axis.contains(r#"<c:majorUnit val="10"/>"#), "the major unit stays");
        assert!(value_axis.contains(r#"formatCode="0.00" sourceLinked="0""#), "the number format stays");
    }
}

#[test]
fn inserted_charts_use_excels_textless_title_and_bottom_legend() {
    use WorkbookChartType::*;
    let assets = Assets::default();
    let original = open_bytes(FIXTURE, &assets);
    let (sheet, object) = data_object(&original);
    let index = sheets(&original).unwrap()[sheet].drawings.len();
    for chart_type in [ColumnClustered, BarClustered, Line, Pie, Scatter, Area] {
        let made = edit(&original, &assets, &object, OfficeEdit::InsertChart {
            data: "A1:C7".into(), place: "A10:G28".into(), chart_type,
        }).unwrap();
        let (again, package) = reopen(&made, &assets);
        let WorkbookDrawingKind::Chart { part, .. } = &sheets(&again).unwrap()[sheet].drawings[index].kind else { panic!("chart") };
        let bytes = package.part(part).unwrap();
        let xml = std::str::from_utf8(bytes).unwrap();
        let title = xml.split_once("<c:title>").unwrap().1.split_once("</c:title>").unwrap().0;
        assert!(!title.contains("<c:tx>"));
        assert!(title.contains(r#"lang="ko-KR""#) && xml.contains(r#"<c:autoTitleDeleted val="0"/>"#));
        let chart = designllm_drawingml_chart::parse(bytes, None).unwrap();
        assert_eq!(chart.legend.unwrap().0, "b");
        assert_eq!(chart.title.unwrap().0, if chart_type == Pie { chart.series[0].name.as_str() } else { "차트 제목" });
    }
}
