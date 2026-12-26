//! Replies to a comment and its 완료 state (record 493), as Word 16 keeps them (measured, docs/office/word-review-model.md 2.5,
//! 2.6 and 7):
//!
//! - A reply is a `w:comment` of its own, whose range and reference stand inside and after those of the comment it answers.
//!   `commentsExtended.xml` links the two by the `w14:paraId` of their last paragraphs (`w15:commentEx w15:paraIdParent`). A
//!   thread has one level: a reply to a reply is a reply to the thread's first comment.
//! - 완료 is `w15:done` of the comment's own `w15:commentEx`; one comment's state does not change another's.
//! - Deleting the first comment of a thread deletes the thread (`Comment.DeleteRecursively`), deleting a reply that reply only.
//!
//! `commentsExtended.xml` and the paragraph ids are made when the document has none, as Word makes them;
//! `commentsIds.xml` and `commentsExtensible.xml` take the reply's entry when the document has them.

use std::collections::BTreeSet;

use designllm_contracts::{DltError, DltResult, ErrorCode};
use designllm_package::opc::{self, ContentTypes, Relationship, CONTENT_TYPES_PART};
use designllm_package::xml as bx;
use designllm_package::Package;
use roxmltree::Node;

use crate::footnote;
use crate::guard;
use crate::review::{self, NewComment};
use crate::styles::StyleTable;
use crate::tree::{elements, is_w, w_attr, StartTag, Tree, NS_W14};
use crate::write;

const NS_MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
const CT_COMMENTS_EXTENDED: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.commentsExtended+xml";

/// A comment as the comments part and `commentsExtended.xml` hold it.
pub(crate) struct Comment {
    pub(crate) id: String,
    /// The `w14:paraId` of its last paragraph.
    para_id: Option<String>,
    /// The `w:id` of the comment it answers.
    pub(crate) parent: Option<String>,
    pub(crate) done: bool,
}

/// The value of the attribute `local` of `node` in any namespace.
fn local_attr<'a>(node: Node<'a, '_>, local: &str) -> Option<&'a str> {
    node.attributes().find(|attribute| attribute.name() == local).map(|attribute| attribute.value())
}

fn is_true(value: &str) -> bool {
    matches!(value, "1" | "true" | "on")
}

fn part_of(package: &Package, rels: &[Relationship], doc_part: &str, kind: &str) -> Option<String> {
    write::related_part(rels, doc_part, kind).filter(|name| package.has_part(name))
}

fn last_paragraph<'t, 'i>(comment: Node<'t, 'i>) -> Option<Node<'t, 'i>> {
    elements(comment).into_iter().rfind(|p| is_w(*p, "p"))
}

/// The comments of the document, in the order of the comments part.
pub(crate) fn comments(package: &Package, rels: &[Relationship], doc_part: &str) -> DltResult<Vec<Comment>> {
    let Some(name) = part_of(package, rels, doc_part, write::REL_COMMENTS) else { return Ok(Vec::new()) };
    let tree = Tree::parse(package.part(&name)?)?;
    let mut out: Vec<Comment> = elements(tree.root())
        .into_iter()
        .filter(|node| is_w(*node, "comment"))
        .filter_map(|node| {
            let para_id = last_paragraph(node).and_then(|p| local_attr(p, "paraId")).map(str::to_string);
            Some(Comment { id: w_attr(node, "id")?.to_string(), para_id, parent: None, done: false })
        })
        .collect();
    let Some(extended) = part_of(package, rels, doc_part, write::REL_COMMENTS_EXTENDED) else { return Ok(out) };
    let tree = Tree::parse(package.part(&extended)?)?;
    for entry in elements(tree.root()) {
        let Some(para_id) = local_attr(entry, "paraId") else { continue };
        let parent = local_attr(entry, "paraIdParent").and_then(|parent| out.iter().find(|c| c.para_id.as_deref() == Some(parent))).map(|c| c.id.clone());
        if let Some(comment) = out.iter_mut().find(|c| c.para_id.as_deref() == Some(para_id)) {
            comment.parent = parent.filter(|parent| *parent != comment.id);
            comment.done = local_attr(entry, "done").is_some_and(is_true);
        }
    }
    Ok(out)
}

fn not_found(id: &str) -> DltError {
    let mut error = DltError::new(ErrorCode::NotFound, format!("comment {id} was not found in the document"));
    error.affected_ids = vec![id.to_string()];
    error
}

/// The first comment of the thread `id` is in.
fn first_of_thread<'c>(all: &'c [Comment], id: &str) -> DltResult<&'c Comment> {
    let find = |id: &str| all.iter().find(|c| c.id == id);
    let mut at = find(id).ok_or_else(|| not_found(id))?;
    // A file may link comments in a circle: no chain is longer than the list.
    for _ in 0..all.len() {
        match at.parent.as_deref().and_then(find) {
            Some(parent) => at = parent,
            None => return Ok(at),
        }
    }
    Err(DltError::unsupported("the document's comments answer each other in a circle"))
}

/// Comment `id` and every reply below it.
pub(crate) fn with_replies(all: &[Comment], id: &str) -> DltResult<BTreeSet<String>> {
    if !all.iter().any(|c| c.id == id) {
        return Err(not_found(id));
    }
    let mut out = BTreeSet::from([id.to_string()]);
    loop {
        let more: Vec<String> = all.iter().filter(|c| !out.contains(&c.id) && c.parent.as_ref().is_some_and(|p| out.contains(p))).map(|c| c.id.clone()).collect();
        if more.is_empty() {
            return Ok(out);
        }
        out.extend(more);
    }
}

/// The start tag of `node` with `edit` applied, as a splice.
fn edit_start_tag(tree: &Tree<'_>, node: Node<'_, '_>, edit: impl FnOnce(&mut StartTag) -> DltResult<()>) -> DltResult<bx::Splice> {
    let range = tree.start_tag(&tree.span(node))?;
    let mut tag = StartTag::parse(tree.raw(&range))?;
    edit(&mut tag)?;
    Ok(bx::Splice { range, replacement: tag.render().into_bytes() })
}

/// Gives the last paragraph of each comment `ids` a `w14:paraId` when it has none, declaring the namespace on the part's root as
/// Word does.
fn give_para_ids(package: &mut Package, name: &str, parts: &[String], ids: &[&str]) -> DltResult<()> {
    let bytes = package.part(name)?.to_vec();
    let tree = Tree::parse(&bytes)?;
    let root = tree.root();
    let without: Vec<Node<'_, '_>> = elements(root)
        .into_iter()
        .filter(|node| is_w(*node, "comment") && w_attr(*node, "id").is_some_and(|id| ids.contains(&id)))
        .map(|node| last_paragraph(node).ok_or_else(|| DltError::unsupported("a comment without a paragraph")))
        .collect::<DltResult<Vec<_>>>()?
        .into_iter()
        .filter(|p| p.attribute((NS_W14, "paraId")).is_none())
        .collect();
    if without.is_empty() {
        return Ok(());
    }
    let mut taken = BTreeSet::new();
    for part in parts {
        let tree = Tree::parse(package.part(part)?)?;
        taken.extend(tree.root().descendants().filter_map(|n| n.attribute((NS_W14, "paraId")).map(str::to_string)));
    }
    let mut splices = Vec::new();
    match root.lookup_namespace_uri(Some("w14")) {
        Some(NS_W14) => {}
        Some(_) => return Err(DltError::unsupported("the comments part uses the prefix w14 for another namespace")),
        None => splices.push(edit_start_tag(&tree, root, |tag| {
            tag.set("xmlns:w14", NS_W14)?;
            // `mc:Ignorable` lets a reader that does not know the namespace pass over it.
            match root.lookup_prefix(NS_MC).map(str::to_string) {
                Some(mc) => {
                    let ignorable = format!("{mc}:Ignorable");
                    let listed = tag.get(&ignorable).unwrap_or_default().to_string();
                    tag.set(&ignorable, format!("{listed} w14").trim())
                }
                None if root.lookup_namespace_uri(Some("mc")).is_none() => {
                    tag.set("xmlns:mc", NS_MC)?;
                    tag.set("mc:Ignorable", "w14")
                }
                None => Ok(()),
            }
        })?),
    }
    for paragraph in without {
        splices.push(edit_start_tag(&tree, paragraph, |tag| {
            tag.set("w14:paraId", &review::fresh_hex_id(&mut taken))?;
            tag.set("w14:textId", "77777777")
        })?);
    }
    package.set_part(name, bx::apply_checked(&bytes, splices)?)
}

/// `commentsExtended.xml` with an entry for each paragraph id of `para_ids`; the part is made when the document has none.
/// Returns its name and the prefix it gives its namespace.
fn extended_part(package: &mut Package, rels: &mut Vec<Relationship>, doc_part: &str, para_ids: &[String]) -> DltResult<(String, String)> {
    let name = match part_of(package, rels, doc_part, write::REL_COMMENTS_EXTENDED) {
        Some(name) => name,
        None => {
            let folder = doc_part.rsplit_once('/').map(|(folder, _)| format!("{folder}/")).unwrap_or_default();
            let name = format!("{folder}commentsExtended.xml");
            if package.has_part(&name) {
                return Err(DltError::unsupported(format!("the package has a part {name} that the document does not relate")));
            }
            let part = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n<w15:commentsEx xmlns:mc=\"{NS_MC}\" xmlns:w15=\"{}\" mc:Ignorable=\"w15\"></w15:commentsEx>",
                review::NS_W15
            );
            package.set_part(&name, part.into_bytes())?;
            rels.push(Relationship {
                id: opc::next_rel_id(rels),
                rel_type: write::REL_COMMENTS_EXTENDED.to_string(),
                target: "commentsExtended.xml".to_string(),
                external: false,
            });
            package.set_part(&opc::rels_part_for(doc_part), opc::rels_to_xml(rels))?;
            let mut types = ContentTypes::parse(package.part(CONTENT_TYPES_PART)?)?;
            types.set_override(&format!("/{name}"), CT_COMMENTS_EXTENDED);
            package.set_part(CONTENT_TYPES_PART, types.to_xml())?;
            name
        }
    };
    let bytes = package.part(&name)?.to_vec();
    let (prefix, missing) = {
        let tree = Tree::parse(&bytes)?;
        let prefix = tree.root().lookup_prefix(review::NS_W15).filter(|p| !p.is_empty()).map(str::to_string);
        let prefix = prefix.ok_or_else(|| DltError::unsupported("commentsExtended.xml does not give its namespace a prefix"))?;
        let held: BTreeSet<&str> = elements(tree.root()).into_iter().filter_map(|entry| local_attr(entry, "paraId")).collect();
        (prefix, para_ids.iter().filter(|id| !held.contains(id.as_str())).cloned().collect::<Vec<_>>())
    };
    if !missing.is_empty() {
        let entries: String = missing.iter().map(|id| format!(r#"<{prefix}:commentEx {prefix}:paraId="{id}" {prefix}:done="0"/>"#)).collect();
        package.set_part(&name, review::append_to_any_root(&bytes, &entries)?)?;
    }
    Ok((name, prefix))
}

/// The opened package with a paragraph id and a `commentsExtended.xml` entry for the comments `ids`.
fn prepare(package: &mut Package, rels: &mut Vec<Relationship>, doc_part: &str, ids: &[&str]) -> DltResult<(String, String)> {
    let parts = review::story_parts(package, doc_part)?;
    let name = part_of(package, rels, doc_part, write::REL_COMMENTS).ok_or_else(|| DltError::invalid("the document has no comments part"))?;
    review::require_w_prefix(Tree::parse(package.part(&name)?)?.root(), "comments")?;
    give_para_ids(package, &name, &parts, ids)?;
    let para_ids: Vec<String> = comments(package, rels, doc_part)?.into_iter().filter(|c| ids.contains(&c.id.as_str())).filter_map(|c| c.para_id).collect();
    extended_part(package, rels, doc_part, &para_ids)
}

/// Sets 완료 of comment `comment_id`.
pub(crate) fn set_done(bytes: &[u8], comment_id: &str, done: bool) -> DltResult<Vec<u8>> {
    let mut package = guard::open_input_package(bytes)?;
    let doc_part = write::main_document_part(&package)?;
    let mut rels = write::read_rels(&package, &doc_part)?;
    if !comments(&package, &rels, &doc_part)?.iter().any(|c| c.id == comment_id) {
        return Err(not_found(comment_id));
    }
    let (extended, prefix) = prepare(&mut package, &mut rels, &doc_part, &[comment_id])?;
    let para_id = comments(&package, &rels, &doc_part)?.into_iter().find(|c| c.id == comment_id).and_then(|c| c.para_id);
    let part = package.part(&extended)?.to_vec();
    let tree = Tree::parse(&part)?;
    let entry = elements(tree.root()).into_iter().find(|entry| local_attr(*entry, "paraId").is_some_and(|id| Some(id) == para_id.as_deref()));
    let entry = entry.ok_or_else(|| DltError::invalid("the comment has no entry in commentsExtended.xml"))?;
    let splice = edit_start_tag(&tree, entry, |tag| tag.set(&format!("{prefix}:done"), if done { "1" } else { "0" }))?;
    package.set_part(&extended, bx::apply_checked(&part, vec![splice])?)?;
    package.encode()
}

/// The splices that put the marks of comment `id` where the thread's marks are in the part `tree`: its range starts after the last
/// start of the comments `thread` and ends after their last reference, as Word writes a reply.
fn reply_marks(tree: &Tree<'_>, thread: &BTreeSet<String>, id: i64, reference: &str) -> DltResult<Vec<bx::Splice>> {
    let of_thread = |node: &Node<'_, '_>| w_attr(*node, "id").is_some_and(|id| thread.contains(id));
    let last = |name: &str| tree.root().descendants().filter(|n| is_w(*n, name)).filter(of_thread).last();
    let Some(mark) = last("commentReference") else { return Ok(Vec::new()) };
    // A reference stands in a run; the reply's marks go after the run.
    let after = mark.parent().filter(|p| is_w(*p, "r")).ok_or_else(|| DltError::unsupported("a comment reference outside a run"))?;
    let at = |at: usize, markup: String| bx::Splice { range: at..at, replacement: markup.into_bytes() };
    let run = format!(r#"<w:r><w:rPr><w:rStyle w:val="{reference}"/></w:rPr><w:commentReference w:id="{id}"/></w:r>"#);
    Ok(match last("commentRangeStart") {
        Some(start) => vec![
            at(tree.span(start).end, format!(r#"<w:commentRangeStart w:id="{id}"/>"#)),
            at(tree.span(after).end, format!(r#"<w:commentRangeEnd w:id="{id}"/>{run}"#)),
        ],
        None => vec![at(tree.span(after).end, run)],
    })
}

/// The package `bytes` with `reply` as an answer to comment `comment_id`, last in its thread.
pub(crate) fn reply(bytes: &[u8], comment_id: &str, reply: &NewComment) -> DltResult<Vec<u8>> {
    let mut package = guard::open_input_package(bytes)?;
    let doc_part = write::main_document_part(&package)?;
    let mut rels = write::read_rels(&package, &doc_part)?;
    let all = comments(&package, &rels, &doc_part)?;
    let first = first_of_thread(&all, comment_id)?.id.clone();
    let thread = with_replies(&all, &first)?;
    let parts = review::story_parts(&package, &doc_part)?;
    let id = review::highest_annotation_id(&package, &parts)? + 1;

    let styles_name = write::styles_part(&rels, &doc_part);
    let styles_bytes = package.part(&styles_name).ok().map(<[u8]>::to_vec);
    let styles = review::comment_styles(&StyleTable::parse(styles_bytes.as_deref())?);
    let reference = bx::escape_attr(&styles.reference)?;

    // The marks, in the part that holds the thread's.
    let comments_name = part_of(&package, &rels, &doc_part, write::REL_COMMENTS).ok_or_else(|| DltError::invalid("the document has no comments part"))?;
    let mut placed = false;
    for name in parts.iter().filter(|name| **name != comments_name) {
        let xml = package.part(name)?.to_vec();
        let tree = Tree::parse(&xml)?;
        let splices = reply_marks(&tree, &thread, id, &reference)?;
        if !splices.is_empty() {
            review::require_w_prefix(tree.root(), name)?;
            package.set_part(name, bx::apply_checked(&xml, splices)?)?;
            placed = true;
            break;
        }
    }
    if !placed {
        return Err(DltError::unsupported("the comment has no reference in the document's text"));
    }

    // The entry, after the thread's last one, and the parts beside it.
    prepare(&mut package, &mut rels, &doc_part, &[&first])?;
    let parent = comments(&package, &rels, &doc_part)?.into_iter().find(|c| c.id == first).and_then(|c| c.para_id);
    let parent = parent.ok_or_else(|| DltError::invalid("the comment has no paragraph id"))?;
    let mut taken = BTreeSet::new();
    for part in &parts {
        let tree = Tree::parse(package.part(part)?)?;
        taken.extend(tree.root().descendants().filter_map(|n| n.attribute((NS_W14, "paraId")).map(str::to_string)));
    }
    let para_id = review::fresh_hex_id(&mut taken);
    let entry = review::comment_entry(id, reply, &reference, &bx::escape_attr(&styles.text)?, Some(&para_id))?;
    let xml = package.part(&comments_name)?.to_vec();
    let tree = Tree::parse(&xml)?;
    let last = elements(tree.root()).into_iter().rfind(|node| is_w(*node, "comment") && w_attr(*node, "id").is_some_and(|id| thread.contains(id)));
    let end = tree.span(last.ok_or_else(|| not_found(&first))?).end;
    package.set_part(&comments_name, bx::apply_checked(&xml, vec![bx::Splice { range: end..end, replacement: entry.into_bytes() }])?)?;
    review::add_side_entries(&mut package, &rels, &doc_part, &para_id, Some(&parent), &reply.date)?;
    if let Some(bytes) = styles_bytes.filter(|_| !styles.missing.is_empty()) {
        package.set_part(&styles_name, footnote::append_to_root(&bytes, "styles", &styles.missing.concat())?)?;
    }
    package.encode()
}
