//! The Word Home tab (a DOCX artifact). Each control is a command id that the flow engine runs, and `DOCX_HOME_COMMANDS` lists the
//! commands the tab draws. A control whose command does not run for DOCX is left out, so no drawn control is a dead button:
//! the clipboard, the paragraph style gallery, find and select, super- and subscript and the other Word Home controls are not on
//! the tab yet.

use super::*;
use super::widgets::{colour_split_button_with, font_family_combo, font_size_combo, small_button, RibbonGroup};
use crate::app::doc_tree::find_paragraph_in_flow;
use designllm_contracts::{ArtifactBody, Feature, FlowBlock, FlowDocument, Paragraph, Style, TextListKind, TextRange, TextRun, EMU_PER_PT};
use egui::{Color32, Id};
use serde_json::{json, Value};

/// Every command id the Home tab draws. A control whose command is not enabled is greyed out, not left out.
pub(super) const DOCX_HOME_COMMANDS: &[&str] =
    &["edit.undo", "edit.redo", "text.style_range", "doc.paragraph_format", "edit.find", "edit.replace"];

/// The colours offered in the text colour menu: the palette of the PowerPoint tab (slides.rs), then black and white.
const PALETTE: [Color32; 10] = [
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
const LINE_SPACING: [(u32, &str); 6] = [(100, "1.0"), (115, "1.15"), (150, "1.5"), (200, "2.0"), (250, "2.5"), (300, "3.0")];

/// The bullet menu: one glyph each, as the engine takes a bullet marker.
const BULLET_STYLES: [&str; 3] = ["•", "◦", "▪"];
/// The numbering menu: the marker text, `%1` being the number, and its label.
const NUMBER_STYLES: [(&str, &str); 3] = [("%1.", "1."), ("%1)", "1)"), ("(%1)", "(1)")];
/// One tab stop (0.5 inch, the default), the step of the indent buttons, in points.
const TAB_STOP_PT: f64 = 36.0;

/// The `list` argument of `doc.paragraph_format` for a kind.
fn list_arg(kind: TextListKind) -> &'static str {
    match kind {
        TextListKind::Bullet => "bullet",
        TextListKind::Numbered => "numbered",
    }
}

/// `#RRGGBB`, the form the text style takes.
fn hex(color: Color32) -> String {
    format!("#{:02X}{:02X}{:02X}", color.r(), color.g(), color.b())
}

/// The text state the controls show. Each toggle is on only when every run of the target has it.
#[derive(Clone, Debug, PartialEq)]
struct TextState {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
}

impl TextState {
    fn of(runs: &[&TextRun]) -> Option<Self> {
        runs.first()?;
        Some(Self {
            bold: runs.iter().all(|run| run.style.bold),
            italic: runs.iter().all(|run| run.style.italic),
            underline: runs.iter().all(|run| run.style.underline == Some(true)),
            strike: runs.iter().all(|run| run.style.strikethrough == Some(true)),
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
fn word_at(paragraph: &Paragraph, offset: u32) -> Option<(u32, u32)> {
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
struct DocxState {
    /// The paragraph the paragraph controls act on (the caret's, else the first paragraph).
    caret: Option<String>,
    align: String,
    /// The percent multiple of the caret's paragraph; `None` for an exact pitch or no paragraph.
    line: Option<u32>,
    /// The list kind of the caret's paragraph; `None` when it is in no list.
    list: Option<TextListKind>,
    /// The left indent of the caret's paragraph, in EMU.
    left_indent: i64,
    /// The characters the text controls act on: the selected characters, else the word at the caret.
    target: Option<TextRange>,
    text: Option<TextState>,
    /// The font the font controls show: the target's first run, else the caret paragraph's, else its style's, else Normal's.
    shown: Style,
}

fn docx_state(flow: &FlowDocument, selection: Option<&TextRange>) -> DocxState {
    let selected = selection.and_then(|range| paragraph_in(flow, &range.paragraph_id).map(|paragraph| (range, paragraph)));
    let (paragraph, offset, selected_range) = match selected {
        Some((range, paragraph)) => (Some(paragraph), range.start, (range.start < range.end).then(|| range.clone())),
        None => (first_paragraph(flow), 0, None),
    };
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
    DocxState {
        caret: Some(paragraph.id.clone()),
        align: paragraph.format.align.clone(),
        // A percent is set whenever the paragraph has proportional spacing; with no percent and no pitch it is single spacing.
        line: paragraph.format.line_spacing_percent.or_else(|| (paragraph.format.line_spacing == 0).then_some(100)),
        list: paragraph.format.list.as_ref().map(|list| list.kind),
        left_indent: paragraph.format.left_indent,
        target,
        text,
        shown,
    }
}

/// The text command's arguments for `target`, with one more argument.
fn target_args(target: &TextRange, key: &str, value: Value) -> Value {
    let mut args = json!({ "paragraph_id": target.paragraph_id, "start": target.start, "end": target.end });
    args[key] = value;
    args
}

/// A group in the shared ribbon layout: the fixed body and label row of `RibbonGroup`, which draws its own separator. A
/// collapsed group is a menu button, as in the other tabs (`ribbon_group`).
fn group(ui: &mut Ui, label: &str, collapsed: bool, contents: impl FnOnce(&mut Ui)) {
    if collapsed {
        ui.menu_button(crate::i18n::tr(label), contents);
        ui.separator();
    } else {
        RibbonGroup { label: &crate::i18n::tr(label) }.show(ui, contents);
    }
}

impl DesktopApp {
    /// The Word Home tab: 실행 취소 · 글꼴 · 단락 · 편집 (찾기, 바꾸기). The text controls act on the selected characters, or the word at the caret, and the
    /// paragraph controls on the caret's paragraph (the first one when nothing is selected).
    pub(super) fn docx_home(&mut self, ui: &mut Ui, p: &theme::Palette, available: f32, ready: bool) {
        // The commands this window can run now. A control shows its command's state, so a greyed control has a reason.
        let live: Vec<&'static str> =
            DOCX_HOME_COMMANDS.iter().copied().filter(|id| ready && self.command_enabled_for_current_kind(id)).collect();
        let on = |id: &str| live.iter().any(|live_id| *live_id == id);
        let selection = self.context.as_ref().and_then(|c| c.selection.text_range.clone());
        let state = match self.artifact.as_ref().map(|artifact| &artifact.body) {
            Some(ArtifactBody::Flow(flow)) => docx_state(flow, selection.as_ref()),
            _ => DocxState::default(),
        };
        let text_on = on("text.style_range") && state.target.is_some() && self.feature_edit_supported(Feature::TextStyle);
        let paragraph_on =
            on("doc.paragraph_format") && state.caret.is_some() && self.feature_edit_supported(Feature::ParagraphFormat);
        let widths = [110.0, 340.0, 330.0, 150.0];
        let collapsed = collapsed_groups(available, &widths, 90.0);
        let family = state.shown.font_family.clone();
        let size = format!("{}", state.shown.font_size as f32 / EMU_PER_PT as f32);
        let (bold, italic, underline, strike) =
            state.text.as_ref().map_or((false, false, false, false), |t| (t.bold, t.italic, t.underline, t.strike));
        let caret = state.caret.clone();

        group(ui, "실행 취소", collapsed[0], |ui| {
            self.ribbon_command(ui, p, "edit.undo", "undo", ready);
            self.ribbon_command(ui, p, "edit.redo", "redo", ready);
        });
        group(ui, "글꼴", collapsed[1], |ui| {
            ui.add_enabled_ui(text_on, |ui| {
                ui.vertical(|ui| {
                    // The combos keep what is typed until it is applied, and start again when the shown font changes.
                    let input = Id::new(("docx-font-input", family.as_str(), size.as_str()));
                    let (mut name, mut points) =
                        ui.ctx().data(|data| data.get_temp::<(String, String)>(input)).unwrap_or((family.clone(), size.clone()));
                    ui.horizontal(|ui| {
                        if let (Some(chosen), Some(target)) = (font_family_combo(ui, &mut name), state.target.as_ref()) {
                            self.invoke_ui("text.style_range", target_args(target, "font_family", json!(chosen)));
                        }
                        if let (Some(chosen), Some(target)) = (font_size_combo(ui, &mut points), state.target.as_ref()) {
                            self.invoke_ui("text.style_range", target_args(target, "font_size", json!(chosen)));
                        }
                    });
                    ui.ctx().data_mut(|data| data.insert_temp(input, (name, points)));
                    ui.horizontal(|ui| {
                        for (key, icon, label, selected) in [
                            ("bold", "bold", "굵게", bold),
                            ("italic", "italic", "기울임", italic),
                            ("underline", "underline", "밑줄", underline),
                            ("strikethrough", "strike", "취소선", strike),
                        ] {
                            if small_button(ui, icon, label, selected).clicked() {
                                if let Some(target) = state.target.as_ref() {
                                    self.invoke_ui("text.style_range", target_args(target, key, json!(!selected)));
                                }
                            }
                        }
                        // The main button applies the last colour chosen. The menu has no "no colour": the engine writes #RRGGBB only.
                        let last_id = Id::new("docx-text-colour");
                        let last = ui.ctx().data(|data| data.get_temp::<Color32>(last_id)).unwrap_or(Color32::BLACK);
                        if let Some(Some(chosen)) = colour_split_button_with(ui, "text-color", "글자 색", false, Some(last), PALETTE, false) {
                            ui.ctx().data_mut(|data| data.insert_temp(last_id, chosen));
                            if let Some(target) = state.target.as_ref() {
                                self.invoke_ui("text.style_range", target_args(target, "color", json!(hex(chosen))));
                            }
                        }
                    });
                });
            });
        });
        group(ui, "단락", collapsed[2], |ui| {
            ui.add_enabled_ui(paragraph_on, |ui| {
                ui.horizontal(|ui| {
                    // The list buttons: the main button toggles the kind on the caret's paragraph, the menu picks its marker.
                    for kind in [TextListKind::Bullet, TextListKind::Numbered] {
                        let (icon, label) = match kind {
                            TextListKind::Bullet => ("list-bullet", "글머리 기호"),
                            TextListKind::Numbered => ("list-number", "번호 매기기"),
                        };
                        let on = state.list == Some(kind);
                        if small_button(ui, icon, label, on).clicked() {
                            if let Some(caret) = caret.as_ref() {
                                let list = if on { "none" } else { list_arg(kind) };
                                self.invoke_ui("doc.paragraph_format", json!({ "paragraph_id": caret, "list": list }));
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
                                            self.invoke_ui(
                                                "doc.paragraph_format",
                                                json!({ "paragraph_id": caret, "list": list_arg(kind), "marker": marker }),
                                            );
                                        }
                                        ui.close();
                                    }
                                }
                            });
                    }
                    // The indent buttons move the caret's paragraph by one tab stop; the left edge stops at the margin.
                    let left = state.left_indent as f64 / EMU_PER_PT as f64;
                    for (icon, label, next) in
                        [("indent-decrease", "내어쓰기", (left - TAB_STOP_PT).max(0.0)), ("indent-increase", "들여쓰기", left + TAB_STOP_PT)]
                    {
                        if small_button(ui, icon, label, false).clicked() {
                            if let Some(caret) = caret.as_ref() {
                                self.invoke_ui("doc.paragraph_format", json!({ "paragraph_id": caret, "left_indent": next }));
                            }
                        }
                    }
                    for (value, icon, label) in [
                        ("left", "text-align-left", "왼쪽 맞춤"),
                        ("center", "text-align-center", "가운데 맞춤"),
                        ("right", "text-align-right", "오른쪽 맞춤"),
                        ("justify", "text-align-justify", "양쪽 맞춤"),
                    ] {
                        if small_button(ui, icon, label, state.align == value).clicked() {
                            if let Some(caret) = caret.as_ref() {
                                self.invoke_ui("doc.paragraph_format", json!({ "paragraph_id": caret, "align": value }));
                            }
                        }
                    }
                    let spacing = small_button(ui, "line-spacing", "줄 간격", false);
                    egui::Popup::from_toggle_button_response(&spacing)
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .show(|ui| {
                            for (percent, label) in LINE_SPACING {
                                if ui.selectable_label(state.line == Some(percent), label).clicked() {
                                    if let Some(caret) = caret.as_ref() {
                                        self.invoke_ui(
                                            "doc.paragraph_format",
                                            json!({ "paragraph_id": caret, "line_spacing_percent": percent }),
                                        );
                                    }
                                    ui.close();
                                }
                            }
                        });
                });
            });
        });
        group(ui, "편집", collapsed[3], |ui| {
            self.ribbon_command(ui, p, "edit.find", "search", ready);
            self.ribbon_command(ui, p, "edit.replace", "refresh", ready);
        });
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
            ("text.style_range", vec!["paragraph_id", "start", "end", "font_family", "font_size", "bold", "italic", "underline", "strikethrough", "color"]),
            ("doc.paragraph_format", vec!["paragraph_id", "align", "line_spacing_percent"]),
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
        for label in ["굵게", "기울임", "밑줄", "취소선", "글자 색", "왼쪽 맞춤", "가운데 맞춤", "오른쪽 맞춤", "양쪽 맞춤", "줄 간격"] {
            assert!(enabled(&found, label).is_some(), "{label} is drawn");
        }
        // Nothing is selected: the caret's word (the first word of the first paragraph) and its paragraph are the targets.
        assert_eq!(enabled(&found, "굵게"), Some(true), "the caret is in a word: bold is enabled");
        assert_eq!(enabled(&found, "왼쪽 맞춤"), Some(true), "the caret is in a paragraph: alignment is enabled");
        assert_eq!(enabled(&found, "줄 간격"), Some(true), "the caret is in a paragraph: line spacing is enabled");
        // The list and indent controls act on the caret's paragraph, so they are drawn and enabled.
        for label in ["글머리 기호", "번호 매기기", "내어쓰기", "들여쓰기"] {
            assert_eq!(enabled(&found, label), Some(true), "{label} is drawn and enabled: the caret is in a paragraph");
        }
        // The clipboard and the script and style controls do not run for DOCX yet, so the tab does not draw them.
        for label in ["붙여넣기", "복사", "위 첨자", "아래 첨자", "서식 지우기"] {
            assert_eq!(enabled(&found, label), None, "{label} is not drawn");
        }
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
