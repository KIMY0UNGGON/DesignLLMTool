//! Compare the revision list, remaining changes, text and re-saved Word parts.
//! The direct comparison intentionally reports differences between save stages.
use super::{canonical::canon, geometry_controls, Evidence, FIELD_CONTROLS};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::{path::Path, sync::LazyLock};

static ENDNOTES: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../../../../docs/office/word-review-endnotes.json"
    ))
    .expect("invalid Word endnote measurements")
});

fn plain(text: &str) -> String {
    text.replace("\r\u{7}", "\n")
        .replace(['\r', '\t', '\u{7}'], "\n")
        .trim_matches('\n')
        .to_owned()
}

fn signature(story: u64, kind: u64, author: &str, text: &str) -> (u64, u64, String, String) {
    // Cell and section revisions can extend into adjacent cells in Word.
    let text = if matches!(kind, 12 | 16 | 17) {
        String::new()
    } else {
        plain(text)
    };
    (story, kind, author.to_owned(), text)
}
fn compare_list(id: &str, want: &Value, got: &Value) -> Result<bool> {
    let stories = id == "S01";
    let mut word = Vec::new();
    let mut product = Vec::new();
    for record in want.as_array().context("invalid Word list")? {
        let (story, i) = if stories {
            (record[0].as_u64().context("invalid story")?, 2usize)
        } else {
            (0, 0)
        };
        word.push(signature(
            story,
            record[i].as_u64().context("missing Word kind")?,
            record[i + 1].as_str().context("missing author")?,
            record[i + 2].as_str().context("missing revision text")?,
        ));
    }
    for record in got
        .as_array()
        .with_context(|| format!("missing product list {id}"))?
    {
        let story = match record["story"].as_str() {
            Some("body") => 0,
            _ if !stories => continue,
            Some("footnote") => 2,
            Some("endnote") => 3,
            Some("text_box") => 5,
            Some("header") => 7,
            _ => return Ok(false),
        };
        let kind = match record["kind"].as_str() {
            Some("insertion") => 1,
            Some("deletion") => 2,
            Some("format") => 3,
            Some("paragraph_format") => 10,
            Some("table_format") => 11,
            Some("section_format") => 12,
            Some("moved_from") => 14,
            Some("moved_to") => 15,
            Some("cell_insertion") => 16,
            Some("cell_deletion") => 17,
            _ => return Ok(false),
        };
        product.push(signature(
            story,
            kind,
            record["author"].as_str().context("missing author")?,
            record["text"].as_str().unwrap_or_default(),
        ));
    }
    if stories {
        word.sort();
        product.sort();
    }
    Ok(word == product)
}

fn remaining(post: &Value) -> Result<Value> {
    let mut rows = post.clone();
    for row in rows.as_array_mut().context("missing remaining revisions")? {
        let text = row
            .as_array_mut()
            .and_then(|r| r.last_mut())
            .context("missing revision text")?;
        *text = Value::String(plain(text.as_str().context("invalid revision text")?));
    }
    Ok(rows)
}
pub(crate) fn same_body(job: &Value, actual: &Value) -> Result<bool> {
    // Original S01 captures omit the endnotes part for both accept and reject.
    if job["case"] == "S01" {
        let name = job["name"].as_str().context("missing story job name")?;
        let want = ENDNOTES[name].as_str().context("missing endnote control")?;
        let Some(got) = actual["after"]["word/endnotes.xml"].as_str() else {
            return Ok(false);
        };
        if canon(want)? != canon(got)? {
            return Ok(false);
        }
    }
    let after = &job["after"];
    if let Some(xml) = after.as_str() {
        return Ok(canon(xml)?
            == canon(
                actual["after"]["body"]
                    .as_str()
                    .context("missing resaved body")?,
            )?);
    }
    for (part, want) in after.as_object().context("missing Word parts")? {
        if part != "body"
            && ![
                "word/header",
                "word/footer",
                "word/footnotes",
                "word/endnotes",
            ]
            .iter()
            .any(|p| part.starts_with(p))
        {
            continue;
        }
        let Some(got) = actual["after"][part].as_str() else {
            return Ok(false);
        };
        if canon(want.as_str().context("invalid story part")?)? != canon(got)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn check_content(job: &Value, actual: &Value) -> Result<()> {
    ensure!(
        remaining(&job["post"])? == remaining(&actual["post"])?,
        "remaining revisions differ"
    );
    ensure!(
        job["text"].is_null() || job["text"] == actual["text"],
        "reopened text differs"
    );
    Ok(())
}

pub fn check(dir: &Path) -> Result<()> {
    let data = Evidence::read(dir)?;
    let lists = data.lists.as_object().context("missing lists")?;
    ensure!(
        lists.len() == 58 && data.jobs.len() == 204,
        "incomplete review matrix"
    );
    let mut matched = 0;
    for (id, want) in lists {
        if compare_list(id, want, &data.product_lists[id])? {
            matched += 1;
        } else {
            println!("{id}: revision list differs");
        }
    }
    println!("lists: {matched} of {}", lists.len());
    let mut differences = vec![];
    let mut refused = 0;
    let mut errors = 0;
    for (name, job) in &data.jobs {
        if data.errors.get(name).is_some() {
            refused += 1;
            println!("{name}: refused");
            continue;
        }
        let actual = data
            .opened
            .get(name)
            .with_context(|| format!("missing reopen {name}"))?;
        if actual["kind"] == "error" {
            errors += 1;
            println!("{name}: {}", actual["error"]);
            continue;
        }
        check_content(job, actual).with_context(|| name.clone())?;
        if !same_body(job, actual).with_context(|| name.clone())? {
            differences.push(name);
        }
    }
    differences.sort();
    let same = data.jobs.len() - differences.len() - refused - errors;
    println!(
        "same={same} differs={} refused={refused} error={errors}",
        differences.len()
    );
    let controls = geometry_controls()?;
    let mut unexpected = 0;
    for name in differences {
        let stage = if let Some(control) = controls.get(name) {
            let (job, actual) = data.get(name)?;
            super::check_resave(job, actual, control).with_context(|| name.clone())?;
            "review_geometry"
        } else if FIELD_CONTROLS.contains(&name.as_str()) {
            "--check-fields"
        } else {
            unexpected += 1;
            "unexpected difference"
        };
        println!("{name}: direct comparison differs ({stage})");
    }
    ensure!(
        unexpected == 0,
        "{unexpected} unclassified body differences"
    );
    ensure!(
        matched == lists.len() && errors == 0 && refused == 0,
        "incomplete revision comparison"
    );
    Ok(())
}

#[test]
fn story_edits_require_the_correct_endnote_text() -> Result<()> {
    use serde_json::json;
    let job = |name: &str| json!({"case":"S01", "name":name, "after":{}});
    let saved = |name: &str| json!({"after":{"word/endnotes.xml":ENDNOTES[name]}});
    let accepted = "S01_story3_accept";
    let rejected = "S01_story3_reject";
    for name in [accepted, rejected, "S01_story2_accept"] {
        assert!(same_body(&job(name), &saved(name))?);
        assert!(!same_body(&job(name), &saved("missing"))?);
        let wrong = if name == accepted { rejected } else { accepted };
        assert!(!same_body(&job(name), &saved(wrong))?);
    }
    Ok(())
}

#[test]
fn stage_controls_never_excuse_lost_text_or_revisions() -> Result<()> {
    let job = serde_json::json!({"text":"unchanged", "post":[[1,"author","line\r"]]});
    let mut actual = job.clone();
    actual["post"][0][2] = "line".into();
    check_content(&job, &actual)?;
    actual["text"] = "changed".into();
    assert!(check_content(&job, &actual).is_err());
    actual["text"] = job["text"].clone();
    actual["post"][0][1] = "someone else".into();
    assert!(check_content(&job, &actual).is_err());
    Ok(())
}

#[test]
fn normalize_only_word_boundary_markers() {
    assert_eq!(plain(" A\r\u{7}B\r"), " A\nB");
    assert_ne!(signature(0, 1, "A", "abc"), signature(0, 1, "A", "abcd"));
    assert_ne!(signature(0, 12, "A", "abc"), signature(0, 12, "B", "abc"));
}
