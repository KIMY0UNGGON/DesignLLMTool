//! Catalogue selection, PDF measurement and transactional fixture updates.
use super::inputs;
use anyhow::{ensure, Context, Result};
use serde_json::Value;
#[cfg(any(windows, test))]
use std::collections::BTreeMap;
#[cfg(any(windows, test))]
use std::fs;
use std::{
    io::{BufWriter, Write},
    path::Path,
};

const FLOATING: &str =
    include_str!("../../../../crates/formats/hwpx/tests/oracle/floating-cases.jsonl");
const BORDERS: &str =
    include_str!("../../../../crates/formats/hwpx/tests/oracle/paragraph-borders.jsonl");

fn catalogue(text: &str) -> Result<Vec<Value>> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| Ok(serde_json::from_str(l)?))
        .collect()
}

fn write_rows(path: &Path, rows: &[Value]) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    write_jsonl(&mut file, rows)?;
    file.persist(path)?;
    Ok(())
}

fn write_jsonl(file: impl Write, rows: &[Value]) -> Result<()> {
    let mut file = BufWriter::new(file);
    for row in rows {
        serde_json::to_writer(&mut file, row)?;
        writeln!(file)?;
    }
    file.flush()?;
    Ok(())
}

pub(super) fn specs(path: &Path) -> Result<()> {
    let rows = catalogue(FLOATING)?;
    ensure!(rows.len() == 331, "incomplete floating case catalogue");
    write_rows(path, &rows)
}

// The first part has separate table (A) and picture (P) series.
fn belongs_to(id: &str, part: &str) -> bool {
    id.starts_with(part) || (part == "A" && id.starts_with('P'))
}

pub(super) fn build(work: &Path, part: Option<&str>, names: &[String]) -> Result<Vec<Value>> {
    let mut cases = if let Some(part) = part {
        ensure!(
            part.len() == 1 && "ABCDEFGHIJK".contains(part),
            "expected one part A through K"
        );
        catalogue(FLOATING)?
            .into_iter()
            .filter(|r| r["id"].as_str().is_some_and(|id| belongs_to(id, part)))
            .collect()
    } else {
        let all = catalogue(BORDERS)?;
        if names.is_empty() {
            all
        } else {
            names
                .iter()
                .map(|name| {
                    all.iter()
                        .find(|r| r["case"] == *name)
                        .cloned()
                        .with_context(|| format!("unknown case: {name}"))
                })
                .collect::<Result<Vec<_>>>()?
        }
    };
    ensure!(!cases.is_empty(), "no matching cases");
    for case in &mut cases {
        case.as_object_mut()
            .context("invalid case")?
            .remove("pages");
        if let Some(id) = case.as_object_mut().unwrap().remove("id") {
            case["case"] = id;
        }
        let name = case["case"].as_str().context("missing case name")?;
        inputs::build(case, &work.join(format!("{name}.hwpx")), part.is_none())
            .with_context(|| format!("building {name}"))?;
    }
    Ok(cases)
}

#[cfg(any(windows, test))]
#[derive(serde::Deserialize)]
struct Metadata {
    case: String,
    part: String,
    desc: String,
    #[cfg(test)]
    objects: Value,
}

#[cfg(any(windows, test))]
fn descriptions() -> Result<BTreeMap<String, Metadata>> {
    // Only read input descriptions. Every page must come from a fresh PDF.
    let mut out = BTreeMap::new();
    for text in [
        include_str!("../../../../docs/office/hangul-floating-objects.jsonl"),
        include_str!("../../../../crates/formats/hwpx/tests/oracle/floating-objects-more.jsonl"),
    ] {
        for line in text.lines() {
            let meta: Metadata = serde_json::from_str(line)?;
            ensure!(
                belongs_to(&meta.case, &meta.part),
                "wrong part for {}",
                meta.case
            );
            ensure!(
                out.insert(meta.case.clone(), meta).is_none(),
                "duplicate object measurement case"
            );
        }
    }
    Ok(out)
}

#[cfg(windows)]
pub(super) fn measure(work: &Path, part: Option<&str>, names: &[String], out: &Path) -> Result<()> {
    use super::automation::{open, run, save};
    let mut cases = build(work, part, names)?;
    let mut previous = if out.try_exists()? {
        catalogue(&fs::read_to_string(out)?)?
    } else {
        Vec::new()
    };
    let mut metadata = if part.is_some() {
        descriptions()?
    } else {
        BTreeMap::new()
    };
    // Long PDF runs can exhaust a Hangul session. Close each batch independently.
    for batch in cases.chunks_mut(24) {
        run(if part.is_some() { 600 } else { 60 }, |h| {
            for case in batch {
                let name = case["case"].as_str().context("missing case name")?;
                let pdf = work.join(format!("{name}.pdf"));
                if pdf.try_exists()? {
                    fs::remove_file(&pdf)?;
                }
                open(h, &work.join(format!("{name}.hwpx")))?;
                save(h, &pdf, "PDF")?;
                if let Some(part) = part {
                    let desc = metadata
                        .remove(name)
                        .context("missing object metadata")?
                        .desc;
                    let objects = super::object_spec::objects(case)?;
                    *case =
                        serde_json::json!({"part":part,"case":name,"desc":desc,"objects":objects});
                }
            }
            Ok(())
        })?;
    }
    for case in &mut cases {
        let name = case["case"].as_str().context("missing name")?;
        let pdf = work.join(format!("{name}.pdf"));
        case["pages"] = crate::pdf::hangul(&pdf, part.is_none())
            .with_context(|| format!("reading {}", pdf.display()))?;
    }
    let count = cases.len();
    if let Some(part) = part {
        previous.retain(|r| r["part"] != part);
        previous.extend(cases);
    } else {
        let mut rows = BTreeMap::new();
        for row in previous.into_iter().chain(cases) {
            rows.insert(
                row["case"]
                    .as_str()
                    .context("invalid output row")?
                    .to_owned(),
                row,
            );
        }
        previous = catalogue(BORDERS)?
            .iter()
            .filter_map(|case| rows.remove(case["case"].as_str()?))
            .collect();
        ensure!(rows.is_empty(), "output contains unknown cases");
    }
    write_rows(out, &previous)?;
    println!("measured {count} cases");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opc::part;

    #[test]
    fn catalogue_writes_are_batched_and_flush_errors_propagate() -> Result<()> {
        #[derive(Default)]
        struct Counter(usize);
        impl Write for Counter {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0 += 1;
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Err(std::io::Error::other("flush failed"))
            }
        }
        let rows = catalogue(FLOATING)?;
        let mut sink = Counter::default();
        let result = write_jsonl(&mut sink, &rows);
        eprintln!("{} rows, {} writes", rows.len(), sink.0);
        assert!(sink.0 < rows.len(), "{} writes", sink.0);
        assert_eq!(result.unwrap_err().to_string(), "flush failed");
        Ok(())
    }

    #[test]
    fn floating_catalogue_round_trips_without_expected_pages() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("specs.jsonl");
        specs(&path)?;
        let actual = fs::read_to_string(path)?;
        assert_eq!(actual, FLOATING.replace("\r\n", "\n"));
        let mut metadata = descriptions()?;
        for case in catalogue(&actual)? {
            let id = case["id"].as_str().unwrap();
            assert!(case.get("pages").is_none());
            let Metadata {
                desc: description,
                objects,
                ..
            } = metadata.remove(id).unwrap();
            assert!(!description.is_empty());
            assert_eq!(
                objects,
                serde_json::json!(super::super::object_spec::objects(&case)?),
                "{id}"
            );
        }
        assert!(metadata.is_empty());
        Ok(())
    }

    #[test]
    fn generates_cell_frame_and_rejects_unknown_selection_before_writing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let work = dir.path();
        assert!(build(work, Some("Z"), &[]).is_err());
        assert!(build(work, None, &["box".into(), "unknown".into()]).is_err());
        assert_eq!(fs::read_dir(work)?.count(), 0);
        let rows = build(work, None, &["cell_last".into()])?;
        assert_eq!(rows.len(), 1);
        assert!(rows[0].get("pages").is_none());
        let xml = part(&work.join("cell_last.hwpx"), "Contents/section0.xml")?;
        let doc = roxmltree::Document::parse(&xml)?;
        let cell = doc.descendants().find(|e| e.has_tag_name("tc")).unwrap();
        assert_eq!(cell.attribute("borderFillIDRef"), Some("1"));
        assert_eq!(
            cell.descendants().filter(|e| e.has_tag_name("p")).count(),
            2
        );
        Ok(())
    }
}
