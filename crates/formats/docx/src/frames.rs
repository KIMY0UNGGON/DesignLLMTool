//! The paragraph borders and shading (`w:pBdr`, `w:shd` of `w:pPr`) and the character borders and shading (`w:bdr`, `w:shd` of
//! `w:rPr`) of a document for the layout ([`flow::Frames`]), as Word 16 draws them (docs/office/word-borders-model.md).
//!
//! A paragraph takes its own `w:pPr` side by side over its style chain, a run its own `w:rPr` over its character style's chain and
//! its paragraph style's chain. Consecutive paragraphs of one block list (a section, a table cell) with the same borders, shading and
//! left and right indents are one group (B5, B7): the group's first paragraph shows the top border, its last the bottom border, and a
//! paragraph after the first the line between (`w:between`) when there is one; the frame goes on through the space between them.

use crate::engine::{load_original, Original};
use crate::props::ParaProps;
use crate::{guard, model, tree, write};
use designllm_contracts::{Artifact, DltResult, EngineContext, FlowBlock, FlowDocument, Paragraph, EMU_PER_PT};
use designllm_flow as flow;
use roxmltree::Node;
use std::collections::BTreeMap;

/// The sides of a `w:pBdr`, in this order.
const SIDES: [&str; 5] = ["top", "left", "bottom", "right", "between"];

/// One border line: its width and space (EMU) and colour. Every style Word has is drawn as a single line of its width.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    width: i64,
    space: i64,
    color: String,
}

/// The borders and shading a `w:pPr` or `w:rPr` sets: for each side, `Some(None)` when it turns the side off.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Set {
    sides: [Option<Option<Line>>; 5],
    fill: Option<Option<String>>,
}

impl Set {
    /// `self` over `under`, side by side.
    fn over(mut self, under: &Set) -> Set {
        for (side, below) in self.sides.iter_mut().zip(&under.sides) {
            if side.is_none() {
                *side = below.clone();
            }
        }
        if self.fill.is_none() {
            self.fill = under.fill.clone();
        }
        self
    }

    fn resolved(self) -> Frame {
        Frame { sides: self.sides.map(Option::flatten), fill: self.fill.flatten() }
    }
}

/// The borders and shading of a paragraph or run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Frame {
    sides: [Option<Line>; 5],
    fill: Option<String>,
}

impl Frame {
    fn is_empty(&self) -> bool {
        self.fill.is_none() && self.sides.iter().all(Option::is_none)
    }
}

/// `#RRGGBB` of a `w:color` or `w:fill` value; `auto` is `None`.
fn hex(value: Option<&str>) -> Option<String> {
    let value = value?;
    (value.len() == 6 && value.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!("#{}", value.to_ascii_uppercase()))
}

/// The line of a border element (`w:top`, `w:bdr`, ...): `None` for `nil` and `none`. `w:sz` is in eighths of a point (Word keeps
/// 2 to 96), `w:space` in points; `auto` is black.
fn line(node: Node<'_, '_>) -> Option<Line> {
    let val = tree::w_attr(node, "val").unwrap_or("nil");
    if matches!(val, "nil" | "none") {
        return None;
    }
    let size: i64 = tree::w_attr(node, "sz").and_then(|v| v.parse().ok()).unwrap_or(4);
    let space: i64 = tree::w_attr(node, "space").and_then(|v| v.parse().ok()).unwrap_or(0);
    Some(Line {
        width: size.clamp(2, 96) * EMU_PER_PT / 8,
        space: space.clamp(0, 31) * EMU_PER_PT,
        color: hex(tree::w_attr(node, "color")).unwrap_or_else(|| "#000000".into()),
    })
}

/// The colour a `w:shd` paints: its fill, or for a solid pattern its pattern colour; `None` for none.
fn shading(node: Node<'_, '_>) -> Option<String> {
    match tree::w_attr(node, "val") {
        Some("nil") => None,
        Some("solid") => Some(hex(tree::w_attr(node, "color")).unwrap_or_else(|| "#000000".into())),
        _ => hex(tree::w_attr(node, "fill")),
    }
}

/// What the `w:pPr` (`paragraph`) or `w:rPr` sets.
fn set_of(props: Option<Node<'_, '_>>, paragraph: bool) -> Set {
    let mut out = Set::default();
    let Some(props) = props else { return out };
    for child in tree::elements(props) {
        if tree::is_w(child, "shd") {
            out.fill = Some(shading(child));
        } else if paragraph && tree::is_w(child, "pBdr") {
            for side in tree::elements(child) {
                if let Some(k) = SIDES.iter().position(|name| tree::is_w(side, name)) {
                    out.sides[k] = Some(line(side));
                }
            }
        } else if !paragraph && tree::is_w(child, "bdr") {
            // A run's box: one line on its four sides.
            let box_line = line(child);
            out.sides = [Some(box_line.clone()), Some(box_line.clone()), Some(box_line.clone()), Some(box_line), None];
        }
    }
    out
}

fn child<'a, 'i>(node: Node<'a, 'i>, local: &str) -> Option<Node<'a, 'i>> {
    tree::elements(node).into_iter().find(|c| tree::is_w(*c, local))
}

/// The paragraph (`w:pPr`) and run (`w:rPr`) sets of each style of the styles part, with its `w:basedOn`.
#[derive(Default)]
struct StyleSets {
    styles: BTreeMap<String, (Set, Set, Option<String>)>,
}

impl StyleSets {
    fn load(original: &Original, package: &designllm_package::Package) -> DltResult<StyleSets> {
        let mut out = StyleSets::default();
        let part = write::styles_part(&write::read_rels(package, &original.doc_part)?, &original.doc_part);
        let Ok(bytes) = package.part(&part) else { return Ok(out) };
        let styles = tree::Tree::parse(bytes)?;
        for style in tree::elements(styles.root()).into_iter().filter(|s| tree::is_w(*s, "style")) {
            let Some(id) = tree::w_attr(style, "styleId") else { continue };
            let based_on = child(style, "basedOn").and_then(|b| tree::w_attr(b, "val")).map(str::to_string);
            out.styles.insert(id.to_string(), (set_of(child(style, "pPr"), true), set_of(child(style, "rPr"), false), based_on));
        }
        Ok(out)
    }

    /// The set of style `id` through its `w:basedOn` chain: its paragraph set (`paragraph`) or its run set.
    fn chain(&self, id: Option<&str>, paragraph: bool) -> Set {
        let mut out = Set::default();
        let mut next = id.map(str::to_string);
        let mut seen = 0;
        while let Some(id) = next.take() {
            let Some((ppr, rpr, based_on)) = self.styles.get(&id) else { break };
            out = out.over(if paragraph { ppr } else { rpr });
            seen += 1;
            if seen < 32 {
                next = based_on.clone();
            }
        }
        out
    }
}

/// The frames of the paragraphs and runs of `document` (see the module documentation); none without an original.
pub(crate) fn load(artifact: &Artifact, context: &EngineContext<'_>, document: &FlowDocument) -> DltResult<flow::Frames> {
    let mut out = flow::Frames::default();
    let Some(native) = artifact.native.as_ref() else { return Ok(out) };
    let records = model::records_from_mappings(&native.mappings)?;
    let original = load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    let sets = StyleSets::load(&original, &package)?;
    let reader = Reader { records: &records, original: &original, root: tree.root(), sets: &sets };
    for section in &document.sections {
        reader.blocks(&section.blocks, &mut out);
    }
    Ok(out)
}

struct Reader<'r, 'a, 'i> {
    records: &'r model::Records,
    original: &'r Original,
    root: Node<'a, 'i>,
    sets: &'r StyleSets,
}

impl Reader<'_, '_, '_> {
    /// The paragraph `w:p` of `p` in the original, when it has one.
    fn node(&self, p: &Paragraph) -> Option<Node<'_, '_>> {
        match self.records.get(&p.id) {
            Some(model::Rec::Paragraph { path: Some(path), .. }) => tree::node_at(self.root, path),
            _ => None,
        }
    }

    fn paragraph_style<'p>(&'p self, p: &'p Paragraph) -> Option<&'p str> {
        p.style_ref.as_deref().or(self.original.styles.default_paragraph.as_deref())
    }

    /// The frame of paragraph `p` and its left and right indents.
    fn paragraph(&self, p: &Paragraph) -> (Frame, (i64, i64)) {
        let ppr = self.node(p).and_then(|node| child(node, "pPr"));
        let frame = set_of(ppr, true).over(&self.sets.chain(self.paragraph_style(p), true)).resolved();
        let indents = self.original.styles.para_indents(p.style_ref.as_deref(), &ParaProps::parse(ppr), None);
        (frame, (indents.left, indents.right))
    }

    /// The frames of the runs of paragraph `p`.
    fn runs(&self, p: &Paragraph, out: &mut flow::Frames) {
        let kids = self.node(p).map(tree::elements).unwrap_or_default();
        let under = self.sets.chain(self.paragraph_style(p), false);
        for run in &p.runs {
            let Some(model::Rec::Run { origin, rstyle, link, .. }) = self.records.get(&run.id) else { continue };
            let element = origin.and_then(|index| kids.get(index).copied()).and_then(|r| match link {
                Some(k) if tree::is_w(r, "hyperlink") => crate::parse::hyperlink_runs(r).and_then(|runs| runs.get(*k).copied()),
                _ => Some(r),
            });
            let rpr = element.and_then(|r| child(r, "rPr"));
            let frame = set_of(rpr, false).over(&self.sets.chain(rstyle.as_deref(), false)).over(&under).resolved();
            if frame.is_empty() {
                continue;
            }
            let side = |line: &Line| flow::FrameSide { width: line.width, space: line.space, color: line.color.clone() };
            out.runs.insert(run.id.clone(), flow::RunFrame { fill: frame.fill.clone(), border: frame.sides[0].as_ref().map(side) });
        }
    }

    /// The frames of the paragraphs of `blocks` and of the table cells in them.
    fn blocks(&self, blocks: &[FlowBlock], out: &mut flow::Frames) {
        type FramedParagraph<'a> = (&'a Paragraph, Frame, (i64, i64));
        let mut read: Vec<Option<FramedParagraph<'_>>> = Vec::with_capacity(blocks.len());
        for block in blocks {
            match block {
                FlowBlock::Paragraph(p) => {
                    self.runs(p, out);
                    let (frame, indents) = self.paragraph(p);
                    read.push(Some((p, frame, indents)));
                }
                FlowBlock::Table(table) => {
                    for cell in table.rows.iter().flatten() {
                        self.blocks(&cell.blocks, out);
                    }
                    read.push(None);
                }
                _ => read.push(None),
            }
        }
        let same = |a: Option<&Option<FramedParagraph<'_>>>, frame: &Frame, indents: (i64, i64)| {
            matches!(a, Some(Some((_, f, i))) if f == frame && *i == indents)
        };
        for (k, entry) in read.iter().enumerate() {
            let Some((p, frame, indents)) = entry else { continue };
            if frame.is_empty() {
                continue;
            }
            let first = k == 0 || !same(read.get(k - 1), frame, *indents);
            let next = read.get(k + 1);
            let last = !same(next, frame, *indents);
            let [top, left, bottom, right, between] = &frame.sides;
            let edge = |line: &Line, lead: i64, trail: i64| flow::FrameEdge { lead, width: line.width, trail, color: line.color.clone() };
            let side = |line: &Line| flow::FrameSide { width: line.width, space: line.space, color: line.color.clone() };
            let above = if first { top.as_ref().map(|l| edge(l, 0, l.space)) } else { between.as_ref().map(|l| edge(l, l.space, l.space)) };
            let below = if last { bottom.as_ref().map(|l| edge(l, l.space, 0)) } else { None };
            // The frame goes on through the space Word leaves to the next paragraph of the group: the larger of the two spaces.
            let extend_below = match next {
                Some(Some((n, _, _))) if !last => p.format.space_after.max(n.format.space_before),
                _ => 0,
            };
            out.paragraphs.insert(
                p.id.clone(),
                flow::ParagraphFrame { above, below, left: left.as_ref().map(side), right: right.as_ref().map(side), fill: frame.fill.clone(), extend_below },
            );
        }
    }
}

