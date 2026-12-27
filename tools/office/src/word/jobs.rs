//! Generate jobs in recorded order. All Markup includes deleted characters
//! when mapping Word offsets. A row terminator adds an extra position.
use super::input::{inputs, Input, NS};
use anyhow::{ensure, Context, Result};
use roxmltree::Node;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
};

fn visit(n: Node<'_, '_>, lengths: &mut Vec<usize>, positions: &mut Vec<(usize, usize)>) {
    for child in n.children().filter(Node::is_element) {
        if child.has_tag_name("p") {
            let len = child
                .descendants()
                .filter(|c| matches!(c.tag_name().name(), "t" | "delText"))
                .filter_map(|c| c.text())
                .map(|s| s.chars().count())
                .sum();
            positions.extend((0..=len).map(|i| (lengths.len(), i)));
            lengths.push(len);
        } else {
            visit(child, lengths, positions);
            if child.has_tag_name("tr") {
                positions.push((lengths.len(), 0));
            }
        }
    }
}

fn ranges(body: &str, start: usize, end: usize) -> Result<Option<Value>> {
    let xml = format!("<w:body {NS}>{body}</w:body>");
    let doc = roxmltree::Document::parse(&xml)?;
    // T18: Word exposes this nested revision as a single selectable object.
    if doc
        .descendants()
        .any(|c| c.has_tag_name("del") && c.ancestors().any(|a| a.has_tag_name("ins")))
        && (start, end) != (2, 11)
    {
        return Ok(None);
    }
    let mut lengths = vec![];
    let mut positions = vec![];
    visit(doc.root_element(), &mut lengths, &mut positions);
    ensure!(
        start <= end && end <= positions.len(),
        "invalid Word selection {start}..{end}"
    );
    let &(p, a) = positions.get(start).context("missing selection start")?;
    let &(q, b) = positions
        .get(end)
        .or_else(|| positions.last())
        .context("missing selection end")?;
    let mut out = vec![];
    for i in p..=q {
        let left = if i == p { a } else { 0 };
        let right = if i == q {
            b
        } else {
            *lengths.get(i).context("missing paragraph")?
        };
        out.push([i, left, right]);
    }
    Ok(Some(json!(out)))
}

#[derive(Default)]
struct Jobs {
    inputs: HashMap<String, Input>,
    lists: serde_json::Map<String, Value>,
    jobs: Vec<Value>,
    seen: HashSet<String>,
}
impl Jobs {
    fn push(
        &mut self,
        r: &Value,
        case: &str,
        tag: String,
        mut job: Value,
        after: &Value,
    ) -> Result<()> {
        let action = r["act"].as_str().context("missing revision action")?;
        ensure!(
            matches!(action, "accept" | "reject"),
            "unexpected revision action {action}"
        );
        ensure!(self.inputs.contains_key(case), "unknown case {case}");
        let name = format!("{case}_{tag}_{action}");
        if self.seen.insert(name.clone()) {
            job["name"] = json!(name);
            job["case"] = json!(case);
            job["accept"] = json!(r["act"] == "accept");
            for key in ["post", "text"] {
                job[key] = r[key].clone();
            }
            job["after"] = after.clone();
            self.jobs.push(job);
        }
        Ok(())
    }
    fn record(&mut self, source: &str, r: &Value) -> Result<()> {
        let id = r["id"].as_str().unwrap_or_default();
        let case = r["case"].as_str().unwrap_or_default();
        let kind = r["kind"].as_str().context("missing measurement kind")?;
        match (source, kind) {
            ("model", "input") if id.starts_with('T') && id != "T15" => {
                self.inputs.entry(id.to_owned()).or_default().body =
                    r["parts"]["body"].as_str().context("missing body")?.into();
            }
            (_, "case") => {
                self.lists.insert(id.into(), r["revs"].clone());
                if source == "one" {
                    self.inputs.entry(id.to_owned()).or_default().body =
                        r["input"].as_str().context("missing input")?.into();
                }
            }
            ("one", "item") => self.push(
                r,
                case,
                format!("item{}", r["k"]),
                json!({"k":r["k"]}),
                &r["after"],
            )?,
            ("one", "ribbon")
                if !r["act"]
                    .as_str()
                    .context("missing action")?
                    .ends_with("_next") =>
            {
                let [s, e]: [usize; 2] = serde_json::from_value(r["sel"].clone())?;
                let input = self.inputs.get(case).context("unknown ribbon case")?;
                if let Some(ranges) = ranges(&input.body, s, e)? {
                    self.push(
                        r,
                        case,
                        format!("sel{s}-{e}"),
                        json!({"ranges":ranges,"markup_positions":true}),
                        &r["after"],
                    )?;
                }
            }
            ("model", "track")
                if r["method"] == "item"
                    && r["set"].as_array().is_some_and(|v| v.len() == 1)
                    && r["op"].as_str().is_some_and(|op| op.contains("caret")) =>
            {
                if let Some(k) = r["pre"]
                    .as_array()
                    .context("missing list")?
                    .iter()
                    .position(|c| *c == r["set"][0])
                {
                    self.push(
                        r,
                        case,
                        format!("item{k}"),
                        json!({"k":k}),
                        &r["after"]["body"],
                    )?;
                }
            }
            ("fix", "story_enum") => {
                self.lists.insert(
                    r["input"].as_str().context("missing story")?.into(),
                    r["revs"].clone(),
                );
            }
            ("fix", "story") => self.push(
                r,
                r["input"].as_str().context("missing story")?,
                format!("story{}", r["story"][0]),
                json!({"story":r["story"][0],"k":r["k"]}),
                &r["after"],
            )?,
            _ => {}
        }
        Ok(())
    }
}
fn load() -> Result<Jobs> {
    let mut jobs = Jobs {
        inputs: inputs()?,
        ..Jobs::default()
    };
    jobs.inputs.remove("nav");
    // Ribbon selections can refer to bodies from the earlier measurement set.
    let mut pending = vec![];
    for (source, raw) in [
        (
            "one",
            include_str!("../../../../docs/office/word-review-one.jsonl"),
        ),
        (
            "model",
            include_str!("../../../../docs/office/word-review-model.jsonl"),
        ),
        (
            "fix",
            include_str!("../../../../docs/office/word-review-fix.jsonl"),
        ),
    ] {
        for line in raw.lines() {
            let row: Value = serde_json::from_str(line)?;
            if row["kind"] == "input" || row["kind"] == "case" {
                jobs.record(source, &row)?;
            } else if matches!(
                row["kind"].as_str(),
                Some("story_enum" | "story" | "ribbon" | "item" | "track")
            ) {
                pending.push((source, row));
            }
        }
    }
    for (source, row) in pending {
        jobs.record(source, &row)?;
    }
    ensure!(
        jobs.inputs.len() == 58 && jobs.lists.len() == 58 && jobs.jobs.len() == 204,
        "incomplete review matrix"
    );
    Ok(jobs)
}
pub fn write(dir: &Path) -> Result<()> {
    let jobs = load()?;
    fs::create_dir_all(dir.join("in"))?;
    fs::create_dir_all(dir.join("out"))?;
    for (id, input) in jobs.inputs {
        input.write(&dir.join("in").join(format!("{id}.docx")), true)?;
    }
    fs::write(
        dir.join("jobs.json"),
        serde_json::to_vec(&json!({"jobs":jobs.jobs,"lists":jobs.lists}))?,
    )?;
    println!("{} jobs, {} cases", jobs.jobs.len(), jobs.lists.len());
    Ok(())
}

#[test]
fn all_markup_positions_match_the_original_matrix() -> Result<()> {
    use sha2::{Digest, Sha256};
    let jobs = load()?;
    let mut all = json!({"jobs":jobs.jobs,"lists":jobs.lists});
    all.sort_all_objects();
    assert_eq!(
        format!("{:x}", Sha256::digest(serde_json::to_vec(&all)?)),
        "b662d646a0e0e1720d6e922bf159e4c9298fba0150d6fa1aa59c86a4f4bfac0c"
    );
    assert!(ranges("<w:p/>", 3, 2).is_err());
    Ok(())
}
