use super::{body, canonical::canon, Evidence};
use crate::{
    args,
    com::Com,
    word::automation::{all_markup, open, save},
};
use anyhow::{ensure, Context, Result};

use serde_json::json;
use std::path::Path;

pub fn check(word: &Com, dir: &Path) -> Result<()> {
    let data = Evidence::read(dir)?;
    let scratch = tempfile::tempdir()?;
    for name in super::FIELD_CONTROLS {
        let (job, actual) = data.get(name)?;
        let case = job["case"].as_str().context("missing case")?;
        ensure!(name.starts_with(&format!("{case}_")), "incorrect case");
        let path = scratch.path().join(format!("{name}.docx"));
        {
            let doc = open(word, &dir.join("in").join(format!("{case}.docx")))?;
            all_markup(&doc)?;
            let k = i32::try_from(job["k"].as_u64().context("missing revision")?)?;
            let rev = doc.obj("Revisions")?.at("Item", args![k + 1])?.object()?;
            rev.obj("Range")?.call("Select", &[])?;
            rev.call(
                if job["accept"].as_bool().context("missing action")? {
                    "Accept"
                } else {
                    "Reject"
                },
                &[],
            )?;
            save(&doc, &path)?;
        }
        let expected = canon(job["after"].as_str().context("missing Word body")?)?;
        ensure!(
            canon(&body(&path)?)? == expected,
            "{name}: independent Word save differs"
        );
        let first = canon(&body(&dir.join("out").join(format!("{name}.docx")))?)?;
        ensure!(
            expected.len() == 2
                && expected[0][0] == "p"
                && expected[1][0] == "sectPr"
                && first == expected[..1],
            "{name}: product save differs"
        );
        let resaved = scratch.path().join("resaved.docx");
        {
            let doc = open(word, &path)?;
            all_markup(&doc)?;
            let post = crate::word::reopen::revisions(&doc, false)?;
            ensure!(
                actual["post"] == json!(post)
                    && actual["text"] == doc.obj("Content")?.get("Text")?.string()?,
                "{name}: Word revisions or text differ"
            );
            save(&doc, &resaved)?;
        }
        ensure!(
            canon(actual["after"]["body"].as_str().context("missing resave")?)?
                == canon(&body(&resaved)?)?,
            "{name}: resaved bodies differ"
        );
        println!("{name} first save, remaining revisions, text and resaved body OK");
    }
    Ok(())
}
