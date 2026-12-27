//! Open product outputs in Word, keeping one independently re-saved XML record
//! per job. Flush each observation so an interrupted run retains completed rows.
use super::automation::{all_markup, open, save};
use crate::{
    args,
    com::{Com, V},
    session::{App, Session},
};
use anyhow::{bail, ensure, Context, Result};
use regex::Regex;
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs::File,
    io::{BufReader, BufWriter, Read, Write},
    path::Path,
    sync::LazyLock,
};
use zip::ZipArchive;

fn compact(xml: &str) -> String {
    static VOLATILE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"<\?xml[^>]*\?>|\s+(?:xmlns:\w+|w:rsid\w*)="[^"]*""#).unwrap()
    });
    VOLATILE.replace_all(xml, "").into_owned()
}

fn parts(path: &Path) -> Result<Value> {
    static WATCHED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(word/(comments|commentsExtended|commentsIds|commentsExtensible|people|footnotes|endnotes|header\d*|footer\d*)\.xml|word/_rels/document\.xml\.rels|\[Content_Types\]\.xml)$").unwrap()
    });
    let mut package = ZipArchive::new(BufReader::new(File::open(path)?))?;
    let mut result = json!({"body":null});
    for i in 0..package.len() {
        let mut part = package.by_index(i)?;
        let name = part.name()?.into_owned();
        let main = name == "word/document.xml";
        if !main && !WATCHED.is_match(&name) {
            continue;
        }
        let mut xml = String::new();
        part.read_to_string(&mut xml)?;
        if main {
            let body = xml
                .split_once("<w:body>")
                .and_then(|(_, s)| s.rsplit_once("</w:body>"))
                .context("missing Word body")?
                .0;
            result["body"] = Value::String(compact(body));
        } else {
            result[name] = Value::String(compact(&xml));
        }
    }
    ensure!(result["body"].is_string(), "missing word/document.xml");
    Ok(result)
}

fn text(value: V) -> Result<String> {
    if value.is_empty() {
        Ok("None".into())
    } else {
        value.string()
    }
}

fn collect(range: &Com, story: Option<(i32, i32)>, rows: &mut Vec<Value>) -> Result<()> {
    let changes = range.obj("Revisions")?;
    for i in 1..=changes.get("Count")?.i32()? {
        let r = changes.at("Item", args![i])?.object()?;
        let kind = r.get("Type")?.i32()?;
        let author = text(r.get("Author")?)?;
        let content = text(r.obj("Range")?.get("Text")?)?;
        rows.push(match story {
            Some((id, index)) => json!([id, index, kind, author, content]),
            None => json!([kind, author, content]),
        });
    }
    Ok(())
}

pub(super) fn revisions(doc: &Com, stories: bool) -> Result<Vec<Value>> {
    let mut rows = vec![];
    if stories {
        let ranges = doc.obj("StoryRanges")?;
        for kind in 1..=11 {
            // Word raises an exception for story types absent from this document.
            let Ok(mut current) = ranges.at("Item", args![kind]) else {
                continue;
            };
            let mut index = 0;
            while !current.is_empty() {
                let range = current.object()?;
                collect(&range, Some((kind, index)), &mut rows)?;
                current = range.get("NextStoryRange")?;
                index += 1;
            }
        }
    } else {
        collect(doc, None, &mut rows)?;
    }
    Ok(rows)
}

fn opened(word: &Com, source: &Path, resaved: &Path, stories: bool) -> Result<Value> {
    let doc = open(word, source)?;
    all_markup(&doc)?;
    let post = revisions(&doc, stories)?;
    let content = text(doc.obj("Content")?.get("Text")?)?;
    save(&doc, resaved)?;
    drop(doc);
    Ok(json!({"post":post,"text":content,"after":parts(resaved)?}))
}

fn selected<'a>(
    jobs: &'a [Value],
    errors: &Value,
    args: &[String],
) -> Result<Vec<(&'a str, bool)>> {
    let mut names = match args {
        [] => HashSet::new(),
        [flag, names] if flag == "--only" => names.split(',').collect(),
        _ => bail!("expected --open [--only NAME,...]"),
    };
    let filtered = !names.is_empty();
    let mut out = Vec::new();
    for job in jobs {
        let name = job["name"].as_str().context("missing job name")?;
        ensure!(
            !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
            "invalid job name {name:?}"
        );
        if (!filtered || names.remove(name)) && errors.get(name).is_none() {
            out.push((name, job.get("story").is_some()));
        }
    }
    ensure!(names.is_empty(), "unknown jobs: {names:?}");
    Ok(out)
}

pub fn run(word: &Com, dir: &Path, args: &[String]) -> Result<()> {
    let data: Value = serde_json::from_reader(BufReader::new(File::open(dir.join("jobs.json"))?))?;
    let results: Value =
        serde_json::from_reader(BufReader::new(File::open(dir.join("results.json"))?))?;
    ensure!(results["errors"].is_object(), "missing product errors");
    let jobs = selected(
        data["jobs"].as_array().context("missing jobs")?,
        &results["errors"],
        args,
    )?;
    let scratch = tempfile::tempdir()?;
    let mut log = BufWriter::new(File::create(dir.join("opened.jsonl"))?);
    let mut replacement = None;
    let mut failures = 0;
    for &(name, stories) in &jobs {
        let file = format!("{name}.docx");
        let current = replacement.as_deref().unwrap_or(word);
        let mut row = match opened(
            current,
            &dir.join("out").join(&file),
            &scratch.path().join(&file),
            stories,
        ) {
            Ok(row) => row,
            Err(err) => {
                failures += 1;
                let alive = current
                    .obj("Documents")
                    .and_then(|docs| docs.get("Count")?.i32())
                    .is_ok_and(|n| n >= 0);
                if !alive {
                    replacement = Some(Session::start(App::Word, 600)?);
                }
                let error = format!("{err:#}").chars().take(200).collect::<String>();
                json!({"kind":"error","fn":"opened","args":[name,stories],"error":error,"restarted":!alive})
            }
        };
        row["name"] = json!(name);
        serde_json::to_writer(&mut log, &row)?;
        writeln!(log)?;
        log.flush()?;
    }
    println!("{} files opened, {failures} failed", jobs.len() - failures);
    ensure!(failures == 0, "see opened.jsonl for document errors");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires Microsoft Word"]
    fn measure_story_endnotes() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let path = scratch.path().join("S01.docx");
        crate::word::input::inputs()?["S01"].write(&path, true)?;
        Session::run(App::Word, 90, |word| {
            println!(
                "Word {} build {} LCID {} PID {}",
                word.get("Version")?.string()?,
                word.get("Build")?.string()?,
                word.obj("LanguageSettings")?
                    .at("LanguageID", args![2])?
                    .i32()?,
                word.pid
            );
            for story in [2, 3, 5, 7] {
                for action in ["Accept", "Reject"] {
                    let saved = scratch.path().join(format!("{story}_{action}.docx"));
                    let doc = open(word, &path)?;
                    doc.call("Activate", &[])?;
                    doc.obj("StoryRanges")?
                        .at("Item", args![story])?
                        .object()?
                        .call("Select", &[])?;
                    doc.obj("ActiveWindow")?
                        .obj("Selection")?
                        .obj("Range")?
                        .obj("Revisions")?
                        .at("Item", args![1])?
                        .object()?
                        .call(action, &[])?;
                    save(&doc, &saved)?;
                    drop(doc);
                    let name = format!("S01_story{story}_{}", action.to_lowercase());
                    let job = json!({"case":"S01","name":name,"after":{}});
                    let reopened = json!({"after":parts(&saved)?});
                    ensure!(
                        crate::word::review::compare::same_body(&job, &reopened)?,
                        "{name} endnotes differ"
                    );
                }
            }
            Ok(())
        })
    }
    #[test]
    fn filter_preserves_job_order_and_omits_refusals() -> Result<()> {
        let jobs = [
            json!({"name":"A"}),
            json!({"name":"B"}),
            json!({"name":"C","story":3}),
        ];
        let errors = json!({"B":"refused"});
        let names = ["--only".into(), "C,B,A".into()];
        assert_eq!(
            selected(&jobs, &errors, &names)?,
            [("A", false), ("C", true)]
        );
        assert!(selected(&jobs, &errors, &["--only".into(), "D".into()]).is_err());
        assert!(selected(&[json!({"name":"../bad"})], &errors, &[]).is_err());
        Ok(())
    }

    #[test]
    fn compact_preserves_text_dates_and_default_namespaces() {
        let xml = r#"<?xml version="1.0"?><w:p xmlns="base" xmlns:w="doc" w:rsidR="012" w:date="date"><w:t> A </w:t></w:p>"#;
        assert_eq!(
            compact(xml),
            r#"<w:p xmlns="base" w:date="date"><w:t> A </w:t></w:p>"#
        );
    }
}
