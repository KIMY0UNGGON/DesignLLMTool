//! Structural observation of HWPX markup independent of the product parser.
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
const HP: &str = "http://www.hancom.co.kr/hwpml/2011/paragraph";
const HH: &str = "http://www.hancom.co.kr/hwpml/2011/head";
const HC: &str = "http://www.hancom.co.kr/hwpml/2011/core";
type XNode<'a, 'i> = roxmltree::Node<'a, 'i>;

fn is(n: XNode<'_, '_>, ns: &str, name: &str) -> bool {
    n.is_element() && n.tag_name().namespace() == Some(ns) && n.tag_name().name() == name
}

fn child<'a, 'i>(n: XNode<'a, 'i>, ns: &str, name: &str) -> Option<XNode<'a, 'i>> {
    n.children().find(|c| is(*c, ns, name))
}

fn first<'a, 'i>(n: XNode<'a, 'i>, ns: &str, name: &str) -> Option<XNode<'a, 'i>> {
    n.descendants().find(|c| is(*c, ns, name))
}

fn num(n: Option<XNode<'_, '_>>, attr: &str) -> i64 {
    n.and_then(|n| n.attribute(attr))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

fn flag(v: Option<&str>) -> i64 {
    matches!(v, Some("1" | "true")) as i64
}

struct Head {
    cs: HashMap<String, Value>,
    pp: HashMap<String, (Value, i64)>,
    st: HashMap<String, String>,
}

fn read_head(root: XNode<'_, '_>) -> Head {
    let mut faces: HashMap<String, HashMap<String, String>> = HashMap::new();
    for face in root.descendants().filter(|n| is(*n, HH, "fontface")) {
        let map = face
            .children()
            .filter(|f| is(*f, HH, "font"))
            .map(|f| {
                (
                    f.attribute("id").unwrap_or("").to_string(),
                    f.attribute("face").unwrap_or("").to_string(),
                )
            })
            .collect();
        faces.insert(face.attribute("lang").unwrap_or("").to_string(), map);
    }
    let face = |lang: &str, id: &str| {
        faces
            .get(lang)
            .and_then(|m| m.get(id))
            .cloned()
            .unwrap_or_default()
    };
    let mut cs = HashMap::new();
    for c in root.descendants().filter(|n| is(*n, HH, "charPr")) {
        let font_ref = child(c, HH, "fontRef");
        let underline = child(c, HH, "underline");
        let value = json!([
            num(Some(c), "height"),
            child(c, HH, "bold").is_some() as i64,
            child(c, HH, "italic").is_some() as i64,
            underline.is_some_and(|u| u.attribute("type").unwrap_or("NONE") != "NONE") as i64,
            face(
                "HANGUL",
                font_ref.and_then(|f| f.attribute("hangul")).unwrap_or("0")
            ),
            face(
                "LATIN",
                font_ref.and_then(|f| f.attribute("latin")).unwrap_or("0")
            ),
        ]);
        cs.insert(c.attribute("id").unwrap_or("").to_string(), value);
    }
    let mut pp = HashMap::new();
    for p in root.descendants().filter(|n| is(*n, HH, "paraPr")) {
        let (align, head, brk) = (
            child(p, HH, "align"),
            child(p, HH, "heading"),
            child(p, HH, "breakSetting"),
        );
        let line = first(p, HH, "lineSpacing");
        let mut v = vec![json!(align
            .and_then(|a| a.attribute("horizontal"))
            .unwrap_or("JUSTIFY"))];
        for k in ["intent", "left", "right", "prev", "next"] {
            v.push(json!(num(first(p, HC, k), "value")));
        }
        v.push(json!(line
            .and_then(|l| l.attribute("type"))
            .unwrap_or("PERCENT")));
        v.push(json!(if line.is_some() {
            num(line, "value")
        } else {
            160
        }));
        v.push(json!(flag(brk.and_then(|b| b.attribute("keepWithNext")))));
        v.push(json!(flag(brk.and_then(|b| b.attribute("widowOrphan")))));
        v.push(json!(head
            .and_then(|h| h.attribute("type"))
            .unwrap_or("NONE")));
        v.push(json!(num(head, "level")));
        pp.insert(
            p.attribute("id").unwrap_or("").to_string(),
            (
                Value::Array(v),
                flag(brk.and_then(|b| b.attribute("pageBreakBefore"))),
            ),
        );
    }
    let st = root
        .descendants()
        .filter(|n| is(*n, HH, "style"))
        .map(|s| {
            (
                s.attribute("id").unwrap_or("").to_string(),
                s.attribute("name").unwrap_or("").to_string(),
            )
        })
        .collect();
    Head { cs, pp, st }
}

fn merge_runs(runs: Vec<(usize, Value)>) -> Value {
    let mut out: Vec<(usize, Value)> = Vec::new();
    for (n, cs) in runs {
        if n == 0 {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.1 == cs => last.0 += n,
            _ => out.push((n, cs)),
        }
    }
    Value::Array(out.into_iter().map(|(n, cs)| json!([n, cs])).collect())
}

fn obj_obs(el: XNode<'_, '_>) -> Value {
    let (pos, sz) = (child(el, HP, "pos"), child(el, HP, "sz"));
    let s = |a: &str| pos.and_then(|p| p.attribute(a)).unwrap_or("").to_string();
    json!([
        el.tag_name().name(),
        num(pos, "treatAsChar"),
        s("vertRelTo"),
        s("horzRelTo"),
        num(pos, "vertOffset"),
        num(pos, "horzOffset"),
        el.attribute("textWrap"),
        num(sz, "width"),
        num(sz, "height")
    ])
}

fn sub_paras(sub: Option<XNode<'_, '_>>, head: &Head) -> std::io::Result<Vec<Value>> {
    let Some(sub) = sub else {
        return Ok(Vec::new());
    };
    sub.children()
        .filter(|c| is(*c, HP, "p"))
        .map(|p| {
            let o = para_obs(p, head, None)?;
            Ok(json!([o["t"], o["runs"]]))
        })
        .collect()
}

fn table_obs(tbl: XNode<'_, '_>, head: &Head) -> std::io::Result<Value> {
    let mut cells = Vec::new();
    for tr in tbl.children().filter(|c| is(*c, HP, "tr")) {
        for tc in tr.children().filter(|c| is(*c, HP, "tc")) {
            let (addr, span) = (child(tc, HP, "cellAddr"), child(tc, HP, "cellSpan"));
            cells.push((
                num(addr, "rowAddr"),
                num(addr, "colAddr"),
                num(span, "rowSpan"),
                num(span, "colSpan"),
                sub_paras(child(tc, HP, "subList"), head)?,
            ));
        }
    }
    cells.sort_by_key(|c| (c.0, c.1));
    Ok(json!({"rows": num(Some(tbl), "rowCnt"), "cols": num(Some(tbl), "colCnt"), "cells": cells}))
}

fn para_obs(
    p: XNode<'_, '_>,
    head: &Head,
    mut subs: Option<&mut BTreeMap<&'static str, Vec<Value>>>,
) -> std::io::Result<Value> {
    let (mut text, mut runs, mut tables, mut objs, mut sec) =
        (String::new(), Vec::new(), Vec::new(), Vec::new(), false);
    for run in p.children().filter(|c| is(*c, HP, "run")) {
        let id = run.attribute("charPrIDRef").unwrap_or("0");
        let cs = head
            .cs
            .get(id)
            .ok_or_else(|| std::io::Error::other(format!("missing charPr {id}")))?;
        for ch in run.children().filter(|c| c.is_element()) {
            if is(ch, HP, "t") {
                let s: String = ch
                    .descendants()
                    .filter(|n| n.is_text())
                    .map(|n| n.text().unwrap_or(""))
                    .collect();
                runs.push((s.chars().count(), cs.clone()));
                text.push_str(&s);
            } else if is(ch, HP, "tbl") {
                tables.push(table_obs(ch, head)?);
            } else if is(ch, HP, "secPr") {
                sec = true;
            } else if is(ch, HP, "ctrl") {
                for c in ch.children().filter(|c| c.is_element()) {
                    let kind = match c.tag_name().name() {
                        "header" if is(c, HP, "header") => "header",
                        "footer" if is(c, HP, "footer") => "footer",
                        "footNote" if is(c, HP, "footNote") => "note",
                        _ => continue,
                    };
                    if let Some(subs) = subs.as_deref_mut() {
                        subs.get_mut(kind)
                            .unwrap()
                            .extend(sub_paras(child(c, HP, "subList"), head)?);
                    }
                }
            } else if child(ch, HP, "pos").is_some() {
                objs.push(obj_obs(ch));
            }
        }
    }
    let id = p.attribute("paraPrIDRef").unwrap_or("0");
    let (shape, pbb) = head
        .pp
        .get(id)
        .ok_or_else(|| std::io::Error::other(format!("missing paraPr {id}")))?;
    let mut out = json!({
        "t": text,
        "runs": merge_runs(runs),
        "pp": shape,
        "st": head.st.get(p.attribute("styleIDRef").unwrap_or("0")).cloned().unwrap_or_default(),
        "pb": (flag(p.attribute("pageBreak")) == 1 || *pbb == 1) as i64,
    });
    if !tables.is_empty() {
        out["tbl"] = Value::Array(tables);
    }
    if !objs.is_empty() {
        out["obj"] = Value::Array(objs);
    }
    if sec {
        out["sec"] = json!(1);
    }
    Ok(out)
}

pub(super) fn observe_sections<'a>(
    header: &str,
    sections: impl IntoIterator<Item = &'a str>,
) -> std::io::Result<Value> {
    let header = roxmltree::Document::parse(header).map_err(std::io::Error::other)?;
    let head = read_head(header.root_element());
    let (mut secs, mut blocks) = (Vec::new(), Vec::new());
    let mut subs: BTreeMap<&'static str, Vec<Value>> = BTreeMap::from([
        ("header", Vec::new()),
        ("footer", Vec::new()),
        ("note", Vec::new()),
    ]);
    for xml in sections {
        let doc = roxmltree::Document::parse(xml).map_err(std::io::Error::other)?;
        let root = doc.root_element();
        let page = first(root, HP, "pagePr");
        secs.push(match page {
            Some(page) => {
                let margin = child(page, HP, "margin");
                json!([
                    num(Some(page), "width"),
                    num(Some(page), "height"),
                    page.attribute("landscape"),
                    num(margin, "left"),
                    num(margin, "right"),
                    num(margin, "top"),
                    num(margin, "bottom")
                ])
            }
            None => json!([]),
        });
        for p in root.children().filter(|c| is(*c, HP, "p")) {
            blocks.push(para_obs(p, &head, Some(&mut subs))?);
        }
    }
    Ok(json!({"secs": secs, "blocks": blocks, "subs": subs}))
}

/// JSON with sorted keys and no spaces: the oracle's `canonical` (json.dumps(sort_keys=True, separators=(",", ":"))).
pub(super) fn canonical(v: &Value) -> String {
    match v {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            format!(
                "{{{}}}",
                keys.iter()
                    .map(|k| format!(
                        "{}:{}",
                        serde_json::to_string(k).unwrap(),
                        canonical(&map[*k])
                    ))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(canonical).collect::<Vec<_>>().join(",")
        ),
        other => serde_json::to_string(other).unwrap(),
    }
}
