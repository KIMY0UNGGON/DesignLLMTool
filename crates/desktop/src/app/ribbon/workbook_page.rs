//! The 페이지 레이아웃 tab of a workbook (X5-E). Each control sends one `workbook.page_*` command. The checkboxes and the
//! selected entries show the print settings of the active sheet, read from the artifact.

use super::*;
use super::widgets::small_button;
use designllm_contracts::{ArtifactBody, WorkbookPageSetup};
use serde_json::json;

/// The paper sizes the size menu lists, as (OOXML `paperSize` code, name). The names are the paper names, so they are not translated.
const PAPER_SIZES: [(u32, &str); 8] = [(1, "Letter"), (3, "Tabloid"), (5, "Legal"), (8, "A3"), (9, "A4"), (11, "A5"), (12, "B4 (JIS)"), (13, "B5 (JIS)")];

/// One group of the tab: its controls under the group's label, or a menu button with the controls when the group is collapsed.
fn page_group(ui: &mut Ui, widths: &mut [f32; 4], collapsed: &[bool], index: usize, label: &str, contents: impl FnOnce(&mut Ui)) {
    if collapsed[index] {
        ui.menu_button(crate::i18n::tr(label), contents);
    } else {
        widths[index] = widgets::RibbonGroup { label: &crate::i18n::tr(label) }.show(ui, contents).response.rect.width() + 8.0;
    }
}

impl DesktopApp {
    /// The print settings of the active sheet, or the defaults when no sheet is shown.
    fn active_page_setup(&self) -> WorkbookPageSetup {
        let Some(active) = self.active.as_ref() else { return WorkbookPageSetup::default() };
        let sheet = self.workbook_grids.get(&active.id).map_or(0, |grid| grid.sheet);
        let Some(artifact) = self.artifact.as_ref().filter(|a| a.id == active.id) else { return WorkbookPageSetup::default() };
        let ArtifactBody::Workbook(sheets) = &artifact.body else { return WorkbookPageSetup::default() };
        sheets.get(sheet).and_then(|ws| ws.page_setup.clone()).unwrap_or_default()
    }

    /// The 페이지 레이아웃 tab. Its four groups collapse into menus, from the right, when the strip is narrow.
    pub(super) fn ribbon_page_layout(&mut self, ui: &mut Ui, available: f32) {
        let ready = self.ribbon_ready();
        let setup = self.active_page_setup();
        let break_preview = self.page_break_preview_on();
        let widths_id = Id::new("workbook-page-ribbon-widths");
        let mut widths = ui.ctx().data(|data| data.get_temp::<[f32; 4]>(widths_id)).unwrap_or([330.0, 150.0, 130.0, 150.0]);
        let previous_widths = widths;
        let collapsed = collapsed_groups(available, &widths, 90.0);
        page_group(ui, &mut widths, &collapsed, 0, "페이지 설정", |ui| self.page_setup_controls(ui, ready, &setup));
        page_group(ui, &mut widths, &collapsed, 1, "배율", |ui| self.scale_controls(ui, ready, &setup));
        page_group(ui, &mut widths, &collapsed, 2, "시트 옵션", |ui| self.sheet_option_controls(ui, ready, &setup));
        page_group(ui, &mut widths, &collapsed, 3, "보기", |ui| self.view_controls(ui, ready, break_preview));
        ui.ctx().data_mut(|data| data.insert_temp(widths_id, widths));
        if widths != previous_widths {
            ui.ctx().request_repaint();
        }
    }

    /// Margins, orientation, size, print area, page breaks and print titles, in two rows.
    fn page_setup_controls(&mut self, ui: &mut Ui, ready: bool, setup: &WorkbookPageSetup) {
        ui.add_enabled_ui(ready, |ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.menu_button(crate::i18n::tr("여백"), |ui| {
                        for (label, preset) in [("보통 여백", "normal"), ("넓은 여백", "wide"), ("좁은 여백", "narrow")] {
                            if ui.button(crate::i18n::tr(label)).clicked() {
                                self.invoke_ui("workbook.page_margins", json!({"preset": preset}));
                                ui.close();
                            }
                        }
                        ui.separator();
                        let mut horizontal = setup.center_horizontally;
                        if ui.checkbox(&mut horizontal, crate::i18n::tr("가로 가운데 맞춤")).clicked() {
                            self.invoke_ui("workbook.page_margins", json!({"center_horizontally": horizontal}));
                        }
                        let mut vertical = setup.center_vertically;
                        if ui.checkbox(&mut vertical, crate::i18n::tr("세로 가운데 맞춤")).clicked() {
                            self.invoke_ui("workbook.page_margins", json!({"center_vertically": vertical}));
                        }
                    });
                    ui.menu_button(crate::i18n::tr("용지 방향"), |ui| {
                        for (label, value) in [("세로 방향", "portrait"), ("가로 방향", "landscape")] {
                            if ui.selectable_label(setup.orientation == value, crate::i18n::tr(label)).clicked() {
                                self.invoke_ui("workbook.page_orientation", json!({"orientation": value}));
                                ui.close();
                            }
                        }
                    });
                    ui.menu_button(crate::i18n::tr("용지 크기"), |ui| {
                        for (code, name) in PAPER_SIZES {
                            if ui.selectable_label(setup.paper_size == code, name).clicked() {
                                self.invoke_ui("workbook.page_size", json!({"paper_size": code}));
                                ui.close();
                            }
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.menu_button(crate::i18n::tr("인쇄 영역"), |ui| {
                        if ui.button(crate::i18n::tr("인쇄 영역 설정")).clicked() {
                            self.invoke_ui("workbook.page_print_area", json!({}));
                            ui.close();
                        }
                        if ui.button(crate::i18n::tr("인쇄 영역 지우기")).clicked() {
                            self.invoke_ui("workbook.page_print_area_clear", json!({}));
                            ui.close();
                        }
                    });
                    ui.menu_button(crate::i18n::tr("페이지 나누기"), |ui| {
                        for (label, id, args) in [
                            ("행 나누기 삽입", "workbook.page_break_insert", json!({"axis": "row"})),
                            ("열 나누기 삽입", "workbook.page_break_insert", json!({"axis": "column"})),
                            ("행 나누기 제거", "workbook.page_break_remove", json!({"axis": "row"})),
                            ("열 나누기 제거", "workbook.page_break_remove", json!({"axis": "column"})),
                        ] {
                            if ui.button(crate::i18n::tr(label)).clicked() {
                                self.invoke_ui(id, args);
                                ui.close();
                            }
                        }
                        ui.separator();
                        if ui.button(crate::i18n::tr("페이지 나누기 모두 지우기")).clicked() {
                            self.invoke_ui("workbook.page_break_reset", json!({}));
                            ui.close();
                        }
                    });
                    ui.menu_button(crate::i18n::tr("인쇄 제목"), |ui| {
                        for (label, target) in [("행을 인쇄 제목으로", "rows"), ("열을 인쇄 제목으로", "columns"), ("행과 열을 인쇄 제목으로", "both")] {
                            if ui.button(crate::i18n::tr(label)).clicked() {
                                self.invoke_ui("workbook.page_print_titles", json!({"target": target}));
                                ui.close();
                            }
                        }
                        ui.separator();
                        if ui.button(crate::i18n::tr("인쇄 제목 지우기")).clicked() {
                            self.invoke_ui("workbook.page_print_titles_clear", json!({"target": "both"}));
                            ui.close();
                        }
                    });
                });
            });
        });
    }

    /// The print scale, or fit to a number of pages. The selected entry is the one in effect.
    fn scale_controls(&mut self, ui: &mut Ui, ready: bool, setup: &WorkbookPageSetup) {
        ui.add_enabled_ui(ready, |ui| {
            ui.vertical(|ui| {
                ui.menu_button(crate::i18n::tr("인쇄 배율"), |ui| {
                    for percent in [100u32, 90, 80, 70, 50] {
                        let selected = !setup.fit_to_page && setup.scale == percent;
                        if ui.selectable_label(selected, format!("{percent}%")).clicked() {
                            self.invoke_ui("workbook.page_scale", json!({"percent": percent}));
                            ui.close();
                        }
                    }
                });
                ui.menu_button(crate::i18n::tr("자동 맞춤"), |ui| {
                    for (label, width, height) in [("가로 1쪽에 맞춤", 1u32, 0u32), ("1쪽에 맞춤", 1, 1)] {
                        let selected = setup.fit_to_page && setup.fit_to_width == width && setup.fit_to_height == height;
                        if ui.selectable_label(selected, crate::i18n::tr(label)).clicked() {
                            self.invoke_ui("workbook.page_fit", json!({"width": width, "height": height}));
                            ui.close();
                        }
                    }
                });
            });
        });
    }

    /// Whether the sheet prints its gridlines and its row and column headings.
    fn sheet_option_controls(&mut self, ui: &mut Ui, ready: bool, setup: &WorkbookPageSetup) {
        ui.add_enabled_ui(ready, |ui| {
            ui.vertical(|ui| {
                let mut gridlines = setup.print_gridlines;
                if ui.checkbox(&mut gridlines, crate::i18n::tr("눈금선 인쇄")).clicked() {
                    self.invoke_ui("workbook.page_print_gridlines", json!({"on": gridlines}));
                }
                let mut headings = setup.print_headings;
                if ui.checkbox(&mut headings, crate::i18n::tr("행·열 머리글 인쇄")).clicked() {
                    self.invoke_ui("workbook.page_print_headings", json!({"on": headings}));
                }
            });
        });
    }

    /// The print preview, and the page-break preview switch.
    fn view_controls(&mut self, ui: &mut Ui, ready: bool, break_preview: bool) {
        ui.add_enabled_ui(ready, |ui| {
            ui.vertical(|ui| {
                if small_button(ui, "eye", "인쇄 미리 보기", false).clicked() {
                    self.invoke_ui("workbook.page_preview", json!({}));
                }
                if super::widgets::button(ui, "layout-grid", "페이지 나누기 미리 보기", Some(break_preview), false).clicked() {
                    self.invoke_ui("workbook.page_break_preview", json!({"on": !break_preview}));
                }
            });
        });
    }
}
