//! One tracked change at a time (record 493): the changes of a document as Word lists them, and the ones that a command takes.
//!
//! What one change is, and what accepting or rejecting it leaves, is measured in Word 16 (docs/office/word-review-model.md
//! section 8, tests/word-oracle/review_one_cases.py):
//! - Neighbouring characters, paragraph marks and table rows inserted by one author are one insertion, whatever their dates and
//!   formatting; the same holds for deletions. A link's start and end, which Word keeps as a field's characters, part them; a
//!   bookmark does not. The characters of a field inserted whole belong to it, also the separator that Word leaves unmarked.
//! - An inserted row takes all its text, another author's insertions in it too. A cell insertion or deletion is a change of its
//!   own that takes the text changes of its author inside the cell; cells below each other in one column are one.
//! - Neighbouring runs whose formatting changed from the same to the same are one change, and so are neighbouring paragraphs.
//! - A move is two entries, and either one resolves both.
//!
//! A selection takes the selected characters of an insertion or a formatting change; a paragraph's formatting whole; a row or a
//! cell when it reaches over more than one cell. A deletion has width only in a `markup:` paragraph. An insertion takes
//! precedence over another author's deletion inside it, which stays when the insertion is accepted. A caret takes the change of the
//! character after it, a deletion inside an insertion before the insertion.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use designllm_contracts::{DltError, DltResult, ErrorCode, FlowDocument, Id, Paragraph, TextRange, TextRun};
use designllm_flow as flow;
use designllm_package::xml as bx;
use designllm_package::Package;
use roxmltree::{Node, NodeId};
use serde_json::{json, Value};

use crate::guard;
use crate::model::{self, Rec};
use crate::parse;
use crate::review::{self, is_move_range, is_revision, local, Chosen};
use crate::tree::{elements, is_ns, is_w, w_attr, Tree, NS_M, NS_MC};
use crate::write;

/// The characters of a change's text that the list keeps.
const LISTED_TEXT: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    Insertion,
    Deletion,
    Format,
    ParagraphFormat,
    SectionFormat,
    CellInsertion,
    CellDeletion,
    MovedFrom,
    MovedTo,
    TableFormat,
    Numbering,
    Other,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Insertion => "insertion",
            Self::Deletion => "deletion",
            Self::Format => "format",
            Self::ParagraphFormat => "paragraph_format",
            Self::SectionFormat => "section_format",
            Self::CellInsertion => "cell_insertion",
            Self::CellDeletion => "cell_deletion",
            Self::MovedFrom => "moved_from",
            Self::MovedTo => "moved_to",
            Self::TableFormat => "table_format",
            Self::Numbering => "numbering",
            Self::Other => "other",
        }
    }

    /// Why this app does not resolve a change of this kind, when it does not.
    fn refused(self) -> Option<&'static str> {
        match self {
            Self::Numbering => Some("a numbering change, whose result is not measured against Word"),
            Self::Other => Some("a change of a kind whose result is not measured against Word"),
            _ => None,
        }
    }
}

/// A revision element over a stretch of the text.
struct Track {
    kind: Kind,
    /// Neighbouring text of one kind and one key is one change.
    key: String,
    author: String,
    date: String,
    element: NodeId,
    /// The unit the element covers when it is not the run it is on: the paragraph, the row.
    unit: Option<NodeId>,
}

/// A revision element of a change and what it covers: a run, a paragraph (its mark, or its properties), a row, a cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Piece {
    element: NodeId,
    unit: NodeId,
}

/// One tracked change as Word counts it.
struct Change {
    id: String,
    kind: Kind,
    key: String,
    author: String,
    date: String,
    story: &'static str,
    text: String,
    pieces: Vec<Piece>,
    /// A text box's compatibility copy is resolved too, but has no separate navigation position.
    copy_start: Option<usize>,
    /// The `w:tblGridChange` of each table whose rows have no other change than this one: resolved with the whole of the change.
    grids: Vec<NodeId>,
    refused: Option<&'static str>,
}

/// Reads the changes of a part in document order.
struct Walker<'t, 'a> {
    tree: &'t Tree<'a>,
    story: &'static str,
    /// The changes that the text read last belongs to.
    open: Vec<usize>,
    changes: Vec<Change>,
    seen: HashSet<(usize, Piece)>,
    /// The unmarked character runs of fields inserted or deleted whole, with the revision element of the field's start.
    fields: HashMap<NodeId, NodeId>,
    /// The name of the move whose source or destination is being read.
    moving: [Option<String>; 2],
    /// The `w:tblGridChange` elements that go with the row change of their table: the change's key, the table, the element.
    grids: Vec<(String, NodeId, NodeId)>,
}

/// The properties `node` holds, without its change and its marks: what makes two formatting changes the same.
fn properties_key(tree: &Tree<'_>, node: Node<'_, '_>) -> Vec<u8> {
    let skipped = ["ins", "del", "moveFrom", "moveTo", "rPrChange", "pPrChange", "rPr", "sectPr"];
    elements(node).into_iter().filter(|c| !skipped.iter().any(|name| is_w(*c, name))).flat_map(|c| tree.raw(&tree.span(c)).to_vec()).collect()
}

fn child<'t, 'i>(node: Node<'t, 'i>, name: &str) -> Option<Node<'t, 'i>> {
    node.children().find(|c| is_w(*c, name))
}

/// Whether a run shows something in the text: more than its properties and the marks that have no width.
fn has_width(run: Node<'_, '_>) -> bool {
    let empty = ["rPr", "lastRenderedPageBreak", "commentReference", "annotationRef"];
    elements(run).into_iter().any(|c| !empty.iter().any(|name| is_w(c, name)) && !((is_w(c, "t") || is_w(c, "delText")) && bx::direct_text(c).is_empty()))
}

pub(crate) fn run_text(run: Node<'_, '_>) -> String {
    let mut out = String::new();
    for c in elements(run) {
        match local(c) {
            "t" | "delText" => out.push_str(&bx::direct_text(c)),
            "tab" => out.push('\t'),
            "br" | "cr" => out.push('\n'),
            "noBreakHyphen" => out.push('-'),
            "drawing" | "pict" | "object" | "AlternateContent" | "footnoteReference" | "endnoteReference" => out.push('\u{FFFC}'),
            _ => {}
        }
    }
    out
}

/// The topmost text box contents under `node`.
fn boxes<'t, 'i>(node: Node<'t, 'i>, out: &mut Vec<Node<'t, 'i>>) {
    for c in node.children().filter(|c| c.is_element()) {
        if is_w(c, "txbxContent") {
            out.push(c);
        } else {
            boxes(c, out);
        }
    }
}

impl<'t, 'a> Walker<'t, 'a> {
    fn new(tree: &'t Tree<'a>, story: &'static str) -> Self {
        Self { tree, story, open: Vec::new(), changes: Vec::new(), seen: HashSet::new(), fields: whole_field_runs(tree), moving: [None, None], grids: Vec::new() }
    }

    fn track(&self, kind: Kind, element: Node<'_, '_>, detail: &[u8], unit: Option<NodeId>) -> Rc<Track> {
        let author = w_attr(element, "author").unwrap_or_default().to_string();
        let key = format!("{author}\n{}", String::from_utf8_lossy(detail));
        Rc::new(Track { kind, key, author, date: w_attr(element, "date").unwrap_or_default().to_string(), element: element.id(), unit })
    }

    fn change(&mut self, track: &Track, refused: Option<&'static str>) -> usize {
        self.changes.push(Change {
            id: String::new(),
            kind: track.kind,
            key: track.key.clone(),
            author: track.author.clone(),
            date: track.date.clone(),
            story: self.story,
            text: String::new(),
            pieces: Vec::new(),
            copy_start: None,
            grids: Vec::new(),
            refused: refused.or(track.kind.refused()),
        });
        self.changes.len() - 1
    }

    fn piece(&mut self, index: usize, piece: Piece) {
        if self.seen.insert((index, piece)) {
            self.changes[index].pieces.push(piece);
        }
    }

    /// A character of the story (or the text of a run) under the revision elements `tracks`.
    fn unit(&mut self, node: Node<'_, '_>, text: &str, tracks: &[Rc<Track>]) {
        let changes = &self.changes;
        self.open.retain(|index| tracks.iter().any(|t| t.kind == changes[*index].kind && t.key == changes[*index].key));
        let deleted = tracks.iter().any(|t| matches!(t.kind, Kind::Deletion | Kind::MovedFrom));
        let mut told: Vec<usize> = Vec::new();
        for track in tracks {
            let found = self.open.iter().copied().find(|index| self.changes[*index].kind == track.kind && self.changes[*index].key == track.key);
            let index = found.unwrap_or_else(|| {
                let index = self.change(track, None);
                self.open.push(index);
                index
            });
            self.piece(index, Piece { element: track.element, unit: track.unit.unwrap_or(node.id()) });
            if !(told.contains(&index) || track.kind == Kind::Insertion && deleted) {
                self.changes[index].text.push_str(text);
                told.push(index);
            }
        }
    }

    /// A revision element that is a change by itself.
    fn single(&mut self, kind: Kind, element: Node<'_, '_>, unit: Node<'_, '_>, refused: Option<&'static str>) -> usize {
        let track = self.track(kind, element, b"", None);
        let index = self.change(&track, refused);
        self.piece(index, Piece { element: element.id(), unit: unit.id() });
        index
    }

    fn blocks(&mut self, container: Node<'_, '_>, tracks: &[Rc<Track>]) {
        let kids = elements(container);
        let last_paragraph = kids.iter().rposition(|k| is_w(*k, "p"));
        for (index, node) in kids.iter().copied().enumerate() {
            match local(node) {
                "p" => self.paragraph(node, if is_w(container, "tc") && Some(index) == last_paragraph { "\t" } else { "\n" }, tracks),
                "tbl" => self.table(node, tracks),
                "sectPr" => self.section(node),
                "sdt" => {
                    if let Some(content) = child(node, "sdtContent") {
                        self.blocks(content, tracks);
                    }
                }
                "customXml" => self.blocks(node, tracks),
                "ins" | "del" | "moveFrom" | "moveTo" => {
                    self.single(Kind::Other, node, node, None);
                }
                _ => self.range_mark(node),
            }
        }
    }

    /// Notes which move the text after `node` belongs to; a custom XML mark is a change that is not resolved.
    fn range_mark(&mut self, node: Node<'_, '_>) {
        match local(node) {
            "moveFromRangeStart" => self.moving[0] = w_attr(node, "name").map(str::to_string),
            "moveToRangeStart" => self.moving[1] = w_attr(node, "name").map(str::to_string),
            "moveFromRangeEnd" => self.moving[0] = None,
            "moveToRangeEnd" => self.moving[1] = None,
            name if is_revision(node) && name.starts_with("customXml") && !name.ends_with("End") => {
                self.single(Kind::Other, node, node, None);
            }
            _ => {}
        }
    }

    fn section(&mut self, sect: Node<'_, '_>) {
        if let Some(change) = child(sect, "sectPrChange") {
            self.single(Kind::SectionFormat, change, sect, None);
        }
    }

    /// The tracks of a run or a mark with the insertion, deletion or move `node` added. In an inserted or deleted row its own
    /// author's changes are the row's, and another author's show only once the row's change is resolved.
    fn with_change(&self, tracks: &[Rc<Track>], node: Node<'_, '_>, unit: Option<NodeId>) -> Vec<Rc<Track>> {
        let kind = match local(node) {
            "ins" => Kind::Insertion,
            "del" => Kind::Deletion,
            "moveFrom" => Kind::MovedFrom,
            _ => Kind::MovedTo,
        };
        let name = match kind {
            Kind::MovedFrom => self.moving[0].clone(),
            Kind::MovedTo => self.moving[1].clone(),
            _ => None,
        };
        let track = self.track(kind, node, name.unwrap_or_default().as_bytes(), unit);
        let mut out = tracks.to_vec();
        if !tracks.iter().any(|t| t.kind == kind && t.key != track.key) {
            out.push(track);
        }
        out
    }

    fn paragraph(&mut self, p: Node<'_, '_>, mark_text: &str, outer: &[Rc<Track>]) {
        let ppr = child(p, "pPr");
        let mut tracks = outer.to_vec();
        if let Some((ppr, change)) = ppr.and_then(|ppr| Some((ppr, child(ppr, "pPrChange")?))) {
            let old = child(change, "pPr").map(|old| properties_key(self.tree, old)).unwrap_or_default();
            let detail = [properties_key(self.tree, ppr), b"\n".to_vec(), old].concat();
            tracks.push(self.track(Kind::ParagraphFormat, change, &detail, Some(p.id())));
        }
        for node in elements(p).into_iter().filter(|c| !is_w(*c, "pPr")) {
            self.inline(node, &tracks);
        }
        if let Some(rpr) = ppr.and_then(|ppr| child(ppr, "rPr")) {
            for mark in elements(rpr).into_iter().filter(|c| ["ins", "del", "moveFrom", "moveTo"].iter().any(|name| is_w(*c, name))) {
                // The mark of a moved paragraph stands before the range mark that names its move.
                if is_w(mark, "moveFrom") || is_w(mark, "moveTo") {
                    let side = usize::from(is_w(mark, "moveTo"));
                    let start = if side == 0 { "moveFromRangeStart" } else { "moveToRangeStart" };
                    if self.moving[side].is_none() {
                        self.moving[side] = elements(p).into_iter().rfind(|c| is_w(*c, start)).and_then(|c| w_attr(c, "name")).map(str::to_string);
                        tracks = self.with_change(&tracks, mark, Some(p.id()));
                        self.moving[side] = None;
                        continue;
                    }
                }
                tracks = self.with_change(&tracks, mark, Some(p.id()));
            }
            if let Some(track) = self.format_track(rpr, Some(p.id())) {
                tracks.push(track);
            }
        }
        self.unit(p, mark_text, &tracks);
        if let Some(ppr) = ppr {
            if let Some(sect) = child(ppr, "sectPr") {
                self.section(sect);
            }
            for change in child(ppr, "numPr").into_iter().flat_map(elements).filter(|c| is_revision(*c)) {
                self.single(Kind::Numbering, change, p, None);
            }
        }
    }

    fn format_track(&self, rpr: Node<'_, '_>, unit: Option<NodeId>) -> Option<Rc<Track>> {
        let change = child(rpr, "rPrChange")?;
        let old = child(change, "rPr").map(|old| properties_key(self.tree, old)).unwrap_or_default();
        Some(self.track(Kind::Format, change, &[properties_key(self.tree, rpr), b"\n".to_vec(), old].concat(), unit))
    }

    fn inline(&mut self, node: Node<'_, '_>, tracks: &[Rc<Track>]) {
        if node.tag_name().namespace() == Some(NS_M) {
            for change in node.descendants().filter(|d| is_revision(*d)) {
                self.single(Kind::Other, change, node, Some("a tracked change inside an equation"));
            }
            self.unit(node, "\u{FFFC}", tracks);
            return;
        }
        match local(node) {
            "r" => self.run(node, tracks),
            "ins" | "del" | "moveFrom" | "moveTo" => {
                let tracks = self.with_change(tracks, node, None);
                for c in elements(node) {
                    self.inline(c, &tracks);
                }
            }
            // Word keeps a link and a simple field as field characters around their runs, which the changes inside do not hold.
            "hyperlink" | "fldSimple" => {
                self.unit(node, "", tracks);
                for c in elements(node) {
                    self.inline(c, tracks);
                }
                self.unit(node, "", tracks);
            }
            "sdt" => {
                for c in child(node, "sdtContent").into_iter().flat_map(elements) {
                    self.inline(c, tracks);
                }
            }
            "smartTag" | "customXml" | "dir" | "bdo" => {
                for c in elements(node) {
                    self.inline(c, tracks);
                }
            }
            _ => self.range_mark(node),
        }
    }

    fn run(&mut self, run: Node<'_, '_>, tracks: &[Rc<Track>]) {
        let mut tracks = tracks.to_vec();
        if let Some(element) = self.fields.get(&run.id()).and_then(|id| self.tree.doc.get_node(*id)) {
            tracks = self.with_change(&tracks, element, None);
        }
        if has_width(run) {
            if let Some(track) = child(run, "rPr").and_then(|rpr| self.format_track(rpr, None)) {
                tracks.push(track);
            }
            self.unit(run, &run_text(run), &tracks);
        }
        self.text_boxes(run);
    }

    /// The text boxes of a run. Word writes a drawn box twice, for itself and for older readers (`mc:Fallback`): the two copies hold
    /// the same changes, which are listed once and resolved in both.
    fn text_boxes(&mut self, run: Node<'_, '_>) {
        let (open, story, moving) = (std::mem::take(&mut self.open), self.story, std::mem::take(&mut self.moving));
        self.story = "text_box";
        for node in run.children().filter(|c| c.is_element()) {
            let (mut first, mut second) = (Vec::new(), Vec::new());
            if is_ns(node, NS_MC, "AlternateContent") {
                for branch in elements(node) {
                    boxes(branch, if is_ns(branch, NS_MC, "Choice") && first.is_empty() { &mut first } else { &mut second });
                }
                if first.is_empty() {
                    std::mem::swap(&mut first, &mut second);
                }
            } else {
                boxes(node, &mut first);
            }
            let start = self.changes.len();
            for content in first {
                self.open.clear();
                self.blocks(content, &[]);
            }
            let listed = self.changes.len();
            for content in second {
                self.open.clear();
                self.blocks(content, &[]);
            }
            let copies = self.changes.split_off(listed);
            self.open.clear();
            self.seen.retain(|(index, _)| *index < listed);
            if copies.is_empty() && listed == start {
                continue;
            }
            let same = copies.len() == listed - start && copies.iter().zip(&self.changes[start..]).all(|(a, b)| a.kind == b.kind && a.key == b.key && a.text == b.text);
            for (offset, copy) in copies.into_iter().enumerate() {
                if same {
                    let change = &mut self.changes[start + offset];
                    change.copy_start = Some(change.pieces.len());
                    change.pieces.extend(copy.pieces);
                }
            }
            if !same && self.changes.len() > start && is_ns(node, NS_MC, "AlternateContent") {
                for change in &mut self.changes[start..] {
                    change.refused = Some("a change in a text box whose two stored copies differ");
                }
            }
        }
        (self.open, self.story, self.moving) = (open, story, moving);
    }

    fn table(&mut self, tbl: Node<'_, '_>, outer: &[Rc<Track>]) {
        const NOT_LISTED: &str = "a change of a whole table's formatting or columns (only Accept All and Reject All resolve it)";
        // Word omits tblPrChange from Revisions (T12, H12). Keep the XML for Accept/Reject All.
        if let Some(change) = child(tbl, "tblGrid").and_then(|h| child(h, "tblGridChange")) {
            // The former columns fit the former cells only: they go with the change that restores all of them.
            match self.only_change_of_rows(tbl) {
                Some(author) => self.grids.push((format!("{author}\n"), tbl.id(), change.id())),
                None => {
                    self.single(Kind::TableFormat, change, tbl, Some(NOT_LISTED));
                }
            }
        }
        // The cell changes of the row above, by column: the same change in the same column goes on.
        let mut above: BTreeMap<usize, usize> = BTreeMap::new();
        self.rows(tbl, outer, &mut above);
    }

    /// The author of the row and cell formatting changes of `tbl` when they are its only changes of rows and cells, stand in rows
    /// that follow each other and so are one change.
    fn only_change_of_rows(&self, tbl: Node<'_, '_>) -> Option<String> {
        let own = |node: Node<'_, '_>| node.ancestors().find(|a| is_w(*a, "tbl")) == Some(tbl);
        let mut rows = Vec::new();
        for tr in tbl.descendants().filter(|d| is_w(*d, "tr") && own(*d)) {
            let marks = tr.descendants().filter(|d| own(*d) && is_revision(*d) && d.parent().is_some_and(|p| ["trPr", "tcPr", "tblPrEx"].iter().any(|n| is_w(p, n))));
            let marks: Vec<_> = marks.collect();
            if marks.iter().any(|m| !ROW_FORMATS.iter().any(|(_, name)| is_w(*m, name))) {
                return None;
            }
            rows.push(marks);
        }
        let first = rows.iter().position(|marks| !marks.is_empty())?;
        let last = rows.iter().rposition(|marks| !marks.is_empty())?;
        let author = w_attr(rows[first][0], "author").unwrap_or_default();
        let one = rows[first..=last].iter().all(|marks| !marks.is_empty() && marks.iter().all(|m| w_attr(*m, "author").unwrap_or_default() == author));
        one.then(|| author.to_string())
    }

    fn rows(&mut self, container: Node<'_, '_>, outer: &[Rc<Track>], above: &mut BTreeMap<usize, usize>) {
        for node in elements(container) {
            match local(node) {
                "tr" => *above = self.row(node, outer, above),
                "sdt" => {
                    if let Some(content) = child(node, "sdtContent") {
                        self.rows(content, outer, above);
                    }
                }
                "customXml" => self.rows(node, outer, above),
                _ => self.range_mark(node),
            }
        }
    }

    fn row(&mut self, tr: Node<'_, '_>, outer: &[Rc<Track>], above: &BTreeMap<usize, usize>) -> BTreeMap<usize, usize> {
        let mut tracks = outer.to_vec();
        let trpr = child(tr, "trPr");
        for mark in trpr.into_iter().flat_map(elements).filter(|c| is_w(*c, "ins") || is_w(*c, "del")) {
            tracks = self.with_change(&tracks, mark, Some(tr.id()));
        }
        let mut cells = Vec::new();
        collect_cells(tr, &mut cells);
        // The formatting of a row and of its cells is one change (G19, H10), which takes every record of it.
        for holder in std::iter::once(tr).chain(cells.iter().copied()) {
            for change in ROW_FORMATS.iter().filter_map(|(properties, name)| child(holder, properties).and_then(|h| child(h, name))) {
                tracks.push(self.track(Kind::TableFormat, change, b"", Some(tr.id())));
            }
        }
        let mut here = BTreeMap::new();
        let mut column = 0;
        for tc in cells {
            let tcpr = child(tc, "tcPr");
            self.blocks(tc, &tracks);
            let mark = tcpr.into_iter().flat_map(elements).find(|c| is_w(*c, "cellIns") || is_w(*c, "cellDel"));
            if let Some(mark) = mark {
                let (kind, inner) = if is_w(mark, "cellIns") { (Kind::CellInsertion, "ins") } else { (Kind::CellDeletion, "del") };
                let track = self.track(kind, mark, b"", None);
                let index = match above.get(&column).filter(|index| self.changes[**index].kind == kind && self.changes[**index].key == track.key) {
                    Some(index) => *index,
                    None => self.change(&track, None),
                };
                here.insert(column, index);
                self.piece(index, Piece { element: mark.id(), unit: tc.id() });
                let author = w_attr(mark, "author");
                for element in tc.descendants().filter(|d| is_w(*d, inner) && w_attr(*d, "author") == author) {
                    self.piece(index, Piece { element: element.id(), unit: tc.id() });
                }
                let paragraph = |p: Node<'_, '_>| p.descendants().filter(|d| is_w(*d, "r")).map(run_text).collect::<String>();
                let text = elements(tc).into_iter().filter(|c| is_w(*c, "p")).map(paragraph).collect::<Vec<_>>().join("\n");
                self.changes[index].text.push_str(&text);
                self.changes[index].text.push('\t');
            }
            if let Some(merge) = tcpr.and_then(|tcpr| child(tcpr, "cellMerge")) {
                self.single(Kind::Other, merge, tc, Some("a tracked cell merge"));
            }
            column += tcpr.and_then(|tcpr| child(tcpr, "gridSpan")).and_then(|s| w_attr(s, "val")).and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).max(1);
        }
        self.unit(tr, "\n", &tracks);
        here
    }
}

/// The properties of a row and of a cell, and the element each records its former value in.
const ROW_FORMATS: [(&str, &str); 3] = [("trPr", "trPrChange"), ("tblPrEx", "tblPrExChange"), ("tcPr", "tcPrChange")];

/// The cells of a row, those in content controls too.
fn collect_cells<'t, 'i>(node: Node<'t, 'i>, out: &mut Vec<Node<'t, 'i>>) {
    for c in elements(node) {
        match local(c) {
            "tc" => out.push(c),
            "sdt" | "sdtContent" | "customXml" => collect_cells(c, out),
            _ => {}
        }
    }
}

/// The run-level insertion or deletion that holds `run`.
fn holding_change<'t, 'i>(run: Node<'t, 'i>) -> Option<Node<'t, 'i>> {
    run.ancestors().skip(1).take_while(|a| !is_w(*a, "p")).find(|a| is_w(*a, "ins") || is_w(*a, "del"))
}

/// The unmarked field-character runs of the fields that one author's insertion or deletion otherwise holds whole: Word lists such a
/// field with its separator as part of the change (G12).
fn whole_field_runs(tree: &Tree<'_>) -> HashMap<NodeId, NodeId> {
    struct Open<'t, 'i> {
        start: Option<Node<'t, 'i>>,
        whole: bool,
        unmarked: Vec<NodeId>,
    }
    let mut out = HashMap::new();
    let mut open: Vec<Open<'_, '_>> = Vec::new();
    let same = |a: Node<'_, '_>, b: Node<'_, '_>| local(a) == local(b) && w_attr(a, "author") == w_attr(b, "author");
    for run in tree.root().descendants().filter(|n| is_w(*n, "r")) {
        let holder = holding_change(run);
        let kids: Vec<Node<'_, '_>> = elements(run).into_iter().filter(|c| !is_w(*c, "rPr")).collect();
        let kind = match kids.as_slice() {
            [one] if is_w(*one, "fldChar") => w_attr(*one, "fldCharType"),
            _ => None,
        };
        if kind == Some("begin") {
            open.push(Open { start: holder, whole: true, unmarked: Vec::new() });
        }
        for field in open.iter_mut() {
            match (holder, field.start) {
                (Some(holder), Some(start)) if same(holder, start) => {}
                (None, Some(_)) if kind.is_some() => field.unmarked.push(run.id()),
                _ => field.whole = false,
            }
        }
        if kind == Some("end") {
            if let Some(field) = open.pop() {
                if let (Some(start), true, Some(_)) = (field.start, field.whole, holder) {
                    out.extend(field.unmarked.into_iter().map(|id| (id, start.id())));
                }
            }
        }
    }
    out
}

/// The changes of the part `part` of a package, in document order, without their ids.
fn changes_of(tree: &Tree<'_>, part_kind: &str) -> Vec<Change> {
    let root = tree.root();
    let story = match part_kind {
        "hdr" => "header",
        "ftr" => "footer",
        "footnotes" => "footnote",
        "endnotes" => "endnote",
        "comments" => "comment",
        _ => "body",
    };
    let mut walker = Walker::new(tree, story);
    let containers = match part_kind {
        "document" => elements(root).into_iter().filter(|c| is_w(*c, "body")).collect(),
        "footnotes" | "endnotes" | "comments" => elements(root),
        _ => vec![root],
    };
    for container in containers {
        walker.open.clear();
        walker.moving = [None, None];
        walker.blocks(container, &[]);
    }
    let mut changes = walker.changes;
    for (key, table, grid) in walker.grids {
        let holds = |piece: &Piece| tree.doc.get_node(piece.unit).is_some_and(|row| row.ancestors().find(|a| is_w(*a, "tbl")).is_some_and(|t| t.id() == table));
        if let Some(change) = changes.iter_mut().find(|c| c.kind == Kind::TableFormat && c.key == key && c.refused.is_none() && c.pieces.iter().any(holds)) {
            change.grids.push(grid);
        }
    }
    changes
}

/// The changes of every story part of `package`, by part, with their ids: the part's name without its folder and extension, a
/// colon and the `w:id` of the change's first element, and `~2`, `~3` ... for a further one with the same id.
fn all_changes(package: &Package, doc_part: &str) -> DltResult<Vec<(String, Vec<Change>)>> {
    let mut out = Vec::new();
    let mut taken: BTreeMap<String, usize> = BTreeMap::new();
    for name in review::story_parts(package, doc_part)? {
        let tree = Tree::parse(package.part(&name)?)?;
        if !tree.root().descendants().any(is_revision) {
            continue;
        }
        let kind = local(tree.root());
        let mut changes = changes_of(&tree, kind);
        let stem = name.rsplit('/').next().and_then(|file| file.split('.').next()).unwrap_or_default();
        for (index, change) in changes.iter_mut().enumerate() {
            let number = change.pieces.first().and_then(|p| tree.doc.get_node(p.element)).and_then(|n| w_attr(n, "id").map(str::to_string));
            let id = format!("{stem}:{}", number.unwrap_or_else(|| format!("#{index}")));
            let count = taken.entry(id.clone()).or_default();
            *count += 1;
            change.id = if *count == 1 { id } else { format!("{id}~{count}") };
        }
        out.push((name, changes));
    }
    Ok(out)
}

// ---------------------------------------------------------------- where the changes are in the document's text

/// A paragraph, its id and its projection in visible text or All Markup.
struct LocatedParagraph {
    node: NodeId,
    id: Id,
    text: flow::LogicalParagraph,
}

/// Where a run is in its paragraph.
#[derive(Clone, Copy)]
struct Place {
    /// Index into [`Places::paragraphs`].
    paragraph: usize,
    start: u32,
    end: u32,
    /// The run's index among the paragraph's runs when the paragraph shows its text as text; `None` for an object or a run the
    /// paragraph does not show.
    run: Option<usize>,
}

/// Run positions within one projection of a document part.
#[derive(Default)]
struct Places {
    markup: bool,
    paragraphs: Vec<LocatedParagraph>,
    by_node: HashMap<NodeId, usize>,
    runs: HashMap<NodeId, Place>,
}

impl Places {
    /// The places in `document`, which the package was written from (or read into).
    fn new(tree: &Tree<'_>, bytes: &[u8], document: &FlowDocument) -> DltResult<Self> {
        let parsed = crate::verify::read_written(bytes)?;
        let (mut written, mut shown): (Vec<&Paragraph>, Vec<&Paragraph>) = (Vec::new(), Vec::new());
        flow::tree::for_each_paragraph(document, |p| shown.push(p));
        flow::tree::for_each_paragraph(&parsed.document, |p| written.push(p));
        if shown.len() != written.len() {
            return Err(DltError::new(ErrorCode::IntegrityError, "the written document has other paragraphs than the document"));
        }
        let mut places = Self::default();
        // The element children of the paragraphs' ancestors, counted once: the body has as many as the document has blocks.
        let mut kids: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
        let mut node_at = |path: &[usize]| {
            path.iter().try_fold(tree.root(), |at, index| {
                let kids = kids.entry(at.id()).or_insert_with(|| elements(at).iter().map(Node::id).collect());
                tree.doc.get_node(*kids.get(*index)?)
            })
        };
        for (p, shown) in written.into_iter().zip(shown) {
            let Some(node) = model::element_path(parsed.records.get(&p.id)).and_then(|path| node_at(path)) else { continue };
            let index = places.paragraphs.len();
            let text = flow::LogicalParagraph::new(p);
            if text.text != flow::logical_text(shown) {
                return Err(DltError::new(ErrorCode::IntegrityError, "a written paragraph has other text than the document's"));
            }
            places.read(index, node, p, &parsed.records, &text);
            places.by_node.insert(node.id(), index);
            places.paragraphs.push(LocatedParagraph { node: node.id(), id: shown.id.clone(), text });
        }
        Ok(places)
    }

    /// Only the body has Flow paragraph ids. Other stories get part-local addresses for navigation.
    fn markup(tree: &Tree<'_>, part: &str, body: Option<&Self>) -> Self {
        let mut places = Self { markup: true, ..Self::default() };
        if let Some(body) = body {
            for p in &body.paragraphs {
                if let Some(node) = tree.doc.get_node(p.node) {
                    places.read_markup(node, format!("markup:{}", p.id));
                }
            }
        } else {
            let main = is_w(tree.root(), "document");
            for (i, node) in tree.root().descendants().filter(|n| is_w(*n, "p")).enumerate() {
                if !main || node.ancestors().any(|a| is_w(a, "txbxContent")) {
                    places.read_markup(node, format!("{part}#p{i}"));
                }
            }
        }
        places
    }

    /// All Markup keeps deleted runs in XML order, including in a cell with no visible text.
    /// A drawing is one object in this paragraph. Its text box has its own story.
    fn read_markup(&mut self, node: Node<'_, '_>, id: String) {
        let paragraph = self.paragraphs.len();
        let runs: Vec<_> = node.descendants().filter(|r| is_w(*r, "r") && r.ancestors().find(|p| is_w(*p, "p")) == Some(node)).collect();
        let projected = runs.iter().map(|r| {
            let mut run = TextRun::new("", run_text(*r));
            run.protected = !elements(*r).iter().all(|c| matches!(local(*c), "rPr" | "t" | "delText" | "tab" | "br" | "cr" | "lastRenderedPageBreak"));
            run
        }).collect();
        let p = Paragraph { id, runs: projected, style_ref: None, format: Default::default() };
        let text = flow::LogicalParagraph::new(&p);
        for (index, run) in runs.into_iter().enumerate() {
            let (start, end) = text.run_range(index);
            self.runs.insert(run.id(), Place { paragraph, start, end, run: (!p.runs[index].protected).then_some(index) });
        }
        self.by_node.insert(node.id(), paragraph);
        self.paragraphs.push(LocatedParagraph { node: node.id(), id: p.id, text });
    }

    fn read(&mut self, paragraph: usize, node: Node<'_, '_>, p: &Paragraph, records: &model::Records, text: &flow::LogicalParagraph) {
        let kids = elements(node);
        let mut placed: BTreeSet<usize> = BTreeSet::new();
        let put = |runs: &mut HashMap<NodeId, Place>, node: Node<'_, '_>, place: Place| {
            for d in node.descendants().filter(|d| is_w(*d, "r")) {
                runs.entry(d.id()).or_insert(place);
            }
        };
        for (index, run) in p.runs.iter().enumerate() {
            let (start, end) = text.run_range(index);
            let Some(Rec::Run { origin: Some(origin), atom, lead, revision, link, .. }) = records.get(&run.id) else { continue };
            for marker in lead {
                if let Some(kid) = kids.get(*marker) {
                    put(&mut self.runs, *kid, Place { paragraph, start, end: start, run: None });
                    placed.insert(*marker);
                }
            }
            let Some(kid) = kids.get(*origin).copied() else { continue };
            placed.insert(*origin);
            let child = revision.as_ref().and_then(model::Revision::source).map(|source| source.child);
            let own = match (link, child) {
                (Some(link), _) => parse::tracked_hyperlink_runs(kid).and_then(|runs| runs.get(*link).map(|(run, _)| *run)),
                (None, Some(child)) if is_w(kid, "ins") => parse::insertion_runs(kid).and_then(|runs| runs.get(child).map(|(run, _)| *run)),
                _ => Some(kid),
            };
            let exact = !atom && !run.protected && own.is_some_and(|own| is_w(own, "r") && parse::is_plain_run(own));
            if let Some(own) = own {
                put(&mut self.runs, own, Place { paragraph, start, end, run: exact.then_some(index) });
            }
        }
        // The children that no run holds: those after the last run.
        for (index, kid) in kids.iter().enumerate() {
            if !placed.contains(&index) {
                put(&mut self.runs, *kid, Place { paragraph, start: text.len(), end: text.len(), run: None });
            }
        }
    }

    /// Where the unit of a piece starts and ends: `(paragraph, grapheme)`, each end in the text. A paragraph mark ends at the start
    /// of the next paragraph.
    fn span(&self, tree: &Tree<'_>, change: &Change, piece: &Piece) -> Option<((usize, u32), (usize, u32))> {
        let unit = tree.doc.get_node(piece.unit)?;
        if let Some(place) = self.runs.get(&piece.unit) {
            return Some(((place.paragraph, place.start), (place.paragraph, place.end)));
        }
        if let Some(index) = self.by_node.get(&piece.unit) {
            let length = self.paragraphs[*index].text.len();
            let start = if change.kind == Kind::ParagraphFormat { 0 } else { length };
            let end = if change.kind == Kind::ParagraphFormat || index + 1 >= self.paragraphs.len() { (*index, length) } else { (index + 1, 0) };
            return Some(((*index, start), end));
        }
        // A row, a cell or a table: its paragraphs.
        let mut inside = unit.descendants().filter_map(|d| self.by_node.get(&d.id()).copied());
        let first = inside.next()?;
        let last = inside.next_back().unwrap_or(first);
        Some(((first, 0), (last, self.paragraphs[last].text.len())))
    }

    fn change_span(&self, tree: &Tree<'_>, change: &Change) -> Option<((usize, u32), (usize, u32))> {
        let pieces = &change.pieces[..change.copy_start.unwrap_or(change.pieces.len())];
        let spans: Vec<_> = pieces.iter().filter_map(|piece| self.span(tree, change, piece)).collect();
        Some((spans.iter().map(|s| s.0).min()?, spans.iter().map(|s| s.1).max()?))
    }
}

/// The value of `docx.revisions` for the package `bytes`, whose body `document` shows: `None` when it holds no tracked change.
pub(crate) fn list(bytes: &[u8], document: &FlowDocument) -> DltResult<Option<Value>> {
    let package = guard::open_input_package(bytes)?;
    let doc_part = write::main_document_part(&package)?;
    let parts = all_changes(&package, &doc_part)?;
    if parts.iter().all(|(_, changes)| changes.is_empty()) {
        return Ok(None);
    }
    let mut out = Vec::new();
    for (name, changes) in &parts {
        let tree = Tree::parse(package.part(name)?)?;
        let body = if *name == doc_part { Places::new(&tree, bytes, document).ok() } else { None };
        let stories = changes.iter().any(|c| c.story != "body").then(|| Places::markup(&tree, name, None));
        let markup = body.as_ref().filter(|_| changes.iter().any(|c| c.kind == Kind::Deletion && c.story == "body"))
            .map(|p| Places::markup(&tree, name, Some(p)));
        for change in changes {
            let mut text: String = change.text.chars().take(LISTED_TEXT).collect();
            if text.len() < change.text.len() {
                text.push('…');
            }
            let mut entry = json!({ "id": change.id, "kind": change.kind.name(), "author": change.author, "date": change.date, "story": change.story, "text": text });
            let places = if change.story == "body" { &body } else { &stories };
            let span = places.as_ref().and_then(|p| Some((p, p.change_span(&tree, change)?)));
            if let (Some((places, (start, end))), Some(map)) = (span, entry.as_object_mut()) {
                let point = |(paragraph, at): (usize, u32)| json!([places.paragraphs[paragraph].id, at]);
                map.insert("paragraph_id".into(), json!(places.paragraphs[start.0].id));
                map.insert("start".into(), point(start));
                map.insert("end".into(), point(end));
                if let Some(markup) = markup.as_ref().filter(|_| change.story == "body") {
                    if let Some((a, b)) = markup.change_span(&tree, change) {
                        map.insert("markup_start".into(), json!([markup.paragraphs[a.0].id, a.1]));
                        map.insert("markup_end".into(), json!([markup.paragraphs[b.0].id, b.1]));
                    }
                }
            }
            if let (Some(reason), Some(map)) = (change.refused, entry.as_object_mut()) {
                map.insert("refused".into(), json!(reason));
            }
            out.push(entry);
        }
    }
    // Word 16 ReviewNextChange, not the order of the package relationships (model §6).
    out.sort_by_key(|entry| match entry["story"].as_str() {
        Some("body") => 0,
        Some("header") => 1,
        Some("footer") => 2,
        Some("text_box") => 3,
        Some("footnote") => 4,
        Some("endnote") => 5,
        _ => 6,
    });
    Ok(Some(Value::Array(out)))
}

/// Keeps the list of changes (`docx.revisions`) of a document in its native state, beside their count (`review::Summary::store`).
pub(crate) fn store(bytes: &[u8], document: &FlowDocument, preserved: &mut BTreeMap<String, Value>) -> DltResult<()> {
    let key = designllm_contracts::DOCX_REVISIONS_KEY;
    let listed = if preserved.contains_key(designllm_contracts::DOCX_REVISION_COUNT_KEY) { list(bytes, document)? } else { None };
    match listed {
        Some(changes) => preserved.insert(key.to_string(), changes),
        None => preserved.remove(key),
    };
    Ok(())
}

// ---------------------------------------------------------------- resolving

/// What a command takes.
pub(crate) enum Target<'t> {
    /// One change of the list, by its id.
    Change(&'t str),
    /// The changes that a selection touches, or the one at a caret (one empty range).
    Selection(&'t [TextRange]),
}

/// The package `bytes`, whose body `document` shows, with the changes of `target` accepted or rejected; and why the touched
/// changes that stay were not resolved.
pub(crate) fn resolve(bytes: &[u8], document: &FlowDocument, target: &Target<'_>, accept: bool) -> DltResult<(Vec<u8>, Vec<String>)> {
    let package = guard::open_input_package(bytes)?;
    let doc_part = write::main_document_part(&package)?;
    let parts = all_changes(&package, &doc_part)?;
    let mut left = Vec::new();
    let mut chosen: BTreeMap<String, Chosen> = BTreeMap::new();
    match target {
        Target::Change(id) => {
            let (name, change) = parts
                .iter()
                .find_map(|(name, changes)| changes.iter().find(|c| c.id == **id).map(|c| (name, c)))
                .ok_or_else(|| not_found(format!("tracked change {id} was not found in the document"), id))?;
            if let Some(reason) = change.refused {
                return Err(refused(&change.id, reason));
            }
            let tree = Tree::parse(package.part(name)?)?;
            let mut taken = Chosen::default();
            take_whole(&tree, change, &mut taken)?;
            chosen.insert(name.clone(), taken);
        }
        Target::Selection(ranges) => {
            let tree = Tree::parse(package.part(&doc_part)?)?;
            let changes = parts.iter().find(|(name, _)| *name == doc_part).map(|(_, changes)| changes.as_slice()).unwrap_or_default();
            let none = || not_found("no tracked change of the document's text is there".to_string(), ranges.first().map_or("", |r| r.paragraph_id.as_str()));
            if changes.is_empty() {
                return Err(none());
            }
            let mut places = Places::new(&tree, bytes, document)?;
            if ranges.first().is_some_and(|r| r.paragraph_id.starts_with("markup:")) {
                places = Places::markup(&tree, &doc_part, Some(&places));
            }
            let taken = match ranges {
                [] => return Err(DltError::invalid("resolve_revision needs revision_id or ranges")),
                [caret] if caret.start == caret.end => {
                    let change = at_caret(&tree, &places, changes, caret)?.ok_or_else(none)?;
                    if let Some(reason) = change.refused {
                        return Err(refused(&change.id, reason));
                    }
                    let mut taken = Chosen::default();
                    take_whole(&tree, change, &mut taken)?;
                    taken
                }
                _ => {
                    let taken = in_selection(&tree, &places, changes, ranges, &mut left)?;
                    if taken.elements.is_empty() {
                        return Err(match left.first() {
                            Some((id, reason)) => refused(id, reason),
                            None => none(),
                        });
                    }
                    taken
                }
            };
            chosen.insert(doc_part.clone(), taken);
        }
    }
    let next_id = review::highest_w_id(&package, &review::story_parts(&package, &doc_part)?)? + 1;
    for part in chosen.values_mut() {
        part.next_id = next_id;
    }
    let bytes = review::rewrite(package, &doc_part, accept, Some(&chosen))?;
    Ok((bytes, left.into_iter().map(|(id, reason)| format!("tracked change {id} stays: {reason}")).collect()))
}

fn not_found(message: String, id: &str) -> DltError {
    let mut error = DltError::new(ErrorCode::NotFound, message);
    error.affected_ids = vec![id.to_string()];
    error
}

fn refused(id: &str, reason: &str) -> DltError {
    let mut error = review::refusal(reason.to_string());
    error.affected_ids = vec![id.to_string()];
    error
}

/// Adds the whole of `change` to `taken`: its elements and, for a move, those of its other half and the marks of its ranges.
fn take_whole(tree: &Tree<'_>, change: &Change, taken: &mut Chosen) -> DltResult<()> {
    if !matches!(change.kind, Kind::MovedFrom | Kind::MovedTo) {
        taken.elements.extend(change.pieces.iter().map(|p| p.element).chain(change.grids.iter().copied()));
        return Ok(());
    }
    // Word resolves both halves with either (G18, H06). The halves carry one name, on the starts of their ranges.
    let name = change.key.split_once('\n').map(|(_, name)| name).unwrap_or_default();
    let halves = |kind: Kind| changes_of(tree, local(tree.root())).into_iter().filter(move |c| c.kind == kind && c.key == change.key).collect::<Vec<_>>();
    let (from, to) = (halves(Kind::MovedFrom), halves(Kind::MovedTo));
    if name.is_empty() || from.is_empty() || to.is_empty() {
        return Err(refused(&change.id, "a move without its other half in the same part"));
    }
    taken.elements.extend(from.iter().chain(&to).flat_map(|c| &c.pieces).map(|p| p.element));
    for (start, end) in [("moveFromRangeStart", "moveFromRangeEnd"), ("moveToRangeStart", "moveToRangeEnd")] {
        let starts: Vec<Node<'_, '_>> = tree.root().descendants().filter(|n| is_move_range(*n) && is_w(*n, start) && w_attr(*n, "name") == Some(name)).collect();
        let ids: BTreeSet<&str> = starts.iter().filter_map(|n| w_attr(*n, "id")).collect();
        taken.elements.extend(starts.iter().map(|n| n.id()));
        taken.elements.extend(tree.root().descendants().filter(|n| is_w(*n, end) && w_attr(*n, "id").is_some_and(|id| ids.contains(id))).map(|n| n.id()));
    }
    Ok(())
}

/// The change of the character after the caret (Word: at the end of the last character of a change the command is off). Of a deletion
/// inside an insertion the deletion, else the insertion or move, then formatting, then the change of a cell, a row or a paragraph.
fn at_caret<'c>(tree: &Tree<'_>, places: &Places, changes: &'c [Change], caret: &TextRange) -> DltResult<Option<&'c Change>> {
    let paragraph = places.paragraph(&caret.paragraph_id)?;
    let text = &places.paragraphs[paragraph].text;
    text.check_range(caret.start, caret.end)?;
    let at = caret.start;
    let mut best: Option<(u32, usize)> = None;
    for (index, change) in changes.iter().enumerate().filter(|(_, c)| c.story == "body") {
        for piece in &change.pieces {
            let rank = if let Some(place) = places.runs.get(&piece.unit).filter(|place| place.paragraph == paragraph) {
                let deletion = matches!(change.kind, Kind::Deletion | Kind::MovedFrom);
                match () {
                    () if place.start == place.end && place.start == at && deletion => 0,
                    () if place.start <= at && at < place.end.max(place.start + 1) => 1 + u32::from(!deletion) + u32::from(change.kind == Kind::Format),
                    () => continue,
                }
            } else if places.by_node.get(&piece.unit) == Some(&paragraph) {
                match change.kind {
                    Kind::ParagraphFormat => 8,
                    _ if at == text.len() => 4 + u32::from(change.kind == Kind::Format),
                    _ => continue,
                }
            } else {
                let inside = tree.doc.get_node(piece.unit).is_some_and(|unit| unit.descendants().any(|d| d.id() == places.paragraphs[paragraph].node));
                match change.kind {
                    _ if !inside => continue,
                    Kind::Insertion | Kind::Deletion => 6,
                    Kind::CellInsertion | Kind::CellDeletion => 7,
                    Kind::SectionFormat => continue,
                    _ => 9,
                }
            };
            if best.is_none_or(|(found, _)| rank < found) {
                best = Some((rank, index));
            }
        }
    }
    Ok(best.map(|(_, index)| &changes[index]))
}

impl Places {
    fn paragraph(&self, id: &str) -> DltResult<usize> {
        self.paragraphs.iter().position(|p| p.id == id).ok_or_else(|| not_found(format!("paragraph {id} was not found in the document's body"), id))
    }
}

/// What a selection takes of `changes`; the changes it touches that are not resolved go to `left` with the reason.
fn in_selection<'c>(tree: &Tree<'_>, places: &Places, changes: &'c [Change], ranges: &[TextRange], left: &mut Vec<(String, &'c str)>) -> DltResult<Chosen> {
    // The selected graphemes of each paragraph, the selected bytes of each of its runs, and the selected paragraph marks.
    let mut selected: Vec<(usize, u32, u32)> = Vec::new();
    let mut bytes: HashMap<(usize, usize), Vec<Range<usize>>> = HashMap::new();
    for range in ranges {
        let paragraph = places.paragraph(&range.paragraph_id)?;
        let text = &places.paragraphs[paragraph].text;
        for span in text.all_spans(range.start, range.end)? {
            bytes.entry((paragraph, span.run)).or_default().push(span.bytes);
        }
        selected.push((paragraph, range.start, range.end));
    }
    selected.sort_unstable();
    // Overlapping selections must not duplicate text or make a partial run look complete.
    for spans in bytes.values_mut() {
        spans.sort_unstable_by_key(|s| s.start);
        spans.dedup_by(|next, prev| {
            if next.start > prev.end {
                return false;
            }
            prev.end = prev.end.max(next.end);
            true
        });
    }
    let marks: BTreeSet<usize> =
        selected.windows(2).filter(|w| w[0].0 + 1 == w[1].0 && w[0].2 == places.paragraphs[w[0].0].text.len() && w[1].1 == 0).map(|w| w[0].0).collect();
    // All Markup can select through a hidden deletion (T02). Its end and the position before it
    // coincide in visible text. An additional empty range at that end includes the deleted text.
    let deleted_end = |paragraph, at| {
        selected.contains(&(paragraph, at, at)) && selected.iter().any(|&(p, start, end)| p == paragraph && start < at && end == at)
    };
    // A change without width counts when the selection goes on at both of its sides: inside it, over the paragraph mark beside it, or
    // at an edge of a paragraph that is selected whole.
    let holds_point = |paragraph: usize, at: u32| {
        let length = places.paragraphs[paragraph].text.len();
        selected.iter().any(|(p, start, end)| {
            let whole = (*start, *end) == (0, length);
            let before = *start < at || at == 0 && *start == 0 && (whole || paragraph > 0 && marks.contains(&(paragraph - 1)));
            let after = at < *end || at == length && *end == length && (whole || marks.contains(&paragraph));
            *p == paragraph && before && after
        })
    };
    let touched_paragraphs: BTreeSet<usize> = selected.iter().filter(|(p, start, end)| start < end || marks.contains(p) || *p > 0 && marks.contains(&(p - 1))).map(|(p, _, _)| *p).collect();
    // A row or a cell is selected when the selection reaches over more than one cell of the table.
    let cell_of = |paragraph: usize| {
        let node = tree.doc.get_node(places.paragraphs[paragraph].node)?;
        node.ancestors().find(|a| is_w(*a, "tc"))
    };
    let selected_cells: Vec<NodeId> = {
        let mut cells: Vec<Node<'_, '_>> = touched_paragraphs.iter().filter_map(|p| cell_of(*p)).collect();
        cells.dedup();
        let alone = cells.len() == 1 && touched_paragraphs.iter().all(|p| cell_of(*p).is_some());
        if alone { Vec::new() } else { cells.iter().map(|c| c.id()).collect() }
    };
    let mut taken = Chosen::default();
    let mut insertions: HashSet<NodeId> = HashSet::new();
    // The rows and cells taken: the text changes of the same change inside them go with them.
    let mut holders: HashSet<NodeId> = HashSet::new();
    for change in changes.iter().filter(|c| c.story == "body") {
        let mut touched = false;
        for piece in &change.pieces {
            let place = places.runs.get(&piece.unit).copied();
            let covered = match place {
                Some(place) => match change.kind {
                    Kind::Deletion if place.start == place.end && deleted_end(place.paragraph, place.start) => true,
                    _ if place.start == place.end => holds_point(place.paragraph, place.start),
                    _ => selected.iter().any(|(p, start, end)| *p == place.paragraph && *start < place.end && place.start < *end),
                },
                None => match places.by_node.get(&piece.unit) {
                    Some(paragraph) if change.kind == Kind::ParagraphFormat => touched_paragraphs.contains(paragraph),
                    Some(paragraph) => marks.contains(paragraph),
                    None => tree.doc.get_node(piece.unit).is_some_and(|unit| !is_w(unit, "sectPr") && unit.descendants().any(|d| selected_cells.contains(&d.id()))),
                },
            };
            if !covered {
                continue;
            }
            // T18: a deleted run alone selects the inner deletion. The outer insertion needs its own selected text.
            if places.markup && change.kind == Kind::Insertion
                && tree.doc.get_node(piece.unit).and_then(holding_change).is_some_and(|holder| is_w(holder, "del"))
            {
                continue;
            }
            touched = true;
            if change.refused.is_some() {
                break;
            }
            if matches!(change.kind, Kind::MovedFrom | Kind::MovedTo) {
                take_whole(tree, change, &mut taken)?;
                break;
            }
            // A deletion inside an insertion that this selection takes goes the insertion's way (T18).
            let element = tree.doc.get_node(piece.element);
            if change.kind == Kind::Deletion && element.is_some_and(|e| e.ancestors().skip(1).any(|a| insertions.contains(&a.id()))) {
                continue;
            }
            if change.kind == Kind::Insertion {
                insertions.insert(piece.element);
            }
            taken.elements.insert(piece.element);
            // The selected text of a run that the paragraph shows as text; any other run is taken whole.
            if let Some(place) = place.filter(|_| matches!(change.kind, Kind::Insertion | Kind::Format) || places.markup && change.kind == Kind::Deletion) {
                let ranges = match place.run {
                    Some(run) => bytes.get(&(place.paragraph, run)).cloned().unwrap_or_default(),
                    None => std::iter::once(0..tree.doc.get_node(piece.unit).map_or(0, |run| run_text(run).len())).collect(),
                };
                taken.parts.insert(piece.unit, ranges);
                taken.partly.insert(piece.element);
            } else if place.is_none() && !places.by_node.contains_key(&piece.unit) {
                holders.insert(piece.unit);
            }
        }
        if touched {
            if let Some(reason) = change.refused {
                left.push((change.id.clone(), reason));
            }
        }
        for piece in change.pieces.iter().filter(|_| !holders.is_empty()) {
            let held = tree.doc.get_node(piece.element).is_some_and(|e| e.ancestors().any(|a| holders.contains(&a.id())));
            if held {
                taken.elements.insert(piece.element);
                taken.partly.remove(&piece.element);
            }
        }
        holders.clear();
        if !change.grids.is_empty() && change.pieces.iter().all(|piece| taken.elements.contains(&piece.element)) {
            taken.elements.extend(change.grids.iter().copied());
        }
    }
    settle(tree, &mut taken);
    Ok(taken)
}

/// Turns the elements of `taken` whose every run is selected to its ends into elements taken whole.
fn settle(tree: &Tree<'_>, taken: &mut Chosen) {
    let whole: Vec<NodeId> = taken
        .partly
        .iter()
        .copied()
        .filter(|id| {
            let Some(element) = tree.doc.get_node(*id) else { return false };
            let runs: Vec<Node<'_, '_>> = if is_w(element, "ins") || is_w(element, "del") {
                elements(element).into_iter().filter(|n| is_w(*n, "r")).collect()
            } else {
                element.ancestors().find(|a| is_w(*a, "r")).into_iter().collect()
            };
            runs.iter().all(|run| {
                let length = run_text(*run).len();
                match taken.parts.get(&run.id()) {
                    Some(ranges) => length == ranges.iter().map(|r| r.end - r.start).sum::<usize>(),
                    None => !has_width(*run),
                }
            })
        })
        .collect();
    for id in whole {
        taken.partly.remove(&id);
    }
}
