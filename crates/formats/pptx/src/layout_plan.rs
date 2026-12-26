//! What a slide's placeholders become when the slide's layout changes.
//!
//! The rule is PowerPoint's. It was measured on 96 `layout/*` cases (16:9 and 4:3; `docs/office/ppt-axes.md`,
//! `ppt-axes.jsonl`) and is written down in `bugs/slides-layout-change-placeholders.md`:
//!
//! - The slide's placeholders are taken in slide order. Each takes the first free layout placeholder of its own
//!   type. If there is none, it takes the first free one of its kind (title kinds: `title`, `ctrTitle`; text kinds:
//!   `body`, `obj`, `subTitle`), in layout order.
//! - A placeholder that takes no layout placeholder keeps its type and size, and gets the index `ORPHAN_IDX`. It keeps
//!   its place (`a:xfrm` written with the old position, moved to the left or right edge of the slide). An empty one is
//!   removed.
//! - Each layout placeholder that nothing takes is added as an empty placeholder.
//! - Date, footer and slide number placeholders are not part of the rule. Other kinds (picture, chart, table) are left
//!   as they are.
//!
//! The order of the result is PowerPoint's: the taken and added placeholders in layout order, then the orphans in
//! slide order.

use designllm_contracts::{DltResult, Rect};
use designllm_package::opc;
use designllm_package::Package;

use crate::ns::{self, NS_A, NS_P};
use crate::xmlx::{attr_i64, child, elements, parse};

/// `p:ph/@idx` of a placeholder that takes no layout placeholder. PowerPoint writes it in the saved slide.
pub const ORPHAN_IDX: u32 = u32::MAX;

/// A placeholder of a layout, in the layout's order. `ty` is `p:ph/@type`, `obj` when the attribute is absent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayoutPlaceholder {
    pub ty: String,
    pub idx: u32,
    pub sz: Option<String>,
    /// The position the placeholder shows: its own `a:xfrm`, else the master's placeholder of the same kind.
    pub bounds: Option<Rect>,
}

/// A slide placeholder as the rule sees it: its type, and whether it holds text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourcePlaceholder<'a> {
    pub ty: &'a str,
    pub filled: bool,
}

/// What becomes of one slide placeholder, or of one layout placeholder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Slot {
    /// Slide placeholder `source` takes layout placeholder `target`.
    Matched { source: usize, target: usize },
    /// Slide placeholder `source` takes no layout placeholder and has text.
    Orphan { source: usize },
    /// Slide placeholder `source` is not a kind the rule covers. It stays as it is.
    Unchanged { source: usize },
    /// Layout placeholder `target` is taken by no slide placeholder. It is added empty.
    Added { target: usize },
}

/// The new order of a slide's placeholders, and the empty placeholders that are removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayoutPlan {
    pub slots: Vec<Slot>,
    pub removed: Vec<usize>,
}

/// The placeholders of a layout in its order, without date, footer and slide number.
pub fn layout_placeholders(package: &Package, layout_part: &str) -> DltResult<Vec<LayoutPlaceholder>> {
    let master_boxes = master_placeholder_boxes(package, layout_part)?;
    let (doc, _) = parse(package.part(layout_part)?)?;
    let Some(tree) = sp_tree(doc.root_element()) else { return Ok(Vec::new()) };
    let mut out = Vec::new();
    for sp in elements(tree).into_iter().filter(|n| n.tag_name().name() == "sp" && n.tag_name().namespace() == Some(NS_P)) {
        let Some(ph) = placeholder_of(sp) else { continue };
        let ty = ph.attribute("type").unwrap_or("obj").to_string();
        if matches!(ty.as_str(), "dt" | "ftr" | "sldNum") {
            continue;
        }
        let idx = ph.attribute("idx").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
        let sz = ph.attribute("sz").map(str::to_string);
        let bounds = own_bounds(sp).or_else(|| master_boxes.iter().find(|(kind, _)| kind == master_kind(&ty)).map(|(_, b)| *b));
        out.push(LayoutPlaceholder { ty, idx, sz, bounds });
    }
    Ok(out)
}

/// The rule. `sources` are the slide's placeholders in slide order; `target` the layout's placeholders in layout order.
pub fn plan(sources: &[SourcePlaceholder<'_>], target: &[LayoutPlaceholder]) -> LayoutPlan {
    let mut taken: Vec<Option<usize>> = vec![None; target.len()];
    let mut orphan = vec![false; sources.len()];
    let mut removed = Vec::new();
    for (source, src) in sources.iter().enumerate() {
        if group_of(src.ty).is_none() {
            continue;
        }
        let free = |accept: &dyn Fn(&str) -> bool| (0..target.len()).find(|&t| taken[t].is_none() && accept(&target[t].ty));
        match free(&|ty: &str| ty == src.ty).or_else(|| free(&|ty: &str| may_take(src.ty, ty))) {
            Some(t) => taken[t] = Some(source),
            None if src.filled => orphan[source] = true,
            None => removed.push(source),
        }
    }
    let mut slots = Vec::new();
    for (t, owner) in taken.iter().enumerate() {
        match owner {
            Some(source) => slots.push(Slot::Matched { source: *source, target: t }),
            None => slots.push(Slot::Added { target: t }),
        }
    }
    for (source, is_orphan) in orphan.iter().enumerate() {
        if *is_orphan {
            slots.push(Slot::Orphan { source });
        }
    }
    for (source, src) in sources.iter().enumerate() {
        if group_of(src.ty).is_none() {
            slots.push(Slot::Unchanged { source });
        }
    }
    LayoutPlan { slots, removed }
}

/// The position of an orphan after the change. PowerPoint keeps the height and width and moves the shape to the left
/// edge when it starts in the left half of the slide, else to the right edge.
pub fn orphan_bounds(bounds: Rect, slide_width: i64) -> Rect {
    let x = if bounds.x * 2 < slide_width { 0 } else { slide_width - bounds.width };
    Rect { x, ..bounds }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Title,
    Text,
}

fn group_of(ty: &str) -> Option<Group> {
    match ty {
        "title" | "ctrTitle" => Some(Group::Title),
        "subTitle" | "body" | "obj" => Some(Group::Text),
        _ => None,
    }
}

/// Whether a placeholder of type `source` may take a free placeholder of type `target` when none of its own type is free.
fn may_take(source: &str, target: &str) -> bool {
    match group_of(source) {
        Some(Group::Title) => matches!(target, "title" | "ctrTitle"),
        Some(Group::Text) => matches!(target, "body" | "obj" | "subTitle"),
        None => false,
    }
}

/// The master placeholder a layout placeholder inherits its position from.
fn master_kind(ty: &str) -> &str {
    match ty {
        "ctrTitle" => "title",
        "subTitle" | "obj" => "body",
        other => other,
    }
}

fn sp_tree<'a, 'i>(root: roxmltree::Node<'a, 'i>) -> Option<roxmltree::Node<'a, 'i>> {
    child(root, NS_P, "cSld").and_then(|c| child(c, NS_P, "spTree"))
}

fn placeholder_of<'a, 'i>(sp: roxmltree::Node<'a, 'i>) -> Option<roxmltree::Node<'a, 'i>> {
    child(child(sp, NS_P, "nvSpPr")?, NS_P, "nvPr").and_then(|nvpr| child(nvpr, NS_P, "ph"))
}

fn own_bounds(sp: roxmltree::Node<'_, '_>) -> Option<Rect> {
    let xfrm = child(child(sp, NS_P, "spPr")?, NS_A, "xfrm")?;
    let off = child(xfrm, NS_A, "off")?;
    let ext = child(xfrm, NS_A, "ext")?;
    Some(Rect {
        x: attr_i64(off, "x")?,
        y: attr_i64(off, "y")?,
        width: attr_i64(ext, "cx")?,
        height: attr_i64(ext, "cy")?,
    })
}

/// The own positions of the master's placeholders, by their kind.
fn master_placeholder_boxes(package: &Package, layout_part: &str) -> DltResult<Vec<(String, Rect)>> {
    let rels = opc::parse_rels(package.part(&opc::rels_part_for(layout_part))?)?;
    let Some(rel) = rels.iter().find(|r| r.rel_type == ns::REL_SLIDE_MASTER) else { return Ok(Vec::new()) };
    let master_part = opc::resolve_target(layout_part, &rel.target)?;
    let (doc, _) = parse(package.part(&master_part)?)?;
    let Some(tree) = sp_tree(doc.root_element()) else { return Ok(Vec::new()) };
    Ok(elements(tree)
        .into_iter()
        .filter(|n| n.tag_name().name() == "sp" && n.tag_name().namespace() == Some(NS_P))
        .filter_map(|sp| {
            let ph = placeholder_of(sp)?;
            let kind = ph.attribute("type").unwrap_or("obj").to_string();
            Some((kind, own_bounds(sp)?))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lp(ty: &str, idx: u32) -> LayoutPlaceholder {
        LayoutPlaceholder { ty: ty.into(), idx, sz: None, bounds: None }
    }

    fn src(ty: &'static str, filled: bool) -> SourcePlaceholder<'static> {
        SourcePlaceholder { ty, filled }
    }

    /// `layout/16x9/1-2/all`: ctrTitle and subTitle onto title and obj. PowerPoint: title/0 and obj/1.
    #[test]
    fn kinds_follow_their_group_when_no_own_kind_is_left() {
        let plan = plan(&[src("ctrTitle", true), src("subTitle", true)], &[lp("title", 0), lp("obj", 1)]);
        assert_eq!(
            plan.slots,
            vec![Slot::Matched { source: 0, target: 0 }, Slot::Matched { source: 1, target: 1 }]
        );
        assert!(plan.removed.is_empty());
    }

    /// `layout/16x9/1-7/all`: no placeholder on the blank layout. Both keep their type as orphans, in slide order.
    #[test]
    fn a_filled_placeholder_without_a_target_becomes_an_orphan() {
        let plan = plan(&[src("ctrTitle", true), src("subTitle", true)], &[]);
        assert_eq!(plan.slots, vec![Slot::Orphan { source: 0 }, Slot::Orphan { source: 1 }]);
    }

    /// `layout/16x9/1-6/title`: the empty subtitle has no target and is removed.
    #[test]
    fn an_empty_placeholder_without_a_target_is_removed() {
        let plan = plan(&[src("ctrTitle", true), src("subTitle", false)], &[lp("title", 0)]);
        assert_eq!(plan.slots, vec![Slot::Matched { source: 0, target: 0 }]);
        assert_eq!(plan.removed, vec![1]);
    }

    /// `layout/16x9/4-5/title`: the empty object placeholders take the object placeholders 2 and 4 of layout 5 (their
    /// own kind), the title takes the title, and the body placeholders 1 and 3 are added.
    #[test]
    fn own_kind_is_taken_first_and_the_rest_are_added_in_layout_order() {
        let target = [lp("title", 0), lp("body", 1), lp("obj", 2), lp("body", 3), lp("obj", 4)];
        let plan = plan(&[src("title", true), src("obj", false), src("obj", false)], &target);
        assert_eq!(
            plan.slots,
            vec![
                Slot::Matched { source: 0, target: 0 },
                Slot::Added { target: 1 },
                Slot::Matched { source: 1, target: 2 },
                Slot::Added { target: 3 },
                Slot::Matched { source: 2, target: 4 },
            ]
        );
    }

    /// `layout/16x9/4-8/all`: the second object placeholder has no object left and takes the body of layout 8.
    #[test]
    fn an_object_takes_a_body_when_no_object_is_free() {
        let target = [lp("title", 0), lp("obj", 1), lp("body", 2)];
        let plan = plan(&[src("title", true), src("obj", true), src("obj", true)], &target);
        assert_eq!(plan.slots[2], Slot::Matched { source: 2, target: 2 });
        assert_eq!(plan.slots.len(), 3);
    }

    /// `layout/16x9/4-1/all`: the object placeholder takes the subtitle, the second one is an orphan.
    #[test]
    fn an_object_takes_a_subtitle_and_the_rest_are_orphans_after_the_targets() {
        let target = [lp("ctrTitle", 0), lp("subTitle", 1)];
        let plan = plan(&[src("title", true), src("obj", true), src("obj", true)], &target);
        assert_eq!(
            plan.slots,
            vec![
                Slot::Matched { source: 0, target: 0 },
                Slot::Matched { source: 1, target: 1 },
                Slot::Orphan { source: 2 },
            ]
        );
    }

    /// Picture, date, footer and slide number placeholders on the slide are not changed by the rule.
    #[test]
    fn other_kinds_stay_as_they_are() {
        let plan = plan(&[src("pic", true)], &[lp("title", 0)]);
        assert_eq!(plan.slots, vec![Slot::Added { target: 0 }, Slot::Unchanged { source: 0 }]);
    }

    /// `layout/16x9/1-7/all`: the title starts in the left half and moves to x = 0 with its width kept. The object of
    /// `layout/16x9/4-1/all` starts in the right half and moves to the right edge (552 pt of 960 pt for 408 pt).
    #[test]
    fn orphans_move_to_the_edge_of_their_half() {
        let width = 12_192_000;
        let left = Rect { x: 120 * 12_700, y: 88 * 12_700, width: 720 * 12_700, height: 188 * 12_700 };
        assert_eq!(orphan_bounds(left, 960 * 12_700).x, 0);
        assert_eq!(orphan_bounds(left, 960 * 12_700).y, left.y);
        let right = Rect { x: 486 * 12_700, y: 144 * 12_700, width: 408 * 12_700, height: 343 * 12_700 };
        assert_eq!(orphan_bounds(right, width).x, width - right.width);
        assert_eq!(orphan_bounds(right, width).width, right.width);
    }
}
