//! Independent checks for the two save stages. A product file and Word's
//! re-save of that file have different expected markup.
mod canonical;
pub mod compare;
use super::input::NS;
use crate::opc::part;
use anyhow::{ensure, Context, Result};
use roxmltree::{Document, Node};
use serde_json::{json, Value};
use std::{collections::HashMap, fs, path::Path};
#[cfg(windows)]
mod fields;
#[cfg(windows)]
pub use fields::check as fields;

const FIELD_CONTROLS: [&str; 3] = ["H04_item1_reject", "T16_item0_accept", "T17_item0_reject"];

fn body(path: &Path) -> Result<String> {
    let xml = part(path, "word/document.xml")?;
    let doc = Document::parse(&xml)?;
    let node = child(doc.root_element(), "body").context("no Word body")?;
    let Some(start) = node.first_child() else {
        return Ok(String::new());
    };
    Ok(xml[start.range().start..node.last_child().unwrap().range().end].into())
}

fn child<'a, 'b>(node: Node<'a, 'b>, tag: &str) -> Option<Node<'a, 'b>> {
    node.children().find(|n| n.has_tag_name(tag))
}
fn attr<'a>(node: Node<'a, '_>, key: &str) -> Option<&'a str> {
    node.attributes()
        .find(|a| a.name() == key)
        .map(|a| a.value())
}
fn props(node: Node<'_, '_>, tags: &[&str]) -> Value {
    let mut result = json!({});
    for n in node
        .descendants()
        .filter(|n| tags.contains(&n.tag_name().name()))
    {
        let mut attrs = json!({});
        for a in n.attributes() {
            attrs[a.name()] = json!(a.value());
        }
        result[n.tag_name().name()] = attrs;
    }
    result
}
fn geometry(fragment: &str) -> Result<Value> {
    let xml = format!("<w:body {NS}>{fragment}</w:body>");
    let doc = Document::parse(&xml)?;
    let body = doc.root_element();
    let Some(table) = child(body, "tbl") else {
        let page = child(body, "sectPr")
            .and_then(|s| child(s, "pgSz"))
            .context("missing page size")?;
        return Ok(json!({"page":(["w","h","orient"].map(|k|attr(page,k)))}));
    };
    let mut result = props(table, &["tblW"]);
    let grid = child(table, "tblGrid").context("missing table grid")?;
    result["grid"] = json!(grid
        .children()
        .filter(|n| n.has_tag_name("gridCol"))
        .map(|n| attr(n, "w"))
        .collect::<Vec<_>>());
    let mut rows = vec![];
    for tr in table.children().filter(|n| n.has_tag_name("tr")) {
        let mut row = props(tr, &["gridBefore", "wBefore", "gridAfter", "wAfter"]);
        row["cells"] = json!(tr
            .children()
            .filter(|n| n.has_tag_name("tc"))
            .map(|c| props(c, &["tcW", "gridSpan"]))
            .collect::<Vec<_>>());
        rows.push(row);
    }
    result["rows"] = json!(rows);
    Ok(result)
}

struct Evidence {
    lists: Value,
    product_lists: Value,
    jobs: HashMap<String, Value>,
    errors: Value,
    opened: HashMap<String, Value>,
}
impl Evidence {
    fn read(dir: &Path) -> Result<Self> {
        let mut data: Value = serde_json::from_slice(&fs::read(dir.join("jobs.json"))?)?;
        let mut results: Value = serde_json::from_slice(&fs::read(dir.join("results.json"))?)?;
        let errors = results["errors"].take();
        ensure!(errors.is_object(), "missing product error report");
        fn index(rows: impl Iterator<Item = Result<Value>>) -> Result<HashMap<String, Value>> {
            let mut out = HashMap::new();
            for row in rows {
                let row = row?;
                let name = row["name"]
                    .as_str()
                    .context("unnamed review record")?
                    .to_owned();
                ensure!(
                    out.insert(name.clone(), row).is_none(),
                    "duplicate review record {name}"
                );
            }
            Ok(out)
        }
        let jobs = index(
            data["jobs"]
                .as_array_mut()
                .context("missing jobs")?
                .drain(..)
                .map(Ok),
        )?;
        let lines = fs::read_to_string(dir.join("opened.jsonl"))?;
        let opened = index(lines.lines().map(|l| Ok(serde_json::from_str(l)?)))?;
        ensure!(
            opened.keys().all(|name| jobs.contains_key(name)),
            "reopen log contains unknown jobs"
        );
        Ok(Self {
            jobs,
            errors,
            opened,
            lists: data["lists"].take(),
            product_lists: results["lists"].take(),
        })
    }
    fn get(&self, name: &str) -> Result<(&Value, &Value)> {
        ensure!(self.errors.get(name).is_none(), "product refused {name}");
        let job = self
            .jobs
            .get(name)
            .with_context(|| format!("missing job {name}"))?;
        let actual = self
            .opened
            .get(name)
            .with_context(|| format!("missing Word reopen {name}"))?;
        ensure!(
            job["post"].is_array() && actual["post"] == job["post"],
            "{name}: remaining revisions differ"
        );
        Ok((job, actual))
    }
}

fn geometry_controls() -> Result<HashMap<String, Value>> {
    let controls: HashMap<String, Value> = serde_json::from_str(include_str!(
        "../../../../crates/formats/docx/word-oracle/review_geometry.json"
    ))?;
    ensure!(controls.len() == 6, "incomplete geometry controls");
    Ok(controls)
}

pub fn check_geometry(dir: &Path) -> Result<()> {
    let data = Evidence::read(dir)?;
    for (name, control) in geometry_controls()? {
        let (job, actual) = data.get(&name)?;
        let saved = body(&dir.join("out").join(format!("{name}.docx")))?;
        ensure!(
            geometry(&saved)? == geometry(job["after"].as_str().context("missing first save")?)?,
            "{name}: first save geometry differs"
        );
        check_resave(job, actual, &control).with_context(|| name.clone())?;
        println!("{name} first save, remaining revisions, text and reopened geometry OK");
    }
    Ok(())
}

fn check_resave(job: &Value, actual: &Value, control: &Value) -> Result<()> {
    ensure!(actual["text"] == control["text"], "different reopened text");
    let first = job["after"].as_str().context("missing first save")?;
    let saved = actual["after"]["body"]
        .as_str()
        .context("missing reopened body")?;
    ensure!(
        geometry(saved)? == control["geometry"],
        "reopened geometry differs"
    );
    let normalize = if control["geometry"]["grid"].is_array() {
        canonical::without_grid
    } else {
        canonical::canon
    };
    ensure!(
        normalize(first)? == normalize(saved)?,
        "non-grid content differs"
    );
    Ok(())
}

#[test]
fn grid_controls_do_not_mask_formatting_or_unmeasured_widths() -> Result<()> {
    let xml = r#"<w:tbl><w:tblGrid><w:gridCol w:w="20"/></w:tblGrid></w:tbl><w:p><w:r><w:t>x</w:t></w:r></w:p>"#;
    let job = json!({"after":xml.replace("20", "10")});
    let control = json!({"geometry":geometry(xml)?, "text":"x"});
    let actual = |body: &str| json!({"after":{"body":body},"text":"x"});
    check_resave(&job, &actual(xml), &control)?;
    for changed in [
        xml.replace("20", "30"),
        xml.replace("<w:r>", "<w:r><w:rPr><w:b/></w:rPr>"),
    ] {
        assert!(check_resave(&job, &actual(&changed), &control).is_err());
    }
    Ok(())
}

#[test]
fn page_orientation_and_missing_grid_are_detected() -> Result<()> {
    let page = geometry(r#"<w:sectPr><w:pgSz w:w="14" w:h="11"/></w:sectPr>"#)?;
    assert_eq!(page, json!({"page":["14","11",null]}));
    assert!(geometry("<w:tbl/>").is_err());
    Ok(())
}
