//! The charts of a workbook in the grid (X5-F): each chart's picture (`render.chart`, kept per revision), the selection of a chart,
//! its move and resize by drag, its deletion, the insert from the selection (삽입 > 차트) and the edit dialog (type, data range,
//! titles, legend, data labels, series colours). The engine draws each chart; the grid only places its picture. The grid queues
//! the requests and edits it makes while it is drawn, and `chart_flush` sends them after the grid is drawn.
pub use designllm_workbook_ui::charts::*;


use super::*;
use crate::rpc::RpcPayload;
use designllm_contracts::{ChartImage, DltError, OfficeEdit, RenderProfile, WorkbookChartType};
use eframe::egui::{Context, TextureOptions, Ui};
use serde_json::json;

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
                ui.separator();
                // X10: Excel's F11: a clustered column chart of the selection on a new chart sheet.
                if ui.button(crate::i18n::tr("새 차트 시트")).clicked() {
                    if let Err(message) = self.chart_insert_sheet(WorkbookChartType::ColumnClustered) {
                        self.set_error(message);
                    }
                    ui.close();
                }
            });
        });
    }

    /// Inserts a chart sheet after the last sheet with a chart of `chart_type` from the selected range (X10).
    fn chart_insert_sheet(&mut self, chart_type: WorkbookChartType) -> Result<(), String> {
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
        self.x5g_send_needed(&object_id, vec![OfficeEdit::InsertChartSheet { data, chart_type, name: String::new() }])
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
