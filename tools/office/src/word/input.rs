//! Build the measured DOCX inputs from the original bodies. Only the side parts
//! and stories absent from the raw measurement files live in story_inputs.json.
use anyhow::{Context, Result};
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs::File,
    io::{BufWriter, Write},
    path::Path,
};
use zip::{write::SimpleFileOptions, ZipWriter};

pub const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml" xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml" xmlns:w16cid="http://schemas.microsoft.com/office/word/2016/wordml/cid""#;
const XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;
const RELS: &str =
    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#;
const RT: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";

#[derive(Default, Deserialize)]
pub struct Input {
    #[serde(default)]
    pub body: String,
    rels: Vec<(String, String, String, bool)>,
    parts: serde_json::Map<String, serde_json::Value>,
}
pub fn inputs() -> Result<HashMap<String, Input>> {
    Ok(serde_json::from_str(include_str!("story_inputs.json"))?)
}

impl Input {
    pub fn write(&self, path: &Path, styles: bool) -> Result<()> {
        let mut package = ZipWriter::new(BufWriter::new(File::create(path)?));
        let mut types = String::from(
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>"#,
        );
        let mut rels = String::from(RELS);
        let mut override_type = |name: &str, kind: &str| {
            types.push_str(&format!(r#"<Override PartName="/{name}" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.{kind}+xml"/>"#))
        };
        override_type("word/document.xml", "document.main");
        let mut relation = |id: &str, kind: &str, target: &str, external: bool| {
            let mode = if external {
                r#" TargetMode="External""#
            } else {
                ""
            };
            rels.push_str(&format!(
                r#"<Relationship Id="{id}" Type="{RT}{kind}" Target="{target}"{mode}/>"#
            ));
            if !external {
                override_type(&format!("word/{target}"), kind);
            }
        };
        for (id, kind, target, external) in &self.rels {
            relation(id, kind, target, *external);
        }
        if styles {
            relation("rIdS", "styles", "styles.xml", false);
        }
        let mut part = |name: &str, xml: String| -> Result<()> {
            package.start_file(name, SimpleFileOptions::default())?;
            write!(package, "{XML}{xml}")?;
            Ok(())
        };
        part("[Content_Types].xml", types + "</Types>")?;
        part(
            "_rels/.rels",
            format!(
                r#"{RELS}<Relationship Id="rId1" Type="{RT}officeDocument" Target="word/document.xml"/></Relationships>"#
            ),
        )?;
        part(
            "word/document.xml",
            format!(
                "<w:document {NS}><w:body>{}</w:body></w:document>",
                self.body
            ),
        )?;
        part("word/_rels/document.xml.rels", rels + "</Relationships>")?;
        for (name, xml) in &self.parts {
            part(
                name,
                xml.as_str().context("invalid part")?.replace("{NS}", NS),
            )?;
        }
        if styles {
            part("word/styles.xml", format!("<w:styles {NS}/>"))?;
        }
        package.finish()?.flush()?;
        Ok(())
    }
}
