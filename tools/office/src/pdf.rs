//! Parse MuPDF's structured text and drawing trace. The external reader is a
//! test dependency only. Keep measurements in PDF points until the final conversion.
use anyhow::{bail, ensure, Context, Result};
use roxmltree::{Document, Node};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path, process::Command};

fn extract(path: &Path, trace: bool) -> Result<String> {
    let mut cmd = Command::new(std::env::var_os("DLT_MUTOOL").unwrap_or_else(|| "mutool".into()));
    if trace {
        cmd.args(["draw", "-q", "-F", "trace"]);
    } else {
        // draw's stext defaults use glyph outlines instead of font metrics.
        cmd.args([
            "convert",
            "-F",
            "stext",
            "-O",
            "preserve-whitespace,preserve-ligatures",
        ]);
    }
    let out = cmd
        .args(["-o", "-"])
        .arg(std::path::absolute(path)?)
        .output()
        .context("set DLT_MUTOOL to the mutool executable")?;
    ensure!(
        out.status.success(),
        "{}: {}",
        path.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8(out.stdout)?)
}
fn attr<'a>(n: Node<'a, '_>, key: &str) -> Result<&'a str> {
    n.attribute(key)
        .with_context(|| format!("missing {key} on {}", n.tag_name().name()))
}
fn number(n: Node<'_, '_>, key: &str) -> Result<f64> {
    let value = attr(n, key)?.parse::<f64>()?;
    ensure!(value.is_finite(), "invalid metric {key}");
    Ok(value)
}
fn numbers<const N: usize>(n: Node<'_, '_>, key: &str) -> Result<[f64; N]> {
    let mut tokens = attr(n, key)?.split_whitespace();
    let mut result = [0_f64; N];
    for value in &mut result {
        *value = tokens.next().context("missing coordinate")?.parse()?;
        ensure!(value.is_finite(), "invalid {key} coordinate");
    }
    ensure!(tokens.next().is_none(), "extra {key} coordinates");
    Ok(result)
}
fn elements<'a, 'b>(n: Node<'a, 'b>, tag: &'static str) -> impl Iterator<Item = Node<'a, 'b>> {
    n.descendants().filter(move |c| c.has_tag_name(tag))
}

pub fn word(path: &Path) -> Result<Value> {
    let text = extract(path, false)?;
    let doc = Document::parse(&text)?;
    let mut pages = vec![];
    for page in elements(doc.root(), "page") {
        let mut spans = Vec::<Value>::new();
        for line in elements(page, "line") {
            let mut previous = None;
            for font in elements(line, "font") {
                let name = attr(font, "name")?;
                let key = (name, attr(font, "size")?);
                let mut chars = elements(font, "char");
                let Some(first) = chars.next() else { continue };
                let mut text = attr(first, "c")?.to_owned();
                for c in chars {
                    text.push_str(attr(c, "c")?);
                }
                if previous == Some(key) {
                    let last = spans.last_mut().unwrap();
                    last[3] = json!(format!("{}{text}", last[3].as_str().unwrap()));
                } else {
                    let point =
                        |key| number(first, key).map(|v| (v * 100.).round_ties_even() / 100.);
                    spans.push(json!([point("x")?, point("y")?, name, text]));
                    previous = Some(key);
                }
            }
        }
        pages.push(spans);
    }
    ensure!(!pages.is_empty(), "no PDF pages");
    Ok(json!(pages))
}

type Rect = [f64; 4];
fn union(a: Rect, b: Rect) -> Rect {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}
fn bounds(n: Node<'_, '_>) -> Result<Rect> {
    let [a, b, c, d, e, f] = numbers(n, "transform")?;
    let point = |x: f64, y: f64| {
        let (x, y) = (x * a + y * c + e, x * b + y * d + f);
        [x, y, x, y]
    };
    if n.has_tag_name("fill_image") {
        return Ok(union(
            union(point(0., 0.), point(1., 1.)),
            union(point(0., 1.), point(1., 0.)),
        ));
    }
    let mut rect = None;
    for op in n.children().filter(Node::is_element) {
        match op.tag_name().name() {
            "moveto" | "lineto" => {
                let p = point(number(op, "x")?, number(op, "y")?);
                rect = Some(rect.map_or(p, |r| union(r, p)));
            }
            "closepath" => {}
            tag => bail!("unsupported path operation {tag}"),
        }
    }
    rect.context("empty path")
}
fn color(n: Node<'_, '_>) -> Result<String> {
    let [r, g, b] = match attr(n, "colorspace")? {
        "DeviceRGB" => numbers(n, "color")?,
        "DeviceGray" => [number(n, "color")?; 3],
        space => bail!("unsupported color space {space}"),
    }
    .map(|c| (c * 255.).round_ties_even() as u8);
    Ok(format!("#{r:02X}{g:02X}{b:02X}"))
}
fn measure(page: Node<'_, '_>, trace: Node<'_, '_>, index: usize, borders: bool) -> Result<Value> {
    let (width, height) = (number(page, "width")?, number(page, "height")?);
    ensure!(width > 0. && height > 0., "invalid page size");
    // Hangul rounds each A4 edge up to its 12 HWPUNIT printer grid.
    let sx = 59532. / width;
    let sy = 84192. / height;
    let x = |n: f64| (n * sx).round_ties_even() as i64;
    let y = |n: f64| (n * sy).round_ties_even() as i64;
    let rect = |[l, t, r, b]: Rect| json!({"x0":x(l),"y0":y(t),"x1":x(r),"y1":y(b)});
    let mut lines = vec![];
    for line in elements(page, "line") {
        let Some(first) = elements(line, "char").next() else {
            continue;
        };
        let mut text = String::new();
        for ch in elements(line, "char") {
            text.push_str(attr(ch, "c")?);
        }
        let text = text.trim();
        let [l, t, r, b] = numbers(line, "bbox")?;
        ensure!(l <= r && t <= b, "invalid line bounds");
        let base = y(number(first, "y")?);
        if borders {
            if !text.is_empty() {
                lines.push(json!([
                    text.chars().take(12).collect::<String>(),
                    x(l),
                    base
                ]));
            }
        } else {
            lines.push(json!({"t":text,"x0":x(l),"x1":x(r),"top":y(t),"bottom":y(b),"base":base}));
        }
    }
    let mut boxes = vec![];
    let mut pics = vec![];
    let mut fills = BTreeMap::<String, Rect>::new();
    for n in trace.descendants() {
        let stroke = n.has_tag_name("stroke_path");
        if !borders && n.has_tag_name("fill_image") {
            pics.push(rect(bounds(n)?));
            continue;
        }
        if !(n.has_tag_name("fill_path") || (borders && stroke)) {
            continue;
        }
        let mut name = color(n)?;
        if borders {
            let [l, t, r, b] = bounds(n)?;
            if stroke {
                let [a, b, _, _, _, _] = numbers(n, "transform")?;
                name.push_str(&format!("/{}", y(number(n, "linewidth")? * a.hypot(b))));
            }
            boxes.push(json!([name, x(l), y(t), x(r), y(b)]));
        } else if [
            "#FF0000", "#00AA00", "#0000FF", "#FF00FF", "#00AAAA", "#AAAA00",
        ]
        .contains(&name.as_str())
        {
            let r = bounds(n)?;
            fills
                .entry(name)
                .and_modify(|a| *a = union(*a, r))
                .or_insert(r);
        }
    }
    if borders {
        return Ok(json!({"lines":lines,"boxes":boxes}));
    }
    let fills = fills
        .into_iter()
        .map(|(k, v)| (k, rect(v)))
        .collect::<BTreeMap<_, _>>();
    Ok(json!({"page":index,"lines":lines,"fills":fills,"pics":pics}))
}
pub fn hangul(path: &Path, borders: bool) -> Result<Value> {
    let text = extract(path, false)?;
    let trace = extract(path, true)?;
    hangul_pages(&text, &trace, borders)
}

fn hangul_pages(text: &str, trace: &str, borders: bool) -> Result<Value> {
    let (doc, draw) = (Document::parse(text)?, Document::parse(trace)?);
    let pages = elements(doc.root(), "page").collect::<Vec<_>>();
    let drawings = elements(draw.root(), "page").collect::<Vec<_>>();
    ensure!(
        !pages.is_empty() && pages.len() == drawings.len(),
        "inconsistent PDF page counts"
    );
    let values = pages
        .into_iter()
        .zip(drawings)
        .enumerate()
        .map(|(i, (p, d))| measure(p, d, i + 1, borders))
        .collect::<Result<Vec<_>>>()?;
    Ok(Value::Array(values))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_incomplete_or_invalid_measurements() {
        let text = r#"<page width="600" height="800"><line bbox="1 2 3 4"><char y="3" c="A"/></line></page>"#;
        assert!(hangul_pages(text, "<page/>", false).is_ok());
        for bbox in ["3 2 1 4", "NaN 2 3 4", "1 2 3", "1 2 3 4 5"] {
            assert!(hangul_pages(&text.replace("1 2 3 4", bbox), "<page/>", false).is_err());
        }
        for trace in ["<page>", "<document/>", "<doc><page/><page/></doc>"] {
            assert!(hangul_pages(text, trace, false).is_err());
        }
    }

    #[test]
    fn rotated_image_bounds_use_all_four_corners() -> Result<()> {
        let doc = Document::parse(r#"<fill_image transform="2 3 -4 5 10 20"/>"#)?;
        assert_eq!(bounds(doc.root_element())?, [6., 20., 12., 28.]);
        Ok(())
    }
}
