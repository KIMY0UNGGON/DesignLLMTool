//! The Hangul Home tab (HWP and HWPX documents), in Hangul 2020's names and order: 파일, 편집, 글꼴, 문단, 개체. Each control is a
//! command id the flow engine runs, and `HANGUL_HOME_COMMANDS` lists the commands the tab draws. A control whose command the
//! engine refuses for this file type is left out or greyed, so no drawn control is a dead button. The shared controls are the
//! Word Home tab's (docx.rs). The commands and engine answers are in docs/office/hangul-ribbon-map.md.

use super::docx::{docx_state, glyph_button, hex, step_font_size, target_args, DocxState, PALETTE, PARAGRAPH_SPACE_PT};
use super::widgets::{self, colour_split_button_with, font_family_field, font_size_combo};
use super::*;
use crate::app::doc_tree::find_paragraph_in_flow;
use crate::app::properties::feature_editable;
use designllm_contracts::{ArtifactBody, Feature, FlowDocument, FlowStyleKind, TextBaseline, TextRange, TextRun, EMU_PER_PT};
use egui::{Color32, Id};
use serde_json::json;

/// Every command id the Hangul Home tab draws (the file and object groups use the same ids as the other tabs).
pub(super) const HANGUL_HOME_COMMANDS: &[&str] = &[
    "nav.open_file", "file.save", "edit.undo", "edit.redo", "doc.cut", "doc.copy", "doc.paste", "edit.find", "edit.replace",
    "text.style_range", "doc.borders", "doc.shading", "doc.paragraph_format", "doc.paragraph_style", "doc.list_indent", "doc.format_painter",
];

/// The ribbon control a Hangul shortcut focuses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) enum RibbonFocus {
    /// 스타일: its list, on the caret's style.
    Style,
    /// 글꼴: the font's name.
    Font,
    /// 문단 간격·첫 줄: its menu, on the first item.
    Paragraph,
    Symbols,
}

impl RibbonFocus {
    /// The group that holds the control, in the tab's order.
    fn group(self) -> usize {
        match self {
            Self::Symbols => 1,
            Self::Font => 2,
            Self::Style | Self::Paragraph => 3,
        }
    }
}

/// Opens the menu of `button` for a key, with the keyboard on the item `focus_menu_item` names.
pub(super) fn open_menu_for_key(button: &egui::Response) -> Id {
    let id = egui::Popup::default_response_id(button);
    egui::Popup::open_id(&button.ctx, id);
    button.scroll_to_me(None);
    button.ctx.data_mut(|data| data.insert_temp(Id::new("hangul-menu-focus"), true));
    id
}

/// Puts the keyboard on `item` when a key opened its menu, once.
pub(super) fn focus_menu_item(item: &egui::Response) {
    if item.ctx.data_mut(|data| data.remove_temp::<bool>(Id::new("hangul-menu-focus"))) == Some(true) {
        item.request_focus();
        item.scroll_to_me(None);
    }
}

/// The character marks the 글꼴 buttons show: each is on only when every run of the characters has it (the Word tab's rule).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Marks {
    pub(super) underline: bool,
    pub(super) strike: bool,
    pub(super) superscript: bool,
    pub(super) subscript: bool,
}

/// The marks of the characters `target` covers in its paragraph (none when the range is empty, outside the paragraph, or covers
/// a protected part).
pub(super) fn text_marks(flow: &FlowDocument, target: &TextRange) -> Marks {
    let paragraph = flow.sections.iter().flat_map(|section| &section.blocks).find_map(|block| find_paragraph_in_flow(block, &target.paragraph_id));
    let Some(paragraph) = paragraph else { return Marks::default() };
    let logical = designllm_flow::LogicalParagraph::new(paragraph);
    let (start, end) = (target.start as usize, target.end as usize);
    let Some(graphemes) = logical.graphemes.get(start..end).filter(|_| start < end) else { return Marks::default() };
    if graphemes.iter().any(|grapheme| grapheme.protected) {
        return Marks::default();
    }
    let runs: Vec<&TextRun> = graphemes.iter().flat_map(|grapheme| &grapheme.pieces).filter_map(|piece| paragraph.runs.get(piece.run)).collect();
    if runs.is_empty() {
        return Marks::default();
    }
    Marks {
        underline: runs.iter().all(|run| run.style.underline == Some(true)),
        strike: runs.iter().all(|run| run.style.strikethrough == Some(true)),
        superscript: runs.iter().all(|run| run.style.baseline == Some(TextBaseline::Superscript)),
        subscript: runs.iter().all(|run| run.style.baseline == Some(TextBaseline::Subscript)),
    }
}

impl DesktopApp {
    /// The Hangul Home tab: 파일 · 편집 (실행 취소, 다시 실행, 찾기, 찾아 바꾸기) · 글꼴 · 문단 · 개체 (the 표 편집 창).
    pub(super) fn hangul_home(&mut self, ui: &mut Ui, p: &theme::Palette, kind: ArtifactKind, available: f32, ready: bool) {
        let live: Vec<&'static str> =
            HANGUL_HOME_COMMANDS.iter().copied().filter(|id| ready && self.command_enabled_for_current_kind(id)).collect();
        let on = |id: &str| live.iter().any(|live_id| *live_id == id);
        let selection = self.context.as_ref().and_then(|c| c.selection.text_range.clone());
        // A paragraph selection supplies the first paragraph's format, without selecting its text for Cut.
        let first = self.context.as_ref().filter(|_| self.story_selected()).and_then(|c| c.selection.node_ids.first())
            .map(|id| TextRange { paragraph_id: id.clone(), start: 0, end: 0 });
        let state: DocxState = match self.artifact.as_ref().map(|artifact| &artifact.body) {
            Some(ArtifactBody::Flow(flow)) => docx_state(flow, selection.as_ref().or(first.as_ref())),
            _ => DocxState::default(),
        };
        let text_on = on("text.style_range") && state.target.is_some() && self.feature_edit_supported(Feature::TextStyle);
        let paragraph_on = on("doc.paragraph_format") && state.caret.is_some() && self.feature_edit_supported(Feature::ParagraphFormat);
        let indent_on = on("doc.list_indent") && state.caret.is_some();
        let replace_on = on("edit.replace");
        let find_on = on("edit.find");
        let copy_on = on("doc.copy") && state.selected.is_some();
        let cut_on = on("doc.cut") && state.selected.is_some();
        let paste_on = on("doc.paste") && state.caret.is_some();
        let painter_on = on("doc.format_painter") && state.caret.is_some();
        let painter_armed = self.doc_painter.is_some();
        // 붙이기 replaces the selection, or goes in at the caret (as the Word tab's paste does).
        let paste_at = match (&selection, &state.caret) {
            (None, Some(caret)) => json!({ "paragraph_id": caret, "start": state.offset, "end": state.offset }),
            _ => json!({}),
        };
        let family = state.shown.font_family.clone();
        let shown_size = state.shown.font_size as f32 / EMU_PER_PT as f32;
        let size = format!("{shown_size}");
        let (bold, italic) = state.text.as_ref().map_or((false, false), |t| (t.bold, t.italic));
        let marks = match (state.target.as_ref(), self.artifact.as_ref().map(|artifact| &artifact.body)) {
            (Some(target), Some(ArtifactBody::Flow(flow))) => text_marks(flow, target),
            _ => Marks::default(),
        };
        let caret = state.caret.clone();
        let styles = self.hangul_paragraph_styles();
        let style_on = on("doc.paragraph_style") && caret.is_some() && feature_editable(self.feature_support(Feature::NamedStyles));
        let current_style = state.style.clone();
        let office = crate::app::office_objects::label(kind);
        let mut widths = vec![120.0, 230.0, 380.0, 300.0];
        if office.is_some() {
            widths.push(180.0);
        }
        // The width each group took when it was last drawn expanded; the estimates above until then. A group's buttons decide
        // its width, so the estimate alone would let a group run past the window's edge.
        let widths_id = Id::new("hangul-home-group-widths");
        let measured: Vec<f32> = ui.ctx().data(|data| data.get_temp::<Vec<f32>>(widths_id)).filter(|old| old.len() == widths.len()).unwrap_or(widths);
        let mut collapsed = collapsed_groups(available, &measured, 90.0);
        // The control a key goes to: its group is drawn expanded, and stays so while the control has the keyboard.
        let focus = self.ribbon_focus;
        let focused_id = Id::new("hangul-home-focused");
        let focused = ui.ctx().data(|data| data.get_temp::<(usize, Id)>(focused_id));
        let focused = focused.filter(|(_, id)| ui.ctx().memory(|memory| memory.has_focus(*id)) || egui::Popup::is_id_open(ui.ctx(), *id));
        let mut reached = None;
        if let Some(group) = focus.map(RibbonFocus::group).or(focused.map(|(group, _)| group)) {
            collapsed[group] = false;
        }
        let mut drawn = vec![0.0_f32; measured.len()];
        let mut index = 0;
        drawn[index] = ribbon_group(ui, p, "파일", collapsed[index], |ui| {
            self.ribbon_command(ui, p, "nav.open_file", "open", true);
            self.ribbon_command(ui, p, "file.save", "save", ready && self.feature_write_supported(Feature::NativeRoundtrip));
        });
        index += 1;
        drawn[index] = ribbon_group(ui, p, "편집", collapsed[index], |ui| {
            ui.horizontal(|ui| {
                self.ribbon_command(ui, p, "edit.undo", "undo", ready);
                self.ribbon_command(ui, p, "edit.redo", "redo", ready);
            });
            // Hangul's 오려 두기, 복사하기 and 붙이기 (the clipboard of the Word tab, with Hangul's names).
            ui.horizontal(|ui| {
                ui.add_enabled_ui(paste_on, |ui| {
                    if widgets::small_button(ui, "paste-style", "붙이기", false).clicked() {
                        self.invoke_ui("doc.paste", paste_at.clone());
                    }
                });
                ui.vertical(|ui| {
                    ui.add_enabled_ui(cut_on, |ui| {
                        if widgets::small_button(ui, "cut", "오려 두기", false).clicked() {
                            self.invoke_ui("doc.cut", json!({}));
                        }
                    });
                    ui.add_enabled_ui(copy_on, |ui| {
                        if widgets::small_button(ui, "duplicate", "복사하기", false).clicked() {
                            self.invoke_ui("doc.copy", json!({}));
                        }
                    });
                });
                // 모양 복사: the next place clicked or dragged over takes the shape at the caret; a double click keeps it until Esc.
                let painter = ui.add_enabled_ui(painter_on, |ui| super::widgets::button(ui, "paste-style", "모양 복사", Some(painter_armed), false)).inner;
                if painter.double_clicked() {
                    self.invoke_ui("doc.format_painter", json!({ "sticky": true }));
                } else if painter.clicked() {
                    self.invoke_ui("doc.format_painter", json!({}));
                }
            });
            ui.horizontal(|ui| {
                ui.add_enabled_ui(find_on, |ui| {
                    if widgets::small_button(ui, "search", "찾기", false).clicked() {
                        self.invoke_ui("edit.find", json!({}));
                    }
                });
                ui.add_enabled_ui(replace_on, |ui| {
                    if widgets::small_button(ui, "search", "찾아 바꾸기", false).clicked() {
                        self.invoke_ui("edit.replace", json!({}));
                    }
                });
            });
        });
        index += 1;
        drawn[index] = ribbon_group(ui, p, "글꼴", collapsed[index], |ui| {
            ui.add_enabled_ui(text_on, |ui| {
                ui.vertical(|ui| {
                    // The combos keep what is typed until it is applied, and start again when the shown font changes.
                    let input = Id::new(("hangul-font-input", self.active.as_ref().map(|a| (&a.id, a.revision)), self.selection_generation, family.as_str(), size.as_str()));
                    let (mut name, mut points) =
                        ui.ctx().data(|data| data.get_temp::<(String, String)>(input)).unwrap_or((family.clone(), size.clone()));
                    ui.horizontal(|ui| {
                        let to_font = focus == Some(RibbonFocus::Font) && text_on;
                        let (chosen, field) = font_family_field(ui, &mut name, to_font);
                        if to_font {
                            reached = Some((RibbonFocus::Font.group(), field));
                        }
                        if let (Some(chosen), Some(target)) = (chosen, state.target.as_ref()) {
                            self.invoke_targeted("text.style_range", target_args(target, "font_family", json!(chosen)));
                        }
                        if let (Some(chosen), Some(target)) = (font_size_combo(ui, &mut points), state.target.as_ref()) {
                            self.invoke_targeted("text.style_range", target_args(target, "font_size", json!(chosen)));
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
                            ("underline", "underline", "밑줄", marks.underline),
                            ("strikethrough", "strike", "취소선", marks.strike),
                        ] {
                            if widgets::icon_button(ui, icon, label, Some(selected)).clicked() {
                                if let Some(target) = state.target.as_ref() {
                                    self.invoke_targeted("text.style_range", target_args(target, key, json!(!selected)));
                                }
                            }
                        }
                        // 위 첨자 and 아래 첨자: a second click on the button that is on takes the text back to the baseline.
                        for (glyph, label, value, selected) in [
                            ("x²", "위 첨자", "superscript", marks.superscript),
                            ("x₂", "아래 첨자", "subscript", marks.subscript),
                        ] {
                            if glyph_button(ui, glyph, label, Some(selected)).clicked() {
                                if let Some(target) = state.target.as_ref() {
                                    let value = if selected { "none" } else { value };
                                    self.invoke_targeted("text.style_range", target_args(target, "baseline", json!(value)));
                                }
                            }
                        }
                        for (icon, label, grow) in [("add", "글꼴 크기 크게", true), ("minus", "글꼴 크기 작게", false)] {
                            if widgets::icon_button(ui, icon, label, None).clicked() {
                                if let Some(target) = state.target.as_ref() {
                                    self.invoke_targeted("text.style_range", target_args(target, "font_size", json!(step_font_size(shown_size, grow))));
                                }
                            }
                        }
                        let last_id = Id::new("hangul-text-colour");
                        let last = ui.ctx().data(|data| data.get_temp::<Color32>(last_id)).unwrap_or(Color32::BLACK);
                        if let Some(Some(chosen)) = colour_split_button_with(ui, "text-color", "글자 색", false, Some(last), PALETTE, false) {
                            ui.ctx().data_mut(|data| data.insert_temp(last_id, chosen));
                            if let Some(target) = state.target.as_ref() {
                                self.invoke_targeted("text.style_range", target_args(target, "color", json!(hex(chosen))));
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let ratio = state.shown.char_scale_x_milli.unwrap_or(1000) as i64 / 10;
                        let percent = state.shown.letter_spacing.map_or(0, |emu| {
                            (emu as f64 * 100.0 / state.shown.font_size.max(1) as f64).round() as i64
                        });
                        for (label, key, value, range) in [
                            ("장평", "char_ratio", ratio, 50..=200),
                            ("자간", "letter_spacing_percent", percent, -50..=50),
                            ("상대 크기", "char_rel_size", i64::from(state.shown.char_rel_size_percent.unwrap_or(100)), 10..=250),
                            ("글자 위치", "char_offset", i64::from(state.shown.char_offset_percent.unwrap_or(0)), -100..=100),
                        ] {
                            ui.small(crate::i18n::tr(label));
                            let id = input.with(key);
                            let mut draft = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| value.to_string());
                            let response = crate::widgets::edit_line(ui, p, &mut draft, crate::widgets::Field {
                                id: Some(id), record: Some(label), width: 41.0, height: Some(21.0),
                                margin: Some(egui::Margin::symmetric(4, 2)), align: egui::Align::Center, ..Default::default()
                            });
                            crate::widgets::disabled_reason(&response, &crate::i18n::tr("문서에서 적용할 위치를 선택하세요"));
                            ui.small("%");
                            if response.has_focus() && response.changed() {
                                ui.data_mut(|d| d.insert_temp(id, draft));
                            } else if response.lost_focus() {
                                let edited = ui.data_mut(|d| d.remove_temp::<String>(id)).is_some() || response.changed()
                                    || ui.input(|i| i.key_pressed(egui::Key::Enter));
                                let typed = draft.trim().trim_end_matches('%').trim().parse::<i64>().ok().filter(|v| range.contains(v));
                                if edited && !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                                    if let (Some(chosen), Some(target)) = (typed, state.target.as_ref()) {
                                        self.invoke_targeted("text.style_range", target_args(target, key, json!(chosen)));
                                    }
                                }
                            }
                        }
                    });
                });
            });
        });
        index += 1;
        drawn[index] = ribbon_group(ui, p, "문단", collapsed[index], |ui| {
            ui.add_enabled_ui(paragraph_on, |ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        for (value, icon, label) in [
                            ("left", "text-align-left", "왼쪽 맞춤"),
                            ("center", "text-align-center", "가운데 맞춤"),
                            ("right", "text-align-right", "오른쪽 맞춤"),
                            ("justify", "text-align-justify", "양쪽 맞춤"),
                            ("distribute", "text-align-distribute", "배분 정렬"),
                        ] {
                            if widgets::icon_button(ui, icon, label, Some(state.align == value)).clicked() {
                                if let Some(caret) = caret.as_ref() {
                                    self.invoke_targeted("doc.paragraph_format", json!({ "paragraph_id": caret, "align": value }));
                                }
                            }
                        }
                        if let Some(caret) = caret.as_ref() {
                            let ready = !self.story_selected();
                            self.paragraph_frame_buttons(ui, ready, ready, &json!({"paragraph_id":caret}));
                        }
                        // 줄 간격: the percent multiples of the line, Hangul's own list (100, 130, 160, 180, 200, 300 %).
                        let spacing = widgets::icon_button(ui, "line-spacing", "줄 간격", None);
                        egui::Popup::from_toggle_button_response(&spacing)
                            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                            .show(|ui| {
                                for percent in HANGUL_LINE_SPACING {
                                    if ui.selectable_label(state.line == Some(percent), format!("{percent}%")).clicked() {
                                        if let Some(caret) = caret.as_ref() {
                                            self.invoke_targeted("doc.paragraph_format", json!({ "paragraph_id": caret, "line_spacing_percent": percent }));
                                        }
                                        ui.close();
                                    }
                                }
                            });
                        // 문단 간격·첫 줄: the space above and below at Word's pitch and the first line's indent, toggled (a value dialog is
                        // not drawn yet).
                        let (before, after, first) = (state.space_before > 0.0, state.space_after > 0.0, state.first_pt != 0.0);
                        let space = widgets::icon_button(ui, "align-v-center", "문단 간격·첫 줄", None);
                        if focus == Some(RibbonFocus::Paragraph) && paragraph_on {
                            reached = Some((RibbonFocus::Paragraph.group(), open_menu_for_key(&space)));
                        }
                        egui::Popup::from_toggle_button_response(&space)
                            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                            .show(|ui| {
                                let mut send = None;
                                let before_label = if before { "문단 위 간격 빼기" } else { "문단 위 간격 넣기" };
                                let after_label = if after { "문단 아래 간격 빼기" } else { "문단 아래 간격 넣기" };
                                let first_label = if first { "첫 줄 들여쓰기 빼기" } else { "첫 줄 들여쓰기 넣기" };
                                let item = |ui: &mut Ui, label: &str| {
                                    let response = ui.button(crate::i18n::tr(label));
                                    crate::ui_record::note(ui, &crate::i18n::tr(label), &response);
                                    focus_menu_item(&response);
                                    response.clicked()
                                };
                                if item(ui, before_label) {
                                    send = Some(json!({ "space_before": if before { 0.0 } else { PARAGRAPH_SPACE_PT } }));
                                }
                                if item(ui, after_label) {
                                    send = Some(json!({ "space_after": if after { 0.0 } else { PARAGRAPH_SPACE_PT } }));
                                }
                                if item(ui, first_label) {
                                    // The command takes millimetres.
                                    send = Some(json!({ "indent": if first { 0.0 } else { FIRST_LINE_MM } }));
                                }
                                for (key, value, add, remove) in [
                                    ("left_indent", state.left_pt, "왼쪽 여백 넣기", "왼쪽 여백 빼기"),
                                    ("right_indent", state.right_pt, "오른쪽 여백 넣기", "오른쪽 여백 빼기"),
                                ] {
                                    if item(ui, if value > 0.0 { remove } else { add }) {
                                        send = Some(json!({ (key): if value > 0.0 { 0.0 } else { 10.0 } }));
                                    }
                                }
                                if let (Some(mut args), Some(caret)) = (send, caret.as_ref()) {
                                    args["paragraph_id"] = json!(caret);
                                    self.invoke_targeted("doc.paragraph_format", args);
                                    ui.close();
                                }
                            });
                        // 문단 번호 and 글머리표: a click puts the list on the selected paragraphs (`doc.paragraph_format`, `list`), and a
                        // click on the button that is on takes it off. Hangul's 한 수준 감소 (step 1, one level deeper) and 한 수준 증가 (-1)
                        // are `doc.list_indent` (record 484).
                        for (kind, icon, label) in [
                            (designllm_contracts::TextListKind::Numbered, "list-number", "문단 번호"),
                            (designllm_contracts::TextListKind::Bullet, "list-bullet", "글머리표"),
                        ] {
                            let on = state.list == Some(kind);
                            if widgets::icon_button(ui, icon, label, Some(on)).clicked() {
                                if let Some(caret) = caret.as_ref() {
                                    let list = match (on, kind) {
                                        (true, _) => "none",
                                        (false, designllm_contracts::TextListKind::Numbered) => "numbered",
                                        (false, designllm_contracts::TextListKind::Bullet) => "bullet",
                                    };
                                    self.invoke_targeted("doc.paragraph_format", json!({ "paragraph_id": caret, "list": list }));
                                }
                            }
                        }
                        ui.add_enabled_ui(indent_on, |ui| {
                            for (icon, label, step) in [("indent-increase", "한 수준 감소", 1), ("indent-decrease", "한 수준 증가", -1)] {
                                if widgets::icon_button(ui, icon, label, None).clicked() {
                                    if let Some(caret) = caret.as_ref() {
                                        self.invoke_targeted("doc.list_indent", json!({ "paragraph_id": caret, "step": step }));
                                    }
                                }
                            }
                        });
                        // 스타일: the document's paragraph styles; the caret's paragraph takes the one picked (`doc.paragraph_style`).
                        ui.add_enabled_ui(style_on && !styles.is_empty(), |ui| {
                            let style = widgets::small_button(ui, "text-style", "스타일", false);
                            if focus == Some(RibbonFocus::Style) && ui.is_enabled() {
                                reached = Some((RibbonFocus::Style.group(), open_menu_for_key(&style)));
                            }
                            let listed = styles.iter().any(|(id, _)| current_style.as_deref() == Some(id.as_str()));
                            egui::Popup::from_toggle_button_response(&style)
                                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                                .show(|ui| {
                                    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                                        for (id, label) in &styles {
                                            let entry = ui.selectable_label(current_style.as_deref() == Some(id.as_str()), label.as_str());
                                            crate::ui_record::note(ui, label, &entry);
                                            if !listed || current_style.as_deref() == Some(id.as_str()) {
                                                focus_menu_item(&entry);
                                            }
                                            if entry.clicked() {
                                                if let Some(caret) = caret.as_ref() {
                                                    self.invoke_targeted("doc.paragraph_style", json!({ "paragraph_id": caret, "style": id }));
                                                }
                                                ui.close();
                                            }
                                        }
                                    });
                                });
                        });
                    });
                });
            });
        });
        index += 1;
        if let Some(label) = office {
            drawn[index] = ribbon_group(ui, p, "개체", collapsed[index], |ui| {
                if ui.add_enabled_ui(ready, |ui| app_widgets::labeled_button(ui, p, Some("data-sheet"), label, false)).inner.clicked() {
                    self.open_office_editor();
                }
            });
        }
        // An expanded group keeps the width it took; a collapsed one keeps the width it had when it was last expanded.
        let kept: Vec<f32> = (0..drawn.len()).map(|i| if collapsed[i] { measured[i] } else { drawn[i] }).collect();
        ui.ctx().data_mut(|data| data.insert_temp(widths_id, kept));
        // Until the control is on (the selection or the styles are on their way), the key waits; a click or the next key drops it.
        if let Some(reached) = reached {
            self.ribbon_focus = None;
            ui.ctx().data_mut(|data| data.insert_temp(focused_id, reached));
        }
    }
}

impl DesktopApp {
    /// The document's paragraph styles as (id, label), in document order, from the engine's `flow.styles` (asked for once per
    /// revision). Until it answers, the list is empty and 스타일 is off.
    fn hangul_paragraph_styles(&mut self) -> Vec<(String, String)> {
        if let Some((artifact_id, revision)) = self.active.as_ref().map(|item| (item.id.clone(), item.revision)) {
            let current = self.flow_styles.as_ref().is_some_and(|(id, seen, _)| *id == artifact_id && *seen == revision);
            if !current {
                self.flow_styles = Some((artifact_id.clone(), revision, None));
                self.call("flow.styles", json!({ "artifact_id": artifact_id }), crate::app::PendingAction::FlowStyles { artifact_id, revision });
            }
        }
        let engine = self.flow_styles.as_ref().and_then(|(_, _, styles)| styles.clone()).unwrap_or_default();
        engine
            .into_iter()
            .filter(|style| style.kind == FlowStyleKind::Paragraph && !style.hidden)
            .map(|style| {
                let label = style.display_name.filter(|name| !name.is_empty()).unwrap_or_else(|| style.id.clone());
                (style.id, label)
            })
            .collect()
    }
}

/// The first line indent the 문단 간격·첫 줄 menu and Ctrl+F6 put on, in millimetres: 10 pt, one character of the body text.
pub(in crate::app) const FIRST_LINE_MM: f64 = 10.0 * 25.4 / 72.0;

/// Hangul's 줄 간격 values in percent of the line (the 줄 간격 menu, 2020's list).
pub(super) const HANGUL_LINE_SPACING: [u32; 6] = [100, 130, 160, 180, 200, 300];

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::app::link_flow_tests::paragraph;
    use crate::app::test_support::{Host, Window};
    use crate::app::Screen;
    use eframe::egui::{Event, Key, Modifiers};
    use designllm_contracts::{ArtifactBody, FlowBlock, FlowDocument, Intent, Operation, TextRange};

    /// The controls the last frame drew.
    pub(in crate::app::ribbon) fn controls(window: &mut Window, host: &mut Host) -> Vec<crate::ui_record::Control> {
        crate::ui_record::begin();
        window.settled_draw(host, 1.0);
        crate::ui_record::finish()
    }

    /// The last drawn control named `label` (in the window's language).
    pub(in crate::app::ribbon) fn control(window: &mut Window, host: &mut Host, label: &str) -> crate::ui_record::Control {
        let label = crate::i18n::tr(label).to_string();
        let drawn = controls(window, host);
        match drawn.iter().rposition(|control| control.label == label) {
            Some(index) => drawn.into_iter().nth(index).expect("the drawn control"),
            None => panic!("{label} is drawn; the frame drew {:?}", drawn.iter().map(|c| c.label.as_str()).collect::<Vec<_>>()),
        }
    }

    pub(in crate::app::ribbon) fn flow(host: &mut Host, id: &str) -> FlowDocument {
        match host.artifact(id).body {
            ArtifactBody::Flow(flow) => flow,
            _ => unreachable!("a flowing document"),
        }
    }

    /// Draws the window 2000 points wide, so that the whole Home tab, the 문단 group included, is on screen. At the default
    /// width the 문단 group folds into its menu (its buttons need about 1,300 points of ribbon).
    fn widen(window: &mut Window, host: &mut Host) {
        window.width = 2000.0;
        window.settled_draw(host, 1.0);
    }

    /// A HWP or HWPX document whose first section starts with `texts`, open in the editor.
    fn document(host: &mut Host, kind: &str, texts: &[&str]) -> (String, Window) {
        let id = host.create(kind, "문서");
        let section = match &host.artifact(&id).body {
            ArtifactBody::Flow(flow) => flow.sections[0].id.clone(),
            _ => unreachable!("a flowing document"),
        };
        let operations = texts
            .iter()
            .enumerate()
            .map(|(index, text)| Operation::InsertFlowBlock { section_id: section.clone(), index: index as u32 + 1, block: paragraph(text) })
            .collect();
        host.apply(&id, operations, [Intent::Content].into_iter().collect()).expect("the paragraphs are inserted");
        let mut window = Window::open(host, &id);
        window.app.screen = Screen::Editor;
        window.settled_draw(host, 1.0);
        (id, window)
    }

    /// The paragraph styles `flow.styles` lists for `id`, by the label the 스타일 list shows.
    fn engine_paragraph_styles(host: &mut Host, id: &str) -> Vec<String> {
        let answer = host.call("flow.styles", json!({ "artifact_id": id })).unwrap_or_else(|error| panic!("flow.styles answers: {error:?}"));
        answer["styles"]
            .as_array()
            .expect("a style list")
            .iter()
            .filter(|style| style["kind"] == "paragraph" && style["hidden"] != true)
            .map(|style| style["display_name"].as_str().unwrap_or_else(|| style["id"].as_str().expect("an id")).to_string())
            .collect()
    }

    pub(in crate::app::ribbon) fn paragraph_id(host: &mut Host, id: &str, text: &str) -> String {
        flow(host, id).sections.iter().flat_map(|s| s.blocks.iter()).filter_map(|b| match b { FlowBlock::Paragraph(p) => Some(p.clone()), _ => None }).collect::<Vec<_>>()
            .into_iter()
            .find(|p| crate::app::doc_tree::paragraph_text(p) == text)
            .map(|p| p.id.clone())
            .unwrap_or_else(|| panic!("a paragraph {text:?}"))
    }

    /// Puts the caret (or the range) in a paragraph, as a click in the text does.
    pub(in crate::app::ribbon) fn select(window: &mut Window, host: &mut Host, paragraph_id: &str, start: u32, end: u32) {
        let range = TextRange { paragraph_id: paragraph_id.to_owned(), start, end };
        window.app.set_selection(Selection { node_ids: Vec::new(), text_range: Some(range) });
        window.settle(host);
        window.settled_draw(host, 1.0);
    }

    /// Saves the document as `kind` into `dir`, opens the file again and returns its flow.
    pub(in crate::app::ribbon) fn save_and_reopen(host: &mut Host, id: &str, kind: &str, dir: &std::path::Path) -> FlowDocument {
        let opened = save_and_reopen_id(host, id, kind, dir);
        flow(host, &opened)
    }

    pub(in crate::app::ribbon) fn save_and_reopen_id(host: &mut Host, id: &str, kind: &str, dir: &std::path::Path) -> String {
        let path = dir.join(format!("hangul.{kind}"));
        let revision = host.artifact(id).revision;
        host.call("artifact.save", json!({
            "request_id": designllm_contracts::new_id(), "artifact_id": id, "expected_revision": revision,
            "target_path": path.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
        }))
        .unwrap_or_else(|error| panic!("the {kind} is saved: {error:?}"));
        let opened = host.call("artifact.open", json!({
            "request_id": designllm_contracts::new_id(), "actor": "test", "path": path.to_string_lossy(), "kind": kind,
        }))
        .unwrap_or_else(|error| panic!("the {kind} opens again: {error:?}"));
        opened["id"].as_str().expect("an id").to_string()
    }

    /// Runs `id` with `args` as the ribbon sends it: the arguments fit the schema, the window runs it without an error notice
    /// and the revision moves.
    fn run(window: &mut Window, host: &mut Host, document: &str, id: &str, args: Value) {
        let spec = crate::commands::find(id).unwrap_or_else(|| panic!("{id} is registered"));
        assert_eq!(crate::commands::validate(spec, &args), Ok(()), "{id} takes {args}");
        assert!(window.app.command_enabled_for_current_kind(id), "{id} is on");
        let before = host.artifact(document).revision;
        window.app.notices.clear();
        window.step(host, id, args.clone()).unwrap_or_else(|error| panic!("{id} {args}: {error}"));
        if let Some(notice) = window.app.notices.current(std::time::Instant::now()) {
            assert!(notice.severity != crate::notice::Severity::Error, "{id} {args}: the host refused: {}", notice.text);
        }
        assert!(host.artifact(document).revision > before, "{id} {args} changes the document");
        window.settled_draw(host, 1.0);
    }

    #[test]
    fn hangul_home_commands_are_registered_and_send_only_schema_arguments() {
        for id in HANGUL_HOME_COMMANDS {
            assert!(crate::commands::find(id).is_some(), "{id} is registered");
        }
        let range = TextRange { paragraph_id: "p1".into(), start: 0, end: 2 };
        let payloads = [
            ("text.style_range", target_args(&range, "font_family", json!("Pretendard"))),
            ("text.style_range", target_args(&range, "font_size", json!(10.5))),
            ("text.style_range", target_args(&range, "bold", json!(true))),
            ("text.style_range", target_args(&range, "char_ratio", json!(80))),
            ("text.style_range", target_args(&range, "letter_spacing_percent", json!(-5))),
            ("text.style_range", target_args(&range, "italic", json!(false))),
            ("text.style_range", target_args(&range, "color", json!("#0072B2"))),
            ("doc.paragraph_format", json!({ "paragraph_id": "p1", "align": "center" })),
            ("doc.paragraph_format", json!({ "paragraph_id": "p1", "line_spacing_percent": 160 })),
            ("doc.paragraph_format", json!({ "paragraph_id": "p1", "space_before": 12.0 })),
            ("edit.undo", json!({})),
            ("edit.redo", json!({})),
        ];
        for (id, args) in &payloads {
            let spec = crate::commands::find(id).expect("registered");
            assert_eq!(crate::commands::validate(spec, args), Ok(()), "{id} accepts {args}");
        }
        for (id, keys) in [
            ("text.style_range", vec!["paragraph_id", "start", "end", "font_family", "font_size", "bold", "italic", "color", "char_ratio", "letter_spacing_percent", "char_rel_size", "char_offset"]),
            ("doc.paragraph_format", vec!["paragraph_id", "align", "line_spacing_percent", "space_before", "space_after", "indent"]),
        ] {
            let schema: Value = serde_json::from_str(crate::commands::find(id).expect("registered").args).expect("a JSON schema");
            for key in keys {
                assert!(schema["properties"].get(key).is_some(), "{id} has {key} in its schema");
            }
        }
    }

    #[test]
    fn hwp_and_hwpx_home_draws_the_hangul_groups_for_a_caret_in_a_word() {
        for kind in ["hwp", "hwpx"] {
            let mut host = Host::start();
            let (id, mut window) = document(&mut host, kind, &["본문 문단"]);
            widen(&mut window, &mut host);
            // The blank paragraph of a new HWP or HWPX comes first, so the caret goes into the text.
            let text = paragraph_id(&mut host, &id, "본문 문단");
            select(&mut window, &mut host, &text, 1, 1);
            let found: Vec<(String, bool)> = controls(&mut window, &mut host).into_iter().map(|c| (c.label, c.enabled)).collect();
            let enabled = |label: &str| {
                let wanted = crate::i18n::tr(label);
                found.iter().find(|(name, _)| name.as_str() == &*wanted).map(|(_, on)| *on)
            };
            for label in ["실행 취소", "다시 실행", "붙이기", "오려 두기", "복사하기", "찾기", "찾아 바꾸기", "굵게", "기울임꼴", "밑줄", "취소선", "위 첨자", "아래 첨자", "장평", "자간", "상대 크기", "글자 위치", "스타일", "왼쪽 맞춤", "가운데 맞춤", "오른쪽 맞춤", "양쪽 맞춤", "줄 간격"] {
                assert!(enabled(label).is_some(), "{kind}: {label} is drawn");
            }
            assert_eq!(enabled("굵게"), Some(true), "{kind}: the caret is in a word");
            assert_eq!(enabled("왼쪽 맞춤"), Some(true), "{kind}: the caret is in a paragraph");
            assert_eq!(enabled("찾기"), Some(true), "{kind}: find is on");
            assert_eq!(enabled("붙이기"), Some(true), "{kind}: paste is on at a caret");
            assert_eq!(enabled("오려 두기"), Some(false), "{kind}: cut needs a selection");
            assert_eq!(enabled("찾아 바꾸기"), Some(true), "{kind}: replace is on");
        }
    }

    #[test]
    fn non_hangul_commands_cannot_silently_accept_hangul_metrics() {
        let mut host = Host::start();
        for kind in ["canvas", "figure", "slides", "docx"] {
            let id = host.create(kind, "Width");
            let before = host.artifact(&id).revision;
            for field in ["char_scale_x_milli", "char_rel_size_percent", "char_offset_percent"] {
                let patch: designllm_contracts::StylePatch = serde_json::from_value(json!({ (field): if field == "char_scale_x_milli" { 800 } else { 70 } })).unwrap();
                let set = Operation::SetStyle { node_ids: vec!["node".into()], patch: patch.clone() };
                let error = host.apply(&id, vec![set], [Intent::Design].into()).unwrap_err();
                assert!(error.message.contains(field), "{kind}: {error:?}");
                let range = TextRange { paragraph_id: "paragraph".into(), start: 0, end: 1 };
                let set = Operation::SetTextStyleRange { range, patch };
                let error = host.apply(&id, vec![set], [Intent::Design].into()).unwrap_err();
                assert_eq!(error.code, designllm_contracts::ErrorCode::UnsupportedOperation, "{kind}: {error:?}");
            }
            assert_eq!(host.artifact(&id).revision, before);
        }
    }

    #[test]
    fn hwp_and_hwpx_range_metrics_type_render_save_and_reopen() {
        let dir = scratch("range-metrics");
        let spec = crate::commands::find("text.style_range").unwrap();
        for bad in [json!({"char_ratio": 49}), json!({"char_ratio": 201}), json!({"letter_spacing_percent": -51}), json!({"letter_spacing_percent": 51}),
            json!({"char_rel_size": 9}), json!({"char_rel_size": 251}), json!({"char_offset": -101}), json!({"char_offset": 101})] {
            assert!(crate::commands::validate(spec, &bad).is_err());
        }
        for kind in KINDS {
            let mut host = Host::start();
            let (id, mut window) = filled(&mut host, kind, &["가나다라마바"], None);
            widen(&mut window, &mut host);
            let paragraph = paragraph_id(&mut host, &id, "가나다라마바");
            select(&mut window, &mut host, &paragraph, 0, 2);
            window.ctx.enable_accesskit();
            let screen = crate::app::test_support::screen(1.0, window.width, 800.0);
            let tree = window.ctx.run(screen, |ctx| { window.app.draw_frame(ctx); }).platform_output.accesskit_update.unwrap();
            for label in ["장평", "자간", "상대 크기", "글자 위치"] {
                assert!(tree.nodes.iter().any(|(_, n)| n.role() == egui::accesskit::Role::TextInput
                    && n.label() == Some(crate::i18n::tr(label).as_ref()) && !n.is_disabled()), "{kind} {label}");
            }
            for (start, ratio, spacing, size, offset) in [(0, 80, -5, 70, 25), (2, 120, 10, 140, -30)] {
                for (label, value) in [("장평", ratio), ("자간", spacing), ("상대 크기", size), ("글자 위치", offset)] {
                    select(&mut window, &mut host, &paragraph, start, start + 2);
                    let field = control(&mut window, &mut host, label);
                    assert!(field.enabled);
                    let before = host.artifact(&id).revision;
                    window.click(&mut host, 1.0, field.rect.center(), false);
                    press(&mut window, &mut host, vec![
                        press_key(Key::A, Modifiers::COMMAND), Event::Text(value.to_string()), press_key(Key::Enter, Modifiers::NONE),
                    ]);
                    window.settle(&mut host);
                    assert!(host.artifact(&id).revision > before, "{kind} {label} {value}: {:?}", window.message());
                }
            }
            let check = |flow: &FlowDocument| {
                let FlowBlock::Paragraph(p) = &flow.sections[0].blocks[0] else { panic!() };
                let values: Vec<_> = p.runs.iter().filter(|r| !r.text.is_empty()).map(|r| {
                    (r.text.as_str(), r.style.char_scale_x_milli, r.style.letter_spacing, r.style.font_size, r.style.char_rel_size_percent, r.style.char_offset_percent)
                }).collect();
                let size = values[0].3;
                assert_eq!(values, [("가나", Some(800), Some(-size * 5 / 100), size, Some(70), Some(25)),
                    ("다라", Some(1200), Some(size / 10), size, Some(140), Some(-30)), ("마바", None, None, size, None, None)], "{kind}");
            };
            check(&flow(&mut host, &id));
            let revision = host.artifact(&id).revision;
            let snapshot = host.call("render.get", json!({ "artifact_id": id, "expected_revision": revision, "page_index": 0,
                "profile": { "dpi": 72, "transparent": false } })).unwrap();
            let scene: designllm_contracts::RenderScene = serde_json::from_value(snapshot["scene"].clone()).unwrap();
            let widths: Vec<_> = scene.pages[0].primitives.iter().filter_map(|primitive| match primitive {
                designllm_contracts::Primitive::Text { style, shaped, origin, .. } => Some((style.char_scale_x_milli, shaped.caret_x[1], style.font_size, origin.y)),
                _ => None,
            }).collect();
            assert_eq!(widths.iter().map(|w| w.0).collect::<Vec<_>>(), [Some(800), Some(1200), None]);
            assert!(widths[0].1 < widths[2].1 && widths[2].1 < widths[1].1, "{widths:?}");
            for (i, size, offset) in [(0, 70, 25), (1, 140, -30)] {
                assert_eq!(widths[i].2, widths[2].2 * size / 100);
                assert_eq!(widths[i].3 - widths[2].3, widths[2].2 * offset / 100);
            }
            check(&save_and_reopen(&mut host, &id, kind, &dir));
            if let Some(folder) = std::env::var_os("DLT_SPLIT_DUMP") {
                std::fs::copy(dir.join(format!("hangul.{kind}")), std::path::Path::new(&folder).join(format!("metrics.{kind}"))).unwrap();
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn hwp_and_hwpx_bold_and_alignment_click_save_and_reopen() {
        let dir = std::env::temp_dir().join(format!("designllm-hangul-home-{}", designllm_contracts::new_id()));
        std::fs::create_dir(&dir).expect("a scratch directory");
        for kind in ["hwp", "hwpx"] {
            let mut host = Host::start();
            let (id, mut window) = document(&mut host, kind, &["첫째 문단", "둘째 문단"]);
            widen(&mut window, &mut host);
            let first = paragraph_id(&mut host, &id, "첫째 문단");
            select(&mut window, &mut host, &first, 0, 3);
            let bold = control(&mut window, &mut host, "굵게");
            assert!(bold.enabled, "{kind}: a selected word takes bold");
            window.click(&mut host, 1.0, bold.rect.center(), false);
            window.settle(&mut host);
            let centre = control(&mut window, &mut host, "가운데 맞춤");
            assert!(centre.enabled, "{kind}: the caret is in a paragraph");
            window.click(&mut host, 1.0, centre.rect.center(), false);
            window.settle(&mut host);
            let reopened = save_and_reopen(&mut host, &id, kind, &dir);
            let para = reopened.sections[0].blocks.iter().find_map(|block| match block {
                FlowBlock::Paragraph(p) if crate::app::doc_tree::paragraph_text(&p) == "첫째 문단" => Some(p.clone()),
                _ => None,
            });
            let para = para.unwrap_or_else(|| panic!("{kind}: the first paragraph is saved"));
            assert!(para.runs.iter().take(1).all(|run| run.style.bold), "{kind}: the first three characters are bold after reopening");
            assert_eq!(para.format.align, "center", "{kind}: the paragraph is centred after reopening");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 줄 간격 160 % (the menu's command) on the caret's paragraph, saved and opened again: the value the file keeps.
    #[test]
    fn hwp_and_hwpx_line_spacing_is_kept_after_save_and_reopen() {
        let dir = std::env::temp_dir().join(format!("designllm-hangul-spacing-{}", designllm_contracts::new_id()));
        std::fs::create_dir(&dir).expect("a scratch directory");
        for kind in ["hwp", "hwpx"] {
            let mut host = Host::start();
            let (id, mut window) = document(&mut host, kind, &["첫째 문단"]);
            let first = paragraph_id(&mut host, &id, "첫째 문단");
            select(&mut window, &mut host, &first, 1, 1);
            run(&mut window, &mut host, &id, "doc.paragraph_format", json!({ "paragraph_id": first, "line_spacing_percent": 160 }));
            let reopened = save_and_reopen(&mut host, &id, kind, &dir);
            let para = reopened.sections[0].blocks.iter().find_map(|block| match block {
                FlowBlock::Paragraph(p) if crate::app::doc_tree::paragraph_text(p) == "첫째 문단" => Some(p.clone()),
                _ => None,
            });
            let para = para.unwrap_or_else(|| panic!("{kind}: the first paragraph is saved"));
            assert_eq!(para.format.line_spacing_percent, Some(160), "{kind}: the line spacing is kept");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Click, save and reopen paragraph spacing, the first line indent and both margins. The margins toggle independently.
    #[test]
    fn hwp_and_hwpx_paragraph_space_and_first_line_click_save_and_reopen() {
        let dir = scratch("first-line");
        for kind in KINDS {
            let mut host = Host::start();
            let (id, mut window) = document(&mut host, kind, &["첫째 문단"]);
            widen(&mut window, &mut host);
            let first = paragraph_id(&mut host, &id, "첫째 문단");
            select(&mut window, &mut host, &first, 1, 1);
            // A new HWPX document's paragraphs have space below; a new HWP document's have none.
            run(&mut window, &mut host, &id, "doc.paragraph_format", json!({ "paragraph_id": first, "space_after": 0.0 }));
            let pick = |window: &mut Window, host: &mut Host, label: &str| {
                click_button(window, host, "문단 간격·첫 줄");
                click_button(window, host, label);
                window.settle(host);
            };
            let points = |flow: &FlowDocument| {
                let format = flow.sections[0].blocks.iter().find_map(|block| match block {
                    FlowBlock::Paragraph(p) if crate::app::doc_tree::paragraph_text(p) == "첫째 문단" => Some(p.format.clone()),
                    _ => None,
                }).expect("the paragraph");
                [format.space_before, format.space_after, format.indent, format.left_indent, format.right_indent]
                    .map(|emu| (emu as f64 / EMU_PER_PT as f64 * 10.0).round() / 10.0)
            };
            for label in ["문단 위 간격 넣기", "문단 아래 간격 넣기", "첫 줄 들여쓰기 넣기", "왼쪽 여백 넣기", "오른쪽 여백 넣기"] {
                pick(&mut window, &mut host, label);
            }
            let set = [PARAGRAPH_SPACE_PT, PARAGRAPH_SPACE_PT, 10.0, 10.0, 10.0];
            assert_eq!(points(&flow(&mut host, &id)), set, "{kind}");
            assert_eq!(points(&save_and_reopen(&mut host, &id, kind, &dir)), set, "{kind}: after reopening");
            pick(&mut window, &mut host, "왼쪽 여백 빼기");
            assert_eq!(points(&flow(&mut host, &id))[3..], [0.0, 10.0]);
            pick(&mut window, &mut host, "오른쪽 여백 빼기");
            pick(&mut window, &mut host, "첫 줄 들여쓰기 빼기");
            assert_eq!(points(&flow(&mut host, &id)), [PARAGRAPH_SPACE_PT, PARAGRAPH_SPACE_PT, 0.0, 0.0, 0.0], "{kind}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 밑줄, 취소선, 위 첨자 and 아래 첨자 (the 글꼴 buttons) by clicks on the selected characters: each click puts its mark on,
    /// a second click on the same button takes it off. The saved file opens with the marks the buttons showed.
    #[test]
    fn hwp_and_hwpx_underline_strike_and_scripts_click_save_and_reopen() {
        let dir = scratch("marks");
        for kind in KINDS {
            let mut host = Host::start();
            // With previews: the editor's page must be drawn for the characters to be selected (`edit`).
            let (id, mut window) = filled(&mut host, kind, &["첫째 문단"], None);
            let first = paragraph_id(&mut host, &id, "첫째 문단");
            let target = TextRange { paragraph_id: first.clone(), start: 0, end: 2 };
            select_in(&mut window, &mut host, &first, 0, 2);
            for label in ["밑줄", "취소선", "위 첨자"] {
                let button = control(&mut window, &mut host, label);
                assert!(button.enabled, "{kind}: {label} takes the selected characters");
                window.click(&mut host, 1.0, button.rect.center(), false);
                window.settle(&mut host);
            }
            assert_eq!(
                text_marks(&flow(&mut host, &id), &target),
                Marks { underline: true, strike: true, superscript: true, subscript: false },
                "{kind}: the three buttons are on"
            );
            let rest = TextRange { paragraph_id: first.clone(), start: 2, end: 5 };
            assert_eq!(text_marks(&flow(&mut host, &id), &rest), Marks::default(), "{kind}: the characters after the selection have no mark");
            let reopened = save_and_reopen(&mut host, &id, kind, &dir);
            assert_eq!(
                text_marks(&reopened, &target),
                Marks { underline: true, strike: true, superscript: true, subscript: false },
                "{kind}: the marks are kept after reopening"
            );

            // Pressing 밑줄 and 위 첨자 again takes them off; 취소선 stays on.
            for label in ["밑줄", "위 첨자"] {
                let button = control(&mut window, &mut host, label);
                window.click(&mut host, 1.0, button.rect.center(), false);
                window.settle(&mut host);
            }
            assert_eq!(
                text_marks(&flow(&mut host, &id), &target),
                Marks { underline: false, strike: true, superscript: false, subscript: false },
                "{kind}: the second press takes the mark off ({:?})",
                window.message()
            );
            let again = dir.join("again");
            std::fs::create_dir_all(&again).expect("a second folder");
            let reopened = save_and_reopen(&mut host, &id, kind, &again);
            assert_eq!(
                text_marks(&reopened, &target),
                Marks { underline: false, strike: true, superscript: false, subscript: false },
                "{kind}: the cleared marks are kept after reopening"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 스타일 lists the document's paragraph styles; a click on one gives the caret's paragraph that style, and the saved file
    /// opens with it.
    #[test]
    fn hwp_and_hwpx_paragraph_style_from_the_style_list_saves_and_reopens() {
        let dir = scratch("style");
        for kind in KINDS {
            let mut host = Host::start();
            let (id, mut window) = document(&mut host, kind, &["첫째 문단"]);
            widen(&mut window, &mut host);
            let first = paragraph_id(&mut host, &id, "첫째 문단");
            select(&mut window, &mut host, &first, 1, 1);
            let button = control(&mut window, &mut host, "스타일");
            assert!(button.enabled, "{kind}: 스타일 is on at a caret");
            window.click(&mut host, 1.0, button.rect.center(), false);
            // The popover is drawn, with the style names, in the frame after the click.
            press(&mut window, &mut host, Vec::new());
            let names = engine_paragraph_styles(&mut host, &id);
            let entry = controls(&mut window, &mut host)
                .into_iter()
                .find(|c| names.contains(&c.label))
                .unwrap_or_else(|| panic!("{kind}: a document style is listed"));
            let picked = entry.label.clone();
            window.click(&mut host, 1.0, entry.rect.center(), false);
            window.settle(&mut host);
            press(&mut window, &mut host, Vec::new());
            let reopened = save_and_reopen(&mut host, &id, kind, &dir);
            let para = reopened.sections[0].blocks.iter().find_map(|block| match block {
                FlowBlock::Paragraph(p) if crate::app::doc_tree::paragraph_text(p) == "첫째 문단" => Some(p.clone()),
                _ => None,
            });
            let para = para.unwrap_or_else(|| panic!("{kind}: the first paragraph is saved"));
            assert_eq!(para.style_ref.as_deref(), Some(picked.as_str()), "{kind}: the paragraph has the picked style after reopening");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The Home tab at 1100, 1280 and 1600 px: each Hangul command button lies inside the window, and no two of them overlap
    /// (record 480, item 6). A group that does not fit is collapsed by `collapsed_groups`, so its buttons are not drawn.
    #[test]
    fn hwp_and_hwpx_home_fits_at_1100_1280_and_1600_px() {
        const BUTTONS: [&str; 32] = [
            "장평", "자간", "상대 크기", "글자 위치",
            "실행 취소", "다시 실행", "붙이기", "오려 두기", "복사하기", "찾기", "찾아 바꾸기", "굵게", "기울임꼴", "밑줄", "취소선",
            "위 첨자", "아래 첨자", "글꼴 크기 크게", "글꼴 크기 작게", "글자 색", "왼쪽 맞춤", "가운데 맞춤", "오른쪽 맞춤",
            "양쪽 맞춤", "줄 간격", "문단 간격·첫 줄", "문단 번호", "글머리표", "한 수준 감소", "한 수준 증가", "스타일", "모양 복사",
        ];
        let wanted: Vec<String> = BUTTONS.iter().map(|label| crate::i18n::tr(label).to_string()).collect();
        for kind in KINDS {
            for width in [1100.0_f32, 1280.0, 1600.0] {
                let mut host = Host::start();
                let (id, mut window) = document(&mut host, kind, &["본문 문단"]);
                let text = paragraph_id(&mut host, &id, "본문 문단");
                select(&mut window, &mut host, &text, 1, 1);
                window.width = width;
                window.settled_draw(&mut host, 1.0);
                // The frames of one draw each record the same button; one copy of each is kept.
                let mut drawn: Vec<crate::ui_record::Control> = Vec::new();
                for control in controls(&mut window, &mut host).into_iter().filter(|c| wanted.contains(&c.label)) {
                    if !drawn.iter().any(|d| d.label == control.label && (d.rect.min - control.rect.min).length() < 0.5) {
                        drawn.push(control);
                    }
                }
                let mut problems = Vec::new();
                for control in &drawn {
                    if !(control.rect.min.x >= -0.5 && control.rect.max.x <= width + 0.5) {
                        problems.push(format!("{} lies outside the window {:?}", control.label, control.rect));
                    }
                }
                for (index, a) in drawn.iter().enumerate() {
                    for b in &drawn[index + 1..] {
                        let overlap = a.rect.intersect(b.rect);
                        if overlap.width() > 1.0 && overlap.height() > 1.0 {
                            problems.push(format!("{} overlaps {}", a.label, b.label));
                        }
                    }
                }
                let shown: Vec<String> = drawn.iter().map(|c| format!("{}@{:.0}-{:.0}", c.label, c.rect.min.x, c.rect.max.x)).collect();
                assert!(problems.is_empty() && !drawn.is_empty(), "{kind} {width}px: {problems:?}; drawn: {shown:?}");
            }
        }
    }

    /// The list of each paragraph of the file saved as `dir/step` and opened again: its text, and its list kind and level.
    fn saved_lists(host: &mut Host, id: &str, kind: &str, dir: &std::path::Path, step: &str) -> Vec<(String, Option<(designllm_contracts::TextListKind, u8)>)> {
        let target = dir.join(step);
        std::fs::create_dir_all(&target).expect("a scratch step directory");
        let flow = save_and_reopen(host, id, kind, &target);
        flow.sections[0]
            .blocks
            .iter()
            .filter_map(|block| match block {
                FlowBlock::Paragraph(p) => Some((crate::app::doc_tree::paragraph_text(p), p.format.list.as_ref().map(|list| (list.kind, list.level)))),
                _ => None,
            })
            .collect()
    }

    /// The list of the paragraph `text` in a `saved_lists` answer.
    fn list_of(lists: &[(String, Option<(designllm_contracts::TextListKind, u8)>)], text: &str) -> Option<(designllm_contracts::TextListKind, u8)> {
        lists.iter().find(|(name, _)| name == text).and_then(|(_, list)| *list)
    }

    /// Clicks the enabled button `label`, as a click does, and lets the change land.
    pub(in crate::app::ribbon) fn click_button(window: &mut Window, host: &mut Host, label: &str) {
        let button = control(window, host, label);
        assert!(button.enabled, "{label} is on");
        window.click(host, 1.0, button.rect.center(), false);
        window.settle(host);
    }

    /// 문단 번호, 글머리표, 한 수준 감소 and 한 수준 증가 (record 484) on the caret's paragraph and on a selection of paragraphs.
    /// A click on the button that is on takes the list off; the saved file opens with each result.
    #[test]
    fn hwp_and_hwpx_list_buttons_click_save_and_reopen() {
        use designllm_contracts::TextListKind::{Bullet, Numbered};
        let dir = scratch("list");
        for kind in KINDS {
            let mut host = Host::start();
            let (id, mut window) = document(&mut host, kind, &["첫째 문단", "둘째 문단", "셋째 문단"]);
            widen(&mut window, &mut host);
            let first = paragraph_id(&mut host, &id, "첫째 문단");
            let second = paragraph_id(&mut host, &id, "둘째 문단");
            select(&mut window, &mut host, &first, 1, 1);
            click_button(&mut window, &mut host, "문단 번호");
            let lists = saved_lists(&mut host, &id, kind, &dir, "numbered");
            assert_eq!(list_of(&lists, "첫째 문단"), Some((Numbered, 0)), "{kind}: 문단 번호 numbers the caret's paragraph");
            assert_eq!(list_of(&lists, "둘째 문단"), None, "{kind}: the next paragraph has no list");

            click_button(&mut window, &mut host, "한 수준 감소");
            let lists = saved_lists(&mut host, &id, kind, &dir, "deeper");
            assert_eq!(list_of(&lists, "첫째 문단"), Some((Numbered, 1)), "{kind}: 한 수준 감소 moves the number one level deeper");

            click_button(&mut window, &mut host, "한 수준 증가");
            let lists = saved_lists(&mut host, &id, kind, &dir, "shallower");
            assert_eq!(list_of(&lists, "첫째 문단"), Some((Numbered, 0)), "{kind}: 한 수준 증가 moves it back");

            click_button(&mut window, &mut host, "문단 번호");
            let lists = saved_lists(&mut host, &id, kind, &dir, "cleared");
            assert_eq!(list_of(&lists, "첫째 문단"), None, "{kind}: a second click takes the number off");

            select(&mut window, &mut host, &second, 1, 1);
            click_button(&mut window, &mut host, "글머리표");
            let lists = saved_lists(&mut host, &id, kind, &dir, "bullet");
            assert_eq!(list_of(&lists, "둘째 문단"), Some((Bullet, 0)), "{kind}: 글머리표 bullets the caret's paragraph");

            let third = paragraph_id(&mut host, &id, "셋째 문단");
            crate::app::story_range_tests::select(&mut window, &mut host, (&first, 0), (&third, 3));
            click_button(&mut window, &mut host, "문단 번호");
            let lists = saved_lists(&mut host, &id, kind, &dir, "several");
            for text in ["첫째 문단", "둘째 문단", "셋째 문단"] {
                assert_eq!(list_of(&lists, text), Some((Numbered, 0)), "{kind}: {text} is numbered with the selection");
            }

            click_button(&mut window, &mut host, "문단 번호");
            let lists = saved_lists(&mut host, &id, kind, &dir, "several-cleared");
            for text in ["첫째 문단", "둘째 문단", "셋째 문단"] {
                assert_eq!(list_of(&lists, text), None, "{kind}: {text} has no list after the second click");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 복사하기 and 붙이기 (the Home tab's buttons) carry underline, strikethrough and superscript into another paragraph, and the
    /// saved file opens with them (record 482). The characters keep their marks one by one.
    #[test]
    fn hwp_and_hwpx_copy_and_paste_keep_underline_strike_and_superscript() {
        let dir = scratch("marks-paste");
        for kind in KINDS {
            let mut host = Host::start();
            let (id, mut window) = filled(&mut host, kind, &["가나다라", "마바"], None);
            let first = paragraph_id(&mut host, &id, "가나다라");
            let second = paragraph_id(&mut host, &id, "마바");
            run(&mut window, &mut host, &id, "text.style_range", json!({ "paragraph_id": first, "start": 0, "end": 1, "underline": true }));
            run(&mut window, &mut host, &id, "text.style_range", json!({ "paragraph_id": first, "start": 1, "end": 2, "strikethrough": true }));
            run(&mut window, &mut host, &id, "text.style_range", json!({ "paragraph_id": first, "start": 2, "end": 3, "baseline": "superscript" }));
            select(&mut window, &mut host, &first, 0, 4);
            let copy = control(&mut window, &mut host, "복사하기");
            assert!(copy.enabled, "{kind}: copy takes the selection");
            window.click(&mut host, 1.0, copy.rect.center(), false);
            window.settle(&mut host);
            crate::app::story_enter_tests::edit(&mut window, &mut host, &second, 2);
            let paste = control(&mut window, &mut host, "붙이기");
            assert!(paste.enabled, "{kind}: paste is on at a caret");
            window.click(&mut host, 1.0, paste.rect.center(), false);
            window.settle(&mut host);
            assert_eq!(texts(&mut host, &id), ["가나다라", "마바가나다라"], "{kind}: 붙이기");

            let folder = dir.join(kind);
            std::fs::create_dir_all(&folder).expect("a folder for each kind");
            let reopened = save_and_reopen(&mut host, &id, kind, &folder);
            let pasted = reopened.sections[0].blocks.iter().find_map(|block| match block {
                FlowBlock::Paragraph(p) if crate::app::doc_tree::paragraph_text(p) == "마바가나다라" => Some(p.id.clone()),
                _ => None,
            });
            let pasted = pasted.unwrap_or_else(|| panic!("{kind}: the pasted paragraph is saved"));
            let range = |start: u32, end: u32| TextRange { paragraph_id: pasted.clone(), start, end };
            let none = Marks::default();
            let expect = [
                (2, 3, Marks { underline: true, ..none }),
                (3, 4, Marks { strike: true, ..none }),
                (4, 5, Marks { superscript: true, ..none }),
                (5, 6, none),
            ];
            for (start, end, marks) in expect {
                assert_eq!(text_marks(&reopened, &range(start, end)), marks, "{kind}: the pasted characters {start}..{end} after reopening");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Each character of the paragraph `text` with its bold, in order (none when the paragraph is not there).
    fn char_bold(document: &FlowDocument, text: &str) -> Vec<(char, bool)> {
        let mut out = Vec::new();
        for block in document.sections.iter().flat_map(|section| &section.blocks) {
            if let FlowBlock::Paragraph(p) = block {
                if crate::app::doc_tree::paragraph_text(p) == text {
                    for run in &p.runs {
                        out.extend(run.text.chars().map(|c| (c, run.style.bold)));
                    }
                    break;
                }
            }
        }
        out
    }

    /// Typing over a selection in HWP and HWPX gives the typed text the shape the characters before the selection have (record
    /// 154): over the bold 마바 the new 새글 is plain, and at the start of a paragraph it takes the first character that stays.
    /// The saved file keeps it.
    #[test]
    fn hwp_and_hwpx_typing_over_a_selection_takes_the_shape_before_it() {
        let dir = scratch("typing");
        for kind in KINDS {
            let mut host = Host::start();
            let (id, mut window) = filled(&mut host, kind, &["가나다마바사"], None);
            let p = paragraph_id(&mut host, &id, "가나다마바사");
            run(&mut window, &mut host, &id, "text.style_range", json!({ "paragraph_id": p, "start": 3, "end": 5, "bold": true }));
            select_in(&mut window, &mut host, &p, 3, 5);
            let revision = host.artifact(&id).revision;
            press(&mut window, &mut host, vec![Event::Text("새글".into())]);
            assert_eq!(texts(&mut host, &id), ["가나다새글사"], "{kind}: typed over 마바");
            assert_eq!(host.artifact(&id).revision, revision + 1, "{kind}: the typing is one change");
            let plain: Vec<(char, bool)> = "가나다새글사".chars().map(|c| (c, false)).collect();
            assert_eq!(char_bold(&flow(&mut host, &id), "가나다새글사"), plain, "{kind}: the typed text is plain");
            let folder = dir.join(format!("{kind}-middle"));
            std::fs::create_dir_all(&folder).expect("a folder");
            let reopened = save_and_reopen(&mut host, &id, kind, &folder);
            assert_eq!(char_bold(&reopened, "가나다새글사"), plain, "{kind}: the typed text is plain after reopening");

            // The start of a paragraph: 가나 (bold) is typed over; the first character that stays, 다, is plain, so X is plain.
            let mut host = Host::start();
            let (id, mut window) = filled(&mut host, kind, &["가나다"], None);
            let p = paragraph_id(&mut host, &id, "가나다");
            run(&mut window, &mut host, &id, "text.style_range", json!({ "paragraph_id": p, "start": 0, "end": 2, "bold": true }));
            select_in(&mut window, &mut host, &p, 0, 2);
            press(&mut window, &mut host, vec![Event::Text("X".into())]);
            assert_eq!(texts(&mut host, &id), ["X다"], "{kind}: typed over 가나");
            let folder = dir.join(format!("{kind}-start"));
            std::fs::create_dir_all(&folder).expect("a folder");
            let reopened = save_and_reopen(&mut host, &id, kind, &folder);
            assert_eq!(char_bold(&reopened, "X다"), [('X', false), ('다', false)], "{kind}: X is plain after reopening");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The paragraph texts of the body, in order.
    pub(in crate::app::ribbon) const KINDS: [&str; 2] = ["hwp", "hwpx"];

    /// Presses `events` and lets the window settle for twelve frames, as the editor tests do.
    fn press(window: &mut Window, host: &mut Host, events: Vec<Event>) {
        window.frame(host, 1.0, events);
        for _ in 0..12 {
            window.frame(host, 1.0, Vec::new());
        }
    }

    /// A key with Ctrl as `App::update` takes it: the input hook, the window's shortcuts, then the frame. [`press`] leaves the
    /// shortcuts out.
    fn shortcut(window: &mut Window, host: &mut Host, key: Key) {
        let mut input = crate::app::test_support::screen(1.0, 1280.0, 800.0);
        input.modifiers = Modifiers::COMMAND;
        input.events.push(press_key(key, Modifiers::COMMAND));
        eframe::App::raw_input_hook(&mut window.app, &window.ctx, &mut input);
        window.app.screen = crate::app::Screen::Editor;
        let app = &mut window.app;
        let _ = window.ctx.run(input, |ctx| {
            app.handle_shortcuts(ctx);
            app.draw_frame(ctx);
        });
        window.settle(host);
        press(window, host, Vec::new());
    }

    fn texts(host: &mut Host, id: &str) -> Vec<String> {
        crate::app::story_range_tests::body(host, id).into_iter().map(|(text, _)| text).collect()
    }

    /// The paragraph texts of a flow read back from a saved file.
    fn texts_of(document: &FlowDocument) -> Vec<String> {
        document.sections.iter().flat_map(|section| &section.blocks).filter_map(|block| match block {
            FlowBlock::Paragraph(p) => Some(crate::app::doc_tree::paragraph_text(p)),
            _ => None,
        }).collect()
    }

    /// A `kind` document whose paragraphs are `texts` (the blank first paragraph takes the first text), with `block` after them,
    /// drawn in the editor.
    pub(in crate::app::ribbon) fn filled(host: &mut Host, kind: &str, texts: &[&str], block: Option<FlowBlock>) -> (String, Window) {
        let id = host.create(kind, "문서");
        let (section, first) = match &host.artifact(&id).body {
            ArtifactBody::Flow(flow) => (flow.sections[0].id.clone(), designllm_flow::tree::block_id(&flow.sections[0].blocks[0]).to_owned()),
            _ => unreachable!("a flowing document"),
        };
        let mut operations = vec![Operation::ReplaceText { range: TextRange { paragraph_id: first, start: 0, end: 0 }, text: texts[0].into() }];
        for (index, text) in texts[1..].iter().enumerate() {
            operations.push(Operation::InsertFlowBlock { section_id: section.clone(), index: index as u32 + 1, block: paragraph(text) });
        }
        if let Some(block) = block {
            operations.push(Operation::InsertFlowBlock { section_id: section.clone(), index: texts.len() as u32, block });
        }
        host.apply(&id, operations, [Intent::Content].into_iter().collect()).expect("the paragraphs are inserted");
        let mut window = Window::open_with_previews(host, &id);
        window.app.screen = Screen::Editor;
        window.settled_draw(host, 1.0);
        (id, window)
    }

    /// Puts the caret at `from` in paragraph `paragraph_id` and selects up to `to` with Shift+Right, as the keys do.
    fn select_in(window: &mut Window, host: &mut Host, paragraph_id: &str, from: u32, to: u32) {
        crate::app::story_enter_tests::edit(window, host, paragraph_id, from);
        let keys: Vec<Event> = (from..to).map(|_| Event::Key { key: Key::ArrowRight, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::SHIFT }).collect();
        if !keys.is_empty() {
            window.frame(host, 1.0, keys);
            window.settled_draw(host, 1.0);
        }
    }

    /// A key press with `modifiers`, as the window gets it.
    fn press_key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers }
    }

    /// A command as the Home tab sends it: the arguments fit its schema and it is on for this document. Returns the notice the
    /// window shows after it, if any.
    fn command(window: &mut Window, host: &mut Host, id: &str, args: Value) -> Option<String> {
        let spec = crate::commands::find(id).unwrap_or_else(|| panic!("{id} is registered"));
        assert_eq!(crate::commands::validate(spec, &args), Ok(()), "{id} takes {args}");
        assert!(window.app.command_enabled_for_current_kind(id), "{id} is on");
        window.app.notices.clear();
        window.step(host, id, args.clone()).unwrap_or_else(|error| panic!("{id} {args}: {error}"));
        window.settled_draw(host, 1.0);
        window.app.notices.current(std::time::Instant::now()).map(|notice| notice.text.clone())
    }

    /// The document saved as `kind` into `dir` and opened again: its paragraph texts.
    fn reopened_texts(host: &mut Host, id: &str, kind: &str, dir: &std::path::Path) -> Vec<String> {
        texts_of(&save_and_reopen(host, id, kind, dir))
    }

    pub(in crate::app::ribbon) fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("designllm-hangul-{name}-{}", designllm_contracts::new_id()));
        std::fs::create_dir(&dir).expect("a scratch directory");
        dir
    }

    /// Ctrl+C, Ctrl+X and Ctrl+V in a paragraph, and 복사하기, 오려 두기 and 붙이기 (the Home tab's commands): a copy pasted
    /// after the caret, a cut that removes the selection, and undo taking the cut back.
    #[test]
    fn hangul_copy_cut_and_paste_inside_a_paragraph() {
        let dir = scratch("inside");
        for kind in KINDS {
            // 복사하기 then 붙이기.
            let mut host = Host::start();
            let (id, mut window) = filled(&mut host, kind, &["가나다라"], None);
            let p = paragraph_id(&mut host, &id, "가나다라");
            select(&mut window, &mut host, &p, 0, 2);
            let revision = host.artifact(&id).revision;
            assert_eq!(command(&mut window, &mut host, "doc.copy", json!({})), None, "{kind}: copy");
            assert_eq!(host.artifact(&id).revision, revision, "{kind}: copying changes nothing");
            run(&mut window, &mut host, &id, "doc.paste", json!({ "paragraph_id": p, "start": 4, "end": 4 }));
            assert_eq!(texts(&mut host, &id), ["가나다라가나"], "{kind}: 붙이기");
            assert_eq!(reopened_texts(&mut host, &id, kind, &dir), ["가나다라가나"], "{kind}: 붙이기, saved");

            // Ctrl+C, then Ctrl+V at the end of the paragraph.
            let mut host = Host::start();
            let (id, mut window) = filled(&mut host, kind, &["가나다라"], None);
            let p = paragraph_id(&mut host, &id, "가나다라");
            select_in(&mut window, &mut host, &p, 0, 2);
            press(&mut window, &mut host, vec![Event::Copy]);
            window.app.finish_inline_text_edit();
            press(&mut window, &mut host, Vec::new());
            crate::app::story_enter_tests::edit(&mut window, &mut host, &p, 4);
            press(&mut window, &mut host, vec![Event::Paste("가나".into())]);
            assert_eq!(texts(&mut host, &id), ["가나다라가나"], "{kind}: Ctrl+V");

            // 오려 두기 removes the selection; undo takes the cut back.
            let mut host = Host::start();
            let (id, mut window) = filled(&mut host, kind, &["가나다라"], None);
            let p = paragraph_id(&mut host, &id, "가나다라");
            select_in(&mut window, &mut host, &p, 1, 3);
            run(&mut window, &mut host, &id, "doc.cut", json!({ "paragraph_id": p, "start": 1, "end": 3 }));
            assert_eq!(texts(&mut host, &id), ["가라"], "{kind}: 오려 두기");
            window.app.finish_inline_text_edit();
            press(&mut window, &mut host, Vec::new());
            run(&mut window, &mut host, &id, "edit.undo", json!({}));
            assert_eq!(texts(&mut host, &id), ["가나다라"], "{kind}: undo restores the cut");

            // Ctrl+X over a selection, then undo.
            let mut host = Host::start();
            let (id, mut window) = filled(&mut host, kind, &["가나다라"], None);
            let p = paragraph_id(&mut host, &id, "가나다라");
            select_in(&mut window, &mut host, &p, 0, 2);
            let revision = host.artifact(&id).revision;
            press(&mut window, &mut host, vec![Event::Cut]);
            assert_eq!(texts(&mut host, &id), ["다라"], "{kind}: Ctrl+X");
            assert_eq!(host.artifact(&id).revision, revision + 1, "{kind}: the cut is one change");
            window.app.finish_inline_text_edit();
            press(&mut window, &mut host, Vec::new());
            run(&mut window, &mut host, &id, "edit.undo", json!({}));
            assert_eq!(texts(&mut host, &id), ["가나다라"], "{kind}: undo takes back Ctrl+X");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Pasted text with a line break ends the paragraph at the break (record 439 for typed text); the paragraphs are saved and
    /// opened again as they are.
    #[test]
    fn hangul_paste_of_text_with_a_line_break_splits_the_paragraph() {
        let dir = scratch("break");
        for kind in KINDS {
            let mut host = Host::start();
            let (id, mut window) = filled(&mut host, kind, &["가나다"], None);
            let p = paragraph_id(&mut host, &id, "가나다");
            crate::app::story_enter_tests::edit(&mut window, &mut host, &p, 1);
            let revision = host.artifact(&id).revision;
            press(&mut window, &mut host, vec![Event::Paste("X\nY".into())]);
            assert_eq!(host.artifact(&id).revision, revision + 1, "{kind}: the paste is one change ({:?})", window.message());
            assert_eq!(texts(&mut host, &id), ["가X", "Y나다"], "{kind}");
            assert_eq!(reopened_texts(&mut host, &id, kind, &dir), ["가X", "Y나다"], "{kind}: saved");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Pasted text with a tab: the file either takes the tab, or the paste is refused with a Korean notice and the text is
    /// left as it was (HWPX's text cannot take a tab yet, record 480).
    #[test]
    fn hangul_paste_of_text_with_a_tab_keeps_the_text_or_says_why() {
        for kind in KINDS {
            let mut host = Host::start();
            let (id, mut window) = filled(&mut host, kind, &["가나다"], None);
            let p = paragraph_id(&mut host, &id, "가나다");
            crate::app::story_enter_tests::edit(&mut window, &mut host, &p, 1);
            let revision = host.artifact(&id).revision;
            press(&mut window, &mut host, vec![Event::Paste("X\tY".into())]);
            let now = texts(&mut host, &id);
            if now == ["가나다"] {
                let notice = window.app.notices.current(std::time::Instant::now()).map(|notice| notice.text.clone());
                let notice = notice.unwrap_or_else(|| panic!("{kind}: a refused tab says why"));
                assert!(notice.chars().any(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c)), "{kind}: Korean notice, got {notice:?}");
                assert_eq!(host.artifact(&id).revision, revision, "{kind}: nothing changes");
            } else {
                assert_eq!(now, ["가X\tY나다"], "{kind}: the tab is kept");
            }
        }
    }

    /// A paste over a selection across two paragraphs replaces it, the line break starts a paragraph (record 439).
    #[test]
    fn hangul_paste_over_a_selection_across_two_paragraphs() {
        let dir = scratch("across");
        for kind in KINDS {
            let mut host = Host::start();
            let (id, mut window) = filled(&mut host, kind, &["가나다라", "마바사"], None);
            let first = paragraph_id(&mut host, &id, "가나다라");
            let second = paragraph_id(&mut host, &id, "마바사");
            crate::app::story_range_tests::select(&mut window, &mut host, (&first, 2), (&second, 1));
            let revision = host.artifact(&id).revision;
            press(&mut window, &mut host, vec![Event::Paste("P\nQ".into())]);
            assert_eq!(host.artifact(&id).revision, revision + 1, "{kind}: one change");
            assert_eq!(texts(&mut host, &id), ["가나P", "Q바사"], "{kind}");
            assert_eq!(reopened_texts(&mut host, &id, kind, &dir), ["가나P", "Q바사"], "{kind}: saved");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Pasting in a table cell goes into the cell's paragraph and nowhere else.
    #[test]
    fn hangul_paste_in_a_table_cell() {
        for kind in KINDS {
            let mut host = Host::start();
            let (id, mut window) = filled(&mut host, kind, &["가나"], Some(crate::app::story_range_hangul_tests::table_block()));
            let cell = {
                let document = crate::app::story_range_tests::flow(&mut host, &id);
                document.sections[0].blocks.iter().find_map(|block| match block {
                    FlowBlock::Table(table) => Some(designllm_flow::tree::block_id(&table.rows[0][0].blocks[0]).to_owned()),
                    _ => None,
                })
                .expect("a table")
            };
            crate::app::story_enter_tests::edit(&mut window, &mut host, &cell, 1);
            press(&mut window, &mut host, vec![Event::Paste("가".into())]);
            let cells: Vec<String> = crate::app::story_range_hangul_tests::first_cell(&mut host, &id).into_iter().map(|(text, _)| text).collect();
            assert_eq!(cells, ["칸가"], "{kind}");
            assert_eq!(texts(&mut host, &id)[0], "가나", "{kind}: the body paragraph is unchanged");
        }
    }

    /// Bold text copied by 복사하기 keeps its bold when 붙이기 puts it in another paragraph (원본 서식 유지).
    #[test]
    fn hangul_copied_bold_text_keeps_its_bold() {
        for kind in KINDS {
            let mut host = Host::start();
            let (id, mut window) = filled(&mut host, kind, &["첫째 문단", "둘째 문단"], None);
            let first = paragraph_id(&mut host, &id, "첫째 문단");
            let second = paragraph_id(&mut host, &id, "둘째 문단");
            run(&mut window, &mut host, &id, "text.style_range", json!({ "paragraph_id": first, "start": 0, "end": 2, "bold": true }));
            select(&mut window, &mut host, &first, 0, 2);
            assert_eq!(command(&mut window, &mut host, "doc.copy", json!({})), None, "{kind}: copy");
            run(&mut window, &mut host, &id, "doc.paste", json!({ "paragraph_id": second, "start": 0, "end": 0 }));
            assert_eq!(texts(&mut host, &id), ["첫째 문단", "첫째둘째 문단"], "{kind}");
            let document = crate::app::story_range_tests::flow(&mut host, &id);
            let pasted = document.sections[0].blocks.iter().find_map(|block| match block {
                FlowBlock::Paragraph(p) if crate::app::doc_tree::paragraph_text(p) == "첫째둘째 문단" => Some(p.clone()),
                _ => None,
            });
            let pasted = pasted.unwrap_or_else(|| panic!("{kind}: the pasted paragraph"));
            assert!(pasted.runs.iter().any(|run| run.text == "첫째" && run.style.bold), "{kind}: the pasted 첫째 is bold");
        }
    }

    /// The middle of the drawn text `hint`: the placeholder of an empty text field.
    fn hint_position(window: &Window, hint: &str) -> egui::Pos2 {
        fn find(shape: &egui::epaint::Shape, hint: &str) -> Option<egui::Pos2> {
            match shape {
                egui::epaint::Shape::Text(text) if text.galley.text() == hint => Some(text.pos + text.galley.size() * 0.5),
                egui::epaint::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, hint)),
                _ => None,
            }
        }
        window.shapes.iter().find_map(|clipped| find(&clipped.shape, hint)).unwrap_or_else(|| panic!("no field {hint:?} is drawn"))
    }

    /// 찾아 바꾸기 by the Home tab's button, with the pointer on the fields and by Ctrl+H: the caret starts in the field of the text
    /// to find, the word is replaced in one change, and the saved file opens with the replacement.
    #[test]
    fn hangul_replace_by_button_pointer_and_keys_saves_and_reopens() {
        let dir = scratch("replace");
        for kind in KINDS {
            for route in ["button", "pointer", "ctrl_h"] {
                let mut host = Host::start();
                let (id, mut window) = filled(&mut host, kind, &["가나 beta"], None);
                if route == "ctrl_h" {
                    shortcut(&mut window, &mut host, Key::H);
                } else {
                    let replace = control(&mut window, &mut host, "찾아 바꾸기");
                    window.click(&mut host, 1.0, replace.rect.center(), false);
                    // The popover is drawn, and takes the focus, in the frame after the click.
                    press(&mut window, &mut host, Vec::new());
                }
                press(&mut window, &mut host, vec![Event::Text("beta".into())]);
                assert!(window.app.inline_text_edit.is_none(), "{kind} {route}: the text went to the popover, not to the document");
                if route == "pointer" {
                    let field = hint_position(&window, "바꿀 내용");
                    window.click(&mut host, 1.0, field, false);
                } else {
                    shortcut(&mut window, &mut host, Key::H);
                }
                press(&mut window, &mut host, vec![Event::Text("XY".into())]);
                let revision = host.artifact(&id).revision;
                let replace_all = control(&mut window, &mut host, "모두 바꾸기");
                assert!(replace_all.enabled, "{kind} {route}: both fields filled enable 모두 바꾸기 ({:?})", window.message());
                window.click(&mut host, 1.0, replace_all.rect.center(), false);
                window.settle(&mut host);
                assert_eq!(texts(&mut host, &id), ["가나 XY"], "{kind} {route} ({:?})", window.message());
                assert_eq!(host.artifact(&id).revision, revision + 1, "{kind} {route}: one change");
                let folder = dir.join(route);
                std::fs::create_dir_all(&folder).expect("a folder for each route");
                assert_eq!(reopened_texts(&mut host, &id, kind, &folder), ["가나 XY"], "{kind} {route}: saved");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 찾기 by the Home tab's button and by Ctrl+F opens the search of the left panel; the next match is selected in the text,
    /// and after the last one comes the first.
    #[test]
    fn hangul_find_by_button_and_by_ctrl_f_selects_each_match() {
        for kind in KINDS {
            for route in ["button", "ctrl_f"] {
                let mut host = Host::start();
                let (_, mut window) = filled(&mut host, kind, &["가나 beta", "beta 다라"], None);
                if route == "ctrl_f" {
                    shortcut(&mut window, &mut host, Key::F);
                } else {
                    let find = control(&mut window, &mut host, "찾기");
                    window.click(&mut host, 1.0, find.rect.center(), false);
                    press(&mut window, &mut host, Vec::new());
                }
                press(&mut window, &mut host, vec![Event::Text("beta".into())]);
                assert_eq!(window.app.layer_find_query, "beta", "{kind} {route}: the text goes to the search field");
                let mut found = Vec::new();
                for _ in 0..3 {
                    window.step(&mut host, "layer.find.next", json!({})).expect("the next match");
                    press(&mut window, &mut host, Vec::new());
                    let range = window.app.context.as_ref().and_then(|c| c.selection.text_range.clone()).expect("a match is selected");
                    found.push((range.start, range.end));
                }
                assert_eq!(found, [(3, 7), (0, 4), (3, 7)], "{kind} {route}");
            }
        }
    }

    /// Every label the Hangul Home tab draws is in English in the English window: no Korean text on the ribbon (record 480).
    #[test]
    fn the_hangul_home_tab_shows_no_korean_in_english() {
        for kind in KINDS {
            let mut host = Host::start();
            let (id, mut window) = filled(&mut host, kind, &["본문 문단"], None);
            window.app.set_language(crate::i18n::Language::English);
            window.step(&mut host, "nav.ribbon_tab", json!({ "tab": "home" })).expect("the tab opens");
            window.settled_draw(&mut host, 1.0);
            let board_top = window.app.board_rect.map_or(f32::MAX, |rect| rect.top());
            // The font combo shows the document's own font name (data, not a label).
            let font = {
                let document = crate::app::story_range_tests::flow(&mut host, &id);
                docx_state(&document, None).shown.font_family.clone()
            };
            let mut found: Vec<String> = crate::app::ribbon::docx_tabs::tests::ribbon_texts(&window, board_top)
                .into_iter()
                .filter(|text| text != &font && text.chars().any(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c)))
                .collect();
            window.app.set_language(crate::i18n::Language::Korean);
            found.sort();
            found.dedup();
            assert!(found.is_empty(), "{kind}: Korean on the English Hangul Home ribbon:\n{}", found.join("\n"));
        }
    }
}
