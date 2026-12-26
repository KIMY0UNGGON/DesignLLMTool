//! 피벗 분석 and 피벗 디자인 (X11): the contextual tabs that show while the active cell is in a pivot table. 피벗 분석 has the table
//! name, 필드 목록, 새로 고침, 원본 변경 and 삭제. 피벗 디자인 has the report layout, the grand totals and the gallery of the built-in
//! pivot styles. Each control sends the command that the MCP path runs too.

use super::*;
use crate::theme;
use crate::widgets::parse_color;
use designllm_contracts::{pivot_style_names, WorkbookPivotSpec, WorkbookPivotStyleLook, WorkbookPivotTable, DEFAULT_PIVOT_STYLE};
use designllm_workbook_ui::pivot::{label_of, pivot_table_at, LAYOUTS};
use eframe::egui::{self, Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use serde_json::json;

/// Size of a style thumbnail in points.
const THUMB: (f32, f32) = (56.0, 40.0);

/// The family of each four-row block of the gallery, in the order of `pivot_style_names`.
const FAMILIES: [&str; 3] = ["밝게", "보통", "어둡게"];

impl DesktopApp {
    /// Whether the active cell is in a pivot table. The ribbon shows 피벗 분석 and 피벗 디자인 only then.
    pub(super) fn in_pivot_table(&self) -> bool {
        self.x5g_sheet().is_ok_and(|sheet| pivot_table_at(&sheet.data.pivot_tables, sheet.active).is_some())
    }

    /// The pivot table under the active cell, copied out of the sheet.
    fn active_pivot_table(&self) -> Option<WorkbookPivotTable> {
        self.x5g_sheet().ok().and_then(|sheet| pivot_table_at(&sheet.data.pivot_tables, sheet.active).cloned())
    }

    /// Sends the whole spec of `table` as one `workbook.pivot_set_spec`.
    fn send_pivot_spec(&mut self, table: &WorkbookPivotTable, spec: WorkbookPivotSpec) {
        self.invoke_ui("workbook.pivot_set_spec", json!({ "name": table.name, "spec": spec }));
    }

    /// 피벗 분석 for the table under the active cell.
    pub(super) fn ribbon_pivot_analyze(&mut self, ui: &mut Ui, p: &theme::Palette) {
        let Some(table) = self.active_pivot_table() else { return };
        ribbon_group(ui, p, "피벗 테이블", false, |ui| {
            ui.vertical(|ui| {
                ui.label(egui::RichText::new(table.name.as_str()).strong());
                if ui.button(crate::i18n::tr("필드 목록").as_ref()).clicked() {
                    self.invoke_ui("workbook.pivot_fields", json!({}));
                }
            });
        });
        ribbon_group(ui, p, "데이터", false, |ui| {
            ui.vertical(|ui| {
                if ui.button(crate::i18n::tr("새로 고침").as_ref()).clicked() {
                    self.invoke_ui("workbook.pivot_refresh", json!({ "name": table.name }));
                }
                if ui.button(crate::i18n::tr("원본 변경").as_ref()).clicked() {
                    let _ = self.open_pivot_source_dialog(&table);
                }
            });
        });
        ribbon_group(ui, p, "작업", false, |ui| {
            if ui.button(crate::i18n::tr("삭제").as_ref()).clicked() {
                self.invoke_ui("workbook.pivot_delete", json!({ "name": table.name }));
            }
        });
    }

    /// 피벗 디자인 for the table under the active cell.
    pub(super) fn ribbon_pivot_design(&mut self, ui: &mut Ui, p: &theme::Palette, available: f32) {
        let Some(table) = self.active_pivot_table() else { return };
        ribbon_group(ui, p, "레이아웃", false, |ui| {
            ui.vertical(|ui| {
                let mut layout = table.spec.layout;
                egui::ComboBox::from_id_salt("pivot-design-layout").selected_text(crate::i18n::tr(label_of(&LAYOUTS, layout)).as_ref()).width(170.0).show_ui(ui, |ui| {
                    for (option, label) in LAYOUTS {
                        ui.selectable_value(&mut layout, option, crate::i18n::tr(label).as_ref());
                    }
                });
                if layout != table.spec.layout {
                    let mut spec = table.spec.clone();
                    spec.layout = layout;
                    self.send_pivot_spec(&table, spec);
                }
                let mut row_totals = table.spec.row_grand_totals;
                if ui.checkbox(&mut row_totals, crate::i18n::tr("행 총합계").as_ref()).changed() {
                    let mut spec = table.spec.clone();
                    spec.row_grand_totals = row_totals;
                    self.send_pivot_spec(&table, spec);
                }
                let mut column_totals = table.spec.column_grand_totals;
                if ui.checkbox(&mut column_totals, crate::i18n::tr("열 총합계").as_ref()).changed() {
                    let mut spec = table.spec.clone();
                    spec.column_grand_totals = column_totals;
                    self.send_pivot_spec(&table, spec);
                }
            });
        });
        ribbon_group(ui, p, "피벗 스타일", false, |ui| {
            egui::ScrollArea::vertical().id_salt("pivot-design-gallery").max_height(THUMB.1 * 2.0 + 14.0).max_width(available * 0.6).show(ui, |ui| {
                let current = table.spec.style.as_deref().unwrap_or(DEFAULT_PIVOT_STYLE);
                let names = pivot_style_names();
                // Seven styles per row: no accent, then Accent 1 to 6. Four rows make one family.
                for (index, row) in names.chunks(7).enumerate() {
                    if index % 4 == 0 {
                        ui.label(egui::RichText::new(crate::i18n::tr(FAMILIES[index / 4]).as_ref()).small().color(p.ink_3));
                    }
                    ui.horizontal(|ui| {
                        for name in row {
                            let Some(look) = WorkbookPivotStyleLook::of(name) else { continue };
                            let (rect, response) = ui.allocate_exact_size(vec2(THUMB.0, THUMB.1), Sense::click());
                            paint_thumbnail(ui.painter(), rect, &look);
                            let on = name.as_str() == current;
                            crate::widgets::control_info(&response, name, egui::accesskit::Role::RadioButton, Some(on));
                            if on || response.hovered() {
                                let width = if on { 2.0 } else { 1.0 };
                                ui.painter().rect_stroke(rect, CornerRadius::ZERO, Stroke::new(width, ui.visuals().selection.stroke.color), StrokeKind::Outside);
                            }
                            if response.on_hover_text(name.as_str()).clicked() {
                                let mut spec = table.spec.clone();
                                spec.style = Some(name.clone());
                                self.send_pivot_spec(&table, spec);
                            }
                        }
                    });
                }
            });
        });
    }
}

/// Paints a thumbnail of a built-in pivot style on a white ground: the header row in the header fill with its text bar, two body
/// rows, and the total row in the total fill. Text is one short bar per row.
fn paint_thumbnail(painter: &egui::Painter, rect: Rect, look: &WorkbookPivotStyleLook) {
    painter.rect_filled(rect, CornerRadius::ZERO, Color32::WHITE);
    let row_height = rect.height() / 4.0;
    let row = |index: usize| Rect::from_min_size(pos2(rect.left(), rect.top() + row_height * index as f32), vec2(rect.width(), row_height));
    if let Some(fill) = look.header_fill().as_deref().and_then(parse_color) {
        painter.rect_filled(row(0), CornerRadius::ZERO, fill);
    }
    if let Some(fill) = parse_color(&look.total_fill()) {
        painter.rect_filled(row(3), CornerRadius::ZERO, fill);
    }
    let header_text = parse_color(&look.header_text()).unwrap_or(Color32::BLACK);
    for index in 0..4 {
        let text = if index == 0 { header_text } else { Color32::from_gray(64) };
        let bar = Rect::from_min_size(pos2(rect.left() + rect.width() * 0.14, row(index).center().y - 1.0), vec2(rect.width() * 0.6, 2.0));
        painter.rect_filled(bar, CornerRadius::ZERO, text);
    }
    painter.rect_stroke(rect, CornerRadius::ZERO, Stroke::new(1.0, Color32::from_gray(200)), StrokeKind::Inside);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_gallery_style_has_a_thumbnail_look() {
        assert_eq!(pivot_style_names().len(), 84);
        assert!(pivot_style_names().iter().all(|name| WorkbookPivotStyleLook::of(name).is_some()));
        assert!(WorkbookPivotStyleLook::of(DEFAULT_PIVOT_STYLE).is_some());
    }
}
