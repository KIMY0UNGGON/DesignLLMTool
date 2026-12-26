//! The Word Home tab (a DOCX artifact), in Word's groups: 실행 취소, 클립보드, 글꼴, 단락, 스타일, 편집. Each control is a command id
//! that the flow engine runs, and `DOCX_HOME_COMMANDS` lists the commands the tab draws. A control whose command does not run
//! for DOCX is left out, so no drawn control is a dead button: the Word Home controls the engine lacks are listed in
//! docs/office/word-ribbon-map.md.

use super::*;
use super::widgets::{colour_split_button_with, font_family_combo, font_size_combo, RibbonGroup};
use crate::app::doc_tree::find_paragraph_in_flow;
use designllm_contracts::{
    ArtifactBody, Feature, FlowBlock, FlowDocument, FlowStyleInfo, FlowStyleKind, Paragraph, Style, TextBaseline, TextListKind, TextRange,
    TextRun, EMU_PER_PT,
};
use egui::{Color32, Id};
use serde_json::{json, Value};

/// Every command id the Home tab draws. A control whose command is not enabled is greyed out, not left out.
pub(super) const DOCX_HOME_COMMANDS: &[&str] = &[
    "edit.undo", "edit.redo", "doc.paste", "doc.cut", "doc.copy", "text.style_range", "doc.paragraph_format", "doc.paragraph_style",
    "doc.named_style", "edit.find", "edit.replace", "doc.change_case", "doc.shading", "doc.borders",
    "doc.format_painter", "doc.list_template", "doc.list_indent", "view.formatting_marks", "edit.select_all",
];

/// Word's 대/소문자 바꾸기 menu, in its order: the command's `case` and the menu text.
const CHANGE_CASE: [(&str, &str); 5] = [
    ("sentence", "문장의 첫 글자를 대문자로"),
    ("lower", "모두 소문자로"),
    ("upper", "모두 대문자로"),
    ("title", "각 단어의 첫 글자를 대문자로"),
    ("toggle", "대/소문자 전환"),
];

/// Word's 테두리 menu entries the engine writes: the sides (`doc.borders`) and the menu text. 테두리 없음 has no side.
const BORDERS: [(&[&str], &str); 6] = [
    (&["bottom"], "아래쪽 테두리"),
    (&["top"], "위쪽 테두리"),
    (&["left"], "왼쪽 테두리"),
    (&["right"], "오른쪽 테두리"),
    (&[], "테두리 없음"),
    (&["top", "left", "bottom", "right"], "바깥쪽 테두리"),
];

/// Word's 텍스트 강조 색 menu, in its order (5 by 3): the `w:highlight` colours as Word 16 prints them (props.rs `HIGHLIGHTS`).
/// White is a Word highlight value but not in the menu.
pub(super) const HIGHLIGHTS: [(Color32, &str); 15] = [
    (Color32::from_rgb(0xFF, 0xFF, 0x00), "노랑"),
    (Color32::from_rgb(0x00, 0xFF, 0x00), "밝은 녹색"),
    (Color32::from_rgb(0x00, 0xFF, 0xFF), "옥색"),
    (Color32::from_rgb(0xFF, 0x00, 0xFF), "분홍"),
    (Color32::from_rgb(0x00, 0x00, 0xFF), "파랑"),
    (Color32::from_rgb(0xFF, 0x00, 0x00), "빨강"),
    (Color32::from_rgb(0x00, 0x00, 0x8B), "진한 파랑"),
    (Color32::from_rgb(0x00, 0x8B, 0x8B), "청록"),
    (Color32::from_rgb(0x00, 0x64, 0x00), "녹색"),
    (Color32::from_rgb(0x80, 0x00, 0x80), "보라"),
    (Color32::from_rgb(0x8B, 0x00, 0x00), "진한 빨강"),
    (Color32::from_rgb(0x80, 0x80, 0x00), "진한 노랑"),
    (Color32::from_rgb(0xA9, 0xA9, 0xA9), "회색 50%"),
    (Color32::from_rgb(0xD3, 0xD3, 0xD3), "회색 25%"),
    (Color32::from_rgb(0x00, 0x00, 0x00), "검정"),
];

/// Word's 텍스트 강조 색 split button: the main button applies the last colour (yellow at first), the menu picks one of Word's
/// colours or 색 없음. `Some(None)` is 색 없음.
fn highlight_button(ui: &mut Ui, last: Color32) -> Option<Option<Color32>> {
    let mut result = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let main = glyph_button(ui, "ab", "텍스트 강조 색", None);
        ui.painter().line_segment([egui::pos2(main.rect.left() + 3.0, main.rect.bottom() - 2.0), egui::pos2(main.rect.right() - 3.0, main.rect.bottom() - 2.0)], egui::Stroke::new(3.0, last));
        if main.clicked() {
            result = Some(Some(last));
        }
        let arrow = crate::widgets::split_chevron(ui, &theme::ribbon_palette(ui.ctx()), "텍스트 강조 색");
        egui::Popup::from_toggle_button_response(&arrow).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
            for row in HIGHLIGHTS.chunks(5) {
                ui.horizontal(|ui| {
                    for (colour, name) in row {
                        let swatch = ui.add(egui::Button::new("").fill(*colour).min_size(egui::Vec2::splat(18.0)));
                        crate::ui_record::note(ui, &crate::i18n::tr(name), &swatch);
                        crate::widgets::accessible_name(&swatch, &crate::i18n::tr(name));
                        if swatch.on_hover_text(crate::i18n::tr(name)).clicked() {
                            result = Some(Some(*colour));
                            ui.close();
                        }
                    }
                });
            }
            if ui.button(crate::i18n::tr("색 없음")).clicked() {
                result = Some(None);
                ui.close();
            }
        });
    });
    result
}

/// Word's font size list, which 글꼴 크기 크게 and 작게 step through (past 72 pt they step by 10 pt).
const FONT_SIZES: [f32; 17] = [8.0, 9.0, 10.0, 10.5, 11.0, 12.0, 14.0, 16.0, 18.0, 20.0, 22.0, 24.0, 26.0, 28.0, 36.0, 48.0, 72.0];

/// The next size up (`grow`) or down from `size` in Word's list.
pub(super) fn step_font_size(size: f32, grow: bool) -> f32 {
    if grow {
        FONT_SIZES.iter().copied().find(|step| *step > size + 0.01).unwrap_or(((size / 10.0).floor() + 1.0) * 10.0).min(1638.0)
    } else if size > 72.0 + 0.01 {
        (((size / 10.0).ceil() - 1.0) * 10.0).max(72.0)
    } else {
        FONT_SIZES.iter().rev().copied().find(|step| *step < size - 0.01).unwrap_or((size - 1.0).max(1.0))
    }
}

/// The space 단락 앞에 공백 추가 and 단락 뒤에 공백 추가 put in, in points (unmeasured against Word; see the ribbon map).
pub(super) const PARAGRAPH_SPACE_PT: f64 = 12.0;

/// A ribbon button whose icon is a text glyph (x², x₂), drawn as `widgets::icon_button` draws an icon.
pub(super) fn glyph_button(ui: &mut Ui, glyph: &str, label: &str, selected: Option<bool>) -> egui::Response {
    let p = theme::ribbon_palette(ui.ctx());
    let label = crate::i18n::tr(label);
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(24.0), egui::Sense::click());
    if selected == Some(true) || response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, theme::RADIUS_SMALL, if selected == Some(true) { p.accent_soft } else { p.surface_2 });
    }
    let ink = if ui.is_enabled() { p.ink } else { p.ink_3 };
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, glyph, theme::font(theme::Type::Body), ink);
    crate::widgets::control_info(&response, &label, egui::accesskit::Role::Button, selected);
    crate::widgets::focus_ring(ui, &response, &p);
    crate::ui_record::note(ui, label.as_ref(), &response);
    response.on_hover_text(label)
}

/// The colours offered in the text colour menu: the palette of the PowerPoint tab (slides.rs), then black and white.
pub(super) const PALETTE: [Color32; 10] = [
    Color32::from_rgb(0x00, 0x72, 0xB2),
    Color32::from_rgb(0xE6, 0x9F, 0x00),
    Color32::from_rgb(0x56, 0xB4, 0xE9),
    Color32::from_rgb(0x00, 0x9E, 0x73),
    Color32::from_rgb(0xF0, 0xE4, 0x42),
    Color32::from_rgb(0xD5, 0x5E, 0x00),
    Color32::from_rgb(0xCC, 0x79, 0xA7),
    Color32::from_rgb(0x99, 0x99, 0x99),
    Color32::from_rgb(0x00, 0x00, 0x00),
    Color32::from_rgb(0xFF, 0xFF, 0xFF),
];

/// The line spacing menu: Word's multiples, sent as `line_spacing_percent` (percent of the natural line height).
pub(super) const LINE_SPACING: [(u32, &str); 6] = [(100, "1.0"), (115, "1.15"), (150, "1.5"), (200, "2.0"), (250, "2.5"), (300, "3.0")];

/// The bullet menu: one glyph each, as the engine takes a bullet marker.
const BULLET_STYLES: [&str; 3] = ["•", "◦", "▪"];
/// The numbering menu: the marker text, `%1` being the number, and its label.
const NUMBER_STYLES: [(&str, &str); 3] = [("%1.", "1."), ("%1)", "1)"), ("(%1)", "(1)")];
/// Word's 다단계 목록 gallery entries 1 to 4 (ko-KR), each shown by its first two levels.
const MULTILEVEL_GALLERY: [(u8, &str); 4] = [(1, "1 · 1.1 · 1.1.1"), (2, "1. · 1.1. · 1.1.1."), (3, "１ · １-１ · １-１-１"), (4, "１ · 가) · ①")];

/// The `list` argument of `doc.paragraph_format` for a kind.
fn list_arg(kind: TextListKind) -> &'static str {
    match kind {
        TextListKind::Bullet => "bullet",
        TextListKind::Numbered => "numbered",
    }
}

/// `#RRGGBB`, the form the text style takes.
pub(super) fn hex(color: Color32) -> String {
    format!("#{:02X}{:02X}{:02X}", color.r(), color.g(), color.b())
}

/// The text state the controls show. Each toggle is on only when every run of the target has it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct TextState {
    pub(super) bold: bool,
    pub(super) italic: bool,
    underline: bool,
    strike: bool,
    superscript: bool,
    subscript: bool,
}

impl TextState {
    fn of(runs: &[&TextRun]) -> Option<Self> {
        runs.first()?;
        Some(Self {
            bold: runs.iter().all(|run| run.style.bold),
            italic: runs.iter().all(|run| run.style.italic),
            underline: runs.iter().all(|run| run.style.underline == Some(true)),
            strike: runs.iter().all(|run| run.style.strikethrough == Some(true)),
            superscript: runs.iter().all(|run| run.style.baseline == Some(TextBaseline::Superscript)),
            subscript: runs.iter().all(|run| run.style.baseline == Some(TextBaseline::Subscript)),
        })
    }
}

/// The runs of the characters the text controls read: the range's. `None` when the range is empty, outside the paragraph, or
/// covers an inline object.
fn styled_runs<'a>(paragraph: &'a Paragraph, range: &TextRange) -> Option<Vec<&'a TextRun>> {
    let logical = designllm_flow::LogicalParagraph::new(paragraph);
    let (start, end) = (range.start as usize, range.end as usize);
    if start >= end {
        return None;
    }
    let graphemes = logical.graphemes.get(start..end)?;
    if graphemes.iter().any(|grapheme| grapheme.protected) {
        return None;
    }
    let runs: Vec<&TextRun> = graphemes
        .iter()
        .flat_map(|grapheme| &grapheme.pieces)
        .filter_map(|piece| paragraph.runs.get(piece.run))
        .collect();
    (!runs.is_empty()).then_some(runs)
}

/// The word the caret touches: the character before it, else the one after it, else the next word. A word is a run of
/// characters that are not white space and not inline objects. `None` when the paragraph has no word after the caret.
pub(crate) fn word_at(paragraph: &Paragraph, offset: u32) -> Option<(u32, u32)> {
    let logical = designllm_flow::LogicalParagraph::new(paragraph);
    let is_word = |index: usize| {
        logical
            .graphemes
            .get(index)
            .is_some_and(|grapheme| !grapheme.protected && !logical.text[grapheme.logical.clone()].trim().is_empty())
    };
    let at = offset as usize;
    let touched = if at > 0 && is_word(at - 1) {
        at - 1
    } else if is_word(at) {
        at
    } else {
        (at..logical.graphemes.len()).find(|&index| is_word(index))?
    };
    let mut start = touched;
    while start > 0 && is_word(start - 1) {
        start -= 1;
    }
    let mut end = touched + 1;
    while is_word(end) {
        end += 1;
    }
    Some((start as u32, end as u32))
}

/// The paragraph with `id`, in any section or table cell.
fn paragraph_in<'a>(flow: &'a FlowDocument, id: &str) -> Option<&'a Paragraph> {
    flow.sections.iter().flat_map(|section| &section.blocks).find_map(|block| find_paragraph_in_flow(block, id))
}

/// The first paragraph of the first section: where the caret is when nothing is selected, as Word places it on opening.
fn first_paragraph(flow: &FlowDocument) -> Option<&Paragraph> {
    flow.sections.iter().flat_map(|section| &section.blocks).find_map(|block| match block {
        FlowBlock::Paragraph(paragraph) => Some(paragraph),
        _ => None,
    })
}

/// What the tab shows and acts on, copied out of the document so the controls can act on the window while they are drawn.
#[derive(Default)]
pub(super) struct DocxState {
    /// The paragraph the paragraph controls act on (the caret's, else the first paragraph).
    pub(super) caret: Option<String>,
    /// The caret's offset in that paragraph (the end of the selection), for the insert commands.
    pub(super) offset: u32,
    /// The space before and after the caret's paragraph, and its left and right indents, in points.
    pub(super) space_before: f64,
    pub(super) space_after: f64,
    pub(super) left_pt: f64,
    pub(super) right_pt: f64,
    /// The first line's indent of the caret's paragraph, in points (negative for a hanging one).
    pub(super) first_pt: f64,
    pub(super) align: String,
    /// The percent multiple of the caret's paragraph; `None` for an exact pitch or no paragraph.
    pub(super) line: Option<u32>,
    /// The list kind of the caret's paragraph; `None` when it is in no list.
    pub(super) list: Option<TextListKind>,
    /// The characters the text controls act on: the selected characters, else the word at the caret.
    pub(super) target: Option<TextRange>,
    pub(super) text: Option<TextState>,
    /// The font the font controls show: the target's first run, else the caret paragraph's, else its style's, else Normal's.
    pub(super) shown: Style,
    /// The paragraph style of the caret's paragraph (`None`: the default paragraph style).
    pub(super) style: Option<String>,
    /// The selected characters, when the selection is not empty (복사 and 잘라내기 act on them).
    pub(super) selected: Option<TextRange>,
}

pub(super) fn docx_state(flow: &FlowDocument, selection: Option<&TextRange>) -> DocxState {
    let selected = selection.and_then(|range| paragraph_in(flow, &range.paragraph_id).map(|paragraph| (range, paragraph)));
    let (paragraph, offset, selected_range) = match selected {
        Some((range, paragraph)) => (Some(paragraph), range.start, (range.start < range.end).then(|| range.clone())),
        None => (first_paragraph(flow), 0, None),
    };
    let caret_end = selected.map_or(0, |(range, _)| range.end);
    let selected_chars = selected_range.clone();
    let Some(paragraph) = paragraph else { return DocxState::default() };
    let candidate = selected_range.or_else(|| {
        word_at(paragraph, offset).map(|(start, end)| TextRange { paragraph_id: paragraph.id.clone(), start, end })
    });
    let runs = candidate.as_ref().and_then(|range| styled_runs(paragraph, range));
    let text = runs.as_ref().and_then(|runs| TextState::of(runs));
    let target = candidate.filter(|_| text.is_some());
    let shown = runs
        .as_ref()
        .and_then(|runs| runs.first().map(|run| run.style.clone()))
        .or_else(|| paragraph.runs.first().map(|run| run.style.clone()))
        .or_else(|| flow.styles.get(paragraph.style_ref.as_deref().unwrap_or("Normal")).cloned())
        .or_else(|| flow.styles.get("Normal").cloned())
        .unwrap_or_default();
    let points = |emu: i64| emu as f64 / EMU_PER_PT as f64;
    DocxState {
        caret: Some(paragraph.id.clone()),
        offset: caret_end,
        space_before: points(paragraph.format.space_before),
        space_after: points(paragraph.format.space_after),
        left_pt: points(paragraph.format.left_indent),
        right_pt: points(paragraph.format.right_indent),
        first_pt: points(paragraph.format.indent),
        align: paragraph.format.align.clone(),
        // A percent is set whenever the paragraph has proportional spacing; with no percent and no pitch it is single spacing.
        line: paragraph.format.line_spacing_percent.or_else(|| (paragraph.format.line_spacing == 0).then_some(100)),
        list: paragraph.format.list.as_ref().map(|list| list.kind),
        target,
        text,
        shown,
        style: paragraph.style_ref.clone(),
        selected: selected_chars,
    }
}

/// The text command's arguments for `target`, with one more argument.
pub(super) fn target_args(target: &TextRange, key: &str, value: Value) -> Value {
    let mut args = json!({ "paragraph_id": target.paragraph_id, "start": target.start, "end": target.end });
    args[key] = value;
    args
}

/// The characters a character command acts on at `range`: the selected ones, else the word at the caret.
pub(in crate::app) fn docx_characters(flow: &FlowDocument, range: &TextRange) -> Option<TextRange> {
    docx_state(flow, Some(range)).target
}

/// A group in the shared ribbon layout: the fixed body and label row of `RibbonGroup`, which draws its own separator. A
/// collapsed group is a menu button, as in the other tabs (`ribbon_group`).
pub(super) fn group(ui: &mut Ui, label: &str, collapsed: bool, contents: impl FnOnce(&mut Ui)) {
    if collapsed {
        ui.menu_button(crate::i18n::tr(label), contents);
        ui.separator();
    } else {
        RibbonGroup { label: &crate::i18n::tr(label) }.show(ui, contents);
    }
}

impl DesktopApp {
    pub(super) fn paragraph_frame_buttons(&mut self, ui: &mut Ui, shading_on: bool, borders_on: bool, frame_target: &serde_json::Value) {
        // Word's 음영: the main button applies the last colour, the menu picks one or 색 없음.
        ui.add_enabled_ui(shading_on, |ui| {
            let last_id = Id::new("docx-shading-colour");
            let last = ui.ctx().data(|data| data.get_temp::<Option<Color32>>(last_id)).unwrap_or(None);
            if let Some(chosen) = colour_split_button_with(ui, "fill-solid", "음영", false, last, PALETTE, true) {
                ui.ctx().data_mut(|data| data.insert_temp(last_id, chosen));
                let mut args = frame_target.clone();
                args["color"] = json!(chosen.map_or_else(|| "none".to_owned(), hex));
                self.invoke_ui("doc.shading", args);
            }
        });
        // Word's 테두리 menu: each side toggles on the paragraph; on selected characters any side is Word's box.
        ui.add_enabled_ui(borders_on, |ui| {
            let button = widgets::icon_button(ui, "border-solid", "테두리", None);
            egui::Popup::from_toggle_button_response(&button)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    for (sides, label) in BORDERS {
                        if ui.button(crate::i18n::tr(label)).clicked() {
                            let mut args = frame_target.clone();
                            args["sides"] = json!(sides);
                            self.invoke_ui("doc.borders", args);
                            ui.close();
                        }
                    }
                });
        });
    }

    /// The Word Home tab: 실행 취소 · 글꼴 · 단락 · 편집 (찾기, 바꾸기). The text controls act on the selected characters, or the word at the caret, and the
    /// paragraph controls on the caret's paragraph (the first one when nothing is selected).
    pub(super) fn docx_home(&mut self, ui: &mut Ui, p: &theme::Palette, available: f32, ready: bool) {
        // The commands this window can run now. A control shows its command's state, so a greyed control has a reason.
        let live: Vec<&'static str> =
            DOCX_HOME_COMMANDS.iter().copied().filter(|id| ready && self.command_enabled_for_current_kind(id)).collect();
        let on = |id: &str| live.iter().any(|live_id| *live_id == id);
        let selection = self.context.as_ref().and_then(|c| c.selection.text_range.clone());
        // 모두 선택 (record 384): the controls show the first selected paragraph and act on every one; the commands that act
        // on one paragraph's characters only are off.
        let story = self.story_selected();
        let shown_range = selection.clone().or_else(|| self.story_first_range());
        let state = match self.artifact.as_ref().map(|artifact| &artifact.body) {
            Some(ArtifactBody::Flow(flow)) => docx_state(flow, shown_range.as_ref()),
            _ => DocxState::default(),
        };
        let text_on = on("text.style_range") && state.target.is_some() && self.feature_edit_supported(Feature::TextStyle);
        let paragraph_on =
            on("doc.paragraph_format") && state.caret.is_some() && self.feature_edit_supported(Feature::ParagraphFormat);
        let style_on = on("doc.named_style") && self.feature_edit_supported(Feature::NamedStyles);
        let apply_style_on = on("doc.paragraph_style") && state.caret.is_some() && self.feature_edit_supported(Feature::NamedStyles);
        let copy_on = on("doc.copy") && state.selected.is_some() && !story;
        let cut_on = on("doc.cut") && state.selected.is_some() && !story;
        let paste_on = on("doc.paste") && state.caret.is_some() && !story;
        let case_on = on("doc.change_case") && state.target.is_some() && !story;
        let shading_on = on("doc.shading") && state.caret.is_some() && !story;
        let borders_on = on("doc.borders") && state.caret.is_some() && !story;
        let painter_on = on("doc.format_painter") && state.caret.is_some();
        let painter_armed = self.doc_painter.is_some();
        // 테두리 and 음영 act on the selected characters, else on the caret's paragraph (the command decides which).
        let frame_target = match (&state.selected, &state.caret) {
            (Some(range), _) => json!({ "paragraph_id": range.paragraph_id, "start": range.start, "end": range.end }),
            (None, Some(caret)) => json!({ "paragraph_id": caret }),
            (None, None) => json!({}),
        };
        // 붙여넣기 replaces the selection; with none it goes in at the caret (the start of the first paragraph at first).
        let paste_at = match (&selection, &state.caret) {
            (Some(_), _) => json!({}),
            (None, Some(caret)) => json!({ "paragraph_id": caret, "start": state.offset, "end": state.offset }),
            (None, None) => json!({}),
        };
        // Like Word's, the style gallery shows as many quick styles as the window has room for (at least one); the chevron
        // lists them all.
        let fixed: f32 = 110.0 + 130.0 + 400.0 + 360.0 + 150.0;
        let shown = (((available - fixed - GALLERY_FRAME) / GALLERY_TILE).floor().max(1.0) as usize).min(GALLERY_SHOWN);
        let widths = [110.0, 130.0, 400.0, 360.0, GALLERY_FRAME + GALLERY_TILE * shown as f32, 150.0];
        let collapsed = collapsed_groups(available, &widths, 90.0);
        let family = state.shown.font_family.clone();
        let shown_size = state.shown.font_size as f32 / EMU_PER_PT as f32;
        let size = format!("{shown_size}");
        let (bold, italic, underline, strike) =
            state.text.as_ref().map_or((false, false, false, false), |t| (t.bold, t.italic, t.underline, t.strike));
        let (superscript, subscript) = state.text.as_ref().map_or((false, false), |t| (t.superscript, t.subscript));
        let caret = state.caret.clone();
        let styles: Vec<String> = match self.artifact.as_ref().map(|artifact| &artifact.body) {
            Some(ArtifactBody::Flow(flow)) => style_names(flow),
            _ => Vec::new(),
        };
        let quick = self.quick_paragraph_styles();
        let current_style = state.style.clone().or_else(|| quick.iter().find(|(id, _)| id.eq_ignore_ascii_case("normal")).map(|(id, _)| id.clone()));

        group(ui, "실행 취소", collapsed[0], |ui| {
            self.ribbon_command(ui, p, "edit.undo", "undo", ready);
            self.ribbon_command(ui, p, "edit.redo", "redo", ready);
        });
        // Word's 클립보드: 붙여넣기 (원본 서식 유지, 텍스트만 유지), 잘라내기, 복사, 서식 복사 (a double click keeps it until Esc).
        group(ui, "클립보드", collapsed[1], |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(paste_on, |ui| {
                    if let Some(action) = widgets::large_split_button(ui, "paste-style", "붙여넣기", &["원본 서식 유지", "텍스트만 유지"]) {
                        let mut args = paste_at.clone();
                        args["text_only"] = json!(matches!(action, widgets::SplitAction::Menu(1)));
                        self.invoke_ui("doc.paste", args);
                    }
                });
                ui.vertical(|ui| {
                    ui.add_enabled_ui(cut_on, |ui| {
                        if widgets::small_button(ui, "cut", "잘라내기", false).clicked() {
                            self.invoke_ui("doc.cut", json!({}));
                        }
                    });
                    ui.add_enabled_ui(copy_on, |ui| {
                        if widgets::small_button(ui, "duplicate", "복사", false).clicked() {
                            self.invoke_ui("doc.copy", json!({}));
                        }
                    });
                    let painter = ui.add_enabled_ui(painter_on, |ui| super::widgets::button(ui, "paste-style", "서식 복사", Some(painter_armed), false)).inner;
                    if painter.double_clicked() {
                        self.invoke_ui("doc.format_painter", json!({ "sticky": true }));
                    } else if painter.clicked() {
                        self.invoke_ui("doc.format_painter", json!({}));
                    }
                });
            });
        });
        group(ui, "글꼴", collapsed[2], |ui| {
            ui.add_enabled_ui(text_on, |ui| {
                ui.vertical(|ui| {
                    // The combos keep what is typed until it is applied, and start again when the shown font changes.
                    let input = Id::new(("docx-font-input", self.active.as_ref().map(|a| (&a.id, a.revision)), self.selection_generation, family.as_str(), size.as_str()));
                    let (mut name, mut points) =
                        ui.ctx().data(|data| data.get_temp::<(String, String)>(input)).unwrap_or((family.clone(), size.clone()));
                    ui.horizontal(|ui| {
                        if let (Some(chosen), Some(target)) = (font_family_combo(ui, &mut name), state.target.as_ref()) {
                            self.invoke_targeted("text.style_range", target_args(target, "font_family", json!(chosen)));
                        }
                        if let (Some(chosen), Some(target)) = (font_size_combo(ui, &mut points), state.target.as_ref()) {
                            self.invoke_targeted("text.style_range", target_args(target, "font_size", json!(chosen)));
                        }
                        for (icon, label, grow) in [("add", "글꼴 크기 크게", true), ("minus", "글꼴 크기 작게", false)] {
                            if widgets::icon_button(ui, icon, label, None).clicked() {
                                if let Some(target) = state.target.as_ref() {
                                    self.invoke_targeted("text.style_range", target_args(target, "font_size", json!(step_font_size(shown_size, grow))));
                                }
                            }
                        }
                        ui.add_enabled_ui(case_on, |ui| {
                            let button = glyph_button(ui, "Aa", "대/소문자 바꾸기", None);
                            egui::Popup::menu(&button).show(|ui| {
                                for (case, label) in CHANGE_CASE {
                                    if ui.button(crate::i18n::tr(label)).clicked() {
                                        if let Some(target) = state.target.as_ref() {
                                            self.invoke_ui("doc.change_case", target_args(target, "case", json!(case)));
                                        }
                                        ui.close();
                                    }
                                }
                            });
                        });
                        if glyph_button(ui, "A×", "모든 서식 지우기", None).clicked() {
                            if let Some(target) = state.target.as_ref() {
                                self.invoke_targeted("text.style_range", target_args(target, "clear_formatting", json!(true)));
                            }
                        }
                    });
                    if ui.ctx().wants_keyboard_input() {
                        ui.ctx().data_mut(|data| data.insert_temp(input, (name, points)));
                    } else {
                        ui.ctx().data_mut(|data| data.remove::<(String, String)>(input));
                    }
                    ui.horizontal(|ui| {
                        for (key, icon, label, selected) in [
                            ("bold", "bold", "굵게", bold),
                            ("italic", "italic", "기울임꼴", italic),
                            ("underline", "underline", "밑줄", underline),
                            ("strikethrough", "strike", "취소선", strike),
                        ] {
                            if widgets::icon_button(ui, icon, label, Some(selected)).clicked() {
                                if let Some(target) = state.target.as_ref() {
                                    self.invoke_targeted("text.style_range", target_args(target, key, json!(!selected)));
                                }
                            }
                        }
                        // Sub- and superscript: a second click on the button that is on takes the text back to the baseline.
                        for (glyph, label, value, selected) in
                            [("x₂", "아래 첨자", "subscript", subscript), ("x²", "위 첨자", "superscript", superscript)]
                        {
                            if glyph_button(ui, glyph, label, Some(selected)).clicked() {
                                if let Some(target) = state.target.as_ref() {
                                    let value = if selected { "none" } else { value };
                                    self.invoke_targeted("text.style_range", target_args(target, "baseline", json!(value)));
                                }
                            }
                        }
                        let marker_id = Id::new("docx-highlight-colour");
                        let marker = ui.ctx().data(|data| data.get_temp::<Color32>(marker_id)).unwrap_or(HIGHLIGHTS[0].0);
                        if let Some(chosen) = highlight_button(ui, marker) {
                            if let Some(colour) = chosen {
                                ui.ctx().data_mut(|data| data.insert_temp(marker_id, colour));
                            }
                            if let Some(target) = state.target.as_ref() {
                                let value = chosen.map_or_else(|| "none".to_owned(), hex);
                                self.invoke_targeted("text.style_range", target_args(target, "highlight", json!(value)));
                            }
                        }
                        // The main button applies the last colour chosen. The menu has no "no colour": the engine writes #RRGGBB only.
                        let last_id = Id::new("docx-text-colour");
                        let last = ui.ctx().data(|data| data.get_temp::<Color32>(last_id)).unwrap_or(Color32::BLACK);
                        if let Some(Some(chosen)) = colour_split_button_with(ui, "text-color", "글꼴 색", false, Some(last), PALETTE, false) {
                            ui.ctx().data_mut(|data| data.insert_temp(last_id, chosen));
                            if let Some(target) = state.target.as_ref() {
                                self.invoke_targeted("text.style_range", target_args(target, "color", json!(hex(chosen))));
                            }
                        }
                    });
                });
            });
        });
        group(ui, "단락", collapsed[3], |ui| {
            ui.add_enabled_ui(paragraph_on, |ui| ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    // The list buttons: the main button toggles the kind on the caret's paragraph, the menu picks its marker.
                    for kind in [TextListKind::Bullet, TextListKind::Numbered] {
                        let (icon, label) = match kind {
                            TextListKind::Bullet => ("list-bullet", "글머리 기호"),
                            TextListKind::Numbered => ("list-number", "번호 매기기"),
                        };
                        let on = state.list == Some(kind);
                        if widgets::icon_button(ui, icon, label, Some(on)).clicked() {
                            if let Some(caret) = caret.as_ref() {
                                let list = if on { "none" } else { list_arg(kind) };
                                self.invoke_targeted("doc.paragraph_format", json!({ "paragraph_id": caret, "list": list }));
                            }
                        }
                        let menu = crate::widgets::split_chevron(ui, p, label);
                        egui::Popup::from_toggle_button_response(&menu)
                            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                            .show(|ui| {
                                let markers: Vec<(&str, &str)> = match kind {
                                    TextListKind::Bullet => BULLET_STYLES.iter().map(|marker| (*marker, *marker)).collect(),
                                    TextListKind::Numbered => NUMBER_STYLES.to_vec(),
                                };
                                for (marker, shown) in markers {
                                    if ui.selectable_label(false, shown).clicked() {
                                        if let Some(caret) = caret.as_ref() {
                                            self.invoke_targeted(
                                                "doc.paragraph_format",
                                                json!({ "paragraph_id": caret, "list": list_arg(kind), "marker": marker }),
                                            );
                                        }
                                        ui.close();
                                    }
                                }
                            });
                    }
                    // 다단계 목록: Word's gallery entries 1 to 4 and 목록 수준 변경 (record 367).
                    let menu = ui.add_enabled_ui(!story, |ui| widgets::icon_button(ui, "list-number", "다단계 목록", None)).inner;
                    egui::Popup::from_toggle_button_response(&menu)
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .show(|ui| {
                            for (entry, shown) in MULTILEVEL_GALLERY {
                                if ui.selectable_label(false, shown).clicked() {
                                    if let Some(caret) = caret.as_ref() {
                                        self.invoke_ui("doc.list_template", json!({ "paragraph_id": caret, "template": entry, "level": 0 }));
                                    }
                                    ui.close();
                                }
                            }
                            ui.add_enabled_ui(state.list.is_some(), |ui| {
                                ui.menu_button(crate::i18n::tr("목록 수준 변경"), |ui| {
                                    for level in 0..9u8 {
                                        if ui.selectable_label(false, format!("{}", level + 1)).clicked() {
                                            if let Some(caret) = caret.as_ref() {
                                                self.invoke_ui("doc.list_template", json!({ "paragraph_id": caret, "level": level }));
                                            }
                                            ui.close();
                                        }
                                    }
                                });
                            });
                        });
                    // The indent buttons: a list item after its list's first moves a level, anything else one tab stop (record 368).
                    for (icon, label, step) in [("indent-decrease", "내어쓰기", -1), ("indent-increase", "들여쓰기", 1)] {
                        if widgets::icon_button(ui, icon, label, None).clicked() {
                            if let Some(caret) = caret.as_ref() {
                                self.invoke_targeted("doc.list_indent", json!({ "paragraph_id": caret, "step": step }));
                            }
                        }
                    }
                    // 편집 기호 표시 (Ctrl+*, record 382): a view setting, drawn over the pages and never saved.
                    let shown = self.view_ref().formatting_marks;
                    if widgets::icon_button(ui, "paragraph-marks", "편집 기호 표시", Some(shown)).clicked() {
                        self.invoke_ui("view.formatting_marks", json!({}));
                    }
                });
                ui.horizontal(|ui| {
                    for (value, icon, label) in [
                        ("left", "text-align-left", "왼쪽 맞춤"),
                        ("center", "text-align-center", "가운데 맞춤"),
                        ("right", "text-align-right", "오른쪽 맞춤"),
                        ("justify", "text-align-justify", "양쪽 맞춤"),
                        // 균등 분할 (w:jc="distribute", record 471): every line, the last one too, spreads to both margins.
                        ("distribute", "text-align-distribute", "균등 분할"),
                    ] {
                        if widgets::icon_button(ui, icon, label, Some(state.align == value)).clicked() {
                            if let Some(caret) = caret.as_ref() {
                                self.invoke_targeted("doc.paragraph_format", json!({ "paragraph_id": caret, "align": value }));
                            }
                        }
                    }
                    // Word's 줄 및 단락 간격 menu: the line multiples, then the space before and after the paragraph.
                    let spacing = widgets::icon_button(ui, "line-spacing", "줄 및 단락 간격", None);
                    egui::Popup::from_toggle_button_response(&spacing)
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .show(|ui| {
                            let mut send = None;
                            for (percent, label) in LINE_SPACING {
                                if ui.selectable_label(state.line == Some(percent), label).clicked() {
                                    send = Some(json!({ "line_spacing_percent": percent }));
                                }
                            }
                            ui.separator();
                            let (before, after) = (state.space_before > 0.0, state.space_after > 0.0);
                            let before_label = if before { "단락 앞의 공백 제거" } else { "단락 앞에 공백 추가" };
                            let after_label = if after { "단락 뒤의 공백 제거" } else { "단락 뒤에 공백 추가" };
                            if ui.button(crate::i18n::tr(before_label)).clicked() {
                                send = Some(json!({ "space_before": if before { 0.0 } else { PARAGRAPH_SPACE_PT } }));
                            }
                            if ui.button(crate::i18n::tr(after_label)).clicked() {
                                send = Some(json!({ "space_after": if after { 0.0 } else { PARAGRAPH_SPACE_PT } }));
                            }
                            if let (Some(mut args), Some(caret)) = (send, caret.as_ref()) {
                                args["paragraph_id"] = json!(caret);
                                self.invoke_targeted("doc.paragraph_format", args);
                                ui.close();
                            }
                        });
                    self.paragraph_frame_buttons(ui, shading_on, borders_on, &frame_target);
                });
            }));
        });
        // Word's gallery applies a quick style to the caret's paragraph (`set_paragraph_style`); the first ones are shown, the
        // chevron lists them all. 스타일 수정 (Modify Style) changes a style itself (`set_named_style`) in its dialog.
        group(ui, "스타일", collapsed[4], |ui| {
            ui.add_enabled_ui(apply_style_on && !quick.is_empty(), |ui| {
                ui.horizontal(|ui| {
                    let mut chosen = None;
                    for (id, label) in quick.iter().take(shown) {
                        let selected = current_style.as_deref() == Some(id.as_str());
                        let tile = ui.add(egui::Button::selectable(selected, label.as_str()).min_size(egui::vec2(56.0, 44.0)));
                        crate::ui_record::note(ui, label, &tile);
                        if tile.clicked() {
                            chosen = Some(id.clone());
                        }
                    }
                    let more = crate::widgets::split_chevron(ui, p, "스타일");
                    egui::Popup::from_toggle_button_response(&more).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                            for (id, label) in &quick {
                                if ui.selectable_label(current_style.as_deref() == Some(id.as_str()), label.as_str()).clicked() {
                                    chosen = Some(id.clone());
                                    ui.close();
                                }
                            }
                        });
                    });
                    if let (Some(style), Some(caret)) = (chosen, caret.as_ref()) {
                        self.invoke_targeted("doc.paragraph_style", json!({ "paragraph_id": caret, "style": style }));
                    }
                });
            });
            ui.add_enabled_ui(style_on && !styles.is_empty(), |ui| {
                let button = widgets::large_button(ui, "text-style", "스타일 수정", false);
                egui::Popup::menu(&button).show(|ui| {
                    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                        for name in &styles {
                            if ui.button(style_label(name)).clicked() {
                                if let Some(ArtifactBody::Flow(flow)) = self.artifact.as_ref().map(|artifact| &artifact.body) {
                                    let style = flow.styles.get(name).cloned().unwrap_or_default();
                                    super::docx_tabs::open_dialog(ui.ctx(), super::docx_tabs::DocxDialog::modify_style(name, &style));
                                }
                                ui.close();
                            }
                        }
                    });
                });
            });
        });
        group(ui, "편집", collapsed[5], |ui| {
            self.ribbon_command(ui, p, "edit.find", "search", ready);
            self.ribbon_command(ui, p, "edit.replace", "refresh", ready);
            self.ribbon_command(ui, p, "edit.select_all", "tool-select", ready);
        });
    }

    /// Runs a Home command that names its paragraph or characters; with paragraphs selected (모두 선택) the names go, so the
    /// command acts on every selected paragraph (`kind_commands::story_targets`).
    pub(super) fn invoke_targeted(&mut self, id: &str, mut args: Value) {
        if self.story_selected() {
            if let Some(args) = args.as_object_mut() {
                for key in ["paragraph_id", "start", "end"] {
                    args.remove(key);
                }
            }
        }
        self.invoke_ui(id, args);
    }
}

/// The most quick styles the gallery shows in its row; the rest are in its menu.
const GALLERY_SHOWN: usize = 4;
/// The width of one gallery tile with its spacing, and of the gallery's chevron and 스타일 수정 button.
const GALLERY_TILE: f32 = 62.0;
const GALLERY_FRAME: f32 = 90.0;

impl DesktopApp {
    /// Word's style gallery: the document's quick paragraph styles (`w:qFormat`, not hidden) as (style id, label), from the
    /// engine's style list (`flow.styles`, asked for once per revision). Until it answers, the model's Normal, Title and
    /// headings stand in.
    fn quick_paragraph_styles(&mut self) -> Vec<(String, String)> {
        if let Some((artifact_id, revision)) = self.active.as_ref().map(|item| (item.id.clone(), item.revision)) {
            let current = self.flow_styles.as_ref().is_some_and(|(id, seen, _)| *id == artifact_id && *seen == revision);
            if !current {
                self.flow_styles = Some((artifact_id.clone(), revision, None));
                self.call("flow.styles", json!({ "artifact_id": artifact_id }), crate::app::PendingAction::FlowStyles { artifact_id, revision });
            }
        }
        let engine = self.flow_styles.as_ref().and_then(|(_, _, styles)| styles.clone());
        let flow = match self.artifact.as_ref().map(|artifact| &artifact.body) {
            Some(ArtifactBody::Flow(flow)) => flow,
            _ => return Vec::new(),
        };
        quick_styles(flow, engine.as_deref())
    }
}

/// The quick paragraph styles of `engine` (else the model's Normal, Title and headings), Normal first, then the headings,
/// Title and Subtitle, then the rest by name.
pub(super) fn quick_styles(flow: &FlowDocument, engine: Option<&[FlowStyleInfo]>) -> Vec<(String, String)> {
    let mut listed: Vec<(String, String)> = match engine {
        Some(engine) => engine
            .iter()
            .filter(|style| style.kind == FlowStyleKind::Paragraph && style.quick && !style.hidden)
            .map(|style| (style.id.clone(), style.display_name.clone().filter(|name| !name.is_empty()).unwrap_or_else(|| style.id.clone())))
            .collect(),
        None => style_names(flow)
            .into_iter()
            .filter(|name| {
                let lower = name.to_lowercase();
                lower == "normal" || lower == "title" || lower.strip_prefix("heading").is_some_and(|rest| rest.trim().parse::<u32>().is_ok())
            })
            .map(|name| (name.clone(), name))
            .collect(),
    };
    let rank = |name: &str| {
        let lower = name.to_lowercase();
        match lower.as_str() {
            "normal" => (0, 0),
            "no spacing" => (1, 0),
            "title" => (3, 0),
            "subtitle" => (4, 0),
            _ => match lower.strip_prefix("heading").and_then(|rest| rest.trim().parse::<u32>().ok()) {
                Some(level) => (2, level),
                None => (5, 0),
            },
        }
    };
    listed.sort_by(|a, b| rank(&a.1).cmp(&rank(&b.1)).then_with(|| a.1.cmp(&b.1)));
    listed.into_iter().map(|(id, name)| (id, style_label(&name))).collect()
}

/// The styles 스타일 수정 lists: Normal, Title and the headings first, then the rest by name. Character-only and table styles are
/// listed too, as the engine changes any named style.
fn style_names(flow: &FlowDocument) -> Vec<String> {
    let rank = |name: &str| {
        let lower = name.to_lowercase();
        if lower == "normal" {
            (0, 0)
        } else if lower == "title" {
            (1, 0)
        } else if let Some(level) = lower.strip_prefix("heading").and_then(|rest| rest.trim().parse::<u32>().ok()) {
            (2, level)
        } else {
            (3, 0)
        }
    };
    let mut names: Vec<String> = flow.styles.keys().cloned().collect();
    names.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.cmp(b)));
    names
}

/// A style's name as Word's Korean UI shows the built-in ones (표준, 제목 1); other names are shown as they are.
pub(super) fn style_label(name: &str) -> String {
    if crate::i18n::language() == crate::i18n::Language::English {
        return name.to_owned();
    }
    let lower = name.to_lowercase();
    match lower.as_str() {
        "normal" => "표준".into(),
        "title" => "제목".into(),
        "subtitle" => "부제".into(),
        "quote" => "인용".into(),
        "no spacing" => "간격 없음".into(),
        "list paragraph" => "목록 단락".into(),
        _ => match lower.strip_prefix("heading").map(str::trim).and_then(|rest| rest.parse::<u32>().ok()) {
            Some(level) => format!("제목 {level}"),
            None => name.to_owned(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::link_flow_tests::paragraph;
    use crate::app::test_support::{Host, Window};
    use crate::app::Screen;
    use designllm_contracts::{ArtifactBody, Intent, Operation};

    /// A text paragraph (the test helper builds a flow block).
    fn text_paragraph(text: &str) -> Paragraph {
        match paragraph(text) {
            FlowBlock::Paragraph(paragraph) => paragraph,
            _ => unreachable!("a text paragraph"),
        }
    }

    /// The controls the frame draws, with whether each one is enabled.
    fn drawn(window: &mut Window, host: &mut Host) -> Vec<(String, bool)> {
        crate::ui_record::begin();
        window.settled_draw(host, 1.0);
        crate::ui_record::finish().into_iter().map(|control| (control.label, control.enabled)).collect()
    }

    /// Whether the control labelled `label` is drawn and enabled: `None` when it is not drawn.
    fn enabled(controls: &[(String, bool)], label: &str) -> Option<bool> {
        let wanted = crate::i18n::tr(label);
        controls.iter().find(|(name, _)| name.as_str() == &*wanted).map(|(_, enabled)| *enabled)
    }

    /// Opens a DOCX whose first section holds `blocks`, in the editor.
    fn document_with(host: &mut Host, blocks: Vec<FlowBlock>) -> (String, Window) {
        let document = host.create("docx", "문서");
        let section = match &host.artifact(&document).body {
            ArtifactBody::Flow(flow) => flow.sections[0].id.clone(),
            _ => unreachable!("a flowing document"),
        };
        let operations = blocks
            .into_iter()
            .map(|block| Operation::InsertFlowBlock { section_id: section.clone(), index: 0, block })
            .collect();
        host.apply(&document, operations, [Intent::Content].into_iter().collect()).expect("the blocks are inserted");
        let mut window = Window::open(host, &document);
        window.app.screen = Screen::Editor;
        (document, window)
    }

    #[test]
    fn docx_home_commands_are_registered_and_send_only_schema_arguments() {
        for id in DOCX_HOME_COMMANDS {
            assert!(crate::commands::find(id).is_some(), "{id} is registered");
        }
        let range = TextRange { paragraph_id: "p1".into(), start: 0, end: 2 };
        let payloads = [
            ("text.style_range", target_args(&range, "font_family", json!("Pretendard"))),
            ("text.style_range", target_args(&range, "font_size", json!(10.5))),
            ("text.style_range", target_args(&range, "bold", json!(true))),
            ("text.style_range", target_args(&range, "italic", json!(false))),
            ("text.style_range", target_args(&range, "underline", json!(true))),
            ("text.style_range", target_args(&range, "strikethrough", json!(true))),
            ("text.style_range", target_args(&range, "color", json!("#0072B2"))),
            ("text.style_range", target_args(&range, "baseline", json!("superscript"))),
            ("text.style_range", target_args(&range, "baseline", json!("none"))),
            ("text.style_range", target_args(&range, "clear_formatting", json!(true))),
            ("text.style_range", target_args(&range, "highlight", json!("#FFFF00"))),
            ("text.style_range", target_args(&range, "highlight", json!("none"))),
            ("doc.paste", json!({ "paragraph_id": "p1", "start": 0, "end": 0, "text_only": true })),
            ("doc.copy", json!({})),
            ("doc.cut", json!({})),
            ("doc.paragraph_style", json!({ "paragraph_id": "p1", "style": "Heading1" })),
            ("doc.paragraph_format", json!({ "paragraph_id": "p1", "space_before": 12.0, "space_after": 0.0 })),
            ("doc.paragraph_format", json!({ "paragraph_id": "p1", "align": "left" })),
            ("doc.paragraph_format", json!({ "paragraph_id": "p1", "align": "center" })),
            ("doc.paragraph_format", json!({ "paragraph_id": "p1", "align": "right" })),
            ("doc.paragraph_format", json!({ "paragraph_id": "p1", "align": "justify" })),
            ("doc.paragraph_format", json!({ "paragraph_id": "p1", "line_spacing_percent": 100 })),
            ("doc.paragraph_format", json!({ "paragraph_id": "p1", "line_spacing_percent": 300 })),
            ("edit.undo", json!({})),
            ("edit.redo", json!({})),
        ];
        for (id, args) in &payloads {
            let spec = crate::commands::find(id).expect("registered");
            assert_eq!(crate::commands::validate(spec, args), Ok(()), "{id} accepts {args}");
        }
        // Every key the tab sends is in its command's schema.
        let sent = [
            ("text.style_range", vec!["paragraph_id", "start", "end", "font_family", "font_size", "bold", "italic", "underline", "strikethrough", "color", "highlight", "baseline", "clear_formatting"]),
            ("doc.paste", vec!["paragraph_id", "start", "end", "text_only"]),
            ("doc.paragraph_style", vec!["paragraph_id", "style"]),
            ("doc.paragraph_format", vec!["paragraph_id", "align", "line_spacing_percent", "space_before", "space_after", "left_indent", "right_indent"]),
        ];
        for (id, keys) in sent {
            let schema: Value = serde_json::from_str(crate::commands::find(id).expect("registered").args).expect("a JSON schema");
            for key in keys {
                assert!(schema["properties"].get(key).is_some(), "{id} has {key} in its schema");
            }
        }
        // The line spacing takes the engine's range only.
        let spec = crate::commands::find("doc.paragraph_format").expect("registered");
        assert!(crate::commands::validate(spec, &json!({ "paragraph_id": "p1", "line_spacing_percent": 0 })).is_err());
    }

    #[test]
    fn word_at_takes_the_word_the_caret_touches_and_the_next_one_between_words() {
        let para = text_paragraph("가나 다라");
        assert_eq!(word_at(&para, 0), Some((0, 2)), "at the start: the first word");
        assert_eq!(word_at(&para, 2), Some((0, 2)), "just after a word: that word");
        assert_eq!(word_at(&para, 3), Some((3, 5)), "after the space: the next word");
        assert_eq!(word_at(&para, 5), Some((3, 5)), "at the end: the last word");
        assert_eq!(word_at(&text_paragraph("   "), 0), None, "no word: nothing to style");
    }

    #[test]
    fn docx_home_draws_only_working_controls_and_acts_on_the_caret() {
        let mut host = Host::start();
        let (_document, mut window) = document_with(&mut host, vec![FlowBlock::Paragraph(text_paragraph("본문 문단"))]);
        let found = drawn(&mut window, &mut host);
        for label in ["굵게", "기울임꼴", "밑줄", "취소선", "글꼴 색", "위 첨자", "아래 첨자", "모든 서식 지우기", "왼쪽 맞춤", "가운데 맞춤", "오른쪽 맞춤", "양쪽 맞춤", "균등 분할", "줄 및 단락 간격"] {
            assert!(enabled(&found, label).is_some(), "{label} is drawn");
        }
        // Nothing is selected: the caret's word (the first word of the first paragraph) and its paragraph are the targets.
        assert_eq!(enabled(&found, "굵게"), Some(true), "the caret is in a word: bold is enabled");
        assert_eq!(enabled(&found, "왼쪽 맞춤"), Some(true), "the caret is in a paragraph: alignment is enabled");
        assert_eq!(enabled(&found, "줄 및 단락 간격"), Some(true), "the caret is in a paragraph: line spacing is enabled");
        // The list and indent controls act on the caret's paragraph, so they are drawn and enabled.
        for label in ["글머리 기호", "번호 매기기", "다단계 목록", "내어쓰기", "들여쓰기", "편집 기호 표시"] {
            assert_eq!(enabled(&found, label), Some(true), "{label} is drawn and enabled: the caret is in a paragraph");
        }
        // 붙여넣기 goes in at the caret and 텍스트 강조 색 marks the caret's word; 복사 and 잘라내기 wait for a selection. The
        // style gallery shows the document's quick styles. 서식 복사 copies the caret's formatting.
        assert_eq!(enabled(&found, "붙여넣기"), Some(true), "paste at the caret");
        assert_eq!(enabled(&found, "텍스트 강조 색"), Some(true), "the caret is in a word: highlight is enabled");
        assert_eq!(enabled(&found, "복사"), Some(false), "nothing selected: copy is greyed");
        assert_eq!(enabled(&found, "잘라내기"), Some(false), "nothing selected: cut is greyed");
        assert_eq!(enabled(&found, "서식 복사"), Some(true), "the caret is in a paragraph: 서식 복사 is enabled");
    }

    #[test]
    fn docx_home_greys_the_text_controls_of_a_paragraph_without_a_word() {
        let mut host = Host::start();
        let (_document, mut window) = document_with(&mut host, vec![FlowBlock::Paragraph(text_paragraph("   "))]);
        let found = drawn(&mut window, &mut host);
        assert_eq!(enabled(&found, "굵게"), Some(false), "no word: bold is greyed");
        assert_eq!(enabled(&found, "왼쪽 맞춤"), Some(true), "the paragraph takes alignment");
    }
}
