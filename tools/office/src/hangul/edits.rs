//! Exercise the same Hangul selection, backspace and delete commands on anchored objects.
use super::{
    automation::{self, action, controls, open, save},
    inputs,
};
use crate::{args, com::Com, opc::part};
use anyhow::{ensure, Context, Result};
use serde_json::json;
use std::{collections::BTreeMap, path::Path};

#[derive(Clone, Copy)]
enum Edit {
    Back,
    Delete,
    Select,
    Type,
    Across,
    Object,
}

fn paragraphs(path: &Path) -> Result<Vec<(String, String)>> {
    let header = part(path, "Contents/header.xml")?;
    let section = part(path, "Contents/section0.xml")?;
    let head = roxmltree::Document::parse(&header)?;
    let body = roxmltree::Document::parse(&section)?;
    let mut alignment = BTreeMap::new();
    for p in head.descendants().filter(|n| n.has_tag_name("paraPr")) {
        let align = p
            .children()
            .find(|n| n.has_tag_name("align"))
            .and_then(|n| n.attribute("horizontal"))
            .context("missing alignment")?;
        alignment.insert(p.attribute("id").context("missing id")?, align);
    }
    let mut result = Vec::new();
    for p in body
        .root_element()
        .children()
        .filter(|n| n.has_tag_name("p"))
    {
        let mut text = String::new();
        for child in p
            .children()
            .filter(|n| n.has_tag_name("run"))
            .flat_map(|r| r.children())
        {
            match child.tag_name().name() {
                "t" => text.extend(
                    child
                        .descendants()
                        .filter(|n| n.is_text())
                        .filter_map(|n| n.text()),
                ),
                "tbl" => text.push_str("[tbl]"),
                "pic" => text.push_str("[pic]"),
                _ => (),
            }
        }
        let id = p
            .attribute("paraPrIDRef")
            .context("missing paragraph reference")?;
        result.push((
            alignment.get(id).context("unknown alignment")?.to_string(),
            text,
        ));
    }
    ensure!(!result.is_empty(), "missing paragraphs");
    Ok(result)
}

fn shape(h: &Com, para: i32, alignment: i32) -> Result<()> {
    h.call("SetPos", args![0, para, 0])?;
    let params = h.obj("HParameterSet")?.obj("HParaShape")?.obj("HSet")?;
    let actions = h.obj("HAction")?;
    actions.call("GetDefault", args!["ParagraphShape", &params])?;
    params.call("SetItem", args!["AlignType", alignment])?;
    actions.call("Execute", args!["ParagraphShape", &params])?;
    Ok(())
}

fn press(h: &Com, edit: Edit) -> Result<()> {
    if matches!(edit, Edit::Object) {
        let (_, table) = controls(h)?
            .into_iter()
            .find(|(id, _)| id == "tbl")
            .context("missing table")?;
        h.call("DeleteCtrl", args![table])?;
        return Ok(());
    }
    h.call(
        "SetPos",
        args![0, if matches!(edit, Edit::Back) { 2 } else { 1 }, 0],
    )?;
    action(h, "MoveParaBegin")?;
    match edit {
        Edit::Back => return action(h, "DeleteBack"),
        Edit::Delete => action(h, "MoveParaEnd")?,
        _ => action(h, "MoveSelParaEnd")?,
    }
    if matches!(edit, Edit::Across) {
        action(h, "MoveSelNextParaBegin")?;
        action(h, "MoveSelRight")?;
    }
    if matches!(edit, Edit::Type) {
        let insert = h.obj("HParameterSet")?.obj("HInsertText")?;
        let actions = h.obj("HAction")?;
        actions.call("GetDefault", args!["InsertText", insert.obj("HSet")?])?;
        insert.set("Text", "새")?;
        actions.call("Execute", args!["InsertText", insert.obj("HSet")?])?;
        Ok(())
    } else {
        action(h, "Delete")
    }
}

pub(super) fn reopen(paths: &[String]) -> Result<()> {
    automation::run(90, |h| {
        h.call("SetMessageBoxMode", args![0x00011011])?;
        for path in paths {
            let input = Path::new(path);
            open(h, input)?;
            let out = format!("{path}.again.hwpx");
            save(h, Path::new(&out), "HWPX")?;
            println!(
                "{} {:?}",
                input.file_name().context("no filename")?.to_string_lossy(),
                paragraphs(Path::new(&out))?
            );
        }
        Ok(())
    })
}
pub(super) fn run(work: &Path) -> Result<()> {
    use Edit::*;
    let t = json!({"kind":"table"});
    let p = json!({"kind":"pic"});
    let cases = [
        ("join_object_only_first", json!([[t], ["다라"]]), Back),
        (
            "join_text_first_object_second",
            json!([["가나"], [t, "다라"]]),
            Back,
        ),
        (
            "join_empty_first_object_second",
            json!([[""], [t, "다라"]]),
            Back,
        ),
        ("join_both_object_only", json!([[t], [p]]), Back),
        (
            "join_text_first_object_only_second",
            json!([["가나"], [t]]),
            Back,
        ),
        (
            "join_object_mid_second",
            json!([["가나"], ["다", p, "라"]]),
            Back,
        ),
        ("delete_key_joins", json!([["가나", t], ["다라"]]), Delete),
        (
            "select_paragraph_delete",
            json!([["가나", t, "다라"], ["마바"]]),
            Select,
        ),
        (
            "select_paragraph_type",
            json!([["가나", p, "다라"], ["마바"]]),
            Type,
        ),
        (
            "select_across_delete",
            json!([["가나", t, "다라"], ["마바"]]),
            Across,
        ),
        (
            "select_object_delete",
            json!([["가나", t, "다라"], ["마바"]]),
            Object,
        ),
    ];
    automation::run(90, |h| {
        h.call("SetMessageBoxMode", args![0x00011011])?;
        for (name, paras, edit) in cases {
            let input = work.join(format!("{name}.hwpx"));
            inputs::build(&json!({"paras":paras}), &input, false)?;
            open(h, &input)?;
            shape(h, 1, 3)?;
            shape(h, 2, 2)?;
            press(h, edit)?;
            let output = work.join(format!("{name}_hangul.hwpx"));
            save(h, &output, "HWPX")?;
            println!("{name} {:?}", &paragraphs(&output)?[1..]);
        }
        Ok(())
    })
}
