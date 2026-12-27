//! Keep the original spelling of the DOCX snippets. The reference table report
//! stops at the first tblGrid close tag, including inside tracked tblGridChange.
use crate::opc::part;
use anyhow::{Context, Result};
use regex::Regex;
use std::{path::Path, sync::LazyLock};

const DOCUMENT: &str = "word/document.xml";

static IDS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#" (?:w14:\w+|w:rsid\w*)="[^"]*""#).unwrap());
static REVISION_META: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#" w:(?:author|date)="[^"]*""#).unwrap());
static SHAPE_META: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#" (?:o:gfxdata|wp14:\w+)="[^"]*""#).unwrap());
static ROW: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<w:tr(?: [^>]*)?>.*?</w:tr>").unwrap());
static CELL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<w:tc>(.*?)</w:tc>").unwrap());
static RUN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<w:r>.*?</w:r>").unwrap());
static SIZE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"<w:tcW[^>]*>|<w:vAlign[^>]*>| w:space="0" w:color="auto""#).unwrap()
});

fn fragment<'a>(text: &'a str, start: &str, end: &str) -> Result<&'a str> {
    let first = text
        .find(start)
        .with_context(|| format!("missing {start}"))?;
    let last = text[first..]
        .find(end)
        .with_context(|| format!("missing {end}"))?;
    Ok(&text[first..first + last + end.len()])
}

fn clean_revision(xml: &str) -> String {
    REVISION_META
        .replace_all(&IDS.replace_all(xml, ""), "")
        .into_owned()
}

pub(super) fn body(path: &Path) -> Result<String> {
    let xml = part(path, DOCUMENT)?;
    let (_, body) = xml.split_once("<w:body>").context("missing Word body")?;
    let (content, _) = body
        .split_once("<w:sectPr")
        .context("missing section properties")?;
    Ok(clean_revision(content))
}

pub(super) fn shape(path: &Path) -> Result<String> {
    let xml = part(path, DOCUMENT)?;
    let run = fragment(&xml, "<mc:AlternateContent>", "</mc:AlternateContent>")?;
    Ok(IDS
        .replace_all(&SHAPE_META.replace_all(run, ""), "")
        .into_owned())
}

pub(super) fn notes(path: &Path, kind: &str) -> Result<()> {
    let xml = part(path, &format!("word/{kind}s.xml"))?;
    let document = roxmltree::Document::parse(&xml)?;
    for note in document
        .root_element()
        .children()
        .filter(|n| n.has_tag_name(kind))
    {
        if !note.attributes().any(|a| a.name() == "type") {
            println!("  note {}", clean_revision(&xml[note.range()]));
        }
    }
    Ok(())
}

pub(super) fn table(path: &Path, merged: bool) -> Result<()> {
    let xml = part(path, DOCUMENT)?;
    let table = fragment(&xml, "<w:tbl>", "</w:tbl>")?;
    let table = if merged {
        clean_revision(table)
    } else {
        IDS.replace_all(table, "").into_owned()
    };
    if !merged {
        println!("   {}", fragment(&table, "<w:tblPr>", "</w:tblGrid>")?);
    }
    for (i, row) in ROW.find_iter(&table).enumerate() {
        let r = i + 1;
        let row = row.as_str();
        if !merged && row.contains("<w:tblPrEx>") {
            println!("   ex {}", fragment(row, "<w:tblPrEx>", "</w:tblPrEx>")?);
        }
        for (j, cell) in CELL.captures_iter(row).enumerate() {
            let c = j + 1;
            if merged {
                let props = fragment(&cell[1], "<w:tcPr>", "</w:tcPr>")?;
                let props = props
                    .trim_start_matches("<w:tcPr>")
                    .trim_end_matches("</w:tcPr>");
                println!("   {r}.{c} {}", SIZE.replace_all(props, ""));
            } else {
                println!("   {r}{c} {}", RUN.replace_all(&cell[1], ""));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_both_boundaries_in_order() {
        assert!(fragment("</w:tbl><w:tbl>", "<w:tbl>", "</w:tbl>").is_err());
        assert_eq!(
            fragment("x<w:tbl>y</w:tbl>z", "<w:tbl>", "</w:tbl>").unwrap(),
            "<w:tbl>y</w:tbl>"
        );
    }
    #[test]
    fn clean_only_volatile_attributes() {
        let xml = r#"<w:ins w:id="1" w:author="A" w:date="today"><w:p w14:paraId="001" w:rsidR="002"><w:t>새</w:t></w:p></w:ins>"#;
        assert_eq!(
            clean_revision(xml),
            r#"<w:ins w:id="1"><w:p><w:t>새</w:t></w:p></w:ins>"#
        );
        assert!(IDS.replace_all(xml, "").contains("w:author"));
    }
}
