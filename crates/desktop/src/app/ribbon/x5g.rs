//! X5-G workbook controls on the ribbon: 서식 복사 in 홈 > 클립보드, the 셀 스타일 and 표로 서식 지정 buttons in 홈 > 스타일,
//! 찾기 및 선택 in 홈 > 편집, and the 표시, 확대/축소 and 창 groups of 보기 for a workbook. Each control sends the command
//! that the MCP path runs too.

use super::*;
use crate::app::workbook::table_tools;
use crate::{theme, widgets as app_widgets};
use eframe::egui::{self, Ui};
use serde_json::json;

impl DesktopApp {
    /// 서식 복사 in the clipboard group. A double click keeps the painter armed until the button is pressed again.
    pub(super) fn x5g_painter_button(&mut self, ui: &mut Ui, ready: bool) {
        let armed = self.x5g_grid().is_ok_and(|grid| grid.x5g.painter.is_some());
        let response = ui.add_enabled_ui(ready, |ui| super::widgets::button(ui, "paste-style", "서식 복사", Some(armed), false)).inner;
        if response.double_clicked() {
            self.invoke_ui("workbook.format_painter", json!({"sticky": true}));
        } else if response.clicked() {
            self.invoke_ui("workbook.format_painter", json!({}));
        }
    }

    /// 셀 스타일 and 표로 서식 지정 in the 스타일 group. Each is an icon button with its menu.
    pub(super) fn x5g_style_buttons(&mut self, ui: &mut Ui, enabled: bool) {
        ui.add_enabled_ui(enabled, |ui| {
            let styles_button = widgets::icon_button(ui, "text-style", "셀 스타일", None);
            egui::Popup::menu(&styles_button).show(|ui| {
                for (label, styles) in self.cell_style_gallery() {
                    ui.label(egui::RichText::new(crate::i18n::tr(label).as_ref()).weak());
                    for style in styles {
                        let response = ui.button(style.name.as_str());
                        if response.clicked() {
                            self.invoke_ui("workbook.cell_style_apply", json!({"name": style.name}));
                        }
                        response.context_menu(|ui| {
                            if ui.button(crate::i18n::tr("수정…").as_ref()).clicked() {
                                self.invoke_ui("workbook.cell_style_dialog", json!({"name": style.name}));
                            }
                            if ui.button(crate::i18n::tr("셀 스타일 복제").as_ref()).clicked() {
                                self.invoke_ui("workbook.cell_style_duplicate", json!({"name": style.name}));
                            }
                            if ui.button(crate::i18n::tr("셀 스타일 삭제").as_ref()).clicked() {
                                self.invoke_ui("workbook.cell_style_delete", json!({"name": style.name}));
                            }
                        });
                    }
                }
                ui.separator();
                if ui.button(crate::i18n::tr("새 셀 스타일…").as_ref()).clicked() {
                    self.invoke_ui("workbook.cell_style_dialog", json!({}));
                }
            });
            let table_button = widgets::icon_button(ui, "grid-span", "표로 서식 지정", None);
            egui::Popup::menu(&table_button).show(|ui| {
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    for style in table_tools::table_style_names() {
                        if ui.button(style.as_str()).clicked() {
                            self.invoke_ui("workbook.table_style", json!({"style": style}));
                        }
                    }
                });
                ui.separator();
                let table = self.x5g_sheet().ok().and_then(|sheet| table_tools::table_at(sheet.data, sheet.active).cloned());
                ui.add_enabled_ui(table.is_some(), |ui| {
                    let Some(table) = table.as_ref() else { return };
                    for (command, label, mut value) in [
                        ("workbook.table_totals", "요약 행", table.totals_row),
                        ("workbook.table_banded_rows", "가로 띠 행", table.show_row_stripes),
                        ("workbook.table_banded_columns", "세로 띠 열", table.show_column_stripes),
                        ("workbook.table_first_column", "첫 열", table.show_first_column),
                        ("workbook.table_last_column", "마지막 열", table.show_last_column),
                    ] {
                        if ui.checkbox(&mut value, crate::i18n::tr(label).as_ref()).changed() {
                            self.invoke_ui(command, json!({"on": value}));
                        }
                    }
                });
            });
        });
    }

    /// 찾기 및 선택 in the 편집 group: 찾기, 바꾸기 and 이동.
    pub(super) fn x5g_find_menu(&mut self, ui: &mut Ui, enabled: bool) {
        ui.add_enabled_ui(enabled, |ui| {
            ui.menu_button(crate::i18n::tr("찾기 및 선택"), |ui| {
                for id in ["workbook.find", "workbook.replace", "workbook.goto"] {
                    let label = crate::commands::find(id).map_or(id, |spec| spec.label);
                    if ui.button(crate::i18n::tr(label).as_ref()).clicked() {
                        self.invoke_ui(id, json!({}));
                    }
                }
            });
        });
    }

    /// 보기 for a workbook: 표시 (the panels, then the gridline, heading and formula bar switches), 확대/축소 and 창 (나누기).
    pub(super) fn x5g_view_groups(&mut self, ui: &mut Ui, p: &theme::Palette, kind: ArtifactKind, available: f32) {
        let (grid_lines, headings, split, zoom) = match self.x5g_sheet() {
            Ok(sheet) => (sheet.data.show_grid_lines, sheet.data.show_headers, sheet.data.split_panes.is_some(), sheet.data.zoom_scale),
            Err(_) => (true, true, false, None),
        };
        let formula_bar = self.x5g_grid().map_or(true, |grid| !grid.x5g.formula_bar_hidden);
        let widths = [230.0, 190.0, 110.0];
        let collapsed = collapsed_groups(available, &widths, 90.0);
        ribbon_group(ui, p, "표시", collapsed[0], |ui| {
            self.ribbon_view_panels(ui, p, kind);
            for (id, on) in [("workbook.view_gridlines", grid_lines), ("workbook.view_headings", headings), ("workbook.view_formula_bar", formula_bar)] {
                let label = crate::commands::find(id).map_or(id, |spec| spec.label);
                if app_widgets::labeled_button_with(ui, p, None, crate::i18n::tr(label).as_ref(), false, on, false).clicked() {
                    self.invoke_ui(id, json!({}));
                }
            }
        });
        ribbon_group(ui, p, "확대/축소", collapsed[1], |ui| {
            self.ribbon_command(ui, p, "workbook.zoom_selection", "zoom-selection", true);
            if app_widgets::labeled_button_with(ui, p, None, "100%", false, zoom.unwrap_or(100) == 100, false).clicked() {
                self.invoke_ui("workbook.zoom_100", json!({}));
            }
        });
        ribbon_group(ui, p, "창", collapsed[2], |ui| {
            let label = crate::commands::find("workbook.split").map_or("나누기", |spec| spec.label);
            if app_widgets::labeled_button_with(ui, p, None, crate::i18n::tr(label).as_ref(), false, split, false).clicked() {
                self.invoke_ui("workbook.split", json!({}));
            }
        });
    }
}
