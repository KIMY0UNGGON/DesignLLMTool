//! Copy, cut and paste of a Word document's text across paragraphs (record 389).
//!
//! Copying a selection across paragraphs puts its text on the system clipboard, one line per paragraph, and keeps the
//! copy with its formatting here: each piece's runs with their character formatting, and the paragraph mark after every
//! piece but the last with its paragraph's style and format. Cutting is copying and Delete (record 388).
//!
//! Pasting text that holds line breaks ends the paragraph at each break, as Word's paste does (measured:
//! `tests/word-oracle/paragraph_paste.py`):
//! - the first piece joins the text before the caret, the last joins the text after it, and the pieces between become
//!   paragraphs of their own;
//! - the paragraph that holds the last piece keeps the destination's properties (over a selection across paragraphs, the
//!   last selected paragraph's: its mark is the one left), and an empty one made at a paragraph's end keeps them too (a
//!   paste is not Enter, so a style's next style does not apply);
//! - pasted with formatting (the clipboard still holds this app's copy), every other paragraph takes the properties of the
//!   copied mark that ends it, and the text keeps its character formatting; pasted as plain text, every paragraph takes
//!   the destination's properties and the text the formatting where it goes.
//!
//! A copy pasted in the Word document it was taken from, while the copied characters are still there, goes in as Word's paste
//! does: `CopyText` for each piece, so the links and inline pictures come with the text and the character formatting is the
//! copied runs' own (record 395, measured: `tests/word-oracle/paragraph_copy_objects.py`). A cut keeps its pieces in the
//! engine for that (`CopyText` into a `clip:` id in the cut's change set, record 411), so its paste brings them back too. A
//! copy whose characters have changed since pastes its text with its formatting as above.

use designllm_contracts::{FlowDocument, Operation, Paragraph, ParagraphFormat, Style, StylePatch, StyleField, TextRange};
use eframe::egui::Context;

use super::story_range::{range_bounds, range_change, RangeEdit, StoryPoint};

/// A paragraph's properties: its style and format.
type Props = (Option<String>, ParagraphFormat);

/// Part of a copy that lies in one paragraph.
#[derive(Clone, Debug)]
pub(super) struct ClipPiece {
    /// The text and its character formatting, run by run.
    pub(super) runs: Vec<(String, Style)>,
    /// The paragraph mark copied after the piece; `None` for the last piece (its paragraph's mark is not copied).
    pub(super) mark: Option<Props>,
    /// Where the piece was copied from, and the characters there then (objects included): the copy can be pasted from there
    /// while they are the same (record 395).
    pub(super) source: Option<(TextRange, String)>,
    /// Where a cut keeps the piece for its paste (record 411): the cut's `CopyText` into a `clip:` id, which the engine keeps
    /// out of the document and the saved file. Pasted from there when `source` no longer holds the characters.
    pub(super) kept: Option<TextRange>,
}

impl ClipPiece {
    fn text(&self) -> String {
        self.runs.iter().map(|(text, _)| text.as_str()).collect()
    }
}

fn same_props(a: &Props, b: &Props) -> bool {
    a.0 == b.0 && serde_json::to_value(&a.1).ok() == serde_json::to_value(&b.1).ok()
}

impl PartialEq for ClipPiece {
    fn eq(&self, other: &Self) -> bool {
        self.runs == other.runs
            && match (&self.mark, &other.mark) {
                (Some(a), Some(b)) => same_props(a, b),
                (None, None) => true,
                _ => false,
            }
    }
}

/// A copy across paragraphs: the text put on the system clipboard, and its pieces with their formatting.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct StoryClip {
    pub(super) text: String,
    pub(super) pieces: Vec<ClipPiece>,
    /// The artifact the copy was taken from.
    pub(super) artifact_id: Option<String>,
}

/// Text from the clipboard to paste: its pieces between line breaks, with their formatting when it is this app's copy.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Pasted {
    pub(super) pieces: Vec<ClipPiece>,
    pub(super) formatted: bool,
}

/// Line breaks as the clipboard's text has them, made "\n".
fn lines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Whether `text` from the clipboard is `clip`'s.
pub(super) fn is_clip_text(clip: &StoryClip, text: &str) -> bool {
    lines(&clip.text) == lines(text)
}

/// Whether pasting `text` ends a paragraph (it holds a line break).
pub(super) fn breaks_paragraph(text: &str) -> bool {
    text.contains(['\n', '\r'])
}

/// What pasting `text` in artifact `artifact_id` inserts: `clip`'s pieces when the clipboard still holds its text (with
/// where they came from when the clip is of that artifact), else the text's lines, plain.
pub(super) fn pasted(text: &str, clip: Option<&StoryClip>, artifact_id: Option<&str>) -> Pasted {
    let text = lines(text);
    if let Some(clip) = clip.filter(|clip| lines(&clip.text) == text) {
        let mut pieces = clip.pieces.clone();
        if clip.artifact_id.is_none() || clip.artifact_id.as_deref() != artifact_id {
            pieces.iter_mut().for_each(|piece| {
                piece.source = None;
                piece.kept = None;
            });
        }
        return Pasted { pieces, formatted: true };
    }
    let pieces = text.split('\n').map(|line| ClipPiece { runs: vec![(line.to_owned(), Style::default())], mark: None, source: None, kept: None }).collect();
    Pasted { pieces, formatted: false }
}

/// The characters of graphemes `range.start..range.end` of its paragraph, objects included; `None` outside the paragraph.
fn characters(document: &FlowDocument, range: &TextRange) -> Option<String> {
    let paragraph = designllm_flow::tree::find_paragraph(document, &range.paragraph_id)?;
    let logical = designllm_flow::LogicalParagraph::new(paragraph);
    if range.start > range.end || range.end > logical.len() {
        return None;
    }
    let graphemes = &logical.graphemes[range.start as usize..range.end as usize];
    let (Some(first), Some(last)) = (graphemes.first(), graphemes.last()) else { return Some(String::new()) };
    Some(logical.text[first.logical.start..last.logical.end].to_owned())
}

/// Where each piece of `pasted` can be copied from: in `document` while its characters are still there, else where its cut
/// keeps it (record 411); `None` when one cannot. `moved` says whether a change made before the copy moves or takes the
/// characters of a range; such a copy is not used.
fn sources(document: &FlowDocument, pasted: &Pasted, moved: impl Fn(&TextRange) -> bool) -> Option<Vec<TextRange>> {
    if !pasted.formatted {
        return None;
    }
    pasted
        .pieces
        .iter()
        .map(|piece| {
            let live = piece.source.as_ref().filter(|(range, text)| characters(document, range).as_deref() == Some(text.as_str()) && !moved(range));
            live.map(|(range, _)| range.clone()).or_else(|| piece.kept.clone())
        })
        .collect()
}

/// Keeps a cut of `clip` for its paste (record 411): each piece's range and the new `clip:<cut>:<piece>` id it is kept under
/// (`keep_operations` makes the operations, to go before the deletion in its change set), and the pieces told where they are
/// kept.
pub(super) fn keep_cut(clip: &mut StoryClip) -> Vec<Kept> {
    let cut = designllm_contracts::new_id();
    let mut kept = Vec::new();
    for (index, piece) in clip.pieces.iter_mut().enumerate() {
        piece.kept = None;
        let Some((range, _)) = piece.source.as_ref().filter(|(range, _)| range.start < range.end) else { continue };
        let id = format!("clip:{cut}:{index}");
        piece.kept = Some(TextRange { paragraph_id: id.clone(), start: 0, end: range.end - range.start });
        kept.push(Kept { source: range.clone(), id });
    }
    kept
}

/// The `CopyText` operations that keep a cut (`keep_cut`).
pub(super) fn keep_operations(kept: &[Kept]) -> Vec<Operation> {
    kept.iter().map(|kept| Operation::CopyText { source: kept.source.clone(), paragraph_id: kept.id.clone(), at: 0 }).collect()
}

/// A piece of a cut and the `clip:` id it is kept under (`keep_cut`).
#[derive(Clone, Debug)]
pub(super) struct Kept {
    pub(super) source: TextRange,
    pub(super) id: String,
}

impl PartialEq for Kept {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

/// The copy of `ranges` (one per paragraph, in document order, as `range_texts` gives them). Inline objects are left out.
pub(super) fn clip_of(document: &FlowDocument, ranges: &[TextRange]) -> Option<StoryClip> {
    let mut pieces = Vec::new();
    for (index, range) in ranges.iter().enumerate() {
        let paragraph = designllm_flow::tree::find_paragraph(document, &range.paragraph_id)?;
        let logical = designllm_flow::LogicalParagraph::new(paragraph);
        let mut runs: Vec<(String, Style)> = Vec::new();
        for grapheme in logical.graphemes.iter().take(range.end as usize).skip(range.start as usize) {
            if grapheme.protected {
                continue;
            }
            let text = &logical.text[grapheme.logical.clone()];
            let style = grapheme.pieces.first().and_then(|piece| paragraph.runs.get(piece.run)).map(|run| run.style.clone()).unwrap_or_default();
            match runs.last_mut() {
                Some((last, last_style)) if *last_style == style => last.push_str(text),
                _ => runs.push((text.to_owned(), style)),
            }
        }
        let mark = (index + 1 < ranges.len()).then(|| (paragraph.style_ref.clone(), paragraph.format.clone()));
        let source = characters(document, range).map(|text| (range.clone(), text));
        pieces.push(ClipPiece { runs, mark, source, kept: None });
    }
    let newline = if cfg!(windows) { "\r\n" } else { "\n" };
    let text = pieces.iter().map(ClipPiece::text).collect::<Vec<_>>().join(newline);
    Some(StoryClip { text, pieces, artifact_id: None })
}

/// Puts `clip`'s text on the system clipboard.
pub(super) fn copy_clip(ctx: &Context, clip: &StoryClip) {
    ctx.copy_text(clip.text.clone());
}

fn grapheme_len(text: &str) -> u32 {
    use unicode_segmentation::UnicodeSegmentation;
    text.graphemes(true).count() as u32
}

fn props_of(paragraph: &Paragraph) -> Props {
    (paragraph.style_ref.clone(), paragraph.format.clone())
}

/// The character formatting text inserted at grapheme `at` of `paragraph` takes: the run it goes into.
fn style_at(paragraph: &Paragraph, at: u32) -> Option<Style> {
    let logical = designllm_flow::LogicalParagraph::new(paragraph);
    let (run, _) = logical.insertion_point(at)?;
    paragraph.runs.get(run).map(|run| run.style.clone())
}

/// The character fields of `source` that `base` does not have.
fn style_patch(source: &Style, base: Option<&Style>) -> Option<StylePatch> {
    let mut patch = StylePatch::default();
    let differs = |pick: &dyn Fn(&Style) -> String| base.is_none_or(|base| pick(base) != pick(source));
    if differs(&|s| s.font_family.clone()) {
        patch.font_family = Some(source.font_family.clone());
    }
    if differs(&|s| format!("{:?}", s.east_asia_family)) {
        match &source.east_asia_family {
            Some(face) => patch.east_asia_family = Some(face.clone()),
            None => {
                patch.clear.insert(StyleField::EastAsiaFamily);
            }
        }
    }
    if differs(&|s| s.font_size.to_string()) {
        patch.font_size = Some(source.font_size);
    }
    if differs(&|s| s.color.to_ascii_lowercase()) {
        patch.color = Some(source.color.clone());
    }
    if differs(&|s| s.bold.to_string()) {
        patch.bold = Some(source.bold);
    }
    if differs(&|s| s.italic.to_string()) {
        patch.italic = Some(source.italic);
    }
    if differs(&|s| s.underline.unwrap_or(false).to_string()) {
        patch.underline = Some(source.underline.unwrap_or(false));
    }
    if differs(&|s| s.strikethrough.unwrap_or(false).to_string()) {
        patch.strikethrough = Some(source.strikethrough.unwrap_or(false));
    }
    if differs(&|s| format!("{:?}", s.baseline)) {
        match source.baseline {
            Some(baseline) => patch.baseline = Some(baseline),
            None => {
                patch.clear.insert(StyleField::Baseline);
            }
        }
    }
    (patch != StylePatch::default()).then_some(patch)
}

/// The operations that give `paragraph_id` the properties `props`.
fn set_props(document: &FlowDocument, paragraph_id: &str, props: &Props) -> Vec<Operation> {
    let mut operations = Vec::new();
    let style = props.0.clone().or_else(|| document.styles.contains_key("Normal").then(|| "Normal".to_owned()));
    if let Some(style) = style.filter(|style| document.styles.contains_key(style)) {
        operations.push(Operation::SetParagraphStyle { paragraph_id: paragraph_id.to_owned(), style });
    }
    operations.push(Operation::SetParagraphFormat { paragraph_id: paragraph_id.to_owned(), format: props.1.clone() });
    operations
}

/// Pastes `pasted` into paragraph `paragraph_id` at grapheme `at` (nothing selected there any more). `after` is how many
/// graphemes follow `at`, `tail` the properties the paragraph has (the last pasted piece's paragraph keeps them), and
/// `base` the character formatting text inserted at `at` takes. Returns the operations and where the caret goes: after
/// the last piece.
fn paste_at(document: &FlowDocument, (paragraph_id, at): (&str, u32), after: u32, tail: &Props, base: Option<&Style>, pasted: &Pasted, copies: Option<Vec<TextRange>>) -> (Vec<Operation>, StoryPoint) {
    if let Some(copies) = copies {
        return paste_copies(document, paragraph_id, at, after, tail, pasted, &copies);
    }
    let texts: Vec<String> = pasted.pieces.iter().map(ClipPiece::text).collect();
    let last = texts.len() - 1;
    let mut operations = Vec::new();
    let all: String = texts.concat();
    if !all.is_empty() {
        operations.push(Operation::ReplaceText { range: TextRange { paragraph_id: paragraph_id.to_owned(), start: at, end: at }, text: all });
    }
    // Where each piece ends, and the paragraph each piece lands in.
    let mut ends = Vec::with_capacity(texts.len());
    let mut offset = at;
    for text in &texts {
        offset += grapheme_len(text);
        ends.push(offset);
    }
    let ids: Vec<String> = (0..texts.len()).map(|index| if index == 0 { paragraph_id.to_owned() } else { designllm_contracts::new_id() }).collect();
    // From the end, so each new paragraph goes right after the edited one, before the ones made already.
    for index in (0..last).rev() {
        operations.push(Operation::SplitParagraph { paragraph_id: paragraph_id.to_owned(), offset: ends[index], new_paragraph_id: ids[index + 1].clone() });
        // A split at the paragraph's end gives the new paragraph the style's next style; a paste does not.
        let at_end = if index + 1 == last { grapheme_len(&texts[last]) + after == 0 } else { texts[index + 1].is_empty() };
        if at_end {
            operations.extend(set_props(document, &ids[index + 1], tail));
        }
    }
    if pasted.formatted {
        for (index, piece) in pasted.pieces.iter().enumerate() {
            if let Some(mark) = piece.mark.as_ref().filter(|mark| !same_props(mark, tail)) {
                operations.extend(set_props(document, &ids[index], mark));
            }
            let mut from = if index == 0 { at } else { 0 };
            for (text, style) in &piece.runs {
                let to = from + grapheme_len(text);
                if let Some(patch) = style_patch(style, base) {
                    operations.push(Operation::SetTextStyleRange { range: TextRange { paragraph_id: ids[index].clone(), start: from, end: to }, patch });
                }
                from = to;
            }
        }
    }
    (operations, StoryPoint { paragraph_id: ids[last].clone(), at: grapheme_len(&texts[last]) })
}

/// Pastes `pasted` as copies of `copies` (one range per piece, `CopyText`): the paragraph ends at `at` once for each line
/// break first, so the copied characters, which are in other paragraphs or before `at`, stay where they are; then each piece is
/// copied into its paragraph. A paragraph a break makes at the paragraph's end keeps the properties `tail` (a paste is not
/// Enter), and the copied marks give the others theirs.
fn paste_copies(document: &FlowDocument, paragraph_id: &str, at: u32, after: u32, tail: &Props, pasted: &Pasted, copies: &[TextRange]) -> (Vec<Operation>, StoryPoint) {
    let last = copies.len() - 1;
    let ids: Vec<String> = (0..copies.len()).map(|index| if index == 0 { paragraph_id.to_owned() } else { designllm_contracts::new_id() }).collect();
    let mut operations = Vec::new();
    for index in (1..=last).rev() {
        operations.push(Operation::SplitParagraph { paragraph_id: paragraph_id.to_owned(), offset: at, new_paragraph_id: ids[index].clone() });
        if index < last || after == 0 {
            operations.extend(set_props(document, &ids[index], tail));
        }
    }
    for (index, piece) in pasted.pieces.iter().enumerate() {
        if let Some(mark) = piece.mark.as_ref().filter(|mark| !same_props(mark, tail)) {
            operations.extend(set_props(document, &ids[index], mark));
        }
    }
    for (index, source) in copies.iter().enumerate().filter(|(_, source)| source.start < source.end) {
        operations.push(Operation::CopyText { source: source.clone(), paragraph_id: ids[index].clone(), at: if index == 0 { at } else { 0 } });
    }
    let length = copies[last].end - copies[last].start;
    (operations, StoryPoint { paragraph_id: ids[last].clone(), at: if last == 0 { at + length } else { length } })
}

/// The change pasting `pasted` over graphemes `start..end` of paragraph `paragraph_id` makes, and where the caret goes.
pub(super) fn paste_in_paragraph(document: &FlowDocument, paragraph_id: &str, start: u32, end: u32, pasted: &Pasted) -> Option<(Vec<Operation>, StoryPoint)> {
    let paragraph = designllm_flow::tree::find_paragraph(document, paragraph_id)?;
    let length = designllm_flow::LogicalParagraph::new(paragraph).len();
    let mut operations = Vec::new();
    if start < end {
        operations.push(Operation::ReplaceText { range: TextRange { paragraph_id: paragraph_id.to_owned(), start, end }, text: String::new() });
    }
    let base = style_at(paragraph, if start > 0 { start } else { end });
    // Characters copied from this paragraph after the caret move with the deletion or the line breaks: those are pasted as text.
    let single = pasted.pieces.len() == 1;
    let copies = sources(document, pasted, |range| range.paragraph_id == paragraph_id && range.end > start && !(single && start == end));
    let (paste, caret) = paste_at(document, (paragraph_id, start), length.saturating_sub(end), &props_of(paragraph), base.as_ref(), pasted, copies);
    operations.extend(paste);
    Some((operations, caret))
}

/// The change pasting `pasted` over the selection from `anchor` to `focus` makes, and where the caret goes: the selection
/// goes as typing over it takes it (record 388), the paragraph left keeps the last selected paragraph's properties, and
/// the text goes in where the selection began.
pub(super) fn paste_over_range(document: &FlowDocument, anchor: &StoryPoint, focus: &StoryPoint, pasted: &Pasted) -> Result<(Vec<Operation>, StoryPoint), String> {
    let (start, end, _) = range_bounds(document, anchor, focus);
    let (mut operations, caret) = range_change(document, anchor, focus, &RangeEdit::Type(String::new()), false)?;
    let find = |id: &str| designllm_flow::tree::find_paragraph(document, id).ok_or_else(|| "선택한 문단을 찾지 못했습니다".to_owned());
    let (first, last) = (find(&start.paragraph_id)?, find(&end.paragraph_id)?);
    let tail = props_of(last);
    if caret.paragraph_id != end.paragraph_id && !same_props(&props_of(find(&caret.paragraph_id)?), &tail) {
        operations.extend(set_props(document, &caret.paragraph_id, &tail));
    }
    // What follows the caret is what followed the selection in its last paragraph.
    let after = designllm_flow::LogicalParagraph::new(last).len().saturating_sub(end.at);
    let base = if start.at > 0 { style_at(first, start.at) } else { style_at(last, end.at) };
    // Characters copied from the selected paragraphs move with the selection's removal: those are pasted as text.
    let selected: Vec<String> = super::story_range::range_texts(document, anchor, focus).into_iter().map(|range| range.paragraph_id).collect();
    let copies = sources(document, pasted, |range| selected.contains(&range.paragraph_id));
    let (paste, caret) = paste_at(document, (&caret.paragraph_id, caret.at), after, &tail, base.as_ref(), pasted, copies);
    operations.extend(paste);
    Ok((operations, caret))
}

impl super::DesktopApp {
    /// Copies the selection across paragraphs: its text to the system clipboard, and with its formatting here.
    pub(super) fn copy_story_range(&mut self, ctx: &Context, document: &FlowDocument, range: &super::story_range::StoryRange) {
        let ranges = super::story_range::range_texts(document, &range.anchor, &range.focus);
        if let Some(mut clip) = clip_of(document, &ranges) {
            copy_clip(ctx, &clip);
            clip.artifact_id = self.artifact.as_ref().map(|artifact| artifact.id.clone());
            self.story_clip = Some(clip);
        }
    }
}
