//! The 검토 tab of a workbook: protection of the sheet and of the workbook. Each button opens its dialog, and the dialog
//! sends the protection command.

use super::*;
use super::widgets::{small_button, RibbonGroup};
use serde_json::json;

impl DesktopApp {
    pub(super) fn ribbon_review(&mut self, ui: &mut Ui, _available: f32) {
        let ready = self.ribbon_ready() && self.x5g_cells_ready();
        RibbonGroup { label: &crate::i18n::tr("댓글") }.show(ui, |ui| {
            ui.add_enabled_ui(ready, |ui| {
                if small_button(ui, "tool-memo", crate::i18n::tr("댓글 보기/편집…").as_ref(), false).clicked() {
                    self.open_thread_dialog(ui.ctx());
                }
            });
        });
        RibbonGroup { label: &crate::i18n::tr("메모") }.show(ui, |ui| {
            ui.add_enabled_ui(ready, |ui| {
                if small_button(ui, "tool-memo", crate::i18n::tr("메모 보기/편집…").as_ref(), false).clicked() {
                    self.open_note_dialog(ui.ctx());
                }
            });
        });
        RibbonGroup { label: &crate::i18n::tr("보호") }.show(ui, |ui| {
            ui.add_enabled_ui(ready, |ui| {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        if small_button(ui, "lock", crate::i18n::tr("시트 보호…").as_ref(), false).clicked() {
                            self.invoke_ui("workbook.data_dialog_open", json!({"dialog": "protect_sheet"}));
                        }
                        if small_button(ui, "unlock", crate::i18n::tr("시트 보호 해제…").as_ref(), false).clicked() {
                            self.invoke_ui("workbook.data_dialog_open", json!({"dialog": "unprotect_sheet"}));
                        }
                    });
                    ui.vertical(|ui| {
                        if small_button(ui, "lock", crate::i18n::tr("통합 문서 보호…").as_ref(), false).clicked() {
                            self.invoke_ui("workbook.data_dialog_open", json!({"dialog": "protect_workbook"}));
                        }
                        if small_button(ui, "unlock", crate::i18n::tr("통합 문서 보호 해제…").as_ref(), false).clicked() {
                            self.invoke_ui("workbook.data_dialog_open", json!({"dialog": "unprotect_workbook"}));
                        }
                    });
                });
            });
        });
    }
}
