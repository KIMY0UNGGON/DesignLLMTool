//! The 데이터 tab of a workbook: the validation dialog and its circles, the data tools (remove duplicates, sort, text to
//! columns) and the outline groups with subtotals. Each control opens a dialog or sends one `workbook.dv_*` command.

use super::*;
use super::widgets::{small_button, RibbonGroup};
use serde_json::json;

impl DesktopApp {
    pub(super) fn ribbon_data(&mut self, ui: &mut Ui, _available: f32) {
        let ready = self.ribbon_ready() && self.x5g_cells_ready();
        let circles = self.active.as_ref().and_then(|a| self.workbook_grids.get(&a.id)).is_some_and(|g| g.show_invalid);
        RibbonGroup { label: &crate::i18n::tr("데이터 도구") }.show(ui, |ui| {
            ui.add_enabled_ui(ready, |ui| {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        if small_button(ui, "ins-data", crate::i18n::tr("데이터 유효성 검사…").as_ref(), false).clicked() {
                            self.invoke_ui("workbook.dv_open", json!({}));
                        }
                        if small_button(ui, "delete", crate::i18n::tr("유효성 지우기").as_ref(), false).clicked() {
                            self.invoke_ui("workbook.dv_clear", json!({}));
                        }
                    });
                    ui.vertical(|ui| {
                        if super::widgets::button(ui, "state-warn", crate::i18n::tr("잘못된 데이터 표시").as_ref(), Some(circles), false).clicked() {
                            self.invoke_ui("workbook.dv_circles", json!({}));
                        }
                        if small_button(ui, "duplicate", crate::i18n::tr("중복된 항목 제거…").as_ref(), false).clicked() {
                            self.invoke_ui("workbook.data_dialog_open", json!({"dialog": "dedupe"}));
                        }
                    });
                    ui.vertical(|ui| {
                        if small_button(ui, "view-list", crate::i18n::tr("정렬…").as_ref(), false).clicked() {
                            self.invoke_ui("workbook.data_dialog_open", json!({"dialog": "sort"}));
                        }
                        if small_button(ui, "data-sheet", crate::i18n::tr("텍스트 나누기…").as_ref(), false).clicked() {
                            self.invoke_ui("workbook.data_dialog_open", json!({"dialog": "text_to_columns"}));
                        }
                    });
                });
            });
        });
        RibbonGroup { label: &crate::i18n::tr("윤곽") }.show(ui, |ui| {
            ui.add_enabled_ui(ready, |ui| {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        if small_button(ui, "group", crate::i18n::tr("그룹…").as_ref(), false).clicked() {
                            self.invoke_ui("workbook.data_dialog_open", json!({"dialog": "outline_group"}));
                        }
                        if small_button(ui, "ungroup", crate::i18n::tr("그룹 해제…").as_ref(), false).clicked() {
                            self.invoke_ui("workbook.data_dialog_open", json!({"dialog": "outline_ungroup"}));
                        }
                    });
                    ui.vertical(|ui| {
                        if small_button(ui, "col-number", crate::i18n::tr("부분합…").as_ref(), false).clicked() {
                            self.invoke_ui("workbook.data_dialog_open", json!({"dialog": "subtotal"}));
                        }
                    });
                });
            });
        });
    }
}
