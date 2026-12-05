//! 표 디자인 (X5-G): the contextual tab that shows while the active cell is in a table. It has the table name, 표 크기 조정 and
//! 범위로 변환, the style options (머리글 행, 필터 단추, 요약 행, 띠 행과 열, 첫 열, 마지막 열), and the table gallery with a
//! thumbnail of each built-in style. Each control sends the command that the MCP path runs too.

use super::*;
use crate::app::workbook::table_tools;
use crate::app::workbook::x5g::a1_range;
use crate::theme;
use designllm_workbook_render::{builtin, TableStyleSpec};
use eframe::egui::{self, Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use serde_json::json;

/// Size of a gallery thumbnail in points.
const THUMB: (f32, f32) = (64.0, 44.0);

impl DesktopApp {
    /// 표 디자인 for the table under the active cell. The ribbon shows the tab only while the active cell is in a table.
    pub(super) fn ribbon_table_design(&mut self, ui: &mut Ui, p: &theme::Palette, available: f32) {
        let Some((table, selection)) = self.x5g_sheet().ok().and_then(|sheet| {
            table_tools::table_at(sheet.data, sheet.active).cloned().map(|table| (table, sheet.selection))
        }) else {
            return;
        };
        let filter = self.x5g_grid().ok().and_then(|grid| grid.x5g.table_filters.get(&table.name).copied()).unwrap_or(table.header_row);
        ribbon_group(ui, p, "표 이름", false, |ui| {
            let id = egui::Id::new(("x5g-table-name", table.name.as_str()));
            let mut text: String = ui.data(|data| data.get_temp(id)).unwrap_or_else(|| table.name.clone());
            let response = ui.add(egui::TextEdit::singleline(&mut text).desired_width(120.0));
            ui.data_mut(|data| data.insert_temp(id, text.clone()));
            let next = text.trim().to_owned();
            if response.lost_focus() && !next.is_empty() && next != table.name {
                self.invoke_ui("workbook.table_rename", json!({ "name": next }));
            }
        });
        ribbon_group(ui, p, "도구", false, |ui| {
            ui.vertical(|ui| {
                if ui.button(crate::i18n::tr("표 크기 조정").as_ref()).clicked() {
                    self.invoke_ui("workbook.table_resize", json!({ "range": a1_range(selection) }));
                }
                if ui.button(crate::i18n::tr("범위로 변환").as_ref()).clicked() {
                    self.invoke_ui("workbook.table_to_range", json!({}));
                }
            });
        });
        ribbon_group(ui, p, "표 스타일 옵션", false, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    self.table_toggle(ui, "workbook.table_header", "머리글 행", table.header_row);
                    let mut on = filter;
                    if ui.checkbox(&mut on, crate::i18n::tr("필터 단추").as_ref()).changed() {
                        if let Ok(grid) = self.x5g_grid_mut() {
                            grid.x5g.table_filters.insert(table.name.clone(), on);
                        }
                        self.invoke_ui("workbook.table_filter", json!({ "on": on }));
                    }
                    self.table_toggle(ui, "workbook.table_totals", "요약 행", table.totals_row);
                });
                ui.vertical(|ui| {
                    self.table_toggle(ui, "workbook.table_banded_rows", "가로 띠 행", table.show_row_stripes);
                    self.table_toggle(ui, "workbook.table_banded_columns", "세로 띠 열", table.show_column_stripes);
                });
                ui.vertical(|ui| {
                    self.table_toggle(ui, "workbook.table_first_column", "첫 열", table.show_first_column);
                    self.table_toggle(ui, "workbook.table_last_column", "마지막 열", table.show_last_column);
                });
            });
        });
        ribbon_group(ui, p, "표 스타일", false, |ui| {
            egui::ScrollArea::vertical().id_salt("x5g-table-gallery").max_height(THUMB.1 * 2.0 + 14.0).max_width(available * 0.6).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for name in table_tools::table_style_names() {
                        let Some(spec) = builtin(&name) else { continue };
                        let (rect, response) = ui.allocate_exact_size(vec2(THUMB.0, THUMB.1), Sense::click());
                        paint_thumbnail(ui.painter(), rect, spec);
                        let current = table.style == name;
                        if current || response.hovered() {
                            let width = if current { 2.0 } else { 1.0 };
                            ui.painter().rect_stroke(rect, CornerRadius::ZERO, Stroke::new(width, ui.visuals().selection.stroke.color), StrokeKind::Outside);
                        }
                        let label = crate::i18n::tr(&table_tools::table_style_label(&name)).into_owned();
                        if response.on_hover_text(label).clicked() {
                            self.invoke_ui("workbook.table_style", json!({ "style": name }));
                        }
                    }
                });
            });
        });
    }

    /// A style option of the table: a checkbox that sends `command` with the new value.
    fn table_toggle(&mut self, ui: &mut Ui, command: &'static str, label: &str, value: bool) {
        let mut on = value;
        if ui.checkbox(&mut on, crate::i18n::tr(label).as_ref()).changed() {
            self.invoke_ui(command, json!({ "on": on }));
        }
    }
}

/// Paints a thumbnail of a built-in table style on a white ground: the header row, three body rows with their stripes, the
/// line under the header, the lines between the body rows and the outline. Text is one short bar per row.
fn paint_thumbnail(painter: &egui::Painter, rect: Rect, spec: &TableStyleSpec) {
    painter.rect_filled(rect, CornerRadius::ZERO, Color32::WHITE);
    let row_height = rect.height() / 4.0;
    let row = |index: usize| Rect::from_min_size(pos2(rect.left(), rect.top() + row_height * index as f32), vec2(rect.width(), row_height));
    if let Some(fill) = spec.header_fill.and_then(hex) {
        painter.rect_filled(row(0), CornerRadius::ZERO, fill);
    }
    for index in 1..4 {
        let fill = if index % 2 == 1 { spec.band1_fill } else { spec.band2_fill };
        if let Some(fill) = fill.and_then(hex) {
            painter.rect_filled(row(index), CornerRadius::ZERO, fill);
        }
    }
    for index in 0..4 {
        let text = if index == 0 { spec.header_font_color } else { spec.whole_font_color };
        let bar = Rect::from_min_size(pos2(rect.left() + rect.width() * 0.14, row(index).center().y - 1.0), vec2(rect.width() * 0.6, 2.0));
        painter.rect_filled(bar, CornerRadius::ZERO, text.and_then(hex).unwrap_or(Color32::BLACK));
    }
    if let Some(colour) = spec.header_bottom_border.and_then(hex) {
        painter.line_segment([row(1).left_top(), row(1).right_top()], Stroke::new(1.0, colour));
    }
    if let Some(colour) = spec.body_horizontal_border.and_then(hex) {
        for index in 2..4 {
            painter.line_segment([row(index).left_top(), row(index).right_top()], Stroke::new(1.0, colour));
        }
    }
    if let Some(colour) = spec.border_outer.and_then(hex) {
        painter.rect_stroke(rect, CornerRadius::ZERO, Stroke::new(1.0, colour), StrokeKind::Inside);
    }
}

/// A `#RRGGBB` colour code as a colour.
fn hex(value: &str) -> Option<Color32> {
    let digits = value.strip_prefix('#')?;
    if digits.len() != 6 {
        return None;
    }
    let number = u32::from_str_radix(digits, 16).ok()?;
    Some(Color32::from_rgb((number >> 16) as u8, (number >> 8) as u8, number as u8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x5g_table_colour_codes_parse_as_rgb() {
        assert_eq!(hex("#4472C4"), Some(Color32::from_rgb(0x44, 0x72, 0xC4)));
        assert_eq!(hex("4472C4"), None);
        assert_eq!(hex("#4472C"), None);
    }

    #[test]
    fn x5g_table_gallery_names_all_resolve_to_a_style() {
        assert!(table_tools::table_style_names().iter().all(|name| builtin(name).is_some()));
    }
}
