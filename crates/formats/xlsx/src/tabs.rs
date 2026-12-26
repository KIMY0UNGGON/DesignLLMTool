use super::*;
use designllm_package::xml::{self, Splice};
use roxmltree::Node;

const BOOK: &str = "xl/workbook.xml";
const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn index(id: &str, len: usize) -> DltResult<usize> {
    id.parse::<usize>().ok().and_then(|n| n.checked_sub(1)).filter(|n| *n < len)
        .ok_or_else(|| invalid("page_id must be a one-based worksheet number"))
}

fn book_sheets(pkg: &Package) -> DltResult<Vec<(String, bool)>> {
    let doc = sheet::document(pkg.part(BOOK)?)?;
    if sheet::child(doc.root_element(), "workbookProtection").is_some() {
        return Err(DltError::unsupported("workbook structure is protected"));
    }
    let sheets = sheet::child(doc.root_element(), "sheets").ok_or_else(|| invalid("missing sheets"))?;
    sheets.children().filter(|n| n.has_tag_name((NS, "sheet"))).map(|n| {
        Ok((n.attribute("name").ok_or_else(|| invalid("missing worksheet name"))?.to_string(),
            n.attribute("state").unwrap_or("visible") == "visible"))
    }).collect()
}

pub(super) fn visible(pkg: &Package, i: usize) -> DltResult<bool> {
    let doc = sheet::document(pkg.part(BOOK)?)?;
    let tabs = sheet::child(doc.root_element(), "sheets").ok_or_else(|| invalid("missing sheets"))?;
    let tab = tabs.children().filter(|n| n.has_tag_name((NS, "sheet"))).nth(i).ok_or_else(|| invalid("unknown worksheet"))?;
    Ok(tab.attribute("state").unwrap_or("visible") == "visible")
}

pub(super) fn set_visibility(pkg: &mut Package, i: usize, visible: bool) -> DltResult<()> {
    let sheets = book_sheets(pkg)?;
    let current = sheets.get(i).ok_or_else(|| invalid("unknown worksheet"))?;
    if !visible && current.1 && sheets.iter().filter(|s| s.1).count() == 1 {
        return Err(invalid("cannot hide the last visible worksheet"));
    }
    let bytes = pkg.part(BOOK)?;
    let doc = sheet::document(bytes)?;
    let tab = sheet::child(doc.root_element(), "sheets")
        .ok_or_else(|| invalid("missing sheets"))?
        .children()
        .filter(|n| n.has_tag_name((NS, "sheet")))
        .nth(i)
        .ok_or_else(|| invalid("unknown worksheet"))?;
    if visible && tab.attribute("state") == Some("veryHidden") { return Err(invalid("cannot unhide a very hidden worksheet")); }
    let mut edits = vec![xml::set_attribute(bytes, &tab.range(), "state", if visible { "visible" } else { "hidden" })?];
    let fallback = sheets.iter().position(|s| s.1 && s.0 != current.0).unwrap_or(i);
    let mut moved_active = false;
    if !visible {
        for view in doc.descendants().filter(|n| n.has_tag_name((NS, "workbookView"))) {
            if view.attribute("activeTab").unwrap_or("0").parse::<usize>().ok() == Some(i) {
                moved_active = true;
                edits.push(xml::set_attribute(bytes, &view.range(), "activeTab", &fallback.to_string())?);
            }
            if view.attribute("firstSheet").unwrap_or("0").parse::<usize>().ok() == Some(i) {
                edits.push(xml::set_attribute(bytes, &view.range(), "firstSheet", &fallback.to_string())?);
            }
        }
    }
    pkg.set_part(BOOK, xml::apply_checked(bytes, edits)?)?;
    if moved_active {
        for (index, part) in sheet::parts(pkg)?.iter().enumerate().filter(|(index, _)| *index == i || *index == fallback) {
            let bytes = pkg.part(part)?;
            let doc = sheet::document(bytes)?;
            let edits = doc.descendants().filter(|n| n.has_tag_name((NS, "sheetView"))).map(|n|
                xml::set_attribute(bytes, &n.range(), "tabSelected", if index == fallback { "1" } else { "0" })
            ).collect::<DltResult<Vec<_>>>()?;
            if !edits.is_empty() { pkg.set_part(part, xml::apply_checked(bytes, edits)?)?; }
        }
    }
    Ok(())
}
fn validate_name(name: &str, sheets: &[(String, bool)], except: Option<usize>) -> DltResult<()> {
    if name.trim().is_empty() || name.encode_utf16().count() > 31 || name.contains(['[', ']', ':', '*', '?', '/', '\\'])
        || name.starts_with('\'') || name.ends_with('\'') || name.eq_ignore_ascii_case("History")
        || name.chars().any(char::is_control)
    { return Err(invalid("invalid worksheet name")); }
    if sheets.iter().enumerate().any(|(i, (n, _))| Some(i) != except && n.to_lowercase() == name.to_lowercase()) {
        return Err(invalid("worksheet name already exists"));
    }
    Ok(())
}

pub(super) fn quoted(name: &str) -> String {
    let mut chars = name.chars();
    let simple = chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
    let upper = name.to_ascii_uppercase();
    let letters = upper.bytes().take_while(u8::is_ascii_alphabetic).count();
    let cell = (letters > 0 && letters <= 3 && letters < upper.len() && upper[letters..].bytes().all(|b| b.is_ascii_digit())) || {
        let s = upper.as_bytes();
        if s.first() != Some(&b'R') { false } else if let Some(c) = upper.find('C') {
            c > 1 && c + 1 < s.len() && s[1..c].iter().all(u8::is_ascii_digit) && s[c+1..].iter().all(u8::is_ascii_digit)
        } else { false }
    };
    if simple && !cell { name.to_string() } else { format!("'{}'", name.replace('\'', "''")) }
}

fn qualifier_part(text: &str, start: usize) -> Option<(usize, String)> {
    let mut i = start;
    let mut value = String::new();
    if text[i..].starts_with('\'') {
        i += 1;
        while i < text.len() {
            let c = text[i..].chars().next()?;
            i += c.len_utf8();
            if c == '\'' {
                if text[i..].starts_with('\'') { value.push('\''); i += 1; }
                else { return Some((i, value)); }
            } else { value.push(c); }
        }
        None
    } else {
        while i < text.len() {
            let c = text[i..].chars().next()?;
            if !(c.is_alphanumeric() || c == '_' || c == '.' || c == '\\') { break; }
            value.push(c);
            i += c.len_utf8();
        }
        (!value.is_empty()).then_some((i, value))
    }
}

fn reference_end(formula: &str, start: usize) -> usize {
    let mut end = start;
    for c in formula[start..].chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '$' | ':' | '_' | '.') { end += c.len_utf8(); }
        else { break; }
    }
    end
}

// Scan formula tokens so string literals and external workbook references are preserved.
fn rewrite_formula(formula: &str, old: &str, new: Option<&str>, sheets: &[(String, bool)], moved_to: Option<usize>) -> (String, bool) {
    let mut deleted_from_span = false;
    let mut out = String::new();
    let mut i = 0;
    while i < formula.len() {
        let tail = &formula[i..];
        let ch = tail.chars().next().unwrap();
        if ch == '"' {
            let start = i; i += 1;
            while i < formula.len() {
                let c = formula[i..].chars().next().unwrap(); i += c.len_utf8();
                if c == '"' {
                    if formula[i..].starts_with('"') { i += 1; } else { break; }
                }
            }
            out.push_str(&formula[start..i]);
            continue;
        }
        if ch == '[' {
            let start = i;
            if let Some(end) = tail.find(']') {
                i += end + 1;
                while i < formula.len() {
                    let c = formula[i..].chars().next().unwrap();
                    if c == '!' { i += 1; break; }
                    if !(c.is_alphanumeric() || c == '_' || c == '.') { break; }
                    i += c.len_utf8();
                }
            } else { i += 1; }
            out.push_str(&formula[start..i]);
            continue;
        }
        if let Some((mut end, first)) = qualifier_part(formula, i) {
            let mut names: Vec<String> = first.split(':').map(str::to_owned).collect();
            // Excel reads S1:'S3'!A1 as a cell range and 'S1:S3'!A1 as a sheet span.
            if formula[end..].starts_with(':') && (ch == '\'' || sheet::coordinate(&first.to_ascii_uppercase()).is_err()) {
                if let Some((next, second)) = qualifier_part(formula, end + 1) {
                    names.push(second);
                    end = next;
                }
            }
            if formula[end..].starts_with('!') && names.len() <= 2 && !names.iter().any(|n| n.contains(['[', ']'])) {
                let matches: Vec<_> = names.iter().map(|n| n.to_lowercase() == old.to_lowercase()).collect();
                let position = |name: &str| sheets.iter().position(|s| s.0.to_lowercase() == name.to_lowercase());
                if new.is_none() && moved_to.is_none() && names.len() == 2 {
                    if let (Some(a), Some(b), Some(i)) = (position(&names[0]), position(&names[1]), position(old)) {
                        deleted_from_span |= (a.min(b)..=a.max(b)).contains(&i);
                    }
                }
                if new.is_none() && matches.iter().any(|m| *m) {
                    if names.len() == 1 && moved_to.is_none() {
                        out.push_str("#REF!"); i = reference_end(formula, end + 1); continue;
                    }
                    if let Some(to) = moved_to {
                        // Crossing the opposite endpoint drops the moved sheet from this span only.
                        let other_end = usize::from(matches[0]);
                        let crossed = names.len() == 2 && position(&names[1 - other_end]).zip(position(&names[other_end]))
                            .is_some_and(|(from, other)| (from < other && to >= other) || (from > other && to <= other));
                        if !crossed {
                            out.push_str(&formula[i..=end]);
                            i = end + 1;
                            continue;
                        }
                    }
                    if let (Some(a), Some(b)) = (position(&names[0]), position(&names[1])) {
                        if a == b { out.push_str("#REF!"); i = reference_end(formula, end + 1); continue; }
                        if a.abs_diff(b) == 1 {
                            names = vec![sheets[if matches[0] { b } else { a }].0.clone()];
                        } else if matches[0] {
                            names[0] = sheets[if a < b { a + 1 } else { a - 1 }].0.clone();
                        } else {
                            names[1] = sheets[if b < a { b + 1 } else { b - 1 }].0.clone();
                        }
                    }
                }
                if matches.iter().any(|m| *m) {
                    if let Some(name) = new {
                        for (n, matched) in names.iter_mut().zip(&matches) { if *matched { *n = name.to_string(); } }
                    }
                    if names.len() == 1 { out.push_str(&quoted(&names[0])); }
                    else if names.iter().all(|n| quoted(n) == *n) { out.push_str(&names.join(":")); }
                    else { out.push('\''); out.push_str(&names.join(":").replace('\'', "''")); out.push('\''); }
                    out.push('!');
                    i = end + 1;
                    continue;
                }
            }
            out.push_str(&formula[i..end]);
            i = end;
        } else { out.push(ch); i += ch.len_utf8(); }
    }
    (out, deleted_from_span)
}

// Excel keeps a single placeholder for a deleted value series. Category and scatter X caches disappear.
fn deleted_chart_cache(formula: Node, edits: &mut Vec<Splice>) {
    let Some(reference) = formula.parent_element() else { return };
    let role = reference.parent_element().map(|n| n.tag_name().name());
    for cache in reference.children().filter(|n| matches!(n.tag_name().name(), "numCache" | "strCache" | "multiLvlStrCache")) {
        const CHART: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
        let replacement = match (role, cache.tag_name().name()) {
            (Some("val" | "yVal"), "numCache") => format!(r#"<numCache xmlns="{CHART}"><formatCode>General</formatCode><ptCount val="1"/><pt idx="0"><v>1</v></pt></numCache>"#),
            (Some("tx"), "strCache") => format!(r#"<strCache xmlns="{CHART}"><ptCount val="1"/><pt idx="0"><v>#REF!</v></pt></strCache>"#),
            _ => String::new(),
        };
        edits.push(xml::replace_element(&cache.range(), &replacement));
    }
}

fn rewrite_references(pkg: &mut Package, old: &str, new: Option<&str>, moved_to: Option<usize>, ambiguous: bool) -> DltResult<()> {
    let sheets = book_sheets(pkg)?;
    let mut paths = sheet::parts(pkg)?;
    paths.push(BOOK.into());
    paths.extend(pkg.names().into_iter().filter(|p| (p.starts_with("xl/charts/") || p.starts_with("xl/pivotCache/")) && p.ends_with(".xml")));
    paths.sort(); paths.dedup();
    for path in paths {
        let bytes = pkg.part(&path)?;
        let doc = sheet::document(bytes)?;
        let mut edits = Vec::new();
        for n in doc.descendants().filter(|n| matches!(n.tag_name().name(), "f" | "formula" | "formula1" | "formula2") || n.has_tag_name((NS, "definedName"))) {
            if let Some(text) = n.text() {
                let (updated, lost_sheet) = rewrite_formula(text, old, new, &sheets, moved_to);
                if lost_sheet && n.has_tag_name((NS, "f")) {
                    // A deleted interior sheet changes the value even when neither endpoint changed.
                    if let Some(value) = n.parent_element().and_then(|cell| sheet::child(cell, "v")) {
                        edits.push(xml::remove_element(&value.range()));
                    }
                }
                if updated != text {
                    if ambiguous { return Err(DltError::unsupported("adjacent worksheet swap changes a 3-D reference; specify the sheet being moved")); }
                    edits.push(xml::set_text(bytes, &n.range(), &updated)?);
                    if path.starts_with("xl/charts/") && new.is_none() && moved_to.is_none() && updated.contains("#REF!") {
                        deleted_chart_cache(n, &mut edits);
                    }
                }
            }
        }
        if let Some(new) = new {
            for n in doc.descendants().filter(|n| n.tag_name().name() == "worksheetSource" && n.attribute("sheet").is_some_and(|v| v.eq_ignore_ascii_case(old))) {
                edits.push(xml::set_attribute(bytes, &n.range(), "sheet", new)?);
            }
        }
        if !edits.is_empty() { pkg.set_part(&path, xml::apply_checked(bytes, edits)?)?; }
    }
    Ok(())
}

pub(super) fn rename(pkg: &mut Package, id: &str, name: &str) -> DltResult<()> {
    let sheets = book_sheets(pkg)?;
    let i = index(id, sheets.len())?;
    validate_name(name, &sheets, Some(i))?;
    rewrite_references(pkg, &sheets[i].0, Some(name), None, false)?;
    let bytes = pkg.part(BOOK)?;
    let doc = sheet::document(bytes)?;
    let tab = sheet::child(doc.root_element(), "sheets")
        .ok_or_else(|| invalid("missing sheets"))?
        .children()
        .filter(|n| n.has_tag_name((NS, "sheet")))
        .nth(i)
        .ok_or_else(|| invalid("unknown worksheet"))?;
    let edit = xml::set_attribute(bytes, &tab.range(), "name", name)?;
    pkg.set_part(BOOK, xml::apply_checked(bytes, vec![edit])?)?;
    let mut names: Vec<_> = sheets.iter().map(|s| s.0.clone()).collect();
    names[i] = name.into();
    update_app(pkg, &names, &sheets)?;
    Ok(())
}

pub(super) fn insert(pkg: &mut Package, at: usize, name: &str) -> DltResult<()> {
    let sheets = book_sheets(pkg)?;
    if at > sheets.len() { return Err(invalid("worksheet insertion index out of range")); }
    validate_name(name, &sheets, None)?;
    sheet::append_sheet(pkg, name)?;
    let mut order: Vec<usize> = (0..sheets.len()).collect();
    order.insert(at, sheets.len());
    apply_order(pkg, &order)
}

pub(super) fn reorder(pkg: &mut Package, ids: &[String], moved_sheet: Option<usize>) -> DltResult<()> {
    let sheets = book_sheets(pkg)?;
    let order: Vec<_> = ids.iter().map(|id| index(id, sheets.len())).collect::<DltResult<_>>()?;
    if order.len() != sheets.len() || order.iter().copied().collect::<BTreeSet<_>>().len() != sheets.len() {
        return Err(invalid("page_ids must list each worksheet exactly once"));
    }
    // ReorderPages supplies only the final permutation. An adjacent swap has two possible movers.
    let mut changed = order.iter().enumerate().filter_map(|(i, &old)| (old != i).then_some(i));
    if let (Some(first), Some(last)) = (changed.next(), changed.next_back()) {
        if last == first + 1 {
            // Either mover crosses exactly the same pair of endpoints. Without direction, only a no-op rewrite is safe.
            let from = moved_sheet.unwrap_or(first);
            let to = if from == first { last } else { first };
            rewrite_references(pkg, &sheets[from].0, None, Some(to), moved_sheet.is_none())?;
        } else {
            let moved = if order[first] == last && order[first + 1..=last].iter().copied().eq(first..last) {
                Some((last, first))
            } else if order[last] == first && order[first..last].iter().copied().eq(first + 1..=last) {
                Some((first, last))
            } else { None };
            if let Some((from, to)) = moved {
                rewrite_references(pkg, &sheets[from].0, None, Some(to), false)?;
            }
        }
    }
    apply_order(pkg, &order)
}

pub(super) fn remove(pkg: &mut Package, id: &str) -> DltResult<()> {
    let sheets = book_sheets(pkg)?;
    let i = index(id, sheets.len())?;
    if sheets[i].1 && sheets.iter().filter(|s| s.1).count() == 1 {
        return Err(invalid("cannot remove the last visible worksheet"));
    }
    let part = sheet::parts(pkg)?[i].clone();
    let bytes = pkg.part(BOOK)?;
    let doc = sheet::document(bytes)?;
    let tab = sheet::child(doc.root_element(), "sheets")
        .ok_or_else(|| invalid("missing sheets"))?
        .children()
        .filter(|n| n.has_tag_name((NS, "sheet")))
        .nth(i)
        .ok_or_else(|| invalid("unknown worksheet"))?;
    let rel_id = tab.attribute((REL, "id")).ok_or_else(|| invalid("missing sheet relationship"))?.to_string();
    rewrite_references(pkg, &sheets[i].0, None, None, false)?;
    let order: Vec<_> = (0..sheets.len()).filter(|n| *n != i).collect();
    apply_order(pkg, &order)?;
    let rel_path = opc::rels_part_for(BOOK);
    let bytes = pkg.part(&rel_path)?;
    let doc = sheet::document(bytes)?;
    let rel = doc.root_element().children().find(|n| n.attribute("Id") == Some(rel_id.as_str())).ok_or_else(|| invalid("missing relationship"))?;
    pkg.set_part(&rel_path, xml::apply_checked(bytes, vec![xml::remove_element(&rel.range())])?)?;
    remove_unreferenced(pkg, &part)?;
    Ok(())
}

fn remove_unreferenced(pkg: &mut Package, part: &str) -> DltResult<()> {
    let mut edges: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for rels in pkg.names().iter().filter(|p| opc::owner_for_rels(p).is_some()) {
        let owner = opc::owner_for_rels(rels).unwrap();
        let targets = opc::parse_rels(pkg.part(rels)?)?.into_iter().filter(|r| !r.external)
            .map(|r| opc::resolve_target(&owner, &r.target)).collect::<DltResult<Vec<_>>>()?;
        edges.insert(owner, targets);
    }
    let mut candidates = BTreeSet::new();
    let mut pending = vec![part.to_owned()];
    while let Some(owner) = pending.pop() {
        if candidates.insert(owner.clone()) {
            pending.extend(edges.get(&owner).into_iter().flatten().filter(|p| pkg.has_part(p)).cloned());
        }
    }
    let mut protected = BTreeSet::new();
    for (owner, targets) in &edges {
        if !candidates.contains(owner) {
            protected.extend(targets.iter().filter(|p| candidates.contains(*p)).cloned());
        }
    }
    let mut pending: Vec<_> = protected.iter().cloned().collect();
    while let Some(owner) = pending.pop() {
        for target in edges.get(&owner).into_iter().flatten().filter(|p| candidates.contains(*p)) {
            if protected.insert(target.clone()) { pending.push(target.clone()); }
        }
    }
    let removed: BTreeSet<_> = candidates.difference(&protected).cloned().collect();
    for name in &removed {
        let rels = opc::rels_part_for(name);
        if pkg.has_part(&rels) { pkg.remove_part(&rels)?; }
        if pkg.has_part(name) { pkg.remove_part(name)?; }
    }
    let path = "[Content_Types].xml";
    let bytes = pkg.part(path)?;
    let doc = sheet::document(bytes)?;
    let edits = doc.root_element().children().filter(|n| n.attribute("PartName").is_some_and(|v| removed.contains(v.trim_start_matches('/')))).map(|n| xml::remove_element(&n.range())).collect();
    pkg.set_part(path, xml::apply_checked(bytes, edits)?)?;
    Ok(())
}

fn apply_order(pkg: &mut Package, order: &[usize]) -> DltResult<()> {
    let sheets = book_sheets(pkg)?;
    let bytes = pkg.part(BOOK)?;
    let doc = sheet::document(bytes)?;
    let root = doc.root_element();
    let container = sheet::child(root, "sheets").ok_or_else(|| invalid("missing sheets"))?;
    let tabs: Vec<_> = container.children().filter(|n| n.has_tag_name((NS, "sheet"))).collect();
    let mut edits = Vec::new();
    for (pos, tab) in tabs.iter().enumerate() {
        if let Some(&source) = order.get(pos) {
            edits.push(Splice { range: tab.range(), replacement: bytes[tabs[source].range()].to_vec() });
        } else { edits.push(xml::remove_element(&tab.range())); }
    }
    for n in doc.descendants().filter(|n| n.has_tag_name((NS, "definedName"))) {
        if let Some(value) = n.attribute("localSheetId") {
            let old: usize = value.parse().map_err(invalid)?;
            if old >= sheets.len() { return Err(invalid("defined name has invalid localSheetId")); }
            if let Some(new) = order.iter().position(|&v| v == old) {
                if new != old { edits.push(xml::set_attribute(bytes, &n.range(), "localSheetId", &new.to_string())?); }
            } else { edits.push(xml::remove_element(&n.range())); }
        }
    }
    for n in doc.descendants().filter(|n| n.has_tag_name((NS, "workbookView"))) {
        for attr in ["activeTab", "firstSheet"] {
            let old: usize = n.attribute(attr).unwrap_or("0").parse().map_err(invalid)?;
            let fallback = order.iter().position(|&v| sheets[v].1).unwrap_or(0);
            let new = order.iter().position(|&v| v == old)
                .filter(|&i| sheets[order[i]].1).unwrap_or(fallback);
            if new != old || (n.attribute(attr).is_none() && new != 0) {
                edits.push(xml::set_attribute(bytes, &n.range(), attr, &new.to_string())?);
            }
        }
    }
    pkg.set_part(BOOK, xml::apply_checked(bytes, edits)?)?;
    update_app(pkg, &order.iter().map(|&i| sheets[i].0.clone()).collect::<Vec<_>>(), &sheets)
}

fn update_app(pkg: &mut Package, names: &[String], previous: &[(String, bool)]) -> DltResult<()> {
    let path = "docProps/app.xml";
    if !pkg.has_part(path) { return Ok(()); }
    let bytes = pkg.part(path)?;
    let doc = sheet::document(bytes)?;
    let root = doc.root_element();
    let find = |name| root.children().find(|n| n.is_element() && n.tag_name().name() == name);
    let (Some(headings), Some(titles)) = (find("HeadingPairs"), find("TitlesOfParts")) else { return Ok(()) };
    let Some(hv) = headings.children().find(Node::is_element) else { return Ok(()) };
    let Some(tv) = titles.children().find(Node::is_element) else { return Ok(()) };
    let entries: Vec<_> = hv.children().filter(Node::is_element).collect();
    let title_entries: Vec<_> = tv.children().filter(Node::is_element).collect();
    let mut offset = 0usize;
    let mut selected = None;
    let mut candidates = Vec::new();
    for pair in entries.chunks_exact(2) {
        let label = pair[0].descendants().find(|n| n.is_text()).and_then(|n| n.text()).unwrap_or("");
        let count_node = pair[1].descendants().find(|n| n.is_element() && matches!(n.tag_name().name(), "i4" | "int" | "ui4")).ok_or_else(|| invalid("invalid app heading count"))?;
        let count: usize = count_node.text().unwrap_or("").parse().map_err(invalid)?;
        let end = offset.checked_add(count).ok_or_else(|| invalid("invalid app heading count"))?;
        if end > title_entries.len() { return Err(invalid("invalid app worksheet titles")); }
        if label.eq_ignore_ascii_case("Worksheets") { selected = Some((offset, count, count_node)); break; }
        if count > 0 && title_entries[offset..end].iter().all(|n| n.text().is_some_and(|text| previous.iter().any(|s| s.0 == text))) {
            candidates.push((offset, count, count_node));
        }
        offset = end;
    }
    if selected.is_none() && candidates.len() == 1 { selected = candidates.pop(); }
    let Some((offset, count, count_node)) = selected else { return Ok(()) };
    if offset + count > title_entries.len() { return Err(invalid("invalid app worksheet titles")); }
    let mut inner = String::new();
    for node in &title_entries[..offset] { inner.push_str(std::str::from_utf8(&bytes[node.range()]).map_err(invalid)?); }
    for name in names { inner.push_str(&format!("<vt:lpstr xmlns:vt=\"http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes\">{}</vt:lpstr>", xml::escape_text(name)?)); }
    for node in &title_entries[offset+count..] { inner.push_str(std::str::from_utf8(&bytes[node.range()]).map_err(invalid)?); }
    let original = &bytes[tv.range()];
    let attr = xml::set_attribute(original, &(0..original.len()), "size", &(title_entries.len() - count + names.len()).to_string())?;
    let mut replacement = xml::apply(original, vec![attr])?;
    if title_entries.is_empty() {
        let edit = xml::insert_child(&replacement, &(0..replacement.len()), None, &inner)?;
        replacement = xml::apply(&replacement, vec![edit])?;
    } else {
        let start = title_entries[0].range().start - tv.range().start;
        let end = title_entries.last().unwrap().range().end - tv.range().start;
        // The size attribute may have changed length, so find the original child sequence again.
        let children = &original[start..end];
        let position = replacement.windows(children.len()).position(|w| w == children).ok_or_else(|| invalid("invalid app title vector"))?;
        replacement.splice(position..position + children.len(), inner.bytes());
    }
    let edits = vec![Splice { range: tv.range(), replacement }, xml::set_text(bytes, &count_node.range(), &names.len().to_string())?];
    pkg.set_part(path, xml::apply_checked(bytes, edits)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_quoted_and_three_dimensional_references_without_touching_external_or_strings() {
        let sheets = [("Start".into(), true), ("Data".into(), true), ("End".into(), true)];
        let source = "SUM(Start:Data!A1,'Data:End'!B2,Data!C3,\"Data!A1\",'[book.xlsx]Data'!D4,[book.xlsx]Data!E5)";
        let renamed = rewrite_formula(source, "Data", Some("Q1 sales"), &sheets, None).0;
        assert_eq!(renamed, "SUM('Start:Q1 sales'!A1,'Q1 sales:End'!B2,'Q1 sales'!C3,\"Data!A1\",'[book.xlsx]Data'!D4,[book.xlsx]Data!E5)");
        let removed = rewrite_formula(source, "Data", None, &sheets, None).0;
        assert_eq!(removed, "SUM(Start!A1,End!B2,#REF!,\"Data!A1\",'[book.xlsx]Data'!D4,[book.xlsx]Data!E5)");
        assert_eq!(quoted("A1"), "'A1'");
        assert_eq!(quoted("R1C1"), "'R1C1'");
        assert_eq!(quoted("A0"), "'A0'");
        assert_eq!(quoted("Sheet1"), "Sheet1");
        assert_eq!(quoted("O'Brien"), "'O''Brien'");
    }

    #[test]
    fn sheet_span_rename_quotes_cell_like_names_and_preserves_cell_ranges() {
        let sheets = [("First".into(), true), ("S3".into(), true)];
        assert_eq!(rewrite_formula("SUM('First:S3'!A1)", "First", Some("S1"), &sheets, None).0, "SUM('S1:S3'!A1)");
        let sheets = [("S1".into(), true), ("S3".into(), true)];
        assert_eq!(rewrite_formula("SUM(S1:'S3'!A1)", "S1", None, &sheets, None).0, "SUM(S1:'S3'!A1)");
        assert_eq!(rewrite_formula("SUM(S1:'S3'!A1)", "S3", None, &sheets, None).0, "SUM(S1:#REF!)");
    }

    #[test]
    fn deleted_sheet_references_match_excel_serialization() {
        let sheets = [("Keep".into(), true), ("Gone".into(), true), ("Last".into(), true)];
        for (input, expected) in [
            ("Gone!D7", "#REF!"),
            ("SUM(Gone!A1:B2)+1", "SUM(#REF!)+1"),
            ("Gone!D7*2+Keep!B1", "#REF!*2+Keep!B1"),
            ("Gone!$D$2:$D$6", "#REF!"),
            ("SUM(Keep:Last!A1:B2)", "SUM(Keep:Last!A1:B2)"),
            ("SUM(Gone:Last!A1)", "SUM(Last!A1)"),
            ("SUM(Keep:Gone!A1)", "SUM(Keep!A1)"),
            ("SUM(Gone:Gone!A1)", "SUM(#REF!)"),
        ] {
            assert_eq!(rewrite_formula(input, "Gone", None, &sheets, None).0, expected);
        }
    }

    #[test]
    fn deleting_a_chart_source_clears_categories_and_scatter_x_but_preserves_unrelated_caches() {
        let mut pkg = Package::open(&blank().unwrap()).unwrap();
        insert(&mut pkg, 1, "Lost").unwrap();
        let part = "xl/charts/chart1.xml";
        pkg.set_part(part, br#"<chart xmlns="http://schemas.openxmlformats.org/drawingml/2006/chart">
            <cat><strRef><f>Lost!$A$1</f><strCache><pt idx="0"><v>old</v></pt></strCache></strRef></cat>
            <xVal><numRef><f>Lost!B1</f><numCache><pt idx="0"><v>25</v></pt></numCache></numRef></xVal>
            <yVal><numRef><f>Sheet1!C1</f><numCache><pt idx="0"><v>17</v></pt></numCache></numRef></yVal>
            </chart>"#.to_vec()).unwrap();
        remove(&mut pkg, "2").unwrap();
        let xml = std::str::from_utf8(pkg.part(part).unwrap()).unwrap();
        assert_eq!(xml.matches("<f>#REF!</f>").count(), 2);
        assert!(!xml.contains("strCache") && !xml.contains(">25<"));
        assert!(xml.contains("Sheet1!C1") && xml.contains(">17<"));
    }

}
