//! Hangul Insert, Page and Table Layout groups shared by HWP and HWPX.

use super::docx::group;
use super::docx_tabs::{mm, open_dialog, same, word_label, DocxDialog, PAPER};
use super::widgets::{large_button, small_button};
use super::*;
use crate::app::properties::feature_editable;
use designllm_contracts::{ArtifactBody, Feature, StoryKind};
use serde_json::json;

/// Every command id the 입력, 쪽 and 표 레이아웃 tabs draw for a Hangul document.
#[cfg(test)]
pub(super) const HANGUL_TAB_COMMANDS: &[&str] = &[
    "add.paragraph", "add.table", "add.image", "doc.page_break", "doc.section_break", "doc.page_setup", "doc.table.insert_rows_above",
    "doc.table.insert_rows_below", "doc.table.insert_columns_left", "doc.table.insert_columns_right", "doc.table.delete_rows",
    "doc.table.delete_columns", "doc.table.delete_table", "doc.table.merge_cells", "doc.table.unmerge_cell", "doc.table.split_cell",
    "doc.table.row_height", "doc.table.align_cells", "doc.picture_size", "text.replace",
];

/// The command ids those tabs draw for both Hangul formats.
#[cfg(test)]
pub(super) const AUTHOR_COMMANDS: &[&str] = &[
    "doc.footnote", "doc.endnote", "doc.hyperlink", "doc.bookmark", "doc.shape", "doc.text_box", "doc.header_footer",
    "doc.table.cell_borders", "doc.table.cell_shading",
];

/// The shapes both Hangul engines write: Hangul's names and the `doc.shape` shapes.
const HWPX_SHAPES: [(&str, &str); 4] = [("직사각형", "rectangle"), ("타원", "ellipse"), ("직선", "line"), ("화살표", "arrow")];

const SYMBOLS: [&str; 30] = [
    "※", "○", "●", "□", "■", "△", "▲", "◇", "◆", "☆", "★", "①", "②", "③", "④",
    "⑤", "「", "」", "『", "』", "·", "…", "—", "±", "×", "÷", "℃", "㎡", "㈜", "☎",
];

impl DesktopApp {
    /// Both 쪽 나누기 and 구역 나누기 require a body paragraph.
    pub(super) fn hangul_break_on(&self) -> bool {
        self.word_live("doc.page_break")
            && self.feature_edit_supported(Feature::ParagraphFormat)
            && self.hangul_break_target(&json!({})).is_some()
    }

    /// The rest of 입력 in a Hangul document: 개체 (도형, 글상자) and 참조 (각주, 미주, 하이퍼링크, 책갈피) at the caret.
    pub(super) fn hangul_insert(&mut self, ui: &mut Ui, available: f32) {
        let range = self.insertion_range();
        let at_caret = range.is_some() && self.feature_write_supported(Feature::Text);
        let on = |app: &Self, id: &str| at_caret && app.word_live(id);
        let collapsed = collapsed_groups(available, &[500.0, 90.0, 180.0, 350.0], 90.0);
        // Keep the shortcut target visible even when the other groups collapse.
        group(ui, "기호", false, |ui| {
            // text.replace accepts one paragraph. Never replace just the end of a multi-paragraph selection.
            let single = self.context.as_ref().is_some_and(|c| c.selection.node_ids.len() <= 1);
            ui.add_enabled_ui(single && on(self, "text.replace"), |ui| {
                let focus = self.ribbon_focus == Some(RibbonFocus::Symbols) && ui.is_enabled();
                if focus { self.ribbon_focus = None; }
                super::docx_tabs::symbol_menu(ui, &SYMBOLS, focus, |symbol| {
                    if let Some(range) = self.story_first_range().as_ref().or(range.as_ref()) {
                        self.invoke_ui("text.replace", json!({
                            "paragraph_id": range.paragraph_id, "start": range.start, "end": range.end, "text": symbol,
                        }));
                    }
                });
            });
        });
        group(ui, word_label("개체", "Objects"), collapsed[2], |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(on(self, "doc.shape"), |ui| {
                    let button = large_button(ui, "shape-diamond", "도형", false);
                    egui::Popup::menu(&button).show(|ui| {
                        for (label, shape) in HWPX_SHAPES {
                            let pick = ui.button(crate::i18n::tr(label));
                            crate::ui_record::note(ui, label, &pick);
                            if pick.clicked() {
                                self.invoke_ui("doc.shape", json!({ "shape": shape }));
                                ui.close();
                            }
                        }
                    });
                });
                ui.add_enabled_ui(on(self, "doc.text_box"), |ui| {
                    if large_button(ui, "tool-text", "글상자", false).clicked() {
                        open_dialog(ui.ctx(), DocxDialog::TextBox { text: String::new(), wrap: "inline" });
                    }
                });
            });
        });
        group(ui, "참조", collapsed[3], |ui| {
            ui.horizontal(|ui| {
                let text = String::new;
                for (id, icon, label, dialog) in [
                    ("doc.footnote", "align-bottom", word_label("각주", "Footnote"), DocxDialog::Footnote { text: text() }),
                    ("doc.endnote", "align-bottom", word_label("미주", "Endnote"), DocxDialog::Endnote { text: text() }),
                    ("doc.hyperlink", "link", "하이퍼링크", DocxDialog::Hyperlink { url: text(), tooltip: text() }),
                    ("doc.bookmark", "evidence", "책갈피", DocxDialog::Bookmark { name: text() }),
                ] {
                    ui.add_enabled_ui(on(self, id), |ui| {
                        if large_button(ui, icon, label, false).clicked() {
                            open_dialog(ui.ctx(), dialog);
                        }
                    });
                }
            });
        });
    }

    /// 쪽: 쪽 설정 (쪽 여백, 세로, 가로, 용지 크기) for the caret's section, and 쪽 나누기. In a Hangul document 단 and 머리말/꼬리말 too.
    pub(super) fn hangul_page(&mut self, ui: &mut Ui, available: f32) {
        let setup_on = self.word_live("doc.page_setup") && self.feature_edit_supported(Feature::PageSetup);
        let break_on = self.hangul_break_on();
        let (_, section) = self.word_state();
        // Without a caret `doc.page_setup` changes the first section.
        let setup = section.map(|(_, setup)| setup).or_else(|| match self.artifact.as_ref().map(|artifact| &artifact.body) {
            Some(ArtifactBody::Flow(flow)) => flow.sections.first().map(|section| section.setup.clone()),
            _ => None,
        });
        let setup = setup.unwrap_or_default();
        let (width, height) = (mm(setup.size.width), mm(setup.size.height));
        let landscape = width > height;
        let collapsed = collapsed_groups(available, &[380.0, 190.0, 180.0], 90.0);
        group(ui, "쪽 설정", collapsed[0], |ui| {
            ui.add_enabled_ui(setup_on, |ui| {
                ui.horizontal(|ui| {
                    // The margins include the header, footer and gutter areas; the engines refuse a margin smaller than its area.
                    if large_button(ui, "padding-sides", "쪽 여백", false).clicked() {
                        let (top, bottom) = (mm(setup.margin_top), mm(setup.margin_bottom));
                        let (left, right) = (mm(setup.margin_left), mm(setup.margin_right));
                        open_dialog(ui.ctx(), DocxDialog::Margins { top, bottom, left, right });
                    }
                    for (icon, label, value, on) in [
                        ("orient-portrait", word_label("세로", "Portrait"), "portrait", !landscape),
                        ("orient-landscape", word_label("가로", "Landscape"), "landscape", landscape),
                    ] {
                        if super::widgets::button(ui, icon, label, Some(on), true).clicked() && !on {
                            self.invoke_ui("doc.page_setup", json!({ "orientation": value }));
                        }
                    }
                    let paper = large_button(ui, "preset-paper", "용지 크기", false);
                    egui::Popup::menu(&paper).show(|ui| {
                        for (name, w, h) in PAPER {
                            let on = same(width.min(height), w) && same(width.max(height), h);
                            let entry = ui.selectable_label(on, format!("{name}   {w} × {h} mm"));
                            crate::ui_record::note(ui, name, &entry);
                            if entry.clicked() {
                                let (w, h) = if landscape { (h, w) } else { (w, h) };
                                self.invoke_ui("doc.page_setup", json!({ "width": w, "height": h }));
                                ui.close();
                            }
                        }
                        ui.separator();
                        if ui.button(crate::i18n::tr("기타 용지 크기…")).clicked() {
                            open_dialog(ui.ctx(), DocxDialog::PaperSize { width, height });
                            ui.close();
                        }
                    });
                    {
                        let columns = large_button(ui, "layer-col", "단", false);
                        egui::Popup::menu(&columns).show(|ui| {
                            for (label, count) in [("하나", 1), ("둘", 2), ("셋", 3)] {
                                let entry = ui.selectable_label(setup.columns.count.max(1) == count, crate::i18n::tr(label));
                                crate::ui_record::note(ui, label, &entry);
                                if entry.clicked() {
                                    self.invoke_ui("doc.page_setup", json!({ "columns": count }));
                                    ui.close();
                                }
                            }
                        });
                    }
                });
            });
        });
        group(ui, word_label("나누기", "Breaks"), collapsed[1], |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(break_on, |ui| {
                    if large_button(ui, "ins-paragraph", "쪽 나누기", false).clicked() {
                        self.invoke_ui("doc.page_break", json!({}));
                    }
                    if large_button(ui, "page-add", "구역 나누기", false).clicked() {
                        self.invoke_ui("doc.section_break", json!({}));
                    }
                });
            });
        });
        {
            let story_on = self.word_live("doc.header_footer");
            group(ui, "머리말/꼬리말", collapsed[2], |ui| {
                ui.add_enabled_ui(story_on, |ui| {
                    ui.horizontal(|ui| {
                        for (icon, label, footer) in [("align-top", "머리말", false), ("align-bottom", "꼬리말", true)] {
                            let button = large_button(ui, icon, label, false);
                            egui::Popup::menu(&button).show(|ui| {
                                for (label, kind) in [
                                    ("양 쪽", StoryKind::Default), ("홀수 쪽", StoryKind::Default),
                                    ("짝수 쪽", StoryKind::Even), ("첫 쪽만 다르게", StoryKind::First),
                                ] {
                                    let entry = ui.button(crate::i18n::tr(label));
                                    crate::ui_record::note(ui, label, &entry);
                                    if entry.clicked() {
                                        self.edit_story(ui.ctx(), footer, kind, false);
                                        ui.close();
                                    }
                                }
                                let entry = ui.button(crate::i18n::tr("쪽 번호 넣기"));
                                crate::ui_record::note(ui, "쪽 번호 넣기", &entry);
                                if entry.clicked() {
                                    self.edit_story(ui.ctx(), footer, StoryKind::Default, true);
                                    ui.close();
                                }
                                ui.separator();
                                let (key, hidden) = if footer { ("hide_first_footer", setup.hide_first_footer) } else { ("hide_first_header", setup.hide_first_header) };
                                let entry = ui.add_enabled(setup_on, egui::Button::selectable(hidden, crate::i18n::tr("첫 쪽 감추기")));
                                crate::widgets::toggle_state(&entry, hidden);
                                crate::ui_record::note(ui, "첫 쪽 감추기", &entry);
                                if entry.clicked() {
                                    self.invoke_ui("doc.page_setup", json!({ (key): !hidden }));
                                    ui.close();
                                }
                            });
                        }
                    });
                });
            });
        }
    }

    /// 표 레이아웃: 줄·칸 (추가, 지우기), 셀 (셀 합치기, 셀 나누기, 병합 해제), 셀 크기 (줄 높이) and 맞춤 on the table the caret or the selection is
    /// in, and in a Hangul document 테두리/배경 of its cells.
    pub(super) fn hangul_table(&mut self, ui: &mut Ui, available: f32) {
        let Some(covered) = self.word_table_cells() else { return };
        // The HWP engine reports its table edits as approximate (cell layout is redone by rhwp).
        let live = self.ribbon_ready() && feature_editable(self.feature_support(Feature::Tables));
        let size = match self.artifact.as_ref().map(|artifact| &artifact.body) {
            Some(ArtifactBody::Flow(flow)) => crate::app::docx_table::table_by_id(flow, &covered.table_id)
                .map(|table| (table.rows.len() as u32, table.column_widths.len() as u32)),
            _ => None,
        };
        let floating = self.floats().contains_key(&covered.table_id)
            && self.active.as_ref().is_none_or(|a| a.kind != ArtifactKind::Hwpx);
        // A table keeps at least one row and one column.
        let (rows, columns) = size.unwrap_or_default();
        let widths = [520.0, 260.0, 90.0, 120.0, 130.0];
        let collapsed = collapsed_groups(available, &widths, 90.0);
        group(ui, "줄·칸", collapsed[0], |ui| {
            ui.add_enabled_ui(live, |ui| {
                ui.horizontal(|ui| {
                    for (id, icon, label) in [
                        ("doc.table.insert_rows_above", "add-row", "위에 줄 추가"),
                        ("doc.table.insert_rows_below", "add-row", "아래에 줄 추가"),
                        ("doc.table.insert_columns_left", "add-column", "왼쪽에 칸 추가"),
                        ("doc.table.insert_columns_right", "add-column", "오른쪽에 칸 추가"),
                    ] {
                        if large_button(ui, icon, label, false).clicked() {
                            self.invoke_ui(id, json!({}));
                        }
                    }
                    ui.vertical(|ui| {
                        for (id, label, on) in [
                            ("doc.table.delete_rows", "줄 지우기", covered.rows() < rows),
                            ("doc.table.delete_columns", "칸 지우기", covered.columns() < columns),
                            ("doc.table.delete_table", "표 지우기", !floating),
                        ] {
                            ui.add_enabled_ui(on, |ui| {
                                if small_button(ui, "delete", label, false).clicked() {
                                    self.invoke_ui(id, json!({}));
                                }
                            });
                        }
                    });
                });
            });
        });
        group(ui, "셀", collapsed[1], |ui| {
            ui.horizontal(|ui| {
                for (id, icon, label, on) in [
                    ("doc.table.merge_cells", "grid-span", "셀 합치기", covered.cells.len() > 1),
                    ("doc.table.unmerge_cell", "layout-grid", "병합 해제", covered.merged_cell().is_some()),
                ] {
                    ui.add_enabled_ui(live && on, |ui| {
                        if large_button(ui, icon, label, false).clicked() {
                            self.invoke_ui(id, json!({}));
                        }
                    });
                }
                // A merged cell goes back to the cells it was made of instead.
                ui.add_enabled_ui(live && covered.cells.len() == 1 && covered.merged_cell().is_none(), |ui| {
                    if large_button(ui, "layout-grid", "셀 나누기", false).clicked() {
                        open_split_dialog(ui.ctx());
                    }
                });
            });
        });
        group(ui, "셀 크기", collapsed[2], |ui| {
            ui.add_enabled_ui(live && covered.rows() == 1, |ui| self.row_height_button(ui, word_label("줄 높이", "Row Height")));
        });
        group(ui, "맞춤", collapsed[3], |ui| {
            ui.add_enabled_ui(live, |ui| self.cell_align_buttons(ui));
        });
        {
            group(ui, "테두리/배경", collapsed[4], |ui| {
                ui.add_enabled_ui(live, |ui| self.cell_frame_buttons(ui, "셀 배경", "셀 테두리"));
            });
        }
    }
}

#[cfg(test)]
mod tests;
