//! Encoder: flow model plus the original package to new package bytes.
//!
//! A block whose canonical form equals the original one is copied byte-for-byte. A changed block is
//! regenerated: its original start tag and every unmodelled child are kept, and only the modelled
//! properties and text are written. A new block is generated from the model. Vertical-merge continuation
//! cells are not in the model, so the writer copies them from the original row.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};

use designllm_contracts::{
    sha256, AssetStore, DltError, DltResult, ErrorCode, FlowBlock, FlowDocument, Id, Node as ModelNode, OpaqueRegion, PageSetup,
    Paragraph, PreservationManifest, Section, Table, TableCell, TextRun,
};
use designllm_package::opc::{self, ContentTypes, Relationship};
use designllm_package::xml::{self as bx, Splice};
use designllm_package::Package;
use roxmltree::Node;
use serde_json::Value;

use crate::binding::{self, BoundNode};
use crate::diag;
use crate::model::{self, Rec, Records, Revision};
use crate::ops::State;
use crate::parse::{self, OriginalPicture, Parsed};
use crate::props::{self, ParaProps, RunProps};
use crate::styles::{self, StyleTable};
use crate::theme::Theme;
use crate::tree::{self, elements, is_ns, is_w, w_attr, Part, StartTag, Tree, NS_A, NS_PIC, NS_R, NS_W, NS_WP};
use crate::units;

pub use designllm_package::opc::{CONTENT_TYPES_PART, REL_IMAGE, REL_OFFICE_DOCUMENT};
pub const REL_STYLES: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles";
/// Relationship type of `word/numbering.xml`.
pub const REL_NUMBERING: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering";
/// Relationship type of the comments part (`word/comments.xml`).
pub const REL_COMMENTS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments";
/// The relationship types of the comment parts that Word writes beside `comments.xml`.
pub(crate) const REL_COMMENTS_EXTENDED: &str = "http://schemas.microsoft.com/office/2011/relationships/commentsExtended";
pub(crate) const REL_COMMENTS_IDS: &str = "http://schemas.microsoft.com/office/2016/09/relationships/commentsIds";
pub(crate) const REL_COMMENTS_EXTENSIBLE: &str = "http://schemas.microsoft.com/office/2018/08/relationships/commentsExtensible";
const REL_HYPERLINK: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink";
/// Content type of `word/numbering.xml`.
pub(crate) const CT_NUMBERING: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml";
pub(crate) const CT_DOCUMENT_MAIN: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
pub(crate) const CT_STYLES: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml";
pub const MAIN_DOCUMENT_PART: &str = "word/document.xml";
pub const STYLES_PART: &str = "word/styles.xml";
pub const DOCUMENT_RELS_PART: &str = "word/_rels/document.xml.rels";

/// A picture inserted by a change (not present in the original package).
#[derive(Clone, Debug)]
pub struct NewPicture {
    pub rel_id: String,
    pub part: String,
    pub extension: String,
    pub mime: String,
    pub bytes: Vec<u8>,
    pub docpr_id: u32,
}

/// Native record of a paragraph, read out of [`Rec`].
struct ParaRec {
    path: Option<Vec<usize>>,
    direct: BTreeSet<String>,
    tail: Vec<usize>,
    revision: Option<Revision>,
    /// The `w:numId` of the paragraph's list.
    list: Option<u32>,
    /// The original element this paragraph is a later part of (393).
    split_from: Option<Vec<usize>>,
    /// The paragraph's mark is new: the tracked change of its element's mark is left out (393).
    fresh_mark: bool,
    /// The date of a tracked change of the paragraph's properties: its element's `w:pPr` is written as `w:pPrChange` (394).
    format_change: Option<String>,
    /// Field characters and code deleted with their field as a tracked change, by child index, with its date (414b).
    tracked_deleted: BTreeMap<usize, String>,
}

impl ParaRec {
    /// The original element whose children the paragraph's runs index.
    fn element(&self) -> Option<&Vec<usize>> {
        self.path.as_ref().or(self.split_from.as_ref())
    }
}

fn encode_error(message: impl Into<String>) -> DltError {
    DltError::new(ErrorCode::Internal, message.into())
}

/// Remaining original regions after marker removals, for all parts of the same source paragraph.
pub struct RemovedMarker {
    owners: Vec<Id>,
    kept: Vec<OpaqueRegion>,
}

/// Result of a native encode: the package bytes, and the original parts the encode dropped because nothing
/// references them after the change (the media of pictures that the change replaced or removed).
pub struct Encoded {
    pub bytes: Vec<u8>,
    pub released_parts: Vec<String>,
    /// Replacement regions for paragraphs where the save removes markers.
    pub removed_markers: Vec<RemovedMarker>,
}

/// The first `wp:docPr` id past those of `tree` and of the pictures a change adds (`media`).
fn next_drawing_id(tree: &Tree, media: &BTreeMap<Id, NewPicture>) -> u32 {
    let read = tree
        .root()
        .descendants()
        .filter(|n| is_ns(*n, NS_WP, "docPr"))
        .filter_map(|n| n.attribute("id").and_then(|v| v.parse::<u32>().ok()))
        .max()
        .unwrap_or(0);
    read.max(media.values().map(|picture| picture.docpr_id).max().unwrap_or(0)) + 1
}

/// Encodes `state` into a new package. `base_styles` is the table parsed from the original styles part
/// (without overrides); the merged table is derived from `state.overrides`.
pub fn encode_package(package_bytes: &[u8], state: &State, base_styles: &StyleTable, assets: &dyn AssetStore) -> DltResult<Vec<u8>> {
    Ok(encode_detailed(package_bytes, state, base_styles, assets)?.bytes)
}

/// [`encode_package`] that also reports the original parts it dropped.
pub fn encode_detailed(package_bytes: &[u8], state: &State, base_styles: &StyleTable, assets: &dyn AssetStore) -> DltResult<Encoded> {
    let mut package = crate::guard::open_input_package(package_bytes)?;
    let doc_part = main_document_part(&package)?;
    let doc_bytes = package.part(&doc_part)?.to_vec();
    let rels = read_rels(&package, &doc_part)?;
    let rels_map: BTreeMap<String, String> = rels.iter().map(|r| (r.id.clone(), opc::resolve_target(&doc_part, &r.target).unwrap_or_default())).collect();
    let original = {
        let read = |name: &str| package.part(name).ok().map(|b| b.to_vec());
        parse::parse_document(&doc_bytes, base_styles, &rels_map, &read)?
    };
    // The markers that the save takes out or writes back. A range that would be left open is refused here.
    let plan = plan_markers(&doc_bytes, &package, &doc_part, &original, state)?;
    // The footnotes and endnotes `insert_footnote` and `insert_endnote` made take the ids after the notes of the file
    // (`footnote.rs`).
    let new_notes = crate::footnote::plan(&package, &doc_part, &state.document, &state.records)?;
    let note_ids = &new_notes.ids;
    let media = plan_media(state, &original, &doc_part, &doc_bytes, &package, assets)?;
    // A model equal to the original keeps the original document part. The body writer rebuilds the body from
    // the model, and the model holds neither XML comments nor processing instructions, so a rewrite would drop them.
    // Node ids are compared out: a fresh parse assigns new ids, so only the canonical content is compared. The list
    // references are compared as well, since the canonical form does not carry them. A deleted paragraph mark is not
    // part of that content either, so a body that has one is always written.
    let canon = |document: &FlowDocument| -> Vec<Value> { model::flatten(document).into_iter().map(|f| f.canon).collect() };
    let deleted_mark = state.records.values().any(|rec| matches!(rec, Rec::Paragraph { revision: Some(Revision::Deleted { .. }), .. }));
    if deleted_mark
        || canon(&state.document) != canon(&original.document)
        || list_refs(&state.records) != list_refs(&original.records)
        || !plan.is_empty()
    {
        let bindings = binding::resolve_controls(&package, &doc_bytes, &original.sdt_wrappers)?;
        // The targets of the external links, which a link deleted as a tracked change is written with (`HYPERLINK`, 414b).
        let link_targets: BTreeMap<String, String> =
            rels.iter().filter(|r| r.external && r.rel_type == REL_HYPERLINK).map(|r| (r.id.clone(), r.target.clone())).collect();
        let references = DocumentRefs { bindings: &bindings, note_ids, link_targets: &link_targets };
        let (document, values) = write_document(&doc_bytes, &original, state, &media, &base_styles.theme, &plan, references)?;
        package.set_part(&doc_part, document)?;
        // A data-bound control's new text goes to its bound node too: Word fills the control from it on open.
        let mut by_part: BTreeMap<String, Vec<(std::ops::Range<usize>, String)>> = BTreeMap::new();
        for (node, text) in values {
            by_part.entry(node.part).or_default().push((node.element, text));
        }
        for (part, values) in by_part {
            let bytes = package.part(&part)?.to_vec();
            package.set_part(&part, binding::write_values(&bytes, &values)?)?;
        }
    }
    if !plan.comments.is_empty() {
        if let Some(name) = related_part(&rels, &doc_part, REL_COMMENTS) {
            if package.has_part(&name) {
                let bytes = package.part(&name)?.to_vec();
                sync_comment_side_parts(&mut package, &rels, &doc_part, &bytes, &plan.comments)?;
                package.set_part(&name, drop_comment_entries(&bytes, &plan.comments)?)?;
            }
        }
    }

    // A picture the change removed or replaced releases its relationship, unless the rewritten body still names
    // it (protected XML may). Its media part is dropped afterwards only when no relationship targets it any more.
    let used = referenced_relationships(package.part(&doc_part)?)?;
    let released = released_pictures(state, &original);
    let dropped: Vec<&OriginalPicture> = released.into_iter().filter(|picture| !used.contains(&picture.rel_id)).collect();
    let dropped_rels: BTreeSet<String> = dropped.iter().map(|picture| picture.rel_id.clone()).collect();
    let dropped_parts: BTreeSet<String> = dropped.iter().map(|picture| picture.part.clone()).collect();

    if !state.overrides.is_empty() {
        let name = styles_part(&rels, &doc_part);
        let bytes = package.part(&name)?.to_vec();
        let mut merged = base_styles.clone();
        merged.apply_overrides(&state.overrides);
        let rewritten = styles::write_style_overrides(&bytes, &merged, &state.overrides)?;
        package.set_part(&name, rewritten)?;
    }

    let rels_part = opc::rels_part_for(&doc_part);
    if !media.is_empty() {
        for picture in media.values() {
            package.set_part(&picture.part, picture.bytes.clone())?;
        }
        // Pictures with the same bytes share one part and one relationship: one entry per relationship id.
        let distinct: BTreeMap<&str, &NewPicture> = media.values().map(|picture| (picture.rel_id.as_str(), picture)).collect();
        let mut updated_rels: Vec<Relationship> = rels.iter().filter(|r| !dropped_rels.contains(&r.id)).cloned().collect();
        for picture in distinct.values() {
            updated_rels.push(Relationship {
                id: picture.rel_id.clone(),
                rel_type: REL_IMAGE.to_string(),
                target: picture.part.strip_prefix(folder_of(&doc_part)).unwrap_or(&picture.part).to_string(),
                external: false,
            });
        }
        package.set_part(&rels_part, opc::rels_to_xml(&updated_rels))?;
        let mut content_types = ContentTypes::parse(package.part(CONTENT_TYPES_PART)?)?;
        for picture in distinct.values() {
            if content_types.content_type_for(&picture.part).is_none() {
                content_types.set_default(&picture.extension, &picture.mime);
            }
        }
        package.set_part(CONTENT_TYPES_PART, content_types.to_xml())?;
    } else if !dropped_rels.is_empty() {
        let rels_bytes = package.part(&rels_part)?.to_vec();
        package.set_part(&rels_part, remove_relationships(&rels_bytes, &dropped_rels)?)?;
    }

    write_created_lists(&mut package, &state.records, &doc_part)?;
    crate::footnote::drop_dereferenced(&mut package, &doc_part, &doc_bytes)?;
    crate::footnote::write(&mut package, &doc_part, &new_notes)?;
    crate::footnote::mark_deleted(&mut package, &doc_part, &doc_bytes)?;
    let released_parts = drop_unused_parts(&mut package, dropped_parts)?;
    Ok(Encoded { bytes: package.encode()?, released_parts, removed_markers: plan.anchors })
}

/// Writes the definitions of the lists that DesignLLMTool created into the numbering part of `doc_part`. A definition the
/// file has already must be of the same kind (the list is reused, not written again). The part (`numbering.xml` next to
/// the document part), its relationship and its content type are added when the package has none.
fn write_created_lists(package: &mut Package, records: &Records, doc_part: &str) -> DltResult<()> {
    let created = model::created_lists(records);
    if created.is_empty() {
        return Ok(());
    }
    let mut rels = read_rels(package, doc_part)?;
    let related = related_part(&rels, doc_part, REL_NUMBERING).is_some();
    let name = numbering_part(&rels, doc_part);
    let original = package.part(&name).ok().map(|bytes| bytes.to_vec());
    let numbering = crate::numbering::Numbering::parse(original.as_deref())?;
    let mut fresh = Vec::new();
    for (num_id, list) in created {
        if numbering.has_list(num_id) {
            if numbering.level(num_id, 0).map(|level| level.fmt.kind()) != Some(list.kind) {
                return Err(encode_error(format!("list definition {num_id} is in numbering.xml with another kind")));
            }
            continue;
        }
        fresh.push((num_id, list));
    }
    if fresh.is_empty() {
        return Ok(());
    }
    let base = original.unwrap_or_else(|| crate::numbering::EMPTY_NUMBERING.as_bytes().to_vec());
    let abstracts: Vec<String> = fresh
        .iter()
        .map(|(_, list)| crate::numbering::created_abstract_xml(list.abstract_id, &list.kind, list.marker.as_deref(), list.template))
        .collect::<DltResult<_>>()?;
    let nums: Vec<String> = fresh.iter().map(|(num_id, list)| crate::numbering::created_num_xml(*num_id, list.abstract_id)).collect();
    package.set_part(&name, crate::numbering::with_definitions(&base, &abstracts, &nums)?)?;
    if !related {
        // A new part is related from the document and typed in the content types.
        if rels.iter().all(|rel| rel.id != "rIdDltNumbering") {
            rels.push(Relationship {
                id: "rIdDltNumbering".to_string(),
                rel_type: REL_NUMBERING.to_string(),
                target: "numbering.xml".to_string(),
                external: false,
            });
        }
        package.set_part(&opc::rels_part_for(doc_part), opc::rels_to_xml(&rels))?;
        let mut content_types = ContentTypes::parse(package.part(CONTENT_TYPES_PART)?)?;
        content_types.set_override(&format!("/{name}"), CT_NUMBERING);
        package.set_part(CONTENT_TYPES_PART, content_types.to_xml())?;
    }
    Ok(())
}

/// Name of the main document part, from the package relationships (default `word/document.xml`).
pub fn main_document_part(package: &Package) -> DltResult<String> {
    let rels_bytes = package.part("_rels/.rels")?;
    let rels = opc::parse_rels(rels_bytes)?;
    let target = rels
        .iter()
        .find(|r| r.rel_type == REL_OFFICE_DOCUMENT && !r.external)
        .map(|r| opc::resolve_target("", &r.target))
        .transpose()?
        .unwrap_or_else(|| MAIN_DOCUMENT_PART.to_string());
    if !package.has_part(&target) {
        return Err(DltError::invalid(format!("the package has no main document part {target}")));
    }
    Ok(target)
}

/// The element paths of the records that own markers: paragraphs, tables, pictures and opaque blocks.
fn owner_paths(records: &Records) -> BTreeSet<Vec<usize>> {
    records
        .values()
        .filter_map(|rec| match rec {
            Rec::Paragraph { path, split_from, .. } => path.clone().or_else(|| split_from.clone()),
            Rec::Table { path, .. } | Rec::Image { path } => path.clone(),
            Rec::Opaque { path } => Some(path.clone()),
            Rec::Run { .. } | Rec::Section { .. } | Rec::Clip { .. } => None,
        })
        .collect()
}

/// A paragraph with an original path: its model ids, and the child indices of its markers that the model holds. A marker
/// is held as the `lead` of a run, or as the `tail` of the paragraph.
#[derive(Default)]
struct ParaSlots {
    ids: Vec<Id>,
    held: BTreeSet<usize>,
    tail: BTreeSet<usize>,
}

/// The paragraphs of `document` that have an original path, by that path.
fn paragraph_slots(document: &FlowDocument, records: &Records) -> BTreeMap<Vec<usize>, ParaSlots> {
    let mut out: BTreeMap<Vec<usize>, ParaSlots> = BTreeMap::new();
    designllm_flow::tree::for_each_paragraph(document, |p| {
        let rec = records.get(&p.id);
        let (Some(path), Some(Rec::Paragraph { tail, .. })) = (model::element_path(rec), rec) else { return };
        // The parts of a paragraph that Enter split (393) share its element's slots; the first part names them.
        let slots = out.entry(path.clone()).or_default();
        slots.ids.push(p.id.clone());
        slots.tail.extend(tail.iter().copied());
        slots.held.extend(tail.iter().copied());
        for run in &p.runs {
            if let Some(Rec::Run { lead, .. }) = records.get(&run.id) {
                slots.held.extend(lead.iter().copied());
            }
        }
    });
    out
}

/// The child indices of the atom runs (pictures, fields, note references) of each paragraph with an original path, by that
/// path. An atom copied from another paragraph (`Rec::Run::from`) is not counted: its index is that paragraph's. Nor is an atom
/// deleted as a tracked change (record 414): it is written inside a new `w:del`, no longer a child of the paragraph.
fn atom_slots(document: &FlowDocument, records: &Records) -> BTreeMap<Vec<usize>, BTreeSet<usize>> {
    let mut out: BTreeMap<Vec<usize>, BTreeSet<usize>> = BTreeMap::new();
    designllm_flow::tree::for_each_paragraph(document, |p| {
        let Some(path) = model::element_path(records.get(&p.id)) else { return };
        let slots = out.entry(path.clone()).or_default();
        for run in &p.runs {
            if let Some(Rec::Run { atom: true, origin: Some(index), from: None, revision, .. }) = records.get(&run.id) {
                if matches!(revision, Some(model::Revision::Deleted { .. })) {
                    continue;
                }
                slots.insert(*index);
            }
        }
    });
    out
}

/// The markers of each paragraph with an original path that a tracked deletion took with their field (`tracked_deleted`, 414b), as
/// (paragraph path, child index): the save writes them inside a new `w:del`. `held` are the markers each paragraph holds.
fn tracked_field_slots(document: &FlowDocument, records: &Records, held: &BTreeMap<Vec<usize>, ParaSlots>) -> Vec<(Vec<usize>, usize)> {
    let mut out = BTreeSet::new();
    designllm_flow::tree::for_each_paragraph(document, |p| {
        let rec = records.get(&p.id);
        let (Some(path), Some(Rec::Paragraph { tracked_deleted, .. })) = (model::element_path(rec), rec) else { return };
        let Some(slots) = held.get(path) else { return };
        out.extend(tracked_deleted.iter().filter(|(index, _)| slots.held.contains(index)).map(|(index, _)| (path.clone(), *index)));
    });
    out.into_iter().collect()
}

/// The atoms of the original paragraphs that stay and that the edited model no longer holds (deleted with a text edit,
/// record 410), as (paragraph path, child index).
fn dropped_atom_slots(original: &FlowDocument, original_records: &Records, document: &FlowDocument, records: &Records) -> Vec<(Vec<usize>, usize)> {
    let now = atom_slots(document, records);
    atom_slots(original, original_records)
        .into_iter()
        .filter_map(|(path, then)| now.get(&path).map(|held| (path, then.difference(held).copied().collect::<Vec<_>>())))
        .flat_map(|(path, indices)| indices.into_iter().map(move |index| (path.clone(), index)))
        .collect()
}

/// What an original marker is.
enum Kind {
    /// A comment range start, range end or reference, by the comment's `w:id`.
    Comment(String),
    /// A bookmark, permission or move range end, by family and `w:id`.
    Range(&'static str, String),
    /// A field character.
    Field,
}

/// Where a marker stands once the edit is applied.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Standing {
    /// Its paragraph is removed.
    Gone,
    /// Its paragraph stays, and the model no longer holds it: the edit dropped it with the text it marked.
    Dropped,
    /// It stays where it is.
    Held,
}

/// A marker of the original body: what it is, where it stands, and its slot when it is a direct child of a paragraph
/// (the paragraph path and the child index).
struct Marker {
    kind: Kind,
    standing: Standing,
    slot: Option<(Vec<usize>, usize)>,
    /// A comment range start or end (not a comment reference).
    range: bool,
}

/// Walks the original body in document order and records each marker with its standing.
struct MarkerScan<'a> {
    /// The owners of the original records, by element path.
    owners: &'a BTreeSet<Vec<usize>>,
    /// The owners that the edited records keep, by element path.
    kept: &'a BTreeSet<Vec<usize>>,
    before: &'a BTreeMap<Vec<usize>, ParaSlots>,
    after: &'a BTreeMap<Vec<usize>, ParaSlots>,
    markers: Vec<Marker>,
    /// The standing of each field begin that is still open.
    open_fields: Vec<Standing>,
    field_crossing: bool,
}

impl MarkerScan<'_> {
    /// Visits the element children below `node`. `owner` is the path length of the nearest owner above them.
    fn walk(&mut self, node: Node<'_, '_>, path: &mut Vec<usize>, owner: Option<usize>) {
        for (index, child) in elements(node).into_iter().enumerate() {
            path.push(index);
            let here = if self.owners.contains(path.as_slice()) { Some(path.len()) } else { owner };
            self.mark(child, path.as_slice(), here);
            self.walk(child, path, here);
            path.pop();
        }
    }

    fn mark(&mut self, node: Node<'_, '_>, path: &[usize], owner: Option<usize>) {
        let (standing, slot) = self.standing(path, owner);
        let family = match node.tag_name().namespace() {
            Some(NS_W) => match node.tag_name().name() {
                "bookmarkStart" | "bookmarkEnd" => Some("bookmark"),
                "permStart" | "permEnd" => Some("permission"),
                "moveFromRangeStart" | "moveFromRangeEnd" | "moveToRangeStart" | "moveToRangeEnd" => Some("move"),
                "commentRangeStart" | "commentRangeEnd" | "commentReference" => Some("comment"),
                _ => None,
            },
            _ => None,
        };
        if let (Some(family), Some(id)) = (family, w_attr(node, "id")) {
            let kind = if family == "comment" { Kind::Comment(id.to_string()) } else { Kind::Range(family, id.to_string()) };
            let range = family == "comment" && !is_w(node, "commentReference");
            self.markers.push(Marker { kind, standing, slot: slot.clone(), range });
        }
        if is_w(node, "fldChar") {
            match w_attr(node, "fldCharType") {
                Some("begin") => self.open_fields.push(standing),
                Some("end") => {
                    if let Some(begin) = self.open_fields.pop() {
                        self.field_crossing |= (begin == Standing::Gone) != (standing == Standing::Gone);
                    }
                }
                _ => {}
            }
            self.markers.push(Marker { kind: Kind::Field, standing, slot, range: false });
        }
    }

    /// The standing of a marker at `path` below the owner at path length `owner`, and its slot in that owner.
    fn standing(&self, path: &[usize], owner: Option<usize>) -> (Standing, Option<(Vec<usize>, usize)>) {
        let Some(len) = owner else { return (Standing::Held, None) };
        let owner_path = &path[..len];
        if !self.kept.contains(owner_path) {
            return (Standing::Gone, None);
        }
        let Some(&index) = path.get(len) else { return (Standing::Held, None) };
        let slot = (owner_path.to_vec(), index);
        match (self.before.get(owner_path), self.after.get(owner_path)) {
            (Some(before), Some(after)) if before.held.contains(&index) && !after.held.contains(&index) => (Standing::Dropped, Some(slot)),
            _ => (Standing::Held, Some(slot)),
        }
    }
}

/// What a save does to the markers of the original body. Decided once for each save.
#[derive(Default)]
struct MarkerPlan {
    /// Comments whose markers all leave the document. Their `w:comment` entries leave the comments part.
    comments: BTreeSet<String>,
    /// Paragraphs (by path) with a marker that the save takes out or writes back. The writer rebuilds them from the model.
    rebuilt: BTreeSet<Vec<usize>>,
    /// Per paragraph path: the markers that are written back before the first run.
    restored_lead: BTreeMap<Vec<usize>, Vec<usize>>,
    /// Per paragraph path: the markers that are written back after the last run.
    restored_tail: BTreeMap<Vec<usize>, Vec<usize>>,
    /// Replacement regions for paragraphs where the save removes markers.
    anchors: Vec<RemovedMarker>,
}

impl MarkerPlan {
    fn is_empty(&self) -> bool {
        self.comments.is_empty() && self.rebuilt.is_empty()
    }

    /// Whether the block at `path` (a paragraph, or a table with one in it) is rebuilt rather than copied.
    fn touches(&self, path: &[usize]) -> bool {
        self.rebuilt.iter().any(|rebuilt| rebuilt.starts_with(path))
    }
}

/// Works out what a save does to the markers of the original body, from the edited records.
///
/// An edit that replaces the text of a paragraph drops the markers of that paragraph from the model. A comment whose
/// markers all leave the document is removed with its `w:comment` entry. Any other dropped marker is written back where
/// it was, so a bookmark keeps its range, and a comment with a marker that stays keeps all of its markers. A range or a
/// field that has one end in a removed paragraph and another end that stays cannot be written, so the save is refused.
fn plan_markers(doc_bytes: &[u8], package: &Package, doc_part: &str, original: &Parsed, state: &State) -> DltResult<MarkerPlan> {
    let owners = owner_paths(&original.records);
    let kept = owner_paths(&state.records);
    let before = paragraph_slots(&original.document, &original.records);
    let after = paragraph_slots(&state.document, &state.records);
    let removed_any = owners.iter().any(|path| !kept.contains(path));
    let dropped_any = before.iter().any(|(path, slots)| after.get(path).is_some_and(|now| slots.held.iter().any(|i| !now.held.contains(i))));
    let dropped_atoms = dropped_atom_slots(&original.document, &original.records, &state.document, &state.records);
    let tracked_fields = tracked_field_slots(&state.document, &state.records, &after);
    if !removed_any && !dropped_any && dropped_atoms.is_empty() && tracked_fields.is_empty() {
        return Ok(MarkerPlan::default());
    }
    let tree = Tree::parse(doc_bytes)?;
    let mut scan = MarkerScan {
        owners: &owners,
        kept: &kept,
        before: &before,
        after: &after,
        markers: Vec::new(),
        open_fields: Vec::new(),
        field_crossing: false,
    };
    scan.walk(tree.root(), &mut Vec::new(), None);
    let (markers, field_crossing) = (scan.markers, scan.field_crossing);

    // The markers of each comment or range, by family and `w:id`.
    let mut ranges: BTreeMap<(&str, &str), Vec<usize>> = BTreeMap::new();
    for (index, marker) in markers.iter().enumerate() {
        match &marker.kind {
            Kind::Comment(id) => ranges.entry(("comment", id.as_str())).or_default().push(index),
            Kind::Range(family, id) => ranges.entry((*family, id.as_str())).or_default().push(index),
            Kind::Field => {}
        }
    }
    for ((family, _), members) in &ranges {
        let gone = members.iter().any(|&m| markers[m].standing == Standing::Gone);
        let kept_end = members.iter().any(|&m| match markers[m].standing {
            Standing::Held => true,
            // A dropped end of a comment leaves with the comment's other markers.
            Standing::Dropped => *family != "comment",
            Standing::Gone => false,
        });
        if gone && kept_end {
            return Err(crossing_refused(format!("a {family} range spans a removed paragraph and a kept one")));
        }
    }
    if field_crossing {
        return Err(crossing_refused("a field spans a removed paragraph and a kept one".to_string()));
    }

    // A comment is removed when none of its markers stays in the document.
    let mut comments: BTreeSet<String> = ranges
        .iter()
        .filter(|((family, _), members)| *family == "comment" && members.iter().all(|&m| markers[m].standing != Standing::Held))
        .map(|((_, id), _)| id.to_string())
        .collect();
    if !comments.is_empty() {
        let mut skip = vec![doc_part.to_string()];
        skip.extend(related_part(&read_rels(package, doc_part)?, doc_part, REL_COMMENTS));
        // A comment that a header, a footer or a note also refers to stays, since only the body is edited here.
        let elsewhere = foreign_comment_ids(package, &skip)?;
        comments.retain(|id| !elsewhere.contains(id));
    }

    // A comment whose whole range leaves while its reference stays keeps its entry (Word keeps the comment at its point,
    // cmt/notrack/whole). Its range markers are removed, not written back.
    let mut detached: BTreeSet<String> = BTreeSet::new();
    for ((family, id), members) in &ranges {
        if *family != "comment" || comments.contains(*id) {
            continue;
        }
        let held_range = members.iter().any(|&m| markers[m].standing == Standing::Held && markers[m].range);
        let held_reference = members.iter().any(|&m| markers[m].standing == Standing::Held && !markers[m].range);
        let dropped_range = members.iter().any(|&m| markers[m].standing == Standing::Dropped && markers[m].range);
        let dropped_other = members.iter().any(|&m| markers[m].standing == Standing::Dropped && !markers[m].range);
        if !held_range && held_reference && dropped_range && !dropped_other {
            detached.insert(id.to_string());
        }
    }
    // The dropped slots of each paragraph, with the comment that each marker belongs to (if any).
    let mut slots: BTreeMap<(Vec<usize>, usize), Vec<Option<String>>> = BTreeMap::new();
    for marker in &markers {
        if let (Standing::Dropped, Some(slot)) = (marker.standing, &marker.slot) {
            let comment = match &marker.kind {
                Kind::Comment(id) => Some(id.clone()),
                Kind::Range(..) | Kind::Field => None,
            };
            slots.entry(slot.clone()).or_default().push(comment);
        }
    }
    // A slot that holds anything besides removable comments is written back, and so is each comment in it: a comment
    // keeps all of its markers or none of them.
    loop {
        let mut changed = false;
        for members in slots.values() {
            if !members.iter().all(|m| m.as_ref().is_some_and(|id| comments.contains(id) || detached.contains(id))) {
                for id in members.iter().flatten() {
                    changed |= comments.remove(id);
                    changed |= detached.remove(id);
                }
            }
        }
        if !changed {
            break;
        }
    }
    // A comment with a marker in a removed paragraph cannot keep its other markers.
    for ((family, id), members) in &ranges {
        let gone = members.iter().any(|&m| markers[m].standing == Standing::Gone);
        if *family == "comment" && gone && !comments.contains(*id) {
            return Err(crossing_refused("a comment range spans a removed paragraph and a kept one".to_string()));
        }
    }

    let mut fields_deleted: BTreeSet<(Vec<usize>, usize)> = BTreeSet::new();
    designllm_flow::tree::for_each_paragraph(&state.document, |p| {
        let rec = state.records.get(&p.id);
        if let (Some(path), Some(Rec::Paragraph { deleted, .. })) = (model::element_path(rec), rec) {
            fields_deleted.extend(deleted.iter().map(|index| (path.clone(), *index)));
        }
    });
    let mut plan = MarkerPlan::default();
    let mut removed_slots = Vec::new();
    for ((owner, index), members) in &slots {
        plan.rebuilt.insert(owner.clone());
        // The characters and code of a field that an edit deleted whole (410b) leave with it.
        let field_deleted = fields_deleted.contains(&(owner.clone(), *index));
        if field_deleted || members.iter().all(|m| m.as_ref().is_some_and(|id| comments.contains(id) || detached.contains(id))) {
            removed_slots.push((owner.clone(), *index));
        } else if before[owner].tail.contains(index) {
            plan.restored_tail.entry(owner.clone()).or_default().push(*index);
        } else {
            plan.restored_lead.entry(owner.clone()).or_default().push(*index);
        }
    }
    // A picture, a field or a note reference that a text edit deleted (410) leaves its paragraph the same way, and so do the
    // field code runs of a field deleted whole (410b), which are not markers.
    removed_slots.extend(dropped_atoms);
    // The field characters and code of a field deleted whole as a tracked change (414b) are written inside its new `w:del`, no
    // longer children of the paragraph.
    for slot in tracked_fields {
        if !removed_slots.contains(&slot) {
            plan.rebuilt.insert(slot.0.clone());
            removed_slots.push(slot);
        }
    }
    for slot in fields_deleted {
        if !removed_slots.contains(&slot) && after.contains_key(&slot.0) {
            plan.rebuilt.insert(slot.0.clone());
            removed_slots.push(slot);
        }
    }
    let mut gone: BTreeMap<Vec<usize>, BTreeSet<usize>> = BTreeMap::new();
    for (owner, index) in removed_slots {
        let (Some(_), Some(then)) = (after.get(&owner), before.get(&owner)) else {
            return Err(encode_error("a removed marker has no paragraph"));
        };
        let paragraph = tree::node_at(tree.root(), &owner).ok_or_else(|| encode_error("a removed marker has no element"))?;
        let children = elements(paragraph);
        let child = *children.get(index).ok_or_else(|| encode_error("a removed marker index is out of range"))?;
        // Markers of the same bytes are told apart by their order, as the parser numbers the atoms.
        let digest = sha256(tree.raw(&tree.span(child)));
        let earlier = children[..index].iter().filter(|c| sha256(tree.raw(&tree.span(**c))) == digest).count();
        let atoms = original.atoms.get(&then.ids[0]).map(Vec::as_slice).unwrap_or_default();
        let (position, _) = atoms
            .iter()
            .enumerate()
            .filter(|(_, atom)| atom.sha == digest)
            .nth(earlier)
            .ok_or_else(|| encode_error("a removed marker has no atom record"))?;
        gone.entry(owner).or_default().insert(position);
    }
    // The save reports cumulative removals. Always number survivors from the original, never from a prior edit's manifest.
    for (path, removed) in gone {
        let owners = &after[&path].ids;
        let mut counts = BTreeMap::new();
        let mut kept = Vec::new();
        for (index, atom) in original.atoms[&before[&path].ids[0]].iter().enumerate() {
            if removed.contains(&index) {
                continue;
            }
            let occ = counts.entry(&atom.qname).or_insert(0u32);
            kept.push(OpaqueRegion {
                part: doc_part.to_string(),
                anchor: format!("{}#{}[{occ}]", owners[0], atom.qname),
                sha256: atom.sha.clone(),
            });
            *occ += 1;
        }
        plan.anchors.push(RemovedMarker { owners: owners.clone(), kept });
    }
    plan.comments = comments;
    Ok(plan)
}

/// The comment ids that the parts of the package other than `skip` refer to.
fn foreign_comment_ids(package: &Package, skip: &[String]) -> DltResult<BTreeSet<String>> {
    let mut ids = BTreeSet::new();
    for name in package.names() {
        if skip.contains(&name) || !name.starts_with("word/") || !name.ends_with(".xml") {
            continue;
        }
        let tree = Tree::parse(package.part(&name)?)?;
        for node in tree.root().descendants() {
            if is_w(node, "commentRangeStart") || is_w(node, "commentRangeEnd") || is_w(node, "commentReference") {
                if let Some(id) = w_attr(node, "id") {
                    ids.insert(id.to_string());
                }
            }
        }
    }
    Ok(ids)
}

fn crossing_refused(message: String) -> DltError {
    let mut error = DltError::unsupported(message.clone());
    error.diagnostics.push(diag::blocking(diag::PROTECTED_INLINE, message, None));
    error
}

/// `comments` without the `w:comment` entries of `ids`.
pub(crate) fn drop_comment_entries(comments: &[u8], ids: &BTreeSet<String>) -> DltResult<Vec<u8>> {
    let tree = Tree::parse(comments)?;
    let splices: Vec<Splice> = elements(tree.root())
        .into_iter()
        .filter(|node| is_w(*node, "comment") && w_attr(*node, "id").is_some_and(|id| ids.contains(id)))
        .map(|node| Splice { range: tree.span(node), replacement: Vec::new() })
        .collect();
    bx::apply_checked(comments, splices)
}

/// Brings `commentsExtended.xml` and `commentsIds.xml` in line with the removal of the `w:comment` entries `ids` from
/// `comments` (the original part). Both parts key their entries by the paraId of a comment's paragraphs, so the entries of
/// the removed comments leave. A reply whose parent leaves is linked to the comment before that parent that stays
/// (cmt/notrack/reply_then_delete_parent; one measured sample), or loses its link when no such comment stays. A part the
/// package does not have is left alone, and neither part is created (Word writes no `commentsExtensible.xml`).
pub(crate) fn sync_comment_side_parts(package: &mut Package, rels: &[Relationship], doc_part: &str, comments: &[u8], ids: &BTreeSet<String>) -> DltResult<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let tree = Tree::parse(comments)?;
    // The comments in document order: the `w:id`, every paraId of the comment and its last paragraph's paraId.
    let order: Vec<(String, Vec<String>)> = elements(tree.root())
        .into_iter()
        .filter(|node| is_w(*node, "comment"))
        .map(|node| {
            let para_ids: Vec<String> = elements(node).into_iter().filter(|p| is_w(*p, "p")).filter_map(|p| local_attr(p, "paraId").map(str::to_owned)).collect();
            (w_attr(node, "id").unwrap_or_default().to_owned(), para_ids)
        })
        .collect();
    let removed: BTreeSet<String> = order.iter().filter(|(id, _)| ids.contains(id)).flat_map(|(_, para_ids)| para_ids.iter().cloned()).collect();
    if removed.is_empty() {
        return Ok(());
    }
    // The position of each comment that stays, by its last paragraph's paraId.
    let staying: Vec<(usize, String)> = order
        .iter()
        .enumerate()
        .filter(|(_, (id, _))| !ids.contains(id))
        .filter_map(|(index, (_, para_ids))| para_ids.last().map(|last| (index, last.clone())))
        .collect();
    let position_of: BTreeMap<String, usize> = order.iter().enumerate().filter_map(|(index, (_, para_ids))| para_ids.last().map(|last| (last.clone(), index))).collect();
    let new_parent = |parent: &str| -> Option<String> {
        let at = *position_of.get(parent)?;
        staying.iter().rev().find(|(index, _)| *index < at).map(|(_, para_id)| para_id.clone())
    };
    for (relation, extended) in [(REL_COMMENTS_EXTENDED, true), (REL_COMMENTS_IDS, false)] {
        let Some(name) = related_part(rels, doc_part, relation).filter(|name| package.has_part(name)) else { continue };
        let bytes = package.part(&name)?.to_vec();
        let part = Tree::parse(&bytes)?;
        let mut splices = Vec::new();
        for node in elements(part.root()) {
            let Some(para_id) = local_attr(node, "paraId") else { continue };
            if removed.contains(para_id) {
                splices.push(Splice { range: part.span(node), replacement: Vec::new() });
                continue;
            }
            let parent = if extended { local_attr(node, "paraIdParent").filter(|parent| removed.contains(*parent)) } else { None };
            if let Some(parent) = parent {
                let replacement = relink_parent(part.raw(&part.span(node)), parent, new_parent(parent));
                splices.push(Splice { range: part.span(node), replacement });
            }
        }
        if !splices.is_empty() {
            let updated = bx::apply_checked(&bytes, splices)?;
            package.set_part(&name, updated)?;
        }
    }
    Ok(())
}

/// The value of the attribute `local` of `node` in any namespace.
fn local_attr<'a>(node: Node<'a, '_>, local: &str) -> Option<&'a str> {
    node.attributes().find(|attribute| attribute.name() == local).map(|attribute| attribute.value())
}

/// The element `raw` with its `paraIdParent` (the value `old`) set to `new`, or without the attribute when `new` is none.
fn relink_parent(raw: &[u8], old: &str, new: Option<String>) -> Vec<u8> {
    let needle = format!("paraIdParent=\"{old}\"");
    let Some(at) = raw.windows(needle.len()).position(|window| window == needle.as_bytes()) else { return raw.to_vec() };
    let end = at + needle.len();
    match new {
        Some(para_id) => {
            let mut out = raw[..at].to_vec();
            out.extend_from_slice(format!("paraIdParent=\"{para_id}\"").as_bytes());
            out.extend_from_slice(&raw[end..]);
            out
        }
        None => {
            // The attribute leaves with the white space before it and its prefix (`w15:`).
            let start = raw[..at].iter().rposition(|b| b.is_ascii_whitespace()).unwrap_or(at);
            let mut out = raw[..start].to_vec();
            out.extend_from_slice(&raw[end..]);
            out
        }
    }
}

/// Replace the regions of affected paragraphs once. Split paragraphs are re-anchored to their parts below.
pub fn settle_removed_markers(manifest: &mut PreservationManifest, doc_part: &str, removed: &[RemovedMarker], owners: &BTreeSet<Id>) {
    let reset: BTreeSet<_> = removed.iter().flat_map(|r| &r.owners).collect();
    manifest.opaque_regions.retain(|region| {
        region.part != doc_part || parse_anchor(&region.anchor).is_none_or(|(owner, _, _)| owners.contains(&owner) && !reset.contains(&owner))
    });
    manifest.opaque_regions.extend(removed.iter().flat_map(|r| r.kept.iter().cloned()));
}

/// Brings the preservation regions of paragraphs that Enter split (393) in line with the written document `written`. A region
/// names its paragraph and the occurrence of its marker or object there; after a split the marker may stand in a later part of
/// the paragraph. Each region of a part is anchored again to the part that holds an atom of its qualified name and bytes in the
/// written document, in order. A region whose atom is not found keeps its anchor, and the check of the save reports it.
///
/// A paragraph where this engine writes a tracked change is anchored again the same way (414b): a new `w:del` (or `w:ins`)
/// before a change the file already has moves that change's occurrence.
pub fn settle_split_regions(manifest: &mut PreservationManifest, doc_part: &str, document: &FlowDocument, records: &Records, written: &[u8]) -> DltResult<()> {
    let mut groups: BTreeMap<Vec<usize>, Vec<Id>> = BTreeMap::new();
    let mut tracked: BTreeSet<Vec<usize>> = BTreeSet::new();
    designllm_flow::tree::for_each_paragraph(document, |p| {
        if let Some(path) = model::element_path(records.get(&p.id)) {
            groups.entry(path.clone()).or_default().push(p.id.clone());
            if p.runs.iter().any(|run| matches!(records.get(&run.id), Some(Rec::Run { revision: Some(_), .. }))) {
                tracked.insert(path.clone());
            }
        }
    });
    let groups: Vec<Vec<Id>> = groups.into_iter().filter(|(path, ids)| ids.len() > 1 || tracked.contains(path)).map(|(_, ids)| ids).collect();
    if groups.is_empty() {
        return Ok(());
    }
    let parsed = crate::verify::read_written(written)?;
    let model_flat = model::flatten(document);
    let out_flat = model::flatten(&parsed.document);
    let out_of: BTreeMap<&Id, &Id> = model_flat.iter().zip(&out_flat).filter_map(|(m, o)| Some((m.id.as_ref()?, o.id.as_ref()?))).collect();
    for ids in groups {
        // The atoms of the parts in the written document, in order: (part, qualified name, occurrence, bytes), not yet taken.
        let mut free: Vec<(Id, String, u32, String)> = Vec::new();
        for id in &ids {
            let Some(atoms) = out_of.get(id).and_then(|out| parsed.atoms.get(*out)) else { continue };
            free.extend(atoms.iter().map(|atom| (id.clone(), atom.qname.clone(), atom.occ, atom.sha.clone())));
        }
        let mut regions: Vec<(usize, usize, u32)> = manifest
            .opaque_regions
            .iter()
            .enumerate()
            .filter(|(_, region)| region.part == doc_part)
            .filter_map(|(index, region)| {
                let (owner, _, occ) = parse_anchor(&region.anchor)?;
                Some((ids.iter().position(|id| *id == owner)?, index, occ))
            })
            .collect();
        regions.sort_by_key(|&(part, index, occ)| (part, occ, index));
        for (_, index, _) in regions {
            let region = &mut manifest.opaque_regions[index];
            let Some((_, qname, _)) = parse_anchor(&region.anchor) else { continue };
            if let Some(found) = free.iter().position(|(_, q, _, sha)| *q == qname && *sha == region.sha256) {
                let (id, qname, occ, _) = free.remove(found);
                region.anchor = format!("{id}#{qname}[{occ}]");
            }
        }
    }
    Ok(())
}

/// The owner, qualified name and occurrence of a preservation anchor `owner#qname[occ]`.
fn parse_anchor(anchor: &str) -> Option<(String, String, u32)> {
    let (owner, selector) = anchor.split_once('#')?;
    let (qname, occ) = selector.strip_suffix(']')?.rsplit_once('[')?;
    Some((owner.to_string(), qname.to_string(), occ.parse().ok()?))
}

/// Relationships of the document part.
pub fn read_rels(package: &Package, doc_part: &str) -> DltResult<Vec<Relationship>> {
    let name = opc::rels_part_for(doc_part);
    if !package.has_part(&name) {
        return Ok(Vec::new());
    }
    opc::parse_rels(package.part(&name)?)
}

/// The folder of a part name with its trailing `/` (`word/` for `word/document.xml`); empty at the package root.
fn folder_of(part: &str) -> &str {
    part.rfind('/').map_or("", |slash| &part[..=slash])
}

/// The part that `doc_part` relates (internally) with `rel_type`, from the document's relationships `rels`.
pub fn related_part(rels: &[Relationship], doc_part: &str, rel_type: &str) -> Option<String> {
    rels.iter().find(|r| r.rel_type == rel_type && !r.external).and_then(|r| opc::resolve_target(doc_part, &r.target).ok())
}

/// The styles part of `doc_part`: the one it relates, else `styles.xml` next to it (`word/styles.xml`).
pub fn styles_part(rels: &[Relationship], doc_part: &str) -> String {
    related_part(rels, doc_part, REL_STYLES).unwrap_or_else(|| format!("{}styles.xml", folder_of(doc_part)))
}

/// The numbering part of `doc_part`: the one it relates, else `numbering.xml` next to it (where a new one is written).
pub fn numbering_part(rels: &[Relationship], doc_part: &str) -> String {
    related_part(rels, doc_part, REL_NUMBERING).unwrap_or_else(|| format!("{}numbering.xml", folder_of(doc_part)))
}

/// The parts an edit may rewrite in a package whose main document part is `doc_part`: the document part, its
/// relationships, its styles, numbering and comments parts, and the content types. Every other part stays byte-identical.
pub fn mutable_parts(package: &Package, doc_part: &str) -> DltResult<Vec<String>> {
    let rels = read_rels(package, doc_part)?;
    let mut parts = vec![doc_part.to_string(), opc::rels_part_for(doc_part), styles_part(&rels, doc_part), numbering_part(&rels, doc_part)];
    // The comments part loses the entries of the comments that a removed paragraph takes with it. A package without one has none.
    if let Some(name) = related_part(&rels, doc_part, REL_COMMENTS).filter(|name| package.has_part(name)) {
        parts.push(name);
    }
    // The footnotes and endnotes parts take the notes that `insert_footnote` and `insert_endnote` make; the notes they have
    // keep their bytes, and they lose the notes whose references the save took out (`footnote::drop_dereferenced`).
    for kind in crate::footnote::NoteKind::ALL {
        if let Some(name) = related_part(&rels, doc_part, kind.relationship()).filter(|name| package.has_part(name)) {
            parts.push(name);
        }
    }
    parts.push(CONTENT_TYPES_PART.to_string());
    // The parts that data-bound content controls name: an edit of such a control writes its value there.
    if package.has_part(doc_part) {
        for name in binding::bound_parts(package, package.part(doc_part)?)? {
            if !parts.contains(&name) {
                parts.push(name);
            }
        }
    }
    Ok(parts)
}

/// Plans the pictures that the change adds or replaces: relationship ids, part names, and docPr ids. Pictures
/// with the same bytes share one relationship and one part.
fn plan_media(
    state: &State,
    original: &Parsed,
    doc_part: &str,
    doc_bytes: &[u8],
    package: &Package,
    assets: &dyn AssetStore,
) -> DltResult<BTreeMap<Id, NewPicture>> {
    let mut changed_nodes: Vec<&ModelNode> = Vec::new();
    for section in &state.document.sections {
        collect_changed_pictures(&section.blocks, &state.records, original, &mut changed_nodes)?;
    }
    let mut out = BTreeMap::new();
    if changed_nodes.is_empty() {
        return Ok(out);
    }
    let existing_names: BTreeSet<String> = package.names().into_iter().collect();
    let rels = read_rels(package, doc_part)?;
    let mut next_rel = rels
        .iter()
        .filter_map(|r| r.id.strip_prefix("rId").and_then(|n| n.parse::<u64>().ok()))
        .max()
        .unwrap_or(0)
        + 1;
    let media = format!("{}media/", folder_of(doc_part));
    let mut next_media = existing_names.iter().filter(|n| n.starts_with(&media)).count() as u64 + 1;
    let tree = Tree::parse(doc_bytes)?;
    let mut next_docpr = tree
        .root()
        .descendants()
        .filter(|n| is_ns(*n, NS_WP, "docPr"))
        .filter_map(|n| n.attribute("id").and_then(|v| v.parse::<u32>().ok()))
        .max()
        .unwrap_or(0)
        + 1;
    let mut by_sha: BTreeMap<String, (String, String, String)> = BTreeMap::new();
    for node in changed_nodes {
        let asset = node.asset.as_ref().ok_or_else(|| encode_error("a new picture has no asset"))?;
        let extension = match asset.mime.as_str() {
            "image/png" => "png",
            "image/jpeg" => "jpeg",
            "image/gif" => "gif",
            "image/bmp" => "bmp",
            other => return Err(DltError::unsupported(format!("picture type {other} cannot be written to DOCX"))),
        };
        let (rel_id, part) = match by_sha.get(&asset.sha256) {
            Some((rel, part, _)) => (rel.clone(), part.clone()),
            None => {
                let rel_id = format!("rId{next_rel}");
                next_rel += 1;
                let mut part = format!("{media}image{next_media}.{extension}");
                while existing_names.contains(&part) {
                    next_media += 1;
                    part = format!("{media}image{next_media}.{extension}");
                }
                next_media += 1;
                by_sha.insert(asset.sha256.clone(), (rel_id.clone(), part.clone(), extension.to_string()));
                (rel_id, part)
            }
        };
        let bytes = assets.read(asset)?;
        if sha256(&bytes) != asset.sha256 {
            return Err(DltError::new(ErrorCode::IntegrityError, "picture bytes do not match the asset hash"));
        }
        let docpr_id = next_docpr;
        next_docpr += 1;
        out.insert(
            node.id.clone(),
            NewPicture { rel_id, part, extension: extension.to_string(), mime: asset.mime.clone(), bytes, docpr_id },
        );
    }
    Ok(out)
}

/// Pictures that the change adds (no original path) or gives new bytes (an original path, another hash).
fn collect_changed_pictures<'a>(
    blocks: &'a [FlowBlock],
    records: &Records,
    original: &Parsed,
    out: &mut Vec<&'a ModelNode>,
) -> DltResult<()> {
    for block in blocks {
        match block {
            FlowBlock::Image(node) => match records.get(&node.id) {
                Some(Rec::Image { path: None }) => out.push(node),
                Some(Rec::Image { path: Some(path) }) => {
                    let picture = original
                        .pictures
                        .get(path)
                        .ok_or_else(|| encode_error(format!("picture {} has no original picture at its path", node.id)))?;
                    if node.asset.as_ref().map(|a| a.sha256.as_str()) != Some(picture.sha.as_str()) {
                        if let Some(problem) = &picture.replace_problem {
                            let mut error = DltError::new(
                                ErrorCode::UnsafeRoundtrip,
                                format!("picture {} cannot take a new image: {problem}, and the saved picture would keep that setting", node.id),
                            );
                            error.affected_ids = vec![node.id.clone()];
                            return Err(error);
                        }
                        out.push(node);
                    }
                }
                _ => {}
            },
            FlowBlock::Table(t) => {
                for row in &t.rows {
                    for cell in row {
                        collect_changed_pictures(&cell.blocks, records, original, out)?;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Hash of every picture of the model, keyed by its original path.
fn collect_picture_hashes(blocks: &[FlowBlock], records: &Records, out: &mut BTreeMap<Vec<usize>, String>) {
    for block in blocks {
        match block {
            FlowBlock::Image(node) => {
                if let Some(Rec::Image { path: Some(path) }) = records.get(&node.id) {
                    let sha = node.asset.as_ref().map(|a| a.sha256.clone()).unwrap_or_default();
                    out.insert(path.clone(), sha);
                }
            }
            FlowBlock::Table(t) => {
                for row in &t.rows {
                    for cell in row {
                        collect_picture_hashes(&cell.blocks, records, out);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Original pictures that the change removed (no picture at their path any more) or replaced (another hash).
fn released_pictures<'a>(state: &State, original: &'a Parsed) -> Vec<&'a OriginalPicture> {
    let mut current: BTreeMap<Vec<usize>, String> = BTreeMap::new();
    for section in &state.document.sections {
        collect_picture_hashes(&section.blocks, &state.records, &mut current);
    }
    original
        .pictures
        .iter()
        .filter(|(path, picture)| match current.get(*path) {
            Some(sha) => sha != &picture.sha,
            None => true,
        })
        .map(|(_, picture)| picture)
        .collect()
}

/// Relationship ids that the body names through an `r:` attribute. Protected XML is included.
fn referenced_relationships(document: &[u8]) -> DltResult<BTreeSet<String>> {
    let tree = Tree::parse(document)?;
    let mut ids = BTreeSet::new();
    for node in tree.root().descendants().filter(|n| n.is_element()) {
        for attribute in node.attributes() {
            if attribute.namespace() == Some(NS_R) {
                ids.insert(attribute.value().to_string());
            }
        }
    }
    Ok(ids)
}

/// Removes the `Relationship` elements with these ids. The other bytes of the part stay as they are.
fn remove_relationships(xml: &[u8], ids: &BTreeSet<String>) -> DltResult<Vec<u8>> {
    let tree = Tree::parse(xml)?;
    let splices: Vec<Splice> = tree
        .root()
        .children()
        .filter(|node| node.is_element() && node.attribute("Id").is_some_and(|id| ids.contains(id)))
        .map(|node| Splice { range: tree.span(node), replacement: Vec::new() })
        .collect();
    bx::apply(xml, splices)
}

/// Every part that some relationship of the package names. Each `.rels` part resolves against its owner.
fn relationship_targets(package: &Package) -> DltResult<BTreeSet<String>> {
    let mut targets = BTreeSet::new();
    for name in package.names() {
        let Some(owner) = opc::owner_for_rels(&name) else { continue };
        for rel in opc::parse_rels(package.part(&name)?)? {
            if !rel.external {
                if let Ok(target) = opc::resolve_target(&owner, &rel.target) {
                    targets.insert(target);
                }
            }
        }
    }
    Ok(targets)
}

/// Removes the candidate parts that no relationship of the package targets, with their content type override.
/// Returns the names of the parts that were removed.
fn drop_unused_parts(package: &mut Package, candidates: BTreeSet<String>) -> DltResult<Vec<String>> {
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let targets = relationship_targets(package)?;
    let mut removed = Vec::new();
    for part in candidates {
        if targets.contains(&part) || !package.has_part(&part) {
            continue;
        }
        package.remove_part(&part)?;
        let mut content_types = ContentTypes::parse(package.part(CONTENT_TYPES_PART)?)?;
        if content_types.overrides.keys().any(|name| name.eq_ignore_ascii_case(&part)) {
            content_types.remove_override(&part);
            package.set_part(CONTENT_TYPES_PART, content_types.to_xml())?;
        }
        removed.push(part);
    }
    Ok(removed)
}

/// The list reference (`w:numId`, `None` without a list) of every paragraph of `records` that has an original path.
fn list_refs(records: &Records) -> BTreeMap<Vec<usize>, Option<u32>> {
    records
        .values()
        .filter_map(|rec| match rec {
            Rec::Paragraph { path: Some(path), list, .. } => Some((path.clone(), list.as_ref().map(|item| item.num_id))),
            _ => None,
        })
        .collect()
}

type BoundValues = Vec<(BoundNode, String)>;

struct DocumentRefs<'a> {
    bindings: &'a BTreeMap<Vec<usize>, Option<BoundNode>>,
    note_ids: &'a BTreeMap<Id, (crate::footnote::NoteKind, i64)>,
    link_targets: &'a BTreeMap<String, String>,
}

/// Writes the body of a document part. Returns the new document bytes.
fn write_document(
    doc_bytes: &[u8],
    original: &Parsed,
    state: &State,
    media: &BTreeMap<Id, NewPicture>,
    theme: &Theme,
    plan: &MarkerPlan,
    references: DocumentRefs<'_>,
) -> DltResult<(Vec<u8>, BoundValues)> {
    let DocumentRefs { bindings, note_ids, link_targets } = references;
    let tree = Tree::parse(doc_bytes)?;
    let root = tree.root();
    let body = elements(root)
        .into_iter()
        .find(|n| is_w(*n, "body"))
        .ok_or_else(|| encode_error("w:body is missing"))?;
    let kept = owner_paths(&state.records);
    let removed = owner_paths(&original.records)
        .difference(&kept)
        .filter_map(|path| tree::node_at(root, path))
        .map(|node| node.range().start)
        .collect();
    let writer = Writer {
        removed,
        tree: &tree,
        original,
        records: &state.records,
        original_lists: list_refs(&original.records),
        media,
        theme,
        plan,
        next_revision: Cell::new(first_revision_id(&tree)),
        bindings,
        bound_values: RefCell::new(Vec::new()),
        unbound: RefCell::new(BTreeSet::new()),
        note_ids,
        original_links: original_link_runs(original),
        used_revision_ids: RefCell::new(BTreeSet::new()),
        element_parts: element_parts(&state.document, &state.records),
        next_drawing_id: Cell::new(next_drawing_id(&tree, media)),
        link_targets,
    };
    let body_bytes = writer.body(&state.document, body)?;
    let mut splices = vec![Splice { range: tree.span(body), replacement: body_bytes }];
    if let Some(root_splice) = namespace_splice(&tree, root)? {
        splices.push(root_splice);
    }
    Ok((bx::apply(doc_bytes, splices)?, writer.bound_values.into_inner()))
}

type LinkRun = (usize, String, designllm_contracts::Style);
type OriginalLinks = BTreeMap<(Vec<usize>, usize), Vec<LinkRun>>;
type BodyItem<'a> = (&'a FlowBlock, Option<(&'a Section, &'a [usize])>);

/// The runs each link of `parsed` was read as, by its paragraph's path and its child index (353).
fn original_link_runs(parsed: &Parsed) -> OriginalLinks {
    let mut out: OriginalLinks = BTreeMap::new();
    designllm_flow::tree::for_each_paragraph(&parsed.document, |p| {
        let Some(Rec::Paragraph { path: Some(path), .. }) = parsed.records.get(&p.id) else { return };
        for run in &p.runs {
            if let Some(Rec::Run { origin: Some(origin), link: Some(link), .. }) = parsed.records.get(&run.id) {
                out.entry((path.clone(), *origin)).or_default().push((*link, run.text.clone(), run.style.clone()));
            }
        }
    });
    out
}

/// Declares the namespaces that generated markup uses, if the root element does not declare them.
fn namespace_splice(tree: &Tree<'_>, root: Node<'_, '_>) -> DltResult<Option<Splice>> {
    let needed = [("w", NS_W), ("r", NS_R), ("wp", NS_WP), ("a", NS_A), ("pic", NS_PIC)];
    let mut additions = String::new();
    for (prefix, uri) in needed {
        match root.lookup_namespace_uri(Some(prefix)) {
            Some(existing) if existing == uri => {}
            Some(_) => {
                return Err(DltError::unsupported(format!("the document binds prefix {prefix} to another namespace")));
            }
            None => additions.push_str(&format!(" xmlns:{prefix}=\"{uri}\"")),
        }
    }
    if additions.is_empty() {
        return Ok(None);
    }
    let span = tree.span(root);
    let start = tree.start_tag(&span)?;
    let raw = tree.raw(&start);
    let mut out = Vec::with_capacity(raw.len() + additions.len());
    let insert_at = if raw.ends_with(b"/>") { raw.len() - 2 } else { raw.len() - 1 };
    out.extend_from_slice(&raw[..insert_at]);
    out.extend_from_slice(additions.as_bytes());
    out.extend_from_slice(&raw[insert_at..]);
    Ok(Some(Splice { range: start, replacement: out }))
}

/// The text of a paragraph with its object placeholders removed.
fn shown_text(p: &designllm_contracts::Paragraph) -> String {
    designllm_flow::logical_text(p).replace('\u{FFFC}', "")
}

/// The shown text of each paragraph of `block`, in order.
fn block_texts(block: &FlowBlock, out: &mut Vec<String>) {
    match block {
        FlowBlock::Paragraph(p) => out.push(shown_text(p)),
        FlowBlock::Table(t) => {
            for cell in t.rows.iter().flatten() {
                for child in &cell.blocks {
                    block_texts(child, out);
                }
            }
        }
        _ => {}
    }
}

struct Writer<'a> {
    /// Where the blocks the edit removed start in the original part (byte offsets): what stands before one goes with the next
    /// block written (`leading_metadata`).
    removed: BTreeSet<usize>,
    tree: &'a Tree<'a>,
    original: &'a Parsed,
    records: &'a Records,
    /// The list reference of each original paragraph, by its original path (see `list_refs`).
    original_lists: BTreeMap<Vec<usize>, Option<u32>>,
    media: &'a BTreeMap<Id, NewPicture>,
    theme: &'a Theme,
    plan: &'a MarkerPlan,
    /// Next `w:id` of a tracked change; every change in the written document takes a new one.
    next_revision: Cell<u32>,
    /// The bound node of each data-bound content control, by its path (`None`: the node cannot be found).
    bindings: &'a BTreeMap<Vec<usize>, Option<BoundNode>>,
    /// The new text of each data-bound control whose text the change edits, for its bound node.
    bound_values: RefCell<BoundValues>,
    /// The edited data-bound controls whose node cannot be found: they are written without their binding.
    unbound: RefCell<BTreeSet<Vec<usize>>>,
    /// The kind and note id of each footnote or endnote reference that `insert_footnote` or `insert_endnote` made, by its run
    /// (`footnote::plan`).
    note_ids: &'a BTreeMap<Id, (crate::footnote::NoteKind, i64)>,
    /// The runs each link of the file was read as, by its paragraph's path and its child index (353): its run index, text and style.
    original_links: OriginalLinks,
    /// The `w:id`s of the file's tracked changes that a written paragraph kept. A change that Enter split into two paragraphs
    /// keeps its id in the first and takes a new one in the second (393).
    used_revision_ids: RefCell<BTreeSet<String>>,
    /// The next `wp:docPr` id for a copied picture (395): past every id of the document and of the pictures the change adds.
    next_drawing_id: Cell<u32>,
    /// Per original paragraph element: the first and the last paragraph written from it (they differ after Enter, 393).
    element_parts: BTreeMap<Vec<usize>, (Id, Id)>,
    /// The target of each external link relationship of the document part, by its id: a link deleted as a tracked change is
    /// written as a `HYPERLINK` field to it (414b).
    link_targets: &'a BTreeMap<String, String>,
}

/// Per original paragraph element: the first and the last paragraph of `document` written from it.
fn element_parts(document: &FlowDocument, records: &Records) -> BTreeMap<Vec<usize>, (Id, Id)> {
    let mut out: BTreeMap<Vec<usize>, (Id, Id)> = BTreeMap::new();
    designllm_flow::tree::for_each_paragraph(document, |p| {
        if let Some(path) = model::element_path(records.get(&p.id)) {
            out.entry(path.clone()).and_modify(|(_, last)| *last = p.id.clone()).or_insert_with(|| (p.id.clone(), p.id.clone()));
        }
    });
    out
}

/// Whether `node` is a child the parser skipped: a marker or a break outside a paragraph (`parse::is_stray`), or a body-level
/// `w:sectPr` before the last one, which Word ignores (bugs/docx-body-sectpr-middle.md). It is written as it is with the element
/// after it (`Writer::leading_metadata`).
fn is_stray_at(node: Node<'_, '_>) -> bool {
    parse::is_stray(node)
        || (is_w(node, "sectPr")
            && node.parent().is_some_and(|parent| is_w(parent, "body"))
            && std::iter::successors(node.next_sibling(), |n| n.next_sibling()).any(|n| is_w(n, "sectPr")))
}

fn open_head(tree: &Tree<'_>, node: Node<'_, '_>) -> DltResult<Vec<u8>> {
    let span = tree.span(node);
    let start = tree.start_tag(&span)?;
    let raw = tree.raw(&start);
    if raw.ends_with(b"/>") {
        let mut out = raw[..raw.len() - 2].to_vec();
        out.push(b'>');
        Ok(out)
    } else {
        Ok(raw.to_vec())
    }
}

pub(crate) fn text_markup(text: &str) -> DltResult<String> {
    text_markup_tagged(text, "w:t")
}

/// Run content for `text` with its text elements named `tag` (`w:t`, or `w:delText` inside a deletion).
fn text_markup_tagged(text: &str, tag: &str) -> DltResult<String> {
    let mut out = String::new();
    for (line_index, line) in text.split('\n').enumerate() {
        if line_index > 0 {
            out.push_str("<w:br/>");
        }
        for (page_index, page) in line.split('\u{000C}').enumerate() {
            if page_index > 0 {
                out.push_str("<w:br w:type=\"page\"/>");
            }
            for (seg_index, segment) in page.split('\t').enumerate() {
                if seg_index > 0 {
                    out.push_str("<w:tab/>");
                }
                if !segment.is_empty() {
                    out.push_str(&format!("<{tag} xml:space=\"preserve\">"));
                    out.push_str(&bx::escape_text(segment)?);
                    out.push_str(&format!("</{tag}>"));
                }
            }
        }
    }
    Ok(out)
}

/// The first revision id above every `w:id` the original document uses (bookmarks and comments share the attribute).
fn first_revision_id(tree: &Tree<'_>) -> u32 {
    tree.root()
        .descendants()
        .filter_map(|n| w_attr(n, "id"))
        .filter_map(|v| v.parse::<u32>().ok())
        .max()
        .map_or(1, |max| max.saturating_add(1))
}

/// Column start of each model cell (HTML-style spans: covered positions have no cell).
fn column_starts(rows: &[Vec<TableCell>], columns: usize) -> Vec<Vec<usize>> {
    let mut occupied = vec![vec![false; columns.max(1) + 64]; rows.len()];
    let mut out = Vec::with_capacity(rows.len());
    for (r, row) in rows.iter().enumerate() {
        let mut c = 0usize;
        let mut starts = Vec::with_capacity(row.len());
        for cell in row {
            while c < occupied[r].len() && occupied[r][c] {
                c += 1;
            }
            starts.push(c);
            let (cs, rs) = (cell.column_span.max(1) as usize, cell.row_span.max(1) as usize);
            for row in occupied.iter_mut().skip(r).take(rs) {
                for slot in row.iter_mut().skip(c).take(cs) {
                    *slot = true;
                }
            }
            c += cs;
        }
        out.push(starts);
    }
    out
}

/// The grid columns a `w:tc` spans (`w:gridSpan`, 1 when absent).
fn grid_span(tc: Node<'_, '_>) -> usize {
    elements(tc)
        .into_iter()
        .find(|c| is_w(*c, "tcPr"))
        .and_then(|pr| elements(pr).into_iter().find(|c| is_w(*c, "gridSpan")))
        .and_then(|span| w_attr(span, "val"))
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1)
}

fn is_continuation(node: Node<'_, '_>) -> bool {
    elements(node)
        .into_iter()
        .find(|c| is_w(*c, "tcPr"))
        .and_then(|pr| elements(pr).into_iter().find(|c| is_w(*c, "vMerge")))
        .map(|m| w_attr(m, "val") != Some("restart"))
        .unwrap_or(false)
}

/// The columns and section start a `w:sectPr` gives, read as `parse.rs` reads them (one column of 720 twips spacing by
/// default, at most 13 columns, explicit widths only with `w:equalWidth` off and one `w:col` per column).
fn file_columns_and_start(sect: Node<'_, '_>) -> (designllm_contracts::Columns, designllm_contracts::SectionBreak) {
    use designllm_contracts::{Columns, SectionBreak};
    let emu = |value: Option<&str>| value.and_then(units::parse_int).and_then(|twips| units::twips_to_emu(twips).ok());
    let on = |value: Option<&str>| matches!(value, Some("1" | "true" | "on"));
    let mut columns = Columns::default();
    let mut start = SectionBreak::NextPage;
    for child in elements(sect) {
        if is_w(child, "type") {
            start = match w_attr(child, "val") {
                Some("continuous") => SectionBreak::Continuous,
                Some("evenPage") => SectionBreak::EvenPage,
                Some("oddPage") => SectionBreak::OddPage,
                _ => SectionBreak::NextPage,
            };
        } else if is_w(child, "cols") {
            let count = w_attr(child, "num").and_then(units::parse_int).unwrap_or(1).clamp(1, 13) as u32;
            if count == 1 {
                continue;
            }
            let cols: Vec<Node<'_, '_>> = elements(child).into_iter().filter(|c| is_w(*c, "col")).collect();
            let explicit = !w_attr(child, "equalWidth").is_none_or(|v| on(Some(v))) && cols.len() == count as usize;
            let (mut widths, mut spacings) = (Vec::new(), Vec::new());
            if explicit {
                for col in &cols {
                    widths.push(emu(w_attr(*col, "w")).unwrap_or(0));
                    spacings.push(emu(w_attr(*col, "space")).unwrap_or(0));
                }
                spacings.pop();
            }
            columns = Columns { count, spacing: emu(w_attr(child, "space")).unwrap_or(720 * 635), equal_width: !explicit, widths, spacings, separator: on(w_attr(child, "sep")) };
        }
    }
    (columns, start)
}

/// `w:cols` for the model's columns; None for one column (Word's default, written as no element).
fn cols_markup(columns: &designllm_contracts::Columns) -> DltResult<Option<String>> {
    if columns.count <= 1 {
        return Ok(None);
    }
    let sep = if columns.separator { " w:sep=\"1\"" } else { "" };
    if columns.equal_width {
        return Ok(Some(format!("<w:cols w:num=\"{}\" w:space=\"{}\"{sep}/>", columns.count, twips_text(columns.spacing)?)));
    }
    let mut out = format!("<w:cols w:num=\"{}\" w:space=\"{}\" w:equalWidth=\"0\"{sep}>", columns.count, twips_text(columns.spacing)?);
    for (i, width) in columns.widths.iter().enumerate() {
        match columns.spacings.get(i) {
            Some(space) => out.push_str(&format!("<w:col w:w=\"{}\" w:space=\"{}\"/>", twips_text(*width)?, twips_text(*space)?)),
            None => out.push_str(&format!("<w:col w:w=\"{}\"/>", twips_text(*width)?)),
        }
    }
    out.push_str("</w:cols>");
    Ok(Some(out))
}

/// `w:type` for the section start; None for a new page (Word's default).
fn type_markup(start: designllm_contracts::SectionBreak) -> Option<String> {
    use designllm_contracts::SectionBreak::*;
    let value = match start {
        NextPage => return None,
        Continuous => "continuous",
        EvenPage => "evenPage",
        OddPage => "oddPage",
    };
    Some(format!("<w:type w:val=\"{value}\"/>"))
}

fn twips_text(emu: i64) -> DltResult<String> {
    let (twips, applied) = units::to_twips(emu)?;
    if applied != emu {
        // The model stores applied values; a mismatch means the model was not quantized.
        return Err(encode_error(format!("length {emu} EMU is not on the twip grid")));
    }
    Ok(twips.to_string())
}

impl<'a> Writer<'a> {
    fn orig(&self, path: &[usize]) -> DltResult<Node<'a, 'a>> {
        tree::node_at(self.tree.root(), path).ok_or_else(|| encode_error(format!("original element {path:?} is missing")))
    }

    fn raw_of(&self, node: Node<'_, '_>) -> Vec<u8> {
        self.tree.raw(&self.tree.span(node)).to_vec()
    }

    fn canon_matches(&self, path: &[usize], now: &Value) -> bool {
        self.original.canon_by_path.get(path).map(|c| c == now).unwrap_or(false)
    }

    /// Whether every paragraph of `block` (in a table's cells too) keeps the list reference it has in the original file.
    /// A block whose canonical form matches is copied only when this holds as well.
    fn lists_kept(&self, block: &FlowBlock) -> bool {
        match block {
            FlowBlock::Paragraph(p) => match self.records.get(&p.id) {
                Some(Rec::Paragraph { path: Some(path), list, .. }) => {
                    self.original_lists.get(path) == Some(&list.as_ref().map(|item| item.num_id))
                }
                _ => false,
            },
            FlowBlock::Table(t) => t.rows.iter().flatten().flat_map(|cell| cell.blocks.iter()).all(|child| self.lists_kept(child)),
            FlowBlock::Image(_) | FlowBlock::Opaque { .. } => true,
        }
    }

    fn para_rec(&self, id: &Id) -> DltResult<ParaRec> {
        match self.records.get(id) {
            Some(Rec::Paragraph { path, direct, tail, revision, list, split_from, fresh_mark, format_change, tracked_deleted, .. }) => Ok(ParaRec {
                path: path.clone(),
                direct: direct.clone(),
                tail: tail.clone(),
                revision: revision.clone(),
                list: list.as_ref().map(|item| item.num_id),
                split_from: split_from.clone(),
                fresh_mark: *fresh_mark,
                format_change: format_change.clone(),
                tracked_deleted: tracked_deleted.iter().cloned().collect(),
            }),
            _ => Err(encode_error(format!("paragraph {id} has no native record"))),
        }
    }

    fn body(&self, document: &FlowDocument, body: Node<'a, 'a>) -> DltResult<Vec<u8>> {
        let mut content = Vec::new();
        let mut sect_paths = Vec::new();
        let count = document.sections.len();
        for (index, section) in document.sections.iter().enumerate() {
            let is_last = index + 1 == count;
            let sect_path = if is_last {
                None
            } else {
                // An empty path: a section made by a section break, whose carrying paragraph gets a new `w:sectPr`.
                Some(self.section_path(section)?)
            };
            if !is_last && section.blocks.is_empty() {
                return Err(encode_error("a section break needs a paragraph to carry it"));
            }
            sect_paths.push(sect_path);
        }
        let mut items = Vec::new();
        for (section, sect_path) in document.sections.iter().zip(&sect_paths) {
            let last_block = section.blocks.len().saturating_sub(1);
            for (block_index, block) in section.blocks.iter().enumerate() {
                let brk = match (sect_path, block_index == last_block) {
                    (Some(path), true) => Some((section, path.as_slice())),
                    _ => None,
                };
                items.push((block, brk));
            }
        }
        content.extend(self.blocks_in_controls(&items)?);
        // The comments, processing instructions and stray children after the body's last block or `w:sectPr`. A `w:sectPr` read
        // before other blocks (Word takes the last one for the last section wherever it stands) is written at the end, after them.
        let mut tail = self.trailing_strays(body);
        if let Some(last) = document.sections.last() {
            let path = self.section_path(last)?;
            let sect_node = if path.is_empty() { None } else { Some(self.orig(&path)?) };
            if sect_node.is_some_and(|node| elements(body).last() != Some(&node)) {
                content.append(&mut tail);
            }
            let unchanged = self.original.section_by_path.get(&path).map(|c| *c == model::canon_section(last)).unwrap_or(false);
            if let Some(node) = sect_node {
                content.extend(self.leading_strays(node));
            }
            let bytes = match sect_node {
                Some(node) if unchanged => self.raw_of(node),
                // The original body has no `w:sectPr` and the setup is still its default: none is written.
                None if unchanged => Vec::new(),
                None => self.new_sect_bytes(last)?,
                other => self.sect_bytes(other, &last.setup)?,
            };
            content.extend(bytes);
        }
        content.extend(tail);
        let head = open_head(self.tree, body)?;
        Ok(tree::assemble(&head, &[Part { key: "content".into(), rank: u32::MAX, bytes: content }], "w:body"))
    }

    /// Writes `items` in order, each inside the block-level content controls (`w:sdt`) it was read from
    /// (`parse::flatten_blocks`): a control is opened with its original markup up to its `w:sdtContent` start tag before
    /// its first written block and closed after its last. A new block stays inside a control only when the blocks with an
    /// original path before and after it are both in it. A control whose blocks are all removed is not written.
    fn blocks_in_controls(&self, items: &[BodyItem<'_>]) -> DltResult<Vec<u8>> {
        let controls: Vec<Option<Vec<Vec<usize>>>> = items
            .iter()
            .map(|(block, _)| {
                self.block_path(block).map(|path| {
                    (1..path.len()).map(|n| path[..n].to_vec()).filter(|prefix| self.original.sdt_wrappers.contains(prefix)).collect()
                })
            })
            .collect();
        let common = |a: &[Vec<usize>], b: &[Vec<usize>]| a.iter().zip(b).take_while(|(x, y)| x == y).map(|(x, _)| x.clone()).collect::<Vec<_>>();
        let targets: Vec<Vec<Vec<usize>>> = (0..items.len())
            .map(|index| match &controls[index] {
                Some(c) => c.clone(),
                None => {
                    let before = controls[..index].iter().rev().find_map(|c| c.as_ref());
                    let after = controls[index + 1..].iter().find_map(|c| c.as_ref());
                    match (before, after) {
                        (Some(a), Some(b)) => common(a, b),
                        _ => Vec::new(),
                    }
                }
            })
            .collect();
        self.plan_bindings(items, &targets);
        let mut out = Vec::new();
        let mut open: Vec<Vec<usize>> = Vec::new();
        for (index, (block, brk)) in items.iter().enumerate() {
            let target = targets[index].clone();
            let keep = common(&open, &target).len();
            while open.len() > keep {
                let path = open.pop().unwrap();
                out.extend(self.control_close(&path)?);
            }
            // The XML comments and processing instructions before the first element written here go with it.
            if let Some(first) = target.get(keep).cloned().or_else(|| controls[index].as_ref().and(self.block_path(block))) {
                out.extend(self.leading_strays(self.orig(&first)?));
            }
            for (n, path) in target[keep..].iter().enumerate() {
                if n > 0 {
                    out.extend(self.leading_strays(self.orig(path)?));
                }
                out.extend(self.control_open(path)?);
                open.push(path.clone());
            }
            // What stands before the block inside the control it opened goes with the block too.
            if keep < target.len() {
                if let Some(path) = self.block_path(block) {
                    out.extend(self.leading_strays(self.orig(&path)?));
                }
            }
            out.extend(self.block(block, *brk)?);
        }
        while let Some(path) = open.pop() {
            out.extend(self.control_close(&path)?);
        }
        Ok(out)
    }

    /// Compares the text of each data-bound control among `targets` (the controls around each item) with its
    /// original text. An edited control's new text is kept for its bound node, or, when the node cannot be found,
    /// the control loses its binding (Word would otherwise refill it with the old value).
    fn plan_bindings(&self, items: &[BodyItem<'_>], targets: &[Vec<Vec<usize>>]) {
        if self.bindings.is_empty() {
            return;
        }
        let mut seen: BTreeSet<&Vec<usize>> = BTreeSet::new();
        for path in targets.iter().flatten() {
            let Some(bound) = self.bindings.get(path) else { continue };
            if !seen.insert(path) {
                continue;
            }
            let mut new_text: Vec<String> = Vec::new();
            for ((block, _), target) in items.iter().zip(targets) {
                if target.contains(path) {
                    block_texts(block, &mut new_text);
                }
            }
            let mut old_text: Vec<String> = Vec::new();
            designllm_flow::tree::for_each_paragraph(&self.original.document, |p| {
                if let Some(Rec::Paragraph { path: Some(original), .. }) = self.original.records.get(&p.id) {
                    if original.starts_with(path) {
                        old_text.push(shown_text(p));
                    }
                }
            });
            if new_text == old_text {
                continue;
            }
            match bound {
                Some(node) => self.bound_values.borrow_mut().push((node.clone(), new_text.join("\n"))),
                None => {
                    self.unbound.borrow_mut().insert(path.clone());
                }
            }
        }
    }

    /// The XML comments and processing instructions between `node` and the element before it, in order.
    fn leading_metadata(&self, node: Node<'_, '_>) -> Vec<u8> {
        let mut nodes = Vec::new();
        let mut sibling = node.prev_sibling();
        while let Some(n) = sibling.filter(|n| !n.is_element()) {
            if n.is_comment() || n.is_pi() {
                nodes.push(n);
            }
            sibling = n.prev_sibling();
        }
        nodes.into_iter().rev().flat_map(|n| self.raw_of(n)).collect()
    }

    /// The XML comments and processing instructions of `parent` after its last element, in order.
    fn trailing_metadata(&self, parent: Node<'_, '_>) -> Vec<u8> {
        let tail: Vec<Node<'_, '_>> = parent.children().rev().take_while(|n| !n.is_element()).collect();
        tail.into_iter().rev().filter(|n| n.is_comment() || n.is_pi()).flat_map(|n| self.raw_of(n)).collect()
    }

    /// Among blocks (a body, a cell, a block-level content control): the XML comments, processing instructions and stray children
    /// (`is_stray_at`: markers, breaks and ignored `w:sectPr` the parser skipped) between `node` and the block before it, in order.
    /// A block the edit removed is passed over: what stood before it goes with `node`.
    fn leading_strays(&self, node: Node<'_, '_>) -> Vec<u8> {
        let mut nodes = Vec::new();
        let mut sibling = node.prev_sibling();
        while let Some(n) = sibling.filter(|n| self.passed_over(*n)) {
            if n.is_comment() || n.is_pi() || (n.is_element() && is_stray_at(n)) {
                nodes.push(n);
            }
            sibling = n.prev_sibling();
        }
        nodes.into_iter().rev().flat_map(|n| self.raw_of(n)).collect()
    }

    /// Among blocks: the XML comments, processing instructions and stray children of `parent` after its last block, in order.
    fn trailing_strays(&self, parent: Node<'_, '_>) -> Vec<u8> {
        let tail: Vec<Node<'_, '_>> = parent.children().rev().take_while(|n| self.passed_over(*n)).collect();
        tail.into_iter().rev().filter(|n| n.is_comment() || n.is_pi() || (n.is_element() && is_stray_at(*n))).flat_map(|n| self.raw_of(n)).collect()
    }

    fn passed_over(&self, node: Node<'_, '_>) -> bool {
        !node.is_element() || is_stray_at(node) || self.removed.contains(&node.range().start)
    }

    /// The original path of a block, when it has one.
    fn block_path(&self, block: &FlowBlock) -> Option<Vec<usize>> {
        let id = match block {
            FlowBlock::Paragraph(p) => &p.id,
            FlowBlock::Table(t) => &t.id,
            FlowBlock::Image(n) => &n.id,
            FlowBlock::Opaque { id, .. } => id,
        };
        match self.records.get(id)? {
            Rec::Paragraph { path, .. } | Rec::Table { path, .. } | Rec::Image { path } => path.clone(),
            Rec::Opaque { path } => Some(path.clone()),
            Rec::Run { .. } | Rec::Section { .. } | Rec::Clip { .. } => None,
        }
    }

    /// The content control's markup from its start through the `w:sdtContent` start tag.
    fn control_open(&self, path: &[usize]) -> DltResult<Vec<u8>> {
        let sdt = self.orig(path)?;
        let content = elements(sdt).into_iter().find(|c| is_w(*c, "sdtContent")).ok_or_else(|| encode_error("content control without w:sdtContent"))?;
        let head = self.tree.start_tag(&self.tree.span(content))?;
        let span = self.tree.span(sdt).start..head.end;
        if self.unbound.borrow().contains(path) {
            if let Some(binding) = binding::data_binding(sdt) {
                let cut = self.tree.span(binding);
                let mut out = self.tree.raw(&(span.start..cut.start)).to_vec();
                out.extend_from_slice(self.tree.raw(&(cut.end..span.end)));
                return Ok(out);
            }
        }
        Ok(self.tree.raw(&span).to_vec())
    }

    /// The content control's markup after the last element of its `w:sdtContent` through its end.
    fn control_close(&self, path: &[usize]) -> DltResult<Vec<u8>> {
        let sdt = self.orig(path)?;
        let content = elements(sdt).into_iter().find(|c| is_w(*c, "sdtContent")).ok_or_else(|| encode_error("content control without w:sdtContent"))?;
        // The stray children after its last block go with the control's end.
        let last = elements(content).into_iter().rev().find(|n| !is_stray_at(*n)).ok_or_else(|| encode_error("empty content control"))?;
        Ok(self.tree.raw(&(self.tree.span(last).end..self.tree.span(sdt).end)).to_vec())
    }

    /// The path of the body section break (`w:pPr/w:sectPr`) the original paragraph at `path` carries, if any.
    fn own_section_break(&self, path: &[usize]) -> Option<&Vec<usize>> {
        self.original.section_by_path.keys().find(|sect| sect.len() > path.len() && sect.starts_with(path))
    }

    /// Native path of a section's `sectPr` (empty when the section has none).
    fn section_path(&self, section: &Section) -> DltResult<Vec<usize>> {
        match self.records.get(&section.id) {
            Some(Rec::Section { sect: Some(path), .. }) => Ok(path.clone()),
            Some(Rec::Section { sect: None, .. }) => Ok(Vec::new()),
            _ => Err(encode_error(format!("section {} has no native record", section.id))),
        }
    }

    /// The `w:sectPr` of a section that a section break made (no `w:sectPr` of its own): a copy of the one it was split from
    /// with the model's setup and without header and footer references, or a new one when it copies none.
    fn new_sect_bytes(&self, section: &Section) -> DltResult<Vec<u8>> {
        match self.records.get(&section.id) {
            Some(Rec::Section { sect: None, like: Some(path) }) => self.sect_bytes_with(Some(self.orig(path)?), &section.setup, false),
            _ => self.sect_bytes(None, &section.setup),
        }
    }

    fn block(&self, block: &FlowBlock, brk: Option<(&Section, &[usize])>) -> DltResult<Vec<u8>> {
        match block {
            FlowBlock::Paragraph(p) => {
                let rec = self.para_rec(&p.id)?;
                let sect_changed = match brk {
                    Some((section, path)) => self.original.section_by_path.get(path).map(|c| *c != model::canon_section(section)).unwrap_or(true),
                    None => false,
                };
                // The paragraph carries the section break it was read with: a break moved by a section break, or by a paragraph added
                // after it, is rewritten, and a paragraph that no longer ends its section loses its `w:sectPr`.
                let carries = |path: &[usize]| match brk {
                    Some((_, sect)) => !sect.is_empty() && sect.starts_with(path),
                    None => self.own_section_break(path).is_none(),
                };
                if let Some(path) = &rec.path {
                    // A paragraph with a tracked deletion is written from its record: its mark is not in the canonical form.
                    if !sect_changed
                        && carries(path)
                        && rec.revision.is_none()
                        && !rec.fresh_mark
                        && rec.format_change.is_none()
                        && !self.plan.touches(path)
                        && self.canon_matches(path, &model::canon_block(block, true))
                        && self.lists_kept(block)
                    {
                        return Ok(self.raw_of(self.orig(path)?));
                    }
                }
                self.paragraph(p, &rec, brk)
            }
            FlowBlock::Table(t) => {
                let path = match self.records.get(&t.id) {
                    Some(Rec::Table { path, .. }) => path.clone(),
                    _ => return Err(encode_error(format!("table {} has no native record", t.id))),
                };
                if let Some(path) = &path {
                    if !self.plan.touches(path) && self.canon_matches(path, &model::canon_block(block, true)) && self.lists_kept(block) {
                        return Ok(self.raw_of(self.orig(path)?));
                    }
                }
                self.table(t, path)
            }
            FlowBlock::Image(node) => {
                let path = match self.records.get(&node.id) {
                    Some(Rec::Image { path }) => path.clone(),
                    _ => return Err(encode_error(format!("picture {} has no native record", node.id))),
                };
                match path {
                    Some(path) => {
                        if self.canon_matches(&path, &model::canon_block(block, true)) {
                            return Ok(self.raw_of(self.orig(&path)?));
                        }
                        self.patched_picture(&path, node)
                    }
                    None => self.new_picture(node),
                }
            }
            FlowBlock::Opaque { id, .. } => match self.records.get(id) {
                Some(Rec::Opaque { path }) => Ok(self.raw_of(self.orig(path)?)),
                _ => Err(encode_error(format!("opaque block {id} has no native record"))),
            },
        }
    }

    fn paragraph(&self, p: &Paragraph, rec: &ParaRec, brk: Option<(&Section, &[usize])>) -> DltResult<Vec<u8>> {
        let orig = match rec.element() {
            Some(path) => Some(self.orig(path)?),
            None => None,
        };
        let children: Vec<Node<'a, 'a>> = orig.map(elements).unwrap_or_default();
        let orig_ppr = children.iter().copied().find(|n| is_w(*n, "pPr"));
        let mut ppr_parts = match orig_ppr {
            Some(node) => tree::parts_of(self.tree, node, props::ppr_rank),
            None => Vec::new(),
        };
        let mut rounding = Vec::new();
        let list = props::ListWrite { num_id: rec.list, style_has_list: false };
        props::apply_para_props(&mut ppr_parts, &rec.direct, &p.format, &ParaProps::parse(orig_ppr), &list, &mut rounding)?;
        let orig_style = orig_ppr
            .and_then(|n| elements(n).into_iter().find(|c| is_w(*c, "pStyle")))
            .and_then(|c| w_attr(c, "val"))
            .map(str::to_string);
        if p.style_ref != orig_style {
            match &p.style_ref {
                Some(style) => {
                    let markup = format!("<w:pStyle w:val=\"{}\"/>", bx::escape_attr(style)?);
                    tree::set_part(&mut ppr_parts, "w:pStyle", 1, markup.into_bytes());
                }
                None => tree::remove_part(&mut ppr_parts, "w:pStyle"),
            }
        }
        let mut dropped_break = false;
        match brk {
            Some((section, sect_path)) => {
                // A break moved to this paragraph is copied as it is when its section is unchanged.
                let unchanged = !sect_path.is_empty() && self.original.section_by_path.get(sect_path).is_some_and(|c| *c == model::canon_section(section));
                let bytes = if sect_path.is_empty() {
                    self.new_sect_bytes(section)?
                } else if unchanged {
                    self.raw_of(self.orig(sect_path)?)
                } else {
                    self.sect_bytes(Some(self.orig(sect_path)?), &section.setup)?
                };
                tree::set_part(&mut ppr_parts, "w:sectPr", 35, bytes);
            }
            None if rec.element().and_then(|path| self.own_section_break(path)).is_some() => {
                tree::remove_part(&mut ppr_parts, "w:sectPr");
                dropped_break = true;
            }
            None => {}
        }
        if let Some(date) = &rec.format_change {
            // The properties the paragraph had before a tracked join (394): its element's `w:pPr`, less its mark, section
            // break and earlier change.
            let kept: Vec<Part> = match orig_ppr {
                Some(node) => tree::parts_of(self.tree, node, props::ppr_rank).into_iter().filter(|part| !matches!(part.key.as_str(), "w:rPr" | "w:sectPr" | "w:pPrChange")).collect(),
                None => Vec::new(),
            };
            let before = if kept.is_empty() { b"<w:pPr/>".to_vec() } else { tree::assemble(b"<w:pPr>", &kept, "w:pPr") };
            let mut bytes = format!("<w:pPrChange{}>", self.revision_attrs(date)).into_bytes();
            bytes.extend_from_slice(&before);
            bytes.extend_from_slice(b"</w:pPrChange>");
            let rank = props::ppr_rank("w:pPrChange").ok_or_else(|| encode_error("w:pPrChange has no pPr order"))?;
            tree::set_part(&mut ppr_parts, "w:pPrChange", rank, bytes);
        }
        if rec.fresh_mark || rec.revision.is_some() {
            // A new mark (Enter, 393) does not take the tracked change of the element's mark; a mark with its own change
            // replaces it. A deletion of a mark that another author inserted keeps that insertion before it (394).
            let keep_insertion = !rec.fresh_mark && matches!(rec.revision, Some(Revision::Deleted { .. }));
            self.clear_mark_revision(&mut ppr_parts, keep_insertion)?;
        }
        if let Some(Revision::Inserted { date, .. }) = &rec.revision {
            // An inserted paragraph mark is `w:ins` in the `w:rPr` of its `w:pPr`. The formatting the mark already has is kept.
            let ins = format!("<w:ins{}/>", self.revision_attrs(date));
            self.set_mark_revision(&mut ppr_parts, &ins)?;
        }
        if let Some(Revision::Deleted { date, .. }) = &rec.revision {
            // A deleted paragraph mark is `w:del` in the `w:rPr` of its `w:pPr`. The formatting the mark already has is kept.
            let del = format!("<w:del{}/>", self.revision_attrs(date));
            self.set_mark_revision(&mut ppr_parts, &del)?;
        }
        let ppr_bytes = match orig_ppr {
            // A `w:pPr` that held only the section break it no longer carries is left out.
            Some(_) if dropped_break && ppr_parts.is_empty() => None,
            Some(node) => Some(tree::assemble(&open_head(self.tree, node)?, &ppr_parts, "w:pPr")),
            None if !ppr_parts.is_empty() => Some(tree::assemble(b"<w:pPr>", &ppr_parts, "w:pPr")),
            None => None,
        };

        // Markers that the edit dropped and the save writes back: before the first run of the element's first paragraph, or
        // after the last run of its last one (the parts of a split element, 393).
        let (restored_lead, restored_tail) = match rec.element().and_then(|path| Some((path, self.element_parts.get(path)?))) {
            Some((path, (first, last))) => (
                if *first == p.id { self.plan.restored_lead.get(path).cloned().unwrap_or_default() } else { Vec::new() },
                if *last == p.id { self.plan.restored_tail.get(path).cloned().unwrap_or_default() } else { Vec::new() },
            ),
            None => (Vec::new(), Vec::new()),
        };
        let mut leading = Some(restored_lead);
        let mut parts: Vec<Part> = Vec::new();
        if let Some(bytes) = ppr_bytes {
            parts.push(Part { key: "w:pPr".into(), rank: 0, bytes });
        }
        self.check_inserted_fields(p, &children)?;
        let mut pieces: Vec<Piece> = Vec::new();
        for run in &p.runs {
            let record = self.run_record(&run.id)?;
            let mut lead = record.lead.clone();
            if let Some(restored) = leading.take() {
                lead.extend(restored);
                lead.sort_unstable();
            }
            for &index in &lead {
                pieces.push(self.marker_piece(&children, index, rec)?);
            }
            // A copied run (395) indexes the children of the element it was copied from.
            let copied_from: Vec<Node<'a, 'a>>;
            let kids: &[Node<'a, 'a>] = match &record.from {
                Some(path) => {
                    copied_from = tree::node_at(self.tree.root(), path).map(elements).unwrap_or_default();
                    &copied_from
                }
                None => &children,
            };
            let bytes = self.run(run, &record, kids)?;
            // A link's run is written inside its `w:hyperlink` (353).
            if let Some((origin, link)) = record.origin.zip(record.link).filter(|(origin, _)| kids.get(*origin).is_some_and(|n| is_w(*n, "hyperlink"))) {
                let kept = (record.revision.is_none() && record.from.is_none()).then(|| Box::new((link, run.text.clone(), run.style.clone())));
                let head = open_head(self.tree, kids[origin])?;
                // A deleted run, or a run this engine inserted, is wrapped once its link is known to stay a `w:hyperlink`
                // (`link_groups`): a link deleted whole is written as a deleted field (414b), a link inserted whole (a tracked
                // paste, 413) as an inserted one.
                // A run of another author's insertion inside the link (424) is written inside that insertion, as in the paragraph.
                let within = record.revision.as_ref().and_then(|r| r.source().cloned()).filter(|_| record.from.is_none()).map(|source| {
                    let deleted = match &record.revision {
                        Some(Revision::Deleted { date, id, .. }) => Some((date.clone(), id.clone())),
                        _ => None,
                    };
                    (source, deleted)
                });
                let (deleted, inserted, bytes) = match &record.revision {
                    _ if within.is_some() => (None, None, bytes),
                    Some(Revision::Deleted { date, .. }) => (Some(date.clone()), None, bytes),
                    Some(Revision::Inserted { date, author, source: None }) if author == model::REVISION_AUTHOR => (None, Some(date.clone()), bytes),
                    other => (None, None, self.wrap_revision(bytes, other.as_ref())),
                };
                pieces.push(Piece::Linked { origin, from: record.from.clone(), head, kept, deleted, inserted, within, bytes });
                continue;
            }
            // A run of an insertion parsed from the file is written inside that insertion, with its author, date and id (184).
            let within = record.revision.as_ref().and_then(|r| r.source().cloned()).zip(record.origin).filter(|_| record.from.is_none());
            pieces.push(match (&record.revision, within) {
                (_, Some((source, origin))) => {
                    let deleted = match &record.revision {
                        Some(Revision::Deleted { date, id, .. }) => Some((date.clone(), id.clone())),
                        _ => None,
                    };
                    Piece::Within { origin, source, deleted, bytes }
                }
                (Some(Revision::Deleted { date, .. }), None) => Piece::Deleted { date: date.clone(), bytes },
                (Some(Revision::Inserted { .. }), None) => Piece::Inserted(self.wrap_revision(bytes, record.revision.as_ref())),
                // An empty run inside a field deleted whole as a tracked change (Word writes one in a field's code) goes in the
                // deletion (414b).
                (None, None) if run.text.is_empty() && record.from.is_none() && record.origin.is_some_and(|index| rec.tracked_deleted.contains_key(&index)) => {
                    let date = record.origin.and_then(|index| rec.tracked_deleted.get(&index)).cloned().unwrap_or_default();
                    Piece::Deleted { date, bytes: deleted_run_markup(bytes)? }
                }
                (None, None) if run.text.is_empty() && self.holds_comment_reference(&record, kids) => Piece::Joinable(bytes),
                (None, None) => Piece::Plain(bytes),
            });
        }
        // A paragraph without runs takes the leading markers after its properties, as its tail. The tail goes with the runs, so
        // the end of a field deleted as a tracked change joins its deletion (414b).
        let mut tail = rec.tail.clone();
        tail.extend(restored_tail);
        tail.extend(leading.take().unwrap_or_default());
        tail.sort_unstable();
        for &index in &tail {
            pieces.push(self.marker_piece(&children, index, rec)?);
        }
        let mut pieces = self.link_groups(pieces, &children, rec.path.as_deref())?;
        // Word shows the old result before its replacement when a field or text beside a deletion fills the paragraph.
        if let [Piece::Inserted(_), rest @ ..] = pieces.as_slice() {
            let standalone = !rec.tracked_deleted.is_empty() || children.iter().any(|n| is_w(*n, "fldSimple") || is_w(*n, "del"));
            if standalone && rest.iter().all(|piece| matches!(piece, Piece::Deleted { .. } | Piece::KeptDeletion(_))) {
                pieces.rotate_left(1);
            }
        }
        let mut used_ids = self.used_revision_ids.borrow_mut();
        parts.extend(self.deletion_parts(pieces, &mut used_ids)?);
        drop(used_ids);
        // A later part of a split element is a new `w:p`: the element's paragraph ids stay with its first part.
        let head = match (orig, &rec.path) {
            (Some(node), Some(_)) => open_head(self.tree, node)?,
            _ => b"<w:p>".to_vec(),
        };
        Ok(tree::assemble(&head, &parts, "w:p"))
    }

    /// A field inside a file's `w:ins` (Word's tracked paste of a link, 413) whose result had text and now shows none is refused:
    /// Word deletes such a field whole, and this writer keeps the field's characters, which would leave an empty field (an empty
    /// link after Accept All).
    fn check_inserted_fields(&self, p: &Paragraph, children: &[Node<'a, 'a>]) -> DltResult<()> {
        // Per open field: whether its separator is passed, whether its result has text in the file, whether it shows text now.
        let mut open: Vec<(bool, bool, bool)> = Vec::new();
        for run in &p.runs {
            let record = self.run_record(&run.id)?;
            let insertion = record.origin.and_then(|index| children.get(index).copied()).filter(|node| is_w(*node, "ins") && record.from.is_none());
            let source = record.revision.as_ref().and_then(|revision| revision.source()).map(|source| source.child);
            let runs = insertion.zip(source).and_then(|(node, child)| Some((parse::insertion_runs(node)?, child)));
            let field = runs.as_ref().and_then(|(runs, child)| runs.get(*child)).map(|(node, _)| *node).filter(|node| parse::is_field_run(*node));
            let Some(node) = field else {
                let shows = !run.text.is_empty() && !matches!(record.revision, Some(Revision::Deleted { .. }));
                for field in open.iter_mut().filter(|field| field.0) {
                    field.2 |= shows;
                }
                continue;
            };
            match parse::fld_char_kind(node) {
                Some(parse::FldChar::Begin) => {
                    let had = runs.as_ref().is_some_and(|(runs, child)| result_has_text(runs, *child));
                    open.push((false, had, false));
                }
                Some(parse::FldChar::Separate) => {
                    if let Some(field) = open.last_mut() {
                        field.0 = true;
                    }
                }
                Some(parse::FldChar::End) => {
                    if let Some((_, true, false)) = open.pop() {
                        return Err(DltError::invalid("all of the text of a field inside a tracked insertion cannot be deleted yet"));
                    }
                }
                None => {}
            }
        }
        Ok(())
    }

    fn run_record(&self, id: &Id) -> DltResult<RunRec> {
        match self.records.get(id) {
            Some(Rec::Run { origin, atom, direct, lead, revision, link, from, .. }) => Ok(RunRec {
                origin: *origin,
                atom: *atom,
                direct: direct.clone(),
                lead: lead.clone(),
                revision: revision.clone(),
                link: *link,
                from: from.clone(),
            }),
            _ => Err(encode_error(format!("run {id} has no native record"))),
        }
    }

    /// The `w:id`, `w:author` and `w:date` attributes of the next tracked change. Ids are unique in the document.
    fn revision_attrs(&self, date: &str) -> String {
        let id = self.next_revision.get();
        self.next_revision.set(id.saturating_add(1));
        format!(" w:id=\"{id}\" w:author=\"{}\" w:date=\"{date}\"", model::REVISION_AUTHOR)
    }

    /// Takes the tracked change (`w:ins`, `w:del`, `w:moveFrom`, `w:moveTo`) out of the `w:rPr` of a paragraph mark; an `w:rPr`
    /// left without children goes.
    fn clear_mark_revision(&self, ppr_parts: &mut Vec<Part>, keep_insertion: bool) -> DltResult<()> {
        let Some(existing) = ppr_parts.iter().find(|part| part.key == "w:rPr") else { return Ok(()) };
        if existing.bytes.ends_with(b"/>") {
            return Ok(());
        }
        let text = String::from_utf8(existing.bytes.clone()).map_err(|_| encode_error("the paragraph mark properties are not UTF-8"))?;
        let wrapper = format!("<x xmlns:w=\"{NS_W}\">");
        let wrapped = format!("{wrapper}{text}</x>");
        let doc = roxmltree::Document::parse(&wrapped).map_err(|e| encode_error(format!("the paragraph mark properties cannot be read: {e}")))?;
        let Some(rpr) = doc.root_element().first_element_child() else { return Ok(()) };
        let tracked = |n: &roxmltree::Node<'_, '_>| {
            n.tag_name().namespace() == Some(NS_W) && matches!(n.tag_name().name(), "ins" | "del" | "moveFrom" | "moveTo") && !(keep_insertion && n.tag_name().name() == "ins")
        };
        let children: Vec<_> = rpr.children().filter(|c| c.is_element()).collect();
        let cut: Vec<std::ops::Range<usize>> = children.iter().filter(|c| tracked(c)).map(|c| c.range().start - wrapper.len()..c.range().end - wrapper.len()).collect();
        if cut.is_empty() {
            return Ok(());
        }
        if cut.len() == children.len() {
            tree::remove_part(ppr_parts, "w:rPr");
            return Ok(());
        }
        let mut bytes = Vec::with_capacity(text.len());
        let mut at = 0;
        for range in cut {
            bytes.extend_from_slice(&text.as_bytes()[at..range.start]);
            at = range.end;
        }
        bytes.extend_from_slice(&text.as_bytes()[at..]);
        let rank = props::ppr_rank("w:rPr").ok_or_else(|| encode_error("w:rPr has no pPr order"))?;
        tree::set_part(ppr_parts, "w:rPr", rank, bytes);
        Ok(())
    }

    /// Puts the revision element `mark` (`w:ins` or `w:del`) at the start of the `w:rPr` of a paragraph mark. The
    /// properties the mark already has stay after it. The schema puts the revision elements first in `w:rPr`.
    fn set_mark_revision(&self, ppr_parts: &mut Vec<Part>, mark: &str) -> DltResult<()> {
        let rank = props::ppr_rank("w:rPr").ok_or_else(|| encode_error("w:rPr has no pPr order"))?;
        let bytes = match ppr_parts.iter().find(|part| part.key == "w:rPr") {
            Some(existing) if existing.bytes.ends_with(b"/>") => format!("<w:rPr>{mark}</w:rPr>").into_bytes(),
            Some(existing) => {
                let open_end = existing
                    .bytes
                    .iter()
                    .position(|&b| b == b'>')
                    .ok_or_else(|| encode_error("the paragraph mark properties have no start tag"))?;
                // A `w:del` goes after an insertion the mark keeps (the schema's order: `w:ins`, `w:del`).
                let mut at = open_end + 1;
                let rest = &existing.bytes[at..];
                if mark.starts_with("<w:del") && rest.starts_with(b"<w:ins") {
                    let close = rest.iter().position(|&b| b == b'>').ok_or_else(|| encode_error("an insertion mark has no end"))?;
                    at += if rest[close - 1] == b'/' {
                        close + 1
                    } else {
                        let end = rest.windows(8).position(|w| w == b"</w:ins>").ok_or_else(|| encode_error("an insertion mark has no end tag"))?;
                        end + 8
                    };
                }
                let mut bytes = existing.bytes[..at].to_vec();
                bytes.extend_from_slice(mark.as_bytes());
                bytes.extend_from_slice(&existing.bytes[at..]);
                bytes
            }
            None => format!("<w:rPr>{mark}</w:rPr>").into_bytes(),
        };
        tree::set_part(ppr_parts, "w:rPr", rank, bytes);
        Ok(())
    }

    /// The pieces with each span of runs of one link written as its `w:hyperlink` (353): the link's own bytes while the span is
    /// the runs the file's link was read as, unchanged; else the link's start tag, which keeps its `r:id`, `w:anchor`, `w:history`
    /// and `w:tooltip`, around the runs.
    fn link_groups(&self, pieces: Vec<Piece>, children: &[Node<'a, 'a>], path: Option<&[usize]>) -> DltResult<Vec<Piece>> {
        let mut out = Vec::with_capacity(pieces.len());
        let mut rest = pieces.into_iter().peekable();
        while let Some(piece) = rest.next() {
            let Piece::Linked { origin, from, head, .. } = &piece else {
                out.push(piece);
                continue;
            };
            let (origin, from, head) = (*origin, from.clone(), head.clone());
            let mut group = vec![piece];
            while matches!(rest.peek(), Some(Piece::Linked { origin: next, from: next_from, .. }) if *next == origin && *next_from == from) {
                group.extend(rest.next());
            }
            // A link that one tracked deletion took whole is a deleted `HYPERLINK` field, as Word writes it (414b); a link that this
            // engine inserted whole (a tracked paste) is an inserted one (413). Otherwise each deleted run is a `w:del` inside the
            // link (418) and each inserted run a `w:ins`.
            let dates: BTreeSet<&String> = group.iter().filter_map(|piece| if let Piece::Linked { deleted, .. } = piece { deleted.as_ref() } else { None }).collect();
            let whole = dates.len() == 1 && group.iter().all(|piece| matches!(piece, Piece::Linked { deleted: Some(_), .. }));
            let inserted_dates: BTreeSet<&String> = group.iter().filter_map(|piece| if let Piece::Linked { inserted, .. } = piece { inserted.as_ref() } else { None }).collect();
            let inserted_whole = inserted_dates.len() == 1 && group.iter().all(|piece| matches!(piece, Piece::Linked { inserted: Some(_), .. }));
            // Replacing a standalone link leaves two HYPERLINK fields until Word resolves the revisions (414).
            let replaced = out.is_empty() && rest.peek().is_none() && dates.len() == 1 && dates == inserted_dates
                && matches!(&group[0], Piece::Linked { inserted: Some(_), .. })
                && group[1..].iter().all(|piece| matches!(piece, Piece::Linked { deleted: Some(_), .. }));
            let code = if whole || inserted_whole || replaced {
                let link = match &from {
                    Some(path) => tree::node_at(self.tree.root(), path).and_then(|element| elements(element).get(origin).copied()),
                    None => children.get(origin).copied(),
                }
                .ok_or_else(|| encode_error("link index is out of range"))?;
                // A replacement can keep the original wrapper if a field cannot carry all its attributes.
                let code = self.hyperlink_code(link);
                if replaced { code.ok() } else { Some(code?) }
            } else {
                None
            };
            if let Some(code) = code {
                let date = dates.into_iter().chain(inserted_dates).next().cloned().unwrap_or_default();
                let end = self.field_end(group.last().ok_or_else(|| encode_error("a link has no run"))?.bytes())?;
                let mut runs: Vec<Vec<u8>> = group.into_iter().map(|piece| piece.bytes().to_vec()).collect();
                let deleted = if replaced { runs.split_off(1) } else if whole { std::mem::take(&mut runs) } else { Vec::new() };
                if !deleted.is_empty() {
                    out.extend(self.deleted_link_field(&code, deleted, &end, &date)?);
                }
                if !runs.is_empty() {
                    out.push(Piece::Plain(self.inserted_link_field(&code, runs, &end, &date)?));
                }
                continue;
            }
            // A copied link (395) is written from its runs; its element is another paragraph's.
            let read = path.filter(|_| from.is_none()).and_then(|path| self.original_links.get(&(path.to_vec(), origin)));
            let untouched = read.is_some_and(|read| {
                read.len() == group.len()
                    && group.iter().zip(read).all(|(piece, read)| matches!(piece, Piece::Linked { kept: Some(kept), .. } if kept.as_ref() == read))
            });
            let bytes = if untouched {
                let node = children.get(origin).copied().ok_or_else(|| encode_error("link index is out of range"))?;
                self.raw_of(node)
            } else {
                // The runs of another author's insertion are one `w:ins` per span, with this engine's deletions among them inside
                // it (R5, 424), as `deletion_parts` writes them in the paragraph; `Source::child` of a link's run names its `w:ins`.
                let inner: Vec<Piece> = group
                    .into_iter()
                    .map(|piece| match piece {
                        Piece::Linked { within: Some((source, deleted)), bytes, .. } => Piece::Within { origin: source.child, source, deleted, bytes },
                        Piece::Linked { deleted: Some(date), bytes, .. } => {
                            Piece::Plain(self.wrap_revision(bytes, Some(&Revision::Deleted { date, text: String::new(), within: None, id: None })))
                        }
                        Piece::Linked { inserted: Some(date), bytes, .. } => Piece::Plain(self.wrap_revision(bytes, Some(&crate::ops::own_insertion(&date)))),
                        other => Piece::Plain(other.bytes().to_vec()),
                    })
                    .collect();
                let mut used_ids = self.used_revision_ids.borrow_mut();
                let parts = self.deletion_parts(inner, &mut used_ids)?;
                drop(used_ids);
                let mut bytes = head;
                for part in parts {
                    bytes.extend_from_slice(&part.bytes);
                }
                bytes.extend_from_slice(b"</w:hyperlink>");
                bytes
            };
            out.push(Piece::Plain(bytes));
        }
        Ok(out)
    }

    /// A marker of the paragraph's element (child `index`): as it is, or, when a tracked deletion took it with its field (414b), as
    /// a deleted run of that deletion (`w:instrText` as `w:delInstrText`).
    fn marker_piece(&self, children: &[Node<'a, 'a>], index: usize, rec: &ParaRec) -> DltResult<Piece> {
        let node = children.get(index).copied().ok_or_else(|| encode_error("marker index is out of range"))?;
        let revision = ["ins", "del", "moveFrom", "moveTo"].iter().any(|name| is_w(node, name));
        Ok(match rec.tracked_deleted.get(&index) {
            Some(_) if revision => {
                return Err(DltError::invalid("a field whose code holds a tracked change cannot be deleted as a tracked change yet"));
            }
            Some(date) => Piece::Deleted { date: date.clone(), bytes: deleted_run_markup(self.raw_of(node))? },
            // An existing revision must stay a sibling even when both neighbours are deleted in the same second.
            None if is_w(node, "del") => Piece::KeptDeletion(self.raw_of(node)),
            None if revision => Piece::Plain(self.raw_of(node)),
            None => Piece::Joinable(self.raw_of(node)),
        })
    }

    /// A link that one tracked deletion of `date` took whole, as Word writes it (414b, `tracked_object_delete.py` link,
    /// `tracked_field_forms.py`): a `HYPERLINK` field inside the deletion. Its begin, code and separator runs have no properties,
    /// its result is the link's deleted `runs`, and its end run takes the properties of the last one.
    fn deleted_link_field(&self, code: &str, runs: Vec<Vec<u8>>, end: &[u8], date: &str) -> DltResult<Vec<Piece>> {
        let deleted = |bytes: Vec<u8>| Piece::Deleted { date: date.to_string(), bytes };
        let mut out = vec![deleted(FIELD_BEGIN.as_bytes().to_vec()), deleted(field_code(code, "w:delInstrText")?), deleted(FIELD_SEPARATE.as_bytes().to_vec())];
        out.extend(runs.into_iter().map(deleted));
        out.push(deleted(end.to_vec()));
        Ok(out)
    }

    /// A link this engine inserted whole (a tracked paste of a copy that holds it, 413), as Word writes it (measured,
    /// `tests/word-oracle/tracked_paste_link.py`): one `w:ins` around the `HYPERLINK` field's begin, code (`w:instrText`),
    /// separator, the link's runs and end, the end run with the last run's `w:rPr`. Reject All leaves no link, as Word's.
    fn inserted_link_field(&self, code: &str, runs: Vec<Vec<u8>>, end: &[u8], date: &str) -> DltResult<Vec<u8>> {
        let mut bytes = [FIELD_BEGIN.as_bytes().to_vec(), field_code(code, "w:instrText")?, FIELD_SEPARATE.as_bytes().to_vec()].concat();
        for run in runs {
            bytes.extend(run);
        }
        bytes.extend_from_slice(end);
        Ok(self.wrap_revision(bytes, Some(&crate::ops::own_insertion(date))))
    }

    /// The field code Word gives a `w:hyperlink` (measured, `tracked_field_forms.py`): ` HYPERLINK "target" \l "anchor" \t
    /// "frame" \o "tooltip" \h `, each part when the link has it (the target is its relationship's), `\h` when it has no
    /// `w:history`. Inside the quotes a backslash or a quote takes a backslash before it. A link with another attribute
    /// (`w:docLocation`) is refused.
    fn hyperlink_code(&self, link: Node<'a, 'a>) -> DltResult<String> {
        let refused = |what: String| DltError::invalid(format!("a link {what} cannot be written as a tracked HYPERLINK field yet"));
        let quoted = |value: &str| format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""));
        for attribute in link.attributes() {
            match (attribute.namespace(), attribute.name()) {
                (Some(NS_R), "id") | (Some(NS_W), "anchor" | "tgtFrame" | "tooltip" | "history") => {}
                (_, name) => return Err(refused(format!("with the attribute {name}"))),
            }
        }
        let mut code = String::from(" HYPERLINK");
        if let Some(id) = link.attribute((NS_R, "id")) {
            let target = self.link_targets.get(id).ok_or_else(|| refused(format!("whose relationship {id} is not an external link")))?;
            code.push_str(&format!(" {}", quoted(target)));
        }
        for (name, switch) in [("anchor", "l"), ("tgtFrame", "t"), ("tooltip", "o")] {
            if let Some(value) = w_attr(link, name) {
                code.push_str(&format!(" \\{switch} {}", quoted(value)));
            }
        }
        if !w_attr(link, "history").is_some_and(|value| props::on_off(Some(value))) {
            code.push_str(" \\h");
        }
        code.push(' ');
        Ok(code)
    }

    /// The end run of a field deleted as a tracked change, after its last result run `last` (as written): it takes that run's
    /// properties, as Word writes it (414b, `tracked_field_forms.py`).
    fn field_end(&self, last: &[u8]) -> DltResult<Vec<u8>> {
        let text = std::str::from_utf8(last).map_err(|_| encode_error("a written run is not UTF-8"))?;
        // The run is read with the namespaces of the document's root in scope.
        let mut wrapper = String::from("<x");
        for namespace in self.tree.root().namespaces() {
            match namespace.name() {
                Some(prefix) => wrapper.push_str(&format!(" xmlns:{prefix}=\"{}\"", bx::escape_attr(namespace.uri())?)),
                None => wrapper.push_str(&format!(" xmlns=\"{}\"", bx::escape_attr(namespace.uri())?)),
            }
        }
        if self.tree.root().lookup_namespace_uri(Some("w")).is_none() {
            wrapper.push_str(&format!(" xmlns:w=\"{NS_W}\""));
        }
        wrapper.push('>');
        let xml = format!("{wrapper}{text}</x>");
        let doc = roxmltree::Document::parse(&xml).map_err(|e| encode_error(format!("a written run cannot be read: {e}")))?;
        let rpr = doc.root_element().first_element_child().filter(|run| is_w(*run, "r")).and_then(|run| elements(run).into_iter().find(|c| is_w(*c, "rPr")));
        let mut out = b"<w:r>".to_vec();
        if let Some(rpr) = rpr {
            out.extend_from_slice(&xml.as_bytes()[rpr.range()]);
        }
        out.extend_from_slice(b"<w:fldChar w:fldCharType=\"end\"/></w:r>");
        Ok(out)
    }

    /// A simple field deleted as a tracked change (414b), as Word writes it (`tracked_object_delete.py` fldsimple,
    /// `tracked_field_forms.py`): a field of its own whose begin keeps `w:fldLock`, its `w:instr` as `w:delInstrText`, a
    /// separator, its runs as deleted runs and an end that takes the last run's properties. Word drops `w:dirty` when converting
    /// the field to a deletion. A simple field that holds anything but runs, or no run, is refused.
    fn deleted_simple_field(&self, field: Node<'a, 'a>, copied: bool) -> DltResult<Vec<u8>> {
        let refused = |what: &str| DltError::invalid(format!("a simple field {what} cannot be deleted as a tracked change yet"));
        let runs = elements(field);
        let Some(last) = runs.last().copied() else { return Err(refused("without a result")) };
        if !runs.iter().all(|run| is_w(*run, "r")) {
            return Err(refused("that holds more than runs"));
        }
        let on = |value: &str| props::on_off(Some(value));
        let mut begin = String::from("<w:r><w:fldChar w:fldCharType=\"begin\"");
        for attribute in field.attributes() {
            match (attribute.namespace(), attribute.name()) {
                (Some(NS_W), "instr") => {}
                (Some(NS_W), "fldLock") if on(attribute.value()) => begin.push_str(" w:fldLock=\"1\""),
                (Some(NS_W), "fldLock" | "dirty") => {}
                (_, name) => return Err(refused(&format!("with the attribute {name}"))),
            }
        }
        begin.push_str("/></w:r>");
        let mut out = begin.into_bytes();
        out.extend(field_code(w_attr(field, "instr").unwrap_or_default(), "w:delInstrText")?);
        out.extend_from_slice(FIELD_SEPARATE.as_bytes());
        for run in &runs {
            let bytes = if copied { self.new_drawing_ids(*run) } else { self.raw_of(*run) };
            out.extend(deleted_run_markup(bytes)?);
        }
        out.extend(self.field_end(&self.raw_of(last))?);
        Ok(out)
    }

    /// The bytes of a copied object (395) with a new `wp:docPr` id for each drawing in it: Word gives a pasted picture its own id
    /// (measured, `tests/word-oracle/paragraph_copy_objects.py`).
    fn new_drawing_ids(&self, node: Node<'a, 'a>) -> Vec<u8> {
        let raw = self.raw_of(node);
        let start = node.range().start;
        let mut splices = Vec::new();
        for docpr in node.descendants().filter(|n| is_ns(*n, NS_WP, "docPr")) {
            let Some(attribute) = docpr.attributes().find(|a| a.name() == "id" && a.namespace().is_none()) else { continue };
            let range = attribute.range_value();
            let id = self.next_drawing_id.get();
            self.next_drawing_id.set(id + 1);
            splices.push((range.start - start, range.end - start, id.to_string()));
        }
        let mut out = raw;
        for (from, to, id) in splices.into_iter().rev() {
            if to <= out.len() {
                out.splice(from..to, id.into_bytes());
            }
        }
        out
    }

    /// Whether a run record is a comment reference run (`w:r` with `w:commentReference`), the run Word keeps in a deletion.
    fn holds_comment_reference(&self, record: &RunRec, children: &[Node<'a, 'a>]) -> bool {
        record.origin.and_then(|i| children.get(i).copied()).is_some_and(|node| node.descendants().any(|n| is_w(n, "commentReference")))
    }

    /// The parts of one paragraph's runs. Each span of deleted runs (of one date) is one `w:del`, as Word writes it, so the
    /// markers and comment references between its runs go inside it. Markers at the edge of a span stay outside.
    fn deletion_parts(&self, pieces: Vec<Piece>, used_ids: &mut BTreeSet<String>) -> DltResult<Vec<Part>> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < pieces.len() {
            if let Piece::Within { origin, source, .. } = &pieces[i] {
                // The runs of one insertion are one `w:ins`, with the deletions among them inside it (R5). The first `w:ins`
                // of an insertion keeps its `w:id`; a later one (the insertion was split by an edit) takes a new one.
                let end = pieces[i..].iter().position(|p| !matches!(p, Piece::Within { origin: o, .. } if o == origin)).map_or(pieces.len(), |n| i + n);
                let ins_id = self.kept_id(source.id.as_deref(), used_ids).unwrap_or_else(|| self.next_id());
                let mut bytes = format!("<w:ins{}>", self.attrs(&ins_id, &source.author, &source.date)?).into_bytes();
                let mut j = i;
                while j < end {
                    match &pieces[j] {
                        Piece::Within { deleted: Some((date, kept)), .. } => {
                            let mut k = j;
                            while k < end && matches!(&pieces[k], Piece::Within { deleted: Some((d, _)), .. } if d == date) {
                                k += 1;
                            }
                            let del_id = self.kept_id(kept.as_deref(), used_ids).unwrap_or_else(|| self.next_id());
                            bytes.extend_from_slice(format!("<w:del{}>", self.attrs(&del_id, model::REVISION_AUTHOR, date)?).as_bytes());
                            for piece in &pieces[j..k] {
                                bytes.extend_from_slice(piece.bytes());
                            }
                            bytes.extend_from_slice(b"</w:del>");
                            j = k;
                        }
                        other => {
                            bytes.extend_from_slice(other.bytes());
                            j += 1;
                        }
                    }
                }
                bytes.extend_from_slice(b"</w:ins>");
                out.push(Part { key: "run".into(), rank: u32::MAX, bytes });
                i = end;
                continue;
            }
            let date = match &pieces[i] {
                Piece::Deleted { date, .. } => date.clone(),
                other => {
                    out.push(Part { key: "run".into(), rank: u32::MAX, bytes: other.bytes().to_vec() });
                    i += 1;
                    continue;
                }
            };
            // The span runs to its last deletion of this date; markers after that deletion stay outside it.
            let mut end = i;
            for (j, piece) in pieces.iter().enumerate().skip(i) {
                match piece {
                    Piece::Deleted { date: other, .. } if *other == date => end = j + 1,
                    Piece::Joinable(_) => {}
                    _ => break,
                }
            }
            let mut bytes = format!("<w:del{}>", self.revision_attrs(&date)).into_bytes();
            for piece in &pieces[i..end] {
                bytes.extend_from_slice(piece.bytes());
            }
            bytes.extend_from_slice(b"</w:del>");
            out.push(Part { key: "run".into(), rank: u32::MAX, bytes });
            i = end;
        }
        Ok(out)
    }

    /// The `w:id` of a tracked change read from the file, when no earlier change of this paragraph kept it.
    fn kept_id(&self, id: Option<&str>, used_ids: &mut BTreeSet<String>) -> Option<String> {
        id.filter(|id| used_ids.insert((*id).to_string())).map(str::to_string)
    }

    /// A new `w:id`, unique in the document (above every id the file has).
    fn next_id(&self) -> String {
        let id = self.next_revision.get();
        self.next_revision.set(id.saturating_add(1));
        id.to_string()
    }

    /// The `w:id`, `w:author` and `w:date` attributes of a tracked change, escaped for an attribute.
    fn attrs(&self, id: &str, author: &str, date: &str) -> DltResult<String> {
        Ok(format!(" w:id=\"{}\" w:author=\"{}\" w:date=\"{}\"", bx::escape_attr(id)?, bx::escape_attr(author)?, bx::escape_attr(date)?))
    }

    /// Wraps the markup of a run in `w:ins` (tracked insertion) or `w:del` (tracked deletion).
    fn wrap_revision(&self, bytes: Vec<u8>, revision: Option<&Revision>) -> Vec<u8> {
        let (tag, date) = match revision {
            Some(Revision::Inserted { date, .. }) => ("w:ins", date),
            Some(Revision::Deleted { date, .. }) => ("w:del", date),
            None => return bytes,
        };
        let mut out = format!("<{tag}{}>", self.revision_attrs(date)).into_bytes();
        out.extend_from_slice(&bytes);
        out.extend_from_slice(format!("</{tag}>").as_bytes());
        out
    }

    fn run(&self, run: &TextRun, record: &RunRec, children: &[Node<'a, 'a>]) -> DltResult<Vec<u8>> {
        // A tracked deletion is written from its record: the removed text, in `w:delText`.
        let deleted = match &record.revision {
            Some(Revision::Deleted { text, .. }) => Some(text.as_str()),
            _ => None,
        };
        if let Some((kind, id)) = self.note_ids.get(&run.id) {
            let style = match self.records.get(&run.id) {
                Some(Rec::Run { rstyle: Some(style), .. }) => style.as_str(),
                _ => kind.reference_id(),
            };
            return crate::footnote::reference_xml(*kind, *id, style);
        }
        // A deleted object (record 414): its run as it was, its text as deleted text; the deletion is written around it.
        if deleted.is_some() && record.atom {
            let index = record.origin.ok_or_else(|| encode_error("a deleted atom has no original element"))?;
            let node = children.get(index).copied().ok_or_else(|| encode_error("deleted atom index is out of range"))?;
            if is_w(node, "fldSimple") {
                return self.deleted_simple_field(node, record.from.is_some());
            }
            if !is_w(node, "r") {
                return Err(DltError::invalid(format!("a {} cannot be deleted as a tracked change", node.tag_name().name())));
            }
            let bytes = if record.from.is_none() { self.raw_of(node) } else { self.new_drawing_ids(node) };
            return deleted_run_markup(bytes);
        }
        if deleted.is_none() && (run.protected || record.atom) {
            let index = record.origin.ok_or_else(|| encode_error("a protected atom has no original element"))?;
            let node = children.get(index).copied().ok_or_else(|| encode_error("protected atom index is out of range"))?;
            // Another author's deletion inside a link (424): its `w:del`, as it is.
            if let Some(k) = record.link.filter(|_| is_w(node, "hyperlink")) {
                let kept = parse::hyperlink_runs(node).and_then(|runs| runs.get(k).copied()).filter(|entry| parse::is_kept_link_deletion(*entry));
                return kept.map(|entry| self.raw_of(entry)).ok_or_else(|| encode_error("a link's kept deletion is out of range"));
            }
            if record.from.is_none() {
                return Ok(self.raw_of(node));
            }
            // A copy (395) of a run's object, a simple field or an equation; other objects are not pasted.
            let copyable = is_w(node, "r") || is_w(node, "fldSimple") || is_w(node, "hyperlink") || is_ns(node, crate::tree::NS_M, "oMath") || is_ns(node, crate::tree::NS_M, "oMathPara");
            if !copyable {
                return Err(DltError::invalid(format!("the copy holds a {} that cannot be pasted", node.tag_name().name())));
            }
            return Ok(self.new_drawing_ids(node));
        }
        // The run's own `w:r`: its origin is the paragraph child, or the `w:ins` the run was parsed from, whose `w:r` is named
        // by the source (184).
        let orig_run = match record.origin.and_then(|i| children.get(i).copied()) {
            Some(node) if is_w(node, "r") => Some(node),
            Some(node) if is_w(node, "ins") => {
                let child = record.revision.as_ref().and_then(|r| r.source()).map(|s| s.child);
                child.and_then(|c| parse::insertion_runs(node).and_then(|runs| runs.get(c).map(|(run, _)| *run)))
            }
            // A link's run: its own `w:r` inside the `w:hyperlink` (353).
            Some(node) if is_w(node, "hyperlink") => record.link.and_then(|k| parse::hyperlink_runs(node).and_then(|runs| runs.get(k).copied())),
            _ => None,
        };
        // A field's character or code run inside an insertion (413) has no text and is written as it is.
        if let Some(node) = orig_run.filter(|node| deleted.is_none() && run.text.is_empty() && parse::is_field_run(*node)) {
            return Ok(self.raw_of(node));
        }
        let head = match orig_run {
            Some(node) => open_head(self.tree, node)?,
            None => b"<w:r>".to_vec(),
        };
        let orig_rpr = orig_run.and_then(|n| elements(n).into_iter().find(|c| is_w(*c, "rPr")));
        let mut rpr_parts = match orig_rpr {
            Some(node) => tree::parts_of(self.tree, node, props::rpr_rank),
            None => Vec::new(),
        };
        // Text typed just beyond a link has its character style but no source run in the paragraph.
        if orig_run.is_none() {
            if let Some(Rec::Run { rstyle: Some(style), .. }) = self.records.get(&run.id) {
                let markup = format!("<w:rStyle w:val=\"{}\"/>", bx::escape_attr(style)?);
                tree::set_part(&mut rpr_parts, "w:rStyle", 1, markup.into_bytes());
            }
        }
        props::apply_run_props(&mut rpr_parts, &record.direct, &run.style, &RunProps::parse(orig_rpr, self.theme))?;
        let mut parts: Vec<Part> = Vec::new();
        if orig_rpr.is_some() || !rpr_parts.is_empty() {
            let rpr_head = match orig_rpr {
                Some(node) => open_head(self.tree, node)?,
                None => b"<w:rPr>".to_vec(),
            };
            parts.push(Part { key: "w:rPr".into(), rank: 0, bytes: tree::assemble(&rpr_head, &rpr_parts, "w:rPr") });
        }
        let markup = match deleted {
            Some(text) => text_markup_tagged(text, "w:delText")?,
            None => text_markup(&run.text)?,
        };
        parts.push(Part { key: "text".into(), rank: u32::MAX, bytes: markup.into_bytes() });
        Ok(tree::assemble(&head, &parts, "w:r"))
    }

    fn table(&self, t: &Table, path: Option<Vec<usize>>) -> DltResult<Vec<u8>> {
        let starts = column_starts(&t.rows, t.column_widths.len());
        let grid_changed = match &path {
            Some(p) => {
                let orig_table = self.orig(p)?;
                let orig_grid = grid_of(orig_table)?;
                orig_grid != t.column_widths
            }
            None => true,
        };
        let Some(path) = path else {
            return self.new_table(t, &starts);
        };
        let orig_table = self.orig(&path)?;
        let head = open_head(self.tree, orig_table)?;
        // The cell that covers each grid position, as its top-left corner. A merge changes it; the rows of the file are walked
        // against it.
        let spans: Vec<Vec<(usize, usize)>> =
            t.rows.iter().map(|row| row.iter().map(|c| (c.column_span.max(1) as usize, c.row_span.max(1) as usize)).collect()).collect();
        let mut owner = vec![vec![None; t.column_widths.len().max(1)]; t.rows.len()];
        for placed in styles::table_places(&spans, t.column_widths.len()).iter().flatten() {
            for covered in owner.iter_mut().take(placed.row_end + 1).skip(placed.row).flat_map(|r| r.iter_mut().take(placed.col_end + 1).skip(placed.col)) {
                *covered = Some((placed.row, placed.col));
            }
        }
        let mut parts: Vec<Part> = Vec::new();
        let mut row_index = 0usize;
        // A table without a `w:tblGrid` (the schema requires one) gets the grid it was read with, after its `w:tblPr`, as Word
        // writes it on save.
        let gridless = !elements(orig_table).into_iter().any(|n| is_w(n, "tblGrid"));
        let new_grid = || -> DltResult<Part> { Ok(Part { key: "w:tblGrid".into(), rank: u32::MAX, bytes: grid_markup(b"<w:tblGrid>", &t.column_widths)? }) };
        if gridless && !elements(orig_table).into_iter().any(|n| is_w(n, "tblPr")) {
            parts.push(new_grid()?);
        }
        for child in elements(orig_table) {
            // The XML comments and processing instructions before each child go with it.
            let lead = self.leading_metadata(child);
            if !lead.is_empty() {
                parts.push(Part { key: "other".into(), rank: u32::MAX, bytes: lead });
            }
            if gridless && is_w(child, "tblPr") && !grid_changed {
                parts.push(Part { key: "other".into(), rank: u32::MAX, bytes: self.raw_of(child) });
                parts.push(new_grid()?);
                continue;
            }
            if is_w(child, "tr") {
                let row = t.rows.get(row_index).ok_or_else(|| encode_error("the model has fewer rows than the original table"))?;
                let bytes = self.row(child, row_index, row, &starts[row_index], &owner, &t.column_widths, grid_changed)?;
                parts.push(Part { key: "w:tr".into(), rank: u32::MAX, bytes });
                row_index += 1;
            } else if parse::row_sdt_content(child).is_some() {
                let bytes = self.row_control(child, t, &mut row_index, &starts, &owner, grid_changed)?;
                parts.push(Part { key: "w:tr".into(), rank: u32::MAX, bytes });
            } else if is_w(child, "tblPr") && grid_changed {
                let mut tblpr_parts = tree::parts_of(self.tree, child, props::tblpr_rank);
                let total: i64 = t.column_widths.iter().sum();
                let total_twips = twips_text(total)?;
                let existing = tblpr_parts.iter().position(|p| p.key == "w:tblW");
                match existing {
                    Some(i) => {
                        let mut part = tblpr_parts[i].clone();
                        tree::patch_part_attrs(&mut part, &[("w:w", Some(total_twips.clone())), ("w:type", Some("dxa".into()))])?;
                        tblpr_parts[i] = part;
                    }
                    None => tree::set_part(&mut tblpr_parts, "w:tblW", 7, format!("<w:tblW w:w=\"{total_twips}\" w:type=\"dxa\"/>").into_bytes()),
                }
                parts.push(Part { key: "w:tblPr".into(), rank: 0, bytes: tree::assemble(&open_head(self.tree, child)?, &tblpr_parts, "w:tblPr") });
                if gridless {
                    parts.push(new_grid()?);
                }
            } else if is_w(child, "tblGrid") && grid_changed {
                let mut bytes = grid_markup(&open_head(self.tree, child)?, &t.column_widths)?;
                // The former grid of a tracked change stays, after the columns.
                if let Some(change) = elements(child).into_iter().find(|n| is_w(*n, "tblGridChange")) {
                    let end = bytes.len() - b"</w:tblGrid>".len();
                    bytes.splice(end..end, self.raw_of(change));
                }
                parts.push(Part { key: "w:tblGrid".into(), rank: u32::MAX, bytes });
            } else {
                parts.push(Part { key: "other".into(), rank: u32::MAX, bytes: self.raw_of(child) });
            }
        }
        if row_index != t.rows.len() {
            return Err(encode_error("the model has more rows than the original table"));
        }
        parts.push(Part { key: "other".into(), rank: u32::MAX, bytes: self.trailing_metadata(orig_table) });
        Ok(tree::assemble(&head, &parts, "w:tbl"))
    }

    /// A row-level content control (`parse::row_sdt_content`) with its rows, each written against the next model row: the
    /// control's own markup is kept.
    fn row_control(
        &self,
        sdt: Node<'a, 'a>,
        t: &Table,
        row_index: &mut usize,
        starts: &[Vec<usize>],
        owner: &[Vec<Option<(usize, usize)>>],
        grid_changed: bool,
    ) -> DltResult<Vec<u8>> {
        let content = elements(sdt).into_iter().find(|c| is_w(*c, "sdtContent")).ok_or_else(|| encode_error("content control without w:sdtContent"))?;
        let head = self.tree.start_tag(&self.tree.span(content))?;
        let mut out = self.tree.raw(&(self.tree.span(sdt).start..head.end)).to_vec();
        let mut last = head.end;
        for child in elements(content) {
            out.extend(self.leading_metadata(child));
            if is_w(child, "tr") {
                let row = t.rows.get(*row_index).ok_or_else(|| encode_error("the model has fewer rows than the original table"))?;
                out.extend(self.row(child, *row_index, row, &starts[*row_index], owner, &t.column_widths, grid_changed)?);
                *row_index += 1;
            } else {
                out.extend(self.row_control(child, t, row_index, starts, owner, grid_changed)?);
            }
            last = self.tree.span(child).end;
        }
        out.extend_from_slice(self.tree.raw(&(last..self.tree.span(sdt).end)));
        Ok(out)
    }

    /// One original row against the model row `index`. Each `w:tc` sits at its grid column; the model cell that covers that
    /// position decides it: the cell's own start is written, a cell covered from above is a continuation, and a cell covered
    /// inside the row (by a merge) is dropped.
    #[allow(clippy::too_many_arguments)]
    fn row(
        &self,
        tr: Node<'a, 'a>,
        index: usize,
        cells: &[TableCell],
        starts: &[usize],
        owner: &[Vec<Option<(usize, usize)>>],
        grid: &[i64],
        grid_changed: bool,
    ) -> DltResult<Vec<u8>> {
        let head = open_head(self.tree, tr)?;
        let mut used = 0usize;
        let mut column = 0usize;
        // The row's empty grid columns before its cells (`w:gridBefore`) are the model's first cell, which is not written.
        let before = parse::grid_skip(tr, "gridBefore");
        if before > 0 {
            match cells.first() {
                Some(cell) if cell.column_span as usize == before && cell.row_span == 1 && cell.blocks.is_empty() => {
                    used = 1;
                    column = before;
                }
                _ => return Err(encode_error("the empty grid columns before the cells of a row (w:gridBefore) cannot be edited")),
            }
        }
        let row = RowWrite { index, cells, starts, owner, grid, grid_changed };
        let mut bytes = self.row_items(tr, &row, &mut used, &mut column)?;
        bytes.extend(self.trailing_metadata(tr));
        if used != cells.len() {
            return Err(encode_error("the model row does not match the original row"));
        }
        Ok(tree::assemble(&head, &[Part { key: "cells".into(), rank: u32::MAX, bytes }], "w:tr"))
    }

    /// The children of a row, or of the `w:sdtContent` of a cell-level content control in it (`parse::cell_sdt_content`), written
    /// as [`Self::row`] says. A control keeps its own markup; one whose cells a merge drops all is dropped with them.
    fn row_items(&self, node: Node<'a, 'a>, row: &RowWrite<'_>, used: &mut usize, column: &mut usize) -> DltResult<Vec<u8>> {
        let mut out = Vec::new();
        for child in elements(node) {
            // The XML comments and processing instructions before a child go with it (a dropped cell loses them, and the save
            // is refused for it).
            let lead = self.leading_metadata(child);
            if is_w(child, "tc") {
                let start = *column;
                *column += grid_span(child);
                match row.owner[row.index].get(start).copied().flatten() {
                    Some(corner) if corner == (row.index, start) => {
                        let k = row.starts.iter().position(|&s| s == start).ok_or_else(|| encode_error("missing cell position"))?;
                        *used += 1;
                        out.extend(lead);
                        out.extend(self.cell(child, &row.cells[k], start, row.grid, row.grid_changed)?);
                    }
                    Some((covering, _)) if covering < row.index => {
                        // A continuation as the file has it, or a cell a merge covers from above, which Word writes as one too.
                        out.extend(lead);
                        out.extend(if is_continuation(child) { self.raw_of(child) } else { self.continuation(child)? });
                    }
                    Some(_) => {}
                    None => return Err(encode_error("a grid position has no covering cell")),
                }
            } else if let Some((_, content)) = parse::cell_sdt_content(child) {
                let inner = self.row_items(content, row, used, column)?;
                if !inner.is_empty() {
                    let head = self.tree.start_tag(&self.tree.span(content))?;
                    out.extend(lead);
                    out.extend_from_slice(self.tree.raw(&(self.tree.span(child).start..head.end)));
                    out.extend(inner);
                    out.extend(self.trailing_metadata(content));
                    out.extend_from_slice(format!("</{}>", tree::qname_at(self.tree.raw(&self.tree.span(content)), 0)?).as_bytes());
                    out.extend_from_slice(self.tree.raw(&(self.tree.span(content).end..self.tree.span(child).end)));
                }
            } else {
                out.extend(lead);
                out.extend(self.raw_of(child));
            }
        }
        Ok(out)
    }

    /// A cell covered from above by a merge: its properties stay, with `w:vMerge`, and its content is an empty paragraph.
    fn continuation(&self, tc: Node<'a, 'a>) -> DltResult<Vec<u8>> {
        let head = open_head(self.tree, tc)?;
        let tcpr = elements(tc).into_iter().find(|n| is_w(*n, "tcPr"));
        let mut tcpr_parts = match tcpr {
            Some(node) => tree::parts_of(self.tree, node, props::tcpr_rank),
            None => Vec::new(),
        };
        tree::set_part(&mut tcpr_parts, "w:vMerge", props::tcpr_rank("w:vMerge").unwrap_or(0), b"<w:vMerge/>".to_vec());
        let tcpr_head = match tcpr {
            Some(node) => open_head(self.tree, node)?,
            None => b"<w:tcPr>".to_vec(),
        };
        let parts = [
            Part { key: "w:tcPr".into(), rank: 0, bytes: tree::assemble(&tcpr_head, &tcpr_parts, "w:tcPr") },
            Part { key: "block".into(), rank: u32::MAX, bytes: b"<w:p/>".to_vec() },
        ];
        Ok(tree::assemble(&head, &parts, "w:tc"))
    }

    fn cell(&self, tc: Node<'a, 'a>, cell: &TableCell, start: usize, grid: &[i64], grid_changed: bool) -> DltResult<Vec<u8>> {
        let head = open_head(self.tree, tc)?;
        let tcpr = elements(tc).into_iter().find(|n| is_w(*n, "tcPr"));
        let mut tcpr_parts = match tcpr {
            Some(node) => tree::parts_of(self.tree, node, props::tcpr_rank),
            None => Vec::new(),
        };
        let span = cell.column_span.max(1) as usize;
        let span_changed = span != grid_span(tc);
        if span_changed && span > 1 {
            let markup = format!("<w:gridSpan w:val=\"{span}\"/>");
            tree::set_part(&mut tcpr_parts, "w:gridSpan", props::tcpr_rank("w:gridSpan").unwrap_or(0), markup.into_bytes());
        }
        let restart = tcpr.and_then(|pr| elements(pr).into_iter().find(|c| is_w(*c, "vMerge"))).is_some_and(|m| w_attr(m, "val") == Some("restart"));
        if cell.row_span > 1 && !restart {
            tree::set_part(&mut tcpr_parts, "w:vMerge", props::tcpr_rank("w:vMerge").unwrap_or(0), b"<w:vMerge w:val=\"restart\"/>".to_vec());
        }
        if grid_changed || span_changed {
            let end = (start + span).min(grid.len());
            let width: i64 = grid[start.min(grid.len())..end].iter().sum();
            let twips = twips_text(width)?;
            let existing = tcpr_parts.iter().position(|p| p.key == "w:tcW");
            match existing {
                Some(i) => {
                    let mut part = tcpr_parts[i].clone();
                    tree::patch_part_attrs(&mut part, &[("w:w", Some(twips.clone())), ("w:type", Some("dxa".into()))])?;
                    tcpr_parts[i] = part;
                }
                None => tree::set_part(&mut tcpr_parts, "w:tcW", 2, format!("<w:tcW w:w=\"{twips}\" w:type=\"dxa\"/>").into_bytes()),
            }
        }
        let mut parts = Vec::new();
        if tcpr.is_some() || !tcpr_parts.is_empty() {
            let tcpr_head = match tcpr {
                Some(node) => open_head(self.tree, node)?,
                None => b"<w:tcPr>".to_vec(),
            };
            let mut bytes = tcpr.map(|node| self.leading_metadata(node)).unwrap_or_default();
            bytes.extend(tree::assemble(&tcpr_head, &tcpr_parts, "w:tcPr"));
            parts.push(Part { key: "w:tcPr".into(), rank: 0, bytes });
        }
        let items: Vec<_> = cell.blocks.iter().map(|b| (b, None)).collect();
        let mut blocks = self.blocks_in_controls(&items)?;
        blocks.extend(self.trailing_strays(tc));
        parts.push(Part { key: "block".into(), rank: u32::MAX, bytes: blocks });
        Ok(tree::assemble(&head, &parts, "w:tc"))
    }

    fn new_table(&self, t: &Table, starts: &[Vec<usize>]) -> DltResult<Vec<u8>> {
        let total: i64 = t.column_widths.iter().sum();
        let mut out = String::from("<w:tbl><w:tblPr>");
        out.push_str(&format!("<w:tblW w:w=\"{}\" w:type=\"dxa\"/>", twips_text(total)?));
        if t.style.stroke.len() == 7 {
            let color = units::color_file(&t.style.stroke)?;
            let size = ((t.style.stroke_width * 8 + 6_350) / 12_700).clamp(2, 96);
            out.push_str("<w:tblBorders>");
            for edge in ["top", "left", "bottom", "right", "insideH", "insideV"] {
                out.push_str(&format!("<w:{edge} w:val=\"single\" w:sz=\"{size}\" w:space=\"0\" w:color=\"{color}\"/>"));
            }
            out.push_str("</w:tblBorders>");
        }
        out.push_str("</w:tblPr>");
        out.push_str(std::str::from_utf8(&grid_markup(b"<w:tblGrid>", &t.column_widths)?).map_err(|e| encode_error(e.to_string()))?);
        // A vertical merge leaves the rows below its top cell in the model without the covered cells; Word's XML has a
        // `w:tc` with `w:vMerge` at each covered grid position (ECMA-376 §17.4.85), the top cell having `w:val="restart"`.
        let cols = t.column_widths.len();
        let spans: Vec<Vec<(usize, usize)>> =
            t.rows.iter().map(|row| row.iter().map(|c| (c.column_span.max(1) as usize, c.row_span.max(1) as usize)).collect()).collect();
        let mut below: Vec<Vec<Option<(usize, usize)>>> = vec![vec![None; cols.max(1)]; t.rows.len()];
        for (r, places) in styles::table_places(&spans, cols).iter().enumerate() {
            for (i, p) in places.iter().enumerate() {
                for row in below.iter_mut().take(p.row_end + 1).skip(r + 1) {
                    row[p.col] = Some((r, i));
                }
            }
        }
        for (r, row) in t.rows.iter().enumerate() {
            out.push_str("<w:tr>");
            let mut cells = row.iter().enumerate();
            let mut col = 0usize;
            while col < cols {
                let (cell, start, vmerge, content) = match below[r][col] {
                    Some((tr, ti)) => (&t.rows[tr][ti], col, Some("<w:vMerge/>"), false),
                    None => match cells.next() {
                        Some((c, cell)) => (cell, starts[r][c], (cell.row_span > 1).then_some("<w:vMerge w:val=\"restart\"/>"), true),
                        None => break,
                    },
                };
                out.push_str("<w:tc><w:tcPr>");
                let span = cell.column_span.max(1) as usize;
                let width: i64 = t.column_widths[start..(start + span).min(cols)].iter().sum();
                out.push_str(&format!("<w:tcW w:w=\"{}\" w:type=\"dxa\"/>", twips_text(width)?));
                if span > 1 {
                    out.push_str(&format!("<w:gridSpan w:val=\"{span}\"/>"));
                }
                if let Some(vmerge) = vmerge {
                    out.push_str(vmerge);
                }
                // The cell's own fill, margins and vertical alignment, in CT_TcPr order (shd, tcMar, vAlign). A covered
                // cell repeats them, as Word's Merge Cells leaves each cell's properties.
                if let Some(fill) = &cell.fill {
                    out.push_str(&format!("<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{}\"/>", units::color_file(fill)?));
                }
                let pad = &cell.padding;
                if !pad.is_empty() {
                    out.push_str("<w:tcMar>");
                    for (side, value) in [("top", pad.top), ("left", pad.left), ("bottom", pad.bottom), ("right", pad.right)] {
                        if let Some(value) = value {
                            out.push_str(&format!("<w:{side} w:w=\"{}\" w:type=\"dxa\"/>", twips_text(value)?));
                        }
                    }
                    out.push_str("</w:tcMar>");
                }
                if let Some(align) = &cell.vertical_align {
                    out.push_str(&format!("<w:vAlign w:val=\"{align}\"/>"));
                }
                out.push_str("</w:tcPr>");
                if content {
                    for block in &cell.blocks {
                        out.push_str(std::str::from_utf8(&self.block(block, None)?).map_err(|e| encode_error(e.to_string()))?);
                    }
                } else {
                    out.push_str("<w:p/>");
                }
                out.push_str("</w:tc>");
                col = start + span;
            }
            out.push_str("</w:tr>");
        }
        out.push_str("</w:tbl>");
        Ok(out.into_bytes())
    }

    fn sect_bytes(&self, orig: Option<Node<'a, 'a>>, setup: &PageSetup) -> DltResult<Vec<u8>> {
        self.sect_bytes_with(orig, setup, true)
    }

    /// `sect_bytes`; `references: false` leaves out the header and footer references of `orig`.
    fn sect_bytes_with(&self, orig: Option<Node<'a, 'a>>, setup: &PageSetup, references: bool) -> DltResult<Vec<u8>> {
        let (w, h) = (twips_text(setup.size.width)?, twips_text(setup.size.height)?);
        let landscape = setup.size.width > setup.size.height;
        let margins = [
            ("w:top", twips_text(setup.margin_top)?),
            ("w:right", twips_text(setup.margin_right)?),
            ("w:bottom", twips_text(setup.margin_bottom)?),
            ("w:left", twips_text(setup.margin_left)?),
        ];
        match orig {
            Some(node) => {
                let mut parts = tree::parts_of(self.tree, node, props::sect_rank);
                if !references {
                    tree::remove_part(&mut parts, "w:headerReference");
                    tree::remove_part(&mut parts, "w:footerReference");
                }
                match parts.iter().position(|p| p.key == "w:pgSz") {
                    Some(i) => {
                        let mut part = parts[i].clone();
                        tree::patch_part_attrs(
                            &mut part,
                            &[
                                ("w:w", Some(w.clone())),
                                ("w:h", Some(h.clone())),
                                ("w:orient", if landscape { Some("landscape".into()) } else { None }),
                            ],
                        )?;
                        parts[i] = part;
                    }
                    None => tree::set_part(&mut parts, "w:pgSz", props::sect_rank("w:pgSz").unwrap_or(0), format!("<w:pgSz w:w=\"{w}\" w:h=\"{h}\"/>").into_bytes()),
                }
                match parts.iter().position(|p| p.key == "w:pgMar") {
                    Some(i) => {
                        let mut part = parts[i].clone();
                        // A negative top or bottom (the margin kept under a taller header or footer, `parse::setup_from`) stays negative.
                        let pg_mar = elements(node).into_iter().find(|n| is_w(*n, "pgMar"));
                        let negative = |name: &str| pg_mar.and_then(|n| w_attr(n, name)).and_then(units::parse_int).is_some_and(|v| v < 0);
                        let edits: Vec<(&str, Option<String>)> = margins
                            .iter()
                            .map(|(n, v)| (*n, Some(if matches!(*n, "w:top" | "w:bottom") && negative(&n[2..]) && v != "0" { format!("-{v}") } else { v.clone() })))
                            .collect();
                        tree::patch_part_attrs(&mut part, &edits)?;
                        parts[i] = part;
                    }
                    None => {
                        let markup = format!(
                            "<w:pgMar w:top=\"{}\" w:right=\"{}\" w:bottom=\"{}\" w:left=\"{}\" w:header=\"708\" w:footer=\"708\" w:gutter=\"0\"/>",
                            margins[0].1, margins[1].1, margins[2].1, margins[3].1
                        );
                        tree::set_part(&mut parts, "w:pgMar", props::sect_rank("w:pgMar").unwrap_or(0), markup.into_bytes());
                    }
                }
                // Columns and the section start are rewritten only when the model's differ from the file's.
                let (before_columns, before_break) = file_columns_and_start(node);
                if before_columns != setup.columns {
                    match cols_markup(&setup.columns)? {
                        Some(markup) => tree::set_part(&mut parts, "w:cols", props::sect_rank("w:cols").unwrap_or(0), markup.into_bytes()),
                        None => tree::remove_part(&mut parts, "w:cols"),
                    }
                }
                if before_break != setup.section_break {
                    match type_markup(setup.section_break) {
                        Some(markup) => tree::set_part(&mut parts, "w:type", props::sect_rank("w:type").unwrap_or(0), markup.into_bytes()),
                        None => tree::remove_part(&mut parts, "w:type"),
                    }
                }
                Ok(tree::assemble(&open_head(self.tree, node)?, &parts, "w:sectPr"))
            }
            None => {
                let orient = if landscape { " w:orient=\"landscape\"" } else { "" };
                Ok(format!(
                    "<w:sectPr>{}<w:pgSz w:w=\"{w}\" w:h=\"{h}\"{orient}/><w:pgMar w:top=\"{}\" w:right=\"{}\" w:bottom=\"{}\" w:left=\"{}\" w:header=\"708\" w:footer=\"708\" w:gutter=\"0\"/>{}</w:sectPr>",
                    type_markup(setup.section_break).unwrap_or_default(),
                    margins[0].1, margins[1].1, margins[2].1, margins[3].1,
                    cols_markup(&setup.columns)?.unwrap_or_default()
                )
                .into_bytes())
            }
        }
    }

    /// An existing picture whose extent or image changed. Only `wp:extent`, `a:ext`, and, for a picture that has
    /// new bytes, the `r:embed` of `a:blip` change; the rest of the picture stays as it is.
    fn patched_picture(&self, path: &[usize], node: &ModelNode) -> DltResult<Vec<u8>> {
        let para = self.orig(path)?;
        let span = self.tree.span(para);
        let (cx, cy) = (node.bounds.width.to_string(), node.bounds.height.to_string());
        let new_embed = self.media.get(&node.id).map(|picture| picture.rel_id.as_str());
        let mut splices = Vec::new();
        let mut blip_found = false;
        for descendant in para.descendants() {
            if is_ns(descendant, NS_A, "blip") {
                blip_found = true;
                let Some(rel_id) = new_embed else { continue };
                let prefix = descendant
                    .lookup_prefix(NS_R)
                    .ok_or_else(|| encode_error("the picture's blip has no prefix for the relationship namespace"))?;
                let start = self.tree.start_tag(&self.tree.span(descendant))?;
                let mut tag = StartTag::parse(self.tree.raw(&start))?;
                tag.set(&format!("{prefix}:embed"), rel_id)?;
                splices.push(Splice { range: start, replacement: tag.render().into_bytes() });
                continue;
            }
            let is_extent = is_ns(descendant, NS_WP, "extent");
            let is_xfrm_ext = is_ns(descendant, NS_A, "ext") && descendant.parent().map(|p| is_ns(p, NS_A, "xfrm")).unwrap_or(false);
            if !(is_extent || is_xfrm_ext) {
                continue;
            }
            let start = self.tree.start_tag(&self.tree.span(descendant))?;
            let mut tag = StartTag::parse(self.tree.raw(&start))?;
            tag.set("cx", &cx)?;
            tag.set("cy", &cy)?;
            splices.push(Splice { range: start, replacement: tag.render().into_bytes() });
        }
        if new_embed.is_some() && !blip_found {
            return Err(encode_error(format!("picture {} has no blip to point at its new image", node.id)));
        }
        if splices.is_empty() {
            return Err(encode_error("picture has no extent element"));
        }
        tree::apply_local(self.tree.bytes, &span, splices)
    }

    fn new_picture(&self, node: &ModelNode) -> DltResult<Vec<u8>> {
        let picture = self.media.get(&node.id).ok_or_else(|| encode_error(format!("no media planned for picture {}", node.id)))?;
        let (cx, cy) = (node.bounds.width, node.bounds.height);
        let jc = if node.style.align != "left" && !node.style.align.is_empty() {
            format!("<w:pPr><w:jc w:val=\"{}\"/></w:pPr>", props::align_value(&node.style.align))
        } else {
            String::new()
        };
        let name = picture.part.rsplit('/').next().unwrap_or("picture");
        // The alt text goes to wp:docPr descr. An empty text adds nothing, so pictures without alt text keep their bytes.
        let descr = if node.text.is_empty() { String::new() } else { format!(" descr=\"{}\"", bx::escape_attr(&node.text)?) };
        Ok(format!(
            "<w:p>{jc}<w:r><w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\"><wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:effectExtent l=\"0\" t=\"0\" r=\"0\" b=\"0\"/><wp:docPr id=\"{id}\" name=\"Picture {id}\"{descr}/><wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect=\"1\"/></wp:cNvGraphicFramePr><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic><pic:nvPicPr><pic:cNvPr id=\"{id}\" name=\"{name}\"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed=\"{rid}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>",
            id = picture.docpr_id,
            rid = picture.rel_id,
            descr = descr,
        )
        .into_bytes())
    }
}

/// A run's native record (copy for the writer).
struct RunRec {
    origin: Option<usize>,
    atom: bool,
    direct: BTreeSet<String>,
    lead: Vec<usize>,
    revision: Option<Revision>,
    link: Option<usize>,
    /// The element `origin` indexes when it is not the paragraph's own: a copy (395).
    from: Option<Vec<usize>>,
}

/// Whether the field that begins at run `begin` of a `w:ins`'s runs has text in its result there (413).
fn result_has_text(runs: &[(Node<'_, '_>, Option<parse::InsertedDeletion>)], begin: usize) -> bool {
    let mut depth = 0usize;
    let mut result = false;
    for (node, _) in &runs[begin..] {
        match parse::is_field_run(*node).then(|| parse::fld_char_kind(*node)).flatten() {
            Some(parse::FldChar::Begin) => depth += 1,
            Some(parse::FldChar::Separate) if depth == 1 => result = true,
            Some(parse::FldChar::End) => {
                depth -= 1;
                if depth == 0 {
                    return false;
                }
            }
            _ if result && depth == 1 && node.descendants().any(|n| is_w(n, "t") && !n.text().unwrap_or_default().is_empty()) => return true,
            _ => {}
        }
    }
    false
}

/// The begin and separator runs of a field Word writes when it deletes a link or a simple field (414b): no properties.
const FIELD_BEGIN: &str = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r>"#;
const FIELD_SEPARATE: &str = r#"<w:r><w:fldChar w:fldCharType="separate"/></w:r>"#;

/// The deleted code run of such a field: `code` as `w:delInstrText`, its spaces kept.
fn field_code(code: &str, tag: &str) -> DltResult<Vec<u8>> {
    Ok(format!("<w:r><{tag} xml:space=\"preserve\">{}</{tag}></w:r>", bx::escape_text(code)?).into_bytes())
}

/// A deleted object's run (record 414): its own text as `w:delText` and field code as `w:delInstrText`, as Word writes inside
/// `w:del`. A run with a text box is refused (what Word writes for its paragraphs is not measured).
fn deleted_run_markup(bytes: Vec<u8>) -> DltResult<Vec<u8>> {
    let xml = String::from_utf8(bytes).map_err(|_| encode_error("a deleted atom is not UTF-8"))?;
    if xml.contains("txbxContent") {
        return Err(DltError::invalid("a picture with a text box cannot be deleted as a tracked change"));
    }
    let renamed = xml
        .replace("<w:t>", "<w:delText>")
        .replace("<w:t ", "<w:delText ")
        .replace("<w:t/>", "<w:delText/>")
        .replace("</w:t>", "</w:delText>")
        .replace("<w:instrText>", "<w:delInstrText>")
        .replace("<w:instrText ", "<w:delInstrText ")
        .replace("</w:instrText>", "</w:delInstrText>");
    Ok(renamed.into_bytes())
}

type Deletion = (String, Option<String>);

/// One piece of a paragraph's content as the writer emits it, before deletions are grouped.
enum Piece {
    /// Written as it is.
    Plain(Vec<u8>),
    Inserted(Vec<u8>),
    KeptDeletion(Vec<u8>),
    /// A deleted run (its markup without the `w:del`), with the date of its deletion.
    Deleted { date: String, bytes: Vec<u8> },
    /// A marker or a comment reference run that is not changed. It joins a deletion that it lies inside.
    Joinable(Vec<u8>),
    /// A run of another author's insertion (or of an insertion parsed from the file): written inside a `w:ins` that keeps
    /// the insertion's author, date and id. `origin` is the child index of that `w:ins` in the paragraph. `deleted` is the date
    /// and `w:id` of a deletion of the run, which is written inside the same `w:ins` (184, R5).
    Within { origin: usize, source: model::Source, deleted: Option<Deletion>, bytes: Vec<u8> },
    /// A run of the `w:hyperlink` at child `origin` (353), its tracked insertion written around it. `kept` is its run index, text
    /// and style when it has no tracked change: a span of runs equal to the file's link is written as the link's own bytes.
    /// `deleted` is the date of its tracked deletion, `inserted` the date of this engine's tracked insertion of it; `link_groups`
    /// writes them (414b, 413). `within` is the insertion of another author the run is in, and the run's deletion inside it, as
    /// `Within` has them (424).
    Linked {
        origin: usize,
        from: Option<Vec<usize>>,
        head: Vec<u8>,
        kept: Option<Box<LinkRun>>,
        deleted: Option<String>,
        inserted: Option<String>,
        within: Option<(model::Source, Option<Deletion>)>,
        bytes: Vec<u8>,
    },
}

impl Piece {
    fn bytes(&self) -> &[u8] {
        match self {
            Piece::Plain(bytes) | Piece::Inserted(bytes) | Piece::KeptDeletion(bytes) | Piece::Joinable(bytes)
            | Piece::Deleted { bytes, .. } | Piece::Within { bytes, .. } | Piece::Linked { bytes, .. } => bytes,
        }
    }
}

/// The model row an original row is written against ([`Writer::row`]).
struct RowWrite<'m> {
    index: usize,
    cells: &'m [TableCell],
    starts: &'m [usize],
    owner: &'m [Vec<Option<(usize, usize)>>],
    grid: &'m [i64],
    grid_changed: bool,
}

/// Grid widths (EMU) of an original table, from its `w:tblGrid`, or the grid the reader derives for a table without one.
fn grid_of(table: Node<'_, '_>) -> DltResult<Vec<i64>> {
    let grid = elements(table).into_iter().find(|n| is_w(*n, "tblGrid"));
    let Some(grid) = grid else {
        let twips = parse::derived_grid(table).unwrap_or_default();
        return twips.into_iter().map(units::twips_to_emu).collect();
    };
    let mut out = Vec::new();
    for col in elements(grid).into_iter().filter(|n| !is_w(*n, "tblGridChange")) {
        let twips = w_attr(col, "w").and_then(units::parse_int).unwrap_or(0);
        out.push(units::twips_to_emu(twips)?);
    }
    Ok(out)
}

/// Rebuilds a `w:tblGrid` from column widths (EMU values on the twip grid).
fn grid_markup(head: &[u8], widths: &[i64]) -> DltResult<Vec<u8>> {
    let mut parts = Vec::with_capacity(widths.len());
    for width in widths {
        parts.push(Part { key: "w:gridCol".into(), rank: u32::MAX, bytes: format!("<w:gridCol w:w=\"{}\"/>", twips_text(*width)?).into_bytes() });
    }
    Ok(tree::assemble(head, &parts, "w:tblGrid"))
}

#[cfg(test)]
pub(crate) mod tracked_writer_tests {
    use super::*;
    use crate::ops::apply_operations;
    use crate::styles::Overrides;
    use designllm_contracts::{AssetRef, Operation, ParagraphFormat, ParagraphList, TextListKind, TextRange};

    const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;

    struct NoAssets;

    impl AssetStore for NoAssets {
        fn put(&self, _: &[u8], _: &str) -> DltResult<AssetRef> {
            Err(DltError::unsupported("no assets"))
        }
        fn read(&self, _: &AssetRef) -> DltResult<Vec<u8>> {
            Err(DltError::unsupported("no assets"))
        }
        fn lookup(&self, _: &str) -> DltResult<AssetRef> {
            Err(DltError::unsupported("no assets"))
        }
    }

    /// The blank package with `body` as its document body.
    fn package_with(body: &str) -> Vec<u8> {
        let mut package = Package::open(&crate::template::blank_package(None, "Test").unwrap()).unwrap();
        let xml = format!(r#"<w:document {NS}><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr></w:body></w:document>"#);
        package.set_part(MAIN_DOCUMENT_PART, xml.into_bytes()).unwrap();
        package.encode().unwrap()
    }

    /// The model of a package, read the way the engine reads it.
    pub(crate) fn state_of(bytes: &[u8]) -> (State, StyleTable) {
        let package = Package::open(bytes).unwrap();
        let styles = StyleTable::parse(package.part(STYLES_PART).ok()).unwrap();
        let document = package.part(MAIN_DOCUMENT_PART).unwrap().to_vec();
        let read = |name: &str| package.part(name).ok().map(|b| b.to_vec());
        let parsed = parse::parse_document(&document, &styles, &BTreeMap::new(), &read).unwrap();
        let state = State {
            document: parsed.document,
            records: parsed.records,
            overrides: Overrides::default(),
            figure_links: Vec::new(),
            track_revisions: false,
        };
        (state, styles)
    }

    fn document_xml(bytes: &[u8]) -> Vec<u8> {
        Package::open(bytes).unwrap().part(MAIN_DOCUMENT_PART).unwrap().to_vec()
    }

    /// The run text of each body paragraph, as a reader of the saved file sees it.
    pub(crate) fn paragraph_texts(state: &State) -> Vec<String> {
        state
            .document
            .sections[0]
            .blocks
            .iter()
            .map(|block| match block {
                FlowBlock::Paragraph(p) => p.runs.iter().map(|r| r.text.as_str()).collect::<String>(),
                _ => String::new(),
            })
            .collect()
    }

    #[test]
    fn a_form_feed_is_written_as_a_page_break_run() {
        assert_eq!(
            text_markup("a\u{000C}b").expect("markup"),
            "<w:t xml:space=\"preserve\">a</w:t><w:br w:type=\"page\"/><w:t xml:space=\"preserve\">b</w:t>"
        );
    }

    #[test]
    fn a_tracked_edit_is_written_as_a_deletion_an_insertion_and_a_tracked_paragraph() {
        let original = package_with(r#"<w:p><w:r><w:t>Hello world</w:t></w:r></w:p>"#);
        let (mut state, styles) = state_of(&original);
        state.track_revisions = true;
        let (paragraph_id, section_id) = match &state.document.sections[0].blocks[0] {
            FlowBlock::Paragraph(p) => (p.id.clone(), state.document.sections[0].id.clone()),
            _ => panic!("paragraph expected"),
        };
        let fresh = FlowBlock::Paragraph(Paragraph {
            id: "fresh".into(),
            runs: vec![TextRun::new("fresh-run".to_string(), "Added".to_string())],
            style_ref: None,
            format: ParagraphFormat::default(),
        });
        let ops = [
            Operation::ReplaceText { range: TextRange { paragraph_id, start: 6, end: 11 }, text: "there".into() },
            Operation::InsertFlowBlock { section_id, index: 1, block: fresh },
        ];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        let encoded = encode_package(&original, &state, &styles, &NoAssets).unwrap();

        let xml = document_xml(&encoded);
        let tree = Tree::parse(&xml).unwrap();
        let nodes: Vec<Node<'_, '_>> = tree.root().descendants().collect();
        let deletions: Vec<Node<'_, '_>> = nodes.iter().copied().filter(|n| is_w(*n, "del")).collect();
        let insertions: Vec<Node<'_, '_>> = nodes.iter().copied().filter(|n| is_w(*n, "ins")).collect();
        // One deletion (the removed text), two run insertions, and the paragraph mark of the new paragraph.
        assert_eq!(deletions.len(), 1);
        assert_eq!(insertions.len(), 3);
        let removed: String = deletions[0].descendants().filter(|n| is_w(*n, "delText")).filter_map(|n| n.text()).collect();
        assert_eq!(removed, "world");
        let marks: Vec<Node<'_, '_>> = insertions.iter().copied().filter(|n| n.parent().is_some_and(|p| is_w(p, "rPr"))).collect();
        assert_eq!(marks.len(), 1, "one paragraph mark is a tracked insertion");
        // rev/track/insert_para_after_P004: the mark that is inserted is the one of the paragraph before the new text.
        let owner = marks[0].ancestors().find(|n| is_w(*n, "p")).expect("the mark is in a paragraph");
        let owner_text: String = owner.descendants().filter(|n| is_w(*n, "t")).filter_map(|n| n.text()).collect();
        assert_eq!(owner_text, "Hello there");
        let mut ids = Vec::new();
        for node in deletions.iter().chain(insertions.iter()) {
            assert_eq!(w_attr(*node, "author"), Some(model::REVISION_AUTHOR));
            let date = w_attr(*node, "date").unwrap();
            assert!(date.len() == 20 && date.ends_with('Z') && date.as_bytes()[10] == b'T', "{date}");
            ids.push(w_attr(*node, "id").unwrap().to_string());
        }
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 4, "every tracked change has its own w:id");
        // The saved file reads back to the accepted text (the importer keeps tracked runs as protected atoms).
        let (reread, _) = state_of(&encoded);
        assert_eq!(paragraph_texts(&reread), ["Hello there", "Added"]);
    }

    /// The blank package with `body` as its document body, and a comments part with the `w:comment` entries `comments`.
    fn package_with_comments(body: &str, comments: &str) -> Vec<u8> {
        let mut package = Package::open(&crate::template::blank_package(None, "Test").unwrap()).unwrap();
        let xml = format!(r#"<w:document {NS}><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr></w:body></w:document>"#);
        package.set_part(MAIN_DOCUMENT_PART, xml.into_bytes()).unwrap();
        let rels = String::from_utf8(package.part(DOCUMENT_RELS_PART).unwrap().to_vec()).unwrap();
        let relation = format!(r#"<Relationship Id="rIdComments" Type="{REL_COMMENTS}" Target="comments.xml"/>"#);
        package.set_part(DOCUMENT_RELS_PART, rels.replace("</Relationships>", &format!("{relation}</Relationships>")).into_bytes()).unwrap();
        package.set_part("word/comments.xml", format!(r#"<w:comments {NS}>{comments}</w:comments>"#).into_bytes()).unwrap();
        package.encode().unwrap()
    }

    /// Removes the body paragraph at `index`, as the engine's `RemoveNode` does.
    fn remove_paragraph(state: &mut State, styles: &StyleTable, index: usize) {
        let node_id = match &state.document.sections[0].blocks[index] {
            FlowBlock::Paragraph(p) => p.id.clone(),
            _ => panic!("paragraph expected"),
        };
        apply_operations(state, &[Operation::RemoveNode { node_id }], styles, &NoAssets).unwrap();
    }

    #[test]
    fn a_paragraph_with_a_bookmark_is_removed_with_the_bookmark() {
        let original = package_with(r#"<w:p><w:r><w:t>Keep</w:t></w:r></w:p><w:p><w:bookmarkStart w:id="1" w:name="mark"/><w:r><w:t>Gone</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>"#);
        let (mut state, styles) = state_of(&original);
        remove_paragraph(&mut state, &styles, 1);
        let encoded = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let xml = String::from_utf8(document_xml(&encoded)).unwrap();
        assert!(!xml.contains("bookmark"), "{xml}");
        let (reread, _) = state_of(&encoded);
        assert_eq!(paragraph_texts(&reread), ["Keep"]);
    }

    #[test]
    fn a_paragraph_with_a_comment_takes_the_comment_entry_with_it() {
        let original = package_with_comments(
            r#"<w:p><w:commentRangeStart w:id="2"/><w:r><w:t>Keep</w:t></w:r><w:commentRangeEnd w:id="2"/><w:r><w:commentReference w:id="2"/></w:r></w:p><w:p><w:commentRangeStart w:id="1"/><w:r><w:t>Gone</w:t></w:r><w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/></w:r></w:p>"#,
            r#"<w:comment w:id="1" w:author="A"><w:p><w:r><w:t>gone note</w:t></w:r></w:p></w:comment><w:comment w:id="2" w:author="A"><w:p><w:r><w:t>kept note</w:t></w:r></w:p></w:comment>"#,
        );
        let (mut state, styles) = state_of(&original);
        remove_paragraph(&mut state, &styles, 1);
        let encoded = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let package = Package::open(&encoded).unwrap();
        let comments = String::from_utf8(package.part("word/comments.xml").unwrap().to_vec()).unwrap();
        assert!(!comments.contains("gone note"), "{comments}");
        assert!(comments.contains("kept note"), "the comment of the kept paragraph stays: {comments}");
        let xml = String::from_utf8(document_xml(&encoded)).unwrap();
        assert!(!xml.contains(r#"w:id="1""#), "{xml}");
        let (reread, _) = state_of(&encoded);
        assert_eq!(paragraph_texts(&reread), ["Keep"]);
    }

    #[test]
    fn removed_comments_leave_the_side_parts_and_a_reply_moves_to_the_comment_before_its_parent() {
        // cmt/notrack/reply_then_delete_parent: the parent (`w:id` 4) is removed and its reply (5) stays. Word links the reply to
        // the comment before the parent, `AAAA0001`, in commentsExtended (one measured sample). The entries of the removed
        // comment leave both parts (cmt/notrack/delete_comment), and no commentsExtensible part is created.
        const W14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
        const W15: &str = "http://schemas.microsoft.com/office/word/2012/wordml";
        const W16CID: &str = "http://schemas.microsoft.com/office/word/2016/wordml/cid";
        let comments = format!(
            r#"<w:comments {NS} xmlns:w14="{W14}"><w:comment w:id="2" w:author="A"><w:p w14:paraId="AAAA0001"><w:r><w:t>first</w:t></w:r></w:p></w:comment><w:comment w:id="4" w:author="A"><w:p w14:paraId="AAAA0002"><w:r><w:t>parent</w:t></w:r></w:p></w:comment><w:comment w:id="5" w:author="B"><w:p w14:paraId="AAAA0003"><w:r><w:t>reply</w:t></w:r></w:p></w:comment></w:comments>"#
        );
        let extended = format!(
            r#"<w15:commentsEx xmlns:w15="{W15}"><w15:commentEx w15:paraId="AAAA0001" w15:done="0"/><w15:commentEx w15:paraId="AAAA0002" w15:done="0"/><w15:commentEx w15:paraId="AAAA0003" w15:paraIdParent="AAAA0002" w15:done="0"/></w15:commentsEx>"#
        );
        let ids = format!(
            r#"<w16cid:commentsIds xmlns:w16cid="{W16CID}"><w16cid:commentId w16cid:paraId="AAAA0001" w16cid:durableId="1A"/><w16cid:commentId w16cid:paraId="AAAA0002" w16cid:durableId="1B"/><w16cid:commentId w16cid:paraId="AAAA0003" w16cid:durableId="1C"/></w16cid:commentsIds>"#
        );
        let mut package = Package::new();
        package.set_part("word/comments.xml", comments.clone().into_bytes()).unwrap();
        package.set_part("word/commentsExtended.xml", extended.into_bytes()).unwrap();
        package.set_part("word/commentsIds.xml", ids.into_bytes()).unwrap();
        let rels = vec![
            Relationship { id: "rIdE".into(), rel_type: REL_COMMENTS_EXTENDED.into(), target: "commentsExtended.xml".into(), external: false },
            Relationship { id: "rIdI".into(), rel_type: REL_COMMENTS_IDS.into(), target: "commentsIds.xml".into(), external: false },
        ];
        let removed: BTreeSet<String> = ["4".to_string()].into_iter().collect();
        sync_comment_side_parts(&mut package, &rels, "word/document.xml", comments.as_bytes(), &removed).unwrap();
        let extended = String::from_utf8(package.part("word/commentsExtended.xml").unwrap().to_vec()).unwrap();
        let ids = String::from_utf8(package.part("word/commentsIds.xml").unwrap().to_vec()).unwrap();
        assert!(!extended.contains("AAAA0002"), "{extended}");
        assert!(!ids.contains("AAAA0002"), "{ids}");
        assert!(extended.contains(r#"w15:paraIdParent="AAAA0001""#), "the reply is linked to the comment before its parent: {extended}");
        assert_eq!(extended.matches("commentEx ").count(), 2, "{extended}");
        assert_eq!(ids.matches("commentId ").count(), 2, "{ids}");
        assert!(!package.has_part("word/commentsExtensible.xml"));
    }

    #[test]
    fn a_tracked_removal_is_written_as_a_deletion_and_keeps_its_markers() {
        let original = package_with(r#"<w:p><w:r><w:t>Keep</w:t></w:r></w:p><w:p><w:bookmarkStart w:id="1" w:name="mark"/><w:r><w:t>Gone</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>"#);
        let (mut state, styles) = state_of(&original);
        state.track_revisions = true;
        remove_paragraph(&mut state, &styles, 1);
        let encoded = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let xml = document_xml(&encoded);
        let tree = Tree::parse(&xml).unwrap();
        let nodes: Vec<Node<'_, '_>> = tree.root().descendants().collect();
        let deletions: Vec<Node<'_, '_>> = nodes.iter().copied().filter(|n| is_w(*n, "del")).collect();
        // One deletion holds the removed text, and one is the deleted paragraph mark.
        assert_eq!(deletions.len(), 2);
        let text_deletion = deletions.iter().find(|n| n.descendants().any(|d| is_w(d, "delText"))).expect("a text deletion");
        let removed: String = text_deletion.descendants().filter(|n| is_w(*n, "delText")).filter_map(|n| n.text()).collect();
        assert_eq!(removed, "Gone");
        let marks = deletions.iter().filter(|n| n.parent().is_some_and(|p| is_w(p, "rPr"))).count();
        assert_eq!(marks, 1, "the paragraph mark is a tracked deletion");
        assert!(nodes.iter().any(|n| is_w(*n, "bookmarkStart")), "the bookmark stays with its deleted paragraph");
        let (reread, _) = state_of(&encoded);
        assert_eq!(paragraph_texts(&reread), ["Keep", ""]);
    }

    #[test]
    fn a_tracked_removal_of_an_empty_marked_paragraph_writes_its_mark() {
        let original = package_with(r#"<w:p><w:r><w:t>Keep</w:t></w:r></w:p><w:p><w:bookmarkStart w:id="1" w:name="mark"/><w:bookmarkEnd w:id="1"/></w:p>"#);
        let (mut state, styles) = state_of(&original);
        state.track_revisions = true;
        remove_paragraph(&mut state, &styles, 1);
        let encoded = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let xml = document_xml(&encoded);
        let tree = Tree::parse(&xml).unwrap();
        let marks = tree.root().descendants().filter(|n| is_w(*n, "del") && n.parent().is_some_and(|p| is_w(p, "rPr"))).count();
        assert_eq!(marks, 1, "the empty paragraph's mark is a tracked deletion");
    }

    #[test]
    fn a_paragraph_with_a_whole_field_is_removed() {
        let original = package_with(
            r#"<w:p><w:r><w:t>Keep</w:t></w:r></w:p><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> SEQ Figure </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:t> first</w:t></w:r></w:p>"#,
        );
        let (mut state, styles) = state_of(&original);
        remove_paragraph(&mut state, &styles, 1);
        let encoded = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let (reread, _) = state_of(&encoded);
        assert_eq!(paragraph_texts(&reread), ["Keep"]);
    }

    #[test]
    fn a_removal_that_leaves_a_bookmark_open_is_refused() {
        let original = package_with(
            r#"<w:p><w:bookmarkStart w:id="1" w:name="mark"/><w:r><w:t>Start</w:t></w:r></w:p><w:p><w:r><w:t>End</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>"#,
        );
        let (mut state, styles) = state_of(&original);
        remove_paragraph(&mut state, &styles, 0);
        let error = encode_package(&original, &state, &styles, &NoAssets).unwrap_err();
        assert!(error.message.contains("bookmark range"), "{}", error.message);
        assert_eq!(error.diagnostics.len(), 1);
    }

    #[test]
    fn a_removal_that_leaves_a_field_open_is_refused() {
        let original = package_with(
            r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>1</w:t></w:r></w:p><w:p><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:t>Tail</w:t></w:r></w:p>"#,
        );
        let (mut state, styles) = state_of(&original);
        remove_paragraph(&mut state, &styles, 0);
        let error = encode_package(&original, &state, &styles, &NoAssets).unwrap_err();
        assert!(error.message.contains("field"), "{}", error.message);
    }

    #[test]
    fn the_untracked_edit_reads_back_as_the_model() {
        let original = package_with(r#"<w:p><w:r><w:t>Document title</w:t></w:r></w:p>"#);
        let (mut state, styles) = state_of(&original);
        let paragraph_id = match &state.document.sections[0].blocks[0] {
            FlowBlock::Paragraph(p) => p.id.clone(),
            _ => panic!("paragraph expected"),
        };
        let ops = [Operation::ReplaceText { range: TextRange { paragraph_id, start: 0, end: 8 }, text: "Final".into() }];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        let encoded = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let (reread, _) = state_of(&encoded);
        let text: String = match &state.document.sections[0].blocks[0] {
            FlowBlock::Paragraph(p) => p.runs.iter().map(|r| r.text.as_str()).collect(),
            _ => String::new(),
        };
        assert_eq!(text, "Final title");
        let canon = |d: &FlowDocument| model::flatten(d).into_iter().map(|f| f.canon).collect::<Vec<_>>();
        assert_eq!(canon(&state.document), canon(&reread.document));
    }

    #[test]
    fn an_edit_without_tracking_writes_no_revision_marks() {
        let original = package_with(r#"<w:p><w:r><w:t>Hello world</w:t></w:r></w:p>"#);
        let (mut state, styles) = state_of(&original);
        let paragraph_id = match &state.document.sections[0].blocks[0] {
            FlowBlock::Paragraph(p) => p.id.clone(),
            _ => panic!("paragraph expected"),
        };
        let ops = [Operation::ReplaceText { range: TextRange { paragraph_id, start: 6, end: 11 }, text: "there".into() }];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        let encoded = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let xml = String::from_utf8(document_xml(&encoded)).unwrap();
        assert!(!xml.contains("<w:ins") && !xml.contains("<w:del"), "{xml}");
        assert!(xml.contains("there"));
    }

    /// Numbering of one multi-level list, as Word writes it: level 0 is `%1.` and level 1 is `%2)`, so the two levels
    /// draw different labels.
    const LIST_NUMBERING: &str = r#"<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl><w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%2)"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#;

    /// The blank package with `body` and the numbering part of list 1.
    fn package_with_list(body: &str) -> Vec<u8> {
        let mut package = Package::open(&package_with(body)).unwrap();
        package.set_part("word/numbering.xml", LIST_NUMBERING.as_bytes().to_vec()).unwrap();
        package.encode().unwrap()
    }

    /// A body paragraph of list 1 at `level`.
    fn list_paragraph(level: u8, text: &str) -> String {
        format!(r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#)
    }

    fn body_paragraph(state: &State, index: usize) -> Paragraph {
        match &state.document.sections[0].blocks[index] {
            FlowBlock::Paragraph(p) => p.clone(),
            _ => panic!("paragraph expected"),
        }
    }

    /// The list of each body paragraph (`None` for a paragraph without one).
    fn body_lists(state: &State) -> Vec<Option<ParagraphList>> {
        state.document.sections[0]
            .blocks
            .iter()
            .map(|block| match block {
                FlowBlock::Paragraph(p) => p.format.list.clone(),
                _ => None,
            })
            .collect()
    }

    /// Gives `paragraph` the list `list`, as an edit request does.
    fn set_list(state: &mut State, styles: &StyleTable, paragraph: &Paragraph, list: ParagraphList) {
        let format = ParagraphFormat { list: Some(list), ..paragraph.format.clone() };
        let ops = [Operation::SetParagraphFormat { paragraph_id: paragraph.id.clone(), format }];
        apply_operations(state, &ops, styles, &NoAssets).unwrap();
    }

    #[test]
    fn a_list_level_change_is_written_and_reads_back() {
        let original = package_with_list(&format!("{}{}", list_paragraph(0, "First"), list_paragraph(1, "Second")));
        let (mut state, styles) = state_of(&original);
        let second = body_paragraph(&state, 1);
        let list = second.format.list.clone().expect("a list paragraph");
        set_list(&mut state, &styles, &second, ParagraphList { level: 0, ..list });
        let encoded = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let (reread, _) = state_of(&encoded);
        let levels: Vec<Option<u8>> = body_lists(&reread).iter().map(|list| list.as_ref().map(|l| l.level)).collect();
        assert_eq!(levels, [Some(0), Some(0)]);
    }

    /// `verify` compares the canonical form of the model with the form the saved file reads back as. A level change keeps
    /// the marker of the old level, which the file does not give the new level, so the form must not carry the marker.
    #[test]
    fn a_level_change_reads_back_as_the_model() {
        let original = package_with_list(&format!("{}{}", list_paragraph(0, "First"), list_paragraph(1, "Second")));
        let (mut state, styles) = state_of(&original);
        let second = body_paragraph(&state, 1);
        let list = second.format.list.clone().expect("a list paragraph");
        set_list(&mut state, &styles, &second, ParagraphList { level: 0, ..list });
        let encoded = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let (reread, _) = state_of(&encoded);
        let canon = |d: &FlowDocument| model::flatten(d).into_iter().map(|f| f.canon).collect::<Vec<_>>();
        assert_eq!(canon(&state.document), canon(&reread.document));
    }

    #[test]
    fn a_list_kind_change_is_written_and_reads_back() {
        let original = package_with_list(&format!("{}{}", list_paragraph(0, "First"), list_paragraph(1, "Second")));
        let (mut state, styles) = state_of(&original);
        let first = body_paragraph(&state, 0);
        set_list(&mut state, &styles, &first, ParagraphList { kind: TextListKind::Bullet, level: 0, marker: None });
        let encoded = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let (reread, _) = state_of(&encoded);
        let kinds: Vec<Option<TextListKind>> = body_lists(&reread).iter().map(|list| list.as_ref().map(|l| l.kind)).collect();
        assert_eq!(kinds, [Some(TextListKind::Bullet), Some(TextListKind::Numbered)]);
    }

    #[test]
    fn a_list_kind_change_in_a_table_cell_is_written_and_reads_back() {
        let table = format!(
            r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc><w:tcPr/>{}</w:tc></w:tr></w:tbl>"#,
            list_paragraph(0, "Cell")
        );
        let original = package_with_list(&table);
        let (mut state, styles) = state_of(&original);
        let cell = match &state.document.sections[0].blocks[0] {
            FlowBlock::Table(t) => match &t.rows[0][0].blocks[0] {
                FlowBlock::Paragraph(p) => p.clone(),
                _ => panic!("a paragraph expected in the cell"),
            },
            _ => panic!("a table expected"),
        };
        set_list(&mut state, &styles, &cell, ParagraphList { kind: TextListKind::Bullet, level: 0, marker: None });
        let encoded = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let (reread, _) = state_of(&encoded);
        let kind = match &reread.document.sections[0].blocks[0] {
            FlowBlock::Table(t) => match &t.rows[0][0].blocks[0] {
                FlowBlock::Paragraph(p) => p.format.list.as_ref().map(|l| l.kind),
                _ => None,
            },
            _ => None,
        };
        assert_eq!(kind, Some(TextListKind::Bullet));
    }

    // ---- An insertion of another author (184, S4). The base is the P002 paragraph of the `rev` document of
    // word-edit-model.jsonl: "INSERTED one" is an insertion by author `Rev` (w:id 11), and " foxtrot golf" is plain text.
    // The expected shapes are Word's: rev/track/replace_inside_other_ins, delete_inside_other_ins,
    // rev/notrack/replace_inside_other_ins, delete_other_ins_whole, rev_me/track/replace_inside_own_ins, delete_own_ins_whole
    // (COM views) and review/track/replace_P002_inside_ins, review/notrack/replace_P002_inside_ins (word-axes2.jsonl, XML).
    // A run is `"text"`, a tracked change is `ins(author)[...]` or `del(author)[...]` with `me` for this engine's author.

    const OTHER_INSERTION: &str = r#"<w:p><w:r><w:t xml:space="preserve">P002 echo </w:t></w:r><w:ins w:id="11" w:author="Rev" w:date="2026-01-01T00:00:00Z"><w:r><w:t xml:space="preserve">INSERTED one</w:t></w:r></w:ins><w:r><w:t xml:space="preserve"> foxtrot golf</w:t></w:r></w:p>"#;

    /// The same paragraph with the insertion made by this engine's author (rev_me).
    fn own_insertion_paragraph() -> String {
        OTHER_INSERTION.replace("w:author=\"Rev\"", &format!("w:author=\"{}\"", model::REVISION_AUTHOR))
    }

    /// The paragraph after one replacement (or deletion when `text` is empty) of the chars `start..end`, with tracking on or off.
    fn edit_paragraph(body: &str, track: bool, start: u32, end: u32, text: &str) -> Vec<u8> {
        let original = package_with(body);
        let (mut state, styles) = state_of(&original);
        state.track_revisions = track;
        let paragraph_id = match &state.document.sections[0].blocks[0] {
            FlowBlock::Paragraph(p) => p.id.clone(),
            _ => panic!("paragraph expected"),
        };
        let ops = [Operation::ReplaceText { range: TextRange { paragraph_id, start, end }, text: text.into() }];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        encode_package(&original, &state, &styles, &NoAssets).unwrap()
    }

    /// The shape of a saved paragraph's content, one part per child joined by ` + `.
    fn saved_shape(saved: &[u8]) -> String {
        let xml = document_xml(saved);
        let tree = Tree::parse(&xml).unwrap();
        let paragraph = tree.root().descendants().find(|n| is_w(*n, "p")).expect("a paragraph");
        elements(paragraph).into_iter().filter(|n| !is_w(*n, "pPr")).map(shape_node).collect::<Vec<_>>().join(" + ")
    }

    fn shape_node(node: Node<'_, '_>) -> String {
        if is_w(node, "r") {
            let text: String = node.descendants().filter(|c| is_w(*c, "t") || is_w(*c, "delText")).filter_map(|c| c.text()).collect();
            return format!("{text:?}");
        }
        let who = match w_attr(node, "author") {
            Some(author) if author == model::REVISION_AUTHOR => "me",
            Some(author) => author,
            None => "?",
        };
        let inner: Vec<String> = elements(node).into_iter().map(shape_node).collect();
        format!("{}({who})[{}]", node.tag_name().name(), inner.join(" ; "))
    }

    /// Every `w:id` of a tracked change in the saved document is unique (new ids follow the file's own).
    fn assert_unique_revision_ids(saved: &[u8]) -> Vec<String> {
        let xml = document_xml(saved);
        let tree = Tree::parse(&xml).unwrap();
        let mut ids: Vec<String> = tree.root().descendants().filter(|n| is_w(*n, "ins") || is_w(*n, "del")).map(|n| w_attr(n, "id").unwrap().to_string()).collect();
        let total = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), total, "every tracked change has its own w:id");
        ids
    }

    #[test]
    fn the_runs_of_another_authors_insertion_are_editable_text() {
        // rev/track/replace_inside_other_ins: the insertion is text, not a protected atom (no U+FFFC in the logical text).
        let original = package_with(OTHER_INSERTION);
        let (state, _) = state_of(&original);
        let p = body_paragraph(&state, 0);
        assert_eq!(p.runs.iter().map(|r| r.text.as_str()).collect::<String>(), "P002 echo INSERTED one foxtrot golf");
        assert!(p.runs.iter().all(|r| !r.protected));
        // The insertion is one run of text, with its author, date and w:id as its source.
        let revisions: Vec<&Revision> = state.records.values().filter_map(|rec| match rec {
            Rec::Run { revision: Some(revision), .. } => Some(revision),
            _ => None,
        }).collect();
        assert_eq!(revisions.len(), 1);
        let source = revisions[0].source().expect("the insertion is the source of its run");
        assert_eq!((source.author.as_str(), source.date.as_str(), source.id.as_deref(), source.child), ("Rev", "2026-01-01T00:00:00Z", Some("11"), 0));
    }

    #[test]
    fn a_tracked_replace_inside_another_authors_insertion_splits_it_and_nests_the_deletion() {
        // rev/track/replace_inside_other_ins (COM: "INSERTED ", "XY", "one" deleted) and review/track/replace_P002_inside_ins
        // (XML: ins "INSERTED ", ins "XY", ins holding del "one"). The first w:ins keeps w:id 11, author Rev and its date.
        let saved = edit_paragraph(OTHER_INSERTION, true, 19, 22, "XY");
        assert_eq!(
            saved_shape(&saved),
            r#""P002 echo " + ins(Rev)["INSERTED "] + ins(me)["XY"] + ins(Rev)[del(me)["one"]] + " foxtrot golf""#
        );
        let xml = String::from_utf8(document_xml(&saved)).unwrap();
        assert!(xml.contains(r#"<w:ins w:id="11" w:author="Rev" w:date="2026-01-01T00:00:00Z">"#), "{xml}");
        assert_unique_revision_ids(&saved);
    }

    #[test]
    fn a_tracked_delete_inside_another_authors_insertion_nests_the_deletion_in_it() {
        // rev/track/delete_inside_other_ins (COM: "INSERTED " kept, "one" deleted): one w:ins holds both.
        let saved = edit_paragraph(OTHER_INSERTION, true, 19, 22, "");
        assert_eq!(saved_shape(&saved), r#""P002 echo " + ins(Rev)["INSERTED " ; del(me)["one"]] + " foxtrot golf""#);
        assert_unique_revision_ids(&saved);
    }

    #[test]
    fn an_untracked_replace_inside_another_authors_insertion_writes_plain_text() {
        // rev/notrack/replace_inside_other_ins (COM: "INSERTED " stays as the insertion, "one" leaves without a trace) and
        // review/notrack/replace_P002_inside_ins (XML: only the ins "INSERTED ", the new text is a plain run).
        let saved = edit_paragraph(OTHER_INSERTION, false, 19, 22, "XY");
        assert_eq!(saved_shape(&saved), r#""P002 echo " + ins(Rev)["INSERTED "] + "XY" + " foxtrot golf""#);
        let xml = String::from_utf8(document_xml(&saved)).unwrap();
        assert!(!xml.contains("<w:del"), "{xml}");
    }

    #[test]
    fn an_untracked_delete_of_another_authors_whole_insertion_removes_the_insertion() {
        // rev/notrack/delete_other_ins_whole: no insertion and no deletion are left (COM view: no revision of the paragraph).
        let saved = edit_paragraph(OTHER_INSERTION, false, 10, 22, "");
        assert_eq!(saved_shape(&saved), r#""P002 echo " + " foxtrot golf""#);
    }

    #[test]
    fn a_tracked_replace_of_its_own_insertion_leaves_no_deletion() {
        // rev_me/track/replace_inside_own_ins: COM "INSERTED XY" (one insertion). XML: the removed text is gone, and the new
        // text is a new w:ins of this author. The insertion that remains keeps its author and w:id.
        let saved = edit_paragraph(&own_insertion_paragraph(), true, 19, 22, "XY");
        assert_eq!(saved_shape(&saved), r#""P002 echo " + ins(me)["INSERTED "] + ins(me)["XY"] + " foxtrot golf""#);
        assert_unique_revision_ids(&saved);
    }

    #[test]
    fn a_tracked_delete_of_its_own_whole_insertion_leaves_nothing() {
        // rev_me/track/delete_own_ins_whole: the insertion of this author goes without a trace.
        let saved = edit_paragraph(&own_insertion_paragraph(), true, 10, 22, "");
        assert_eq!(saved_shape(&saved), r#""P002 echo " + " foxtrot golf""#);
    }

    #[test]
    fn a_saved_nested_deletion_reads_back_and_takes_a_second_edit() {
        // The first save (rev/track/replace_inside_other_ins) read back: its runs are the same, and replacing the new text
        // of the second save removes it without a deletion of its own.
        let first = edit_paragraph(OTHER_INSERTION, true, 19, 22, "XY");
        let (mut state, styles) = state_of(&first);
        state.track_revisions = true;
        assert_eq!(paragraph_texts(&state), ["P002 echo INSERTED XY foxtrot golf"]);
        let paragraph_id = body_paragraph(&state, 0).id.clone();
        let ops = [Operation::ReplaceText { range: TextRange { paragraph_id, start: 19, end: 21 }, text: "ZZ".into() }];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        let second = encode_package(&first, &state, &styles, &NoAssets).unwrap();
        assert_eq!(
            saved_shape(&second),
            r#""P002 echo " + ins(Rev)["INSERTED "] + ins(me)["ZZ"] + ins(Rev)[del(me)["one"]] + " foxtrot golf""#
        );
        assert_unique_revision_ids(&second);
    }

    #[test]
    fn an_untracked_set_text_of_a_paragraph_with_another_authors_insertion_writes_plain_text() {
        // Whole-paragraph replacement without tracking: the new text is plain, and no insertion of the old text is kept.
        let original = package_with(OTHER_INSERTION);
        let (mut state, styles) = state_of(&original);
        let paragraph_id = body_paragraph(&state, 0).id.clone();
        apply_operations(&mut state, &[Operation::SetText { node_id: paragraph_id, text: "NEW".into() }], &styles, &NoAssets).unwrap();
        let saved = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        assert_eq!(saved_shape(&saved), r#""NEW""#);
    }

    #[test]
    fn an_untracked_insertion_inside_another_authors_insertion_is_plain_and_keeps_the_insertion() {
        // Not a Word-measured case: an insertion at the boundary before "one" (char 19) without tracking. The new text is a
        // plain run between the two halves of the insertion; the insertion's own text is unchanged.
        let saved = edit_paragraph(OTHER_INSERTION, false, 19, 19, "XY");
        assert_eq!(saved_shape(&saved), r#""P002 echo " + ins(Rev)["INSERTED "] + "XY" + ins(Rev)["one"] + " foxtrot golf""#);
    }

    #[test]
    fn a_tracked_removal_of_a_paragraph_with_another_authors_insertion_deletes_all_its_text() {
        // Not Word-measured. The paragraph's text, the other author's inserted text included, becomes one deletion of this
        // author; the insertion element of that text is not kept (184 leaves this open).
        let original = package_with(OTHER_INSERTION);
        let (mut state, styles) = state_of(&original);
        state.track_revisions = true;
        let node_id = body_paragraph(&state, 0).id.clone();
        apply_operations(&mut state, &[Operation::RemoveNode { node_id }], &styles, &NoAssets).unwrap();
        let saved = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        assert_eq!(saved_shape(&saved), r#"del(me)["P002 echo INSERTED one foxtrot golf"]"#);
    }

    /// The blank package with `body` as its document body and no `w:sectPr` (python-docx, POI and Tika files).
    fn package_without_sect(body: &str) -> Vec<u8> {
        let mut package = Package::open(&crate::template::blank_package(None, "Test").unwrap()).unwrap();
        let xml = format!(r#"<w:document {NS}><w:body>{body}</w:body></w:document>"#);
        package.set_part(MAIN_DOCUMENT_PART, xml.into_bytes()).unwrap();
        package.encode().unwrap()
    }

    #[test]
    fn an_edit_of_a_body_without_section_properties_saves_without_adding_one() {
        // bugs/docx-no-sectpr-edit-refused.md: every edit was refused with "length 7560000 EMU is not on the twip grid".
        let original = package_without_sect(r#"<w:p><w:r><w:t>Hello world</w:t></w:r></w:p>"#);
        let (mut state, styles) = state_of(&original);
        let section_id = state.document.sections[0].id.clone();
        let fresh = FlowBlock::Paragraph(Paragraph {
            id: "fresh".into(),
            runs: vec![TextRun::new("fresh-run".to_string(), "Added".to_string())],
            style_ref: None,
            format: ParagraphFormat::default(),
        });
        apply_operations(&mut state, &[Operation::InsertFlowBlock { section_id, index: 1, block: fresh }], &styles, &NoAssets).unwrap();
        let saved = encode_package(&original, &state, &styles, &NoAssets).expect("the edit saves");
        let xml = document_xml(&saved);
        assert!(!String::from_utf8_lossy(&xml).contains("sectPr"), "no w:sectPr is invented");
        let (reread, _) = state_of(&saved);
        assert_eq!(paragraph_texts(&reread), ["Hello world", "Added"]);
    }

    const CONTROL: &str = r#"<w:sdt><w:sdtPr><w:id w:val="7"/><w:text/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>작성자 이름</w:t></w:r></w:p></w:sdtContent></w:sdt><w:p><w:r><w:t>After</w:t></w:r></w:p>"#;

    /// The `w:sdtContent` texts of the saved body, and the texts of the body paragraphs outside any control.
    fn controls_and_loose(saved: &[u8]) -> (Vec<String>, Vec<String>) {
        let xml = document_xml(saved);
        let tree = Tree::parse(&xml).unwrap();
        let text = |n: Node<'_, '_>| n.descendants().filter(|d| is_w(*d, "t")).filter_map(|d| d.text()).collect::<String>();
        let controls = tree.root().descendants().filter(|n| is_w(*n, "sdtContent")).map(text).collect();
        let body = tree.root().descendants().find(|n| is_w(*n, "body")).unwrap();
        let loose = elements(body).into_iter().filter(|n| is_w(*n, "p")).map(text).collect();
        (controls, loose)
    }

    #[test]
    fn a_block_content_control_is_read_as_its_paragraphs_and_written_back_around_them() {
        // bugs/docx-block-content-control-hidden.md: a body-level w:sdt (Word's table of contents, a text control) was an
        // opaque block, so its text was neither shown nor editable.
        let original = package_with(CONTROL);
        let (mut state, styles) = state_of(&original);
        assert_eq!(paragraph_texts(&state), ["작성자 이름", "After"]);
        let unchanged = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        assert_eq!(document_xml(&unchanged), document_xml(&original), "an unedited save keeps the bytes");
        let first = body_paragraph(&state, 0).id.clone();
        let section_id = state.document.sections[0].id.clone();
        let fresh = |id: &str, text: &str| {
            FlowBlock::Paragraph(Paragraph {
                id: id.into(),
                runs: vec![TextRun::new(format!("{id}-run"), text.to_string())],
                style_ref: None,
                format: ParagraphFormat::default(),
            })
        };
        let ops = [
            Operation::ReplaceText { range: TextRange { paragraph_id: first, start: 0, end: 3 }, text: "담당자".into() },
            // Between the control's paragraph and a paragraph outside it: written outside the control.
            Operation::InsertFlowBlock { section_id: section_id.clone(), index: 1, block: fresh("mid", "Inserted") },
            Operation::InsertFlowBlock { section_id, index: 0, block: fresh("top", "Top") },
        ];
        apply_operations(&mut state, &ops, &styles, &NoAssets).unwrap();
        let saved = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let (controls, loose) = controls_and_loose(&saved);
        assert_eq!(controls, ["담당자 이름"]);
        assert_eq!(loose, ["Top", "Inserted", "After"]);
        let (reread, _) = state_of(&saved);
        assert_eq!(paragraph_texts(&reread), ["Top", "담당자 이름", "Inserted", "After"]);
    }

    #[test]
    fn a_content_control_whose_paragraphs_are_all_removed_is_not_written() {
        let original = package_with(CONTROL);
        let (mut state, styles) = state_of(&original);
        let node_id = body_paragraph(&state, 0).id.clone();
        apply_operations(&mut state, &[Operation::RemoveNode { node_id }], &styles, &NoAssets).unwrap();
        let saved = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        assert_eq!(controls_and_loose(&saved), (Vec::<String>::new(), vec!["After".to_string()]));
    }

    #[test]
    fn a_content_control_in_a_table_cell_is_read_and_kept() {
        let original = package_with(
            r#"<w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:sdt><w:sdtPr><w:id w:val="9"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Cell text</w:t></w:r></w:p></w:sdtContent></w:sdt></w:tc></w:tr></w:tbl>"#,
        );
        let (mut state, styles) = state_of(&original);
        let FlowBlock::Table(table) = &state.document.sections[0].blocks[0] else { panic!("table expected") };
        let FlowBlock::Paragraph(p) = &table.rows[0][0].blocks[0] else { panic!("paragraph expected") };
        assert_eq!(p.runs.iter().map(|r| r.text.as_str()).collect::<String>(), "Cell text");
        let paragraph_id = p.id.clone();
        apply_operations(&mut state, &[Operation::ReplaceText { range: TextRange { paragraph_id, start: 9, end: 9 }, text: "!".into() }], &styles, &NoAssets).unwrap();
        let saved = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        assert_eq!(controls_and_loose(&saved).0, ["Cell text!"]);
    }

    #[test]
    fn a_run_with_a_last_rendered_page_break_is_plain_editable_text() {
        // bugs/docx-last-rendered-page-break-atom.md: the run became one protected atom, drawn as a single unbreakable
        // word past the margin (tika testWORD_endnote_table: 15 pages for Word's 21) and refused for edits.
        let original = package_with(r#"<w:p><w:r><w:t xml:space="preserve">First part </w:t></w:r><w:r><w:lastRenderedPageBreak/><w:t>second part of the paragraph</w:t></w:r></w:p>"#);
        let (mut state, styles) = state_of(&original);
        let p = body_paragraph(&state, 0);
        assert!(p.runs.iter().all(|r| !r.protected), "no run is an atom");
        assert_eq!(designllm_flow::logical_text(&p), "First part second part of the paragraph");
        apply_operations(&mut state, &[Operation::ReplaceText { range: TextRange { paragraph_id: p.id.clone(), start: 11, end: 17 }, text: "next".into() }], &styles, &NoAssets).unwrap();
        let saved = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let (reread, _) = state_of(&saved);
        assert_eq!(paragraph_texts(&reread), ["First part next part of the paragraph"]);
    }

    fn bound_control(store: &str, xpath: &str) -> String {
        format!(
            r#"<w:sdt><w:sdtPr><w:alias w:val="Title"/><w:id w:val="3"/><w:dataBinding w:prefixMappings="xmlns:ns0='http://schemas.openxmlformats.org/package/2006/metadata/core-properties' xmlns:ns1='http://purl.org/dc/elements/1.1/'" w:xpath="{xpath}" w:storeItemID="{store}"/><w:text/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Test</w:t></w:r></w:p></w:sdtContent></w:sdt>"#
        )
    }

    fn edit_first_paragraph(original: &[u8]) -> Vec<u8> {
        let (mut state, styles) = state_of(original);
        let p = body_paragraph(&state, 0);
        apply_operations(&mut state, &[Operation::ReplaceText { range: TextRange { paragraph_id: p.id.clone(), start: 0, end: 4 }, text: "새 제목".into() }], &styles, &NoAssets).unwrap();
        encode_package(original, &state, &styles, &NoAssets).unwrap()
    }

    #[test]
    fn an_edit_of_a_data_bound_control_writes_its_bound_node() {
        // bugs/docx-data-bound-control-edit-lost.md: Word refills a bound control from its node on open.
        let original = package_with(&bound_control("{6C3C8BC8-F283-45AE-878A-BAB7291924A1}", "/ns0:coreProperties[1]/ns1:title[1]"));
        let saved = edit_first_paragraph(&original);
        let core = String::from_utf8(Package::open(&saved).unwrap().part("docProps/core.xml").unwrap().to_vec()).unwrap();
        assert!(core.contains("<dc:title>새 제목</dc:title>"), "{core}");
        assert!(String::from_utf8(document_xml(&saved)).unwrap().contains("w:dataBinding"));
        assert_eq!(controls_and_loose(&saved).0, ["새 제목"]);
    }

    #[test]
    fn an_edit_of_a_control_whose_bound_node_is_not_found_drops_the_binding() {
        let original = package_with(&bound_control("{11111111-2222-3333-4444-555555555555}", "/ns0:coreProperties[1]/ns1:title[1]"));
        let saved = edit_first_paragraph(&original);
        let document = String::from_utf8(document_xml(&saved)).unwrap();
        assert!(!document.contains("w:dataBinding") && document.contains("<w:alias w:val=\"Title\"/>"), "{document}");
        assert_eq!(controls_and_loose(&saved).0, ["새 제목"]);
        let core = String::from_utf8(Package::open(&saved).unwrap().part("docProps/core.xml").unwrap().to_vec()).unwrap();
        assert!(core.contains("<dc:title>Test</dc:title>"));
    }

    #[test]
    fn a_data_bound_control_shows_its_bound_value_as_word_does() {
        // bugs/docx-data-bound-control-edit-lost.md (lo_export sdt-alias): Word shows the bound node's value, an empty one too.
        let with_content = |text: &str, xpath: &str| bound_control("{6C3C8BC8-F283-45AE-878A-BAB7291924A1}", xpath).replace(">Test<", &format!(">{text}<"));
        let original = package_with(&with_content("Stale text", "/ns0:coreProperties[1]/ns1:title[1]"));
        let (state, styles) = state_of(&original);
        assert_eq!(paragraph_texts(&state), ["Test"]);
        let saved = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        assert_eq!(document_xml(&saved), document_xml(&original), "an unedited save keeps the document part");
        let mut package = Package::open(&package_with(&with_content("This is a subtitle", "/ns0:coreProperties[1]/ns1:subject[1]"))).unwrap();
        let core = String::from_utf8(package.part("docProps/core.xml").unwrap().to_vec()).unwrap();
        let core = match core.find("<dc:subject") {
            Some(_) => core,
            None => core.replace("</cp:coreProperties>", "<dc:subject></dc:subject></cp:coreProperties>"),
        };
        package.set_part("docProps/core.xml", core.into_bytes()).unwrap();
        let (state, _) = state_of(&package.encode().unwrap());
        assert_eq!(paragraph_texts(&state), [""]);
    }

    #[test]
    fn rows_in_a_row_level_content_control_are_read_and_written_back_inside_it() {
        // bugs/docx-table-row-content-control.md: a w:tbl/w:sdt/w:sdtContent/w:tr table was an opaque block.
        let original = package_with(
            r#"<w:tbl><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Head 1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Head 2</w:t></w:r></w:p></w:tc></w:tr><w:sdt><w:sdtPr><w:id w:val="1001"/></w:sdtPr><w:sdtContent><w:tr><w:tc><w:p><w:r><w:t>SDT Cell 1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>SDT Cell 2</w:t></w:r></w:p></w:tc></w:tr></w:sdtContent></w:sdt></w:tbl>"#,
        );
        let (mut state, styles) = state_of(&original);
        let FlowBlock::Table(table) = &state.document.sections[0].blocks[0] else { panic!("table expected") };
        let text = |cell: &TableCell| match &cell.blocks[0] {
            FlowBlock::Paragraph(p) => p.runs.iter().map(|r| r.text.as_str()).collect::<String>(),
            _ => String::new(),
        };
        assert_eq!(table.rows.iter().flatten().map(text).collect::<Vec<_>>(), ["Head 1", "Head 2", "SDT Cell 1", "SDT Cell 2"]);
        let FlowBlock::Paragraph(p) = &table.rows[1][1].blocks[0] else { panic!("paragraph expected") };
        let paragraph_id = p.id.clone();
        apply_operations(&mut state, &[Operation::ReplaceText { range: TextRange { paragraph_id, start: 9, end: 10 }, text: "B".into() }], &styles, &NoAssets).unwrap();
        let saved = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let xml = String::from_utf8(document_xml(&saved)).unwrap();
        assert!(xml.contains(r#"<w:sdt><w:sdtPr><w:id w:val="1001"/></w:sdtPr><w:sdtContent><w:tr>"#), "{xml}");
        assert_eq!(controls_and_loose(&saved).0, ["SDT Cell 1SDT Cell B"]);
    }

    fn cell_texts(state: &State) -> Vec<String> {
        let FlowBlock::Table(table) = &state.document.sections[0].blocks[0] else { panic!("table expected") };
        let text = |cell: &TableCell| match &cell.blocks[0] {
            FlowBlock::Paragraph(p) => p.runs.iter().map(|r| r.text.as_str()).collect::<String>(),
            _ => String::new(),
        };
        table.rows.iter().flatten().map(text).collect()
    }

    fn edit_cell(original: &[u8], row: usize, col: usize, text: &str) -> Vec<u8> {
        let (mut state, styles) = state_of(original);
        let FlowBlock::Table(table) = &state.document.sections[0].blocks[0] else { panic!("table expected") };
        let FlowBlock::Paragraph(p) = &table.rows[row][col].blocks[0] else { panic!("paragraph expected") };
        let (paragraph_id, end) = (p.id.clone(), p.runs.iter().map(|r| r.text.chars().count() as u32).sum::<u32>());
        apply_operations(&mut state, &[Operation::ReplaceText { range: TextRange { paragraph_id, start: end, end }, text: text.into() }], &styles, &NoAssets).unwrap();
        encode_package(original, &state, &styles, &NoAssets).unwrap()
    }

    #[test]
    fn cells_in_a_cell_level_content_control_are_read_and_written_back_inside_it() {
        // bugs/docx-table-cell-content-control.md: a w:tr/w:sdt/w:sdtContent/w:tc table was an opaque block.
        let original = package_with(
            r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid><w:tr><w:sdt><w:sdtPr><w:alias w:val="CellCtl"/><w:id w:val="77"/></w:sdtPr><w:sdtContent><w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>inside</w:t></w:r></w:p></w:tc></w:sdtContent></w:sdt><w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>plain</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
        );
        let (state, _) = state_of(&original);
        assert_eq!(cell_texts(&state), ["inside", "plain"]);
        let saved = edit_cell(&original, 0, 0, "!");
        let xml = String::from_utf8(document_xml(&saved)).unwrap();
        assert!(xml.contains(r#"<w:tr><w:sdt><w:sdtPr><w:alias w:val="CellCtl"/><w:id w:val="77"/></w:sdtPr><w:sdtContent><w:tc>"#), "{xml}");
        assert!(xml.contains("</w:tc></w:sdtContent></w:sdt><w:tc>"), "{xml}");
        let (reread, _) = state_of(&saved);
        assert_eq!(cell_texts(&reread), ["inside!", "plain"]);
    }

    #[test]
    fn a_table_without_a_grid_is_read_with_the_grid_word_builds_and_written_with_it() {
        // bugs/docx-table-without-grid.md: Word 16 resaves these tables with the grids below (tests/word-oracle/table_grid_cases.py).
        let cell = |w: &str, span: u32, text: &str| {
            let span = if span > 1 { format!(r#"<w:gridSpan w:val="{span}"/>"#) } else { String::new() };
            let width = if w.is_empty() { String::new() } else { format!(r#"<w:tcW w:w="{w}" w:type="dxa"/>"#) };
            format!(r#"<w:tc><w:tcPr>{width}{span}</w:tcPr><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>"#)
        };
        let table = |tblw: &str, rows: &[Vec<String>]| {
            let rows: String = rows.iter().map(|r| format!("<w:tr>{}</w:tr>", r.concat())).collect();
            format!(r#"<w:tbl><w:tblPr><w:tblW {tblw}/></w:tblPr>{rows}</w:tbl>"#)
        };
        let auto = r#"w:w="0" w:type="auto""#;
        let cases = [
            ("rows differ", table(auto, &[vec![cell("2000", 1, "a"), cell("3000", 1, "b")], vec![cell("3000", 1, "c"), cell("2000", 1, "d")]]), vec![3000, 3000]),
            ("span", table(auto, &[vec![cell("5000", 2, "a")], vec![cell("2000", 1, "b"), cell("3000", 1, "c")]]), vec![2000, 3000]),
            ("partial", table(auto, &[vec![cell("2000", 1, "a"), cell("", 1, "b")], vec![cell("", 1, "c"), cell("3000", 1, "d")]]), vec![2000, 3000]),
            ("table width", table(r#"w:w="6000" w:type="dxa""#, &[vec![cell("", 1, "a"), cell("", 1, "b"), cell("", 1, "c")]]), vec![2000, 2000, 2000]),
        ];
        for (name, xml, twips) in cases {
            let original = package_with(&xml);
            let (state, _) = state_of(&original);
            let FlowBlock::Table(t) = &state.document.sections[0].blocks[0] else { panic!("{name}: table expected") };
            let emu: Vec<i64> = twips.iter().map(|w| crate::units::twips_to_emu(*w).unwrap()).collect();
            assert_eq!(t.column_widths, emu, "{name}");
            let saved = edit_cell(&original, 0, 0, "!");
            let out = String::from_utf8(document_xml(&saved)).unwrap();
            let grid: String = twips.iter().map(|w| format!(r#"<w:gridCol w:w="{w}"/>"#)).collect();
            assert!(out.contains(&format!("</w:tblPr><w:tblGrid>{grid}</w:tblGrid><w:tr>")), "{name}: {out}");
            assert!(out.contains(r#"<w:tblW w:w="0" w:type="auto"/>"#) || name == "table width", "{name}: the table's own widths stay: {out}");
            let (reread, _) = state_of(&saved);
            assert_eq!(cell_texts(&reread)[0], "a!", "{name}");
        }
    }

    #[test]
    fn xml_comments_between_body_blocks_stay_when_the_body_is_rewritten() {
        let original = package_with(r#"<!-- first --><w:p><w:r><w:t>One</w:t></w:r></w:p><!-- second --><w:p><w:r><w:t>Two</w:t></w:r></w:p><!-- before the section -->"#);
        let (mut state, styles) = state_of(&original);
        let p = body_paragraph(&state, 0);
        apply_operations(&mut state, &[Operation::ReplaceText { range: TextRange { paragraph_id: p.id.clone(), start: 3, end: 3 }, text: "!".into() }], &styles, &NoAssets).unwrap();
        let saved = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let xml = String::from_utf8(document_xml(&saved)).unwrap();
        let at = |needle: &str| xml.find(needle).unwrap_or_else(|| panic!("{needle} missing: {xml}"));
        assert!(at("<!-- first -->") < at("One!") && at("One!") < at("<!-- second -->") && at("<!-- second -->") < at("Two"));
        assert!(at("<!-- before the section -->") < at("<w:sectPr"));
    }

    #[test]
    fn a_new_paragraph_takes_the_underline_and_strikethrough_the_reader_gives() {
        // bugs/docx-new-run-underline-refused.md: inserting a paragraph with the run style read from the file was refused.
        let original = package_with(r#"<w:p><w:r><w:rPr><w:strike/><w:u w:val="single"/></w:rPr><w:t>Struck</w:t></w:r></w:p>"#);
        let (mut state, styles) = state_of(&original);
        let like = body_paragraph(&state, 0);
        assert_eq!((like.runs[0].style.underline, like.runs[0].style.strikethrough), (Some(true), Some(true)));
        let paragraph = Paragraph { id: String::new(), runs: vec![TextRun { style: like.runs[0].style.clone(), ..TextRun::new(String::new(), "Added") }], style_ref: None, format: like.format.clone() };
        let op = Operation::InsertFlowBlock { section_id: state.document.sections[0].id.clone(), index: 1, block: FlowBlock::Paragraph(paragraph) };
        crate::guard::check_operations(std::slice::from_ref(&op)).expect("the style the reader gives is accepted");
        apply_operations(&mut state, &[op], &styles, &NoAssets).unwrap();
        let saved = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let (reread, _) = state_of(&saved);
        let added = body_paragraph(&reread, 1);
        assert_eq!(designllm_flow::logical_text(&added), "Added");
        assert_eq!((added.runs[0].style.underline, added.runs[0].style.strikethrough), (Some(true), Some(true)));
    }

    /// The text of every cell of the first table, row by row; a cell without a paragraph (`w:gridBefore`) is `-`.
    fn table_rows_text(state: &State) -> Vec<Vec<String>> {
        let FlowBlock::Table(table) = &state.document.sections[0].blocks[0] else { panic!("table expected") };
        let text = |cell: &TableCell| match cell.blocks.first() {
            Some(FlowBlock::Paragraph(p)) => p.runs.iter().map(|r| r.text.as_str()).collect::<String>(),
            _ => "-".to_string(),
        };
        table.rows.iter().map(|row| row.iter().map(text).collect()).collect()
    }

    #[test]
    fn markers_between_the_rows_and_cells_of_a_table_keep_it_a_table() {
        // bugs/docx-table-row-markers-opaque.md (python-docx tbl-cell-access, Word's _GoBack bookmark): a w:bookmarkEnd
        // between rows made the table an opaque block, so its text was not shown.
        let original = package_with(concat!(
            r#"<w:tbl><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>"#,
            r#"<w:tr><w:tc><w:p><w:bookmarkStart w:id="0" w:name="_GoBack" w:colFirst="0" w:colLast="0"/><w:r><w:t>a</w:t></w:r></w:p></w:tc><w:proofErr w:type="spellStart"/><w:tc><w:p><w:r><w:t>b</w:t></w:r></w:p></w:tc></w:tr>"#,
            r#"<w:bookmarkEnd w:id="0"/><w:tr><w:tc><w:p><w:r><w:t>c</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>d</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#
        ));
        let (state, _) = state_of(&original);
        assert_eq!(table_rows_text(&state), [["a", "b"], ["c", "d"]]);
        let saved = edit_cell(&original, 1, 0, "!");
        let xml = String::from_utf8(document_xml(&saved)).unwrap();
        assert!(xml.contains(r#"</w:tr><w:bookmarkEnd w:id="0"/><w:tr>"#) && xml.contains(r#"</w:tc><w:proofErr w:type="spellStart"/><w:tc>"#), "{xml}");
        assert_eq!(table_rows_text(&state_of(&saved).0), [["a", "b"], ["c!", "d"]]);
    }

    #[test]
    fn markers_and_breaks_between_blocks_are_no_blocks_and_stay_where_they_stand() {
        // bugs/docx-block-range-markers.md (299), docx-body-level-break.md: the parser skips them; the writer copies each with the
        // block after it, also when that block's neighbour is edited or removed, and keeps those after the last block.
        let p = |text: &str| format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>");
        let body = format!(
            r#"<w:bookmarkStart w:id="0" w:name="a"/>{}<w:proofErr w:type="spellStart"/>{}<w:br w:type="page"/>{}<w:bookmarkEnd w:id="0"/>{}<w:permEnd w:id="1"/>"#,
            p("Primero"),
            p("Dos"),
            p("Tres"),
            p("Cuatro")
        );
        let original = package_with(&body);
        let (state, _) = state_of(&original);
        assert_eq!(paragraph_texts(&state), ["Primero", "Dos", "Tres", "Cuatro"]);
        let saved = edit_first_paragraph(&original);
        let xml = String::from_utf8(document_xml(&saved)).unwrap();
        let tail = format!(r#"<w:proofErr w:type="spellStart"/>{}<w:br w:type="page"/>{}<w:bookmarkEnd w:id="0"/>{}<w:permEnd w:id="1"/><w:sectPr>"#, p("Dos"), p("Tres"), p("Cuatro"));
        assert!(xml.contains(r#"<w:body><w:bookmarkStart w:id="0" w:name="a"/><w:p>"#) && xml.contains(&tail), "{xml}");
        // A removed paragraph leaves what stood before it to the next block.
        let (mut state, styles) = state_of(&original);
        let node_id = body_paragraph(&state, 2).id;
        apply_operations(&mut state, &[Operation::RemoveNode { node_id }], &styles, &NoAssets).unwrap();
        let xml = String::from_utf8(document_xml(&encode_package(&original, &state, &styles, &NoAssets).unwrap())).unwrap();
        assert!(xml.contains(&format!(r#"{}<w:br w:type="page"/><w:bookmarkEnd w:id="0"/>{}"#, p("Dos"), p("Cuatro"))), "{xml}");
        // In a cell: before the first block, between blocks and after the last.
        let cell = format!(r#"<w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:tcPr/><w:bookmarkStart w:id="2" w:name="c"/>{}<w:br/>{}<w:bookmarkEnd w:id="2"/></w:tc></w:tr></w:tbl>{}"#, p("a"), p("b"), p("z"));
        let saved = edit_cell(&package_with(&cell), 0, 0, "!");
        let xml = String::from_utf8(document_xml(&saved)).unwrap();
        assert!(xml.contains(r#"<w:tcPr></w:tcPr><w:bookmarkStart w:id="2" w:name="c"/><w:p>"#) && xml.contains(r#"</w:p><w:br/><w:p>"#) && xml.contains(r#"</w:p><w:bookmarkEnd w:id="2"/></w:tc>"#), "{xml}");
    }

    #[test]
    fn a_body_level_section_before_the_last_block_gives_the_last_section_as_in_word() {
        // bugs/docx-body-sectpr-middle.md (lo_core__tdf108849, body_level_cases.py s_two): Word ignores a body-level w:sectPr
        // before the last one and takes the last one for the last section wherever it stands: 2 pages, 425.16 x 283.44 pt and
        // 708.6 x 283.44 pt. Its own save drops the ignored one and moves the last one to the end.
        let y = r#"<w:sectPr><w:pgSz w:w="8504" w:h="5669" w:orient="landscape"/></w:sectPr>"#;
        let x = r#"<w:sectPr><w:pgSz w:w="5669" w:h="8504"/></w:sectPr>"#;
        let z = r#"<w:sectPr><w:pgSz w:w="14173" w:h="5669" w:orient="landscape"/></w:sectPr>"#;
        let original = package_without_sect(&format!("<w:p><w:pPr>{y}</w:pPr><w:r><w:t>Page 1</w:t></w:r></w:p>{x}{z}<w:p><w:r><w:t>Page 2</w:t></w:r></w:p>"));
        let sizes = |state: &State| state.document.sections.iter().map(|s| (s.setup.size.width, s.setup.size.height, s.blocks.len())).collect::<Vec<_>>();
        let emu = |twips: i64| twips * 635;
        let want = vec![(emu(8504), emu(5669), 1), (emu(14173), emu(5669), 1)];
        assert_eq!(sizes(&state_of(&original).0), want);
        let saved = edit_first_paragraph(&original);
        let xml = String::from_utf8(document_xml(&saved)).unwrap();
        assert!(xml.ends_with(&format!("<w:r><w:t>Page 2</w:t></w:r></w:p>{x}{z}</w:body></w:document>")), "{xml}");
        assert_eq!(sizes(&state_of(&saved).0), want);
    }

    #[test]
    fn a_table_grid_shorter_than_its_rows_is_built_from_the_cells_as_word_does() {
        // bugs/docx-table-short-grid.md (lo_core__n780645, table_grid_cases.py K): a w:tblGrid of 2 columns under rows of 5 made
        // the table an opaque block and its text was lost. Word builds the grid from the cells and saves 2029 3589 1530 989 1361.
        let tc = |w: u32, span: &str, text: &str| format!(r#"<w:tc><w:tcPr><w:tcW w:w="{w}" w:type="dxa"/>{span}</w:tcPr><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>"#);
        let table = format!(
            r#"<w:tbl><w:tblPr><w:tblLayout w:type="fixed"/></w:tblPr><w:tblGrid><w:gridCol w:w="2029"/><w:gridCol w:w="7469"/></w:tblGrid><w:tr>{}{}</w:tr><w:tr>{}{}{}{}{}</w:tr></w:tbl>"#,
            tc(2029, "", "A1"),
            tc(7469, r#"<w:gridSpan w:val="4"/>"#, "B1"),
            tc(2029, "", "A2"),
            tc(3589, "", "B2"),
            tc(1530, "", "C2"),
            tc(989, "", "D2"),
            tc(1361, "", "E2")
        );
        let original = package_with(&table);
        assert_eq!(table_rows_text(&state_of(&original).0), [vec!["A1", "B1"], vec!["A2", "B2", "C2", "D2", "E2"]]);
        let saved = edit_cell(&original, 0, 0, "!");
        let xml = String::from_utf8(document_xml(&saved)).unwrap();
        let grid: String = [2029, 3589, 1530, 989, 1361].iter().map(|w| format!(r#"<w:gridCol w:w="{w}"/>"#)).collect();
        assert!(xml.contains(&format!("<w:tblGrid>{grid}</w:tblGrid>")), "{xml}");
        assert_eq!(table_rows_text(&state_of(&saved).0)[0], ["A1!", "B1"]);
    }

    #[test]
    fn rows_with_empty_grid_columns_before_or_after_their_cells_are_read_and_written_back() {
        // bugs/docx-table-grid-before-after.md (python-docx tbl-props): w:gridBefore, w:gridAfter, and a short row without
        // w:gridAfter made the table an opaque block.
        let cell = |text: &str| format!("<w:tc><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>");
        let row = |pr: &str, cells: &[&str]| format!("<w:tr>{pr}{}</w:tr>", cells.iter().map(|t| cell(t)).collect::<String>());
        let grid: String = (0..4).map(|_| r#"<w:gridCol w:w="500"/>"#).collect();
        let original = package_with(&format!(
            "<w:tbl><w:tblGrid>{grid}</w:tblGrid>{}{}{}{}</w:tbl>",
            row("", &["a", "b", "c", "d"]),
            row(r#"<w:trPr><w:gridBefore w:val="2"/></w:trPr>"#, &["e", "f"]),
            row(r#"<w:trPr><w:gridAfter w:val="1"/></w:trPr>"#, &["g", "h", "i"]),
            row("", &["j"])
        ));
        let (state, _) = state_of(&original);
        assert_eq!(table_rows_text(&state), vec![vec!["a", "b", "c", "d"], vec!["-", "e", "f"], vec!["g", "h", "i"], vec!["j"]]);
        let FlowBlock::Table(table) = &state.document.sections[0].blocks[0] else { panic!("table expected") };
        assert_eq!((table.rows[1][0].column_span, table.rows[1][0].blocks.len()), (2, 0), "the columns before are one empty cell");
        let saved = edit_cell(&original, 1, 1, "!");
        let xml = String::from_utf8(document_xml(&saved)).unwrap();
        assert!(xml.contains(&format!(r#"<w:tr><w:trPr><w:gridBefore w:val="2"/></w:trPr><w:tc><w:p><w:r><w:t xml:space="preserve">e!</w:t></w:r></w:p></w:tc>{}</w:tr>"#, cell("f"))), "{xml}");
        assert_eq!(table_rows_text(&state_of(&saved).0), vec![vec!["a", "b", "c", "d"], vec!["-", "e!", "f"], vec!["g", "h", "i"], vec!["j"]]);
    }

    #[test]
    fn xml_comments_inside_a_table_stay_when_it_is_rewritten() {
        // bugs/docx-table-comment-edit-refused.md (python-docx tbl-cell-props): a cell edit dropped the comments between the
        // table's children, and the save was refused for it.
        let original = package_with(concat!(
            r#"<w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><!-- grid --><w:tr><!-- row --><w:tc><!-- cell --><w:tcPr/>"#,
            r#"<w:p><w:r><w:t>a</w:t></w:r></w:p><!-- cell end --></w:tc><!-- row end --></w:tr><!-- table end --></w:tbl>"#
        ));
        let saved = edit_cell(&original, 0, 0, "!");
        let xml = String::from_utf8(document_xml(&saved)).unwrap();
        assert!(
            xml.contains(r#"</w:tblGrid><!-- grid --><w:tr><!-- row --><w:tc><!-- cell --><w:tcPr></w:tcPr><w:p>"#)
                && xml.contains(r#"</w:p><!-- cell end --></w:tc><!-- row end --></w:tr><!-- table end --></w:tbl>"#),
            "{xml}"
        );
        let before = crate::verify::xml_metadata(&original).unwrap();
        assert_eq!(crate::verify::metadata_difference(&before, &crate::verify::xml_metadata(&saved).unwrap()), None);
    }

    #[test]
    fn a_paragraph_after_the_last_paragraph_of_a_section_ends_that_section() {
        // bugs/docx-section-end-insert-refused.md (python-docx doc-access-sections): the insert was refused; it now carries the
        // section break, as after Enter at the end of that paragraph in Word.
        let sect = r#"<w:sectPr><w:type w:val="continuous"/><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>"#;
        let original = package_with(&format!(r#"<w:p><w:pPr>{sect}</w:pPr><w:r><w:t>One</w:t></w:r></w:p><w:p><w:r><w:t>Two</w:t></w:r></w:p>"#));
        let (mut state, styles) = state_of(&original);
        let section_id = state.document.sections[0].id.clone();
        let fresh = FlowBlock::Paragraph(Paragraph {
            id: "fresh".into(),
            runs: vec![TextRun::new("fresh-run".to_string(), "Added".to_string())],
            style_ref: None,
            format: ParagraphFormat::default(),
        });
        apply_operations(&mut state, &[Operation::InsertFlowBlock { section_id, index: 1, block: fresh }], &styles, &NoAssets).unwrap();
        let saved = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let xml = String::from_utf8(document_xml(&saved)).unwrap();
        assert!(xml.contains(r#"<w:p><w:r><w:t xml:space="preserve">One</w:t></w:r></w:p><w:p><w:pPr>"#) && xml.contains(&format!(r#"{sect}</w:pPr><w:r><w:t xml:space="preserve">Added"#)), "{xml}");
        let (reread, _) = state_of(&saved);
        let texts = |s: usize| reread.document.sections[s].blocks.iter().map(|b| match b {
            FlowBlock::Paragraph(p) => p.runs.iter().map(|r| r.text.as_str()).collect::<String>(),
            _ => String::new(),
        }).collect::<Vec<_>>();
        assert_eq!((reread.document.sections.len(), texts(0), texts(1)), (2, vec!["One".to_string(), "Added".to_string()], vec!["Two".to_string()]));
    }

    #[test]
    fn first_page_hiding_requires_a_word_title_page_story() {
        let (mut state, styles) = state_of(&package_without_sect("<w:p/>"));
        let section_id = state.document.sections[0].id.clone();
        for (hide_first_header, hide_first_footer) in [(true, false), (false, true)] {
            let setup = PageSetup { hide_first_header, hide_first_footer, ..Default::default() };
            let op = Operation::SetPageSetup { section_id: section_id.clone(), setup };
            let error = apply_operations(&mut state, &[op], &styles, &NoAssets).err().expect("Word refuses Hangul visibility");
            assert!(error.message.contains("w:titlePg") && error.message.contains("StoryKind::First"));
        }
    }

    #[test]
    fn a_negative_top_or_bottom_margin_is_read_as_its_distance_and_stays_negative() {
        // bugs/docx-negative-page-margin.md (oxmlsdk complex0): every edit was refused with "Page margins must not be negative".
        let original = package_without_sect(concat!(
            r#"<w:p><w:r><w:t>Body</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/>"#,
            r#"<w:pgMar w:top="-1440" w:right="1800" w:bottom="-720" w:left="1800" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>"#
        ));
        let (mut state, styles) = state_of(&original);
        let setup = state.document.sections[0].setup.clone();
        let emu = |twips: i64| crate::units::twips_to_emu(twips).unwrap();
        assert_eq!((setup.margin_top, setup.margin_bottom), (emu(1440), emu(720)));
        assert_eq!(designllm_flow::tree::page_setup_problem(&setup), None);
        let section_id = state.document.sections[0].id.clone();
        let wider = PageSetup { margin_left: emu(1440), ..setup };
        apply_operations(&mut state, &[Operation::SetPageSetup { section_id, setup: wider }], &styles, &NoAssets).unwrap();
        let saved = encode_package(&original, &state, &styles, &NoAssets).unwrap();
        let xml = String::from_utf8(document_xml(&saved)).unwrap();
        assert!(xml.contains(r#"<w:pgMar w:top="-1440" w:right="1800" w:bottom="-720" w:left="1440""#), "{xml}");
    }
}
