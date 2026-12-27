//! Decode the compact object parameters of floating-cases.jsonl, including nested
//! objects inside table cells. No measured page positions enter this projection.
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

fn expand(value: &Value, top: bool) -> Result<Value> {
    match value {
        Value::Array(items) => {
            return Ok(Value::Array(
                items
                    .iter()
                    .map(|v| expand(v, false))
                    .collect::<Result<_>>()?,
            ))
        }
        Value::Object(_) => (),
        other => return Ok(other.clone()),
    }
    let mut out = match value["kind"].as_str() {
        Some("table") => {
            let rows = value["rows"].as_u64().context("missing table rows")?;
            let rh = value["rh"].as_i64().unwrap_or(5000);
            let heights = vec![rh; usize::try_from(rows)?];
            json!({"kind":"table","rows":rows,"cols":2,"w":20000,"rh":rh,"heights":heights,"pb":"CELL","rep":0,"tag":"T"})
        }
        Some("pic") => json!({"kind":"pic","w":12000,"h":8000,"tag":"P"}),
        None => json!({}),
        Some(name) => bail!("unknown object type {name}"),
    };
    let fields = out.as_object_mut().unwrap();
    if value.get("kind").is_some() {
        let common = json!({"wrap":"TOP_AND_BOTTOM","flow":"BOTH_SIDES","vrel":"PARA","hrel":"PARA","ha":"LEFT","vo":0,"ho":0,"om":[0,0,0,0],"treat":0,"fwt":1,"ao":0});
        fields.extend(common.as_object().unwrap().clone());
    }
    for (key, item) in value.as_object().unwrap() {
        fields.insert(key.to_owned(), expand(item, false)?);
    }
    if top {
        fields.shift_remove("tag");
    }
    Ok(out)
}

pub(super) fn objects(case: &Value) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    for paragraph in case["paras"].as_array().context("missing paragraphs")? {
        for item in paragraph.as_array().context("invalid paragraph")? {
            if item.is_object() {
                out.push(expand(item, true)?);
            }
        }
    }
    Ok(out)
}
