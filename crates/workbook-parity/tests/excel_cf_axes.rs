//! Replay docs/office/excel-cf.jsonl: conditional formats evaluated and drawn over crossed conditions, every expected value
//! measured in Excel by tests/excel-oracle/excel_cf.py. No expected value is written by hand here.
//!
//! Each case's workbook is built from the parts the oracle wrote and Excel opened (`parts`: the worksheet with its
//! conditionalFormatting blocks and x14 extension, and the styles with the differential formats). The product opens it as the
//! application does (`WorkbookEngine`) and lays out its print pages (`designllm_workbook_render::layout`, the route of the PDF
//! export and the page preview). The observations are read from the page primitives, by node:
//! - `fill`: the cell's fill rectangle (`s0-fill-r-c`); Excel: `DisplayFormat.Interior` (none when the pattern is none).
//! - `font`, `bold`: the style of the cell's text (`s0-text-r-c`); Excel: `DisplayFormat.Font`. Compared where Excel shows a
//!   value: cells with a value, and in the printed families cells whose value Excel printed.
//! - Printed families (`bar`, `icon`, `priority`, `calib`), against Excel's PDF with gridlines: `shown` (the value is
//!   printed), `bar` (left and right edge as fractions of the cell box, within 0.025), `bar_color` (within 4 per channel),
//!   `bar_gradient`, `axis` (fraction of the cell box, within 0.025) and `icon` (`set/k`). Cell boxes on both sides come from
//!   the printed gridlines and frame. The product's icon glyphs are named by the `calib` cases: icon k of a set is the glyph
//!   the product draws on the value k + 0.5 with number thresholds 0, 1, ... (Excel's pictures are named the same way).
//! - `rules`: rules the product dropped when reading the file, and rules it read but cannot evaluate (`evaluate_detailed`).
//!
//! Invariants: `format` (XLSX and XLSM give the same observations) and `reopen` (after an edit of the sentinel cell F20, the
//! saved file opened again gives the same observations).
//!
//! A difference key holds both values, so a different wrong answer in a listed cell is new. The default test is an exact
//! ratchet over `excel_cf_axes_known.txt`; the ignored strict test lists every difference. `DLT_CF_CASE=<id prefix>` limits
//! the strict test to some cases and `DLT_WRITE_KNOWN=1` rewrites the list from the default test.
use designllm_contracts::{
    sha256, Artifact, ArtifactBody, ArtifactKind, AssetRef, AssetStore, DltError, DltResult, EngineAdapter, EngineContext,
    OpenInput, Operation, Primitive, RenderScene, EMU_PER_PT,
};
use designllm_package::Package;
use designllm_render::Renderer;
use designllm_workbook_render::{evaluate_detailed, CfGrid, CfValue, LayoutOptions};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Mutex;

const CASES: &str = include_str!("../../../docs/office/excel-cf.jsonl");
const KNOWN: &str = include_str!("excel_cf_axes_known.txt");
const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const FRACTION: f64 = 0.025;
const CHANNEL: i32 = 4;
const SENTINEL: &str = "1!F20";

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

fn position(addr: &str) -> (u32, u32) {
    let split = addr.find(|c: char| c.is_ascii_digit()).unwrap();
    let col = addr[..split].bytes().fold(0, |n, b| n * 26 + u32::from(b - b'A' + 1));
    (addr[split..].parse().unwrap(), col)
}

// ---------------------------------------------------------------- the input workbook

fn rels_xml(body: &str) -> Vec<u8> {
    format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{body}</Relationships>"#).into_bytes()
}

/// The package `excel_display.write_xlsx` writes for the oracle: workbook, one worksheet and styles from `parts`.
fn build(case: &Value, kind: ArtifactKind) -> Vec<u8> {
    let main = if kind == ArtifactKind::Xlsm { "application/vnd.ms-excel.sheet.macroEnabled.main+xml" } else { "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml" };
    let mut pkg = Package::new();
    let content_types = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="{main}"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/></Types>"#
    );
    pkg.set_part("[Content_Types].xml", content_types.into_bytes()).unwrap();
    pkg.set_part("_rels/.rels", rels_xml(&format!(r#"<Relationship Id="rId1" Type="{REL}/officeDocument" Target="xl/workbook.xml"/>"#))).unwrap();
    let book = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbook xmlns="{NS}" xmlns:r="{R_NS}"><sheets><sheet name="Main" sheetId="1" r:id="rId1"/></sheets><calcPr calcId="191029" fullCalcOnLoad="1"/></workbook>"#);
    pkg.set_part("xl/workbook.xml", book.into_bytes()).unwrap();
    pkg.set_part(
        "xl/_rels/workbook.xml.rels",
        rels_xml(&format!(r#"<Relationship Id="rId1" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="{REL}/styles" Target="styles.xml"/>"#)),
    )
    .unwrap();
    pkg.set_part("xl/worksheets/sheet1.xml", st(&case["parts"]["sheets"]["Main"]).as_bytes().to_vec()).unwrap();
    pkg.set_part("xl/styles.xml", st(&case["parts"]["styles"]).as_bytes().to_vec()).unwrap();
    pkg.encode().unwrap()
}

// ---------------------------------------------------------------- the product

struct Product {
    renderer: Renderer,
    measured_date: String,
}

fn mime(kind: ArtifactKind) -> &'static str {
    if kind == ArtifactKind::Xlsm { "application/vnd.ms-excel.sheet.macroEnabled.12" } else { "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" }
}

impl Product {
    fn new() -> Self {
        let meta: Value = serde_json::from_str(CASES.lines().next().unwrap()).unwrap();
        Product {
            renderer: Renderer::new(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts")).unwrap(),
            measured_date: st(&meta["meta"]["measured"]).to_owned(),
        }
    }

    fn open(&self, bytes: &[u8], kind: ArtifactKind, assets: &Assets) -> Result<Artifact, String> {
        let ctx = EngineContext { assets, renderer: &self.renderer };
        let asset = assets.put(bytes, mime(kind)).unwrap();
        designllm_xlsx::WorkbookEngine.open(&OpenInput { kind, title: "Excel cf".into(), asset }, &ctx).map_err(|e| e.message)
    }

    /// Edits the sentinel cell and saves: the file the `reopen` invariant opens again.
    fn edit_and_save(&self, artifact: &Artifact, assets: &Assets) -> Result<Vec<u8>, String> {
        let ctx = EngineContext { assets, renderer: &self.renderer };
        let ops = [Operation::SetText { node_id: SENTINEL.into(), text: "end2".into() }];
        let changed = designllm_xlsx::WorkbookEngine.prepare_change(artifact, &ops, &ctx).map_err(|e| e.message)?.artifact;
        designllm_xlsx::WorkbookEngine.encode_native(&changed, &ctx).map(|o| o.bytes).map_err(|e| e.message)
    }

    fn scene(&self, artifact: &Artifact) -> Result<RenderScene, String> {
        let ArtifactBody::Workbook(sheets) = &artifact.body else { return Err("not a workbook".into()) };
        // Time-period rules must use the date on which Excel measured the fixture.
        designllm_workbook_render::layout(sheets, &self.renderer, &LayoutOptions { file_name: "case.xlsx".into(), print_date: self.measured_date.clone(), ..Default::default() }).map_err(|e| e.message)
    }
}

/// A sheet of blank cells: `evaluate_detailed` is called only to count the rules it cannot evaluate.
struct Blank;

impl CfGrid for Blank {
    fn value(&self, _row: u32, _col: u32) -> CfValue {
        CfValue::Blank
    }
}

/// What the product shows on one cell.
#[derive(Debug, Clone, Default, PartialEq)]
struct Shown {
    fill: Option<String>,
    font: Option<String>,
    bold: Option<bool>,
    bar: Option<(f64, f64)>,
    bar_color: Option<String>,
    bar_gradient: Option<bool>,
    axis: Option<f64>,
    /// Glyph fills and outlines of the icon, as one signature.
    icon: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct Observed {
    cells: BTreeMap<String, Shown>,
    /// Rules in the file the product did not read, and rules it read but cannot evaluate.
    dropped: usize,
    unsupported: u32,
    /// Problems laying out the page: no page, several pages, or gridlines that do not give the cell boxes.
    layout: Option<String>,
}

fn pt(emu: i64) -> f64 {
    emu as f64 / EMU_PER_PT as f64
}

fn clusters(mut values: Vec<f64>) -> Vec<f64> {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mut groups: Vec<Vec<f64>> = Vec::new();
    for v in values {
        match groups.last_mut() {
            Some(g) if v - g[g.len() - 1] < 1.5 => g.push(v),
            _ => groups.push(vec![v]),
        }
    }
    groups.iter().map(|g| g.iter().sum::<f64>() / g.len() as f64).collect()
}

/// `s0-<kind>-<r>-<c>` and `s0-icon-<r>-<c>-<n>` node ids.
fn node_cell(id: &str, kind: &str) -> Option<(u32, u32)> {
    let rest = id.strip_prefix("s0-")?.strip_prefix(kind)?.strip_prefix('-')?;
    let mut parts = rest.split('-');
    let r = parts.next()?.parse().ok()?;
    let c = parts.next()?.parse().ok()?;
    Some((r, c))
}

fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

fn observe(artifact: &Artifact, case: &Value, product: &Product) -> Observed {
    let ArtifactBody::Workbook(sheets) = &artifact.body else { panic!("not a workbook") };
    let formats = &sheets[0].conditional_formats;
    let read_rules: usize = formats.iter().map(|b| b.rules.len()).sum();
    let used = &case_meta()["used"];
    let (rows, cols) = (used[0].as_u64().unwrap() as u32, used[1].as_u64().unwrap() as u32);
    let detail = evaluate_detailed(formats, &Blank, rows, cols);
    let mut out = Observed {
        cells: BTreeMap::new(),
        dropped: (case["rules"].as_u64().unwrap() as usize).saturating_sub(read_rules),
        unsupported: detail.unsupported_rules,
        layout: None,
    };
    let scene = match product.scene(artifact) {
        Ok(s) => s,
        Err(m) => {
            out.layout = Some(format!("layout failed: {m}"));
            return out;
        }
    };
    if scene.pages.len() != 1 {
        out.layout = Some(format!("{} pages", scene.pages.len()));
        return out;
    }
    let prims = &scene.pages[0].primitives;
    // Cell boxes from the gridlines (`s0-grid-r-c`) and the frame (`s0-frame-r-c`).
    let (mut xs, mut ys) = (Vec::new(), Vec::new());
    for p in prims {
        match p {
            Primitive::Line { node_id, from, to, .. } if node_cell(node_id, "grid").is_some() => {
                if from.x == to.x {
                    xs.push(pt(from.x));
                } else if from.y == to.y {
                    ys.push(pt(from.y));
                }
            }
            Primitive::Shape { node_id, bounds, .. } if node_cell(node_id, "frame").is_some() => {
                if bounds.width < bounds.height {
                    xs.push(pt(bounds.x) + pt(bounds.width) / 2.0);
                } else {
                    ys.push(pt(bounds.y) + pt(bounds.height) / 2.0);
                }
            }
            _ => {}
        }
    }
    let (xs, ys) = (clusters(xs), clusters(ys));
    if xs.len() != cols as usize + 1 || ys.len() != rows as usize + 1 {
        out.layout = Some(format!("gridlines give {} columns and {} rows", xs.len().saturating_sub(1), ys.len().saturating_sub(1)));
    }
    let boxed = out.layout.is_none();
    let frac = |c: u32, x: f64| (x - xs[c as usize - 1]) / (xs[c as usize] - xs[c as usize - 1]);
    let mut cells: BTreeMap<(u32, u32), Shown> = BTreeMap::new();
    let mut glyphs: BTreeMap<(u32, u32), BTreeMap<u32, String>> = BTreeMap::new();
    for p in prims {
        match p {
            Primitive::Shape { node_id, bounds, style, .. } => {
                if let Some(rc) = node_cell(node_id, "fill") {
                    cells.entry(rc).or_default().fill = Some(style.fill.to_uppercase());
                } else if let Some(rc) = node_cell(node_id, "databar") {
                    let shown = cells.entry(rc).or_default();
                    if boxed {
                        shown.bar = Some((frac(rc.1, pt(bounds.x)), frac(rc.1, pt(bounds.x + bounds.width))));
                    }
                    shown.bar_color = Some(style.fill.to_uppercase());
                    shown.bar_gradient = Some(style.gradient.is_some());
                }
            }
            Primitive::Line { node_id, from, .. } => {
                if let Some(rc) = node_cell(node_id, "databar-axis") {
                    if boxed {
                        cells.entry(rc).or_default().axis = Some(frac(rc.1, pt(from.x)));
                    }
                }
            }
            Primitive::Text { node_id, style, .. } => {
                if let Some(rc) = node_cell(node_id, "text") {
                    let shown = cells.entry(rc).or_default();
                    if shown.font.is_none() {
                        shown.font = Some(style.color.to_uppercase());
                        shown.bold = Some(style.bold || style.font_weight.is_some_and(|w| w >= 600));
                    }
                }
            }
            Primitive::Path { node_id, path, style, .. } => {
                if let Some(rc) = node_cell(node_id, "icon") {
                    let n: u32 = node_id.rsplit('-').next().unwrap().parse().unwrap();
                    glyphs.entry(rc).or_default().insert(n, format!("{}:{:?}", style.fill.to_uppercase(), path.commands));
                }
            }
            Primitive::Image { .. } => {}
        }
    }
    for (rc, parts) in glyphs {
        let joined: Vec<String> = parts.into_values().collect();
        cells.entry(rc).or_default().icon = Some(format!("{:016x}", fnv(&joined.join("|"))));
    }
    for addr in case["read"].as_array().unwrap().iter().map(st) {
        let rc = position(addr);
        out.cells.insert(addr.to_owned(), cells.remove(&rc).unwrap_or_default());
    }
    out
}

fn case_meta() -> &'static Value {
    use std::sync::OnceLock;
    static META: OnceLock<Value> = OnceLock::new();
    META.get_or_init(|| serde_json::from_str::<Value>(CASES.lines().next().unwrap()).unwrap()["meta"].clone())
}

// ---------------------------------------------------------------- comparison

fn hex(text: &str) -> Option<[i32; 3]> {
    let t = text.trim_start_matches('#');
    (t.len() == 6).then(|| [0, 2, 4].map(|i| i32::from_str_radix(&t[i..i + 2], 16).unwrap_or(-999)))
}

fn close_color(a: &str, b: &str) -> bool {
    match (hex(a), hex(b)) {
        (Some(x), Some(y)) => x.iter().zip(y).all(|(p, q)| (p - q).abs() <= CHANNEL),
        _ => a == b,
    }
}

fn opt(v: Option<&str>) -> String {
    v.unwrap_or("none").to_owned()
}

fn spec_value(case: &Value, addr: &str) -> bool {
    !case["cells"].get(addr).is_none_or(Value::is_null)
}

/// The icon sets a case's rules use, as the oracle wrote them.
fn icon_sets(case: &Value) -> Vec<String> {
    let xml = st(&case["parts"]["sheets"]["Main"]);
    let mut sets: Vec<String> = xml.split("iconSet=\"").skip(1).map(|s| s[..s.find('"').unwrap()].to_owned()).collect();
    if xml.contains("<iconSet>") || xml.contains("<iconSet reverse") || xml.contains("<iconSet showValue") {
        sets.push("3TrafficLights1".into());
    }
    sets.dedup();
    sets
}

/// Product icon signature -> `set/k`, per set, from the calibration cases (XLSX).
type Calibration = BTreeMap<String, BTreeMap<String, String>>;

fn calibrate(cases: &[Value], product: &Product, found: &mut BTreeMap<String, String>) -> Calibration {
    let mut calib = Calibration::new();
    for case in cases.iter().filter(|c| st(&c["family"]) == "calib") {
        let set = st(&case["set"]).to_owned();
        let assets = Assets::default();
        let artifact = product.open(&build(case, ArtifactKind::Xlsx), ArtifactKind::Xlsx, &assets).unwrap();
        let seen = observe(&artifact, case, product);
        let sigs: Vec<Option<String>> = case["read"].as_array().unwrap().iter().map(|a| seen.cells[st(a)].icon.clone()).collect();
        let distinct: BTreeSet<&String> = sigs.iter().flatten().collect();
        if sigs.iter().any(Option::is_none) || distinct.len() != sigs.len() {
            let drawn = sigs.iter().filter(|s| s.is_some()).count();
            found.insert(format!("calib {set} product draws {drawn} icons, {} distinct, of {}", distinct.len(), sigs.len()), "icons of the set cannot be named".into());
        }
        let map = calib.entry(set.clone()).or_default();
        for (k, sig) in sigs.into_iter().enumerate() {
            if let Some(sig) = sig {
                map.entry(sig).or_insert_with(|| format!("{set}/{k}"));
            }
        }
    }
    calib
}

fn icon_name(sig: Option<&String>, sets: &[String], calib: &Calibration) -> String {
    match sig {
        None => "none".into(),
        Some(sig) => sets.iter().find_map(|s| calib.get(s).and_then(|m| m.get(sig)).cloned()).unwrap_or_else(|| "unnamed".into()),
    }
}

fn fr(v: Option<f64>) -> String {
    v.map_or("none".into(), |x| format!("{x:.2}"))
}

fn bar_text(v: Option<(f64, f64)>) -> String {
    v.map_or("none".into(), |(l, r)| format!("{l:.2}-{r:.2}"))
}

fn pair(v: &Value) -> Option<(f64, f64)> {
    v.as_array().map(|a| (a[0].as_f64().unwrap(), a[1].as_f64().unwrap()))
}

/// Differences of one case (XLSX) against Excel, and the comparison count.
fn compare(case: &Value, seen: &Observed, calib: &Calibration, found: &mut BTreeMap<String, String>) -> usize {
    let id = st(&case["id"]);
    let mut count = 0;
    if seen.dropped > 0 {
        found.insert(format!("rules {id} dropped={}", seen.dropped), "rules in the file the product does not read".into());
    }
    if seen.unsupported > 0 {
        found.insert(format!("rules {id} unsupported={}", seen.unsupported), "rules the evaluator cannot run".into());
    }
    if let Some(problem) = &seen.layout {
        found.insert(format!("layout {id} {problem}"), "the page cannot be compared cell by cell".into());
    }
    let mut diff = |prop: &str, addr: &str, excel: String, product: String| {
        found.insert(format!("{id} {addr} {prop} excel={excel} product={product}"), "differs from Excel".into());
    };
    let printed = case["pdf"].as_bool().unwrap();
    let sets = icon_sets(case);
    for addr in case["read"].as_array().unwrap().iter().map(st) {
        let e = &case["excel"]["cells"][addr];
        let p = seen.cells.get(addr).cloned().unwrap_or_default();
        count += 1;
        let (ef, pf) = (opt(e["fill"].as_str()), opt(p.fill.as_deref()));
        if ef != pf {
            diff("fill", addr, ef, pf);
        }
        let font_compared = if printed { e["shown"].as_bool().unwrap() } else { spec_value(case, addr) };
        if font_compared {
            count += 2;
            let (ef, pf) = (st(&e["font"]).to_owned(), opt(p.font.as_deref()));
            if ef != pf {
                diff("font", addr, ef, pf);
            }
            let (eb, pb) = (e["bold"].as_bool().unwrap().to_string(), p.bold.map_or("none".into(), |b| b.to_string()));
            if eb != pb {
                diff("bold", addr, eb, pb);
            }
        }
        if !printed || seen.layout.is_some() {
            continue;
        }
        count += 4;
        let (es, ps) = (e["shown"].as_bool().unwrap(), p.font.is_some());
        if es != ps {
            diff("shown", addr, es.to_string(), ps.to_string());
        }
        let (eb, pb) = (pair(&e["bar"]), p.bar);
        let same_bar = match (eb, pb) {
            (Some(a), Some(b)) => (a.0 - b.0).abs() <= FRACTION && (a.1 - b.1).abs() <= FRACTION,
            (None, None) => true,
            _ => false,
        };
        if !same_bar {
            diff("bar", addr, bar_text(eb), bar_text(pb));
        }
        if let (Some(ec), Some(pc)) = (e["bar_color"].as_str(), p.bar_color.as_deref()) {
            count += 2;
            if !close_color(ec, pc) {
                diff("bar_color", addr, ec.into(), pc.into());
            }
            let (eg, pg) = (e["bar_gradient"].as_bool().unwrap(), p.bar_gradient.unwrap());
            if eg != pg {
                diff("bar_gradient", addr, eg.to_string(), pg.to_string());
            }
        }
        let (ea, pa) = (e["axis"].as_f64(), p.axis);
        let same_axis = match (ea, pa) {
            (Some(a), Some(b)) => (a - b).abs() <= FRACTION,
            (None, None) => true,
            _ => false,
        };
        if !same_axis {
            diff("axis", addr, fr(ea), fr(pa));
        }
        let (ei, pi) = (opt(e["icon"].as_str()), icon_name(p.icon.as_ref(), &sets, calib));
        if ei != pi {
            diff("icon", addr, ei, pi);
        }
    }
    count
}

fn replay() -> BTreeMap<String, String> {
    let mut lines = CASES.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    let meta = lines.next().unwrap();
    let cases: Vec<Value> = lines.collect();
    assert_eq!(meta["meta"]["cases"].as_u64().unwrap() as usize, cases.len());
    let product = Product::new();
    let only = std::env::var("DLT_CF_CASE").ok();
    let mut found = BTreeMap::new();
    let calib = calibrate(&cases, &product, &mut found);
    let (mut compared, mut run) = (0usize, 0usize);
    for case in &cases {
        let id = st(&case["id"]);
        if only.as_deref().is_some_and(|p| !id.starts_with(p)) {
            continue;
        }
        run += 1;
        // The oracle's period cells contain volatile TODAY() formulas. Freeze those cell formulas
        // at the measurement date, while leaving the conditional-format rules themselves intact.
        let mut input = case.clone();
        if st(&case["family"]) == "period" {
            let date = format!("DATE({})", product.measured_date.replace('-', ","));
            let sheet = st(&case["parts"]["sheets"]["Main"])
                .replace("<f>TODAY()", &format!("<f>{date}"))
                .replace("<f>EDATE(TODAY()", &format!("<f>EDATE({date}"));
            input["parts"]["sheets"]["Main"] = Value::String(sheet);
        }
        let mut seen = BTreeMap::new();
        for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
            let assets = Assets::default();
            let artifact = match product.open(&build(&input, kind), kind, &assets) {
                Ok(a) => a,
                Err(m) => {
                    found.insert(format!("open {id} {kind:?}"), m);
                    continue;
                }
            };
            let first = observe(&artifact, case, &product);
            if kind == ArtifactKind::Xlsx {
                match product.edit_and_save(&artifact, &assets) {
                    Ok(bytes) => match product.open(&bytes, kind, &Assets::default()) {
                        Ok(again) => {
                            if observe(&again, case, &product) != first {
                                found.insert(format!("reopen {id}"), "the saved file gives other observations".into());
                            }
                        }
                        Err(m) => {
                            found.insert(format!("reopen {id} open"), m);
                        }
                    },
                    Err(m) => {
                        found.insert(format!("reopen {id} save"), m);
                    }
                }
            }
            seen.insert(format!("{kind:?}"), first);
        }
        if let (Some(x), Some(m)) = (seen.get("Xlsx"), seen.get("Xlsm")) {
            if x != m {
                found.insert(format!("format {id}"), "XLSX and XLSM observations differ".into());
            }
            compared += compare(case, x, &calib, &mut found);
        }
    }
    eprintln!("excel_cf_axes: {run} cases, {compared} comparisons per format");
    found
}

/// The found keys must equal the listed keys exactly.
fn ratchet(found: &BTreeMap<String, String>) {
    let file = "excel_cf_axes_known.txt";
    let known: BTreeSet<String> = KNOWN.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_owned).collect();
    let new: Vec<_> = found.iter().filter(|(k, _)| !known.contains(*k)).map(|(k, v)| format!("{k}  ({v})")).collect();
    let gone: Vec<_> = known.iter().filter(|k| !found.contains_key(*k)).cloned().collect();
    eprintln!("{file}: {} differences and invariant breaks, {} listed", found.len(), known.len());
    if std::env::var_os("DLT_WRITE_KNOWN").is_some() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join(file);
        let head: String = KNOWN.lines().take_while(|l| l.starts_with('#')).map(|l| format!("{l}\n")).collect();
        let body: String = found.keys().map(|k| format!("{k}\n")).collect();
        std::fs::write(path, head + &body).unwrap();
    }
    assert!(new.is_empty() && gone.is_empty(), "new:\n{}\n\nno longer differs (remove from {file}):\n{}", new.join("\n"), gone.join("\n"));
}

#[test]
fn excel_cf_known_differences_only() {
    if std::env::var_os("DLT_CF_CASE").is_some() {
        return;
    }
    ratchet(&replay());
}

#[test]
#[ignore = "Strict Excel equality and invariants for conditional formats; open issues are listed in excel_cf_axes_known.txt"]
fn excel_cf_strict() {
    let found = replay();
    assert!(found.is_empty(), "{} differences:\n{}", found.len(), found.iter().map(|(k, v)| format!("{k}  ({v})")).collect::<Vec<_>>().join("\n"));
}

#[test]
fn harness_reads_the_cases() {
    // The case file parses, every case has a workbook and an Excel observation for every observed cell.
    let mut lines = CASES.lines();
    let meta: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert_eq!(meta["meta"]["used"], serde_json::json!([20, 6]));
    for line in lines {
        let case: Value = serde_json::from_str(line).unwrap();
        for addr in case["read"].as_array().unwrap() {
            assert!(case["excel"]["cells"].get(st(addr)).is_some(), "{} {}", case["id"], addr);
        }
        assert!(st(&case["parts"]["sheets"]["Main"]).contains("<printOptions gridLines=\"1\"/>"));
    }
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

/// Every workbook the product saved for a case (opened, the sentinel cell edited, saved), in both formats.
fn reopen_products() -> Vec<(String, ArtifactKind, Vec<u8>)> {
    let product = Product::new();
    let mut out = Vec::new();
    for line in CASES.lines().skip(1) {
        let case: Value = serde_json::from_str(line).unwrap();
        for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
            let assets = Assets::default();
            if let Ok(bytes) = product.open(&build(&case, kind), kind, &assets).and_then(|a| product.edit_and_save(&a, &assets)) {
                out.push((st(&case["id"]).to_owned(), kind, bytes));
            }
        }
    }
    out
}

#[test]
fn excel_cf_reopen_known_differences_only() {
    reopen::ratchet("cf", &reopen::compare("cf", &reopen_products()).0);
}

#[test]
#[ignore = "Excel's reopen of every product file of the conditional format cases, strictly; open issues are in excel_reopen_known.txt"]
fn excel_cf_reopen_strict() {
    let (found, stale) = reopen::compare("cf", &reopen_products());
    let all: Vec<String> = found.iter().chain(&stale).map(|(k, v)| format!("{k}  ({v})")).collect();
    assert!(all.is_empty(), "{} differences:\n{}", all.len(), all.join("\n"));
}
