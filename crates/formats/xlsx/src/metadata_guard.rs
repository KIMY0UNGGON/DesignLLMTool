//! Permit edits only when untouched worksheet annotations are outside their affected ranges.
use crate::{invalid, notes, sheet, sqref};
use designllm_contracts::{DltError, DltResult};
use designllm_package::{opc, Package};
use ironcalc::base::expressions::utils::number_to_column;

type Bounds = ((i32, i32), (i32, i32));

fn literal_text(value: &str) -> bool {
    let Some(mut rest) = value.strip_prefix('"') else { return false };
    while let Some(index) = rest.find('"') {
        rest = &rest[index + 1..];
        if let Some(next) = rest.strip_prefix('"') { rest = next; } else { return rest.is_empty(); }
    }
    false
}

fn contains_defined_name(formula: &str, names: &[String]) -> bool {
    let mut quoted = false;
    let mut word = String::new();
    for ch in formula.chars().chain(std::iter::once(' ')) {
        if ch == '"' { quoted = !quoted; }
        if !quoted && (ch.is_alphanumeric() || matches!(ch, '_' | '.' | '\\')) {
            word.push(ch);
        } else {
            if !word.is_empty() && names.iter().any(|name| name.to_lowercase() == word.to_lowercase()) { return true; }
            word.clear();
        }
    }
    false
}

pub(super) fn disjoint(pkg: &Package, part: &str, ranges: &[Bounds], moving: bool) -> DltResult<()> {
    let refuse = || DltError::unsupported("editing a range with address-bound metadata is not supported");
    let targets: Vec<_> = ranges.iter().map(|&((r1, c1), (r2, c2))| sqref::Rect { r1, c1, r2, c2 }).collect();
    let book = sheet::document(pkg.part("xl/workbook.xml")?)?;
    let names: Vec<_> = book.descendants().filter(|n| n.is_element() && n.tag_name().name() == "sheet").map(|n| n.attribute("name").unwrap_or("").to_owned()).collect();
    let definitions = crate::names::list(pkg)?;
    let defined: Vec<_> = definitions.iter().map(|entry| entry.name.clone()).collect();
    let index = sheet::parts(pkg)?.iter().position(|candidate| candidate == part).ok_or_else(refuse)?;
    let name = names.get(index).ok_or_else(refuse)?;
    if moving {
        let ((r1, c1), (r2, c2)) = ranges[0];
        let bounds = (((r1 - 1) as u32, (c1 - 1) as u32), ((r2 - 1) as u32, (c2 - 1) as u32));
        for entry in &definitions {
            let source = entry.scope.and_then(|s| names.get(s as usize)).unwrap_or(name);
            if crate::refshift::move_references(&entry.refers_to, Some(source), &names, name, bounds, (1, 1)).map_or(true, |value| value != entry.refers_to) {
                return Err(refuse());
            }
        }
    }
    let rel_part = opc::rels_part_for(part);
    if pkg.has_part(&rel_part) && opc::parse_rels(pkg.part(&rel_part)?)?.iter().any(|r| r.rel_type.to_ascii_lowercase().contains("threadedcomment")
        || (r.external && (r.rel_type == notes::COMMENTS || r.rel_type.ends_with("/vmlDrawing")))) {
        return Err(refuse());
    }
    let doc = sheet::document(pkg.part(part)?)?;
    for rule in doc.descendants().filter(|n| n.is_element() && n.tag_name().name() == "dataValidation") {
        if rule.tag_name().namespace() != Some("http://schemas.openxmlformats.org/spreadsheetml/2006/main") { return Err(refuse()); }
        let Some(reference) = rule.attribute("sqref") else { return Err(refuse()) };
        let rects = sqref::parse_list(reference).map_err(|_| refuse())?;
        if rects.is_empty() || targets.iter().any(|target| sqref::overlaps(&rects, *target)) { return Err(refuse()); }
        for formula in rule.children().filter(|n| n.is_element() && matches!(n.tag_name().name(), "formula1" | "formula2")) {
            let text = formula.text().unwrap_or("").trim();
            if !text.is_empty() && text.parse::<f64>().is_err() && !matches!(text.to_ascii_uppercase().as_str(), "TRUE" | "FALSE") && !literal_text(text) {
                if contains_defined_name(text, &defined) { return Err(refuse()); }
                for &((r1, c1), (r2, c2)) in ranges {
                    let bounds = (((r1 - 1) as u32, (c1 - 1) as u32), ((r2 - 1) as u32, (c2 - 1) as u32));
                    if crate::refshift::move_references(text, Some(name), &names, name, bounds, (1, 1)).map_or(true, |updated| updated != text) { return Err(refuse()); }
                }
            }
        }
    }
    let notes = notes::view(pkg, part)?;
    for address in notes.keys() {
        let (row, col) = sheet::coordinate(address)?;
        if targets.iter().any(|r| (r.r1..=r.r2).contains(&row) && (r.c1..=r.c2).contains(&col)) { return Err(refuse()); }
    }
    if let Some(vml) = notes::vml_target(pkg, part)? {
        let doc = sheet::document(pkg.part(&vml)?)?;
        for item in doc.root_element().children().filter(|n| n.is_element()) {
            match item.tag_name().name() {
                "shapelayout" | "shapetype" => {},
                "shape" => {
                    let data = item.children().find(|n| n.is_element() && n.tag_name().name() == "ClientData" && n.attribute("ObjectType") == Some("Note")).ok_or_else(refuse)?;
                    let coordinate = |name: &str| data.children().find(|n| n.is_element() && n.tag_name().name() == name).and_then(|n| n.text()).and_then(|v| v.trim().parse::<i32>().ok());
                    let row = coordinate("Row").and_then(|v| v.checked_add(1)).filter(|v| (1..=1_048_576).contains(v)).ok_or_else(refuse)?;
                    let col = coordinate("Column").and_then(|v| v.checked_add(1)).filter(|v| (1..=16_384).contains(v)).ok_or_else(refuse)?;
                    let address = format!("{}{row}", number_to_column(col).ok_or_else(|| invalid("invalid note column"))?);
                    if !notes.contains_key(&address) || targets.iter().any(|r| (r.r1..=r.r2).contains(&row) && (r.c1..=r.c2).contains(&col)) { return Err(refuse()); }
                }
                _ => return Err(refuse()),
            }
        }
    }
    Ok(())
}
