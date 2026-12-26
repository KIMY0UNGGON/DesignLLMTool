//! The 수식 tab of a workbook, in Excel's groups. 자동 합계 runs the 홈 tab's commands, and 수식 표시 switches the grid between
//! values and formulas. 정의된 이름 opens the name windows (`defined_names.rs`); 계산 옵션 sets the calculation mode. The other
//! buttons expose the function library, name tools, and calculation tools.
//! 수식 분석 traces and checks errors (`trace.rs`, `error_check.rs`); 함수 라이브러리 inserts functions (`functions.rs`).

use super::*;
use super::widgets::{small_button, split_button, RibbonGroup, SplitAction};
use designllm_contracts::WorkbookCalcMode;
use serde_json::json;
use crate::app::workbook::functions::{CATEGORIES, LIBRARY_CATEGORY_COUNT};

/// A button of a group that has no command yet: drawn at its place, greyed out.
fn placeholder(ui: &mut Ui, id: &str, label: &str) {
    ui.add_enabled_ui(false, |ui| {
        small_button(ui, id, crate::i18n::tr(label).as_ref(), false);
    });
}

impl DesktopApp {
    pub(super) fn ribbon_formulas(&mut self, ui: &mut Ui, _available: f32) {
        let ready = self.ribbon_ready() && self.x5g_cells_ready();
        let function_ready = self.ribbon_ready() && self.active.as_ref().and_then(|active| self.workbook_grids.get(&active.id).map(|grid| (active, grid))).is_some_and(|(active, grid)| {
            let settled = grid.confirmed.map_or(grid.revision == active.revision, |revision| active.revision >= revision);
            grid.row > 0 && grid.col > 0 && !grid.waiting() && grid.function_dialog.is_none() && settled
        });
        let showing = self.active.as_ref().and_then(|a| self.workbook_grids.get(&a.id)).is_some_and(|g| g.show_formulas);
        ui.add_enabled_ui(function_ready, |ui| {
            RibbonGroup { label: &crate::i18n::tr("함수 라이브러리") }.show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        if small_button(ui, "formula-insert", crate::i18n::tr("함수 삽입...").as_ref(), false).clicked() {
                            self.invoke_ui("workbook.function_insert_dialog", json!({}));
                        }
                        ui.add_enabled_ui(ready, |ui| {
                            if let Some(action) = split_button(ui, "formula-sum", crate::i18n::tr("자동 합계").as_ref(), false, &["합계", "평균", "숫자 개수", "최대값", "최소값"]) {
                                let command = match action { SplitAction::Main | SplitAction::Menu(0) => "workbook.sum", SplitAction::Menu(1) => "workbook.average", SplitAction::Menu(2) => "workbook.count", SplitAction::Menu(3) => "workbook.max", _ => "workbook.min" };
                                self.invoke_ui(command, json!({}));
                            }
                        });
                        let recent: Vec<&'static str> = self.active.as_ref().and_then(|a| self.workbook_grids.get(&a.id)).map(|g| g.recent_functions.clone()).unwrap_or_default();
                        if recent.is_empty() {
                            placeholder(ui, "formula-recent", "최근 사용 항목");
                        } else {
                            match split_button(ui, "formula-recent", crate::i18n::tr("최근 사용 항목").as_ref(), false, &recent) {
                                Some(SplitAction::Main) => self.invoke_ui("workbook.function_insert_dialog", json!({})),
                                Some(SplitAction::Menu(item)) => self.invoke_ui("workbook.function_insert", json!({ "name": recent[item] })),
                                None => {}
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        for (index, (label, names)) in CATEGORIES.iter().enumerate().take(LIBRARY_CATEGORY_COUNT) {
                            match split_button(ui, &format!("formula-category-{index}"), crate::i18n::tr(label).as_ref(), false, names) {
                                Some(SplitAction::Main) => self.invoke_ui("workbook.function_insert_dialog", json!({ "category": index })),
                                Some(SplitAction::Menu(item)) => self.invoke_ui("workbook.function_insert", json!({ "name": names[item] })),
                                None => {}
                            }
                        }
                        let mut chosen = None;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            if small_button(ui, "formula-more", crate::i18n::tr("함수 더 보기").as_ref(), false).clicked() {
                                self.invoke_ui("workbook.function_insert_dialog", json!({}));
                            }
                            let arrow = crate::widgets::split_chevron(ui, &crate::theme::ribbon_palette(ui.ctx()), "함수 더 보기");
                            eframe::egui::Popup::from_toggle_button_response(&arrow).close_behavior(eframe::egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                                for (label, names) in &CATEGORIES[LIBRARY_CATEGORY_COUNT..] {
                                    ui.menu_button(crate::i18n::tr(label), |ui| {
                                        eframe::egui::ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                                            for name in *names {
                                                if ui.button(*name).clicked() {
                                                    chosen = Some(*name);
                                                    ui.close();
                                                }
                                            }
                                        });
                                    });
                                }
                            });
                        });
                        if let Some(name) = chosen { self.invoke_ui("workbook.function_insert", json!({ "name": name })); }
                    });
                });
            });
        });
        ui.add_enabled_ui(ready, |ui| {
            RibbonGroup { label: &crate::i18n::tr("정의된 이름") }.show(ui, |ui| {
                ui.horizontal(|ui| {
                    if small_button(ui, "name-manager", crate::i18n::tr("이름 관리자").as_ref(), false).clicked() {
                        self.invoke_ui("workbook.name_manage", json!({}));
                    }
                    ui.vertical(|ui| {
                        if small_button(ui, "name-define", crate::i18n::tr("이름 정의").as_ref(), false).clicked() {
                            self.invoke_ui("workbook.name_new", json!({}));
                        }
                        let names = self.formula_name_list();
                        let use_name = ui.add_enabled_ui(!names.is_empty(), |ui| small_button(ui, "name-use", "수식에서 사용", false)).inner;
                        egui::Popup::menu(&use_name).show(|ui| {
                            for name in names {
                                if ui.button(&name).clicked() {
                                    self.invoke_ui("workbook.name_use", json!({ "name": name }));
                                    ui.close();
                                }
                            }
                        });
                        if small_button(ui, "name-create", crate::i18n::tr("선택 영역에서 만들기...").as_ref(), false).clicked() {
                            self.invoke_ui("workbook.name_from_selection", json!({}));
                        }
                    });
                });
            });
            RibbonGroup { label: &crate::i18n::tr("수식 분석") }.show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        if small_button(ui, "audit-precedents", crate::i18n::tr("참조되는 셀 추적").as_ref(), false).clicked() {
                            self.invoke_ui("workbook.audit_precedents", json!({}));
                        }
                        if small_button(ui, "audit-dependents", crate::i18n::tr("참조하는 셀 추적").as_ref(), false).clicked() {
                            self.invoke_ui("workbook.audit_dependents", json!({}));
                        }
                        if let Some(action) = split_button(ui, "audit-remove", crate::i18n::tr("연결선 제거").as_ref(), false, &["참조되는 셀 연결선 제거", "참조하는 셀 연결선 제거", "모든 연결선 제거"]) {
                            let command = match action { SplitAction::Menu(0) => "workbook.audit_remove_precedents", SplitAction::Menu(1) => "workbook.audit_remove_dependents", _ => "workbook.audit_remove_all" };
                            self.invoke_ui(command, json!({}));
                        }
                    });
                    ui.vertical(|ui| {
                        // A view switch only: the grid paints formulas instead of values. It is not a registered command.
                        if super::widgets::button(ui, "audit-show", crate::i18n::tr("수식 표시").as_ref(), Some(showing), false).clicked() {
                            if let Some(grid) = self.active.as_ref().and_then(|a| self.workbook_grids.get_mut(&a.id)) {
                                grid.show_formulas = !grid.show_formulas;
                            }
                        }
                        if small_button(ui, "audit-errors", crate::i18n::tr("오류 검사...").as_ref(), false).clicked() {
                            self.invoke_ui("workbook.error_check_options", json!({}));
                        }
                        if small_button(ui, "audit-evaluate", crate::i18n::tr("수식 계산").as_ref(), false).clicked() {
                            self.invoke_ui("workbook.evaluate_formula_dialog", json!({}));
                        }
                    });
                });
            });
            RibbonGroup { label: &crate::i18n::tr("계산") }.show(ui, |ui| {
                let (mode, _) = self.workbook_calc_mode();
                ui.horizontal(|ui| {
                    let options = small_button(ui, "calc-options", crate::i18n::tr("계산 옵션").as_ref(), mode != WorkbookCalcMode::Automatic);
                    let mut chosen = None;
                    eframe::egui::Popup::from_toggle_button_response(&options).show(|ui| {
                        for (item, label, command) in [
                            (WorkbookCalcMode::Automatic, "자동", "workbook.calc_mode_automatic"),
                            (WorkbookCalcMode::Manual, "수동", "workbook.calc_mode_manual"),
                            (WorkbookCalcMode::AutomaticExceptTables, "데이터 표만 수동", "workbook.calc_mode_auto_except_tables"),
                        ] {
                            if ui.selectable_label(mode == item, crate::i18n::tr(label).as_ref()).clicked() {
                                chosen = Some(command);
                                ui.close();
                            }
                        }
                    });
                    if let Some(command) = chosen {
                        self.invoke_ui(command, json!({}));
                    }
                    ui.vertical(|ui| {
                        if small_button(ui, "calc-now", crate::i18n::tr("지금 계산").as_ref(), false).clicked() {
                            self.invoke_ui("workbook.calc_now", json!({}));
                        }
                        if small_button(ui, "calc-sheet", crate::i18n::tr("시트 계산").as_ref(), false).clicked() {
                            self.invoke_ui("workbook.calc_sheet", json!({}));
                        }
                    });
                });
            });
        });
    }
}
