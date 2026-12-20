//! Excel threaded comments and the workbook's person registry.
use crate::{invalid, notes, sheet};
use designllm_contracts::{DltResult, WorkbookThread, WorkbookThreadChange, WorkbookThreadMessage};
use designllm_package::{opc, xml, Package};
use roxmltree::Node;
use std::collections::{BTreeMap, BTreeSet};

const THREAD_REL: &str = "http://schemas.microsoft.com/office/2017/10/relationships/threadedComment";
const PERSON_REL: &str = "http://schemas.microsoft.com/office/2017/10/relationships/person";
const NS: &str = "http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments";
const REV: &str = "http://schemas.microsoft.com/office/spreadsheetml/2014/revision";

fn guid() -> DltResult<String> {
    let mut b = [0u8; 16];
    getrandom::getrandom(&mut b).map_err(invalid)?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    Ok(format!("{{{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}", b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]))
}

fn child<'a, 'b>(node: Node<'a, 'b>, name: &str) -> Option<Node<'a, 'b>> {
    node.children().find(|n| n.is_element() && n.tag_name().name() == name)
}

fn people(pkg: &Package) -> DltResult<BTreeMap<String, String>> {
    let Some(part) = notes::target(pkg, "xl/workbook.xml", PERSON_REL)? else { return Ok(BTreeMap::new()) };
    let doc = sheet::document(pkg.part(&part)?)?;
    let mut people = BTreeMap::new();
    for node in doc.root_element().children().filter(|n| n.is_element() && n.tag_name().name() == "person") {
        let id = node.attribute("id").ok_or_else(|| invalid("comment person id is missing"))?.to_ascii_uppercase();
        let name = node.attribute("displayName").ok_or_else(|| invalid("comment person name is missing"))?.to_string();
        if people.insert(id, name).is_some() { return Err(invalid("duplicate comment person ids")); }
    }
    Ok(people)
}

fn add_person(pkg: &mut Package, author: &str) -> DltResult<String> {
    if author.trim().is_empty() { return Err(invalid("a comment author is required")); }
    let id = guid()?;
    let part = match notes::target(pkg, "xl/workbook.xml", PERSON_REL)? {
        Some(part) => part,
        None => notes::add_part(pkg, "xl/workbook.xml", PERSON_REL, "xl/persons/person", ".xml", "application/vnd.ms-excel.person+xml", &format!("<personList xmlns=\"{NS}\"></personList>"))?.0,
    };
    let bytes = pkg.part(&part)?.to_vec();
    let doc = sheet::document(&bytes)?;
    let root = doc.root_element();
    let before = child(root, "extLst").map(|n| n.range().start);
    let fragment = format!(r#"<person xmlns="{NS}" displayName="{}" id="{id}"/>"#, xml::escape_attr(author)?);
    pkg.set_part(&part, xml::apply_checked(&bytes, vec![xml::insert_child(&bytes, &root.range(), before, &fragment)?])?)?;
    Ok(id)
}

#[derive(Clone)]
struct Message { id: String, parent: Option<String>, cell: Option<String>, person: String, text: String, timestamp: Option<String>, resolved: bool }

fn messages(pkg: &Package, sheet_part: &str) -> DltResult<Vec<Message>> {
    let Some(part) = notes::target(pkg, sheet_part, THREAD_REL)? else { return Ok(Vec::new()) };
    let doc = sheet::document(pkg.part(&part)?)?;
    doc.root_element().children().filter(|n| n.is_element() && n.tag_name().name() == "threadedComment").map(|n| {
        Ok(Message {
            id: n.attribute("id").ok_or_else(|| invalid("threaded comment id is missing"))?.to_string(),
            parent: n.attribute("parentId").map(str::to_owned), cell: n.attribute("ref").map(str::to_owned),
            person: n.attribute("personId").ok_or_else(|| invalid("threaded comment person is missing"))?.to_string(),
            text: child(n, "text").and_then(|n| n.text()).unwrap_or("").to_string(),
            timestamp: n.attribute("dT").map(str::to_owned), resolved: matches!(n.attribute("done"), Some("1" | "true")),
        })
    }).collect()
}

fn head<'a>(all: &'a [Message], message: &'a Message) -> Option<&'a Message> {
    let mut current = message;
    let mut seen = BTreeSet::new();
    while let Some(parent) = &current.parent {
        if !seen.insert(current.id.to_ascii_uppercase()) { return None; }
        current = all.iter().find(|m| m.id.eq_ignore_ascii_case(parent))?;
    }
    Some(current)
}

pub(super) fn view(pkg: &Package, sheet_part: &str) -> DltResult<BTreeMap<String, WorkbookThread>> {
    let all = messages(pkg, sheet_part)?;
    let persons = people(pkg)?;
    let mut out: BTreeMap<String, WorkbookThread> = BTreeMap::new();
    for message in all.iter().filter(|m| m.parent.is_none()).chain(all.iter().filter(|m| m.parent.is_some())) {
        let Some(root) = head(&all, message) else { continue };
        let Some(cell) = &root.cell else { continue };
        let author = persons.get(&message.person.to_ascii_uppercase()).cloned().unwrap_or_else(|| message.person.clone());
        let thread = out.entry(cell.to_ascii_uppercase()).or_insert_with(|| WorkbookThread { resolved: root.resolved, messages: Vec::new() });
        thread.messages.push(WorkbookThreadMessage { id: message.id.clone(), author, text: message.text.clone(), timestamp: message.timestamp.clone() });
    }
    Ok(out)
}

fn fallback(pkg: &Package, sheet_part: &str, cell: &str, root_id: &str) -> DltResult<(String, std::ops::Range<usize>)> {
    let part = notes::target(pkg, sheet_part, notes::COMMENTS)?.ok_or_else(|| invalid("thread fallback is missing"))?;
    let bytes = pkg.part(&part)?;
    let doc = sheet::document(bytes)?;
    let root = doc.root_element();
    let authors: Vec<_> = child(root, "authors").ok_or_else(|| invalid("note authors are missing"))?.children().filter(|n| n.is_element() && n.tag_name().name() == "author").collect();
    let list = child(root, "commentList").ok_or_else(|| invalid("note list is missing"))?;
    if list.children().filter(|n| n.is_element() && n.tag_name().name() == "comment" && n.attribute("ref").is_some_and(|r| r.eq_ignore_ascii_case(cell))).count() > 1 {
        return Err(invalid("multiple notes occupy this cell"));
    }
    let found = list.children().find(|n| {
        n.is_element() && n.tag_name().name() == "comment" && n.attribute("ref").is_some_and(|r| r.eq_ignore_ascii_case(cell))
            && n.attribute("authorId").and_then(|v| v.parse::<usize>().ok()).and_then(|i| authors.get(i)).and_then(|n| n.text())
                .is_some_and(|author| author.eq_ignore_ascii_case(&format!("tc={root_id}")))
    }).ok_or_else(|| invalid("thread fallback is missing or does not match the thread"))?;
    Ok((part, found.range()))
}

fn update_fallback(pkg: &mut Package, sheet_part: &str, cell: &str) -> DltResult<()> {
    let threads = view(pkg, sheet_part)?;
    let thread = threads.get(cell).ok_or_else(|| invalid("thread is missing"))?;
    let first = thread.messages.first().ok_or_else(|| invalid("thread has no messages"))?;
    let (part, range) = fallback(pkg, sheet_part, cell, &first.id)?;
    let bytes = pkg.part(&part)?.to_vec();
    let doc = sheet::document(&bytes)?;
    let node = doc.descendants().find(|n| n.is_element() && n.range() == range).ok_or_else(|| invalid("thread fallback disappeared"))?;
    let old = child(node, "text").ok_or_else(|| invalid("thread fallback text is missing"))?;
    let summary = thread.messages.iter().map(|m| format!("{}: {}", m.author, m.text)).collect::<Vec<_>>().join("\n");
    let fragment = format!(r#"<text xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><t xml:space="preserve">{}</t></text>"#, xml::escape_text(&summary)?);
    pkg.set_part(&part, xml::apply_checked(&bytes, vec![xml::replace_element(&old.range(), &fragment)])?)
}

pub(super) fn apply(pkg: &mut Package, sheet_part: &str, cell: &str, change: &WorkbookThreadChange) -> DltResult<()> {
    notes::check_protection(pkg, sheet_part)?;
    let (row, col) = sheet::coordinate(cell)?;
    let all = messages(pkg, sheet_part)?;
    let mut ids = BTreeSet::new();
    if all.iter().any(|m| !ids.insert(m.id.to_ascii_uppercase())) { return Err(invalid("duplicate threaded comment ids")); }
    let roots = all.iter().filter(|m| m.parent.is_none() && m.cell.as_deref().is_some_and(|r| r.eq_ignore_ascii_case(cell))).collect::<Vec<_>>();
    if roots.len() > 1 { return Err(invalid("multiple threads occupy this cell")); }
    let root = roots.first().copied();
    if let WorkbookThreadChange::Create { author, text } = change {
        if all.iter().any(|m| m.cell.as_deref().is_some_and(|r| r.eq_ignore_ascii_case(cell))) || notes::view(pkg, sheet_part)?.contains_key(cell) {
            return Err(invalid("this cell already has a note or comment"));
        }
        let id = guid()?;
        let person = add_person(pkg, author)?;
        notes::set(pkg, sheet_part, cell, &format!("tc={id}"), &format!("{author}: {text}"))?;
        let (fallback_part, range) = fallback(pkg, sheet_part, cell, &id)?;
        let bytes = pkg.part(&fallback_part)?.to_vec();
        let edits = vec![
            xml::set_attribute(&bytes, &range, "xmlns:mc", "http://schemas.openxmlformats.org/markup-compatibility/2006")?,
            xml::set_attribute(&bytes, &range, "xmlns:xr", REV)?,
            xml::set_attribute(&bytes, &range, "mc:Ignorable", "xr")?,
            xml::set_attribute(&bytes, &range, "xr:uid", &id)?,
        ];
        pkg.set_part(&fallback_part, xml::apply_checked(&bytes, edits)?)?;
        let part = match notes::target(pkg, sheet_part, THREAD_REL)? {
            Some(part) => part,
            None => notes::add_part(pkg, sheet_part, THREAD_REL, "xl/threadedComments/threadedComment", ".xml", "application/vnd.ms-excel.threadedcomments+xml", &format!("<ThreadedComments xmlns=\"{NS}\"></ThreadedComments>"))?.0,
        };
        let bytes = pkg.part(&part)?.to_vec();
        let doc = sheet::document(&bytes)?;
        let before = child(doc.root_element(), "extLst").map(|n| n.range().start);
        let fragment = format!(r#"<threadedComment xmlns="{NS}" ref="{}" personId="{person}" id="{id}"><text>{}</text></threadedComment>"#, xml::escape_attr(cell)?, xml::escape_text(text)?);
        return pkg.set_part(&part, xml::apply_checked(&bytes, vec![xml::insert_child(&bytes, &doc.root_element().range(), before, &fragment)?])?);
    }
    let root = root.ok_or_else(|| invalid("thread does not exist"))?;
    let root_id = root.id.clone();
    if all.iter().any(|m| head(&all, m).is_some_and(|h| h.id.eq_ignore_ascii_case(&root_id))
        && m.cell.as_deref().is_some_and(|address| !address.eq_ignore_ascii_case(cell))) {
        return Err(invalid("thread messages refer to different cells"));
    }
    let (fallback_part, fallback_range) = fallback(pkg, sheet_part, cell, &root_id)?;
    let part = notes::target(pkg, sheet_part, THREAD_REL)?.ok_or_else(|| invalid("thread part is missing"))?;
    let person = match change { WorkbookThreadChange::Reply { author, .. } => Some(add_person(pkg, author)?), _ => None };
    let bytes = pkg.part(&part)?.to_vec();
    let doc = sheet::document(&bytes)?;
    let root_node = doc.root_element().children().find(|n| n.is_element() && n.attribute("id").is_some_and(|v| v.eq_ignore_ascii_case(&root_id))).ok_or_else(|| invalid("thread head is missing"))?;
    let mut delete_thread = false;
    let edit = match change {
        WorkbookThreadChange::Reply { text, .. } => {
            let id = guid()?;
            let person = person.unwrap();
            let fragment = format!(r#"<threadedComment xmlns="{NS}" ref="{}" personId="{person}" id="{id}" parentId="{}"><text>{}</text></threadedComment>"#, xml::escape_attr(cell)?, xml::escape_attr(&root_id)?, xml::escape_text(text)?);
            xml::insert_child(&bytes, &doc.root_element().range(), child(doc.root_element(), "extLst").map(|n| n.range().start), &fragment)?
        }
        WorkbookThreadChange::Resolve { resolved } => xml::set_attribute(&bytes, &root_node.range(), "done", if *resolved { "1" } else { "0" })?,
        WorkbookThreadChange::Edit { id, text } => {
            let message = all.iter().find(|m| m.id.eq_ignore_ascii_case(id) && head(&all, m).is_some_and(|h| h.id.eq_ignore_ascii_case(&root_id))).ok_or_else(|| invalid("message does not belong to this thread"))?;
            let node = doc.root_element().children().find(|n| n.attribute("id") == Some(message.id.as_str())).ok_or_else(|| invalid("message is missing"))?;
            if child(node, "mentions").is_some() { return Err(invalid("editing a message with mentions is not supported")); }
            let fragment = format!("<text xmlns=\"{NS}\">{}</text>", xml::escape_text(text)?);
            match child(node, "text") { Some(old) => xml::replace_element(&old.range(), &fragment), None => xml::insert_child(&bytes, &node.range(), node.children().find(|n| n.is_element()).map(|n| n.range().start), &fragment)? }
        }
        WorkbookThreadChange::Delete { id } => {
            let message = all.iter().find(|m| m.id.eq_ignore_ascii_case(id) && head(&all, m).is_some_and(|h| h.id.eq_ignore_ascii_case(&root_id))).ok_or_else(|| invalid("message does not belong to this thread"))?;
            if message.id.eq_ignore_ascii_case(&root_id) { delete_thread = true; xml::remove_element(&root_node.range()) }
            else {
                if all.iter().any(|m| m.parent.as_deref().is_some_and(|p| p.eq_ignore_ascii_case(&message.id))) { return Err(invalid("delete replies to this message first")); }
                let node = doc.root_element().children().find(|n| n.attribute("id") == Some(message.id.as_str())).ok_or_else(|| invalid("message is missing"))?;
                xml::remove_element(&node.range())
            }
        }
        WorkbookThreadChange::Create { .. } => unreachable!(),
    };
    let mut edits = vec![edit];
    if delete_thread {
        for message in all.iter().filter(|m| !m.id.eq_ignore_ascii_case(&root_id) && head(&all, m).is_some_and(|h| h.id.eq_ignore_ascii_case(&root_id))) {
            if let Some(node) = doc.root_element().children().find(|n| n.attribute("id") == Some(message.id.as_str())) { edits.push(xml::remove_element(&node.range())); }
        }
    }
    pkg.set_part(&part, xml::apply_checked(&bytes, edits)?)?;
    if delete_thread {
        let bytes = pkg.part(&fallback_part)?.to_vec();
        pkg.set_part(&fallback_part, xml::apply_checked(&bytes, vec![xml::remove_element(&fallback_range)])?)?;
        if let Some(vml) = notes::vml_target(pkg, sheet_part)? {
            let bytes = pkg.part(&vml)?.to_vec();
            let doc = sheet::document(&bytes)?;
            let edits = doc.descendants().filter(|n| n.is_element() && n.tag_name().name() == "shape" && notes::note_shape(*n, row, col)).map(|n| xml::remove_element(&n.range())).collect();
            pkg.set_part(&vml, xml::apply_checked(&bytes, edits)?)?;
        }
        if messages(pkg, sheet_part)?.is_empty() {
            let rels_part = opc::rels_part_for(sheet_part);
            let rels = opc::parse_rels(pkg.part(&rels_part)?)?.into_iter().filter(|r| r.rel_type != THREAD_REL).collect::<Vec<_>>();
            pkg.set_part(&rels_part, opc::rels_to_xml(&rels))?;
            pkg.remove_part(&part)?;
            let mut types = opc::ContentTypes::parse(pkg.part("[Content_Types].xml")?)?;
            types.remove_override(&part);
            pkg.set_part("[Content_Types].xml", types.to_xml())?;
        }
    } else if !matches!(change, WorkbookThreadChange::Resolve { .. }) { update_fallback(pkg, sheet_part, cell)?; }
    Ok(())
}

pub(super) fn clear_range(pkg: &mut Package, sheet_part: &str, bounds: ((i32, i32), (i32, i32))) -> DltResult<()> {
    let all = messages(pkg, sheet_part)?;
    let mut selected = Vec::new();
    for message in &all {
        if message.cell.is_none() && head(&all, message).is_none() { return Err(invalid("cannot locate an orphan threaded comment")); }
        let Some(cell) = message.cell.as_deref() else { continue };
        let (row, col) = sheet::coordinate(cell)?;
        if !(bounds.0.0..=bounds.1.0).contains(&row) || !(bounds.0.1..=bounds.1.1).contains(&col) { continue; }
        let root = head(&all, message).ok_or_else(|| invalid("cannot clear an orphan threaded comment"))?;
        if !root.cell.as_deref().is_some_and(|address| address.eq_ignore_ascii_case(cell)) {
            return Err(invalid("thread messages refer to different cells"));
        }
        if root.parent.is_none() && !selected.iter().any(|(id, _): &(String, String)| id.eq_ignore_ascii_case(&root.id)) {
            let address = root.cell.clone().ok_or_else(|| invalid("thread head has no cell"))?;
            selected.push((root.id.clone(), address));
        }
    }
    for (id, cell) in selected { apply(pkg, sheet_part, &cell, &WorkbookThreadChange::Delete { id })?; }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Package, String) {
        let mut pkg = Package::open(&crate::blank().unwrap()).unwrap();
        let part = sheet::parts(&pkg).unwrap().remove(0);
        notes::set(&mut pkg, &part, "A1", "Note author", "independent note").unwrap();
        apply(&mut pkg, &part, "B2", &WorkbookThreadChange::Create { author: "Alice".into(), text: "First message".into() }).unwrap();
        apply(&mut pkg, &part, "B2", &WorkbookThreadChange::Reply { author: "Bob".into(), text: "Reply & detail".into() }).unwrap();
        (pkg, part)
    }

    #[test]
    fn threaded_comments_create_reply_edit_resolve_delete_and_reopen() {
        let (mut pkg, part) = fixture();
        let report = opc::verify(&pkg, &[
            (THREAD_REL, "application/vnd.ms-excel.threadedcomments+xml"),
            (PERSON_REL, "application/vnd.ms-excel.person+xml"),
            (notes::COMMENTS, "application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml"),
        ]);
        assert!(report.is_clean(), "{:?}", report.errors);
        let thread = &view(&pkg, &part).unwrap()["B2"];
        assert_eq!(thread.messages.iter().map(|m| m.author.as_str()).collect::<Vec<_>>(), ["Alice", "Bob"]);
        let reply = thread.messages[1].id.clone();
        apply(&mut pkg, &part, "B2", &WorkbookThreadChange::Edit { id: reply.clone(), text: "changed <reply>".into() }).unwrap();
        apply(&mut pkg, &part, "B2", &WorkbookThreadChange::Resolve { resolved: true }).unwrap();
        let reopened = Package::open(&pkg.encode().unwrap()).unwrap();
        let thread = &view(&reopened, &part).unwrap()["B2"];
        assert!(thread.resolved);
        assert_eq!(thread.messages[1].text, "changed <reply>");
        assert_eq!(notes::view(&reopened, &part).unwrap()["A1"].text, "independent note");
        apply(&mut pkg, &part, "B2", &WorkbookThreadChange::Delete { id: reply }).unwrap();
        let root = view(&pkg, &part).unwrap()["B2"].messages[0].id.clone();
        apply(&mut pkg, &part, "B2", &WorkbookThreadChange::Delete { id: root }).unwrap();
        assert!(view(&pkg, &part).unwrap().is_empty());
        assert_eq!(notes::view(&pkg, &part).unwrap()["A1"].text, "independent note");
    }

    #[test]
    fn threaded_comments_reject_a_reply_pointing_to_another_cell() {
        let (mut pkg, part) = fixture();
        let thread = view(&pkg, &part).unwrap()["B2"].clone();
        let path = notes::target(&pkg, &part, THREAD_REL).unwrap().unwrap();
        let bytes = pkg.part(&path).unwrap().to_vec();
        let doc = sheet::document(&bytes).unwrap();
        let reply = doc.descendants().find(|n| n.attribute("id") == Some(thread.messages[1].id.as_str())).unwrap();
        let changed = xml::apply_checked(&bytes, vec![xml::set_attribute(&bytes, &reply.range(), "ref", "A1").unwrap()]).unwrap();
        pkg.set_part(&path, changed).unwrap();
        let before = pkg.encode().unwrap();
        assert!(apply(&mut pkg, &part, "B2", &WorkbookThreadChange::Delete { id: thread.messages[0].id.clone() }).is_err());
        assert!(clear_range(&mut pkg, &part, ((1, 1), (1, 1))).is_err());
        assert_eq!(pkg.encode().unwrap(), before);
    }

    #[test]
    #[ignore = "writes an Excel interoperability fixture"]
    fn threaded_comments_excel_fixture() {
        let (pkg, _) = fixture();
        let out = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../target/agile/x5/fixtures"));
        std::fs::create_dir_all(out).unwrap();
        std::fs::write(out.join("threaded_generated.xlsx"), pkg.encode().unwrap()).unwrap();
    }
}
