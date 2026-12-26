//! Notes, headers and footers, links, bookmarks and text columns, written as Hangul 11 writes them (measured 2026-12-25).
use std::collections::BTreeSet;

use designllm_contracts::{Columns, DltError, DltResult, Operation, RenderScene, StoryPart, TextRange, EMU_PER_HWPUNIT};
use designllm_flow::page_stories::{second_page_paragraph, story_edit, Pages, StoryDefinition};
use roxmltree::Node;

use super::edits::{open, Edits, Shape};
use super::inline::{self, Side};
use super::{not_found, Host, Work};
use crate::diag;
use crate::header::{child_el, child_els, is_el, PHeader};
use crate::section::{run_items, RunItem};
use crate::xmlx::{esc_attr, Xml, NS_HH, NS_HP};

/// The attributes of an `hp:subList` after its `vertAlign`.
const LIST_REFS: &str = r#"linkListIDRef="0" linkListNextIDRef="0""#;

/// The paragraph shape, style and character shape of a new paragraph: those of the first style there is of `names`, else of the default.
fn style_of(header: &PHeader, names: [&str; 2]) -> (u32, u32, u32) {
    let named = names.into_iter().find_map(|name| header.paragraph_style(name));
    named.or(header.default_style()).map_or((0, 0, 0), |style| (style.para_pr, style.id, style.char_pr))
}

/// Attributes that Hangul writes as the code of a character.
fn char_code(name: &str, text: &str) -> String {
    text.chars().next().map(|c| format!(" {name}=\"{}\"", u32::from(c))).unwrap_or_default()
}

/// Puts a footnote (`foot`) or an endnote of one paragraph into the text of `paragraph_id`.
pub(super) fn note(work: &mut Work<'_>, paragraph_id: &str, offset: u32, text: &str, foot: bool) -> DltResult<()> {
    let host = work.paragraph(paragraph_id)?;
    let (tag, shape, kind, style) = if foot { ("footNote", "footNotePr", "FOOTNOTE", ["각주", "Footnote"]) } else { ("endNote", "endNotePr", "ENDNOTE", ["미주", "Endnote"]) };
    let text = inline::plain(text)?;
    let xml = &work.sections[host.section];
    let format = xml.doc.descendants().find(|n| is_el(*n, NS_HP, shape)).and_then(|n| child_el(n, NS_HP, "autoNumFormat"));
    let mark = |name: &str, other: &str| format.map_or(other.to_string(), |f| f.attribute(name).unwrap_or("").to_string());
    let (prefix, suffix) = (mark("prefixChar", ""), mark("suffixChar", ")"));
    let quoted = |value: &str| esc_attr(value).map_err(diag::unsupported);
    let format = format!(
        r#"<hp:autoNumFormat type="{}" userChar="{}" prefixChar="{}" suffixChar="{}" supscript="{}"/>"#,
        quoted(&mark("type", "DIGIT"))?, quoted(&mark("userChar", ""))?, quoted(&prefix)?, quoted(&suffix)?, quoted(&mark("supscript", "0"))?
    );
    // The number is what the note shows until Hangul counts the notes anew.
    let place = place_of(work, host, offset)?;
    let earlier: usize = work.sections[..host.section].iter().map(|xml| xml.doc.descendants().filter(|n| is_el(*n, NS_HP, tag)).count()).sum();
    let here = work.sections[host.section].doc.descendants().filter(|n| is_el(*n, NS_HP, tag) && n.range().start < place).count();
    let number = earlier + here + 1;
    let shapes = style_of(&work.loaded.header, style);
    let content = format!(r#"<hp:ctrl><hp:autoNum num="{number}" numType="{kind}">{format}</hp:autoNum></hp:ctrl><hp:t> {text}</hp:t>"#);
    let markup = format!(
        r#"<hp:ctrl><hp:{tag} number="{number}"{}{} instId="{}"><hp:subList id="" textDirection="HORIZONTAL" lineWrap="BREAK" vertAlign="TOP" {LIST_REFS} textWidth="0" textHeight="0" hasTextRef="0" hasNumRef="0">{}</hp:subList></hp:{tag}></hp:ctrl>"#,
        char_code("prefixChar", &prefix), char_code("suffixChar", &suffix), work.fresh_id(), inline::paragraph(0, shapes, &content)
    );
    inline::insert(work, host, offset, Side::After, &markup)?;
    work.touch(host.section, host.block);
    work.change(paragraph_id);
    Ok(())
}

/// The byte of the part before which markup at `offset` of the paragraph `host` stands.
fn place_of(work: &Work<'_>, host: Host<'_>, offset: u32) -> DltResult<usize> {
    let xml = &work.sections[host.section];
    let paragraph = xml.node(&host.para.key).ok_or_else(|| diag::malformed("paragraph anchor lost"))?;
    let after = crate::hidden::items(host.para).filter(|item| item.at > offset).filter_map(|item| xml.node(&item.key)).map(|n| n.range().start).min();
    Ok(after.unwrap_or(paragraph.range().end))
}

fn apply_type(pages: Pages) -> &'static str {
    match pages { Pages::Both => "BOTH", Pages::Odd => "ODD", Pages::Even => "EVEN" }
}

pub(super) fn story(work: &mut Work<'_>, op: &Operation, layout: impl FnOnce() -> DltResult<RenderScene>) -> DltResult<()> {
    let Operation::SetStoryText { section, kind, part, paragraph, text, unlink, fields } = op else { unreachable!() };
    let (section, paragraph) = (*section as usize, *paragraph as usize);
    let tag = if *part == StoryPart::Header { "header" } else { "footer" };
    let current = work.loaded.flow.sections.get(section).ok_or_else(|| not_found("section", &section.to_string()))?;
    let content = story_content(text, *fields)?;
    let mut definitions = Vec::new();
    for (index, xml) in work.sections[..=section].iter().enumerate() {
        for (paragraph, p) in child_els(xml.doc.root_element(), NS_HP, "p").into_iter().enumerate() {
            for (node, _) in crate::stories::paragraph_controls(p) {
                if is_el(node, NS_HP, tag) {
                    let pages = crate::stories::pages(node.attribute("applyPageType").unwrap_or("BOTH"));
                    definitions.push(StoryDefinition { section: index, paragraph, pages, node: node.id() });
                }
            }
        }
    }
    let plan = story_edit(&definitions, section, *kind, || {
        let Some(id) = second_page_paragraph(current, layout)? else { return Ok(None) };
        let block = work.loaded.sections[section].blocks.iter().find(|b| b.id() == id).ok_or_else(|| diag::malformed("missing story host"))?;
        let xml = &work.sections[section];
        Ok(child_els(xml.doc.root_element(), NS_HP, "p").into_iter().position(|p| xml.key(p) == Some(block.host_key())))
    })?;
    if let Some(&(at, _, _)) = plan.restore.first() {
        let mut restore = String::new();
        for (_, pages, source) in plan.restore {
            let markup = match source {
                Some(source) => copy_story(work, source, pages, Edits::default())?,
                None => new_story(work, section, tag, pages, ""),
            };
            restore.push_str(&markup);
        }
        inline::insert_in_head(work, section, at, &restore)?;
    }
    if let Some(source) = plan.target {
        let (index, node) = (source.section, source.node);
        let xml = &work.sections[index];
        let story = xml.doc.get_node(node).ok_or_else(|| diag::malformed("header anchor lost"))?;
        let mut edits = Edits::default();
        set_paragraph(xml, story, paragraph, &content, &mut edits)?;
        if index == section || !*unlink {
            work.section_edits[index].extend(edits);
            work.rewrite(index, node);
            let id = work.loaded.sections[index].id.clone();
            work.change(&id);
            if index != section {
                let message = format!("the {tag} is defined in section {} and changes in every section that shows it", index + 1);
                work.diagnostics.push(diag::info("STORY_SHARED", message, Some(id)));
            }
            return Ok(());
        }
        let copy = copy_story(work, source, source.pages, edits)?;
        return insert_story(work, section, plan.insert_at, &copy);
    }
    if paragraph != 0 {
        return Err(not_found("paragraph", &format!("{paragraph} of the {tag}")));
    }
    let markup = new_story(work, section, tag, plan.pages, &content);
    insert_story(work, section, plan.insert_at, &markup)
}

fn copy_story(work: &mut Work<'_>, source: &StoryDefinition<roxmltree::NodeId>, pages: Pages, mut edits: Edits) -> DltResult<String> {
    let xml = &work.sections[source.section];
    let story = xml.doc.get_node(source.node).ok_or_else(|| diag::malformed("header anchor lost"))?;
    if story.descendants().any(|n| is_el(n, NS_HP, "fieldBegin")) {
        return Err(diag::unsupported("cannot copy a header or footer with a field"));
    }
    if source.pages != pages {
        edits.attr(xml, story, "applyPageType", apply_type(pages))?;
    }
    let mut taken = BTreeSet::new();
    edits.attr(xml, story, "id", work.next_id(&mut taken))?;
    for node in story.descendants().filter(|n| n.attribute("instid").is_some()) {
        edits.attr(xml, node, "instid", work.next_id(&mut taken))?;
        if node.attribute("id").is_some_and(|id| !id.is_empty()) {
            edits.attr(xml, node, "id", work.next_id(&mut taken))?;
        }
    }
    let copy = format!("<hp:ctrl>{}</hp:ctrl>", edits.within(xml, xml.span(story))?);
    work.ids.extend(taken);
    Ok(copy)
}

fn new_story(work: &mut Work<'_>, section: usize, tag: &str, pages: Pages, content: &str) -> String {
    let apply = apply_type(pages);
    let setup = &work.loaded.sections[section].setup;
    let width = (setup.size.width - setup.margin_left - setup.margin_right) / EMU_PER_HWPUNIT;
    let margin = work.sections[section].doc.descendants().find(|n| is_el(*n, NS_HP, "margin"));
    let (align, names) = if tag == "header" { ("TOP", ["머리말", "Header"]) } else { ("BOTTOM", ["꼬리말", "Footer"]) };
    let shapes = style_of(&work.loaded.header, names);
    let height: i64 = margin.and_then(|n| n.attribute(tag)).and_then(|v| v.parse().ok()).unwrap_or(0);
    format!(
        r#"<hp:ctrl><hp:{tag} id="{}" applyPageType="{apply}"><hp:subList id="" textDirection="HORIZONTAL" lineWrap="BREAK" vertAlign="{align}" {LIST_REFS} textWidth="{}" textHeight="{}" hasTextRef="0" hasNumRef="0">{}</hp:subList></hp:{tag}></hp:ctrl>"#,
        work.fresh_id(), width.max(0), height.max(0), inline::paragraph(0, shapes, content)
    )
}

fn insert_story(work: &mut Work<'_>, section: usize, at: usize, markup: &str) -> DltResult<()> {
    inline::insert_in_head(work, section, at, markup)?;
    let id = work.loaded.sections[section].id.clone();
    work.change(&id);
    Ok(())
}

/// The content of the run that shows `text`, with a page number for each `{PAGE}` and `{NUMPAGES}` if `fields`.
fn story_content(text: &str, fields: bool) -> DltResult<String> {
    let mut out = String::new();
    let mut rest = text;
    while !rest.is_empty() {
        let next = ["{PAGE}", "{NUMPAGES}"].into_iter().filter(|_| fields).filter_map(|mark| rest.find(mark).map(|at| (at, mark))).min();
        let (before, mark) = next.map_or((rest, None), |(at, mark)| (&rest[..at], Some(mark)));
        if !before.is_empty() {
            out.push_str(&format!("<hp:t>{}</hp:t>", inline::plain(before)?));
        }
        rest = &rest[before.len() + mark.map_or(0, str::len)..];
        if let Some(mark) = mark {
            let kind = if mark == "{PAGE}" { "PAGE" } else { "TOTAL_PAGE" };
            out.push_str(&format!(r#"<hp:ctrl><hp:autoNum num="1" numType="{kind}"><hp:autoNumFormat type="DIGIT" userChar="" prefixChar="" suffixChar="" supscript="0"/></hp:autoNum></hp:ctrl>"#));
        }
    }
    Ok(out)
}

/// Replaces the content of the paragraph `index` of the header or footer `story`, which keeps the shape of its first run.
fn set_paragraph(xml: &Xml<'_>, story: Node<'_, '_>, index: usize, content: &str, edits: &mut Edits) -> DltResult<()> {
    let list = child_el(story, NS_HP, "subList");
    let paragraph = list.and_then(|list| child_els(list, NS_HP, "p").into_iter().nth(index)).ok_or_else(|| not_found("paragraph", &format!("{index} of the header or footer")))?;
    let runs = child_els(paragraph, NS_HP, "run");
    let is_text = |item: RunItem<'_>| match item {
        RunItem::Text(_) | RunItem::Atom { in_t: true, .. } => true,
        RunItem::Hidden { node, .. } => {
            is_el(node, NS_HP, "ctrl") && node.children().filter(|c| c.is_element()).all(|c| is_el(c, NS_HP, "autoNum") && matches!(c.attribute("numType"), Some("PAGE" | "TOTAL_PAGE")))
        }
        _ => false,
    };
    if !runs.iter().flat_map(|run| run_items(*run)).all(is_text) {
        return Err(diag::unsupported("the paragraph has an object or a field that new text would remove"));
    }
    let shape = runs.first().and_then(|run| run.attribute("charPrIDRef")).unwrap_or("0");
    let run = format!(r#"<hp:run charPrIDRef="{shape}">{content}</hp:run>"#);
    match runs.split_first() {
        Some((first, rest)) => {
            edits.replace((first.range().start, first.range().end), run);
            rest.iter().for_each(|run| edits.remove((run.range().start, run.range().end)));
        }
        None => {
            let ((start, end), before, after) = open(xml, paragraph);
            edits.replace((start, end), format!("{before}{run}{after}"));
        }
    }
    child_els(paragraph, NS_HP, "linesegarray").iter().for_each(|lines| edits.remove((lines.range().start, lines.range().end)));
    Ok(())
}

/// A field of a paragraph: its kind, its name, the ids of its markers and the graphemes it covers.
struct Field {
    kind: String,
    name: String,
    markers: Vec<String>,
    start: u32,
    end: u32,
}

/// The fields of the paragraph `host`. One that starts or ends in another paragraph reaches past the text.
fn fields_of(work: &Work<'_>, host: Host<'_>) -> Vec<Field> {
    let xml = &work.sections[host.section];
    let mut fields: Vec<(String, Field)> = Vec::new();
    for item in crate::hidden::items(host.para) {
        let Some(ctrl) = xml.node(&item.key).filter(|n| is_el(*n, NS_HP, "ctrl")) else { continue };
        for node in ctrl.children().filter(|c| c.is_element()) {
            let text = |name: &str| node.attribute(name).unwrap_or("").to_string();
            match node.tag_name().name() {
                "fieldBegin" => fields.push((text("id"), Field { kind: text("type"), name: text("name"), markers: vec![item.key.clone()], start: item.at, end: u32::MAX })),
                "fieldEnd" => match fields.iter_mut().rev().find(|(id, field)| *id == text("beginIDRef") && field.end == u32::MAX) {
                    Some((_, field)) => {
                        field.end = item.at;
                        field.markers.push(item.key.clone());
                    }
                    None => fields.push((String::new(), Field { kind: String::new(), name: String::new(), markers: vec![item.key.clone()], start: 0, end: item.at })),
                },
                _ => {}
            }
        }
    }
    fields.into_iter().map(|(_, field)| field).collect()
}

/// Puts the field `begin`, which takes its id for `{id}`, around the graphemes `range` of the paragraph `host`.
fn insert_field(work: &mut Work<'_>, host: Host<'_>, range: &TextRange, skip: &str, begin: &str) -> DltResult<()> {
    let (start, end) = (range.start, range.end);
    let apart = |f: &Field| f.end <= start || f.start >= end || (f.start <= start && end <= f.end) || (start < f.start && f.end < end);
    if fields_of(work, host).iter().any(|f| !(apart(f) || f.kind == "BOOKMARK" && f.name == skip)) {
        return Err(diag::unsupported("the range starts inside a field and ends outside it"));
    }
    let (id, field) = (work.fresh_id(), work.fresh_id());
    let begin = begin.replace("{id}", &id.to_string()).replace("{field}", &field.to_string());
    inline::insert(work, host, start, Side::After, &format!("<hp:ctrl>{begin}</hp:ctrl>"))?;
    inline::insert(work, host, end, Side::Before, &format!(r#"<hp:ctrl><hp:fieldEnd beginIDRef="{id}" fieldid="{field}"/></hp:ctrl>"#))?;
    work.touch(host.section, host.block);
    work.change(&range.paragraph_id);
    Ok(())
}

fn check_range(host: Host<'_>, range: &TextRange) -> DltResult<()> {
    let len = inline::text_of(host).graphemes.len();
    if range.start > range.end || range.end as usize > len {
        return Err(DltError::invalid(format!("range {}..{} is outside paragraph {} of {len} characters", range.start, range.end, range.paragraph_id)));
    }
    Ok(())
}

/// Makes the text `range`, which has the link's colour and underline already (`super::flow_part`), a link to `url`.
pub(super) fn link(work: &mut Work<'_>, range: &TextRange, url: &str, tooltip: Option<&str>) -> DltResult<()> {
    if tooltip.is_some_and(|tip| !tip.is_empty()) {
        return Err(diag::unsupported("a Hangul link has no tooltip"));
    }
    let url = link_target(url)?;
    let host = work.paragraph(&range.paragraph_id)?;
    check_range(host, range)?;
    if range.start == range.end {
        return Err(DltError::invalid("a link needs text: the range is empty"));
    }
    if fields_of(work, host).iter().any(|f| f.kind == "HYPERLINK" && f.start < range.end && range.start < f.end) {
        return Err(diag::unsupported("the range already has a link"));
    }
    color_underline(work, host, range)?;
    let mail = url.starts_with("mailto:");
    let command = if mail { url.replace('\\', r"\\").replace(';', r"\;") } else { url.replace('\\', r"\\").replace(':', r"\:").replace(';', r"\;").replace('?', r"\?") };
    let kind = if mail { "EMAIL" } else { "URL" };
    let text = |value: &str| crate::xmlx::esc_text(value).map_err(diag::unsupported);
    let begin = format!(
        concat!(
            r#"<hp:fieldBegin id="{{id}}" type="HYPERLINK" name="" editable="0" dirty="1" zorder="-1" fieldid="{{field}}"><hp:parameters cnt="6" name=""><hp:integerParam name="Prop">0</hp:integerParam>"#,
            r#"<hp:stringParam name="Command">{};{};0;0;</hp:stringParam><hp:stringParam name="Path">{}</hp:stringParam><hp:stringParam name="Category">HWPHYPERLINK_TYPE_{}</hp:stringParam>"#,
            r#"<hp:stringParam name="TargetType">HWPHYPERLINK_TARGET_BOOKMARK</hp:stringParam><hp:stringParam name="DocOpenType">HWPHYPERLINK_JUMP_CURRENTTAB</hp:stringParam></hp:parameters></hp:fieldBegin>"#
        ),
        text(&command)?, if mail { 2 } else { 1 }, text(&url)?, kind
    );
    insert_field(work, host, range, "", &begin)
}

/// An address to link to, as it is given.
pub(super) fn link_target(url: &str) -> DltResult<String> {
    let url = url.trim();
    if url.is_empty() || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(DltError::invalid("a link needs an address without spaces"));
    }
    if url.contains(['{', '}']) {
        return Err(DltError::invalid("write { and } in an address as %7B and %7D"));
    }
    Ok(url.to_string())
}

/// Hangul underlines a link in the blue of its text; the document model has no colour for an underline.
fn color_underline(work: &mut Work<'_>, host: Host<'_>, range: &TextRange) -> DltResult<()> {
    let logical = inline::text_of(host);
    let byte = |at: u32| logical.graphemes.get(at as usize).map_or(logical.text.len(), |g| g.logical.start);
    let (start, end) = (byte(range.start), byte(range.end));
    let xml = &work.sections[host.section];
    let Some(paragraph) = xml.node(&host.para.key) else { return Ok(()) };
    let mut pos = 0;
    for run in child_els(paragraph, NS_HP, "run") {
        let from = pos;
        pos += run_items(run).iter().map(|item| match item {
            RunItem::Text(node) => node.text().unwrap_or("").len(),
            RunItem::Atom { .. } => designllm_flow::OBJECT_REPLACEMENT.len_utf8(),
            _ => 0,
        }).sum::<usize>();
        if pos == from || from < start || pos > end {
            continue;
        }
        let shape = xml.attr_u32(run, "charPrIDRef").unwrap_or(0);
        let Some(raw) = work.shapes.raw(Shape::Char, shape) else { continue };
        let raw = work.shapes.reshape(raw, |xml, node, edits| match child_el(node, NS_HH, "underline") {
            Some(line) => edits.attr(xml, line, "color", "#0000FF"),
            None => Ok(()),
        })?;
        let shape = work.shapes.intern(Shape::Char, &raw);
        work.section_edits[host.section].attr(xml, run, "charPrIDRef", shape)?;
    }
    Ok(())
}

/// Names a place, or the text of a range, of a paragraph. A bookmark of the same name moves there.
pub(super) fn bookmark(work: &mut Work<'_>, range: &TextRange, name: &str) -> DltResult<()> {
    let name = name.trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err(DltError::invalid("a bookmark needs a name"));
    }
    let host = work.paragraph(&range.paragraph_id)?;
    check_range(host, range)?;
    // The markers of the bookmark that has the name now.
    for index in 0..work.sections.len() {
        let xml = &work.sections[index];
        let old = |n: &Node<'_, '_>| (is_el(*n, NS_HP, "bookmark") || is_el(*n, NS_HP, "fieldBegin") && n.attribute("type") == Some("BOOKMARK")) && n.attribute("name") == Some(name);
        let begins: Vec<Node<'_, '_>> = xml.doc.descendants().filter(old).collect();
        let ids: Vec<&str> = begins.iter().filter(|n| is_el(**n, NS_HP, "fieldBegin")).filter_map(|n| n.attribute("id")).collect();
        let ends = xml.doc.descendants().filter(|n| is_el(*n, NS_HP, "fieldEnd") && n.attribute("beginIDRef").is_some_and(|id| ids.contains(&id)));
        let markers: Vec<(roxmltree::NodeId, (usize, usize))> = begins.iter().copied().chain(ends).map(|n| {
            let ctrl = n.parent().filter(|p| is_el(*p, NS_HP, "ctrl") && p.children().filter(|c| c.is_element()).count() == 1).unwrap_or(n);
            (n.id(), (ctrl.range().start, ctrl.range().end))
        }).collect();
        for (node, span) in markers {
            work.section_edits[index].remove(span);
            work.rewrite(index, node);
        }
    }
    let written = esc_attr(name).map_err(diag::unsupported)?;
    if range.start == range.end {
        inline::insert(work, host, range.start, Side::After, &format!(r#"<hp:ctrl><hp:bookmark name="{written}"/></hp:ctrl>"#))?;
        work.touch(host.section, host.block);
        work.change(&range.paragraph_id);
        return Ok(());
    }
    if written.contains(['{', '}']) {
        return Err(DltError::invalid("a bookmark name cannot have { or }"));
    }
    let begin = format!(
        r#"<hp:fieldBegin id="{{id}}" type="BOOKMARK" name="{written}" editable="0" dirty="1" zorder="-1" fieldid="{{field}}"><hp:parameters cnt="1" name=""><hp:integerParam name="Prop">2</hp:integerParam></hp:parameters></hp:fieldBegin>"#
    );
    insert_field(work, host, range, name, &begin)
}

/// A length in HWP units.
fn units(emu: i64) -> i64 {
    (emu as f64 / EMU_PER_HWPUNIT as f64).round() as i64
}

/// Whether two column settings are the same in the file: lengths in HWP units, and a share of the page width gives a few of them.
pub(super) fn same_columns(a: &Columns, b: &Columns) -> bool {
    if a.count <= 1 && b.count <= 1 {
        return true;
    }
    let near = |a: &[i64], b: &[i64]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (units(*a) - units(*b)).abs() <= 4);
    a.count == b.count
        && a.separator == b.separator
        && a.equal_width == b.equal_width
        && if a.equal_width { units(a.spacing) == units(b.spacing) } else { near(&a.widths, &b.widths) && near(&a.spacings, &b.spacings) }
}

/// The columns that the section element `root` starts with: the last definition in its first paragraph. `width` is that of the text (EMU).
pub(crate) fn read_columns(xml: &Xml<'_>, root: Node<'_, '_>, width: i64) -> Columns {
    let Some(node) = first_columns(root) else { return Columns::default() };
    let count = xml.attr_u32(node, "colCount").unwrap_or(1).clamp(1, 255);
    if count == 1 {
        return Columns::default();
    }
    let separator = child_el(node, NS_HP, "colLine").is_some_and(|line| line.attribute("type") != Some("NONE"));
    let sizes = child_els(node, NS_HP, "colSz");
    if node.attribute("sameSz") == Some("0") && sizes.len() >= count as usize {
        let share = |name: &str| sizes[..count as usize].iter().map(|n| xml.attr_i64(*n, name).unwrap_or(0) * width / 32_768).collect::<Vec<_>>();
        let mut spacings = share("gap");
        spacings.pop();
        return Columns { count, spacing: 0, equal_width: false, widths: share("width"), spacings, separator };
    }
    Columns { count, spacing: xml.attr_i64(node, "sameGap").unwrap_or(0) * EMU_PER_HWPUNIT, separator, ..Columns::default() }
}

fn first_columns<'n, 'a>(root: Node<'n, 'a>) -> Option<Node<'n, 'a>> {
    let paragraph = child_els(root, NS_HP, "p").into_iter().next()?;
    let controls = child_els(paragraph, NS_HP, "run").into_iter().flat_map(|run| child_els(run, NS_HP, "ctrl"));
    controls.flat_map(|ctrl| child_els(ctrl, NS_HP, "colPr")).last()
}

/// Sets the columns that the section starts with. A definition in a later paragraph stays.
pub(super) fn page_setup(work: &mut Work<'_>, section_id: &str, requested: &designllm_contracts::PageSetup) -> DltResult<()> {
    let index = work.loaded.sections.iter().position(|s| s.id == section_id).ok_or_else(|| not_found("section", section_id))?;
    let setup = &work.loaded.sections[index].setup;
    let (header, footer) = (requested.hide_first_header, requested.hide_first_footer);
    if (header, footer) != (setup.hide_first_header, setup.hide_first_footer) {
        let xml = &work.sections[index];
        let props = xml.doc.descendants().find(|n| is_el(*n, NS_HP, "secPr")).ok_or_else(|| diag::malformed("missing secPr"))?;
        let edits = &mut work.section_edits[index];
        if let Some(node) = child_el(props, NS_HP, "visibility") {
            edits.attr(xml, node, "hideFirstHeader", u8::from(header))?;
            edits.attr(xml, node, "hideFirstFooter", u8::from(footer))?;
            work.rewrite(index, node.id());
        } else {
            let next = props.children().find(|n| n.is_element() && !is_el(*n, NS_HP, "grid") && !is_el(*n, NS_HP, "startNum"))
                .ok_or_else(|| diag::malformed("missing pagePr"))?;
            edits.insert(next.range().start, format!(r#"<hp:visibility hideFirstHeader="{}" hideFirstFooter="{}" hideFirstMasterPage="0" border="SHOW_ALL" fill="SHOW_ALL" hideFirstPageNum="0" hideFirstEmptyLine="0" showLineNumber="0"/>"#, u8::from(header), u8::from(footer)));
        }
        work.change(section_id);
    }
    let columns = &requested.columns;
    if same_columns(&setup.columns, columns) { return Ok(()); }
    let width = setup.size.width - setup.margin_left - setup.margin_right;
    let count = columns.count.max(1) as usize;
    if count > 255 {
        return Err(DltError::invalid("Hangul has at most 255 columns"));
    }
    let xml = &work.sections[index];
    let old = first_columns(xml.doc.root_element());
    let mut inner = String::new();
    if columns.separator && count > 1 {
        let line = old.and_then(|node| child_el(node, NS_HP, "colLine")).filter(|line| line.attribute("type") != Some("NONE"));
        inner.push_str(line.map_or(r##"<hp:colLine type="SOLID" width="0.12 mm" color="#000000"/>"##, |line| xml.raw(line)));
    }
    let mut same_gap = 0;
    if count > 1 && columns.equal_width {
        same_gap = units(columns.spacing);
        if columns.spacing < 0 || columns.spacing * (count as i64 - 1) >= width {
            return Err(DltError::invalid("the space between the columns leaves no width for them"));
        }
    } else if count > 1 {
        if columns.widths.len() != count || columns.spacings.len() != count - 1 {
            return Err(DltError::invalid(format!("{count} columns of their own width need {count} widths and {} spacings", count - 1)));
        }
        if columns.widths.iter().any(|w| *w <= 0) || columns.spacings.iter().any(|s| *s < 0) {
            return Err(DltError::invalid("column widths must be positive and spacings not negative"));
        }
        // Hangul keeps a column and the space after it as shares of the width of the text.
        let total: i64 = columns.widths.iter().chain(&columns.spacings).sum();
        if (total - width).abs() > width / 100 {
            return Err(DltError::invalid(format!("the columns and spaces are {total} EMU wide together, and the text is {width} EMU wide")));
        }
        let share = |emu: i64| (emu as f64 * 32_768.0 / total as f64).round() as i64;
        for (at, width) in columns.widths.iter().enumerate() {
            inner.push_str(&format!(r#"<hp:colSz width="{}" gap="{}"/>"#, share(*width), columns.spacings.get(at).map_or(0, |s| share(*s))));
        }
    }
    let kept = |name: &str, other: &str| old.and_then(|node| node.attribute(name)).unwrap_or(other).to_string();
    let same = i32::from(count == 1 || columns.equal_width);
    let start = format!(
        r#"<hp:colPr id="{}" type="{}" layout="{}" colCount="{count}" sameSz="{same}" sameGap="{same_gap}""#,
        esc_attr(&kept("id", "")).map_err(diag::unsupported)?, kept("type", "NEWSPAPER"), kept("layout", "LEFT")
    );
    let markup = if inner.is_empty() { format!("{start}/>") } else { format!("{start}>{inner}</hp:colPr>") };
    match old {
        Some(node) => {
            let (span, id) = (xml.span(node), node.id());
            work.section_edits[index].replace(span, markup);
            work.rewrite(index, id);
        }
        None => inline::insert_in_head(work, index, 0, &format!("<hp:ctrl>{markup}</hp:ctrl>"))?,
    }
    work.touch(index, 0);
    work.change(section_id);
    Ok(())
}
