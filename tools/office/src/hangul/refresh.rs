//! Only refresh the product_read evidence, after both the hashes and the independent
//! Hangul reopen agree. Leave the fixture untouched on any failure.
use super::automation::{action, controls, item, native_session, open, save};
use crate::{args, com::Com};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufReader, Read, Write},
    path::Path,
};

#[path = "../../../../crates/formats/hwpx/tests/oracle/observation.rs"]
mod observation;

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn observe(path: &Path) -> Result<Value> {
    let mut zip = zip::ZipArchive::new(BufReader::new(fs::File::open(path)?))?;
    let mut header = String::new();
    zip.by_name("Contents/header.xml")?
        .read_to_string(&mut header)?;
    let mut sections = BTreeMap::new();
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        let name = entry.name()?;
        if let Some(number) = name
            .strip_prefix("Contents/section")
            .and_then(|s| s.strip_suffix(".xml"))
        {
            let number = number.parse::<usize>()?;
            let mut xml = String::new();
            entry.read_to_string(&mut xml)?;
            ensure!(
                sections.insert(number, xml).is_none(),
                "duplicate section {number}"
            );
        }
    }
    ensure!(!sections.is_empty(), "no sections in {}", path.display());
    Ok(observation::observe_sections(
        &header,
        sections.values().map(String::as_str),
    )?)
}

fn table_read(obs: &Value) -> Result<(Value, Value)> {
    let mut paras = Vec::new();
    let mut tables = Vec::new();
    for block in obs["blocks"].as_array().context("missing blocks")? {
        paras.push(block["t"].clone());
        if let Some(items) = block["tbl"].as_array() {
            for table in items {
                let mut table = table.clone();
                for cell in table["cells"].as_array_mut().context("missing cells")? {
                    let paragraphs = cell[4].as_array().context("missing cell contents")?;
                    cell[4] = json!(paragraphs
                        .iter()
                        .map(|p| p[0].as_str().context("missing paragraph text"))
                        .collect::<Result<Vec<_>>>()?
                        .join("\n"));
                }
                tables.push(table);
            }
        }
    }
    Ok((json!(paras), json!(tables)))
}

fn position(h: &Com) -> Result<(i32, i32)> {
    let set = h.call("GetPosBySet", &[])?.object()?;
    Ok((item(&set, "List")?, item(&set, "Para")?))
}

fn layout(h: &Com, count: i32) -> Result<(Value, Value)> {
    let mut pages = Vec::new();
    for i in 0..count {
        h.call("SetPos", args![0, i, 0])?;
        ensure!(position(h)? == (0, i), "cannot reach paragraph {i}");
        let start = h.printed_page()?;
        action(h, "MoveParaEnd")?;
        pages.push([start, h.printed_page()?]);
    }
    h.call("SetPos", args![0, count, 0])?;
    ensure!(position(h)? != (0, count), "more than {count} paragraphs");
    let mut objects = Vec::new();
    for (_, object) in controls(h)?.into_iter().filter(|(id, _)| id == "gso") {
        let anchor = object.call("GetAnchorPos", args![0])?.object()?;
        if item(&anchor, "List")? == 0 {
            ensure!(
                h.call("SetPosBySet", args![&anchor])?.bool()?,
                "object anchor unavailable"
            );
            objects.push([item(&anchor, "Para")?, h.printed_page()?]);
        }
    }
    Ok((json!(pages), json!(objects)))
}

fn read_product(work: &Path, case: &Value, product: &Value, second: bool) -> Result<Value> {
    let path = Path::new(
        product["output_file"]
            .as_str()
            .context("no product output")?,
    );
    ensure!(
        case["input_sha"].is_string() && case["input_sha"] == product["input_sha"],
        "input SHA mismatch"
    );
    let sha = hash(&fs::read(path)?);
    ensure!(product["output_sha"] == sha, "output SHA mismatch");
    let mut read = json!({"sha":sha});
    let expected = &case["hangul"];
    let saved = work.join("resaved.hwpx");
    native_session(|h| {
        open(h, path)?;
        let pages = h.get("PageCount")?.i32()?;
        save(h, &saved, "HWPX")?;
        let observed = observe(&saved)?;
        ensure!(
            hash(&fs::read(path)?) == sha,
            "source changed during measurement"
        );
        if second {
            let original = observe(path)?;
            ensure!(
                original == expected["obs"],
                "product observation differs from Hangul"
            );
            ensure!(observed == original, "observation changed after resave");
            read["obs_sha"] = json!(hash(observation::canonical(&original).as_bytes()));
            read["obs"] = json!("same");
            if matches!(case["family"].as_str(), Some("para" | "object" | "insert")) {
                open(h, path)?;
                let count = original["blocks"]
                    .as_array()
                    .context("missing blocks")?
                    .len();
                let (ranges, anchors) = layout(h, count.try_into()?)?;
                ensure!(
                    ranges == expected["pages"] && anchors == expected["objects"],
                    "layout differs: pages {ranges}, objects {anchors}"
                );
                read["pages"] = ranges;
                read["objects"] = anchors;
            }
        } else {
            let (paras, tables) = table_read(&observed)?;
            ensure!(
                tables == json!([expected["table"]]) && paras == expected["paras"],
                "table or paragraph mismatch"
            );
            read["paras"] = paras;
            read["tables"] = tables;
        }
        open(h, &saved)?;
        ensure!(
            h.get("PageCount")?.i32()? == pages,
            "page count changed on reopen"
        );
        Ok(read)
    })
}

pub(super) fn update(work: &Path, fixture: &Path, prefixes: &[String]) -> Result<()> {
    let mut outputs = BTreeMap::new();
    for entry in fs::read_dir(work)? {
        let path = entry?.path();
        if !path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("product-") && n.ends_with(".jsonl"))
        {
            continue;
        }
        for line in fs::read_to_string(path)?
            .lines()
            .filter(|l| !l.trim().is_empty())
        {
            let product: Value = serde_json::from_str(line)?;
            let id = product["id"]
                .as_str()
                .context("missing product id")?
                .to_owned();
            ensure!(
                outputs.insert(id.clone(), product).is_none(),
                "duplicate product {id}"
            );
        }
    }
    let second = fixture.file_stem().is_some_and(|n| n == "hangul-axes2");
    let input = fs::read_to_string(fixture)?;
    let mut temp = tempfile::NamedTempFile::new_in(
        fixture
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    let mut matched = 0;
    for (index, line) in input.lines().enumerate() {
        let mut case: Value = serde_json::from_str(line)?;
        if index > 0 {
            let id = case["id"].as_str().context("missing case id")?;
            if let Some(product) = outputs
                .get(id)
                .filter(|_| prefixes.is_empty() || prefixes.iter().any(|p| id.starts_with(p)))
            {
                println!("{id}");
                let read =
                    read_product(work, &case, product, second).with_context(|| id.to_string())?;
                matched += 1;
                if case["hangul"]["product_read"] != read {
                    case["hangul"]["product_read"] = read;
                    writeln!(temp, "{case}")?;
                    continue;
                }
            }
        }
        writeln!(temp, "{line}")?;
    }
    ensure!(matched > 0, "no product files match the requested cases");
    temp.persist(fixture)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_product_duplicate_and_unmatched_prefix_cannot_replace_evidence() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let work = dir.path();
        let fixture = work.join("hangul-axes.jsonl");
        let contents="{}\n{\"id\":\"a\",\"input_sha\":\"input\",\"hangul\":{\"product_read\":\"unchanged\"}}\n";
        fs::write(&fixture, contents)?;
        let product = work.join("product-hwpx.jsonl");
        let row = json!({"id":"a","input_sha":"input","output_file":fixture,"output_sha":"stale"});
        fs::write(&product, row.to_string())?;
        assert!(update(work, &fixture, &["b".into()]).is_err());
        let error = update(work, &fixture, &[]).unwrap_err();
        assert!(format!("{error:#}").contains("output SHA mismatch"));
        fs::write(&product, format!("{row}\n{row}\n"))?;
        assert!(update(work, &fixture, &[])
            .unwrap_err()
            .to_string()
            .contains("duplicate"));
        assert_eq!(fs::read_to_string(fixture)?, contents);
        Ok(())
    }
    #[test]
    fn hash_has_stable_order_and_cell_text_preserves_paragraph_boundaries() -> Result<()> {
        let obs = json!({"blocks":[{"t":"abc","tbl":[{"cells":[[1,0,2,1,[["A",[]],["B",[]]]]]}]}]});
        let (paras, tables) = table_read(&obs)?;
        assert_eq!(paras, json!(["abc"]));
        assert_eq!(tables[0]["cells"][0], json!([1, 0, 2, 1, "A\nB"]));
        assert_eq!(
            observation::canonical(&json!({"z":[{"b":2,"a":1}],"a":"가"})),
            r#"{"a":"가","z":[{"a":1,"b":2}]}"#
        );
        Ok(())
    }
}

#[test]
fn unresolved_style_is_rejected_instead_of_panicking() {
    let section = r#"<sec xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph"><hp:p><hp:run charPrIDRef="17"/></hp:p></sec>"#;
    let err = observation::observe_sections("<head/>", [section]).unwrap_err();
    assert!(err.to_string().contains("missing charPr 17"));
}
