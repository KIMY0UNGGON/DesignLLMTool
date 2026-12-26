//! Puts markup into a paragraph at a place of its text. The runs and the text of the paragraph keep their bytes: text around the place
//! is cut into two `hp:t` with the same start tag.
use designllm_contracts::{DltError, DltResult};
use designllm_flow::{LogicalParagraph, OBJECT_REPLACEMENT};
use roxmltree::Node;

use super::edits::open;
use super::{Host, Work};
use crate::diag;
use crate::header::{child_els, is_el};
use crate::section::{flow_paragraph, run_items, RunItem};
use crate::xmlx::{esc_text, Xml, NS_HP};

/// One text column, which Hangul writes after the section properties. Without it, what follows them would count as a part of the
/// section's head (`section::leading_section_head`).
const ONE_COLUMN: &str = r#"<hp:ctrl><hp:colPr id="" type="NEWSPAPER" layout="LEFT" colCount="1" sameSz="1" sameGap="0"/></hp:ctrl>"#;

/// On which side of the hidden items of a place new markup goes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    /// Right after the character before the place.
    Before,
    /// Right before the character after the place.
    After,
}

/// The logical text of the paragraph `host`.
pub(super) fn text_of(host: Host<'_>) -> LogicalParagraph {
    LogicalParagraph::new(&flow_paragraph(host.para))
}

/// Puts `markup`, which is content of an `hp:run`, before grapheme `at` of the paragraph `host`.
pub(super) fn insert(work: &mut Work<'_>, host: Host<'_>, at: u32, side: Side, markup: &str) -> DltResult<()> {
    let logical = text_of(host);
    let at = match logical.graphemes.get(at as usize) {
        Some(grapheme) => grapheme.logical.start,
        None if at as usize == logical.graphemes.len() => logical.text.len(),
        None => return Err(DltError::invalid(format!("offset {at} is past the end of paragraph {}", host.para.id))),
    };
    let xml = &work.sections[host.section];
    let paragraph = xml.node(&host.para.key).ok_or_else(|| diag::malformed("paragraph anchor lost"))?;
    let edits = &mut work.section_edits[host.section];
    let Some(first) = child_els(paragraph, NS_HP, "run").into_iter().next() else {
        let (place, before, after) = open(xml, paragraph);
        edits.replace(place, format!("{before}<hp:run charPrIDRef=\"{}\">{markup}</hp:run>{after}", host.para.base_char_pr));
        return Ok(());
    };
    // The last item before the place, or the text around it.
    let (mut pos, mut last) = (0, None);
    for item in child_els(paragraph, NS_HP, "run").into_iter().flat_map(run_items) {
        let len = match item {
            RunItem::Text(node) => node.text().unwrap_or("").len(),
            RunItem::Atom { .. } => OBJECT_REPLACEMENT.len_utf8(),
            RunItem::SectionProps(_) | RunItem::Hidden { .. } => 0,
        };
        if pos + len > at {
            if let (RunItem::Text(node), true) = (item, pos < at) {
                let cut = xml.span(node).0 + source_offset(xml.raw(node), at - pos).ok_or_else(|| diag::unsupported("the text of the paragraph is written in a form that cannot be cut"))?;
                edits.insert(cut, cut_text(xml, node, markup)?);
                return Ok(());
            }
            break;
        }
        pos += len;
        if len > 0 || side == Side::After {
            last = Some(item);
        }
    }
    match last {
        Some(item) => {
            let (place, text) = after(xml, item, markup)?;
            edits.insert(place, text);
        }
        None => {
            let (place, before, after) = open(xml, first);
            edits.replace(place, format!("{before}{markup}{after}"));
        }
    }
    Ok(())
}

/// Puts `markup` after the section properties, the columns, headers and footers that start the section `section`, where Hangul writes a
/// new header, footer or column definition.
pub(super) fn insert_in_head(work: &mut Work<'_>, section: usize, index: usize, markup: &str) -> DltResult<()> {
    let xml = &work.sections[section];
    let no_text = || diag::unsupported("the target body paragraph needs a text run");
    let paragraph = child_els(xml.doc.root_element(), NS_HP, "p").into_iter().nth(index).ok_or_else(no_text)?;
    let run = child_els(paragraph, NS_HP, "run").into_iter().next().ok_or_else(no_text)?;
    let is_head = |item: &RunItem<'_>| match item {
        RunItem::SectionProps(_) => true,
        RunItem::Hidden { node, in_t: false } => {
            let mut controls = node.children().filter(|c| c.is_element()).peekable();
            is_el(*node, NS_HP, "ctrl") && controls.peek().is_some() && controls.all(|c| matches!(c.tag_name().name(), "colPr" | "header" | "footer"))
        }
        _ => false,
    };
    let (place, text) = match child_els(paragraph, NS_HP, "run").into_iter().flat_map(run_items).take_while(is_head).last() {
        Some(item) => {
            let (at, text) = after(xml, item, markup)?;
            ((at, at), text)
        }
        None => {
            let (place, before, after) = open(xml, run);
            (place, format!("{before}{markup}{after}"))
        }
    };
    work.section_edits[section].replace(place, text);
    Ok(())
}

/// The place right after `item`, and what goes there for `markup`.
pub(super) fn after(xml: &Xml<'_>, item: RunItem<'_>, markup: &str) -> DltResult<(usize, String)> {
    Ok(match item {
        RunItem::SectionProps(node) if !markup.contains("<hp:colPr ") => (node.range().end, format!("{ONE_COLUMN}{markup}")),
        RunItem::SectionProps(node) | RunItem::Hidden { node, in_t: false } | RunItem::Atom { node, in_t: false, .. } => (node.range().end, markup.to_string()),
        RunItem::Text(node) | RunItem::Hidden { node, .. } | RunItem::Atom { node, .. } => match node.next_sibling() {
            Some(_) => (node.range().end, cut_text(xml, node, markup)?),
            None => (node.parent().ok_or_else(|| diag::malformed("text without hp:t"))?.range().end, markup.to_string()),
        },
    })
}

/// `markup` between the two halves of the `hp:t` that holds `node`.
fn cut_text(xml: &Xml<'_>, node: Node<'_, '_>, markup: &str) -> DltResult<String> {
    let text = node.parent().ok_or_else(|| diag::malformed("text without hp:t"))?;
    let start = text.range().start;
    let name = crate::xmlx::qname_at(xml.src, start + 1);
    let end = text.attributes().map(|a| a.range().end).fold(start + 1 + name.len(), usize::max);
    let end = xml.src[end..].find('>').map(|at| end + at + 1).ok_or_else(|| diag::malformed("open start tag"))?;
    Ok(format!("</{name}>{markup}{}", &xml.src[start..end]))
}

/// The byte of `raw`, the source of a text node, at which its text has `wanted` bytes. None inside a reference or a CDATA section.
pub(super) fn source_offset(raw: &str, wanted: usize) -> Option<usize> {
    if raw.contains("<![CDATA[") {
        return None;
    }
    let (mut at, mut len) = (0, 0);
    while len < wanted {
        let rest = &raw[at..];
        let c = rest.chars().next()?;
        let (written, read) = if c == '&' {
            let end = rest.find(';')?;
            let c = match &rest[1..end] {
                "amp" | "lt" | "gt" | "quot" | "apos" => 'a',
                name => match name.strip_prefix("#x") {
                    Some(hex) => char::from_u32(u32::from_str_radix(hex, 16).ok()?)?,
                    None => char::from_u32(name.strip_prefix('#')?.parse().ok()?)?,
                },
            };
            (end + 1, c.len_utf8())
        } else if rest.starts_with("\r\n") {
            (2, 1)
        } else {
            (c.len_utf8(), c.len_utf8())
        };
        at += written;
        len += read;
    }
    (len == wanted).then_some(at)
}

/// `text` as the content of an `hp:t`.
pub(super) fn plain(text: &str) -> DltResult<String> {
    if text.contains(['\n', '\r', '\t']) {
        return Err(diag::unsupported("tabs and line breaks are not supported here: give plain text"));
    }
    esc_text(text).map_err(diag::unsupported)
}

/// The text of an `hp:p` with one run, in the paragraph shape, style and character shape of `shapes`.
pub(super) fn paragraph(id: u64, (para_pr, style, char_pr): (u32, u32, u32), content: &str) -> String {
    format!(
        r#"<hp:p id="{id}" paraPrIDRef="{para_pr}" styleIDRef="{style}" pageBreak="0" columnBreak="0" merged="0"><hp:run charPrIDRef="{char_pr}">{content}</hp:run></hp:p>"#
    )
}

#[cfg(test)]
mod tests {
    use super::source_offset;

    #[test]
    fn a_place_in_the_text_is_found_in_its_source() {
        for (raw, wanted, at) in [("가나", 3, Some(3)), ("a&amp;b", 2, Some(6)), ("&#xAC00;나", 3, Some(8)), ("a\r\nb", 2, Some(3)), ("가", 1, None), ("<![CDATA[a]]>", 1, None)] {
            assert_eq!(source_offset(raw, wanted), at, "{raw}");
        }
    }
}
