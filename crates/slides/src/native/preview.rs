use super::*;
use designllm_contracts::{Primitive, Rect, SourceRegion, EMU_PER_CSS_PX};
use std::sync::{Arc, OnceLock};

fn bounds(frame: El) -> Option<Rect> {
    let xf = child(frame, NS_P, "xfrm")?;
    let off = child(xf, NS_A, "off")?;
    let ext = child(xf, NS_A, "ext")?;
    let b = Rect {
        x: off.attribute("x")?.parse().ok()?,
        y: off.attribute("y")?.parse().ok()?,
        width: ext.attribute("cx")?.parse().ok()?,
        height: ext.attribute("cy")?.parse().ok()?,
    };
    (b.width > 0 && b.height > 0).then_some(b)
}
fn offsets(sizes: impl Iterator<Item = f64>, total: f64) -> Vec<f64> {
    let sizes = sizes.map(|n| if n.is_finite() && n > 0. { n } else { 1. }).collect::<Vec<_>>();
    let sum: f64 = sizes.iter().sum();
    let mut o = vec![0.];
    for n in sizes {
        o.push(o.last().unwrap() + n / sum * total);
    }
    o
}
use designllm_pptx::theme::{linear_gradient, parse_color_element, ColorContext, ColorMap, ColorSpec, Theme};

/// Deck inputs for tables: `ppt/tableStyles.xml` as text, and the first theme, which resolves scheme colours.
struct TableEnv {
    styles: Option<String>,
    theme: Option<Theme>,
}

impl TableEnv {
    fn load(pkg: &designllm_package::Package) -> Self {
        let styles = pkg.part("ppt/tableStyles.xml").ok().and_then(|bytes| String::from_utf8(bytes.to_vec()).ok());
        let theme = designllm_pptx::theme::theme_parts(pkg)
            .ok()
            .and_then(|parts| parts.into_iter().next())
            .and_then(|part| Theme::parse(pkg.part(&part).ok()?).ok());
        Self { styles, theme }
    }
}

/// Built-in table styles by `a:tableStyleId`, for ids that `ppt/tableStyles.xml` does not define. The first entry is
/// PowerPoint's default table style (`tblStyleLst/@def`). Its definition is copied from the file PowerPoint writes.
const BUILTIN_TABLE_STYLES: &[(&str, &str)] = &[("{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}", MEDIUM_STYLE_2_ACCENT_1)];

const MEDIUM_STYLE_2_ACCENT_1: &str = r#"<a:tblStyle xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" styleId="{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}" styleName="Medium Style 2 - Accent 1"><a:wholeTbl><a:tcTxStyle><a:fontRef idx="minor"><a:prstClr val="black"/></a:fontRef><a:schemeClr val="dk1"/></a:tcTxStyle><a:tcStyle><a:tcBdr><a:left><a:ln w="12700" cmpd="sng"><a:solidFill><a:schemeClr val="lt1"/></a:solidFill></a:ln></a:left><a:right><a:ln w="12700" cmpd="sng"><a:solidFill><a:schemeClr val="lt1"/></a:solidFill></a:ln></a:right><a:top><a:ln w="12700" cmpd="sng"><a:solidFill><a:schemeClr val="lt1"/></a:solidFill></a:ln></a:top><a:bottom><a:ln w="12700" cmpd="sng"><a:solidFill><a:schemeClr val="lt1"/></a:solidFill></a:ln></a:bottom><a:insideH><a:ln w="12700" cmpd="sng"><a:solidFill><a:schemeClr val="lt1"/></a:solidFill></a:ln></a:insideH><a:insideV><a:ln w="12700" cmpd="sng"><a:solidFill><a:schemeClr val="lt1"/></a:solidFill></a:ln></a:insideV></a:tcBdr><a:fill><a:solidFill><a:schemeClr val="accent1"><a:tint val="20000"/></a:schemeClr></a:solidFill></a:fill></a:tcStyle></a:wholeTbl><a:band1H><a:tcStyle><a:tcBdr/><a:fill><a:solidFill><a:schemeClr val="accent1"><a:tint val="40000"/></a:schemeClr></a:solidFill></a:fill></a:tcStyle></a:band1H><a:band2H><a:tcStyle><a:tcBdr/></a:tcStyle></a:band2H><a:band1V><a:tcStyle><a:tcBdr/><a:fill><a:solidFill><a:schemeClr val="accent1"><a:tint val="40000"/></a:schemeClr></a:solidFill></a:fill></a:tcStyle></a:band1V><a:band2V><a:tcStyle><a:tcBdr/></a:tcStyle></a:band2V><a:lastCol><a:tcTxStyle b="on"><a:fontRef idx="minor"><a:prstClr val="black"/></a:fontRef><a:schemeClr val="lt1"/></a:tcTxStyle><a:tcStyle><a:tcBdr/><a:fill><a:solidFill><a:schemeClr val="accent1"/></a:solidFill></a:fill></a:tcStyle></a:lastCol><a:firstCol><a:tcTxStyle b="on"><a:fontRef idx="minor"><a:prstClr val="black"/></a:fontRef><a:schemeClr val="lt1"/></a:tcTxStyle><a:tcStyle><a:tcBdr/><a:fill><a:solidFill><a:schemeClr val="accent1"/></a:solidFill></a:fill></a:tcStyle></a:firstCol><a:lastRow><a:tcTxStyle b="on"><a:fontRef idx="minor"><a:prstClr val="black"/></a:fontRef><a:schemeClr val="lt1"/></a:tcTxStyle><a:tcStyle><a:tcBdr><a:top><a:ln w="38100" cmpd="sng"><a:solidFill><a:schemeClr val="lt1"/></a:solidFill></a:ln></a:top></a:tcBdr><a:fill><a:solidFill><a:schemeClr val="accent1"/></a:solidFill></a:fill></a:tcStyle></a:lastRow><a:firstRow><a:tcTxStyle b="on"><a:fontRef idx="minor"><a:prstClr val="black"/></a:fontRef><a:schemeClr val="lt1"/></a:tcTxStyle><a:tcStyle><a:tcBdr><a:bottom><a:ln w="38100" cmpd="sng"><a:solidFill><a:schemeClr val="lt1"/></a:solidFill></a:ln></a:bottom></a:tcBdr><a:fill><a:solidFill><a:schemeClr val="accent1"/></a:solidFill></a:fill></a:tcStyle></a:firstRow></a:tblStyle>"#;

const LINE_TAGS: [&str; 4] = ["lnL", "lnR", "lnT", "lnB"];

/// Table flags from `a:tblPr` that choose which style regions apply.
#[derive(Clone, Copy, Default)]
struct TableFlags {
    first_row: bool,
    last_row: bool,
    first_col: bool,
    last_col: bool,
    band_row: bool,
    band_col: bool,
}

fn table_flags(tbl_pr: Option<El>) -> TableFlags {
    let on = |name: &str| tbl_pr.and_then(|p| p.attribute(name)).is_some_and(|v| v == "1" || v == "true");
    TableFlags {
        first_row: on("firstRow"),
        last_row: on("lastRow"),
        first_col: on("firstCol"),
        last_col: on("lastCol"),
        band_row: on("bandRow"),
        band_col: on("bandCol"),
    }
}

/// The style regions that apply to a cell, in layering order: a later region's value wins. `wholeTbl` is first.
fn style_regions(
    f: TableFlags,
    (r, c): (usize, usize),
    (rows, cols): (usize, usize),
    (span_r, span_c): (usize, usize),
) -> Vec<&'static str> {
    let mut out = vec!["wholeTbl"];
    if f.band_row && !(f.first_row && r == 0) {
        out.push(if (r - usize::from(f.first_row)) % 2 == 0 { "band1H" } else { "band2H" });
    }
    if f.band_col && !(f.first_col && c == 0) {
        out.push(if (c - usize::from(f.first_col)) % 2 == 0 { "band1V" } else { "band2V" });
    }
    if f.first_col && c == 0 {
        out.push("firstCol");
    }
    if f.last_col && c + span_c >= cols {
        out.push("lastCol");
    }
    if f.first_row && r == 0 {
        out.push("firstRow");
    }
    if f.last_row && r + span_r >= rows {
        out.push("lastRow");
    }
    out
}

/// Resolves a colour value through the deck theme to `#RRGGBB`.
fn colour_of_spec(theme: Option<&Theme>, spec: &ColorSpec) -> Option<String> {
    let theme = theme?;
    let map = ColorMap::default();
    theme.resolve(spec, &ColorContext { theme, map: &map, placeholder: None }).hex
}

/// Resolves a colour element (`a:srgbClr`, `a:schemeClr`, ...) to `#RRGGBB`.
fn colour_of(theme: Option<&Theme>, node: El) -> Option<String> {
    colour_of_spec(theme, &parse_color_element(node)?)
}

/// The fill a parent sets through its `a:noFill`, `a:solidFill`, or `a:gradFill` child. A gradient gives its first stop.
/// `Some(None)` is no fill, and `None` means the parent sets no fill.
fn fill_of(theme: Option<&Theme>, parent: El) -> Option<Option<String>> {
    let node = parent.children().find(|n| {
        n.is_element()
            && (n.has_tag_name((NS_A, "noFill")) || n.has_tag_name((NS_A, "solidFill")) || n.has_tag_name((NS_A, "gradFill")))
    })?;
    if node.has_tag_name((NS_A, "noFill")) {
        return Some(None);
    }
    if node.has_tag_name((NS_A, "solidFill")) {
        return Some(node.children().find(|c| c.is_element()).and_then(|c| colour_of(theme, c)));
    }
    let (_, stops) = linear_gradient(node)?;
    Some(stops.first().and_then(|stop| colour_of_spec(theme, &stop.color)))
}

/// A border line: its colour and width in CSS pixels.
#[derive(Clone)]
struct Edge {
    colour: String,
    width: f64,
}

/// A line element (`a:ln`, `a:lnL`, ...): `Some(None)` is no line, `Some(Some(edge))` a line, and `None` is not set.
fn edge_of(theme: Option<&Theme>, ln: El) -> Option<Option<Edge>> {
    match fill_of(theme, ln)? {
        None => Some(None),
        Some(colour) => {
            let width = ln
                .attribute("w")
                .and_then(|w| w.parse::<u32>().ok())
                .map(|w| f64::from(w) / EMU_PER_CSS_PX as f64)
                .unwrap_or(0.7);
            Some(Some(Edge { colour, width }))
        }
    }
}

/// The last value that the style regions in `regions` set, in layering order.
fn layered<'a, T>(style: El<'a>, regions: &[&'static str], pick: impl Fn(El<'a>) -> Option<T>) -> Option<T> {
    regions.iter().filter_map(|&name| child(style, NS_A, name)).filter_map(pick).last()
}

fn region_fill(theme: Option<&Theme>, region: El) -> Option<Option<String>> {
    fill_of(theme, child(child(region, NS_A, "tcStyle")?, NS_A, "fill")?)
}

/// The line a style region sets on the edge named `key` (`left`, `right`, `top`, `bottom`, `insideH`, or `insideV`).
fn border_of(theme: Option<&Theme>, region: El, key: &'static str) -> Option<Option<Edge>> {
    let bdr = child(child(region, NS_A, "tcStyle")?, NS_A, "tcBdr")?;
    edge_of(theme, child(child(bdr, NS_A, key)?, NS_A, "ln")?)
}

/// The line on one cell edge from the style. `wholeTbl` gives it under `whole_key` (an outer or inner edge key), and
/// the other applied regions give it under the edge's own name (`own_key`), which overrides `wholeTbl`.
fn style_edge(
    theme: Option<&Theme>,
    style: El,
    regions: &[&'static str],
    whole_key: &'static str,
    own_key: &'static str,
) -> Option<Option<Edge>> {
    let whole = child(style, NS_A, "wholeTbl").and_then(|region| border_of(theme, region, whole_key));
    layered(style, &regions[1..], |region| border_of(theme, region, own_key)).or(whole)
}

/// Text colour a style region sets in `a:tcTxStyle` (its colour element; `a:fontRef` is not a colour).
fn region_text_colour(theme: Option<&Theme>, region: El) -> Option<String> {
    let tx = child(region, NS_A, "tcTxStyle")?;
    let colour = tx.children().find(|c| c.is_element() && !c.has_tag_name((NS_A, "fontRef")))?;
    colour_of(theme, colour)
}

/// Bold or italic from an `on`/`off` (or `1`/`0`) attribute. `None` when unset.
fn on_off(node: El, name: &str) -> Option<bool> {
    match node.attribute(name)? {
        "1" | "on" | "true" => Some(true),
        "0" | "off" | "false" => Some(false),
        _ => None,
    }
}

/// A table cell placed on the grid, with the fill, lines, and text its style and direct formatting resolve to.
struct PlacedCell<'a> {
    node: El<'a>,
    tc_pr: Option<El<'a>>,
    row: usize,
    col: usize,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    /// `None` is transparent.
    fill: Option<String>,
    /// Left, right, top, and bottom lines, in that order. `None` draws no line.
    edges: [Option<Edge>; 4],
    region_ink: Option<String>,
    region_bold: Option<bool>,
    region_italic: Option<bool>,
}

fn table_svg(tbl: El, w: f64, h: f64, env: &TableEnv) -> DltResult<String> {
    use std::fmt::Write;
    let rows = grid(tbl)?;
    let grid = child(tbl, NS_A, "tblGrid").unwrap();
    let xs = offsets(
        children(grid, NS_A, "gridCol").map(|n| n.attribute("w").and_then(|s| s.parse().ok()).unwrap_or(1.)),
        w,
    );
    let ys = offsets(children(tbl, NS_A, "tr").map(|n| n.attribute("h").and_then(|s| s.parse().ok()).unwrap_or(1.)), h);
    let theme = env.theme.as_ref();
    let tbl_pr = child(tbl, NS_A, "tblPr");
    let flags = table_flags(tbl_pr);
    let style_id = tbl_pr.and_then(|p| child(p, NS_A, "tableStyleId")).and_then(|n| n.text()).map(str::trim);
    let custom = env.styles.as_deref().and_then(|s| roxmltree::Document::parse(s).ok());
    let builtin_xml = style_id
        .and_then(|id| BUILTIN_TABLE_STYLES.iter().find(|entry| entry.0 == id))
        .map(|entry| entry.1);
    let builtin = builtin_xml.and_then(|xml| roxmltree::Document::parse(xml).ok());
    let style = style_id.and_then(|id| {
        custom
            .as_ref()
            .and_then(|d| children(d.root_element(), NS_A, "tblStyle").find(|s| s.attribute("styleId") == Some(id)))
            .or_else(|| builtin.as_ref().map(|d| d.root_element()).filter(|s| s.attribute("styleId") == Some(id)))
    });
    let (row_count, col_count) = (rows.len(), xs.len() - 1);
    let mut placed: Vec<PlacedCell<'_>> = Vec::new();
    for (r, row) in rows.iter().enumerate() {
        for (c, &cell) in row.iter().enumerate().filter(|(_, n)| !covered(**n)) {
            let (x, y) = (xs[c], ys[r]);
            let width = xs[(c + val(cell, "gridSpan") as usize).min(xs.len() - 1)] - x;
            let height = ys[(r + val(cell, "rowSpan") as usize).min(ys.len() - 1)] - y;
            let span = (val(cell, "rowSpan").max(1) as usize, val(cell, "gridSpan").max(1) as usize);
            let tc_pr = child(cell, NS_A, "tcPr");
            let regions = style_regions(flags, (r, c), (row_count, col_count), span);
            let direct_fill = tc_pr.and_then(|p| fill_of(theme, p));
            let style_fill = style.and_then(|s| layered(s, &regions, |region| region_fill(theme, region)));
            let fill = match direct_fill.or(style_fill) {
                Some(fill) => fill,
                None if style.is_some() => None,
                None => Some("#ffffff".to_owned()),
            };
            let names = ["left", "right", "top", "bottom"];
            let inner = ["insideV", "insideV", "insideH", "insideH"];
            let outer = [c == 0, c + span.1 >= col_count, r == 0, r + span.0 >= row_count];
            let mut edges: [Option<Edge>; 4] = [None, None, None, None];
            for k in 0..4 {
                let whole_key = if outer[k] { names[k] } else { inner[k] };
                let direct = tc_pr.and_then(|p| child(p, NS_A, LINE_TAGS[k])).and_then(|ln| edge_of(theme, ln));
                let from_style = style.and_then(|s| style_edge(theme, s, &regions, whole_key, names[k]));
                edges[k] = match direct.or(from_style) {
                    Some(edge) => edge,
                    None if style.is_some() => None,
                    None => Some(Edge { colour: "#999999".to_owned(), width: 0.7 }),
                };
            }
            let (region_ink, region_bold, region_italic) = match style {
                Some(s) => (
                    layered(s, &regions, |region| region_text_colour(theme, region)),
                    layered(s, &regions, |region| child(region, NS_A, "tcTxStyle").and_then(|tx| on_off(tx, "b"))),
                    layered(s, &regions, |region| child(region, NS_A, "tcTxStyle").and_then(|tx| on_off(tx, "i"))),
                ),
                None => (None, None, None),
            };
            placed.push(PlacedCell {
                node: cell,
                tc_pr,
                row: r,
                col: c,
                x,
                y,
                width,
                height,
                fill,
                edges,
                region_ink,
                region_bold,
                region_italic,
            });
        }
    }
    // Fills first, then lines, then text: a neighbour's fill never covers a shared line.
    let mut svg = String::new();
    for cell in &placed {
        let fill = cell.fill.as_deref().unwrap_or("none");
        write!(svg, r#"<rect x="{}" y="{}" width="{}" height="{}" fill="{fill}"/>"#, cell.x, cell.y, cell.width, cell.height)
            .unwrap();
    }
    for cell in &placed {
        let (x, y, right, bottom) = (cell.x, cell.y, cell.x + cell.width, cell.y + cell.height);
        let segments = [(x, y, x, bottom), (right, y, right, bottom), (x, y, right, y), (x, bottom, right, bottom)];
        for (edge, (x1, y1, x2, y2)) in cell.edges.iter().zip(segments) {
            if let Some(edge) = edge {
                write!(
                    svg,
                    r#"<line x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}" stroke="{}" stroke-width="{}"/>"#,
                    edge.colour,
                    edge.width
                )
                .unwrap();
            }
        }
    }
    for cell in &placed {
        let (x, y, width, height) = (cell.x, cell.y, cell.width, cell.height);
        let (r, c) = (cell.row, cell.col);
        write!(svg,r##"<clipPath id="clip{r}_{c}"><rect x="{x}" y="{y}" width="{width}" height="{height}"/></clipPath><g clip-path="url(#clip{r}_{c})">"##).unwrap();
        let margin = |name: &str, default: f64| {
            cell.tc_pr
                .and_then(|p| p.attribute(name))
                .and_then(|v| v.parse::<u32>().ok())
                .map(|v| f64::from(v) / EMU_PER_CSS_PX as f64)
                .unwrap_or(default)
        };
        let mut baseline = y + margin("marT", 3.);
        if let Some(body) = child(cell.node, NS_A, "txBody") {
            for para in children(body, NS_A, "p") {
                let def = child(para, NS_A, "pPr").and_then(|n| child(n, NS_A, "defRPr"));
                let font_size = |n: Option<El>| {
                    n.and_then(|p| p.attribute("sz"))
                        .or_else(|| def.and_then(|d| d.attribute("sz")))
                        .and_then(|v| v.parse::<u32>().ok())
                        .map(|v| f64::from(v) / 75.)
                        .unwrap_or(16.)
                        .clamp(1., 200.)
                };
                let mut spans = String::new();
                let mut line_size = 0f64;
                let (xpos, align) = match child(para, NS_A, "pPr").and_then(|n| n.attribute("algn")) {
                    Some("ctr") => (x + width / 2., "middle"),
                    Some("r") => (x + width - margin("marR", 5.), "end"),
                    _ => (x + margin("marL", 5.), "start"),
                };
                let mut write_line = |svg: &mut String, spans: &mut String, line_size: f64| {
                    baseline += if line_size > 0. { line_size } else { font_size(def) };
                    write!(svg,r#"<text x="{xpos}" y="{baseline}" text-anchor="{align}" xml:space="preserve" font-family="Pretendard">{spans}</text>"#).unwrap();
                    baseline += 2.;
                    spans.clear();
                };
                for run in para.children().filter(XmlNode::is_element) {
                    if run.has_tag_name((NS_A, "br")) {
                        write_line(&mut svg, &mut spans, line_size);
                        line_size = 0.;
                        continue;
                    }
                    let Some(text) = child(run, NS_A, "t") else { continue };
                    let rp = child(run, NS_A, "rPr");
                    let size = font_size(rp);
                    line_size = line_size.max(size);
                    let explicit = |key: &str| rp.and_then(|n| on_off(n, key)).or_else(|| def.and_then(|n| on_off(n, key)));
                    let weight = if explicit("b").or(cell.region_bold).unwrap_or(false) { "bold" } else { "normal" };
                    let italic = if explicit("i").or(cell.region_italic).unwrap_or(false) { "italic" } else { "normal" };
                    let ink = rp
                        .and_then(|n| fill_of(theme, n).flatten())
                        .or_else(|| def.and_then(|n| fill_of(theme, n).flatten()))
                        .or_else(|| cell.region_ink.clone())
                        .unwrap_or_else(|| "#222222".to_owned());
                    write!(spans,r#"<tspan font-size="{size}" font-weight="{weight}" font-style="{italic}" fill="{ink}">{}</tspan>"#,xml::escape_text(text.text().unwrap_or(""))?).unwrap();
                }
                write_line(&mut svg, &mut spans, line_size);
            }
        }
        svg.push_str("</g>");
    }
    Ok(svg)
}

#[cfg(test)]
mod table_style_tests {
    use super::*;

    const THEME: &str = r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Office"><a:themeElements><a:clrScheme name="Office"><a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1><a:dk2><a:srgbClr val="44546A"/></a:dk2><a:lt2><a:srgbClr val="E7E6E6"/></a:lt2><a:accent1><a:srgbClr val="4472C4"/></a:accent1><a:accent2><a:srgbClr val="ED7D31"/></a:accent2><a:accent3><a:srgbClr val="A5A5A5"/></a:accent3><a:accent4><a:srgbClr val="FFC000"/></a:accent4><a:accent5><a:srgbClr val="5B9BD5"/></a:accent5><a:accent6><a:srgbClr val="70AD47"/></a:accent6><a:hlink><a:srgbClr val="0563C1"/></a:hlink><a:folHlink><a:srgbClr val="954F72"/></a:folHlink></a:clrScheme></a:themeElements></a:theme>"#;

    const MEDIUM: &str = "{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}";

    fn env(styles: Option<&str>) -> TableEnv {
        TableEnv { styles: styles.map(str::to_owned), theme: Some(Theme::parse(THEME.as_bytes()).unwrap()) }
    }

    /// A two-column table of `rows` rows. `tbl_pr` is the `a:tblPr` element and `tc_pr` the `a:tcPr` element of every cell.
    fn table(tbl_pr: &str, rows: usize, tc_pr: &str) -> String {
        let cell = |text: &str| {
            format!(r#"<a:tc><a:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="en-US"/><a:t>{text}</a:t></a:r></a:p></a:txBody>{tc_pr}</a:tc>"#)
        };
        let row = format!(r#"<a:tr h="457200">{}{}</a:tr>"#, cell("x"), cell("y"));
        format!(
            r#"<a:tbl xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">{tbl_pr}<a:tblGrid><a:gridCol w="914400"/><a:gridCol w="914400"/></a:tblGrid>{}</a:tbl>"#,
            row.repeat(rows)
        )
    }

    fn render(table_xml: &str, env: &TableEnv) -> String {
        let doc = roxmltree::Document::parse(table_xml).unwrap();
        table_svg(doc.root_element(), 400.0, 300.0, env).unwrap()
    }

    /// The fill of each cell rectangle in drawing order. `None` is transparent.
    fn fills(svg: &str) -> Vec<Option<String>> {
        svg.split("<rect ")
            .skip(1)
            .map(|segment| segment.split("/>").next().unwrap_or(""))
            .filter(|rect| rect.contains(" fill=\""))
            .map(|rect| {
                rect.split(" fill=\"")
                    .nth(1)
                    .and_then(|s| s.split('"').next())
                    .filter(|v| *v != "none")
                    .map(str::to_owned)
            })
            .collect()
    }

    /// The (stroke, stroke-width) of each drawn line.
    fn lines(svg: &str) -> Vec<(String, String)> {
        svg.split("<line ")
            .skip(1)
            .map(|segment| {
                let attr = |name: &str| {
                    segment.split(&format!(" {name}=\"")).nth(1).and_then(|s| s.split('"').next()).unwrap_or("").to_owned()
                };
                (attr("stroke"), attr("stroke-width"))
            })
            .collect()
    }

    fn tbl_pr(flags: &str) -> String {
        format!(r#"<a:tblPr {flags}><a:tableStyleId>{MEDIUM}</a:tableStyleId></a:tblPr>"#)
    }

    /// Fill letters per row: A accent 1, B band 1 (tint 40%), E whole table (tint 20%). Values read from PowerPoint.
    fn letters(fills: &[Option<String>], cols: usize) -> Vec<String> {
        fills
            .chunks(cols)
            .map(|row| {
                row.iter()
                    .map(|c| match c.as_deref() {
                        Some("#4472C4") => 'A',
                        Some("#CFD5EA") => 'B',
                        Some("#E9EBF5") => 'E',
                        _ => '?',
                    })
                    .collect()
            })
            .collect()
    }

    fn grid_table(tbl_pr: &str, rows: usize, cols: usize) -> String {
        let cell = r#"<a:tc><a:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang="en-US"/></a:p></a:txBody><a:tcPr/></a:tc>"#;
        let row = format!(r#"<a:tr h="457200">{}</a:tr>"#, cell.repeat(cols));
        format!(
            r#"<a:tbl xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">{tbl_pr}<a:tblGrid>{}</a:tblGrid>{}</a:tbl>"#,
            r#"<a:gridCol w="914400"/>"#.repeat(cols),
            row.repeat(rows)
        )
    }

    #[test]
    fn the_header_takes_accent1_and_the_bands_take_the_built_in_tints() {
        let svg = render(&table(&tbl_pr(r#"firstRow="1" bandRow="1""#), 3, ""), &env(None));
        let filled = fills(&svg);
        let f: Vec<&str> = filled.iter().map(|c| c.as_deref().unwrap_or("none")).collect();
        assert_eq!(f, ["#4472C4", "#4472C4", "#CFD5EA", "#CFD5EA", "#E9EBF5", "#E9EBF5"]);
    }

    #[test]
    fn the_flags_pick_the_regions_as_powerpoint_does() {
        let all = grid_table(&tbl_pr(r#"firstRow="1" bandRow="1" firstCol="1" lastRow="1" lastCol="1" bandCol="1""#), 5, 4);
        assert_eq!(letters(&fills(&render(&all, &env(None))), 4), ["AAAA", "ABBA", "ABEA", "ABBA", "AAAA"]);
        let header_first_last = grid_table(&tbl_pr(r#"firstRow="1" firstCol="1" lastRow="1""#), 5, 4);
        assert_eq!(letters(&fills(&render(&header_first_last, &env(None))), 4), ["AAAA", "AEEE", "AEEE", "AEEE", "AAAA"]);
        let no_header = grid_table(&tbl_pr(r#"bandRow="1""#), 5, 4);
        assert_eq!(letters(&fills(&render(&no_header, &env(None))), 4), ["BBBB", "EEEE", "BBBB", "EEEE", "BBBB"]);
    }

    #[test]
    fn without_first_row_the_first_row_is_the_first_band() {
        let with_header = fills(&render(&table(&tbl_pr(r#"firstRow="1" bandRow="1""#), 3, ""), &env(None)));
        let without = fills(&render(&table(&tbl_pr(r#"bandRow="1""#), 3, ""), &env(None)));
        assert_eq!(without[0], with_header[2]);
        assert_eq!(without[2], with_header[4]);
    }

    #[test]
    fn a_direct_cell_fill_overrides_the_style_fill() {
        let tc = r#"<a:tcPr><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></a:tcPr>"#;
        let f = fills(&render(&table(&tbl_pr(r#"firstRow="1" bandRow="1""#), 2, tc), &env(None)));
        assert!(f.iter().all(|c| c.as_deref() == Some("#FF0000")));
    }

    #[test]
    fn a_style_in_table_styles_xml_is_used_before_the_built_in_one() {
        let styles = format!(
            r#"<a:tblStyleLst xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:tblStyle styleId="{MEDIUM}" styleName="Custom"><a:wholeTbl><a:tcStyle><a:fill><a:solidFill><a:srgbClr val="FF00FF"/></a:solidFill></a:fill></a:tcStyle></a:wholeTbl></a:tblStyle></a:tblStyleLst>"#
        );
        let f = fills(&render(&table(&tbl_pr(r#"firstRow="1""#), 2, ""), &env(Some(&styles))));
        assert!(f.iter().all(|c| c.as_deref() == Some("#FF00FF")));
    }

    #[test]
    fn a_table_without_a_style_keeps_the_plain_fill_and_grey_lines() {
        let xml = table(r#"<a:tblPr firstRow="1"/>"#, 2, "");
        let svg = render(&xml, &env(None));
        assert!(fills(&svg).iter().all(|c| c.as_deref() == Some("#ffffff")));
        assert!(lines(&svg).iter().all(|(stroke, width)| stroke == "#999999" && width == "0.7"));
    }

    #[test]
    fn the_header_text_is_bold_white_and_the_body_text_takes_dk1() {
        let svg = render(&table(&tbl_pr(r#"firstRow="1" bandRow="1""#), 2, ""), &env(None));
        assert!(svg.contains(r##"font-weight="bold" font-style="normal" fill="#FFFFFF""##));
        assert!(svg.contains(r##"font-weight="normal" font-style="normal" fill="#000000""##));
    }

    #[test]
    fn the_style_draws_white_inside_lines_and_a_three_point_header_rule() {
        let svg = render(&table(&tbl_pr(r#"firstRow="1" bandRow="1""#), 2, ""), &env(None));
        let drawn = lines(&svg);
        assert!(drawn.contains(&("#FFFFFF".to_owned(), "1.3333333333333333".to_owned())));
        assert!(drawn.contains(&("#FFFFFF".to_owned(), "4".to_owned())));
        assert!(drawn.iter().all(|(stroke, _)| stroke == "#FFFFFF"));
    }
}
fn fonts() -> Arc<resvg::usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<resvg::usvg::fontdb::Database>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut db = resvg::usvg::fontdb::Database::new();
            let mut dirs = vec![];
            if let Some(d) = std::env::var_os("DESIGNLLM_FONT_DIR") {
                dirs.push(d.into());
            }
            if let Some(d) = std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.join("assets/fonts"))) {
                dirs.push(d);
            }
            if cfg!(debug_assertions) {
                dirs.push(std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts"));
            }
            for dir in dirs {
                if let Ok(font) = std::fs::read(dir.join("Pretendard-Regular.ttf")) {
                    db.load_font_data(font);
                    if let Ok(b) = std::fs::read(dir.join("Pretendard-Bold.ttf")) {
                        db.load_font_data(b);
                    }
                    break;
                }
            }
            db.set_sans_serif_family("Pretendard");
            db.set_serif_family("Pretendard");
            Arc::new(db)
        })
        .clone()
}
fn png(fragment: &str, w: f64, h: f64) -> DltResult<Vec<u8>> {
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">{fragment}</svg>"#
    );
    let mut options = resvg::usvg::Options { fontdb: fonts(), font_family: "Pretendard".into(), ..Default::default() };
    options.image_href_resolver.resolve_string = Box::new(|_, _| None);
    options.image_href_resolver.resolve_data = Box::new(|_, _, _| None);
    let tree = resvg::usvg::Tree::from_str(&svg, &options).map_err(|e| unsupported(&e.to_string()))?;
    let scale = (1600. / w.max(h)).min(2.);
    let mut pix = tiny_skia::Pixmap::new((w * scale).ceil().max(1.) as u32, (h * scale).ceil().max(1.) as u32)
        .ok_or_else(|| unsupported("invalid native frame size"))?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale as f32, scale as f32), &mut pix.as_mut());
    pix.encode_png().map_err(|e| unsupported(&e.to_string()))
}
fn primitive_id(p: &Primitive) -> &str {
    match p {
        Primitive::Image { node_id, .. }
        | Primitive::Text { node_id, .. }
        | Primitive::Shape { node_id, .. }
        | Primitive::Line { node_id, .. }
        | Primitive::Path { node_id, .. } => node_id,
    }
}

pub(crate) fn layout(
    a: &Artifact,
    state: &SlideState,
    ctx: &EngineContext<'_>,
    selected: Option<&[usize]>,
) -> DltResult<RenderScene> {
    let mut scene = layout::layout_slides(&state.pages, &state.mappings, ctx, selected)?;
    if !state.opaque.iter().any(|r| r.anchor.contains("graphicFrame")) {
        return Ok(scene);
    }
    let pkg = base_package(a, ctx)?;
    let tables = TableEnv::load(&pkg);
    for page in &mut scene.pages {
        let pm = page_map(&state.mappings, &page.id)?;
        if !pkg.has_part(&pm.part) {
            continue;
        }
        let d = doc(pkg.part(&pm.part)?)?;
        for (frame, nv) in frames(&d).filter(|(f, _)| f.parent().is_some_and(|p| p.has_tag_name((NS_P, "spTree")))) {
            let Some((data, b)) = frame_body(frame).zip(bounds(frame)) else { continue };
            let (w, h) = (
                (b.width as f64 / EMU_PER_CSS_PX as f64).clamp(1., 20000.),
                (b.height as f64 / EMU_PER_CSS_PX as f64).clamp(1., 20000.),
            );
            let id = format!("{}:{}", page.id, nv.attribute("id").unwrap_or(""));
            // A chart the shared chart crate reads is drawn as native primitives. Other charts and tables are pictures.
            let native = if data.has_tag_name((C, "chart")) {
                rel(&pkg, &pm.part, data.attribute((NS_R, "id")).unwrap_or(""), "chart")
                    .and_then(|part| native_chart(&pkg, pkg.part(&part)?, b, &id, ctx))
                    .ok()
                    .flatten()
            } else {
                None
            };
            let drawn = match native {
                Some(primitives) => Drawn::Native(primitives),
                None => {
                    let fragment = if data.has_tag_name((NS_A, "tbl")) {
                        table_svg(data, w, h, &tables)
                    } else if data.has_tag_name((C, "chart")) {
                        rel(&pkg, &pm.part, data.attribute((NS_R, "id")).unwrap_or(""), "chart").and_then(|part| {
                            let xml = themed_chart_xml(&pkg, pkg.part(&part)?)?;
                            let chart = rhwp_ooxml_chart::parser::parse_chart_xml(&xml)
                                .ok_or_else(|| unsupported("unrecognized chart type"))?;
                            Ok(rhwp_ooxml_chart::renderer::render_chart_svg(&chart, 0., 0., w, h))
                        })
                    } else {
                        continue;
                    };
                    let bytes = match fragment.and_then(|s| png(&s, w, h)) {
                        Ok(b) => b,
                        Err(e) => {
                            scene.diagnostics.push(Diagnostic {
                                code: "PPTX_NATIVE_PREVIEW".into(),
                                message: e.message,
                                node_id: Some(id),
                                blocking: false,
                                params: Default::default(),
                            });
                            continue;
                        }
                    };
                    Drawn::Image(ctx.assets.put(&bytes, "image/png")?)
                }
            };
            let following = frame
                .next_siblings()
                .skip(1)
                .filter_map(|s| {
                    s.descendants().find(|n| n.has_tag_name((NS_P, "cNvPr"))).and_then(|n| n.attribute("id"))
                })
                .map(|n| format!("{}:{n}", page.id));
            let original = state.pages.iter().find(|p| p.id == page.id);
            let added = original
                .into_iter()
                .flat_map(|p| p.nodes.iter())
                .filter(|n| {
                    state
                        .mappings
                        .get(&n.id)
                        .is_some_and(|m| m.get("origin").and_then(Value::as_str) == Some(designllm_pptx::ORIGIN_ADDED))
                })
                .map(|n| n.id.clone());
            let next_id = following.chain(added).find(|id| page.primitives.iter().any(|p| primitive_id(p) == id));
            let next = next_id
                .as_ref()
                .and_then(|id| page.primitives.iter().position(|p| primitive_id(p) == id))
                .unwrap_or(page.primitives.len());
            let region = next_id
                .as_ref()
                .and_then(|id| page.source_map.iter().position(|r| &r.node_id == id))
                .unwrap_or(page.source_map.len());
            match drawn {
                Drawn::Native(primitives) => {
                    let tail = page.primitives.split_off(next);
                    page.primitives.extend(primitives);
                    page.primitives.extend(tail);
                }
                Drawn::Image(asset) => page.primitives.insert(
                    next,
                    Primitive::Image { node_id: id.clone(), bounds: b, asset, fit: None, image_crop_pixel_rect: None, style: None },
                ),
            }
            page.source_map
                .insert(region, SourceRegion { node_id: id, bounds: b, logical_range: None, grapheme_rects: vec![] });
        }
    }
    Ok(scene)
}

/// What a chart or table frame of a slide is drawn as: its native primitives, or a picture of its rendering.
enum Drawn {
    Native(Vec<Primitive>),
    Image(designllm_contracts::AssetRef),
}

/// A chart the shared chart crate reads, painted as primitives in `bounds`, with the deck's first theme part for its colours.
/// `None` when the crate does not read the chart's kind, so the caller draws the chart another way.
fn native_chart(
    package: &designllm_package::Package,
    chart: &[u8],
    bounds: Rect,
    id: &designllm_contracts::Id,
    ctx: &designllm_contracts::EngineContext<'_>,
) -> DltResult<Option<Vec<Primitive>>> {
    let theme = match designllm_pptx::theme::theme_parts(package)?.into_iter().next() {
        Some(part) => Some(package.part(&part)?.to_vec()),
        None => None,
    };
    let Some(parsed) = designllm_drawingml_chart::parse(chart, theme.as_deref()) else {
        return Ok(None);
    };
    designllm_drawingml_chart::paint(&parsed, bounds, id, ctx.renderer).map(Some)
}

/// The chart part with the deck theme's colours written into it. The chart crate reads series colours from
/// `a:srgbClr` only, maps `accent1` to `accent6` to fixed colours, and gives a series without a colour its own palette.
fn themed_chart_xml(package: &designllm_package::Package, chart: &[u8]) -> DltResult<Vec<u8>> {
    let Some(theme_part) = designllm_pptx::theme::theme_parts(package)?.into_iter().next() else {
        return Ok(chart.to_vec());
    };
    let theme = designllm_pptx::theme::Theme::parse(package.part(&theme_part)?)?;
    apply_theme_colours(chart, &theme.colors)
}

/// A `RRGGBB` colour with DrawingML luminance modifiers applied in HSL: `lumMod` scales the lightness, `lumOff` adds to it.
/// The result is clamped to 0..=1 lightness and written as uppercase `RRGGBB`.
fn with_luminance(hex: &str, lum_mod: Option<f64>, lum_off: Option<f64>) -> String {
    let channel = |i: usize| f64::from(u8::from_str_radix(hex.get(i..i + 2).unwrap_or("00"), 16).unwrap_or(0)) / 255.0;
    let (r, g, b) = (channel(0), channel(2), channel(4));
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let delta = max - min;
    let lightness = (max + min) / 2.0;
    let saturation = if delta == 0.0 { 0.0 } else { delta / (1.0 - (2.0 * lightness - 1.0).abs()) };
    let hue = if delta == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / delta) % 6.0)
    } else if max == g {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    let hue = hue.rem_euclid(360.0);
    let lightness = (lightness * lum_mod.unwrap_or(1.0) + lum_off.unwrap_or(0.0)).clamp(0.0, 1.0);
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let second = chroma * (1.0 - ((hue / 60.0) % 2.0 - 1.0).abs());
    let offset = lightness - chroma / 2.0;
    let (r1, g1, b1) = match (hue / 60.0) as u32 {
        0 => (chroma, second, 0.0),
        1 => (second, chroma, 0.0),
        2 => (0.0, chroma, second),
        3 => (0.0, second, chroma),
        4 => (second, 0.0, chroma),
        _ => (chroma, 0.0, second),
    };
    let to_byte = |v: f64| ((v + offset) * 255.0).round().clamp(0.0, 255.0) as u8;
    format!("{:02X}{:02X}{:02X}", to_byte(r1), to_byte(g1), to_byte(b1))
}

/// Writes theme colours into chart XML. Each `a:schemeClr` that names a theme colour becomes an `a:srgbClr` of that
/// colour, and keeps its children. A series without `c:spPr` gets the fill of accent `(c:idx % 6) + 1`, as PowerPoint
/// gives it. XML that does not parse is returned unchanged, so the chart crate reports it as before.
fn apply_theme_colours(chart: &[u8], colors: &std::collections::BTreeMap<String, String>) -> DltResult<Vec<u8>> {
    const C: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
    const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
    let Ok((text, offset)) = designllm_package::xml::text_and_offset(chart) else {
        return Ok(chart.to_vec());
    };
    let Ok(doc) = roxmltree::Document::parse(text) else {
        return Ok(chart.to_vec());
    };
    let colour = |name: &str| -> Option<String> {
        let key = match name {
            "tx1" => "dk1",
            "bg1" => "lt1",
            "tx2" => "dk2",
            "bg2" => "lt2",
            other => other,
        };
        colors.get(key).map(|hex| hex.trim_start_matches('#').to_ascii_uppercase())
    };
    let mut splices = Vec::new();
    let mut series_count = 0usize;
    for node in doc.descendants().filter(|n| n.is_element()) {
        let name = node.tag_name();
        if name.namespace() == Some(A) && name.name() == "schemeClr" {
            let (Some(hex), Some(prefix)) = (node.attribute("val").and_then(colour), node.lookup_prefix(A)) else {
                continue;
            };
            let range = (node.range().start + offset)..(node.range().end + offset);
            // The luminance modifiers (`lumMod`, `lumOff`) are applied to the colour here and dropped from the element, so
            // the chart crate reads the final colour; the other children (such as alpha) are kept.
            let modifier = |name: &str| {
                node.children()
                    .find(|c| c.is_element() && c.tag_name().name() == name)
                    .and_then(|c| c.attribute("val"))
                    .and_then(|v| v.parse::<f64>().ok())
                    .map(|v| v / 100_000.0)
            };
            let (lum_mod, lum_off) = (modifier("lumMod"), modifier("lumOff"));
            let (hex, inner) = if lum_mod.is_some() || lum_off.is_some() {
                let kept: String = node
                    .children()
                    .filter(|c| c.is_element() && !matches!(c.tag_name().name(), "lumMod" | "lumOff"))
                    .map(|c| std::str::from_utf8(&chart[(c.range().start + offset)..(c.range().end + offset)]).unwrap_or(""))
                    .collect();
                (with_luminance(&hex, lum_mod, lum_off), kept)
            } else {
                let inner = match designllm_package::xml::content_range(chart, &range)? {
                    Some(content) => std::str::from_utf8(&chart[content]).unwrap_or("").to_string(),
                    None => String::new(),
                };
                (hex, inner)
            };
            let fragment = if inner.is_empty() {
                format!("<{prefix}:srgbClr val=\"{hex}\"/>")
            } else {
                format!("<{prefix}:srgbClr val=\"{hex}\">{inner}</{prefix}:srgbClr>")
            };
            splices.push(designllm_package::xml::replace_element(&range, &fragment));
        } else if name.namespace() == Some(C) && name.name() == "ser" {
            let position = series_count;
            series_count += 1;
            let has_props = node
                .children()
                .any(|c| c.is_element() && c.tag_name().namespace() == Some(C) && c.tag_name().name() == "spPr");
            if has_props {
                continue;
            }
            let (Some(c_prefix), Some(a_prefix)) = (node.lookup_prefix(C), node.lookup_prefix(A)) else {
                continue;
            };
            let ordinal = node
                .children()
                .find(|c| c.is_element() && c.tag_name().namespace() == Some(C) && c.tag_name().name() == "idx")
                .and_then(|c| c.attribute("val"))
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(position);
            // The fill goes after `c:idx`, `c:order` and `c:tx`, the last of which is present.
            let anchor = node
                .children()
                .filter(|c| c.is_element() && c.tag_name().namespace() == Some(C))
                .filter(|c| matches!(c.tag_name().name(), "idx" | "order" | "tx"))
                .last();
            let (Some(anchor), Some(hex)) = (anchor, colour(&format!("accent{}", ordinal % 6 + 1))) else {
                continue;
            };
            let fragment = format!(
                "<{c_prefix}:spPr><{a_prefix}:solidFill><{a_prefix}:srgbClr val=\"{hex}\"/></{a_prefix}:solidFill></{c_prefix}:spPr>"
            );
            splices.push(designllm_package::xml::insert_at(anchor.range().end + offset, &fragment));
        }
    }
    designllm_package::xml::apply(chart, splices)
}

#[cfg(test)]
mod chart_theme_tests {
    use super::*;

    #[test]
    fn series_without_fill_take_the_theme_accents_in_order_and_scheme_colours_become_srgb() {
        let colors: std::collections::BTreeMap<String, String> = [("accent1", "4472C4"), ("accent2", "ED7D31"), ("accent3", "A5A5A5")]
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let chart = br#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:barChart><c:ser><c:idx val="0"/><c:order val="0"/><c:val/></c:ser><c:ser><c:idx val="1"/><c:order val="1"/><c:spPr><a:solidFill><a:schemeClr val="accent3"><a:lumMod val="75000"/></a:schemeClr></a:solidFill></c:spPr><c:val/></c:ser></c:barChart></c:plotArea></c:chart></c:chartSpace>"#;
        let out = String::from_utf8(apply_theme_colours(chart, &colors).unwrap()).unwrap();
        assert!(
            out.contains(r#"<c:order val="0"/><c:spPr><a:solidFill><a:srgbClr val="4472C4"/></a:solidFill></c:spPr>"#),
            "{out}"
        );
        // accent3 A5A5A5 at lumMod 75 % is 7C7C7C (Office's "Darker 25 %"); the chart crate ignores lumMod on srgbClr.
        assert!(out.contains(r#"<a:solidFill><a:srgbClr val="7C7C7C"/></a:solidFill>"#), "{out}");
        let parsed = rhwp_ooxml_chart::parser::parse_chart_xml(out.as_bytes()).expect("the chart still parses");
        let colours: Vec<Option<u32>> = parsed.series.iter().map(|s| s.color).collect();
        assert_eq!(colours, vec![Some(0x4472C4), Some(0x7C7C7C)]);
    }
}

#[cfg(test)]
mod chart_colour_tests {
    use super::*;

    fn colours(pairs: &[(&str, &str)]) -> std::collections::BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn a_scheme_colour_with_luminance_modifiers_is_written_as_the_modified_colour_without_them() {
        let chart = br#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:txPr><a:p><a:pPr><a:defRPr><a:solidFill><a:schemeClr val="tx1"><a:lumMod val="65000"/><a:lumOff val="35000"/></a:schemeClr></a:solidFill></a:defRPr></a:pPr></a:p></c:txPr></c:chartSpace>"#;
        let out = String::from_utf8(apply_theme_colours(chart, &colours(&[("dk1", "#000000")])).unwrap()).unwrap();
        assert!(out.contains(r#"<a:srgbClr val="595959"/>"#), "tx1 at 65 % with 35 % offset is 595959: {out}");
        assert!(!out.contains("lumMod") && !out.contains("lumOff"), "the modifiers are applied, not left for the reader: {out}");
    }

    #[test]
    fn a_colour_with_alpha_keeps_the_alpha_and_loses_only_the_luminance_modifiers() {
        let chart = br#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:spPr><a:solidFill><a:schemeClr val="accent1"><a:lumMod val="50000"/><a:alpha val="40000"/></a:schemeClr></a:solidFill></c:spPr></c:chartSpace>"#;
        let out = String::from_utf8(apply_theme_colours(chart, &colours(&[("accent1", "FF0000")])).unwrap()).unwrap();
        assert!(out.contains(r#"<a:srgbClr val="800000"><a:alpha val="40000"/></a:srgbClr>"#), "red at half lightness with alpha kept: {out}");
    }

    #[test]
    fn luminance_modifiers_follow_hsl() {
        assert_eq!(with_luminance("FFFFFF", Some(0.5), None), "808080");
        assert_eq!(with_luminance("000000", None, Some(0.35)), "595959");
        assert_eq!(with_luminance("FF0000", None, None), "FF0000");
        assert_eq!(with_luminance("FF0000", Some(0.5), None), "800000");
    }
}
