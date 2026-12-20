//! Data-bound content controls. A control with `w:dataBinding` shows the value of an XML node in another part of
//! the package (the core properties, the extended properties, or a custom XML item). Word fills the control from
//! that node when it opens the file and writes an edit of the control back to it, so an edit that changes only the
//! control's paragraphs is lost on the next open. The save writes the control's new text into the node; a binding
//! whose node cannot be found safely is dropped from the control instead.

use std::collections::BTreeMap;
use std::ops::Range;

use designllm_contracts::DltResult;
use designllm_package::opc;
use designllm_package::xml::{self as bx, Splice};
use designllm_package::Package;
use roxmltree::Node;

use crate::tree::{elements, is_w, w_attr, Tree};

/// Store item id of the core properties part (ECMA-376 Part 1, 22.2), which Word's built-in property controls name.
const CORE_PROPERTIES_ITEM: &str = "{6C3C8BC8-F283-45AE-878A-BAB7291924A1}";
/// Store item id of the extended (application) properties part.
const EXTENDED_PROPERTIES_ITEM: &str = "{6668398D-A668-4E3E-A5EB-62B293D839F1}";
const REL_CORE_PROPERTIES: &str = "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties";
const REL_EXTENDED_PROPERTIES: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties";
const NS_DATASTORE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/customXml";

/// Where a control's bound value lives: the part and the byte range of the bound element in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BoundNode {
    pub part: String,
    pub element: Range<usize>,
}

/// The bound node of every data-bound content control among `controls` (paths of `w:sdt` elements of `doc_bytes`),
/// or `None` for a binding whose node cannot be found with a simple path of element steps.
pub(crate) fn resolve_controls<'p>(
    package: &Package,
    doc_bytes: &[u8],
    controls: impl IntoIterator<Item = &'p Vec<usize>>,
) -> DltResult<BTreeMap<Vec<usize>, Option<BoundNode>>> {
    let mut out = BTreeMap::new();
    if !contains(doc_bytes, b"dataBinding") {
        return Ok(out);
    }
    let tree = Tree::parse(doc_bytes)?;
    for path in controls {
        let Some(sdt) = node_at(tree.root(), path) else { continue };
        let Some(binding) = data_binding(sdt) else { continue };
        let store = w_attr(binding, "storeItemID").unwrap_or_default();
        let xpath = w_attr(binding, "xpath").unwrap_or_default();
        let prefixes = prefix_mappings(w_attr(binding, "prefixMappings").unwrap_or_default());
        let bound = store_part(package, store)?.and_then(|part| {
            let bytes = package.part(&part).ok()?;
            let element = find_element(bytes, xpath, &prefixes)?;
            Some(BoundNode { part, element })
        });
        out.insert(path.clone(), bound);
    }
    Ok(out)
}

/// The parts that data-bound controls of `doc_bytes` name: a save may write their values.
pub(crate) fn bound_parts(package: &Package, doc_bytes: &[u8]) -> DltResult<Vec<String>> {
    if !contains(doc_bytes, b"dataBinding") {
        return Ok(Vec::new());
    }
    let tree = Tree::parse(doc_bytes)?;
    let mut parts = Vec::new();
    for binding in tree.root().descendants().filter(|n| is_w(*n, "dataBinding")) {
        if let Some(part) = store_part(package, w_attr(binding, "storeItemID").unwrap_or_default())? {
            if !parts.contains(&part) {
                parts.push(part);
            }
        }
    }
    Ok(parts)
}

/// The text Word shows in the paragraph of each data-bound plain-text control (`w:text`) of the document `root` that holds one
/// paragraph, by the paragraph's path: the value of the bound node, which Word puts in place of the control's content when it
/// opens the file (an empty value shows an empty paragraph; bugs/docx-data-bound-control-edit-lost.md). Only the core and
/// extended properties and Word's `customXml/itemN.xml` items are read here, through `read_part`; a control whose node is not
/// found keeps its content.
pub(crate) fn shown_values(root: Node<'_, '_>, read_part: &dyn Fn(&str) -> Option<Vec<u8>>) -> BTreeMap<Vec<usize>, String> {
    let mut out = BTreeMap::new();
    let mut parts: BTreeMap<String, Option<Vec<u8>>> = BTreeMap::new();
    fn walk<'a, 'i>(node: Node<'a, 'i>, path: &mut Vec<usize>, found: &mut Vec<(Vec<usize>, Node<'a, 'i>)>) {
        for (index, child) in elements(node).into_iter().enumerate() {
            path.push(index);
            if is_w(child, "sdt") {
                found.push((path.clone(), child));
            }
            walk(child, path, found);
            path.pop();
        }
    }
    let mut controls = Vec::new();
    walk(root, &mut Vec::new(), &mut controls);
    for (path, sdt) in controls {
        let Some(binding) = data_binding(sdt) else { continue };
        let plain = elements(sdt).into_iter().find(|c| is_w(*c, "sdtPr")).is_some_and(|pr| elements(pr).into_iter().any(|c| is_w(c, "text")));
        let Some((content_index, content)) = elements(sdt).into_iter().enumerate().find(|(_, c)| is_w(*c, "sdtContent")) else { continue };
        let kids = elements(content);
        let [paragraph] = kids.as_slice() else { continue };
        if !plain || !is_w(*paragraph, "p") {
            continue;
        }
        let store = w_attr(binding, "storeItemID").unwrap_or_default().trim().to_ascii_uppercase();
        let Some(name) = store_part_named(&store, read_part) else { continue };
        let Some(bytes) = parts.entry(name.clone()).or_insert_with(|| read_part(&name)).as_deref() else { continue };
        let prefixes = prefix_mappings(w_attr(binding, "prefixMappings").unwrap_or_default());
        let Some(range) = find_element(bytes, w_attr(binding, "xpath").unwrap_or_default(), &prefixes) else { continue };
        let Ok(tree) = Tree::parse(bytes) else { continue };
        let Some(node) = tree.root().descendants().find(|n| n.is_element() && tree.span(*n) == range) else { continue };
        let text: String = node.children().filter_map(|c| c.text()).collect();
        // An empty value with the placeholder showing (`w:showingPlcHdr`): the content is the placeholder Word shows.
        let placeholder = elements(sdt).into_iter().find(|c| is_w(*c, "sdtPr")).is_some_and(|pr| elements(pr).into_iter().any(|c| is_w(c, "showingPlcHdr")));
        if text.is_empty() && placeholder {
            continue;
        }
        let mut paragraph_path = path;
        paragraph_path.extend([content_index, 0]);
        out.insert(paragraph_path, text);
    }
    out
}

/// The part a store item id names, found through `read_part` alone ([`shown_values`]).
fn store_part_named(store: &str, read_part: &dyn Fn(&str) -> Option<Vec<u8>>) -> Option<String> {
    for (id, rel_type) in [(CORE_PROPERTIES_ITEM, REL_CORE_PROPERTIES), (EXTENDED_PROPERTIES_ITEM, REL_EXTENDED_PROPERTIES)] {
        if store == id {
            let rels = opc::parse_rels(&read_part("_rels/.rels")?).ok()?;
            return rels.iter().find(|r| r.rel_type == rel_type && !r.external).and_then(|r| opc::resolve_target("", &r.target).ok());
        }
    }
    for n in 1..=64 {
        let Some(props) = read_part(&format!("customXml/itemProps{n}.xml")) else { break };
        let Ok(text) = std::str::from_utf8(&props) else { continue };
        let Ok(doc) = roxmltree::Document::parse(text) else { continue };
        let root = doc.root_element();
        if root.attribute((NS_DATASTORE, "itemID")).is_some_and(|id| id.trim().to_ascii_uppercase() == store) {
            return Some(format!("customXml/item{n}.xml"));
        }
    }
    None
}

/// The `w:dataBinding` of a content control.
pub(crate) fn data_binding<'a, 'input>(sdt: Node<'a, 'input>) -> Option<Node<'a, 'input>> {
    let pr = elements(sdt).into_iter().find(|c| is_w(*c, "sdtPr"))?;
    elements(pr).into_iter().find(|c| is_w(*c, "dataBinding"))
}

/// `bytes` with the text content of each bound element replaced. Every element is one with no element children.
pub(crate) fn write_values(bytes: &[u8], values: &[(Range<usize>, String)]) -> DltResult<Vec<u8>> {
    let mut splices = Vec::new();
    for (element, text) in values {
        let raw = &bytes[element.clone()];
        let head_end = bx::start_tag_end(bytes, element.start)?;
        let head = &bytes[element.start..head_end];
        let name_end = head[1..].iter().position(|b| b.is_ascii_whitespace() || *b == b'/' || *b == b'>').map_or(head.len(), |i| i + 1);
        let qname = std::str::from_utf8(&head[1..name_end]).map_err(|e| bx_error(e.to_string()))?;
        let open = if raw.ends_with(b"/>") && head_end == element.end { format!("{}>", std::str::from_utf8(&head[..head.len() - 2]).map_err(|e| bx_error(e.to_string()))?) } else { std::str::from_utf8(head).map_err(|e| bx_error(e.to_string()))?.to_string() };
        let replacement = format!("{open}{}</{qname}>", bx::escape_text(text)?);
        splices.push(Splice { range: element.clone(), replacement: replacement.into_bytes() });
    }
    bx::apply(bytes, splices)
}

fn bx_error(message: String) -> designllm_contracts::DltError {
    designllm_contracts::DltError::invalid(format!("bound XML part: {message}"))
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn node_at<'a, 'input>(root: Node<'a, 'input>, path: &[usize]) -> Option<Node<'a, 'input>> {
    let mut node = root;
    for index in path {
        node = elements(node).into_iter().nth(*index)?;
    }
    Some(node)
}

/// `xmlns:ns0='uri' xmlns:ns1="uri"` as (prefix, uri) pairs.
fn prefix_mappings(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("xmlns:") {
        rest = &rest[start + 6..];
        let Some(eq) = rest.find('=') else { break };
        let prefix = rest[..eq].trim().to_string();
        rest = rest[eq + 1..].trim_start();
        let Some(quote) = rest.chars().next().filter(|c| *c == '\'' || *c == '"') else { break };
        let Some(end) = rest[1..].find(quote) else { break };
        out.push((prefix, rest[1..1 + end].to_string()));
        rest = &rest[1 + end + 1..];
    }
    out
}

/// The part that a store item id names: the core or extended properties, or the custom XML item whose properties
/// part carries the id.
fn store_part(package: &Package, store: &str) -> DltResult<Option<String>> {
    let wanted = store.trim().to_ascii_uppercase();
    if wanted.is_empty() {
        return Ok(None);
    }
    let root_rels = || -> DltResult<Vec<opc::Relationship>> {
        if package.has_part("_rels/.rels") { opc::parse_rels(package.part("_rels/.rels")?) } else { Ok(Vec::new()) }
    };
    for (id, rel_type) in [(CORE_PROPERTIES_ITEM, REL_CORE_PROPERTIES), (EXTENDED_PROPERTIES_ITEM, REL_EXTENDED_PROPERTIES)] {
        if wanted == id {
            let part = root_rels()?
                .iter()
                .find(|r| r.rel_type == rel_type && !r.external)
                .and_then(|r| opc::resolve_target("", &r.target).ok())
                .filter(|name| package.has_part(name));
            return Ok(part);
        }
    }
    let names = package.names();
    for props in names.iter().filter(|n| n.ends_with(".xml") && !n.ends_with(".rels")) {
        let bytes = package.part(props)?;
        if !contains(bytes, b"datastoreItem") {
            continue;
        }
        let Ok(text) = std::str::from_utf8(bytes) else { continue };
        let Ok(doc) = roxmltree::Document::parse(text) else { continue };
        let root = doc.root_element();
        if root.tag_name().namespace() != Some(NS_DATASTORE) || root.tag_name().name() != "datastoreItem" {
            continue;
        }
        let id = root.attribute((NS_DATASTORE, "itemID")).unwrap_or_default().trim().to_ascii_uppercase();
        if id != wanted {
            continue;
        }
        // The item is the part whose relationships target these properties.
        for item in names.iter().filter(|n| n.ends_with(".xml") && *n != props) {
            let rels = opc::rels_part_for(item);
            if !package.has_part(&rels) {
                continue;
            }
            let targets = opc::parse_rels(package.part(&rels)?)?;
            if targets.iter().any(|r| !r.external && opc::resolve_target(item, &r.target).ok().as_deref() == Some(props.as_str())) {
                return Ok(Some(item.clone()));
            }
        }
        return Ok(None);
    }
    Ok(None)
}

/// The element that `xpath` selects in `bytes`, when the path is a chain of element steps (`/p:name[n]`, the
/// position optional) from the root and the element holds text only.
fn find_element(bytes: &[u8], xpath: &str, prefixes: &[(String, String)]) -> Option<Range<usize>> {
    let tree = Tree::parse(bytes).ok()?;
    let steps: Vec<&str> = xpath.trim().strip_prefix('/')?.split('/').collect();
    let mut current: Option<Node<'_, '_>> = None;
    for step in steps {
        let (name, position) = match step.find('[') {
            Some(open) => {
                let index = step[open + 1..].strip_suffix(']')?.trim().parse::<usize>().ok().filter(|n| *n >= 1)?;
                (&step[..open], index)
            }
            None => (step, 1),
        };
        let (namespace, local) = match name.split_once(':') {
            Some((prefix, local)) => (Some(prefixes.iter().find(|(p, _)| p == prefix)?.1.as_str()), local),
            None => (None, name),
        };
        if local.is_empty() || !local.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == '.') {
            return None;
        }
        let matches = |n: &Node<'_, '_>| n.is_element() && n.tag_name().name() == local && n.tag_name().namespace() == namespace;
        current = Some(match current {
            None => {
                let root = tree.root();
                if position != 1 || !matches(&root) {
                    return None;
                }
                root
            }
            Some(parent) => parent.children().filter(matches).nth(position - 1)?,
        });
    }
    let element = current?;
    if element.children().any(|c| c.is_element()) {
        return None;
    }
    Some(tree.span(element))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CORE: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>T</dc:title><dc:subject/></cp:coreProperties>"#;

    fn prefixes() -> Vec<(String, String)> {
        prefix_mappings("xmlns:ns0='http://schemas.openxmlformats.org/package/2006/metadata/core-properties' xmlns:ns1='http://purl.org/dc/elements/1.1/'")
    }

    #[test]
    fn a_bound_element_is_found_by_its_element_steps_and_its_text_replaced() {
        let element = find_element(CORE.as_bytes(), "/ns0:coreProperties[1]/ns1:subject[1]", &prefixes()).expect("found");
        let written = write_values(CORE.as_bytes(), &[(element, "A & B".to_string())]).unwrap();
        assert!(String::from_utf8(written).unwrap().contains("<dc:subject>A &amp; B</dc:subject>"));
        let title = find_element(CORE.as_bytes(), "/ns0:coreProperties/ns1:title", &prefixes()).expect("found");
        let written = write_values(CORE.as_bytes(), &[(title, "새 제목".to_string())]).unwrap();
        assert!(String::from_utf8(written).unwrap().contains("<dc:title>새 제목</dc:title>"));
    }

    #[test]
    fn a_path_with_predicates_or_an_unknown_prefix_is_not_resolved() {
        assert!(find_element(CORE.as_bytes(), "/ns0:coreProperties[1]/ns1:subject[@a='1']", &prefixes()).is_none());
        assert!(find_element(CORE.as_bytes(), "/ns0:coreProperties[1]/ns9:subject[1]", &prefixes()).is_none());
        assert!(find_element(CORE.as_bytes(), "/ns0:coreProperties[1]", &prefixes()).is_none(), "an element with children is not a value");
    }
}
