//! Split a section only between distinct paragraph hosts. Keep their XML and the original paper settings.
use super::*;
use crate::header::{child_el, child_els, is_el};
use crate::package::{CONTAINER_RDF, CONTENT_HPF};
use crate::section::{leading_section_head, section_id};
use crate::xmlx::{NS_HP, NS_OPF};

pub(super) fn split(package: &Package, before: &mut Loaded, id: &str, index: usize) -> DltResult<Outcome> {
    let s = before.sections.iter().position(|sec| sec.id == id).ok_or_else(|| not_found("section", id))?;
    let section = &before.sections[s];
    let count = before.sections.len();
    let part = |n| format!("Contents/section{n}.xml");
    if before.sections.iter().enumerate().any(|(i, sec)| sec.part != part(i)) {
        return Err(diag::unsupported("section files must be numbered consecutively from zero"));
    }
    if index == 0 || index >= section.blocks.len() {
        return Err(DltError::invalid("a section break needs blocks on both sides"));
    }
    let xml = Xml::parse(utf8_part(package, &section.part)?).map_err(diag::malformed)?;
    let root = xml.doc.root_element();
    let host = |i: usize| xml.node(section.blocks[i].host_key()).filter(|p| is_el(*p, NS_HP, "p") && p.parent_element() == Some(root))
        .ok_or_else(|| diag::unsupported("a section break needs a top-level paragraph"));
    let target = host(index)?;
    if section.blocks[index - 1].host_key() == section.blocks[index].host_key() {
        return Err(diag::unsupported("a section break would split one paragraph's objects"));
    }
    let (head, _) = leading_section_head(host(0)?)
        .filter(|_| root.descendants().filter(|n| is_el(*n, NS_HP, "secPr")).count() == 1)
        .ok_or_else(|| diag::unsupported("expected one leading section definition"))?;
    let mut definition = xml.raw(head).to_string();
    // A column zone can start midway through the section. Carry the last active definition only.
    let columns = child_els(root, NS_HP, "p").into_iter().take_while(|p| p.range().start <= target.range().start)
        .flat_map(crate::stories::paragraph_controls).filter(|(node, _)| is_el(*node, NS_HP, "colPr")).last();
    if let Some((_, ctrl)) = columns.filter(|(_, ctrl)| ctrl.range().start < target.range().start) {
        if ctrl.children().filter(|n| n.is_element()).count() != 1 {
            return Err(diag::unsupported("the column control contains other objects"));
        }
        definition.push_str(xml.raw(ctrl));
    }
    let run = child_el(target, NS_HP, "run").ok_or_else(|| diag::unsupported("a new section needs a run for its definition"))?;
    let cut = target.range().start;
    let end = xml.close_tag_start(root).ok_or_else(|| diag::malformed("unclosed section"))?;
    let mut right = Edits::default();
    right.remove((xml.start_tag_end(root) + 1, cut));
    let (span, start, stop) = edits::open(&xml, run);
    right.replace(span, format!("{start}{definition}{stop}"));
    for block in &section.blocks[index..] {
        for key in cache_keys(block) {
            if let Some(cache) = xml.node(&key) { right.drop_unless_covered(xml.span(cache)); }
        }
    }
    let left = format!("{}{}", &xml.src[..cut], &xml.src[end..]);
    let mut parts = vec![(part(s), left.into_bytes()), (part(s + 1), right.apply(&xml)?)];
    for i in s + 1..count {
        parts.push((part(i + 1), package.part(&part(i))?.to_vec()));
    }
    // Opaque regions move with their hosts. They still have to pass the same byte checks after the split.
    for region in &mut before.regions {
        if let Some(i) = package::section_index(&region.part).map(|n| n as usize) {
            if i > s || i == s && xml.node(&region.anchor).is_some_and(|n| n.range().start >= cut) {
                region.part = part(i + 1);
            }
        }
    }
    let header = Xml::parse(utf8_part(package, HEADER)?).map_err(diag::malformed)?;
    let mut edits = Edits::default();
    edits.attr(&header, header.doc.root_element(), "secCnt", count + 1)?;
    parts.push((HEADER.into(), edits.apply(&header)?));
    let name = part(count);
    let item = format!("section{count}");
    let hpf = Xml::parse(utf8_part(package, CONTENT_HPF)?).map_err(diag::malformed)?;
    let manifest = &before.manifest;
    if manifest.items.iter().any(|i| i.id == item || i.href == name) {
        return Err(diag::unsupported("the new section already has a manifest entry"));
    }
    let last = manifest.items.iter().find(|i| i.href == part(count - 1)).ok_or_else(|| diag::malformed("missing section manifest entry"))?;
    let entry = hpf.node(&last.key).ok_or_else(|| diag::malformed("missing section item"))?;
    let spine = child_el(hpf.doc.root_element(), NS_OPF, "spine").ok_or_else(|| diag::malformed("missing spine"))?;
    let reference = child_els(spine, NS_OPF, "itemref").into_iter().find(|n| n.attribute("idref") == Some(last.id.as_str()))
        .ok_or_else(|| diag::malformed("missing section reference"))?;
    let mut edits = Edits::default();
    edits.insert(entry.range().end, format!(r#"<opf:item id="{item}" href="{name}" media-type="application/xml"/>"#));
    edits.insert(reference.range().end, format!(r#"<opf:itemref idref="{item}" linear="yes"/>"#));
    parts.push((CONTENT_HPF.into(), edits.apply(&hpf)?));
    if package.has_part(CONTAINER_RDF) {
        let rdf = Xml::parse(utf8_part(package, CONTAINER_RDF)?).map_err(diag::malformed)?;
        let mut edits = Edits::default();
        let first = part(0);
        for node in rdf.doc.root_element().children().filter(|n| n.is_element()) {
            if node.descendants().any(|n| n.attributes().any(|a| a.value() == first)) {
                edits.insert(node.range().end, rdf.raw(node).replace(&first, &name));
            }
        }
        if !edits.is_empty() { parts.push((CONTAINER_RDF.into(), edits.apply(&rdf)?)); }
    }
    let new_id = if s + 1 == count { section_id(&name) } else { new_id() };
    let first = &mut before.flow.sections[s];
    let second = designllm_contracts::Section { id: new_id.clone(), setup: first.setup.clone(), blocks: first.blocks.split_off(index) };
    before.flow.sections.insert(s + 1, second);
    Ok(Outcome { parts, changed: vec![new_id, id.to_owned()], ..Default::default() })
}
