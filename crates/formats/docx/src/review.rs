//! Word's Review commands that rewrite the package rather than the model (record 328): a new comment, a deleted comment, and
//! every tracked change accepted or rejected. The engine writes the model into its package, this module rewrites that package,
//! and the engine reads the document back from it (`DocxEngine::rebuild`). [`summary`] lists the comments and counts the
//! tracked changes for the window.
//!
//! A new comment is written as Word 16 writes it from the ribbon (measured 2026-12-19, Korean Word 16.0.10417): a
//! `w:commentRangeStart` before the range, a `w:commentRangeEnd` and a reference run (style "annotation reference") after it,
//! and a `w:comment` whose paragraph (style "annotation text") opens with the `w:annotationRef` run. The five annotation styles
//! Word adds with the first comment are added when the document has none of them. The comment parts beside `comments.xml`
//! (`commentsExtended.xml`, `commentsIds.xml`, `commentsExtensible.xml`) get the new comment's entry when the document has
//! them; none is made. [`crate::comment_thread`] has the replies and the 완료 state.
//!
//! Accepting or rejecting every change follows ECMA-376 Part 1 §17.13.5 for each kind of revision: an insertion is kept
//! (accept) or removed with its content (reject), a deletion the other way round; a move's source is a deletion and its
//! destination an insertion; a removed paragraph mark joins its paragraph to the next one, which keeps its own properties; a
//! row inserted or deleted is kept or removed; a property change keeps the current properties (accept) or restores the
//! recorded ones (reject). The zero-width marks inside removed content (bookmarks, comment ranges) stay where it was. A
//! comment whose reference is removed leaves with its entry. A cell inserted or deleted is kept or removed with its row's other
//! cells left as they are. Kinds whose result is not measured against Word refuse the whole operation: cell merges, custom XML
//! ranges, a numbering change rejected, a change inside an equation, a removed note reference, a removed paragraph mark before
//! a table that stays or at the end of its container or with a section break, a removed row or cell with a vertical merge, the
//! last cell of a row removed, a removed field part.
//!
//! [`crate::review_change`] resolves one change, or the ones a selection touches, with the same resolver.

use std::collections::{BTreeMap, BTreeSet};

use designllm_contracts::{DltError, DltResult, FlowDocument, Operation};
use designllm_flow as flow;
use designllm_package::opc::{self, ContentTypes, Relationship, CONTENT_TYPES_PART};
use designllm_package::xml as bx;
use designllm_package::Package;
use roxmltree::Node;
use serde_json::{json, Value};

use crate::comment_thread;
use crate::footnote;
use crate::guard;
use crate::styles::StyleTable;
use crate::tree::{is_w, w_attr, Tree, NS_M, NS_W, NS_W14};
use crate::write;

/// The private-use characters that mark, in the text the save writes, where a new comment's range starts and ends and where
/// a new table of contents goes. The document's own text may not hold them.
pub(crate) const RANGE_START: char = '\u{E000}';
pub(crate) const RANGE_END: char = '\u{E001}';
pub(crate) const TOC_MARK: char = '\u{E002}';

const CT_COMMENTS: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml";
const REL_HEADER: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/header";
const REL_FOOTER: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer";
const REL_ENDNOTES: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/endnotes";
pub(crate) const NS_W15: &str = "http://schemas.microsoft.com/office/word/2012/wordml";
const NS_W16CID: &str = "http://schemas.microsoft.com/office/word/2016/wordml/cid";
const NS_W16CEX: &str = "http://schemas.microsoft.com/office/word/2018/wordml/cex";

/// The one operation of a change that rewrites the package, when the change is one. These operations go alone in their change
/// set, as each rebuilds the document from its package.
pub(crate) fn package_operation(operations: &[Operation]) -> DltResult<Option<&Operation>> {
    let is_package = |operation: &Operation| {
        if let Operation::EditOfficeObject { edit, .. } = operation {
            return crate::table_structure::is_structure_edit(edit);
        }
        // Only table cells have a vertical alignment.
        if let Operation::SetStyle { patch, .. } = operation {
            return patch.vertical_align.is_some();
        }
        if let Operation::ReplaceText { text, .. } = operation {
            return text == crate::column_break::COLUMN_BREAK;
        }
        matches!(
            operation,
            Operation::InsertComment { .. } | Operation::RemoveComment { .. } | Operation::ReplyComment { .. } | Operation::SetCommentDone { .. } | Operation::InsertTableOfContents { .. } | Operation::ResolveAllRevisions { .. } | Operation::ResolveRevision { .. }
                | Operation::SetBordersShading { .. } | Operation::InsertHyperlink { .. } | Operation::InsertBookmark { .. }
                | Operation::InsertCrossReference { .. } | Operation::InsertCaption { .. } | Operation::InsertTextBox { .. } | Operation::SetWatermark { .. } | Operation::InsertShape { .. } | Operation::SetEndnotePosition { .. } | Operation::SetPageBorders { .. } | Operation::SetPageColor { .. }
        )
    };
    match operations.iter().position(is_package) {
        None => Ok(None),
        Some(_) if operations.len() > 1 => {
            let name = operations.iter().find(|o| is_package(o)).map(Operation::name).unwrap_or_default();
            Err(DltError::invalid(format!("{name} goes alone in its change set")))
        }
        Some(index) => Ok(Some(&operations[index])),
    }
}

/// Refuses a document whose text holds one of the marks this module writes.
pub(crate) fn refuse_marker_text(document: &FlowDocument) -> DltResult<()> {
    let mut found = false;
    flow::tree::for_each_paragraph(document, |p| {
        found |= p.runs.iter().any(|run| run.text.contains([RANGE_START, RANGE_END, TOC_MARK]));
    });
    if found {
        return Err(DltError::unsupported("the document's text holds a private-use character (U+E000 to U+E002) that this edit uses as a mark"));
    }
    Ok(())
}

// ---------------------------------------------------------------- parts

/// The story parts of the package: the main document part, then its headers, footers, footnotes, endnotes and comments.
pub(crate) fn story_parts(package: &Package, doc_part: &str) -> DltResult<Vec<String>> {
    let rels = write::read_rels(package, doc_part)?;
    let mut out = vec![doc_part.to_string()];
    for kind in [REL_HEADER, REL_FOOTER, footnote::REL_FOOTNOTES, REL_ENDNOTES, write::REL_COMMENTS] {
        for rel in rels.iter().filter(|r| r.rel_type == kind && !r.external) {
            let name = opc::resolve_target(doc_part, &rel.target)?;
            if package.has_part(&name) && !out.contains(&name) {
                out.push(name);
            }
        }
    }
    Ok(out)
}

/// The prefix that `node`'s scope gives the WordprocessingML namespace, refusing a part that does not use `w`.
pub(crate) fn require_w_prefix(node: Node<'_, '_>, part: &str) -> DltResult<()> {
    if node.lookup_namespace_uri(Some("w")) != Some(NS_W) {
        return Err(DltError::unsupported(format!("the part {part} does not use the w prefix for WordprocessingML")));
    }
    Ok(())
}

/// `bytes` (an XML part) with `markup` before the root's end tag, whatever the root's namespace.
pub(crate) fn append_to_any_root(bytes: &[u8], markup: &str) -> DltResult<Vec<u8>> {
    let tree = Tree::parse(bytes)?;
    let root = tree.root();
    let span = tree.span(root);
    let mut out = Vec::with_capacity(bytes.len() + markup.len());
    if tree.is_self_closing(&span)? {
        let name = bx::qname(bytes, span.start)?;
        out.extend_from_slice(&bytes[..span.end - 2]);
        out.extend_from_slice(format!(">{markup}</{name}>").as_bytes());
        out.extend_from_slice(&bytes[span.end..]);
    } else {
        let close = bytes[span.clone()].windows(2).rposition(|w| w == b"</").map(|i| span.start + i).ok_or_else(|| DltError::invalid("an XML part has no end tag"))?;
        out.extend_from_slice(&bytes[..close]);
        out.extend_from_slice(markup.as_bytes());
        out.extend_from_slice(&bytes[close..]);
    }
    Ok(out)
}

/// A fresh hexadecimal id below 0x80000000 that `taken` does not hold (Word's `w14:paraId` and `w16cid:durableId`).
pub(crate) fn fresh_hex_id(taken: &mut BTreeSet<String>) -> String {
    loop {
        let uuid = designllm_contracts::new_id().replace('-', "");
        let value = u32::from_str_radix(&uuid[..8], 16).unwrap_or(1) & 0x7FFF_FFFF;
        let id = format!("{:08X}", value.max(1));
        if taken.insert(id.clone()) {
            return id;
        }
    }
}

// ---------------------------------------------------------------- comments

/// A comment to add: its text, author, initials and date (`w:date`, UTC).
pub(crate) struct NewComment {
    text: String,
    author: String,
    initials: String,
    pub(crate) date: String,
}

impl NewComment {
    pub(crate) fn new(text: &str, author: Option<&str>, initials: Option<&str>) -> DltResult<Self> {
        if text.trim().is_empty() {
            return Err(DltError::invalid("a comment needs text"));
        }
        flow::validate_edit_text(text)?;
        let author = author.map(str::trim).filter(|a| !a.is_empty()).unwrap_or(crate::model::REVISION_AUTHOR).to_string();
        let initials = initials.map(str::trim).filter(|i| !i.is_empty()).map(str::to_string).unwrap_or_else(|| {
            author.split_whitespace().filter_map(|word| word.chars().next()).flat_map(char::to_uppercase).collect()
        });
        Ok(Self { text: text.replace("\r\n", "\n"), author, initials, date: crate::model::now_utc() })
    }
}

/// The ids of the annotation styles, with Word's definitions of those the document lacks (measured: the five styles Word
/// adds with the first comment).
pub(crate) struct CommentStyles {
    pub(crate) reference: String,
    pub(crate) text: String,
    pub(crate) missing: Vec<String>,
}

pub(crate) fn comment_styles(styles: &StyleTable) -> CommentStyles {
    let named = |name: &str, kind: &str| footnote::style_named(styles, name, kind);
    let normal = styles.default_paragraph.clone().or_else(|| named("Normal", "paragraph"));
    let based_normal = normal.map(|id| format!(r#"<w:basedOn w:val="{id}"/>"#)).unwrap_or_default();
    let font = named("Default Paragraph Font", "character").map(|id| format!(r#"<w:basedOn w:val="{id}"/>"#)).unwrap_or_default();
    let mut missing = Vec::new();
    let reference = named("annotation reference", "character").unwrap_or_else(|| {
        missing.push(format!(r#"<w:style w:type="character" w:styleId="CommentReference"><w:name w:val="annotation reference"/>{font}<w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/><w:rPr><w:sz w:val="18"/><w:szCs w:val="18"/></w:rPr></w:style>"#));
        "CommentReference".to_string()
    });
    let text = named("annotation text", "paragraph").unwrap_or_else(|| {
        missing.push(format!(r#"<w:style w:type="paragraph" w:styleId="CommentText"><w:name w:val="annotation text"/>{based_normal}<w:link w:val="CommentTextChar"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/><w:pPr><w:jc w:val="left"/></w:pPr></w:style>"#));
        if !styles.styles.contains_key("CommentTextChar") {
            missing.push(format!(r#"<w:style w:type="character" w:customStyle="1" w:styleId="CommentTextChar"><w:name w:val="Comment Text Char"/>{font}<w:link w:val="CommentText"/><w:uiPriority w:val="99"/><w:semiHidden/></w:style>"#));
        }
        "CommentText".to_string()
    });
    if named("annotation subject", "paragraph").is_none() && !styles.styles.contains_key("CommentSubject") {
        missing.push(format!(r#"<w:style w:type="paragraph" w:styleId="CommentSubject"><w:name w:val="annotation subject"/><w:basedOn w:val="{text}"/><w:next w:val="{text}"/><w:link w:val="CommentSubjectChar"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/><w:rPr><w:b/><w:bCs/></w:rPr></w:style>"#));
        if !styles.styles.contains_key("CommentSubjectChar") {
            let based = if styles.styles.contains_key("CommentTextChar") || missing.iter().any(|m| m.contains(r#"w:styleId="CommentTextChar""#)) {
                r#"<w:basedOn w:val="CommentTextChar"/>"#.to_string()
            } else {
                font.clone()
            };
            missing.push(format!(r#"<w:style w:type="character" w:customStyle="1" w:styleId="CommentSubjectChar"><w:name w:val="Comment Subject Char"/>{based}<w:link w:val="CommentSubject"/><w:uiPriority w:val="99"/><w:semiHidden/><w:rPr><w:b/><w:bCs/></w:rPr></w:style>"#));
        }
    }
    CommentStyles { reference, text, missing }
}

/// The highest annotation `w:id` of the story parts (comment marks and entries, bookmarks): Word numbers comments and
/// bookmarks from one counter.
pub(crate) fn highest_annotation_id(package: &Package, parts: &[String]) -> DltResult<i64> {
    let mut highest = -1;
    for name in parts {
        let bytes = package.part(name)?;
        let tree = Tree::parse(bytes)?;
        for node in tree.root().descendants() {
            let counted = ["commentRangeStart", "commentRangeEnd", "commentReference", "comment", "bookmarkStart", "bookmarkEnd"].iter().any(|n| is_w(node, n));
            if counted {
                if let Some(id) = w_attr(node, "id").and_then(|v| v.trim().parse::<i64>().ok()) {
                    highest = highest.max(id);
                }
            }
        }
    }
    Ok(highest)
}

/// The highest `w:id` of any element of the story parts (tracked changes, comments, bookmarks): a new tracked change takes an
/// id above it, so that no two changes share one.
pub(crate) fn highest_w_id(package: &Package, parts: &[String]) -> DltResult<i64> {
    let mut highest = -1;
    for name in parts {
        let tree = Tree::parse(package.part(name)?)?;
        for id in tree.root().descendants().filter_map(|node| w_attr(node, "id")).filter_map(|v| v.trim().parse::<i64>().ok()) {
            highest = highest.max(id);
        }
    }
    Ok(highest)
}

/// `replace_text_marks` for the one mark `mark` whose `markup` holds tracked changes (an object inserted with Track Changes on,
/// record 425). A mark in a run of a tracked insertion of its paragraph (text typed with Track Changes on) splits that insertion
/// around the markup, as a change cannot hold another: the second piece keeps the insertion's author and date and takes the id
/// `next_id`; a piece left empty is dropped. A mark inside any other change is refused.
pub(crate) fn replace_mark_tracked(xml: &[u8], mark: char, markup: &str, next_id: &mut i64) -> DltResult<Vec<u8>> {
    let tree = Tree::parse(xml)?;
    let run = tree
        .root()
        .descendants()
        .find(|n| is_w(*n, "t") && n.text().is_some_and(|t| t.contains(mark)))
        .and_then(|t| t.parent())
        .ok_or_else(|| DltError::invalid("the mark is not in a run of the document part"))?;
    let paragraph = run.ancestors().find(|a| is_w(*a, "p")).ok_or_else(|| DltError::invalid("the mark is not in a paragraph"))?;
    let changes: Vec<Node<'_, '_>> =
        run.ancestors().take_while(|a| a.id() != paragraph.id()).filter(|a| ["ins", "del", "moveFrom", "moveTo"].iter().any(|name| is_w(*a, name))).collect();
    let (markup, empties) = match changes.as_slice() {
        [] => (markup.to_string(), Vec::new()),
        [insertion] if is_w(*insertion, "ins") && run.parent() == Some(*insertion) => {
            let span = tree.span(*insertion);
            let open = std::str::from_utf8(tree.raw(&tree.start_tag(&span)?)).map_err(|e| DltError::invalid(e.to_string()))?.to_string();
            let mut tag = crate::tree::StartTag::parse(open.as_bytes())?;
            if tag.get("w:id").is_none() {
                return Err(DltError::unsupported("a tracked insertion without a w:id"));
            }
            tag.set("w:id", &next_id.to_string())?;
            *next_id += 1;
            let reopen = tag.render();
            let close = format!("</{}>", tag.name);
            (format!("{close}{markup}{reopen}"), vec![format!("{open}{close}"), format!("{reopen}{close}")])
        }
        _ => return Err(DltError::unsupported("an object is not inserted inside this tracked change")),
    };
    let mut placed = String::from_utf8(replace_text_marks(xml, &[(mark, markup)])?).map_err(|e| DltError::invalid(e.to_string()))?;
    for empty in empties {
        placed = placed.replacen(&empty, "", 1);
    }
    Ok(placed.into_bytes())
}

/// `xml` with each mark character of `marks` replaced by its markup. The run whose text holds a mark is split there; each
/// piece keeps the run's properties. Each mark must occur once, in a `w:t` of a run.
pub(crate) fn replace_text_marks(xml: &[u8], marks: &[(char, String)]) -> DltResult<Vec<u8>> {
    let tree = Tree::parse(xml)?;
    let mut splices = Vec::new();
    let mut found: BTreeMap<char, usize> = BTreeMap::new();
    let mut runs = Vec::new();
    for node in tree.root().descendants().filter(|n| is_w(*n, "t") || is_w(*n, "delText") || is_w(*n, "instrText")) {
        let Some(text) = node.text() else { continue };
        if !marks.iter().any(|(mark, _)| text.contains(*mark)) {
            continue;
        }
        let run = node.parent().filter(|p| is_w(*p, "r")).filter(|_| is_w(node, "t")).ok_or_else(|| DltError::unsupported("a comment range mark is not in the text of a run"))?;
        if !runs.contains(&run.id()) {
            runs.push(run.id());
        }
    }
    for run_id in runs {
        let run = tree.doc.get_node(run_id).ok_or_else(|| DltError::invalid("a run left the part"))?;
        let span = tree.span(run);
        let start_tag = tree.start_tag(&span)?;
        let open = tree.raw(&start_tag).to_vec();
        let name = bx::qname(xml, span.start)?;
        let close = format!("</{name}>").into_bytes();
        let mut properties = Vec::new();
        let mut pieces: Vec<Vec<u8>> = Vec::new();
        let mut current: Vec<u8> = Vec::new();
        let flush = |current: &mut Vec<u8>, pieces: &mut Vec<Vec<u8>>, properties: &[u8]| {
            if !current.is_empty() {
                let mut piece = open.clone();
                piece.extend_from_slice(properties);
                piece.append(current);
                piece.extend_from_slice(&close);
                pieces.push(piece);
            }
        };
        for child in run.children() {
            let child_span = tree.span(child);
            if is_w(child, "rPr") {
                properties = tree.raw(&child_span).to_vec();
                continue;
            }
            let holds = is_w(child, "t") && child.text().is_some_and(|t| marks.iter().any(|(m, _)| t.contains(*m)));
            if !holds {
                current.extend_from_slice(tree.raw(&child_span));
                continue;
            }
            let content = bx::content_range(xml, &child_span)?.ok_or_else(|| DltError::invalid("an empty w:t holds a mark"))?;
            let t_name = bx::qname(xml, child_span.start)?;
            let raw = std::str::from_utf8(&xml[content]).map_err(|e| DltError::invalid(e.to_string()))?;
            let mut rest = raw;
            loop {
                let next = marks.iter().filter_map(|(m, markup)| rest.find(*m).map(|at| (at, *m, markup))).min_by_key(|(at, _, _)| *at);
                let Some((at, mark, markup)) = next else {
                    if !rest.is_empty() {
                        current.extend_from_slice(format!(r#"<{t_name} xml:space="preserve">{rest}</{t_name}>"#).as_bytes());
                    }
                    break;
                };
                if at > 0 {
                    current.extend_from_slice(format!(r#"<{t_name} xml:space="preserve">{}</{t_name}>"#, &rest[..at]).as_bytes());
                }
                flush(&mut current, &mut pieces, &properties);
                pieces.push(markup.as_bytes().to_vec());
                *found.entry(mark).or_default() += 1;
                rest = &rest[at + mark.len_utf8()..];
            }
        }
        flush(&mut current, &mut pieces, &properties);
        splices.push(bx::replace_element(&span, std::str::from_utf8(&pieces.concat()).map_err(|e| DltError::invalid(e.to_string()))?));
    }
    for (mark, _) in marks {
        if found.get(mark).copied() != Some(1) {
            return Err(DltError::invalid(format!("the range mark U+{:04X} was written {} time(s), not once", *mark as u32, found.get(mark).copied().unwrap_or(0))));
        }
    }
    bx::apply_checked(xml, splices)
}

/// The `w:comment` of `comment` with id `id`: a paragraph a line in the style `text_style`, the first with the annotation mark in
/// the style `reference` (both escaped), the last with the paragraph id `para_id` that the parts beside `comments.xml` name.
pub(crate) fn comment_entry(id: i64, comment: &NewComment, reference: &str, text_style: &str, para_id: Option<&str>) -> DltResult<String> {
    let (author, initials) = (bx::escape_attr(&comment.author)?, bx::escape_attr(&comment.initials)?);
    let lines: Vec<&str> = comment.text.split('\n').collect();
    let mut entry = format!(r#"<w:comment w:id="{id}" w:author="{author}" w:date="{}" w:initials="{initials}">"#, comment.date);
    for (k, line) in lines.iter().enumerate() {
        let attrs = match para_id {
            Some(para) if k + 1 == lines.len() => format!(r#" w14:paraId="{para}" w14:textId="77777777""#),
            _ => String::new(),
        };
        let mark = if k == 0 { format!(r#"<w:r><w:rPr><w:rStyle w:val="{reference}"/></w:rPr><w:annotationRef/></w:r>"#) } else { String::new() };
        let text = if line.is_empty() { String::new() } else { format!("<w:r>{}</w:r>", write::text_markup(line)?) };
        entry.push_str(&format!(r#"<w:p{attrs}><w:pPr><w:pStyle w:val="{text_style}"/></w:pPr>{mark}{text}</w:p>"#));
    }
    entry.push_str("</w:comment>");
    Ok(entry)
}

/// Adds the entries of a new comment, whose last paragraph has the id `para_id`, to the parts beside `comments.xml` that the
/// document has: an answer to the comment whose last paragraph is `parent`, when given, made at `date`.
pub(crate) fn add_side_entries(package: &mut Package, rels: &[Relationship], doc_part: &str, para_id: &str, parent: Option<&str>, date: &str) -> DltResult<()> {
    let durable = fresh_hex_id(&mut BTreeSet::new());
    let parent = parent.map(|parent| format!(r#" {{p}}:paraIdParent="{parent}""#)).unwrap_or_default();
    for (kind, ns, markup) in [
        (write::REL_COMMENTS_EXTENDED, NS_W15, format!(r#"<{{p}}:commentEx {{p}}:paraId="{para_id}"{parent} {{p}}:done="0"/>"#)),
        (write::REL_COMMENTS_IDS, NS_W16CID, format!(r#"<{{p}}:commentId {{p}}:paraId="{para_id}" {{p}}:durableId="{durable}"/>"#)),
        (write::REL_COMMENTS_EXTENSIBLE, NS_W16CEX, format!(r#"<{{p}}:commentExtensible {{p}}:durableId="{durable}" {{p}}:dateUtc="{date}"/>"#)),
    ] {
        let Some(name) = write::related_part(rels, doc_part, kind).filter(|name| package.has_part(name)) else { continue };
        let bytes = package.part(&name)?.to_vec();
        let prefix = Tree::parse(&bytes)?.root().lookup_prefix(ns).map(str::to_string);
        // A side part whose root does not declare its namespace with a prefix is left as it is.
        let Some(prefix) = prefix.filter(|p| !p.is_empty()) else { continue };
        package.set_part(&name, append_to_any_root(&bytes, &markup.replace("{p}", &prefix))?)?;
    }
    Ok(())
}

/// The package `bytes`, whose main document text holds [`RANGE_START`] and [`RANGE_END`] once each, with a comment on the text
/// between them.
pub(crate) fn insert_comment(bytes: &[u8], comment: &NewComment) -> DltResult<Vec<u8>> {
    let mut package = guard::open_input_package(bytes)?;
    let doc_part = write::main_document_part(&package)?;
    let mut rels = write::read_rels(&package, &doc_part)?;
    let parts = story_parts(&package, &doc_part)?;
    let id = highest_annotation_id(&package, &parts)? + 1;
    let styles_name = write::styles_part(&rels, &doc_part);
    let styles_bytes = package.part(&styles_name).ok().map(<[u8]>::to_vec);
    let table = StyleTable::parse(styles_bytes.as_deref())?;
    let styles = comment_styles(&table);
    let reference = bx::escape_attr(&styles.reference)?;
    let text_style = bx::escape_attr(&styles.text)?;

    // The document: the range marks and the reference run where the marks are.
    let xml = package.part(&doc_part)?.to_vec();
    require_w_prefix(Tree::parse(&xml)?.root(), &doc_part)?;
    let start = format!(r#"<w:commentRangeStart w:id="{id}"/>"#);
    let end = format!(r#"<w:commentRangeEnd w:id="{id}"/><w:r><w:rPr><w:rStyle w:val="{reference}"/></w:rPr><w:commentReference w:id="{id}"/></w:r>"#);
    package.set_part(&doc_part, replace_text_marks(&xml, &[(RANGE_START, start), (RANGE_END, end)])?)?;

    // The comments part and the parts beside it.
    let existing = write::related_part(&rels, &doc_part, write::REL_COMMENTS).filter(|name| package.has_part(name));
    let comments_bytes = existing.as_ref().map(|name| package.part(name).map(<[u8]>::to_vec)).transpose()?;
    let mut para_ids: BTreeSet<String> = BTreeSet::new();
    let mut with_para_id = false;
    if let Some(bytes) = &comments_bytes {
        let tree = Tree::parse(bytes)?;
        require_w_prefix(tree.root(), "comments")?;
        with_para_id = tree.root().lookup_namespace_uri(Some("w14")) == Some(NS_W14);
        para_ids.extend(tree.root().descendants().filter_map(|n| n.attribute((NS_W14, "paraId")).map(str::to_string)));
    }
    let side = |kind: &str| write::related_part(&rels, &doc_part, kind).filter(|name| package.has_part(name));
    let extended = side(write::REL_COMMENTS_EXTENDED);
    let ids_part = side(write::REL_COMMENTS_IDS);
    let extensible = side(write::REL_COMMENTS_EXTENSIBLE);
    let para_id = (with_para_id && (extended.is_some() || ids_part.is_some() || extensible.is_some())).then(|| fresh_hex_id(&mut para_ids));
    let entry = comment_entry(id, comment, &reference, &text_style, para_id.as_deref())?;
    match (&existing, &comments_bytes) {
        (Some(name), Some(bytes)) => package.set_part(name, footnote::append_to_root(bytes, "comments", &entry)?)?,
        _ => {
            let folder = doc_part.rsplit_once('/').map(|(folder, _)| format!("{folder}/")).unwrap_or_default();
            let name = format!("{folder}comments.xml");
            if package.has_part(&name) {
                return Err(DltError::unsupported(format!("the package has a part {name} that the document does not relate as its comments")));
            }
            let part = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>{}<w:comments xmlns:w="{NS_W}">{entry}</w:comments>"#, "\r\n");
            package.set_part(&name, part.into_bytes())?;
            rels.push(Relationship { id: opc::next_rel_id(&rels), rel_type: write::REL_COMMENTS.to_string(), target: name.strip_prefix(folder.as_str()).unwrap_or(&name).to_string(), external: false });
            package.set_part(&opc::rels_part_for(&doc_part), opc::rels_to_xml(&rels))?;
            let mut types = ContentTypes::parse(package.part(CONTENT_TYPES_PART)?)?;
            types.set_override(&format!("/{name}"), CT_COMMENTS);
            package.set_part(CONTENT_TYPES_PART, types.to_xml())?;
        }
    }
    if let Some(para) = &para_id {
        add_side_entries(&mut package, &rels, &doc_part, para, None, &comment.date)?;
    }
    if let Some(bytes) = styles_bytes.filter(|_| !styles.missing.is_empty()) {
        package.set_part(&styles_name, footnote::append_to_root(&bytes, "styles", &styles.missing.concat())?)?;
    }
    package.encode()
}

/// The splices that take comment `ids`' range marks and references out of a story part: a reference run that holds nothing
/// but its properties and the reference leaves whole.
fn comment_mark_splices(tree: &Tree<'_>, ids: &BTreeSet<String>) -> Vec<bx::Splice> {
    let mut splices = Vec::new();
    let named = |node: Node<'_, '_>| w_attr(node, "id").is_some_and(|id| ids.contains(id));
    for node in tree.root().descendants() {
        if (is_w(node, "commentRangeStart") || is_w(node, "commentRangeEnd")) && named(node) {
            splices.push(bx::remove_element(&tree.span(node)));
        } else if is_w(node, "commentReference") && named(node) {
            let run = node.parent().filter(|p| is_w(*p, "r"));
            let alone = run.is_some_and(|run| run.children().filter(|c| c.is_element()).all(|c| c == node || is_w(c, "rPr")));
            match run {
                Some(run) if alone => splices.push(bx::remove_element(&tree.span(run))),
                _ => splices.push(bx::remove_element(&tree.span(node))),
            }
        }
    }
    splices
}

/// Takes the comments `ids` out of the story parts of `package` and their entries out of the comments part and the parts
/// beside it.
pub(crate) fn drop_comments(package: &mut Package, doc_part: &str, ids: &BTreeSet<String>) -> DltResult<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let rels = write::read_rels(package, doc_part)?;
    let comments_name = write::related_part(&rels, doc_part, write::REL_COMMENTS).filter(|name| package.has_part(name));
    for name in story_parts(package, doc_part)? {
        if Some(&name) == comments_name.as_ref() {
            continue;
        }
        let bytes = package.part(&name)?.to_vec();
        let splices = comment_mark_splices(&Tree::parse(&bytes)?, ids);
        if !splices.is_empty() {
            package.set_part(&name, bx::apply_checked(&bytes, splices)?)?;
        }
    }
    if let Some(name) = comments_name {
        let bytes = package.part(&name)?.to_vec();
        write::sync_comment_side_parts(package, &rels, doc_part, &bytes, ids)?;
        package.set_part(&name, write::drop_comment_entries(&bytes, ids)?)?;
    }
    Ok(())
}

/// The package `bytes` without comment `comment_id` and the replies below it (Word's `Comment.DeleteRecursively`).
pub(crate) fn remove_comment(bytes: &[u8], comment_id: &str) -> DltResult<Vec<u8>> {
    let mut package = guard::open_input_package(bytes)?;
    let doc_part = write::main_document_part(&package)?;
    let rels = write::read_rels(&package, &doc_part)?;
    let ids = comment_thread::with_replies(&comment_thread::comments(&package, &rels, &doc_part)?, comment_id)?;
    drop_comments(&mut package, &doc_part, &ids)?;
    package.encode()
}

// ---------------------------------------------------------------- accept or reject all changes

/// The revision elements of WordprocessingML (ECMA-376 Part 1 §17.13.5), each counted once by [`summary`].
const REVISIONS: [&str; 15] = [
    "ins", "del", "moveFrom", "moveTo", "rPrChange", "pPrChange", "sectPrChange", "tblPrChange", "tblPrExChange", "trPrChange", "tcPrChange",
    "tblGridChange", "numberingChange", "cellIns", "cellDel",
];
/// Revision marks that are not counted but take part (move ranges) or refuse (cell merges, custom XML ranges).
const REVISION_MARKS: [&str; 13] = [
    "cellMerge", "moveFromRangeStart", "moveFromRangeEnd", "moveToRangeStart", "moveToRangeEnd", "customXmlInsRangeStart", "customXmlInsRangeEnd",
    "customXmlDelRangeStart", "customXmlDelRangeEnd", "customXmlMoveFromRangeStart", "customXmlMoveFromRangeEnd", "customXmlMoveToRangeStart",
    "customXmlMoveToRangeEnd",
];

pub(crate) fn is_revision(node: Node<'_, '_>) -> bool {
    node.is_element() && node.tag_name().namespace() == Some(NS_W) && {
        let name = node.tag_name().name();
        REVISIONS.contains(&name) || REVISION_MARKS.contains(&name)
    }
}

pub(crate) fn local<'i>(node: Node<'_, 'i>) -> &'i str {
    node.tag_name().name()
}

/// The containers whose children are blocks: a paragraph's mark removed there joins it to the next paragraph.
fn is_block_container(node: Node<'_, '_>) -> bool {
    ["body", "tc", "txbxContent", "comment", "footnote", "endnote", "hdr", "ftr", "docPartBody", "sdtContent"].iter().any(|n| is_w(node, n))
}

/// The zero-width marks that stay where removed content was.
fn is_range_mark(node: Node<'_, '_>) -> bool {
    ["bookmarkStart", "bookmarkEnd", "commentRangeStart", "commentRangeEnd", "permStart", "permEnd"].iter().any(|n| is_w(node, n))
}

/// The marks of a move's source and destination ranges, which leave with the move.
pub(crate) fn is_move_range(node: Node<'_, '_>) -> bool {
    ["moveFromRangeStart", "moveFromRangeEnd", "moveToRangeStart", "moveToRangeEnd"].iter().any(|n| is_w(node, n))
}

/// The property elements and the change element each records its former value in.
fn change_of(name: &str) -> Option<&'static str> {
    Some(match name {
        "rPr" => "rPrChange",
        "pPr" => "pPrChange",
        "sectPr" => "sectPrChange",
        "tblPr" => "tblPrChange",
        "tblPrEx" => "tblPrExChange",
        "trPr" => "trPrChange",
        "tcPr" => "tcPrChange",
        "tblGrid" => "tblGridChange",
        "numPr" => "numberingChange",
        _ => return None,
    })
}

/// The revision elements of a part that a command takes when it does not take them all (`review_change`, record 493).
#[derive(Default)]
pub(crate) struct Chosen {
    /// The revision elements (`w:ins`, `w:rPrChange`, ...) and the range marks of moves that the command takes.
    pub(crate) elements: std::collections::HashSet<roxmltree::NodeId>,
    /// Insertions, deletions and run formatting changes taken only in the selected runs.
    pub(crate) partly: std::collections::HashSet<roxmltree::NodeId>,
    /// Selected byte ranges in each run's text, including deleted text in All Markup.
    pub(crate) parts: std::collections::HashMap<roxmltree::NodeId, Vec<std::ops::Range<usize>>>,
    /// The `w:id` of the next piece that a split change needs.
    pub(crate) next_id: i64,
}

/// One story part rewritten with every change, or the chosen ones, accepted or rejected.
struct Resolver<'t, 'a> {
    tree: &'t Tree<'a>,
    accept: bool,
    /// The changes taken; `None` is all of them. What is not taken keeps its bytes.
    chosen: Option<&'t Chosen>,
    /// The `w:id` for the next piece of a split change (`Chosen::next_id`).
    next_id: i64,
    /// Elements that hold a revision element (and so are rebuilt rather than copied).
    dirty: std::collections::HashSet<roxmltree::NodeId>,
    /// Comments whose reference was removed with the content that held it.
    removed_comments: BTreeSet<String>,
    /// The field characters of the fields that leave whole (`whole_fields`), which `take` does not count.
    whole: std::collections::HashSet<roxmltree::NodeId>,
    /// The runs that leave with a field that leaves whole although no change holds them (its separator run).
    dropped: std::collections::HashSet<roxmltree::NodeId>,
}

/// Whether a command takes the whole revision element `node`.
fn takes_whole(chosen: Option<&Chosen>, node: Node<'_, '_>) -> bool {
    chosen.is_none_or(|c| c.elements.contains(&node.id()) && !c.partly.contains(&node.id()))
}

/// Whether `node` leaves with a change that holds it: an insertion (or a move here) rejected, a deletion (or a move away) accepted.
fn removed_by_change(node: Node<'_, '_>, accept: bool, chosen: Option<&Chosen>) -> bool {
    node.ancestors().skip(1).any(|a| {
        a.tag_name().namespace() == Some(NS_W)
            && takes_whole(chosen, a)
            && match local(a) {
                "ins" | "moveTo" => !accept,
                "del" | "moveFrom" => accept,
                _ => false,
            }
    })
}

/// The fields of `tree` that leave whole: their begin and end characters leave with changes, and every other run between them
/// either leaves with a change or holds a field character alone. Word's tracked insertion of a field (a cross-reference or a
/// caption, record 425) puts the begin and code in one `w:ins` and the result and end in the next, the separator run between
/// them outside; Word's Reject All takes the whole field, separator included (tracked_resolve_saved.py). Returns the field
/// characters of those fields (nested ones included) and their runs that no change holds.
fn whole_fields(tree: &Tree<'_>, accept: bool, chosen: Option<&Chosen>) -> (std::collections::HashSet<roxmltree::NodeId>, std::collections::HashSet<roxmltree::NodeId>) {
    struct Open {
        begin_removed: bool,
        /// Whether every run so far leaves with a change or is a field character alone.
        whole: bool,
        chars: Vec<roxmltree::NodeId>,
        kept: Vec<roxmltree::NodeId>,
    }
    let (mut chars, mut dropped) = (std::collections::HashSet::new(), std::collections::HashSet::new());
    let mut open: Vec<Open> = Vec::new();
    for run in tree.root().descendants().filter(|n| is_w(*n, "r")) {
        let removed = removed_by_change(run, accept, chosen);
        let kids: Vec<Node<'_, '_>> = run.children().filter(|c| c.is_element() && !is_w(*c, "rPr")).collect();
        let fld_char = match kids.as_slice() {
            [one] if is_w(*one, "fldChar") => Some(*one),
            _ => None,
        };
        let kind = fld_char.and_then(|c| w_attr(c, "fldCharType"));
        if kind == Some("begin") {
            open.push(Open { begin_removed: removed, whole: true, chars: Vec::new(), kept: Vec::new() });
        }
        for frame in open.iter_mut() {
            match fld_char {
                Some(c) => {
                    frame.chars.push(c.id());
                    if !removed {
                        frame.kept.push(run.id());
                    }
                }
                None if !removed => frame.whole = false,
                None => {}
            }
        }
        if kind == Some("end") {
            if let Some(frame) = open.pop() {
                if frame.begin_removed && removed && frame.whole {
                    chars.extend(frame.chars);
                    dropped.extend(frame.kept);
                }
            }
        }
    }
    (chars, dropped)
}

impl<'t, 'a> Resolver<'t, 'a> {
    fn new(tree: &'t Tree<'a>, accept: bool, chosen: Option<&'t Chosen>) -> DltResult<Self> {
        let mut dirty = std::collections::HashSet::new();
        for node in tree.root().descendants().filter(|n| is_revision(*n)) {
            if chosen.is_some_and(|c| !c.elements.contains(&node.id())) {
                continue;
            }
            let name = local(node);
            if name.starts_with("customXml") {
                return Err(refusal(format!("a custom XML revision mark (w:{name})")));
            }
            if name == "cellMerge" || (chosen.is_none() && matches!(name, "cellIns" | "cellDel")) {
                return Err(refusal(format!("a table cell revision (w:{name})")));
            }
            if node.ancestors().any(|a| a.tag_name().namespace() == Some(NS_M)) {
                return Err(refusal("a tracked change inside an equation".to_string()));
            }
            if name == "numberingChange" && !accept {
                return Err(refusal("a numbering change (w:numberingChange) rejected".to_string()));
            }
            if name == "ins" && node.parent().is_some_and(|p| is_w(p, "numPr")) && !accept {
                return Err(refusal("an inserted numbering (w:numPr/w:ins) rejected".to_string()));
            }
            for ancestor in node.ancestors().skip(1) {
                if !dirty.insert(ancestor.id()) {
                    break;
                }
            }
        }
        let (whole, dropped) = whole_fields(tree, accept, chosen);
        // A dropped run's elements are rebuilt, so that it can be left out.
        for run in dropped.iter().filter_map(|id| tree.doc.get_node(*id)) {
            for ancestor in run.ancestors().skip(1) {
                if !dirty.insert(ancestor.id()) {
                    break;
                }
            }
        }
        Ok(Self { tree, accept, chosen, next_id: chosen.map_or(0, |c| c.next_id), dirty, removed_comments: BTreeSet::new(), whole, dropped })
    }

    /// Whether the command takes the revision element `node`, whole or in part.
    fn takes(&self, node: Node<'_, '_>) -> bool {
        self.chosen.is_none_or(|c| c.elements.contains(&node.id()))
    }

    /// Whether the command takes the revision element `node` only in some of its text.
    fn takes_partly(&self, node: Node<'_, '_>) -> bool {
        self.chosen.is_some_and(|c| c.partly.contains(&node.id()))
    }

    fn raw(&self, node: Node<'_, '_>) -> &'a [u8] {
        self.tree.raw(&self.tree.span(node))
    }

    /// The start tag of `node`, written open (`<x ...>`) when the element is empty.
    fn open(&self, node: Node<'_, '_>) -> DltResult<Vec<u8>> {
        let span = self.tree.span(node);
        let tag = self.tree.raw(&self.tree.start_tag(&span)?).to_vec();
        Ok(match tag.strip_suffix(b"/>") {
            Some(head) => [head, b">".as_slice()].concat(),
            None => tag,
        })
    }

    fn close(&self, node: Node<'_, '_>) -> DltResult<Vec<u8>> {
        Ok(format!("</{}>", bx::qname(self.tree.bytes, self.tree.span(node).start)?).into_bytes())
    }

    /// Whether a paragraph's mark leaves: a deleted or moved-away mark accepted, an inserted or moved-here mark rejected.
    fn mark_removed(&self, p: Node<'_, '_>) -> bool {
        let Some(mark) = p.children().find(|c| is_w(*c, "pPr")).and_then(|ppr| ppr.children().find(|c| is_w(*c, "rPr"))) else { return false };
        mark.children().filter(|c| self.takes(*c)).any(|c| match (is_w(c, "del") || is_w(c, "moveFrom"), is_w(c, "ins") || is_w(c, "moveTo")) {
            (true, _) => self.accept,
            (_, true) => !self.accept,
            _ => false,
        })
    }

    /// Whether a row leaves: a deleted row accepted or an inserted row rejected.
    fn row_removed(&self, tr: Node<'_, '_>) -> bool {
        let Some(trpr) = tr.children().find(|c| is_w(*c, "trPr")) else { return false };
        trpr.children().filter(|c| self.takes(*c)).any(|c| (is_w(c, "del") && self.accept) || (is_w(c, "ins") && !self.accept))
    }

    /// Whether a cell leaves: a deleted cell accepted or an inserted cell rejected (only one change at a time, 493).
    fn cell_removed(&self, tc: Node<'_, '_>) -> bool {
        let Some(tcpr) = tc.children().find(|c| is_w(*c, "tcPr")) else { return false };
        self.chosen.is_some() && tcpr.children().filter(|c| self.takes(*c)).any(|c| (is_w(c, "cellDel") && self.accept) || (is_w(c, "cellIns") && !self.accept))
    }

    /// Notes what removed content takes with it: the comments whose reference it holds (a note whose reference it holds goes with
    /// it too, `footnote::drop_dereferenced`, record 425). An unbalanced field in it refuses, unless the field leaves whole
    /// (`whole_fields`).
    fn take(&mut self, node: Node<'_, '_>) -> DltResult<()> {
        let mut depth = 0i64;
        for n in node.descendants() {
            if is_w(n, "commentReference") {
                if let Some(id) = w_attr(n, "id") {
                    self.removed_comments.insert(id.to_string());
                }
            } else if is_w(n, "fldChar") && !self.whole.contains(&n.id()) {
                match w_attr(n, "fldCharType") {
                    Some("begin") => depth += 1,
                    Some("end") => depth -= 1,
                    _ => {}
                }
            } else if self.chosen.is_some() && !self.takes(n) && (is_move_range(n) || is_w(n, "moveFrom") || is_w(n, "moveTo")) {
                return Err(refusal("removed content that holds a part of a move".to_string()));
            }
        }
        if depth != 0 {
            return Err(refusal("removed content that holds a part of a field".to_string()));
        }
        Ok(())
    }

    /// The range marks of removed content, in order, which stay where the content was.
    fn kept_marks(&self, node: Node<'_, '_>, out: &mut Vec<u8>) {
        for child in node.children().filter(|c| c.is_element()) {
            if is_range_mark(child) {
                out.extend_from_slice(self.raw(child));
            } else if !is_w(child, "r") && !is_revision(child) || ["ins", "del", "moveFrom", "moveTo"].iter().any(|n| is_w(child, n)) {
                self.kept_marks(child, out);
            }
        }
    }

    /// Writes `node` with every change resolved. `restore` is set inside a kept deletion, whose deleted text becomes text again.
    fn emit(&mut self, node: Node<'_, '_>, restore: bool, out: &mut Vec<u8>) -> DltResult<()> {
        if !node.is_element() {
            out.extend_from_slice(self.raw(node));
            return Ok(());
        }
        if self.dropped.contains(&node.id()) {
            return Ok(());
        }
        let in_w = node.tag_name().namespace() == Some(NS_W);
        let name = local(node);
        if in_w && matches!(name, "ins" | "del") && self.takes_partly(node) {
            return self.emit_partial_change(node, out);
        }
        if in_w && name == "r" && node.children().find(|c| is_w(*c, "rPr")).is_some_and(|rpr| rpr.children().any(|c| self.takes_partly(c))) {
            for (range, selected) in self.run_ranges(node) {
                self.emit_run_piece(node, &range, selected, restore, out)?;
            }
            return Ok(());
        }
        if in_w && matches!(name, "ins" | "del" | "moveFrom" | "moveTo") && self.takes(node) {
            if node.parent().is_some_and(is_block_container) {
                return Err(refusal(format!("a tracked change (w:{name}) around blocks")));
            }
            let keep = matches!(name, "ins" | "moveTo") == self.accept;
            if keep {
                let restore = restore || matches!(name, "del" | "moveFrom");
                for child in node.children() {
                    self.emit(child, restore, out)?;
                }
            } else {
                self.take(node)?;
                self.kept_marks(node, out);
            }
            return Ok(());
        }
        if in_w && name.starts_with("move") && name.contains("Range") && self.takes(node) {
            return Ok(());
        }
        if restore && in_w && matches!(name, "delText" | "delInstrText") {
            let raw = std::str::from_utf8(self.raw(node)).map_err(|e| DltError::invalid(e.to_string()))?;
            let renamed = if name == "delText" { "t" } else { "instrText" };
            let qname = bx::qname(self.tree.bytes, self.tree.span(node).start)?;
            let new_qname = match qname.split_once(':') {
                Some((prefix, _)) => format!("{prefix}:{renamed}"),
                None => renamed.to_string(),
            };
            let mut text = raw.replacen(&format!("<{qname}"), &format!("<{new_qname}"), 1);
            if text.ends_with(&format!("</{qname}>")) {
                text = format!("{}</{new_qname}>", &text[..text.len() - qname.len() - 3]);
            }
            out.extend_from_slice(text.as_bytes());
            return Ok(());
        }
        if in_w && change_of(name).is_some() && (self.dirty.contains(&node.id()) || node.children().any(|c| is_revision(c) && self.takes(c))) {
            return self.emit_properties(node, out);
        }
        if !self.dirty.contains(&node.id()) && !(restore && node.descendants().any(|d| is_w(d, "delText") || is_w(d, "delInstrText"))) {
            out.extend_from_slice(self.raw(node));
            return Ok(());
        }
        let start = out.len();
        out.extend(self.open(node)?);
        let content = out.len();
        self.emit_children(node, restore, out)?;
        // H04: removing an internal link's entire result leaves an empty HYPERLINK field.
        // Keep external relationships, extra attributes and any surviving range marks intact.
        if self.chosen.is_some() && is_w(node, "hyperlink") && node.attributes().len() == 1
            && out[content..].iter().all(u8::is_ascii_whitespace) && node.parent().is_some_and(|p| p.lookup_namespace_uri(Some("w")) == Some(NS_W))
        {
            if let Some(anchor) = w_attr(node, "anchor") {
                let anchor = bx::escape_text(&anchor.replace('\\', "\\\\").replace('"', "\\\""))?;
                out.truncate(start);
                out.extend_from_slice(format!(r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> HYPERLINK \l "{anchor}" \h </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#).as_bytes());
                return Ok(());
            }
        }
        out.extend(self.close(node)?);
        if let Some(chosen) = self.chosen.filter(|_| is_w(node, "tbl")) {
            if let Some(table) = crate::table_structure::review_grid(self.tree, node, &out[start..], chosen, self.accept)? {
                out.truncate(start);
                out.extend(table.as_bytes());
            }
        }
        Ok(())
    }

    /// The children of `node`: paragraphs whose mark leaves join the next paragraph, and rows and tables that leave are left out.
    fn emit_children(&mut self, node: Node<'_, '_>, restore: bool, out: &mut Vec<u8>) -> DltResult<()> {
        let container = is_block_container(node);
        let mut carry: Option<Vec<u8>> = None;
        let mut emitted = false;
        for child in node.children() {
            if is_w(child, "p") && container {
                let mut content = Vec::new();
                let ppr = child.children().find(|c| is_w(*c, "pPr"));
                for part in child.children().filter(|c| Some(*c) != ppr) {
                    self.emit(part, restore, &mut content)?;
                }
                if self.mark_removed(child) {
                    if ppr.is_some_and(|ppr| ppr.children().any(|c| is_w(c, "sectPr"))) {
                        return Err(refusal("a removed paragraph mark that ends a section".to_string()));
                    }
                    carry.get_or_insert_with(Vec::new).extend(content);
                    continue;
                }
                out.extend(self.open(child)?);
                if let Some(ppr) = ppr {
                    self.emit(ppr, restore, out)?;
                }
                if let Some(carried) = carry.take() {
                    out.extend(carried);
                }
                out.extend(content);
                out.extend(self.close(child)?);
                emitted = true;
                continue;
            }
            if is_w(child, "tr") && self.row_removed(child) {
                if child.descendants().any(|d| is_w(d, "vMerge")) {
                    return Err(refusal("a removed table row with a vertically merged cell".to_string()));
                }
                self.take(child)?;
                continue;
            }
            if is_w(child, "tc") && self.cell_removed(child) {
                if child.descendants().any(|d| is_w(d, "vMerge")) {
                    return Err(refusal("a removed table cell that is vertically merged".to_string()));
                }
                if !node.children().any(|c| is_w(c, "tc") && !self.cell_removed(c)) {
                    return Err(refusal("a removed table cell that is the last of its row".to_string()));
                }
                self.take(child)?;
                continue;
            }
            if is_w(child, "tbl") {
                let rows: Vec<_> = child.children().filter(|c| is_w(*c, "tr")).collect();
                if !rows.is_empty() && rows.iter().all(|row| self.row_removed(*row)) {
                    // A paragraph that kept nothing and the table after it leave together (word-review-one.jsonl G06).
                    if carry.as_ref().is_some_and(|carried| !carried.is_empty()) {
                        return Err(refusal("a removed paragraph mark before a table".to_string()));
                    }
                    self.take(child)?;
                    continue;
                }
            }
            // A removed paragraph that kept nothing leaves whole before a table: Word's Reject All of a caption
            // inserted above a table with Track Changes on (record 425, tracked_resolve_saved.py).
            if carry.as_ref().is_some_and(Vec::is_empty) && is_w(child, "tbl") {
                carry = None;
            }
            // Move ranges leave (`emit`); the section's properties of the body follow a removed paragraph that kept nothing.
            let passes = is_range_mark(child) || is_move_range(child) || (is_w(child, "sectPr") && carry.as_ref().is_some_and(Vec::is_empty));
            if carry.is_some() && child.is_element() && !passes {
                return Err(refusal("a removed paragraph mark before a table, a content control or a section's properties".to_string()));
            }
            self.emit(child, restore, out)?;
        }
        // A last paragraph whose mark and content both leave leaves whole (measured: Word's Accept All of a paragraph moved up
        // from the end of the document); one that keeps content has no paragraph to join.
        if let Some(carried) = carry {
            if !carried.is_empty() || !emitted {
                return Err(refusal("a removed paragraph mark at the end of its container".to_string()));
            }
        }
        Ok(())
    }

    /// A property element with its change resolved: the current properties (accept) or the recorded ones (reject). A
    /// paragraph mark's or a row's insertion or deletion mark leaves (the paragraph or row stays, or `emit_children` takes it).
    fn emit_properties(&mut self, node: Node<'_, '_>, out: &mut Vec<u8>) -> DltResult<()> {
        let name = local(node);
        let change_name = change_of(name).unwrap_or_default();
        let change = node.children().find(|c| is_w(*c, change_name) && self.takes(*c));
        let marks = |c: Node<'_, '_>| ["ins", "del", "moveFrom", "moveTo", "cellIns", "cellDel"].iter().any(|n| is_w(c, n));
        // A mark that the command does not take stays: ahead of a run's or a mark's properties, after a row's or a cell's.
        let kept: Vec<Node<'_, '_>> = node.children().filter(|c| c.is_element() && marks(*c) && !self.takes(*c)).collect();
        out.extend(self.open(node)?);
        match change.filter(|_| !self.accept) {
            None => {
                for child in node.children() {
                    if Some(child) == change || (child.is_element() && marks(child) && self.takes(child) && matches!(name, "rPr" | "trPr" | "numPr" | "tcPr")) {
                        continue;
                    }
                    self.emit(child, false, out)?;
                }
            }
            Some(change) => {
                let old = change.children().find(|c| c.is_element()).ok_or_else(|| refusal(format!("a w:{change_name} without the former properties")))?;
                match name {
                    "sectPr" => {
                        for child in node.children().filter(|c| is_w(*c, "headerReference") || is_w(*c, "footerReference")) {
                            out.extend_from_slice(self.raw(child));
                        }
                    }
                    "rPr" => {
                        for child in &kept {
                            out.extend_from_slice(self.raw(*child));
                        }
                    }
                    "tblGrid" if !is_w(old, "tblGrid") => return Err(refusal("a w:tblGridChange without its former grid".to_string())),
                    _ => {}
                }
                for child in old.children() {
                    if child.is_element() && marks(child) {
                        continue;
                    }
                    // A former pgSz can restore dimensions alone (Word 16, word-review-model §8.5).
                    if name == "sectPr" && is_w(child, "pgSz") && w_attr(child, "orient").is_none()
                        && node.children().any(|n| is_w(n, "pgSz") && w_attr(n, "orient") == Some("landscape"))
                    {
                        require_w_prefix(child, "section properties")?;
                        let span = self.tree.span(child);
                        let start = self.tree.start_tag(&span)?;
                        let mut tag = crate::tree::StartTag::parse(self.tree.raw(&start))?;
                        tag.set("w:orient", "landscape")?;
                        out.extend(tag.render().as_bytes());
                        out.extend_from_slice(&self.tree.bytes[start.end..span.end]);
                        continue;
                    }
                    out.extend_from_slice(self.raw(child));
                }
                if name != "rPr" {
                    for child in &kept {
                        out.extend_from_slice(self.raw(*child));
                    }
                }
                if name == "pPr" {
                    for child in node.children().filter(|c| is_w(*c, "rPr") || is_w(*c, "sectPr")) {
                        self.emit(child, false, out)?;
                    }
                }
            }
        }
        out.extend(self.close(node)?);
        Ok(())
    }

    /// The text of run `run` cut at the edges of its selected ranges (`Chosen::parts`), each piece with whether it is selected.
    fn run_ranges(&self, run: Node<'_, '_>) -> Vec<(std::ops::Range<usize>, bool)> {
        let length = crate::review_change::run_text(run).len();
        let mut out = Vec::new();
        let mut at = 0;
        for range in self.chosen.and_then(|c| c.parts.get(&run.id())).into_iter().flatten() {
            if at < range.start {
                out.push((at..range.start, false));
            }
            out.push((range.clone(), true));
            at = range.end;
        }
        if at < length || out.is_empty() {
            out.push((at..length, false));
        }
        out
    }

    /// The bytes `range` of the text of the plain run `run`, as a run of its own: `selected` text with the formatting change that
    /// the command takes resolved, other text as it stands. A piece after the first takes a `w:id` of its own for its change.
    fn emit_run_piece(&mut self, run: Node<'_, '_>, range: &std::ops::Range<usize>, selected: bool, restore: bool, out: &mut Vec<u8>) -> DltResult<()> {
        let length = crate::review_change::run_text(run).len();
        let rpr = run.children().find(|c| is_w(*c, "rPr"));
        let changed = rpr.is_some_and(|rpr| rpr.children().any(|c| is_w(c, "rPrChange") && self.takes(c)));
        if *range == (0..length) && !restore && !(selected && changed) {
            out.extend_from_slice(self.raw(run));
            return Ok(());
        }
        out.extend(self.open(run)?);
        if let Some(rpr) = rpr {
            if selected && changed {
                self.emit_properties(rpr, out)?;
            } else {
                match rpr.children().find(|c| is_w(*c, "rPrChange")).filter(|_| range.start > 0) {
                    Some(change) => out.extend(self.with_fresh_id(rpr, change)?),
                    None => out.extend_from_slice(self.raw(rpr)),
                }
            }
        }
        let mut at = 0;
        for child in run.children().filter(|c| c.is_element() && !is_w(*c, "rPr")) {
            let is_text = is_w(child, "t") || is_w(child, "delText");
            let text = if is_text { bx::direct_text(child) } else { String::new() };
            let length = match () {
                () if is_text => text.len(),
                () if is_w(child, "lastRenderedPageBreak") => 0,
                () => 1,
            };
            let (start, end) = (at.max(range.start), (at + length).min(range.end));
            if start == at && end == at + length && (length > 0 || at >= range.start && at < range.end) {
                self.emit(child, restore, out)?;
            } else if start < end {
                let piece = text.get(start - at..end - at).ok_or_else(|| DltError::invalid("a selection edge falls inside a character"))?;
                let name = bx::qname(self.tree.bytes, self.tree.span(child).start)?;
                let name = if restore { name.replace("delText", "t") } else { name };
                out.extend_from_slice(format!(r#"<{name} xml:space="preserve">{}</{name}>"#, bx::escape_text(piece)?).as_bytes());
            }
            at += length;
        }
        out.extend(self.close(run)?);
        Ok(())
    }

    /// The raw bytes of `node` with the `w:id` of the revision element `change` inside it replaced by a new one.
    fn with_fresh_id(&mut self, node: Node<'_, '_>, change: Node<'_, '_>) -> DltResult<Vec<u8>> {
        let (outer, inner) = (self.tree.span(node), self.tree.span(change));
        let tag = self.tree.start_tag(&inner)?;
        Ok([&self.tree.bytes[outer.start..tag.start], self.fresh_tag(change)?.as_slice(), &self.tree.bytes[tag.end..outer.end]].concat())
    }

    /// The start tag of the revision element `change` with a new `w:id`.
    fn fresh_tag(&mut self, change: Node<'_, '_>) -> DltResult<Vec<u8>> {
        let mut tag = crate::tree::StartTag::parse(self.tree.raw(&self.tree.start_tag(&self.tree.span(change))?))?;
        tag.set("w:id", &self.next_id.to_string())?;
        self.next_id += 1;
        Ok(tag.render().into_bytes())
    }

    /// Kept text separates the two surviving changes. Removed text joins them (T01, T02, T05).
    fn emit_partial_change(&mut self, change: Node<'_, '_>, out: &mut Vec<u8>) -> DltResult<()> {
        let deletion = is_w(change, "del");
        let close = self.close(change)?;
        let mut open: Vec<u8> = Vec::new();
        let mut first = true;
        for child in change.children() {
            let ranges = if is_w(child, "r") { self.run_ranges(child) } else { vec![(0..0, false)] };
            for (range, selected) in ranges {
                if !is_w(child, "r") {
                    self.emit(child, false, &mut open)?;
                } else if !selected {
                    self.emit_run_piece(child, &range, false, false, &mut open)?;
                } else if self.accept != deletion {
                    if !open.is_empty() {
                        self.push_change(change, &mut open, &mut first, &close, out)?;
                    }
                    self.emit_run_piece(child, &range, true, deletion, out)?;
                } else {
                    self.take(child)?;
                }
            }
        }
        if !open.is_empty() {
            self.push_change(change, &mut open, &mut first, &close, out)?;
        }
        Ok(())
    }

    /// Keep the original id on the first surviving piece only.
    fn push_change(&mut self, change: Node<'_, '_>, content: &mut Vec<u8>, first: &mut bool, close: &[u8], out: &mut Vec<u8>) -> DltResult<()> {
        out.extend(if std::mem::take(first) { self.open(change)? } else { self.fresh_tag(change)? });
        out.append(content);
        out.extend_from_slice(close);
        Ok(())
    }
}

/// A tracked change that is not resolved, with the reason.
pub(crate) fn refusal(what: String) -> DltError {
    let message = format!("accepting or rejecting tracked changes is refused: the document holds {what}, whose result is not measured against Word");
    let mut error = DltError::unsupported(message.clone());
    error.diagnostics.push(crate::diag::blocking(crate::diag::UNSUPPORTED_FIELD, message, None));
    error
}

/// The package `bytes` with every tracked change of its story parts accepted (`accept`) or rejected, as Word's Review > Accept
/// All Changes / Reject All Changes.
pub(crate) fn resolve_all(bytes: &[u8], accept: bool) -> DltResult<Vec<u8>> {
    let package = guard::open_input_package(bytes)?;
    let doc_part = write::main_document_part(&package)?;
    // Styles and numbering hold no tracked change that Word's commands resolve here; one there refuses.
    let rels = write::read_rels(&package, &doc_part)?;
    for name in [Some(write::styles_part(&rels, &doc_part)), write::related_part(&rels, &doc_part, "http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering")].into_iter().flatten() {
        if let Ok(bytes) = package.part(&name) {
            if Tree::parse(bytes)?.root().descendants().any(is_revision) {
                return Err(refusal(format!("a tracked change in {name}")));
            }
        }
    }
    rewrite(package, &doc_part, accept, None)
}

/// `package` with the changes `chosen` of its story parts (all of them when `None`) accepted or rejected, and without the
/// comments and notes whose reference that takes out.
pub(crate) fn rewrite(mut package: Package, doc_part: &str, accept: bool, chosen: Option<&BTreeMap<String, Chosen>>) -> DltResult<Vec<u8>> {
    let original_body = package.part(doc_part)?.to_vec();
    let mut removed = BTreeSet::new();
    for name in story_parts(&package, doc_part)? {
        let part = chosen.map(|parts| parts.get(&name));
        if part.is_some_and(|part| part.is_none()) {
            continue;
        }
        let bytes = package.part(&name)?.to_vec();
        let tree = Tree::parse(&bytes)?;
        let mut resolver = Resolver::new(&tree, accept, part.flatten())?;
        if resolver.dirty.is_empty() {
            continue;
        }
        let root = tree.root();
        let span = tree.span(root);
        let mut out = bytes[..span.start].to_vec();
        resolver.emit(root, false, &mut out)?;
        out.extend_from_slice(&bytes[span.end..]);
        removed.extend(std::mem::take(&mut resolver.removed_comments));
        bx::check_well_formed(&out)?;
        package.set_part(&name, out)?;
        // The body comes first: a note deleted with its reference (`footnote::mark_deleted`) leaves before its own changes, the
        // removed marks of all its paragraphs among them, are resolved. The changes chosen are places in the part as it was.
        if chosen.is_none() && name == doc_part {
            crate::footnote::drop_dereferenced(&mut package, doc_part, &original_body)?;
        }
    }
    drop_comments(&mut package, doc_part, &removed)?;
    // A footnote or endnote whose reference the resolve removed goes with it, as Word removes it (record 425,
    // tests/word-oracle/tracked_insert_cases.py with tracked_resolve_saved.py).
    crate::footnote::drop_dereferenced(&mut package, doc_part, &original_body)?;
    package.encode()
}

// ---------------------------------------------------------------- what the window shows

/// The comments of a document, the number of its tracked changes and the bookmarks of its body that Word's dialog lists.
pub(crate) struct Summary {
    comments: Vec<Value>,
    revisions: usize,
    bookmarks: Vec<Value>,
}

impl Summary {
    /// Writes the summary under its native-state keys; an empty list or a zero count leaves its key out.
    pub(crate) fn store(&self, preserved: &mut BTreeMap<String, Value>) {
        let comments = designllm_contracts::DOCX_COMMENTS_KEY.to_string();
        let count = designllm_contracts::DOCX_REVISION_COUNT_KEY.to_string();
        if self.comments.is_empty() {
            preserved.remove(&comments);
        } else {
            preserved.insert(comments, Value::Array(self.comments.clone()));
        }
        if self.revisions == 0 {
            preserved.remove(&count);
        } else {
            preserved.insert(count, json!(self.revisions));
        }
        let bookmarks = designllm_contracts::DOCX_BOOKMARKS_KEY.to_string();
        if self.bookmarks.is_empty() {
            preserved.remove(&bookmarks);
        } else {
            preserved.insert(bookmarks, Value::Array(self.bookmarks.clone()));
        }
    }
}

/// The comments and the tracked-change count of the package `bytes`.
pub(crate) fn summary(bytes: &[u8]) -> DltResult<Summary> {
    let package = guard::open_input_package(bytes)?;
    let doc_part = write::main_document_part(&package)?;
    summary_of(&package, &doc_part)
}

/// The text of a paragraph or comment: its `w:t` text, a tab for `w:tab`, paragraphs on lines of their own.
fn text_of(node: Node<'_, '_>) -> String {
    let mut out = String::new();
    for n in node.descendants() {
        if is_w(n, "t") {
            out.push_str(n.text().unwrap_or_default());
        } else if is_w(n, "tab") && n.parent().is_some_and(|p| is_w(p, "r")) {
            out.push('\t');
        } else if is_w(n, "p") && !out.is_empty() {
            out.push('\n');
        }
    }
    out
}

fn summary_of(package: &Package, doc_part: &str) -> DltResult<Summary> {
    let parts = story_parts(package, doc_part)?;
    let rels = write::read_rels(package, doc_part)?;
    let comments_name = write::related_part(&rels, doc_part, write::REL_COMMENTS).filter(|name| package.has_part(name));
    let mut revisions = 0;
    // The text each comment's range covers and the order of the comments in the body.
    let mut anchors: BTreeMap<String, String> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();
    // The body's bookmarks Word's dialog lists (not `_GoBack`, `_Toc...`): name and text, in the order of their starts.
    let mut marks: Vec<(String, String, String)> = Vec::new();
    for name in &parts {
        let tree = Tree::parse(package.part(name)?)?;
        revisions += tree.root().descendants().filter(|n| n.is_element() && n.tag_name().namespace() == Some(NS_W) && REVISIONS.contains(&local(*n))).count();
        if name != doc_part {
            continue;
        }
        let mut open: Vec<String> = Vec::new();
        let mut open_marks: Vec<String> = Vec::new();
        for n in tree.root().descendants() {
            if is_w(n, "bookmarkStart") {
                if let (Some(id), Some(name)) = (w_attr(n, "id"), w_attr(n, "name").filter(|name| !name.starts_with('_'))) {
                    marks.push((id.to_string(), name.to_string(), String::new()));
                    open_marks.push(id.to_string());
                }
            } else if is_w(n, "bookmarkEnd") {
                if let Some(id) = w_attr(n, "id") {
                    open_marks.retain(|o| o != id);
                }
            } else if is_w(n, "t") && !n.ancestors().any(|a| is_w(a, "del")) {
                for (_, _, text) in marks.iter_mut().filter(|(id, _, _)| open_marks.contains(id)) {
                    text.push_str(n.text().unwrap_or_default());
                }
            }
            if is_w(n, "commentRangeStart") || is_w(n, "commentReference") {
                if let Some(id) = w_attr(n, "id") {
                    if !order.iter().any(|o| o == id) {
                        order.push(id.to_string());
                    }
                    if is_w(n, "commentRangeStart") {
                        open.push(id.to_string());
                        anchors.entry(id.to_string()).or_default();
                    }
                }
            } else if is_w(n, "commentRangeEnd") {
                if let Some(id) = w_attr(n, "id") {
                    open.retain(|o| o != id);
                }
            } else if is_w(n, "t") || is_w(n, "delText") {
                for id in &open {
                    anchors.entry(id.clone()).or_default().push_str(n.text().unwrap_or_default());
                }
            }
        }
    }
    let mut comments = Vec::new();
    if let Some(name) = comments_name {
        let tree = Tree::parse(package.part(&name)?)?;
        let threads = comment_thread::comments(package, &rels, doc_part)?;
        let mut entries: Vec<(usize, Value)> = Vec::new();
        for (k, node) in tree.root().children().filter(|n| is_w(*n, "comment")).enumerate() {
            let Some(id) = w_attr(node, "id") else { continue };
            let rank = order.iter().position(|o| o == id).unwrap_or(order.len() + k);
            let mut entry = json!({
                "id": id,
                "author": w_attr(node, "author").unwrap_or_default(),
                "initials": w_attr(node, "initials").unwrap_or_default(),
                "date": w_attr(node, "date").unwrap_or_default(),
                "text": text_of(node),
                "anchor": anchors.get(id).cloned().unwrap_or_default(),
            });
            let thread = threads.iter().find(|comment| comment.id == id);
            if let Some(parent) = thread.and_then(|comment| comment.parent.as_ref()) {
                entry["parent"] = json!(parent);
            }
            if thread.is_some_and(|comment| comment.done) {
                entry["done"] = json!(true);
            }
            entries.push((rank, entry));
        }
        entries.sort_by_key(|(rank, _)| *rank);
        comments = entries.into_iter().map(|(_, value)| value).collect();
    }
    let bookmarks = marks.into_iter().map(|(_, name, text)| json!({ "name": name, "text": text })).collect();
    Ok(Summary { comments, revisions, bookmarks })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve_body(body: &str, accept: bool) -> DltResult<String> {
        let xml = format!(r#"<w:document xmlns:w="{NS_W}"><w:body>{body}</w:body></w:document>"#);
        let tree = Tree::parse(xml.as_bytes())?;
        let mut resolver = Resolver::new(&tree, accept, None)?;
        let mut out = Vec::new();
        resolver.emit(tree.root(), false, &mut out)?;
        let text = String::from_utf8(out).unwrap();
        Ok(text[text.find("<w:body>").unwrap() + 8..text.rfind("</w:body>").unwrap()].to_string())
    }

    #[test]
    fn insertions_and_deletions_are_kept_or_removed_and_deleted_text_comes_back() {
        let body = r#"<w:p><w:r><w:t>a </w:t></w:r><w:ins w:id="1" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:t>new</w:t></w:r></w:ins><w:del w:id="2" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:rPr><w:b/></w:rPr><w:delText xml:space="preserve">old</w:delText></w:r></w:del></w:p>"#;
        assert_eq!(resolve_body(body, true).unwrap(), r#"<w:p><w:r><w:t>a </w:t></w:r><w:r><w:t>new</w:t></w:r></w:p>"#);
        assert_eq!(resolve_body(body, false).unwrap(), r#"<w:p><w:r><w:t>a </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">old</w:t></w:r></w:p>"#);
    }

    #[test]
    fn a_removed_paragraph_mark_joins_the_next_paragraph_which_keeps_its_properties() {
        let deleted = r#"<w:p><w:pPr><w:pStyle w:val="H1"/><w:rPr><w:del w:id="1" w:author="A" w:date="2026-01-01T00:00:00Z"/></w:rPr></w:pPr><w:r><w:t>one</w:t></w:r></w:p><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>two</w:t></w:r></w:p>"#;
        assert_eq!(resolve_body(deleted, true).unwrap(), r#"<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>one</w:t></w:r><w:r><w:t>two</w:t></w:r></w:p>"#);
        assert_eq!(resolve_body(deleted, false).unwrap(), r#"<w:p><w:pPr><w:pStyle w:val="H1"/><w:rPr></w:rPr></w:pPr><w:r><w:t>one</w:t></w:r></w:p><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>two</w:t></w:r></w:p>"#);
    }

    #[test]
    fn property_changes_keep_or_restore_the_recorded_properties() {
        let body = r#"<w:p><w:pPr><w:jc w:val="center"/><w:pPrChange w:id="3" w:author="A" w:date="2026-01-01T00:00:00Z"><w:pPr><w:ind w:left="720"/></w:pPr></w:pPrChange></w:pPr><w:r><w:rPr><w:b/><w:rPrChange w:id="4" w:author="A" w:date="2026-01-01T00:00:00Z"><w:rPr><w:i/></w:rPr></w:rPrChange></w:rPr><w:t>x</w:t></w:r></w:p>"#;
        assert_eq!(resolve_body(body, true).unwrap(), r#"<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>x</w:t></w:r></w:p>"#);
        assert_eq!(resolve_body(body, false).unwrap(), r#"<w:p><w:pPr><w:ind w:left="720"/></w:pPr><w:r><w:rPr><w:i/></w:rPr><w:t>x</w:t></w:r></w:p>"#);
    }

    #[test]
    fn removed_content_keeps_its_range_marks_and_takes_its_comment_reference() {
        let body = r#"<w:p><w:del w:id="5" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:delText>a</w:delText></w:r><w:bookmarkStart w:id="9" w:name="b"/><w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:commentReference w:id="7"/></w:r></w:del><w:r><w:t>z</w:t></w:r></w:p>"#;
        let xml = format!(r#"<w:document xmlns:w="{NS_W}"><w:body>{body}</w:body></w:document>"#);
        let tree = Tree::parse(xml.as_bytes()).unwrap();
        let mut resolver = Resolver::new(&tree, true, None).unwrap();
        let mut out = Vec::new();
        resolver.emit(tree.root(), false, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains(r#"<w:p><w:bookmarkStart w:id="9" w:name="b"/><w:r><w:t>z</w:t></w:r></w:p>"#), "{text}");
        assert_eq!(resolver.removed_comments, BTreeSet::from(["7".to_string()]));
    }

    #[test]
    fn rows_are_kept_or_removed_and_unmeasured_kinds_refuse() {
        let row = |mark: &str, text: &str| format!(r#"<w:tr><w:trPr>{mark}</w:trPr><w:tc><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc></w:tr>"#);
        let table = format!(r#"<w:tbl><w:tblGrid><w:gridCol w:w="100"/></w:tblGrid>{}{}</w:tbl><w:p/>"#, row("", "keep"), row(r#"<w:ins w:id="1" w:author="A" w:date="2026-01-01T00:00:00Z"/>"#, "new"));
        let accepted = resolve_body(&table, true).unwrap();
        assert!(accepted.contains("new") && !accepted.contains("<w:ins"), "{accepted}");
        let rejected = resolve_body(&table, false).unwrap();
        assert!(!rejected.contains("new") && rejected.contains("keep"), "{rejected}");
        let merge = r#"<w:tbl><w:tr><w:tc><w:tcPr><w:cellMerge w:id="1" w:author="A" w:vMerge="cont"/></w:tcPr><w:p/></w:tc></w:tr></w:tbl><w:p/>"#;
        assert!(resolve_body(merge, true).is_err());
        let before_table = r#"<w:p><w:pPr><w:rPr><w:del w:id="1" w:author="A" w:date="2026-01-01T00:00:00Z"/></w:rPr></w:pPr><w:r><w:t>a</w:t></w:r></w:p><w:tbl><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl><w:p/>"#;
        assert!(resolve_body(before_table, true).is_err());
    }

    #[test]
    fn text_marks_split_their_run_and_keep_its_properties() {
        let xml = format!(r#"<w:document xmlns:w="{NS_W}"><w:body><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>ab{RANGE_START}cd{RANGE_END}e</w:t></w:r></w:p></w:body></w:document>"#);
        let out = replace_text_marks(xml.as_bytes(), &[(RANGE_START, "[S]".into()), (RANGE_END, "[E]".into())]).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains(r#"<w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">ab</w:t></w:r>[S]<w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">cd</w:t></w:r>[E]<w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">e</w:t></w:r>"#),
            "{text}"
        );
    }
}
