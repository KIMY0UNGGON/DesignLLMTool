//! 표 레이아웃, Word's contextual tab for a table in a DOCX (record 487, the GUI part): 행 및 열, 병합, 셀 크기, 맞춤, and 테두리 of 표 디자인. The tab shows while the
//! caret or the selection is in a table (`ribbon.rs`). Each button sends its 표 레이아웃 command to the table the caret or the
//! selection is in (`app/docx_table.rs`); the engine's refusal comes back as the notice.

use super::docx::group;
use super::docx::{hex, PALETTE};
use super::docx_tabs::word_label;
use super::widgets::{colour_split_button_with, large_button, small_button};
use super::*;
use egui::Color32;
use serde_json::json;

/// The borders of the selected cells: the menu text and the `doc.table.cell_borders` value, in the order of Word's 테두리 menu.
const CELL_BORDERS: [(&str, &str); 7] = [
    ("아래쪽 테두리", "bottom"), ("위쪽 테두리", "top"), ("왼쪽 테두리", "left"), ("오른쪽 테두리", "right"), ("테두리 없음", "none"),
    ("모든 테두리", "all"), ("바깥쪽 테두리", "outside"),
];

impl DesktopApp {
    /// 행 및 열: 삭제 (행, 열, 표), 위에 삽입, 아래에 삽입, 왼쪽에 삽입, 오른쪽에 삽입.
    pub(super) fn docx_table_layout(&mut self, ui: &mut Ui, _p: &theme::Palette, available: f32) {
        let Some(covered) = self.word_table_cells() else { return };
        let live = self.ribbon_ready();
        let collapsed = collapsed_groups(available, &[420.0, 200.0, 90.0, 120.0, 120.0], 90.0);
        group(ui, "행 및 열", collapsed[0], |ui| {
            ui.add_enabled_ui(live, |ui| {
                ui.horizontal(|ui| {
                    let delete = large_button(ui, "delete", "삭제", false);
                    egui::Popup::menu(&delete).show(|ui| {
                        for (label, id) in [("행 삭제", "doc.table.delete_rows"), ("열 삭제", "doc.table.delete_columns"), ("표 삭제", "doc.table.delete_table")] {
                            if ui.button(crate::i18n::tr(label)).clicked() {
                                self.invoke_ui(id, json!({}));
                                ui.close();
                            }
                        }
                    });
                    for (id, icon, label) in [
                        ("doc.table.insert_rows_above", "add-row", "위에 삽입"),
                        ("doc.table.insert_rows_below", "add-row", "아래에 삽입"),
                        ("doc.table.insert_columns_left", "add-column", "왼쪽에 삽입"),
                        ("doc.table.insert_columns_right", "add-column", "오른쪽에 삽입"),
                    ] {
                        if large_button(ui, icon, label, false).clicked() {
                            self.invoke_ui(id, json!({}));
                        }
                    }
                });
            });
        });
        group(ui, "병합", collapsed[1], |ui| {
            ui.add_enabled_ui(live, |ui| {
                ui.horizontal(|ui| {
                    if ui.add_enabled_ui(covered.cells.len() > 1, |ui| large_button(ui, "grid-span", "셀 병합", false)).inner.clicked() {
                        self.invoke_ui("doc.table.merge_cells", json!({}));
                    }
                    let split = ui.add_enabled_ui(covered.cells.len() == 1, |ui| large_button(ui, "layout-grid", "셀 분할", false)).inner;
                    // Word's defaults: 2 columns, 1 row. The counts stay while the window is open.
                    let id = egui::Id::new("docx_table_split_counts");
                    let mut counts = ui.ctx().data(|data| data.get_temp::<(u32, u32)>(id)).unwrap_or((2, 1));
                    egui::Popup::menu(&split).show(|ui| {
                        let (mut columns, mut rows) = (f64::from(counts.0), f64::from(counts.1));
                        ui.horizontal(|ui| {
                            ui.label(crate::i18n::tr("열 수"));
                            ui.add(egui::DragValue::new(&mut columns).range(1.0..=63.0).speed(0.5));
                        });
                        ui.horizontal(|ui| {
                            ui.label(crate::i18n::tr("행 수"));
                            ui.add(egui::DragValue::new(&mut rows).range(1.0..=63.0).speed(0.5));
                        });
                        counts = (columns as u32, rows as u32);
                        if ui.add_enabled(counts != (1, 1), egui::Button::new(crate::i18n::tr("확인"))).clicked() {
                            self.invoke_ui("doc.table.split_cell", json!({ "rows": counts.1, "columns": counts.0 }));
                            ui.close();
                        }
                    });
                    ui.ctx().data_mut(|data| data.insert_temp(id, counts));
                });
            });
        });
        group(ui, "셀 크기", collapsed[2], |ui| {
            ui.add_enabled_ui(live && covered.rows() == 1, |ui| self.row_height_button(ui, "행 높이"));
        });
        group(ui, "맞춤", collapsed[3], |ui| {
            ui.add_enabled_ui(live, |ui| self.cell_align_buttons(ui));
        });
        group(ui, word_label("테두리", "Borders"), collapsed[4], |ui| {
            ui.add_enabled_ui(live, |ui| self.cell_frame_buttons(ui, "음영", word_label("테두리", "Borders")));
        });
    }

    /// The height of the caret's row, in a menu under `label`.
    pub(super) fn row_height_button(&mut self, ui: &mut Ui, label: &str) {
        let button = large_button(ui, "line-spacing", label, false);
        let id = button.id.with((self.active.as_ref().map(|a| (&a.id, a.revision)), self.selection_generation));
        if button.clicked() { ui.data_mut(|d| d.remove::<String>(id)); }
        egui::Popup::menu(&button).show(|ui| {
            let mut draft = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_default();
            let field = ui.add(egui::TextEdit::singleline(&mut draft).hint_text("— pt").desired_width(85.0));
            if button.clicked() { field.request_focus(); }
            let height = draft.trim().parse::<f64>().ok().filter(|v| (1.0..=1584.0).contains(v));
            let confirm = ui.add_enabled(height.is_some(), egui::Button::new(crate::i18n::tr("확인")));
            crate::ui_record::note(ui, "확인", &confirm);
            if confirm.clicked() {
                self.invoke_ui("doc.table.row_height", json!({ "height": height }));
                ui.close();
            }
            ui.data_mut(|d| d.insert_temp(id, draft));
        });
    }

    /// The vertical alignment of the selected cells.
    pub(super) fn cell_align_buttons(&mut self, ui: &mut Ui) {
        ui.vertical(|ui| {
            for (icon, label, align) in
                [("text-valign-top", "위쪽 맞춤", "top"), ("text-valign-middle", "중간 맞춤", "middle"), ("text-valign-bottom", "아래쪽 맞춤", "bottom")]
            {
                if small_button(ui, icon, label, false).clicked() {
                    self.invoke_ui("doc.table.align_cells", json!({ "align": align }));
                }
            }
        });
    }

    /// The colour and the lines of the selected cells: `shading` applies the last colour or one of its menu, `borders` is a menu.
    pub(super) fn cell_frame_buttons(&mut self, ui: &mut Ui, shading: &str, borders: &str) {
        ui.vertical(|ui| {
            let last_id = egui::Id::new("table-cell-shading-colour");
            let last = ui.ctx().data(|data| data.get_temp::<Option<Color32>>(last_id)).unwrap_or(None);
            if let Some(chosen) = colour_split_button_with(ui, "fill-solid", shading, false, last, PALETTE, true) {
                ui.ctx().data_mut(|data| data.insert_temp(last_id, chosen));
                self.invoke_ui("doc.table.cell_shading", json!({ "color": chosen.map_or_else(|| "none".to_owned(), hex) }));
            }
            let button = small_button(ui, "border-solid", borders, false);
            egui::Popup::menu(&button).show(|ui| {
                for (label, value) in CELL_BORDERS {
                    let entry = ui.button(crate::i18n::tr(label));
                    crate::ui_record::note(ui, label, &entry);
                    if entry.clicked() {
                        self.invoke_ui("doc.table.cell_borders", json!({ "borders": value }));
                        ui.close();
                    }
                }
            });
        });
    }
}
