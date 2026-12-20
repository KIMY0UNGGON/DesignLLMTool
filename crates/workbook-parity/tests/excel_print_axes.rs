//! Replay docs/office/excel-print.jsonl: printing (PDF) and charts over crossed conditions, every expected value measured in
//! Excel by tests/excel-oracle/excel_print.py. No expected value is written by hand here.
//!
//! Each case's workbook is built from the case spec: cells (the `R001C01` markers come from `grid`), number formats, alignment,
//! page setup, print areas and titles, breaks, and the column widths, row heights, drawing parts and chart parts Excel saved for
//! the same input (the oracle checked that Excel saved what the spec says). Excel's blank styles and theme come from the meta
//! line. The product opens the workbook as the application does (`WorkbookEngine`), applies the case's edit, and its PDF is laid
//! out and encoded the way the export route does it (`crates/core/src/files.rs` `export_encoded`).
//!
//! Compared:
//! - PDF (`pdf ...` keys): the page count; per page the paper size in points, the markers found (by column and row ranges),
//!   the count of every probe string (the case's own strings and every word Excel printed besides the markers), and the image
//!   placements. Text is read with `designllm-sources` and counted as the oracle's `page_facts` counts PyMuPDF text: markers
//!   in the text without whitespace, probes with a digit, '.' or ',' at an end per token, other probes without whitespace.
//! - Charts (`chart ...` keys): the chart XML both programs saved: title, legend, plot groups and their axes, per series (in
//!   `order`) its group, name, references and caches, per axis its kind, position, crossing, scale, number format and title.
//!
//! Invariants: `format` / `pdf format` (XLSX and XLSM give the same observations) and `pdf reopen` (the saved file, opened again,
//! prints the same pages). The `pdf` keys need Malgun Gothic, Excel's default font in the measured ko-KR Excel; without it they
//! are not computed and not checked.
//!
//! The default test is an exact ratchet over `excel_print_axes_known.txt`; the ignored strict test lists every difference.
//! `DLT_PRINT_CASE=<id prefix>` limits the strict test to some cases and `DLT_PRINT_DUMP=1` prints the product's page text.
use designllm_contracts::{
    sha256, Artifact, ArtifactBody, ArtifactKind, AssetRef, AssetStore, DltError, DltResult, EngineAdapter, EngineContext, OfficeEdit,
    OpenInput, Operation, RenderProfile, RenderProvider, WorkbookChartSeries, WorkbookChartType, WorkbookDrawingKind,
};
use designllm_package::{opc, Package};
use designllm_render::Renderer;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Mutex;

const CASES: &str = include_str!("../../../docs/office/excel-print.jsonl");
const KNOWN: &str = include_str!("excel_print_axes_known.txt");
const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const C_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const MARGINS: [(&str, f64); 6] = [("left", 0.7), ("right", 0.7), ("top", 0.75), ("bottom", 0.75), ("header", 0.3), ("footer", 0.3)];

#[derive(Default)]
struct Assets(Mutex<HashMap<String, Vec<u8>>>);

impl AssetStore for Assets {
    fn put(&self, bytes: &[u8], mime: &str) -> DltResult<AssetRef> {
        let asset = AssetRef { sha256: sha256(bytes), mime: mime.into(), bytes: bytes.len() as u64 };
        self.0.lock().unwrap().insert(asset.sha256.clone(), bytes.to_vec());
        Ok(asset)
    }
    fn read(&self, asset: &AssetRef) -> DltResult<Vec<u8>> {
        self.0.lock().unwrap().get(&asset.sha256).cloned().ok_or_else(|| DltError::invalid("asset missing"))
    }
    fn lookup(&self, hash: &str) -> DltResult<AssetRef> {
        let map = self.0.lock().unwrap();
        let bytes = map.get(hash).ok_or_else(|| DltError::invalid("asset missing"))?;
        Ok(AssetRef { sha256: hash.into(), mime: String::new(), bytes: bytes.len() as u64 })
    }
}

fn st(v: &Value) -> &str {
    v.as_str().unwrap()
}

fn esc(text: &str) -> String {
    designllm_package::xml::escape_text(text).unwrap()
}

fn esc_attr(text: &str) -> String {
    designllm_package::xml::escape_attr(text).unwrap()
}

fn col_letters(mut n: u32) -> String {
    let mut out = String::new();
    while n > 0 {
        let r = (n - 1) % 26;
        out.insert(0, (b'A' + r as u8) as char);
        n = (n - 1) / 26;
    }
    out
}

fn col_number(letters: &str) -> u32 {
    letters.bytes().fold(0, |n, b| n * 26 + u32::from(b - b'A' + 1))
}

fn position(addr: &str) -> (u32, u32) {
    let split = addr.find(|c: char| c.is_ascii_digit()).unwrap();
    (addr[split..].parse().unwrap(), col_number(&addr[..split]))
}

fn marker(r: u32, c: u32) -> String {
    format!("R{r:03}C{c:02}")
}

// ---------------------------------------------------------------- building the input workbook

/// One sheet of an input workbook: what the spec says and what Excel saved for the same input.
struct SheetIn {
    name: String,
    cells: BTreeMap<String, Value>,
    formats: BTreeMap<String, String>,
    align: BTreeMap<String, String>,
    cols: Vec<Value>,
    rows: BTreeMap<u32, Value>,
    default_row_height: Option<String>,
    setup: Option<Value>,
    drawing: Option<Value>,
}

fn obj(v: &Value) -> BTreeMap<String, Value> {
    v.as_object().map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default()
}

fn text_map(v: &Value) -> BTreeMap<String, String> {
    obj(v).into_iter().map(|(k, v)| (k, st(&v).to_owned())).collect()
}

fn print_sheets(case: &Value) -> Vec<SheetIn> {
    case["order"].as_array().unwrap().iter().map(|n| {
        let name = st(n);
        let mut cells = BTreeMap::new();
        if let Some(grid) = case["grid"].get(name) {
            let (rows, cols) = (grid[0].as_u64().unwrap() as u32, grid[1].as_u64().unwrap() as u32);
            let blank: BTreeSet<String> = case["blank"].get(name).and_then(Value::as_array).map(|b| b.iter().map(|x| st(x).to_owned()).collect()).unwrap_or_default();
            for r in 1..=rows {
                for c in 1..=cols {
                    let addr = format!("{}{r}", col_letters(c));
                    if !blank.contains(&addr) {
                        cells.insert(addr, json!(marker(r, c)));
                    }
                }
            }
        }
        cells.extend(obj(&case["sheets"][name]));
        let input = &case["excel"]["input"][name];
        SheetIn {
            name: name.to_owned(),
            cells,
            formats: text_map(&case["formats"][name]),
            align: text_map(&case["align"][name]),
            cols: input["cols"].as_array().cloned().unwrap_or_default(),
            rows: obj(&input["rows"]).into_iter().map(|(k, v)| (k.parse().unwrap(), v)).collect(),
            default_row_height: input["default_row_height"].as_str().map(str::to_owned),
            setup: Some(case["setup"][name].clone()),
            drawing: input.get("drawing").filter(|d| !d.is_null()).cloned(),
        }
    }).collect()
}

fn chart_sheets(input: &Value) -> Vec<SheetIn> {
    input["order"].as_array().unwrap().iter().map(|n| {
        let name = st(n);
        SheetIn {
            name: name.to_owned(),
            cells: obj(&input["sheets"][name]),
            formats: BTreeMap::new(),
            align: BTreeMap::new(),
            cols: Vec::new(),
            rows: BTreeMap::new(),
            default_row_height: input["excel"]["default_row_height"][name].as_str().map(str::to_owned),
            setup: None,
            drawing: input["excel"]["drawings"].get(name).cloned(),
        }
    }).collect()
}

fn quoted(name: &str) -> String {
    if name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') { name.to_owned() } else { format!("'{}'", name.replace('\'', "''")) }
}

fn cell_xml(addr: &str, value: &Value, style: Option<usize>) -> String {
    let s = style.map(|s| format!(r#" s="{s}""#)).unwrap_or_default();
    match value {
        Value::Number(n) => format!(r#"<c r="{addr}"{s}><v>{n}</v></c>"#),
        Value::String(t) if t.starts_with('=') => format!(r#"<c r="{addr}"{s}><f>{}</f></c>"#, esc(&t[1..])),
        Value::String(t) => format!(r#"<c r="{addr}"{s} t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#, esc(t)),
        other => panic!("cell value {other}"),
    }
}

fn attrs(v: &Value) -> String {
    obj(v).into_iter().map(|(k, v)| format!(r#" {k}="{}""#, st(&v))).collect()
}

/// The workbook package: sheets, styles (Excel's blank styles plus one cell format per number format and alignment), theme,
/// defined names for print areas and titles, and Excel's drawing parts.
fn build(sheets: &[SheetIn], meta: &Value, kind: ArtifactKind) -> Vec<u8> {
    let mut pkg = Package::new();
    let mut overrides = vec![
        ("/xl/workbook.xml".to_owned(), if kind == ArtifactKind::Xlsm { "application/vnd.ms-excel.sheet.macroEnabled.main+xml" } else { "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml" }.to_owned()),
        ("/xl/styles.xml".to_owned(), "application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml".to_owned()),
        ("/xl/theme/theme1.xml".to_owned(), "application/vnd.openxmlformats-officedocument.theme+xml".to_owned()),
    ];
    // Styles: one xf per distinct (format, alignment).
    let mut formats: Vec<String> = Vec::new();
    let mut xfs: Vec<(Option<String>, Option<String>)> = Vec::new();
    for sheet in sheets {
        for addr in sheet.formats.keys().chain(sheet.align.keys()) {
            let key = (sheet.formats.get(addr).cloned(), sheet.align.get(addr).cloned());
            if !xfs.contains(&key) {
                xfs.push(key.clone());
            }
            if let Some(f) = key.0 {
                if !formats.contains(&f) {
                    formats.push(f);
                }
            }
        }
    }
    let mut styles = st(&meta["blank"]["styles"]).to_owned();
    if !formats.is_empty() {
        assert!(!styles.contains("<numFmts"), "the blank styles already have number formats");
        let list: String = formats.iter().enumerate().map(|(i, f)| format!(r#"<numFmt numFmtId="{}" formatCode="{}"/>"#, 176 + i, esc_attr(f))).collect();
        styles = styles.replacen("<fonts", &format!(r#"<numFmts count="{}">{list}</numFmts><fonts"#, formats.len()), 1);
    }
    let base_count = {
        let start = styles.find("<cellXfs count=\"").unwrap() + "<cellXfs count=\"".len();
        let end = start + styles[start..].find('"').unwrap();
        let n: usize = styles[start..end].parse().unwrap();
        styles.replace_range(start..end, &(n + xfs.len()).to_string());
        n
    };
    let extra: String = xfs.iter().map(|(f, a)| {
        let fid = f.as_ref().map(|f| 176 + formats.iter().position(|x| x == f).unwrap()).unwrap_or(0);
        let align = match a.as_deref() {
            Some("wrap") => r#"<alignment vertical="center" wrapText="1"/>"#.to_owned(),
            Some(h) => format!(r#"<alignment horizontal="{h}" vertical="center"/>"#),
            None => r#"<alignment vertical="center"/>"#.to_owned(),
        };
        format!(r#"<xf numFmtId="{fid}" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1" applyAlignment="1">{align}</xf>"#)
    }).collect();
    styles = styles.replacen("</cellXfs>", &format!("{extra}</cellXfs>"), 1);
    pkg.set_part("xl/styles.xml", styles.into_bytes()).unwrap();
    pkg.set_part("xl/theme/theme1.xml", st(&meta["blank"]["theme"]).as_bytes().to_vec()).unwrap();

    let mut book_rels = String::new();
    let mut sheet_list = String::new();
    let mut names = String::new();
    let mut drawing_no = 0;
    for (i, sheet) in sheets.iter().enumerate() {
        let n = i + 1;
        book_rels.push_str(&format!(r#"<Relationship Id="rId{n}" Type="{REL}/worksheet" Target="worksheets/sheet{n}.xml"/>"#));
        sheet_list.push_str(&format!(r#"<sheet name="{}" sheetId="{n}" r:id="rId{n}"/>"#, esc_attr(&sheet.name)));
        overrides.push((format!("/xl/worksheets/sheet{n}.xml"), "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml".into()));
        let setup = sheet.setup.as_ref();
        if let Some(area) = setup.and_then(|s| s["area"].as_str()) {
            let text = area.split(',').map(|p| format!("{}!{p}", quoted(&sheet.name))).collect::<Vec<_>>().join(",");
            names.push_str(&format!(r#"<definedName name="_xlnm.Print_Area" localSheetId="{i}">{}</definedName>"#, esc(&text)));
        }
        if let Some(s) = setup {
            let parts: Vec<String> = [&s["title_cols"], &s["title_rows"]].iter().filter_map(|v| v.as_str()).map(|p| format!("{}!{p}", quoted(&sheet.name))).collect();
            if !parts.is_empty() {
                names.push_str(&format!(r#"<definedName name="_xlnm.Print_Titles" localSheetId="{i}">{}</definedName>"#, esc(&parts.join(","))));
            }
        }
        // Worksheet XML in schema order.
        let mut xml = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="{NS}" xmlns:r="{R_NS}">"#);
        if setup.is_some_and(|s| !s["fit"].is_null()) {
            xml.push_str(r#"<sheetPr><pageSetUpPr fitToPage="1"/></sheetPr>"#);
        }
        if let Some(h) = &sheet.default_row_height {
            xml.push_str(&format!(r#"<sheetFormatPr defaultRowHeight="{h}"/>"#));
        }
        if !sheet.cols.is_empty() {
            xml.push_str("<cols>");
            for c in &sheet.cols {
                xml.push_str(&format!("<col{}/>", attrs(c)));
            }
            xml.push_str("</cols>");
        }
        let xf_of = |addr: &str| {
            let key = (sheet.formats.get(addr).cloned(), sheet.align.get(addr).cloned());
            (key.0.is_some() || key.1.is_some()).then(|| base_count + xfs.iter().position(|x| *x == key).unwrap())
        };
        let mut rows: BTreeMap<u32, Vec<(u32, String)>> = BTreeMap::new();
        for (addr, value) in &sheet.cells {
            let (r, c) = position(addr);
            rows.entry(r).or_default().push((c, cell_xml(addr, value, xf_of(addr))));
        }
        for addr in sheet.formats.keys().chain(sheet.align.keys()) {
            if !sheet.cells.contains_key(addr) {
                let (r, c) = position(addr);
                rows.entry(r).or_default().push((c, format!(r#"<c r="{addr}" s="{}"/>"#, xf_of(addr).unwrap())));
            }
        }
        for r in sheet.rows.keys() {
            rows.entry(*r).or_default();
        }
        xml.push_str("<sheetData>");
        for (r, mut cells) in rows {
            cells.sort();
            cells.dedup_by(|a, b| a.0 == b.0);
            let extra = sheet.rows.get(&r).map(attrs).unwrap_or_default();
            xml.push_str(&format!(r#"<row r="{r}"{extra}>"#));
            cells.into_iter().for_each(|(_, c)| xml.push_str(&c));
            xml.push_str("</row>");
        }
        xml.push_str("</sheetData>");
        if let Some(s) = setup {
            let (grid, heads) = (s["gridlines"].as_bool().unwrap(), s["headings"].as_bool().unwrap());
            if grid || heads {
                xml.push_str(&format!(r#"<printOptions{}{}/>"#, if grid { r#" gridLines="1""# } else { "" }, if heads { r#" headings="1""# } else { "" }));
            }
        }
        xml.push_str(&format!("<pageMargins{}/>", MARGINS.iter().map(|(k, v)| format!(r#" {k}="{v}""#)).collect::<String>()));
        if let Some(s) = setup {
            let scale = match s["fit"].as_array() {
                Some(fit) => format!(r#" fitToWidth="{}" fitToHeight="{}""#, fit[0], fit[1]),
                None => format!(r#" scale="{}""#, s["zoom"]),
            };
            xml.push_str(&format!(r#"<pageSetup paperSize="{}" orientation="{}"{scale}/>"#, s["paper"], st(&s["orientation"])));
            for (tag, key, max) in [("rowBreaks", "row_breaks", 16383), ("colBreaks", "col_breaks", 1048575)] {
                let list = s[key].as_array().unwrap();
                if !list.is_empty() {
                    let brks: String = list.iter().map(|b| format!(r#"<brk id="{}" max="{max}" man="1"/>"#, b.as_u64().unwrap() - 1)).collect();
                    xml.push_str(&format!(r#"<{tag} count="{0}" manualBreakCount="{0}">{brks}</{tag}>"#, list.len()));
                }
            }
        } else {
            xml.push_str(r#"<pageSetup paperSize="9" orientation="portrait"/>"#);
        }
        let sheet_part = format!("xl/worksheets/sheet{n}.xml");
        if let Some(d) = &sheet.drawing {
            drawing_no += 1;
            let part = format!("xl/drawings/drawing{drawing_no}.xml");
            pkg.set_part(&part, st(&d["xml"]).as_bytes().to_vec()).unwrap();
            overrides.push((format!("/{part}"), "application/vnd.openxmlformats-officedocument.drawing+xml".into()));
            let mut rels = String::new();
            for rel in d["rels"].as_array().unwrap() {
                let (id, kind, target) = (st(&rel[0]), st(&rel[1]), st(&rel[2]));
                rels.push_str(&format!(r#"<Relationship Id="{id}" Type="{REL}/{kind}" Target="{}"/>"#, esc_attr(target)));
                let full = opc::resolve_target(&part, target).unwrap();
                let content = &d["parts"][target];
                if let Some(x) = content["xml"].as_str() {
                    pkg.set_part(&full, x.as_bytes().to_vec()).unwrap();
                    overrides.push((format!("/{full}"), "application/vnd.openxmlformats-officedocument.drawingml.chart+xml".into()));
                } else {
                    pkg.set_part(&full, base64(st(&content["b64"]))).unwrap();
                }
            }
            pkg.set_part(&opc::rels_part_for(&part), rels_xml(&rels)).unwrap();
            pkg.set_part(&opc::rels_part_for(&sheet_part), rels_xml(&format!(r#"<Relationship Id="rIdD" Type="{REL}/drawing" Target="../drawings/drawing{drawing_no}.xml"/>"#))).unwrap();
            xml.push_str(r#"<drawing r:id="rIdD"/>"#);
        }
        xml.push_str("</worksheet>");
        pkg.set_part(&sheet_part, xml.into_bytes()).unwrap();
    }
    let n = sheets.len();
    book_rels.push_str(&format!(r#"<Relationship Id="rId{}" Type="{REL}/styles" Target="styles.xml"/><Relationship Id="rId{}" Type="{REL}/theme" Target="theme/theme1.xml"/>"#, n + 1, n + 2));
    let names = if names.is_empty() { String::new() } else { format!("<definedNames>{names}</definedNames>") };
    let book = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbook xmlns="{NS}" xmlns:r="{R_NS}"><bookViews><workbookView/></bookViews><sheets>{sheet_list}</sheets>{names}<calcPr calcId="191029"/></workbook>"#);
    pkg.set_part("xl/workbook.xml", book.into_bytes()).unwrap();
    pkg.set_part("xl/_rels/workbook.xml.rels", rels_xml(&book_rels)).unwrap();
    pkg.set_part("_rels/.rels", rels_xml(&format!(r#"<Relationship Id="rId1" Type="{REL}/officeDocument" Target="xl/workbook.xml"/>"#))).unwrap();
    let types: String = overrides.iter().map(|(p, t)| format!(r#"<Override PartName="{p}" ContentType="{t}"/>"#)).collect();
    let content_types = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/>{types}</Types>"#);
    pkg.set_part("[Content_Types].xml", content_types.into_bytes()).unwrap();
    pkg.encode().unwrap()
}

fn rels_xml(body: &str) -> Vec<u8> {
    format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{body}</Relationships>"#).into_bytes()
}

fn base64(text: &str) -> Vec<u8> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => panic!("base64 {c}"),
    };
    let bytes: Vec<u8> = text.bytes().filter(|b| *b != b'=').collect();
    let mut out = Vec::new();
    for chunk in bytes.chunks(4) {
        let v: Vec<u32> = chunk.iter().map(|c| u32::from(value(*c))).collect();
        let n = v.iter().enumerate().fold(0u32, |n, (i, x)| n | (x << (18 - 6 * i)));
        out.extend_from_slice(&n.to_be_bytes()[1..chunk.len()]);
    }
    out
}

// ---------------------------------------------------------------- the product

struct Product {
    renderer: Renderer,
    layout_fonts: bool,
}

impl Product {
    fn new() -> Self {
        // System fonts as the application uses them (`designllm_application` builds `Renderer::new`).
        let renderer = Renderer::new(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts")).unwrap();
        let layout_fonts = renderer.available_fonts().iter().any(|f| f == "Malgun Gothic" || f == "맑은 고딕");
        Product { renderer, layout_fonts }
    }

    fn open(&self, bytes: &[u8], kind: ArtifactKind, assets: &Assets) -> Result<Artifact, String> {
        let ctx = EngineContext { assets, renderer: &self.renderer };
        let asset = assets.put(bytes, mime(kind)).unwrap();
        designllm_xlsx::WorkbookEngine.open(&OpenInput { kind, title: "Excel print".into(), asset }, &ctx).map_err(|e| e.message)
    }

    fn change(&self, artifact: &Artifact, ops: &[Operation], assets: &Assets) -> Result<Artifact, String> {
        let ctx = EngineContext { assets, renderer: &self.renderer };
        designllm_xlsx::WorkbookEngine.prepare_change(artifact, ops, &ctx).map(|p| p.artifact).map_err(|e| e.message)
    }

    fn save(&self, artifact: &Artifact, assets: &Assets) -> Vec<u8> {
        let ctx = EngineContext { assets, renderer: &self.renderer };
        designllm_xlsx::WorkbookEngine.encode_native(artifact, &ctx).unwrap().bytes
    }

    /// The PDF the export route writes (`crates/core/src/files.rs` `export_encoded`): pictures and chart parts from the native
    /// workbook, the workbook layout, and the PDF encoder.
    fn pdf(&self, artifact: &Artifact, assets: &Assets) -> Result<Vec<u8>, String> {
        let ArtifactBody::Workbook(sheets) = &artifact.body else { return Err("not a workbook".into()) };
        let native = assets.read(&artifact.native.as_ref().unwrap().asset).unwrap();
        let pkg = Package::open(&native).unwrap();
        let mut images = BTreeMap::new();
        let mut charts = BTreeMap::new();
        for d in sheets.iter().flat_map(|s| s.drawings.iter()) {
            match &d.kind {
                WorkbookDrawingKind::Picture { media, .. } | WorkbookDrawingKind::Chart { media: Some(media), .. } => {
                    if let Ok(data) = pkg.part(media) {
                        if let Some((mime, w, h)) = designllm_workbook_render::picture_info(data) {
                            let asset = assets.put(data, mime).unwrap();
                            images.insert(media.clone(), designllm_workbook_render::WorkbookImage { asset, width_px: w, height_px: h });
                        }
                    }
                }
                _ => {}
            }
            if let WorkbookDrawingKind::Chart { part, .. } = &d.kind {
                if let (false, Ok(data)) = (part.is_empty(), pkg.part(part)) {
                    charts.insert(part.clone(), data.to_vec());
                }
            }
        }
        if !charts.is_empty() {
            if let Ok(theme) = pkg.part("xl/theme/theme1.xml") {
                charts.insert("xl/theme/theme1.xml".into(), theme.to_vec());
            }
        }
        let options = designllm_workbook_render::LayoutOptions { file_name: "case.xlsx".into(), images, charts, ..Default::default() };
        let scene = designllm_workbook_render::layout(sheets, &self.renderer, &options).map_err(|e| e.message)?;
        if scene.pages.is_empty() {
            return Err("the workbook has no printable pages".into());
        }
        let profile = RenderProfile { dpi: 144, transparent: false };
        self.renderer.encode(&scene, "pdf", &profile, assets).map(|o| o.bytes).map_err(|e| e.message)
    }
}

fn mime(kind: ArtifactKind) -> &'static str {
    if kind == ArtifactKind::Xlsm { "application/vnd.ms-excel.sheet.macroEnabled.12" } else { "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" }
}

// ---------------------------------------------------------------- PDF facts

/// The markers of a text: matched with whitespace removed, left to right without overlap.
fn markers(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    let (mut found, mut i) = (Vec::new(), 0);
    while i < chars.len() {
        if is_marker(&chars[i..]) {
            found.push(chars[i..i + 7].iter().collect());
            i += 7;
        } else {
            i += 1;
        }
    }
    found
}

fn is_marker(s: &[char]) -> bool {
    s.len() >= 7 && s[0] == 'R' && s[1..4].iter().all(char::is_ascii_digit) && s[4] == 'C' && s[5..7].iter().all(char::is_ascii_digit)
}

/// A token with every marker replaced by U+0001.
fn without_markers(token: &str) -> String {
    let chars: Vec<char> = token.chars().collect();
    let (mut out, mut i) = (String::new(), 0);
    while i < chars.len() {
        if is_marker(&chars[i..]) {
            out.push('\u{1}');
            i += 7;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn numeric(c: char) -> bool {
    c.is_ascii_digit() || c == '.' || c == ','
}

/// Non-overlapping occurrences of `probe` in `token`. A probe that starts (ends) with a digit, '.' or ',' must not continue a
/// number on that side, as the oracle's `count_probe` does. Such probes are counted per whitespace-separated token so the order
/// of text runs cannot join two numbers; any other probe is counted in the text without whitespace, so vertical text written
/// glyph by glyph still matches (`page_facts` in the oracle).
fn count_probe(token: &str, probe: &str) -> usize {
    let (first, last) = (probe.chars().next().unwrap(), probe.chars().last().unwrap());
    let (mut n, mut i) = (0, 0);
    while let Some(j) = token[i..].find(probe).map(|j| j + i) {
        let k = j + probe.len();
        let before = numeric(first) && token[..j].chars().last().is_some_and(numeric);
        let after = numeric(last) && token[k..].chars().next().is_some_and(numeric);
        if before || after {
            i = j + first.len_utf8();
        } else {
            n += 1;
            i = k;
        }
    }
    n
}

fn compress(found: &[String]) -> Value {
    let mut cols: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for m in found {
        cols.entry(m[5..7].parse().unwrap()).or_default().insert(m[1..4].parse().unwrap());
    }
    let mut out = serde_json::Map::new();
    for (c, rows) in cols {
        let mut ranges: Vec<[u32; 2]> = Vec::new();
        for r in rows {
            match ranges.last_mut() {
                Some(last) if last[1] + 1 == r => last[1] = r,
                _ => ranges.push([r, r]),
            }
        }
        out.insert(col_letters(c), json!(ranges));
    }
    Value::Object(out)
}

/// Per page: markers, probe counts and image placements, as the oracle records them.
fn pdf_facts(pdf: &[u8], probes: &[String]) -> Vec<Value> {
    let assets = Assets::default();
    let asset = assets.put(pdf, "application/pdf").unwrap();
    let extraction = designllm_sources::extract_pdf_scope(&asset, &[], &assets).unwrap();
    let mut texts = vec![String::new(); extraction.page_count as usize];
    for e in &extraction.evidence {
        let page = &mut texts[e.physical_page_index.unwrap() as usize];
        page.push_str(&e.text);
        page.push('\n');
    }
    let doc = lopdf::Document::load_mem(pdf).unwrap();
    let pages: Vec<lopdf::ObjectId> = doc.get_pages().into_values().collect();
    let images: Vec<usize> = pages.iter().map(|page| image_placements(&doc, *page)).collect();
    let sizes: Vec<Value> = pages.iter().map(|page| page_size(&doc, *page)).collect();
    if std::env::var_os("DLT_PRINT_DUMP").is_some() {
        for (i, text) in texts.iter().enumerate() {
            eprintln!("--- product page {}\n{text}", i + 1);
        }
    }
    texts.iter().zip(images).zip(sizes).map(|((text, images), size)| {
        let tokens: Vec<String> = text.split_whitespace().map(without_markers).collect();
        let rest = without_markers(&text.chars().filter(|c| !c.is_whitespace()).collect::<String>());
        let counts: serde_json::Map<String, Value> = probes.iter().filter_map(|p| {
            let numeric_edge = p.starts_with(numeric) || p.ends_with(numeric);
            let n: usize = if numeric_edge { tokens.iter().map(|t| count_probe(t, p)).sum() } else { rest.matches(p.as_str()).count() };
            (n > 0).then(|| (p.clone(), json!(n)))
        }).collect();
        json!({"markers": compress(&markers(text)), "probes": counts, "images": images, "size": size})
    }).collect()
}

/// The page's media box in whole points, [width, height], looked up through the page tree.
fn page_size(doc: &lopdf::Document, page: lopdf::ObjectId) -> Value {
    let mut id = page;
    loop {
        let dict = doc.get_dictionary(id).unwrap();
        if let Ok(b) = dict.get(b"MediaBox").and_then(|b| doc.dereference(b)).and_then(|(_, b)| b.as_array()) {
            let n: Vec<f64> = b.iter().map(|x| x.as_float().map(f64::from).or_else(|_| x.as_i64().map(|i| i as f64)).unwrap()).collect();
            return json!([((n[2] - n[0]).abs()).round() as i64, ((n[3] - n[1]).abs()).round() as i64]);
        }
        id = dict.get(b"Parent").and_then(|p| p.as_reference()).unwrap();
    }
}

fn image_placements(doc: &lopdf::Document, page: lopdf::ObjectId) -> usize {
    let content = lopdf::content::Content::decode(&doc.get_page_content(page)).unwrap();
    let (res, ids) = doc.get_page_resources(page).unwrap();
    let mut dicts: Vec<&lopdf::Dictionary> = res.into_iter().collect();
    dicts.extend(ids.iter().filter_map(|id| doc.get_dictionary(*id).ok()));
    let is_image = |name: &[u8]| {
        dicts.iter().any(|d| {
            d.get(b"XObject").ok().and_then(|x| doc.dereference(x).ok()).and_then(|(_, x)| x.as_dict().ok())
                .and_then(|x| x.get(name).ok()).and_then(|o| doc.dereference(o).ok()).and_then(|(_, o)| o.as_stream().ok())
                .is_some_and(|s| s.dict.get(b"Subtype").ok().and_then(|t| t.as_name().ok()) == Some(b"Image".as_slice()))
        })
    };
    content.operations.iter().filter(|op| op.operator == "Do").filter(|op| op.operands.first().and_then(|o| o.as_name().ok()).is_some_and(is_image)).count()
}

fn probes_of(case_probes: &[String], excel_pdf: &Value) -> Vec<String> {
    let mut out: BTreeSet<String> = case_probes.iter().cloned().collect();
    out.extend(excel_pdf["words"].as_array().unwrap().iter().map(|w| st(w).to_owned()));
    out.into_iter().collect()
}

fn describe_markers(excel: &Value, actual: &Value) -> String {
    let expand = |v: &Value| -> BTreeSet<String> {
        obj(v).into_iter().flat_map(|(c, ranges)| {
            ranges.as_array().unwrap().iter().flat_map(|r| (r[0].as_u64().unwrap()..=r[1].as_u64().unwrap()).map(|row| format!("{c}{row}")).collect::<Vec<_>>()).collect::<Vec<_>>()
        }).collect()
    };
    let (e, a) = (expand(excel), expand(actual));
    let missing: Vec<_> = e.difference(&a).cloned().collect();
    let extra: Vec<_> = a.difference(&e).cloned().collect();
    format!("missing {} {:?}, extra {} {:?}", missing.len(), missing.iter().take(6).collect::<Vec<_>>(), extra.len(), extra.iter().take(6).collect::<Vec<_>>())
}

/// Excel's pages against the product's: key -> description.
fn compare_pdf(id: &str, excel: &[Value], actual: &[Value], out: &mut BTreeMap<String, String>) {
    if excel.len() != actual.len() {
        out.insert(format!("pdf {id} pages"), format!("Excel {} pages, product {}", excel.len(), actual.len()));
    }
    for (i, (e, a)) in excel.iter().zip(actual).enumerate() {
        let page = i + 1;
        if e["markers"] != a["markers"] {
            out.insert(format!("pdf {id} page {page} markers"), describe_markers(&e["markers"], &a["markers"]));
        }
        if e["probes"] != a["probes"] {
            let keys: BTreeSet<&String> = e["probes"].as_object().unwrap().keys().chain(a["probes"].as_object().unwrap().keys()).collect();
            let diff: Vec<String> = keys.into_iter().filter(|k| e["probes"].get(*k) != a["probes"].get(*k))
                .map(|k| format!("{k} {}/{}", e["probes"].get(k).unwrap_or(&json!(0)), a["probes"].get(k).unwrap_or(&json!(0)))).collect();
            out.insert(format!("pdf {id} page {page} text"), format!("Excel/product counts: {}", diff.join(", ")));
        }
        if e["size"] != a["size"] {
            out.insert(format!("pdf {id} page {page} size"), format!("Excel {}, product {}", e["size"], a["size"]));
        }
        if e["images"] != a["images"] {
            out.insert(format!("pdf {id} page {page} images"), format!("Excel {}, product {}", e["images"], a["images"]));
        }
    }
}

// ---------------------------------------------------------------- chart facts

fn child<'a, 'i>(node: roxmltree::Node<'a, 'i>, tag: &str) -> Option<roxmltree::Node<'a, 'i>> {
    node.children().find(|n| n.has_tag_name((C_NS, tag)))
}

fn val_of(node: Option<roxmltree::Node<'_, '_>>, tag: &str) -> Value {
    node.and_then(|n| child(n, tag)).and_then(|n| n.attribute("val")).map(|v| json!(v)).unwrap_or(Value::Null)
}

fn rich_text(node: roxmltree::Node<'_, '_>) -> String {
    node.descendants().filter(|n| n.has_tag_name((A_NS, "t"))).filter_map(|n| n.text()).collect()
}

fn chart_text(el: Option<roxmltree::Node<'_, '_>>) -> Value {
    let Some(el) = el else { return Value::Null };
    if let Some(tx) = child(el, "tx") {
        if let Some(r) = child(tx, "strRef") {
            return json!(format!("={}", child(r, "f").and_then(|f| f.text()).unwrap_or("")));
        }
        if let Some(rich) = child(tx, "rich") {
            return json!(rich_text(rich));
        }
        if let Some(v) = child(tx, "v") {
            return json!(v.text().unwrap_or(""));
        }
    }
    json!("(auto)")
}

fn ref_of(el: Option<roxmltree::Node<'_, '_>>) -> Value {
    let Some(el) = el else { return Value::Null };
    for kind in ["numRef", "strRef", "multiLvlStrRef"] {
        if let Some(r) = child(el, kind) {
            return child(r, "f").and_then(|f| f.text()).map(|t| json!(t)).unwrap_or(Value::Null);
        }
    }
    if child(el, "numLit").is_some() || child(el, "strLit").is_some() {
        return json!("(literal)");
    }
    Value::Null
}

fn cache_of(el: Option<roxmltree::Node<'_, '_>>) -> Value {
    let Some(el) = el else { return Value::Null };
    for (kind, cache) in [("numRef", Some("numCache")), ("strRef", Some("strCache")), ("numLit", None), ("strLit", None)] {
        let Some(r) = child(el, kind) else { continue };
        let data = match cache {
            Some(c) => match child(r, c) {
                Some(d) => d,
                None => return Value::Null,
            },
            None => r,
        };
        let count = child(data, "ptCount").and_then(|c| c.attribute("val")).map(|v| json!(v.parse::<u64>().unwrap())).unwrap_or(Value::Null);
        let mut pts: Vec<(u64, String)> = data.children().filter(|n| n.has_tag_name((C_NS, "pt")))
            .map(|p| (p.attribute("idx").unwrap().parse().unwrap(), child(p, "v").and_then(|v| v.text()).unwrap_or("").to_owned())).collect();
        pts.sort();
        return json!([count, pts.into_iter().map(|(i, v)| json!([i, v])).collect::<Vec<_>>()]);
    }
    Value::Null
}

/// The facts the oracle's `chart_facts` records, read the same way.
fn chart_facts(xml: &[u8]) -> Value {
    let text = std::str::from_utf8(xml).unwrap();
    let doc = roxmltree::Document::parse(text).unwrap();
    let chart = child(doc.root_element(), "chart").unwrap();
    let plot = child(chart, "plotArea").unwrap();
    let axes_el: Vec<_> = plot.children().filter(|n| n.is_element() && n.tag_name().namespace() == Some(C_NS) && ["catAx", "valAx", "dateAx", "serAx"].contains(&n.tag_name().name())).collect();
    let ids: Vec<Value> = axes_el.iter().map(|a| val_of(Some(*a), "axId")).collect();
    let index_of = |v: &Value| ids.iter().position(|x| x == v).map(|i| json!(i)).unwrap_or(Value::Null);
    let (mut groups, mut series) = (Vec::new(), Vec::new());
    for el in plot.children().filter(|n| n.is_element() && n.tag_name().name().ends_with("Chart")) {
        let gi = groups.len();
        groups.push(json!({"type": el.tag_name().name(), "dir": val_of(Some(el), "barDir"), "grouping": val_of(Some(el), "grouping"),
            "axes": el.children().filter(|n| n.has_tag_name((C_NS, "axId"))).map(|a| index_of(&json!(a.attribute("val").unwrap()))).collect::<Vec<_>>()}));
        for ser in el.children().filter(|n| n.has_tag_name((C_NS, "ser"))) {
            let mut s = json!({"group": gi, "idx": val_of(Some(ser), "idx"), "order": val_of(Some(ser), "order"), "tx": null});
            if let Some(tx) = child(ser, "tx") {
                s["tx"] = match child(tx, "strRef") {
                    Some(r) => json!(format!("={}", child(r, "f").and_then(|f| f.text()).unwrap_or(""))),
                    None => child(tx, "v").map(|v| json!(v.text().unwrap_or(""))).unwrap_or(Value::Null),
                };
            }
            for (field, tag) in [("cat", "cat"), ("val", "val"), ("x", "xVal"), ("y", "yVal")] {
                let part = child(ser, tag);
                s[field] = ref_of(part);
                s[format!("{field}_cache")] = cache_of(part);
            }
            series.push(s);
        }
    }
    let axes: Vec<Value> = axes_el.iter().map(|el| {
        let scaling = child(*el, "scaling");
        let fmt = child(*el, "numFmt");
        json!({"kind": el.tag_name().name(), "pos": val_of(Some(*el), "axPos"), "delete": val_of(Some(*el), "delete") == json!("1"),
            "cross": index_of(&val_of(Some(*el), "crossAx")), "orientation": val_of(scaling, "orientation"), "min": val_of(scaling, "min"),
            "max": val_of(scaling, "max"), "major": val_of(Some(*el), "majorUnit"), "fmt": fmt.and_then(|f| f.attribute("formatCode")),
            "linked": fmt.and_then(|f| f.attribute("sourceLinked")), "title": chart_text(child(*el, "title"))})
    }).collect();
    let legend = child(chart, "legend");
    json!({"title": chart_text(child(chart, "title")), "auto_title_deleted": val_of(Some(chart), "autoTitleDeleted"),
        "legend": legend.map(|l| val_of(Some(l), "legendPos")).unwrap_or(Value::Null), "groups": groups, "series": series, "axes": axes})
}

fn rels_of(pkg: &Package, owner: &str) -> Vec<(String, String, String)> {
    let Ok(bytes) = pkg.part(&opc::rels_part_for(owner)) else { return Vec::new() };
    opc::parse_rels(bytes).unwrap().into_iter().filter(|r| !r.external)
        .map(|r| (r.id.clone(), r.rel_type.rsplit('/').next().unwrap().to_owned(), opc::resolve_target(owner, &r.target).unwrap()))
        .collect()
}

/// Sheet name -> chart facts of its drawing in anchor order, for every sheet with a chart.
fn saved_charts(bytes: &[u8]) -> BTreeMap<String, Vec<Value>> {
    let pkg = Package::open(bytes).unwrap();
    let book_xml = std::str::from_utf8(pkg.part("xl/workbook.xml").unwrap()).unwrap().to_owned();
    let book = roxmltree::Document::parse(&book_xml).unwrap();
    let targets: HashMap<String, String> = rels_of(&pkg, "xl/workbook.xml").into_iter().map(|(id, _, t)| (id, t)).collect();
    let mut out = BTreeMap::new();
    for sheet in book.descendants().filter(|n| n.has_tag_name((NS, "sheet"))) {
        let part = &targets[sheet.attribute((R_NS, "id")).unwrap()];
        let mut charts = Vec::new();
        for (_, kind, drawing) in rels_of(&pkg, part) {
            if kind != "drawing" {
                continue;
            }
            let by_id: HashMap<String, String> = rels_of(&pkg, &drawing).into_iter().filter(|r| r.1 == "chart").map(|(id, _, t)| (id, t)).collect();
            let xml = std::str::from_utf8(pkg.part(&drawing).unwrap()).unwrap().to_owned();
            let doc = roxmltree::Document::parse(&xml).unwrap();
            for frame in doc.descendants().filter(|n| n.has_tag_name((C_NS, "chart"))) {
                charts.push(chart_facts(pkg.part(&by_id[frame.attribute((R_NS, "id")).unwrap()]).unwrap()));
            }
        }
        if !charts.is_empty() {
            out.insert(sheet.attribute("name").unwrap().to_owned(), charts);
        }
    }
    out
}

fn same_scalar(a: &Value, b: &Value) -> bool {
    match (a.as_str().and_then(|x| x.parse::<f64>().ok()), b.as_str().and_then(|x| x.parse::<f64>().ok())) {
        (Some(x), Some(y)) => (x - y).abs() <= 1e-9 * x.abs().max(y.abs()).max(1.0),
        _ => a == b,
    }
}

fn same_cache(a: &Value, b: &Value) -> bool {
    match (a.as_array(), b.as_array()) {
        (Some(x), Some(y)) => {
            let (px, py) = (x[1].as_array().unwrap(), y[1].as_array().unwrap());
            x[0] == y[0] && px.len() == py.len() && px.iter().zip(py).all(|(p, q)| p[0] == q[0] && same_scalar(&p[1], &q[1]))
        }
        _ => a == b,
    }
}

fn compare_charts(id: &str, excel: &Value, actual: &BTreeMap<String, Vec<Value>>, out: &mut BTreeMap<String, String>) {
    let excel = obj(excel);
    let sheets: BTreeSet<&String> = excel.keys().chain(actual.keys()).collect();
    for sheet in sheets {
        let none = Vec::new();
        let e = excel.get(sheet).and_then(Value::as_array).unwrap_or(&none);
        let a = actual.get(sheet).unwrap_or(&none);
        if e.len() != a.len() {
            out.insert(format!("chart {id} {sheet} count"), format!("Excel {} charts, product {}", e.len(), a.len()));
        }
        for (n, (x, y)) in e.iter().zip(a).enumerate() {
            let key = |what: &str| format!("chart {id} {sheet} {n} {what}");
            for field in ["title", "auto_title_deleted", "legend", "groups"] {
                if x[field] != y[field] {
                    out.insert(key(field), format!("Excel {}, product {}", x[field], y[field]));
                }
            }
            // Series by their `order` (the plot groups list them group by group).
            let by_order = |v: &Value| {
                let mut list = v.as_array().unwrap().clone();
                list.sort_by_key(|s| s["order"].as_str().and_then(|o| o.parse::<u64>().ok()));
                list
            };
            let (xs, ys) = (by_order(&x["series"]), by_order(&y["series"]));
            if xs.len() != ys.len() {
                out.insert(key("series count"), format!("Excel {}, product {}", xs.len(), ys.len()));
            }
            for (i, (p, q)) in xs.iter().zip(&ys).enumerate() {
                for field in ["group", "idx", "order", "tx", "cat", "val", "x", "y"] {
                    if p[field] != q[field] {
                        out.insert(key(&format!("series {i} {field}")), format!("Excel {}, product {}", p[field], q[field]));
                    }
                }
                for field in ["cat_cache", "val_cache", "x_cache", "y_cache"] {
                    if !same_cache(&p[field], &q[field]) {
                        out.insert(key(&format!("series {i} {field}")), format!("Excel {}, product {}", p[field], q[field]));
                    }
                }
            }
            let (xa, ya) = (x["axes"].as_array().unwrap(), y["axes"].as_array().unwrap());
            if xa.len() != ya.len() {
                out.insert(key("axis count"), format!("Excel {}, product {}", xa.len(), ya.len()));
            }
            for (i, (p, q)) in xa.iter().zip(ya).enumerate() {
                for field in ["kind", "pos", "delete", "cross", "orientation", "fmt", "linked", "title"] {
                    if p[field] != q[field] {
                        out.insert(key(&format!("axis {i} {field}")), format!("Excel {}, product {}", p[field], q[field]));
                    }
                }
                for field in ["min", "max", "major"] {
                    if !same_scalar(&p[field], &q[field]) {
                        out.insert(key(&format!("axis {i} {field}")), format!("Excel {}, product {}", p[field], q[field]));
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------- cases

type Observed = (BTreeMap<String, String>, BTreeMap<String, String>);

/// (chart and refusal keys, PDF keys) of one format; PDF keys only with the layout fonts.
fn observe_print(case: &Value, meta: &Value, kind: ArtifactKind, product: &Product, invariants: &mut BTreeMap<String, String>) -> Observed {
    let id = st(&case["id"]);
    let (excel_keys, mut pdf_keys) = (BTreeMap::new(), BTreeMap::new());
    if !product.layout_fonts {
        return (excel_keys, pdf_keys);
    }
    let bytes = build(&print_sheets(case), meta, kind);
    let assets = Assets::default();
    let artifact = match product.open(&bytes, kind, &assets) {
        Ok(a) => a,
        Err(m) => {
            pdf_keys.insert(format!("pdf {id} open refused"), m);
            return (excel_keys, pdf_keys);
        }
    };
    let case_probes: Vec<String> = case["probes"].as_array().unwrap().iter().map(|p| st(p).to_owned()).collect();
    let probes = probes_of(&case_probes, &case["excel"]["pdf"]);
    pdf_and_reopen(id, &artifact, &assets, kind, product, &probes, &case["excel"]["pdf"]["pages"], &mut pdf_keys, invariants);
    (excel_keys, pdf_keys)
}

#[allow(clippy::too_many_arguments)]
fn pdf_and_reopen(id: &str, artifact: &Artifact, assets: &Assets, kind: ArtifactKind, product: &Product, probes: &[String], excel_pages: &Value,
                  pdf_keys: &mut BTreeMap<String, String>, invariants: &mut BTreeMap<String, String>) {
    let first = match product.pdf(artifact, assets) {
        Ok(pdf) => pdf_facts(&pdf, probes),
        Err(m) => {
            pdf_keys.insert(format!("pdf {id} refused"), m);
            return;
        }
    };
    compare_pdf(id, excel_pages.as_array().unwrap(), &first, pdf_keys);
    // The saved file, opened again, prints the same pages. Checked on XLSX; XLSM is held to XLSX by the format invariant.
    if kind == ArtifactKind::Xlsm {
        return;
    }
    let saved = product.save(artifact, assets);
    let again_assets = Assets::default();
    let again = product.open(&saved, kind, &again_assets).and_then(|a| product.pdf(&a, &again_assets)).map(|pdf| pdf_facts(&pdf, probes));
    match again {
        Ok(pages) if pages == first => {}
        Ok(pages) => {
            let mut diff = BTreeMap::new();
            compare_pdf(id, &first, &pages, &mut diff);
            invariants.insert(format!("pdf reopen {id}"), format!("{:?}", diff.keys().collect::<Vec<_>>()));
        }
        Err(m) => {
            invariants.insert(format!("pdf reopen {id}"), format!("reopen refused: {m}"));
        }
    }
}

fn chart_type(xl: i64) -> WorkbookChartType {
    match xl {
        51 => WorkbookChartType::ColumnClustered,
        57 => WorkbookChartType::BarClustered,
        4 => WorkbookChartType::Line,
        5 => WorkbookChartType::Pie,
        -4169 => WorkbookChartType::Scatter,
        1 => WorkbookChartType::Area,
        other => panic!("chart type {other}"),
    }
}

/// The product operations for a chart case's edit. Err(reason) when the product has no way to express it.
fn chart_ops(case: &Value, input: &Value, artifact: &Artifact) -> Result<Vec<Operation>, String> {
    let order: Vec<&str> = input["order"].as_array().unwrap().iter().map(st).collect();
    let index = |name: &str| (order.iter().position(|n| *n == name).unwrap() + 1).to_string();
    let chart_sheet = st(&input["chart_sheet"]);
    let op = &case["op"];
    let office = |edit: OfficeEdit| Operation::EditOfficeObject { object_id: index(chart_sheet), edit };
    let spec = || -> Result<designllm_contracts::WorkbookChartSpec, String> {
        let ArtifactBody::Workbook(sheets) = &artifact.body else { unreachable!() };
        let sheet = &sheets[order.iter().position(|n| *n == chart_sheet).unwrap()];
        match sheet.drawings.first().map(|d| &d.kind) {
            Some(WorkbookDrawingKind::Chart { spec: Some(spec), .. }) => Ok(spec.clone()),
            _ => Err("the product does not read this chart's spec, so EditChart cannot be built".into()),
        }
    };
    Ok(match st(&op["op"]) {
        "touch" => vec![Operation::SetText { node_id: format!("{}!{}", index(st(&op["sheet"])), st(&op["cell"])), text: st(&op["text"]).into() }],
        "set_data" => vec![office(OfficeEdit::SetChartData { index: 0, data: st(&op["range"]).into() })],
        "delete_sheet" => vec![Operation::RemovePage { page_id: index(st(&op["sheet"])) }],
        "insert" => vec![office(OfficeEdit::InsertChart { data: st(&op["range"]).into(), place: st(&op["at"]).into(), chart_type: chart_type(op["type"].as_i64().unwrap()) })],
        "edit_title" => {
            let mut s = spec()?;
            s.title = Some(st(&op["title"]).into());
            vec![office(OfficeEdit::EditChart { index: 0, spec: s })]
        }
        "change_type" => {
            let mut s = spec()?;
            s.chart_type = chart_type(op["type"].as_i64().unwrap());
            s.series.iter_mut().for_each(|x| x.chart_type = None);
            vec![office(OfficeEdit::EditChart { index: 0, spec: s })]
        }
        "add_series" => {
            let mut s = spec()?;
            let new = &op["series"];
            s.series.push(WorkbookChartSeries { name_ref: Some(st(&new["name"]).into()), name: None, values: st(&new["values"]).into(),
                x_values: new["x"].as_str().map(str::to_owned), color: None, chart_type: None });
            vec![office(OfficeEdit::EditChart { index: 0, spec: s })]
        }
        other => panic!("chart op {other}"),
    })
}

fn observe_chart(case: &Value, meta: &Value, kind: ArtifactKind, product: &Product, invariants: &mut BTreeMap<String, String>) -> Observed {
    let id = st(&case["id"]);
    let input = &meta["meta"]["inputs"][st(&case["input"])];
    let (mut excel_keys, mut pdf_keys) = (BTreeMap::new(), BTreeMap::new());
    let bytes = build(&chart_sheets(input), &meta["meta"], kind);
    let assets = Assets::default();
    let artifact = product.open(&bytes, kind, &assets).unwrap();
    let changed = chart_ops(case, input, &artifact).and_then(|ops| product.change(&artifact, &ops, &assets));
    let changed = match (changed, case["excel"].get("error")) {
        (Err(m), None) => {
            excel_keys.insert(format!("chart {id} refused"), format!("Excel applied it, the product refused: {m}"));
            return (excel_keys, pdf_keys);
        }
        (Err(_), Some(_)) => return (excel_keys, pdf_keys),
        (Ok(_), Some(e)) => {
            excel_keys.insert(format!("chart {id} accepted"), format!("Excel refused it ({e}), the product applied it"));
            return (excel_keys, pdf_keys);
        }
        (Ok(a), None) => a,
    };
    let saved = product.save(&changed, &assets);
    compare_charts(id, &case["excel"]["charts"], &saved_charts(&saved), &mut excel_keys);
    if product.layout_fonts {
        let probes = probes_of(&[], &case["excel"]["pdf"]);
        let mut case_probes: BTreeSet<String> = probes.into_iter().collect();
        for name in input["order"].as_array().unwrap() {
            case_probes.extend(obj(&input["sheets"][st(name)]).values().filter_map(|v| v.as_str().map(str::to_owned)));
        }
        case_probes.extend(["CHTMAIN", "CHTEDIT", "AXVT", "AXCT", "AXST", "TOUCH", "RPTHEAD"].map(str::to_owned));
        let probes: Vec<String> = case_probes.into_iter().collect();
        pdf_and_reopen(id, &changed, &assets, kind, product, &probes, &case["excel"]["pdf"]["pages"], &mut pdf_keys, invariants);
    }
    (excel_keys, pdf_keys)
}

fn replay() -> (BTreeMap<String, String>, bool) {
    let mut lines = CASES.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    let meta = lines.next().unwrap();
    let cases: Vec<Value> = lines.collect();
    assert_eq!(meta["meta"]["cases"].as_u64().unwrap() as usize, cases.len());
    let product = Product::new();
    if !product.layout_fonts {
        eprintln!("excel_print_axes: Malgun Gothic is not installed; the PDF comparisons are skipped");
    }
    let only = std::env::var("DLT_PRINT_CASE").ok();
    let mut found = BTreeMap::new();
    for case in &cases {
        let id = st(&case["id"]);
        if only.as_deref().is_some_and(|p| !id.starts_with(p)) {
            continue;
        }
        let mut invariants = BTreeMap::new();
        let observe = |kind, invariants: &mut BTreeMap<String, String>| match st(&case["family"]) {
            "print" => observe_print(case, &meta["meta"], kind, &product, invariants),
            "chart" => observe_chart(case, &meta, kind, &product, invariants),
            family => panic!("family {family}"),
        };
        let xlsx = observe(ArtifactKind::Xlsx, &mut invariants);
        let xlsm = observe(ArtifactKind::Xlsm, &mut BTreeMap::new());
        if xlsx.0 != xlsm.0 {
            found.insert(format!("format {id}"), "XLSX and XLSM chart observations differ".to_owned());
        }
        if xlsx.1 != xlsm.1 {
            found.insert(format!("pdf format {id}"), "XLSX and XLSM PDF observations differ".to_owned());
        }
        found.extend(xlsx.0);
        found.extend(xlsx.1);
        found.extend(invariants);
    }
    (found, product.layout_fonts)
}

/// The found keys must equal the listed keys exactly. Without the layout fonts the `pdf` lines are not checked.
fn ratchet(found: &BTreeMap<String, String>, layout_measured: bool) {
    let file = "excel_print_axes_known.txt";
    let known: BTreeSet<String> = KNOWN.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter(|l| layout_measured || !l.starts_with("pdf ")).map(str::to_owned).collect();
    let new: Vec<_> = found.iter().filter(|(k, _)| !known.contains(*k)).map(|(k, v)| format!("{k}  ({v})")).collect();
    let gone: Vec<_> = known.iter().filter(|k| !found.contains_key(*k)).cloned().collect();
    eprintln!("{file}: {} differences and invariant breaks, {} listed", found.len(), known.len());
    if std::env::var_os("DLT_WRITE_KNOWN").is_some() && layout_measured {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join(file);
        let head: String = KNOWN.lines().take_while(|l| l.starts_with('#')).map(|l| format!("{l}\n")).collect();
        let body: String = found.keys().map(|k| format!("{k}\n")).collect();
        std::fs::write(path, head + &body).unwrap();
    }
    assert!(new.is_empty() && gone.is_empty(), "new:\n{}\n\nno longer differs (remove from {file}):\n{}", new.join("\n"), gone.join("\n"));
}

#[test]
fn excel_print_known_differences_only() {
    if std::env::var_os("DLT_PRINT_CASE").is_some() {
        return;
    }
    let (found, layout_measured) = replay();
    ratchet(&found, layout_measured);
}

#[test]
#[ignore = "Strict Excel equality and invariants for printing and charts; open issues are listed in excel_print_axes_known.txt"]
fn excel_print_strict() {
    let (found, _) = replay();
    assert!(found.is_empty(), "{} differences:\n{}", found.len(), found.iter().map(|(k, v)| format!("{k}  ({v})")).collect::<Vec<_>>().join("\n"));
}

// ---------------------------------------------------------------- reopen in Excel (docs/office/excel-reopen.md)
// The same comparison as crates/formats/xlsx/src/audit_regression_tests/excel_axes.rs (`reopen_*`), for this module's files:
// `DLT_EXCEL_DUMP=<dir>` writes every product file and its view for tests/excel-oracle/excel_reopen.py, and the ratchet holds
// the `reopen <module> ...` lines of the shared excel_reopen_known.txt.
mod reopen {
    use designllm_contracts::{sha256, ArtifactKind};
    use designllm_package::{opc, Package};
    use serde_json::{json, Value};
    use std::collections::{BTreeMap, BTreeSet};

    const RECORDS: &str = include_str!("../../../docs/office/excel-reopen.jsonl");
    pub const KNOWN: &str = include_str!("../../formats/xlsx/src/audit_regression_tests/excel_reopen_known.txt");

    fn doc(xml: &[u8]) -> roxmltree::Document<'_> {
        roxmltree::Document::parse(std::str::from_utf8(xml).unwrap().trim_start_matches('\u{feff}')).unwrap()
    }

    fn kid<'a, 'i>(node: roxmltree::Node<'a, 'i>, name: &str) -> Option<roxmltree::Node<'a, 'i>> {
        node.children().find(|n| n.tag_name().name() == name)
    }

    fn series_ref(ser: roxmltree::Node, names: &[&str]) -> Value {
        names.iter().filter_map(|n| kid(ser, n)).flat_map(|e| e.children()).find_map(|r| kid(r, "f")).and_then(|f| f.text()).map(|t| json!(t)).unwrap_or(Value::Null)
    }

    fn view(bytes: &[u8]) -> Value {
        let pkg = Package::open(bytes).unwrap();
        let rels = |owner: &str| -> Vec<(String, String, String)> {
            let Ok(xml) = pkg.part(&opc::rels_part_for(owner)) else { return Vec::new() };
            opc::parse_rels(xml).unwrap().into_iter().filter(|r| !r.external)
                .map(|r| (r.id.clone(), r.rel_type.rsplit('/').next().unwrap().to_owned(), opc::resolve_target(owner, &r.target).unwrap()))
                .collect()
        };
        let strings: Vec<String> = pkg.part("xl/sharedStrings.xml").ok().map(|xml| {
            let d = doc(xml);
            d.root_element().children().filter(|n| n.tag_name().name() == "si").map(|si| {
                let runs = si.children().filter(|n| n.tag_name().name() == "r").filter_map(|r| kid(r, "t"));
                kid(si, "t").into_iter().chain(runs).filter_map(|t| t.text()).collect()
            }).collect()
        }).unwrap_or_default();
        let book_rels = rels("xl/workbook.xml");
        let book_xml = pkg.part("xl/workbook.xml").unwrap().to_vec();
        let book = doc(&book_xml);
        let (mut sheets, mut cells, mut pivots, mut charts) = (Vec::new(), serde_json::Map::new(), Vec::new(), Vec::new());
        for tab in book.descendants().filter(|n| n.tag_name().name() == "sheet") {
            let name = tab.attribute("name").unwrap();
            sheets.push(json!({"name": name, "state": tab.attribute("state").unwrap_or("visible")}));
            let rid = tab.attributes().find(|a| a.name() == "id" && a.namespace().is_some_and(|ns| ns.contains("relationships"))).unwrap().value();
            let Some((_, _, part)) = book_rels.iter().find(|r| r.0 == rid) else { continue };
            let xml = pkg.part(part).unwrap().to_vec();
            let d = doc(&xml);
            for c in d.descendants().filter(|n| n.tag_name().name() == "c") {
                let f = kid(c, "f");
                let v = kid(c, "v").and_then(|v| v.text()).map(str::to_owned);
                let (t, value) = match c.attribute("t").unwrap_or("n") {
                    "s" => ("str".to_owned(), v.map(|i| strings[i.parse::<usize>().unwrap()].clone())),
                    "inlineStr" => ("str".to_owned(), kid(c, "is").map(|is| is.descendants().filter(|n| n.tag_name().name() == "t" && n.parent().is_some_and(|p| p.tag_name().name() != "rPh")).filter_map(|n| n.text()).collect())),
                    t => (t.to_owned(), v),
                };
                if f.is_none() && value.is_none() {
                    continue;
                }
                let mut cell = json!({"t": t, "v": value});
                if let Some(f) = f {
                    cell["f"] = json!(f.text().unwrap_or(""));
                }
                cells.insert(format!("{name}!{}", c.attribute("r").unwrap()), cell);
            }
            for (_, kind, target) in rels(part) {
                if kind == "pivotTable" {
                    let xml = pkg.part(&target).unwrap().to_vec();
                    let d = doc(&xml);
                    let root = d.root_element();
                    pivots.push(json!({"sheet": name, "name": root.attribute("name"), "ref": kid(root, "location").and_then(|l| l.attribute("ref"))}));
                } else if kind == "drawing" {
                    let targets = rels(&target);
                    let xml = pkg.part(&target).unwrap().to_vec();
                    let d = doc(&xml);
                    for frame in d.descendants().filter(|n| n.tag_name().name() == "chart") {
                        let Some(id) = frame.attributes().find(|a| a.name() == "id").map(|a| a.value()) else { continue };
                        let Some((_, _, chart)) = targets.iter().find(|r| r.0 == id) else { continue };
                        let xml = pkg.part(chart).unwrap().to_vec();
                        let d = doc(&xml);
                        let mut series: Vec<(u64, Value)> = d.descendants().filter(|n| n.tag_name().name() == "ser").map(|ser| {
                            let order = kid(ser, "order").and_then(|o| o.attribute("val")).and_then(|o| o.parse().ok()).unwrap_or(u64::MAX);
                            (order, json!([series_ref(ser, &["tx"]), series_ref(ser, &["cat", "xVal"]), series_ref(ser, &["val", "yVal"])]))
                        }).collect();
                        series.sort_by_key(|s| s.0);
                        charts.push(json!({"sheet": name, "series": series.into_iter().map(|s| s.1).collect::<Vec<_>>()}));
                    }
                }
            }
        }
        json!({"sheets": sheets, "cells": cells, "pivots": pivots, "charts": charts})
    }

    fn steady(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(i) = rest.find(['{', 'r', 'W']) {
            out.push_str(&rest[..i]);
            rest = &rest[i..];
            let b = rest.as_bytes();
            let guid = b[0] == b'{' && b.len() >= 38 && b[37] == b'}' && b[1..37].iter().enumerate().all(|(k, c)| if [8, 13, 18, 23].contains(&k) { *c == b'-' } else { c.is_ascii_hexdigit() });
            if guid {
                out.push_str("{GUID}");
                rest = &rest[38..];
            } else if let Some(tail) = rest.strip_prefix("refreshedDate=\"") {
                let end = tail.find('"').unwrap();
                out.push_str("refreshedDate=\"\"");
                rest = &tail[end + 1..];
            } else if let Some(tail) = rest.strip_prefix("W3CDTF\">") {
                let end = tail.find('<').unwrap_or(tail.len());
                out.push_str("W3CDTF\">");
                rest = &tail[end..];
            } else {
                out.push_str(&rest[..1]);
                rest = &rest[1..];
            }
        }
        out + rest
    }

    fn content_hash(bytes: &[u8]) -> String {
        let pkg = Package::open(bytes).unwrap();
        let mut names = pkg.names();
        names.sort();
        let mut all = Vec::new();
        for name in names {
            let part = pkg.part(&name).unwrap();
            all.extend_from_slice(name.as_bytes());
            all.push(0);
            match std::str::from_utf8(part) {
                Ok(text) => all.extend_from_slice(steady(text).as_bytes()),
                Err(_) => all.extend_from_slice(part),
            }
            all.push(0);
        }
        sha256(&all)[..16].to_owned()
    }

    fn kind_name(kind: ArtifactKind) -> &'static str {
        if kind == ArtifactKind::Xlsm { "xlsm" } else { "xlsx" }
    }

    fn same_value(a: &Value, b: &Value) -> bool {
        if a["t"] != b["t"] {
            return false;
        }
        match (a["t"].as_str(), a["v"].as_str(), b["v"].as_str()) {
            (Some("n"), Some(x), Some(y)) => {
                let (x, y) = (x.parse::<f64>().unwrap(), y.parse::<f64>().unwrap());
                (x - y).abs() <= 1e-10 * x.abs().max(y.abs()).max(1.0)
            }
            _ => a["v"] == b["v"],
        }
    }

    fn differences(view: &Value, excel: &Value) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        if excel["opened"] != json!(true) {
            out.insert("not opened".to_owned(), excel["error"].to_string());
            let repair = &excel["repair"];
            if repair["opened"] != json!(true) {
                out.insert("repair failed".to_owned(), repair["error"].to_string());
            }
            for record in repair["records"].as_array().into_iter().flatten() {
                out.insert(format!("repaired {}", record.as_str().unwrap()), "Excel's repair log".to_owned());
            }
        }
        let blank = json!({"t": "blank", "v": null});
        for stage in ["open", "calc"] {
            for (cell, read) in excel[stage].as_object().into_iter().flatten() {
                let mine = view["cells"].get(cell).map(|c| json!({"t": c["t"], "v": c["v"]})).filter(|c| !c["v"].is_null()).unwrap_or_else(|| blank.clone());
                if !same_value(read, &mine) {
                    out.insert(format!("{stage} {cell}"), format!("Excel {read}, product {mine}"));
                }
            }
        }
        for (cell, formula) in excel["formula"].as_object().into_iter().flatten() {
            let mine = view["cells"][cell]["f"].as_str().unwrap_or("").replace("_xlfn._xlws.", "").replace("_xlfn.", "").replace("_xlws.", "");
            if formula.as_str() != Some(mine.as_str()) {
                out.insert(format!("formula {cell}"), format!("Excel {formula}, product {mine:?}"));
            }
        }
        for part in ["sheets", "pivots", "charts"] {
            if let Some(read) = excel.get(part).filter(|r| **r != view[part]) {
                out.insert(part.to_owned(), format!("Excel {read}, product {}", view[part]));
            }
        }
        out
    }

    /// (differences, unverified files) of the module's product files against Excel's records; writes the dump when asked.
    pub fn compare(module: &str, produced: &[(String, ArtifactKind, Vec<u8>)]) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
        let records: BTreeMap<(String, String), Value> = RECORDS.lines().skip(1).filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .map(|r| ((r["module"].as_str().unwrap().to_owned(), r["id"].as_str().unwrap().to_owned()), r)).collect();
        let dump = std::env::var_os("DLT_EXCEL_DUMP").map(std::path::PathBuf::from);
        let (mut found, mut stale, mut files, mut cells) = (BTreeMap::new(), BTreeMap::new(), 0, 0);
        let mut by_case: BTreeMap<&str, BTreeMap<&str, BTreeMap<String, String>>> = BTreeMap::new();
        for (id, kind, bytes) in produced {
            let product = view(bytes);
            let view_hash = sha256(serde_json::to_string(&product).unwrap().as_bytes())[..16].to_owned();
            let ext = kind_name(*kind);
            let side = json!({"module": module, "id": id, "kind": ext, "content": content_hash(bytes), "view": view_hash, "product": product});
            if let Some(dir) = &dump {
                let safe: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
                let folder = dir.join(module);
                std::fs::create_dir_all(&folder).unwrap();
                let file = folder.join(format!("{safe}-{}.{ext}", &sha256(id.as_bytes())[..8]));
                std::fs::write(&file, bytes).unwrap();
                let mut path = file.into_os_string();
                path.push(".json");
                std::fs::write(path, serde_json::to_string(&side).unwrap()).unwrap();
            }
            let record = records.get(&(module.to_owned(), id.clone())).map(|r| &r[ext]).filter(|r| r.is_object());
            let Some(record) = record.filter(|r| r["content"] == side["content"] && r["view"] == side["view"]) else {
                stale.insert(format!("reopen {module} {id} {ext} unverified"), "Excel has not opened this output; run excel_reopen.py".to_owned());
                continue;
            };
            files += 1;
            cells += record["cells"].as_u64().unwrap_or(0);
            by_case.entry(id).or_default().insert(ext, differences(&side["product"], record));
        }
        for ((m, id), record) in records.iter().filter(|((m, _), _)| m == module) {
            for ext in ["xlsx", "xlsm"] {
                if record[ext].is_object() && !produced.iter().any(|(i, k, _)| i == id && kind_name(*k) == ext) {
                    stale.insert(format!("reopen {m} {id} {ext} unverified"), "a record for a file the product no longer saves".to_owned());
                }
            }
        }
        for (id, kinds) in by_case {
            let none = BTreeMap::new();
            let (x, m) = (kinds.get("xlsx").unwrap_or(&none), kinds.get("xlsm").unwrap_or(&none));
            for (k, v) in x {
                found.insert(format!("reopen {module} {id} {k}"), v.clone());
            }
            for k in x.keys().chain(m.keys()).collect::<BTreeSet<_>>() {
                if kinds.len() == 2 && x.get(k) != m.get(k) {
                    found.insert(format!("reopen {module} {id} format {k}"), m.get(k).cloned().unwrap_or_else(|| "XLSX only".to_owned()));
                }
            }
        }
        eprintln!("excel_reopen {module}: {files} files and {cells} cells compared with Excel's reopen, {} unverified", stale.len());
        (found, stale)
    }

    /// The found keys must equal the `reopen <module> ...` lines of the shared list exactly. `DLT_WRITE_KNOWN=1` rewrites
    /// those lines and keeps the others.
    pub fn ratchet(module: &str, found: &BTreeMap<String, String>) {
        let prefix = format!("reopen {module} ");
        let lines: Vec<&str> = KNOWN.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
        let known: BTreeSet<&str> = lines.iter().copied().filter(|l| l.starts_with(&prefix)).collect();
        let new: Vec<_> = found.iter().filter(|(k, _)| !known.contains(k.as_str())).map(|(k, v)| format!("{k}  ({v})")).collect();
        let gone: Vec<&str> = known.iter().copied().filter(|k| !found.contains_key(*k)).collect();
        if std::env::var_os("DLT_WRITE_KNOWN").is_some() {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../formats/xlsx/src/audit_regression_tests/excel_reopen_known.txt");
            let head: String = KNOWN.lines().take_while(|l| l.starts_with('#')).map(|l| format!("{l}\n")).collect();
            let mut body: BTreeSet<String> = lines.iter().filter(|l| !l.starts_with(&prefix)).map(|l| l.to_string()).collect();
            body.extend(found.keys().cloned());
            std::fs::write(path, head + &body.into_iter().map(|l| l + "\n").collect::<String>()).unwrap();
        }
        assert!(new.is_empty() && gone.is_empty(), "new:\n{}\n\nno longer differs (remove from excel_reopen_known.txt):\n{}", new.join("\n"), gone.join("\n"));
    }
}

/// Every workbook the product saved for a case (print: opened and saved; chart: after the edit), in both formats.
fn reopen_products() -> Vec<(String, ArtifactKind, Vec<u8>)> {
    let mut lines = CASES.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    let meta = lines.next().unwrap();
    let product = Product::new();
    let mut out = Vec::new();
    for case in lines {
        let id = st(&case["id"]).to_owned();
        for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
            let assets = Assets::default();
            let saved = match st(&case["family"]) {
                "print" => product.open(&build(&print_sheets(&case), &meta["meta"], kind), kind, &assets).ok().map(|a| product.save(&a, &assets)),
                _ => {
                    let input = &meta["meta"]["inputs"][st(&case["input"])];
                    let artifact = product.open(&build(&chart_sheets(input), &meta["meta"], kind), kind, &assets).unwrap();
                    chart_ops(&case, input, &artifact).and_then(|ops| product.change(&artifact, &ops, &assets)).ok().map(|a| product.save(&a, &assets))
                }
            };
            if let Some(bytes) = saved {
                out.push((id.clone(), kind, bytes));
            }
        }
    }
    out
}

#[test]
fn excel_print_reopen_known_differences_only() {
    reopen::ratchet("print", &reopen::compare("print", &reopen_products()).0);
}

#[test]
#[ignore = "Excel's reopen of every product file of the print and chart cases, strictly; open issues are in excel_reopen_known.txt"]
fn excel_print_reopen_strict() {
    let (found, stale) = reopen::compare("print", &reopen_products());
    let all: Vec<String> = found.iter().chain(&stale).map(|(k, v)| format!("{k}  ({v})")).collect();
    assert!(all.is_empty(), "{} differences:\n{}", all.len(), all.join("\n"));
}
