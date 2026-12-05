//! The charts of a workbook in the grid (X5-F): each chart's picture (`render.chart`, kept per revision), the selection of a chart,
//! its move and resize by drag, its deletion, the insert from the selection (삽입 > 차트) and the edit dialog (type, data range,
//! titles, legend, data labels, series colours). The engine draws each chart; the grid only places its picture. The grid queues
//! the requests and edits it makes while it is drawn, and `chart_flush` sends them after the grid is drawn.

use super::filter::Funnels;
use super::*;
use crate::rpc::RpcPayload;
use designllm_contracts::{
    ChartImage, DltError, OfficeEdit, RenderProfile, WorkbookAnchor, WorkbookChartSpec, WorkbookChartType, WorkbookDrawingKind,
    Worksheet,
};
use eframe::egui::{self, Color32, Context, Key, Pos2, Rect, Sense, Stroke, TextureOptions, Ui};
use serde_json::json;
use std::collections::BTreeMap;

/// Worksheet pixels per EMU: a pixel is 9 525 EMU at 96 dpi, the unit of the offsets inside an anchor.
const EMU_PER_PIXEL: f32 = 9525.0;
/// The dots per inch of a chart's picture: the grid shows it at the size of the chart on screen.
const PICTURE_DPI: u32 = 144;
/// EMU per point: a chart sheet's chart is shown at its own size, in points, and fitted down to the sheet.
const EMU_PER_POINT: f32 = 12700.0;
/// The side of the handle at the bottom-right corner of a selected chart, in pixels.
const HANDLE: f32 = 8.0;
/// The series colours of a chart that gives none: the Office palette, in order.
const DEFAULT_COLOURS: [&str; 6] = ["4472C4", "ED7D31", "A5A5A5", "FFC000", "5B9BD5", "70AD47"];

/// The chart types in the order the insert menu and the dialog list them.
const CHART_TYPES: [WorkbookChartType; 10] = [
    WorkbookChartType::ColumnClustered,
    WorkbookChartType::ColumnStacked,
    WorkbookChartType::BarClustered,
    WorkbookChartType::BarStacked,
    WorkbookChartType::Line,
    WorkbookChartType::Area,
    WorkbookChartType::AreaStacked,
    WorkbookChartType::Pie,
    WorkbookChartType::Doughnut,
    WorkbookChartType::Scatter,
];

/// The legend positions the dialog offers, with the value each one stores (`None`: no legend).
const LEGEND_POSITIONS: [(&str, Option<&str>); 5] = [("없음", None), ("위", Some("t")), ("아래", Some("b")), ("왼쪽", Some("l")), ("오른쪽", Some("r"))];

/// The name of a chart type in the menu and the dialog.
fn type_name(chart_type: WorkbookChartType) -> &'static str {
    match chart_type {
        WorkbookChartType::ColumnClustered => "세로 막대형",
        WorkbookChartType::ColumnStacked => "누적 세로 막대형",
        WorkbookChartType::BarClustered => "가로 막대형",
        WorkbookChartType::BarStacked => "누적 가로 막대형",
        WorkbookChartType::Line => "꺾은선형",
        WorkbookChartType::Area => "영역형",
        WorkbookChartType::AreaStacked => "누적 영역형",
        WorkbookChartType::Pie => "원형",
        WorkbookChartType::Doughnut => "도넛형",
        WorkbookChartType::Scatter => "분산형",
    }
}

/// `#RRGGBB` as its three channels; None for any other text.
fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let hex = text.strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    let channel = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
    Some([channel(0)?, channel(2)?, channel(4)?])
}

fn hex_of(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

/// The picture of one chart: the revision it was drawn from, the revision it was last asked for, and its texture.
#[derive(Default)]
struct Picture {
    shown: Option<u64>,
    asked: Option<u64>,
    texture: Option<egui::TextureHandle>,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Move,
    Resize,
}

/// A drag of a chart that has begun: the chart, the pointer where it began, and the chart's rectangle then.
struct Drag {
    sheet: usize,
    drawing: usize,
    mode: Mode,
    press: Pos2,
    base: Rect,
    from: WorkbookAnchor,
}

/// The edit dialog of one chart, with the fields as the user has changed them.
pub(in crate::app) struct ChartDraft {
    sheet: usize,
    drawing: usize,
    chart_type: WorkbookChartType,
    title: String,
    x_title: String,
    y_title: String,
    legend: usize,
    data_labels: bool,
    data: String,
    /// The series names, for the colour rows.
    names: Vec<String>,
    /// The colour of each series as the dialog shows it, and whether the user changed it.
    colours: Vec<[u8; 3]>,
    changed: Vec<bool>,
}

impl ChartDraft {
    fn of(sheet: usize, drawing: usize, spec: &WorkbookChartSpec) -> Self {
        let colours = spec
            .series
            .iter()
            .enumerate()
            .map(|(i, series)| series.color.as_deref().and_then(parse_hex).unwrap_or_else(|| parse_hex(&format!("#{}", DEFAULT_COLOURS[i % DEFAULT_COLOURS.len()])).unwrap_or([0; 3])))
            .collect();
        Self {
            sheet,
            drawing,
            chart_type: spec.chart_type,
            title: spec.title.clone().unwrap_or_default(),
            x_title: spec.x_axis_title.clone().unwrap_or_default(),
            y_title: spec.y_axis_title.clone().unwrap_or_default(),
            legend: LEGEND_POSITIONS.iter().position(|(_, value)| *value == spec.legend.as_deref()).unwrap_or(0),
            data_labels: spec.data_labels,
            data: String::new(),
            names: spec.series.iter().enumerate().map(|(i, series)| series.name.clone().unwrap_or_else(|| format!("계열 {}", i + 1))).collect(),
            colours,
            changed: vec![false; spec.series.len()],
        }
    }
}

/// The charts of the open workbook as the grid shows them: the picture of each chart, the selected chart, a drag in progress, the
/// edit dialog, and what the grid queued for `chart_flush`.
#[derive(Default)]
pub(in crate::app) struct ChartState {
    pictures: BTreeMap<(usize, usize), Picture>,
    pub(in crate::app) selected: Option<(usize, usize)>,
    drag: Option<Drag>,
    pub(in crate::app) dialog: Option<ChartDraft>,
    requests: Vec<(usize, usize, u64)>,
    edits: Vec<OfficeEdit>,
}

impl ChartState {
    /// A click on a cell takes the selection off the chart.
    pub(in crate::app) fn deselect(&mut self) {
        self.selected = None;
    }
}

/// The grid position of a point of the sheet's anchors: the sheet's offsets are the axes' (zoomed) pixels, measured from the band.
fn point_of(geometry: &Funnels<'_>, anchor: &WorkbookAnchor) -> Pos2 {
    let x = geometry.origin.x + geometry.gutter + geometry.band.x(geometry.x_axis, anchor.col + 1) + anchor.col_off as f32 / EMU_PER_PIXEL * geometry.zoom;
    let y = geometry.origin.y + geometry.row_header + geometry.band.y(geometry.y_axis, anchor.row + 1) + anchor.row_off as f32 / EMU_PER_PIXEL * geometry.zoom;
    Pos2::new(x, y)
}

/// The anchor of a point of the grid: the cell under it and the offset into that cell.
fn anchor_of(geometry: &Funnels<'_>, at: Pos2) -> WorkbookAnchor {
    let x = (at.x - geometry.origin.x - geometry.gutter + geometry.band.base_x).max(0.0);
    let y = (at.y - geometry.origin.y - geometry.row_header + geometry.band.base_y).max(0.0);
    let col = geometry.x_axis.at(x, MAX_COL);
    let row = geometry.y_axis.at(y, MAX_ROW);
    WorkbookAnchor {
        col: col - 1,
        col_off: ((x - geometry.x_axis.offset(col)).max(0.0) / geometry.zoom * EMU_PER_PIXEL) as i64,
        row: row - 1,
        row_off: ((y - geometry.y_axis.offset(row)).max(0.0) / geometry.zoom * EMU_PER_PIXEL) as i64,
    }
}

/// The rectangle of a drawing on the grid: its two corners, or its top-left corner and its size for a one-cell anchor.
fn drawing_rect(geometry: &Funnels<'_>, from: &WorkbookAnchor, to: Option<&WorkbookAnchor>, size_emu: (i64, i64)) -> Rect {
    let top_left = point_of(geometry, from);
    let bottom_right = match to {
        Some(to) => point_of(geometry, to),
        None => top_left + egui::vec2(size_emu.0 as f32 / EMU_PER_PIXEL * geometry.zoom, size_emu.1 as f32 / EMU_PER_PIXEL * geometry.zoom),
    };
    Rect::from_two_pos(top_left, bottom_right)
}

/// The rectangle a drag shows: a move shifts the chart, a resize moves its bottom-right corner.
fn dragged_rect(mode: Mode, base: Rect, delta: egui::Vec2) -> Rect {
    match mode {
        Mode::Move => base.translate(delta),
        Mode::Resize => Rect::from_min_max(base.min, (base.max + delta).max(base.min + egui::vec2(HANDLE, HANDLE))),
    }
}

fn handle_of(rect: Rect) -> Rect {
    Rect::from_center_size(rect.right_bottom(), egui::vec2(HANDLE * 2.0, HANDLE * 2.0))
}

/// The chart of a chart sheet, at its own size or smaller to fit the sheet (X5-F). False when the sheet has no chart or its picture
/// has not arrived yet, so the caller keeps the sheet's placeholder.
pub(super) fn draw_chart_sheet(ui: &mut Ui, ws: &Worksheet, grid: &mut GridState, revision: u64) -> bool {
    let sheet = grid.sheet;
    let Some((index, size_emu)) = ws.drawings.iter().enumerate().find_map(|(i, d)| match d.kind {
        WorkbookDrawingKind::Chart { .. } => Some((i, d.size_emu)),
        _ => None,
    }) else {
        return false;
    };
    let picture = grid.charts.pictures.entry((sheet, index)).or_default();
    if picture.shown != Some(revision) && picture.asked != Some(revision) {
        picture.asked = Some(revision);
        grid.charts.requests.push((sheet, index, revision));
    }
    let Some(texture) = picture.texture.clone() else { return false };
    let natural = egui::vec2((size_emu.0 as f32 / EMU_PER_POINT).max(1.0), (size_emu.1 as f32 / EMU_PER_POINT).max(1.0));
    let area = ui.available_rect_before_wrap();
    let scale = (area.width() / natural.x).min(area.height() / natural.y).min(1.0).max(0.0);
    let rect = Rect::from_center_size(area.center(), natural * scale);
    ui.allocate_rect(area, Sense::hover());
    ui.painter().image(texture.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    true
}

/// Draws the charts of the active sheet over its cells, and takes the pointer on them: a click selects a chart, a double click opens
/// its dialog, a drag moves it, a drag from its corner resizes it, and Delete removes the selected chart. Requests and edits are queued
/// for `chart_flush`.
pub(super) fn draw_charts(ui: &mut Ui, p: &theme::Palette, ws: &Worksheet, grid: &mut GridState, revision: u64, id: &str, geometry: &Funnels<'_>) {
    let sheet = grid.sheet;
    if let Some((_, index)) = grid.charts.selected.filter(|(s, _)| *s == sheet) {
        if ui.input(|i| i.key_pressed(Key::Delete)) && !ui.ctx().wants_keyboard_input() && grid.charts.dialog.is_none() {
            grid.charts.edits.push(OfficeEdit::DeleteDrawing { index: index as u32 });
            grid.charts.selected = None;
        }
    }
    let pointer = ui.input(|i| i.pointer.latest_pos());
    let painter = ui.painter().with_clip_rect(ui.clip_rect());
    for (index, drawing) in ws.drawings.iter().enumerate() {
        let WorkbookDrawingKind::Chart { spec, .. } = &drawing.kind else { continue };
        let key = (sheet, index);
        let base = drawing_rect(geometry, &drawing.from, drawing.to.as_ref(), drawing.size_emu);
        let dragging = grid.charts.drag.as_ref().filter(|d| d.sheet == sheet && d.drawing == index).map(|d| (d.mode, d.press, d.base));
        let rect = match (dragging, pointer) {
            (Some((mode, press, base)), Some(at)) => dragged_rect(mode, base, at - press),
            _ => base,
        };
        let picture = grid.charts.pictures.entry(key).or_default();
        if picture.shown != Some(revision) && picture.asked != Some(revision) {
            picture.asked = Some(revision);
            grid.charts.requests.push((sheet, index, revision));
        }
        match picture.texture.clone() {
            Some(texture) => {
                painter.image(texture.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            }
            None => {
                painter.rect_filled(rect, egui::CornerRadius::ZERO, p.surface_2);
                painter.rect_stroke(rect, egui::CornerRadius::ZERO, Stroke::new(1.0, p.line_strong), egui::StrokeKind::Inside);
            }
        }
        let selected = grid.charts.selected == Some(key);
        if selected {
            painter.rect_stroke(rect, egui::CornerRadius::ZERO, Stroke::new(1.5, p.accent), egui::StrokeKind::Outside);
            painter.rect_filled(handle_of(rect), egui::CornerRadius::ZERO, p.accent);
        }
        let response = ui.interact(rect.intersect(ui.clip_rect()), ui.make_persistent_id((id, "chart", sheet, index)), Sense::click_and_drag());
        if response.clicked() {
            grid.charts.selected = Some(key);
        }
        if response.double_clicked() {
            if let Some(spec) = spec {
                grid.charts.dialog = Some(ChartDraft::of(sheet, index, spec));
            }
        }
        if response.drag_started() {
            let press = response.interact_pointer_pos().unwrap_or(rect.center());
            let mode = if selected && handle_of(rect).contains(press) { Mode::Resize } else { Mode::Move };
            grid.charts.selected = Some(key);
            grid.charts.drag = Some(Drag { sheet, drawing: index, mode, press, base, from: drawing.from.clone() });
        }
        if response.drag_stopped() {
            if let Some(drag) = grid.charts.drag.take().filter(|d| d.sheet == sheet && d.drawing == index) {
                let end = pointer.unwrap_or(drag.press);
                let moved = dragged_rect(drag.mode, drag.base, end - drag.press);
                let (from, to) = match drag.mode {
                    Mode::Move => (anchor_of(geometry, moved.min), anchor_of(geometry, moved.max)),
                    Mode::Resize => (drag.from, anchor_of(geometry, moved.max)),
                };
                if moved != drag.base {
                    grid.charts.edits.push(OfficeEdit::SetDrawingAnchor { index: index as u32, from, to });
                }
            }
        }
    }
}

/// The chart dialog: type, titles, legend, data labels, data range and series colours. OK queues `EditChart` with the new spec, and
/// `SetChartData` when a data range is given.
pub(super) fn chart_dialog(ctx: &Context, ws: &Worksheet, grid: &mut GridState) {
    let Some(mut draft) = grid.charts.dialog.take() else { return };
    let spec = match ws.drawings.get(draft.drawing).map(|d| &d.kind) {
        Some(WorkbookDrawingKind::Chart { spec: Some(spec), .. }) if draft.sheet == grid.sheet => spec.clone(),
        _ => return,
    };
    let mut keep = true;
    let mut apply = false;
    let mut cancel = false;
    egui::Window::new(crate::i18n::tr("차트 편집")).open(&mut keep).collapsible(false).resizable(false).show(ctx, |ui| {
        egui::Grid::new("chart-dialog").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label(crate::i18n::tr("유형"));
            egui::ComboBox::from_id_salt("chart-type").selected_text(crate::i18n::tr(type_name(draft.chart_type))).show_ui(ui, |ui| {
                for chart_type in CHART_TYPES {
                    ui.selectable_value(&mut draft.chart_type, chart_type, crate::i18n::tr(type_name(chart_type)));
                }
            });
            ui.end_row();
            ui.label(crate::i18n::tr("제목"));
            ui.text_edit_singleline(&mut draft.title);
            ui.end_row();
            ui.label(crate::i18n::tr("가로 축 제목"));
            ui.text_edit_singleline(&mut draft.x_title);
            ui.end_row();
            ui.label(crate::i18n::tr("세로 축 제목"));
            ui.text_edit_singleline(&mut draft.y_title);
            ui.end_row();
            ui.label(crate::i18n::tr("범례"));
            egui::ComboBox::from_id_salt("chart-legend").selected_text(crate::i18n::tr(LEGEND_POSITIONS[draft.legend].0)).show_ui(ui, |ui| {
                for (i, (name, _)) in LEGEND_POSITIONS.iter().enumerate() {
                    ui.selectable_value(&mut draft.legend, i, crate::i18n::tr(name));
                }
            });
            ui.end_row();
            ui.label(crate::i18n::tr("데이터 레이블"));
            ui.checkbox(&mut draft.data_labels, "");
            ui.end_row();
            ui.label(crate::i18n::tr("데이터 범위"));
            ui.add(egui::TextEdit::singleline(&mut draft.data).hint_text("A1:C7"));
            ui.end_row();
        });
        if !draft.names.is_empty() {
            ui.separator();
            ui.label(crate::i18n::tr("계열 색"));
            for (i, name) in draft.names.clone().iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.color_edit_button_srgb(&mut draft.colours[i]).changed() {
                        draft.changed[i] = true;
                    }
                    ui.label(name);
                });
            }
        }
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button(crate::i18n::tr("확인")).clicked() {
                apply = true;
            }
            if ui.button(crate::i18n::tr("취소")).clicked() {
                cancel = true;
            }
        });
    });
    if apply {
        let mut edited = spec.clone();
        edited.chart_type = draft.chart_type;
        edited.title = non_empty(&draft.title);
        edited.x_axis_title = non_empty(&draft.x_title);
        edited.y_axis_title = non_empty(&draft.y_title);
        edited.legend = LEGEND_POSITIONS[draft.legend].1.map(str::to_string);
        edited.data_labels = draft.data_labels;
        for (i, series) in edited.series.iter_mut().enumerate() {
            if draft.changed.get(i).copied().unwrap_or(false) {
                series.color = Some(hex_of(draft.colours[i]));
            }
        }
        grid.charts.edits.push(OfficeEdit::EditChart { index: draft.drawing as u32, spec: edited });
        let data = draft.data.trim();
        if !data.is_empty() {
            grid.charts.edits.push(OfficeEdit::SetChartData { index: draft.drawing as u32, data: data.to_string() });
        }
    } else if keep && !cancel {
        grid.charts.dialog = Some(draft);
    }
}

fn non_empty(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// A request for a chart's picture or an edit that the grid queued, and the artifact it belongs to.
#[derive(Clone)]
pub(crate) enum ChartTicket {
    /// `render.chart` of one chart at `revision`.
    Render { artifact_id: String, sheet: usize, drawing: usize, revision: u64 },
    /// The PNG of that chart (`asset.read`).
    Asset { artifact_id: String, sheet: usize, drawing: usize, revision: u64 },
}

impl DesktopApp {
    /// The insert menu of the Insert tab for a workbook: a chart of the selected range, of each type.
    pub(in crate::app) fn ribbon_chart_menu(&mut self, ui: &mut Ui, enabled: bool) {
        ui.add_enabled_ui(enabled, |ui| {
            ui.menu_button(crate::i18n::tr("차트"), |ui| {
                for chart_type in CHART_TYPES {
                    if ui.button(crate::i18n::tr(type_name(chart_type))).clicked() {
                        if let Err(message) = self.chart_insert(chart_type) {
                            self.set_error(message);
                        }
                        ui.close();
                    }
                }
            });
        });
    }

    /// Inserts a chart of `chart_type` from the selected range, placed to the right of the range.
    fn chart_insert(&mut self, chart_type: WorkbookChartType) -> Result<(), String> {
        let (object_id, bounds) = {
            let sheet = self.x5g_sheet()?;
            let grid = self.x5g_grid()?;
            (sheet.object_id.clone(), grid.selection_bounds())
        };
        let ((top, left), (bottom, right)) = bounds;
        if top == bottom && left == right {
            return Err(crate::i18n::tr("차트로 만들 데이터 범위를 선택하세요").to_string());
        }
        let data = super::x5g::a1_range(bounds);
        let place = super::x5g::a1_range(((top, right + 2), (top + 16, right + 9)));
        self.x5g_send_needed(&object_id, vec![OfficeEdit::InsertChart { data, place, chart_type }])
    }

    /// Sends what the grid queued for the charts while it was drawn: the picture requests (`render.chart`) and the edits of the
    /// active sheet's charts.
    pub(in crate::app) fn chart_flush(&mut self) {
        let Some(id) = self.active.as_ref().map(|active| active.id.clone()) else { return };
        let Some(grid) = self.workbook_grids.get_mut(&id) else { return };
        let requests = std::mem::take(&mut grid.charts.requests);
        let edits = std::mem::take(&mut grid.charts.edits);
        for (sheet, drawing, revision) in requests {
            let params = json!({
                "artifact_id": id,
                "expected_revision": revision,
                "sheet": sheet,
                "drawing": drawing,
                "profile": RenderProfile { dpi: PICTURE_DPI, transparent: false },
            });
            let action = PendingAction::Chart(ChartTicket::Render { artifact_id: id.clone(), sheet, drawing, revision });
            let _ = self.call("render.chart", params, action);
        }
        if edits.is_empty() {
            return;
        }
        match self.x5g_sheet().map(|sheet| sheet.object_id.clone()) {
            Ok(object_id) => {
                if let Err(message) = self.x5g_send_needed(&object_id, edits) {
                    self.set_error(message);
                }
            }
            Err(message) => self.set_error(message),
        }
    }

    /// The reply to a chart request: the picture's asset is read next, and the picture is loaded from the asset.
    pub(in crate::app) fn chart_reply(&mut self, ctx: &Context, ticket: ChartTicket, result: Result<RpcPayload, DltError>) {
        match (ticket, result) {
            (ChartTicket::Render { artifact_id, sheet, drawing, revision }, Ok(RpcPayload::Json(value))) => {
                let Ok(image) = serde_json::from_value::<ChartImage>(value) else { return };
                let action = PendingAction::Chart(ChartTicket::Asset { artifact_id: artifact_id.clone(), sheet, drawing, revision });
                let _ = self.send_asset_read(image.asset, artifact_id, action);
            }
            (ChartTicket::Asset { artifact_id, sheet, drawing, revision }, Ok(payload @ RpcPayload::Image { .. })) => {
                let Some(image) = payload.png_image() else { return };
                let texture = ctx.load_texture(format!("chart-{artifact_id}-{sheet}-{drawing}"), image, TextureOptions::LINEAR);
                if let Some(grid) = self.workbook_grids.get_mut(&artifact_id) {
                    let picture = grid.charts.pictures.entry((sheet, drawing)).or_default();
                    picture.texture = Some(texture);
                    picture.shown = Some(revision);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hex_colour_reads_both_ways() {
        assert_eq!(parse_hex("#4472C4"), Some([0x44, 0x72, 0xC4]));
        assert_eq!(hex_of([0x44, 0x72, 0xC4]), "#4472C4");
        assert_eq!(parse_hex("4472C4"), None, "the # is required");
        assert_eq!(parse_hex("#44"), None);
    }

    #[test]
    fn a_drag_moves_the_whole_chart_and_resizes_from_the_far_corner() {
        let base = Rect::from_min_max(Pos2::new(10.0, 20.0), Pos2::new(110.0, 80.0));
        let delta = egui::vec2(5.0, -4.0);
        assert_eq!(dragged_rect(Mode::Move, base, delta), base.translate(delta));
        assert_eq!(dragged_rect(Mode::Resize, base, delta).min, base.min, "the top-left corner stays");
        assert_eq!(dragged_rect(Mode::Resize, base, delta).max, Pos2::new(115.0, 76.0));
        let shrunk = dragged_rect(Mode::Resize, base, egui::vec2(-500.0, -500.0));
        assert!(shrunk.width() >= HANDLE && shrunk.height() >= HANDLE, "a resize keeps the chart at least a handle wide");
    }

    #[test]
    fn a_point_and_the_anchor_it_came_from_round_trip() {
        let x_axis = {
            let mut axis = Axis::new(64.0, [(3, 120.0)]);
            axis.scale(1.5);
            axis
        };
        let y_axis = {
            let mut axis = Axis::new(20.0, [(2, 40.0)]);
            axis.scale(1.5);
            axis
        };
        let geometry = Funnels {
            origin: Pos2::new(100.0, 50.0),
            gutter: 40.0,
            row_header: 20.0,
            x_axis: &x_axis,
            y_axis: &y_axis,
            band: Band::new(&x_axis, &y_axis, (0, 0), (0, 0)),
            viewport: Rect::ZERO,
            zoom: 1.5,
        };
        for anchor in [
            WorkbookAnchor { col: 2, col_off: 95_250, row: 4, row_off: 47_625 },
            WorkbookAnchor { col: 0, col_off: 0, row: 0, row_off: 0 },
            WorkbookAnchor { col: 9, col_off: 190_500, row: 1, row_off: 0 },
        ] {
            let back = anchor_of(&geometry, point_of(&geometry, &anchor));
            assert_eq!((back.col, back.row), (anchor.col, anchor.row), "{anchor:?} came back as {back:?}");
            assert!((back.col_off - anchor.col_off).abs() <= 1, "{anchor:?} came back as {back:?}");
            assert!((back.row_off - anchor.row_off).abs() <= 1, "{anchor:?} came back as {back:?}");
        }
    }

    #[test]
    fn a_new_draft_takes_the_spec_and_the_office_palette_for_series_without_colour() {
        let spec = WorkbookChartSpec {
            chart_type: WorkbookChartType::Line,
            series: vec![
                designllm_contracts::WorkbookChartSeries { name_ref: None, name: Some("North".into()), values: "Data!$B$2:$B$5".into(), x_values: None, color: Some("#C00000".into()) },
                designllm_contracts::WorkbookChartSeries { name_ref: None, name: None, values: "Data!$C$2:$C$5".into(), x_values: None, color: None },
            ],
            categories: None,
            title: Some("Sales".into()),
            x_axis_title: None,
            y_axis_title: Some("Units".into()),
            legend: Some("b".into()),
            data_labels: true,
        };
        let draft = ChartDraft::of(0, 2, &spec);
        assert_eq!(draft.legend, 2, "bottom is the third position");
        assert_eq!(draft.colours[0], [0xC0, 0x00, 0x00]);
        assert_eq!(draft.colours[1], [0xED, 0x7D, 0x31], "the second series takes the second palette colour");
        assert_eq!(draft.names, vec!["North".to_string(), "계열 2".to_string()]);
        assert_eq!((draft.sheet, draft.drawing), (0, 2));
    }
}
