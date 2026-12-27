//! Build measured HWPX packages from the same case descriptions as the replay tests.
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    fs::File,
    io::{Cursor, Read, Write},
    path::Path,
};
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};
#[path = "../../../../crates/formats/hwpx/tests/oracle/border_xml.rs"]
mod border_xml;
#[path = "../../../../crates/formats/hwpx/tests/oracle/floating_xml.rs"]
mod floating_xml;

const BASE: &[u8] = include_bytes!("../../../../tests/hangul-oracle/shape/base.hwpx");
fn esc(text: &str) -> String {
    quick_xml::escape::partial_escape(text).replace('\r', "&#13;")
}

fn floating(case: &Value, header: &mut String) -> Result<String> {
    let mut written = floating_xml::Written::default();
    let body = case["paras"]
        .as_array()
        .context("missing paragraphs")?
        .iter()
        .enumerate()
        .map(|(i, p)| floating_xml::paragraph(p, 1001 + i, &mut written))
        .collect::<String>();
    let fills = [
        "#FF0000", "#00AA00", "#0000FF", "#FF00FF", "#00AAAA", "#AAAA00",
    ]
    .into_iter()
    .enumerate()
    .map(|(i, color)| {
        border_xml::border_fill(
            i + 3,
            &json!({"sides":"LRTB","kind":"SOLID","width":"0.12","color":"#000000","fill":color}),
        )
    })
    .collect::<String>();
    *header = header
        .replacen(
            r#"<hh:borderFills itemCnt="2">"#,
            r#"<hh:borderFills itemCnt="8">"#,
            1,
        )
        .replacen("</hh:borderFills>", &format!("{fills}</hh:borderFills>"), 1);
    if let Some(size) = case["size"].as_i64() {
        let marker = r#"<hh:charPr id="0" height="1000""#;
        ensure!(header.matches(marker).count() == 1, "unexpected base font");
        *header = header.replacen(marker, &format!(r#"<hh:charPr id="0" height="{size}""#), 1);
    }
    Ok(body)
}

fn borders(case: &Value, header: &mut String) -> Result<String> {
    let shapes = header.matches("<hh:paraPr ").count();
    let mut styles = Vec::new();
    let mut fills = String::new();
    let mut new = String::new();
    let paragraph = |id: usize, shape: usize, content: &str| {
        format!(
            r#"<hp:p id="{id}" paraPrIDRef="{shape}" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0"><hp:run charPrIDRef="0">{content}</hp:run></hp:p>"#
        )
    };
    let paras = case["paras"].as_array().context("missing paragraphs")?;
    let mut body = String::new();
    for (i, p) in paras.iter().enumerate() {
        let mut style = p.clone();
        let text = style
            .as_object_mut()
            .context("invalid style")?
            .remove("text")
            .context("missing text")?;
        let index = styles.iter().position(|s| s == &style).unwrap_or_else(|| {
            let k = styles.len();
            fills.push_str(&border_xml::border_fill(3 + k, p));
            new.push_str(&border_xml::para_shape(shapes + k, 3 + k, p));
            styles.push(style);
            k
        });
        body.push_str(&paragraph(
            1001 + i,
            shapes + index,
            &format!(
                "<hp:t>{}</hp:t>",
                esc(text.as_str().context("expected text")?)
            ),
        ));
    }
    if case["case"].as_str().is_some_and(|n| n.starts_with("cell")) {
        body = paragraph(0, 0, &border_xml::one_cell(&body));
    }
    *header = header
        .replacen(
            r#"<hh:borderFills itemCnt="2">"#,
            &format!(r#"<hh:borderFills itemCnt="{}">"#, 2 + styles.len()),
            1,
        )
        .replacen("</hh:borderFills>", &format!("{fills}</hh:borderFills>"), 1)
        .replacen(
            &format!(r#"<hh:paraProperties itemCnt="{shapes}">"#),
            &format!(r#"<hh:paraProperties itemCnt="{}">"#, shapes + styles.len()),
            1,
        )
        .replacen(
            "</hh:paraProperties>",
            &format!("{new}</hh:paraProperties>"),
            1,
        );
    Ok(format!(
        "{}{body}{}",
        paragraph(1000, 0, "<hp:t>A</hp:t>"),
        paragraph(1001 + paras.len(), 0, "<hp:t>Z</hp:t>")
    ))
}

pub(super) fn build(case: &Value, path: &Path, is_border: bool) -> Result<()> {
    let mut base = ZipArchive::new(Cursor::new(BASE))?;
    let mut header = String::new();
    base.by_name("Contents/header.xml")?
        .read_to_string(&mut header)?;
    let body = if is_border {
        borders(case, &mut header)?
    } else {
        floating(case, &mut header)?
    };
    let creator = regex::Regex::new(r#"(name="creator" content="text">)[^<]*"#)?;
    let mut out = ZipWriter::new(File::create(path)?);
    for index in 0..base.len() {
        let mut entry = base.by_index(index)?;
        let name = entry.name()?.into_owned();
        out.start_file(
            &name,
            SimpleFileOptions::default().compression_method(entry.compression()),
        )?;
        let xml = match name.as_str() {
            "Contents/header.xml" => header.clone(),
            "Contents/section0.xml" => {
                let mut section = String::new();
                entry.read_to_string(&mut section)?;
                let (lead, _) = section
                    .split_once("</hp:p>")
                    .context("no section prologue")?;
                format!("{lead}</hp:p>{body}</hs:sec>")
            }
            "Contents/content.hpf" if !is_border => {
                let mut manifest = String::new();
                entry.read_to_string(&mut manifest)?;
                let manifest=manifest.replacen("</opf:manifest>",r#"<opf:item id="image1" href="BinData/image1.png" media-type="image/png" isEmbeded="1"/></opf:manifest>"#,1);
                creator.replace_all(&manifest, "${1}oracle").into_owned()
            }
            _ => {
                std::io::copy(&mut entry, &mut out)?;
                continue;
            }
        };
        roxmltree::Document::parse(&xml).with_context(|| format!("invalid {name}"))?;
        out.write_all(xml.as_bytes())?;
    }
    if !is_border {
        out.start_file(
            "BinData/image1.png",
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
        )?;
        let mut data = Cursor::new(Vec::new());
        image::RgbImage::from_pixel(32, 32, image::Rgb([90, 140, 200]))
            .write_to(&mut data, image::ImageFormat::Png)?;
        out.write_all(data.get_ref())?;
    }
    out.finish()?;
    Ok(())
}
