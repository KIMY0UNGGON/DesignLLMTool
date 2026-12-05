//! Error checking (X5-D, 오류 검사): the rules of 오류 검사 옵션, evaluated from the worksheet the grid holds. A flagged cell gets a
//! green triangle at its top left corner, unless the sheet's `ignoredErrors` ignore its error (오류 무시, written to the file).
//! Rule 9 compares each table column's formulas with the most common one, not with Excel's calculated-column formula, which
//! the workbook does not keep.
pub use designllm_workbook_ui::error_check::*;


use super::trace::{a1};
use super::*;
use designllm_contracts::{AutoFillKind, OfficeEdit, IGNORABLE_ERROR_ATTRIBUTES};
use eframe::egui::{self};

impl DesktopApp {
    /// Runs the smart tag item clicked on the last frame, if any.
    pub(in crate::app) fn dispatch_smart_tag(&mut self) {
        let Some(id) = self.active.as_ref().map(|active| active.id.clone()) else { return };
        let Some(action) = self.workbook_grids.get_mut(&id).and_then(|grid| grid.error.pending.take()) else { return };
        if let Err(message) = self.smart_tag_action(action) {
            self.set_error(message);
        }
    }

    fn smart_tag_action(&mut self, action: SmartTagAction) -> Result<(), String> {
        match action {
            SmartTagAction::Evaluate => self.workbook_evaluate_command("workbook.evaluate_formula_dialog"),
            SmartTagAction::Options => self.workbook_error_command("workbook.error_check_options"),
            SmartTagAction::EditInFormulaBar => {
                let id = self.active.as_ref().map(|active| active.id.clone()).ok_or("통합 문서가 아닙니다")?;
                let grid = self.workbook_grids.get_mut(&id).ok_or("셀을 선택해 주세요")?;
                let end = grid.input.chars().count();
                grid.formula_cursor = Some((end, end));
                grid.formula_cursor_set = Some(end);
                grid.focus = true;
                Ok(())
            }
            SmartTagAction::Ignore { rule } => {
                let (selection, active) = {
                    let sheet = self.x5g_sheet()?;
                    (sheet.selection, sheet.active)
                };
                let sqref = ignore_range(selection, active);
                self.send_sheet_edit(OfficeEdit::IgnoreErrors { sqref, rules: vec![IGNORABLE_ERROR_ATTRIBUTES[rule].to_owned()] });
                Ok(())
            }
            SmartTagAction::ConvertNumber => {
                let (address, text) = {
                    let sheet = self.x5g_sheet()?;
                    let address = a1(sheet.active.0, sheet.active.1);
                    let text = sheet.data.cells.get(&address).map(|cell| cell.input.trim_start_matches('\'').trim().to_owned()).unwrap_or_default();
                    (address, text)
                };
                if number_text(&text) {
                    self.send_sheet_edit(OfficeEdit::SetCellText { cell: address, text, confirmed: false });
                }
                Ok(())
            }
            SmartTagAction::CopyFormula(from) => {
                let at = self.x5g_sheet()?.active;
                let (source, destination) = copy_range(at, from).ok_or("복사할 셀이 없습니다")?;
                self.send_sheet_edit(OfficeEdit::AutoFill { source, destination, kind: AutoFillKind::Default });
                Ok(())
            }
        }
    }
}

impl DesktopApp {
    /// 오류 검사... opens the options dialog. The dialog changes the view only; no change is sent to the workbook.
    pub(in crate::app) fn workbook_error_command(&mut self, id: &str) -> Result<(), String> {
        if id != "workbook.error_check_options" {
            return Err(format!("알 수 없는 오류 검사 명령입니다: {id}"));
        }
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook()).ok_or("통합 문서가 아닙니다")?;
        let grid = self.workbook_grids.get_mut(&active.id).ok_or("셀을 선택해 주세요")?;
        if !grid.error.dialog_open {
            grid.error.saved = Some((grid.error.rules, grid.error.background));
            grid.error.indicator_pick = indicator_choice();
        }
        grid.error.dialog_open = true;
        Ok(())
    }

    /// The 오류 검사 page of Excel 옵션 (수식): the 오류 검사 section with the background switch, the 오류 표시 색 control and
    /// 무시한 오류를 원래대로; then the 오류 검사 규칙 section with the nine rules in two columns; then 확인 and 취소. 확인 keeps the
    /// changes; 취소 and the close button put back the rules and background checking the dialog found. 오류 무시 is not here: it
    /// belongs to a cell's error menu.
    pub(in crate::app) fn draw_error_dialog(&mut self, ctx: &egui::Context) {
        let Some(active) = self.active.as_ref().filter(|a| a.kind.is_workbook()) else { return };
        let Some(grid) = self.workbook_grids.get_mut(&active.id) else { return };
        if !grid.error.dialog_open {
            return;
        }
        let (mut open, mut reset, mut ok, mut cancel) = (true, false, false, false);
        egui::Window::new(crate::i18n::tr(TITLE))
            .collapsible(false)
            .resizable(false)
            // The rules in two columns need about 560 points. Without a minimum the window grew from frame to frame and its buttons
            // were clipped until it settled; with it, the window settles one frame after it opens (egui's first frame is a sizing pass).
            .min_width(580.0)
            .open(&mut open)
            .show(ctx, |ui| {
                // The labels keep their natural width: a wrapping label would widen the auto-sized window on every frame.
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                section_header(ui, GROUP_LABEL);
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.checkbox(&mut grid.error.background, crate::i18n::tr(BACKGROUND_LABEL).as_ref());
                        ui.horizontal(|ui| {
                            ui.label(crate::i18n::tr(INDICATOR_LABEL).as_ref());
                            indicator_dropdown(ui, &mut grid.error.indicator_pick);
                        });
                    });
                    ui.add_space(12.0);
                    reset = ui.button(crate::i18n::tr(RESET_LABEL).as_ref()).clicked();
                });
                ui.add_space(10.0);
                section_header(ui, RULES_HEADING);
                ui.add_space(4.0);
                // Excel lists the rules down the left column, then down the right one (DISPLAY_ORDER).
                let (left, right) = DISPLAY_ORDER.split_at(5);
                let rules = egui::Grid::new("error_check_rules").num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
                    for (row, &index) in left.iter().enumerate() {
                        rule_checkbox(ui, &mut grid.error.rules, index);
                        match right.get(row) {
                            Some(&index) => rule_checkbox(ui, &mut grid.error.rules, index),
                            None => {
                                ui.label("");
                            }
                        }
                        ui.end_row();
                    }
                });
                ui.add_space(10.0);
                // A row as wide as the rules grid, with a fixed height: its size counts toward the auto-sized window. A right-to-left
                // layout over the remaining space did not (its buttons were laid out below the window's bottom edge).
                let width = rules.response.rect.width();
                ui.allocate_ui(egui::vec2(width, 28.0), |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        cancel = ui.button(crate::i18n::tr(CANCEL_LABEL).as_ref()).clicked();
                        ok = ui.button(crate::i18n::tr(OK_LABEL).as_ref()).clicked();
                    });
                });
            });
        if ok || cancel || !open {
            if cancel || !open {
                if let Some((rules, background)) = grid.error.saved {
                    grid.error.rules = rules;
                    grid.error.background = background;
                }
            }
            grid.error.saved = None;
            grid.error.dialog_open = false;
        }
        // 확인 commits the dropdown's pick; 취소 and the close button keep the colour saved when the dialog opened.
        if ok && grid.error.indicator_pick != indicator_choice() {
            set_indicator_choice(grid.error.indicator_pick);
            self.save_error_indicator();
        }
        if reset {
            self.send_sheet_edit(OfficeEdit::ResetIgnoredErrors);
        }
    }

    /// Sends `edit` to the open sheet as one change that allows the intents the edit needs (`Operation::intents`), and reports why
    /// it cannot be sent.
    fn send_sheet_edit(&mut self, edit: OfficeEdit) {
        match self.x5g_sheet().map(|sheet| sheet.object_id.clone()) {
            Ok(object_id) => {
                if let Err(message) = self.x5g_send_needed(&object_id, vec![edit]) {
                    self.set_error(message);
                }
            }
            Err(message) => self.set_error(message),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_support::{Host, Window};
    use designllm_contracts::{ArtifactBody, Intent, Operation};
    use eframe::egui::epaint::Shape;

    /// The object id of the first sheet, as the window's commands address it.
    const SHEET_ID: &str = "1";

    fn set_text(cell: &str, text: &str) -> Operation {
        Operation::EditOfficeObject { object_id: SHEET_ID.into(), edit: OfficeEdit::SetCellText { cell: cell.into(), text: text.into(), confirmed: false } }
    }

    /// The sheets of the artifact as the host holds them now.
    fn host_sheets(host: &mut Host, id: &str) -> Vec<Worksheet> {
        let ArtifactBody::Workbook(sheets) = host.artifact(id).body else { panic!("the artifact is a workbook") };
        sheets
    }

    /// The shapes of the last frame, with the shapes inside a vector shape taken out.
    fn painted(window: &Window) -> Vec<&Shape> {
        fn flatten<'a>(shape: &'a Shape, out: &mut Vec<&'a Shape>) {
            match shape {
                Shape::Vec(shapes) => shapes.iter().for_each(|shape| flatten(shape, out)),
                other => out.push(other),
            }
        }
        let mut out = Vec::new();
        for clipped in &window.shapes {
            flatten(&clipped.shape, &mut out);
        }
        out
    }

    /// The centre of the smart tag button (its warning diamond), when the frame draws one.
    fn smart_tag_button(window: &Window) -> Option<Pos2> {
        painted(window).into_iter().find_map(|shape| match shape {
            Shape::Path(path) if path.fill == WARNING_DIAMOND => {
                let count = path.points.len() as f32;
                Some(Pos2::new(path.points.iter().map(|p| p.x).sum::<f32>() / count, path.points.iter().map(|p| p.y).sum::<f32>() / count))
            }
            _ => None,
        })
    }

    /// A point inside the menu row of `label`, when the frame draws that item.
    fn menu_item_at(window: &Window, label: &str) -> Option<Pos2> {
        painted(window).into_iter().find_map(|shape| match shape {
            Shape::Text(text) if text.galley.text() == label => Some(text.pos + Vec2::new(5.0, text.galley.size().y / 2.0)),
            _ => None,
        })
    }

    const RED: Color32 = Color32::from_rgb(0xFF, 0x00, 0x00);

    /// The lock of the tests that set or read the 오류 표시 색, which is one value per process.
    fn indicator_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The fill of each error triangle the frame draws: a 7-point right triangle at a flagged cell's corner. The dropdown arrow is
    /// a 7-point triangle too, but its legs are not 7 and 7.
    fn triangle_fills(window: &Window) -> Vec<Color32> {
        painted(window)
            .into_iter()
            .filter_map(|shape| match shape {
                Shape::Path(path) if path.points.len() == 3 => {
                    let (across, down) = (path.points[1] - path.points[0], path.points[2] - path.points[0]);
                    ((across - Vec2::new(7.0, 0.0)).length() < 0.01 && (down - Vec2::new(0.0, 7.0)).length() < 0.01).then_some(path.fill)
                }
                _ => None,
            })
            .collect()
    }

    /// How many error triangles the frame draws.
    fn triangles(window: &Window) -> usize {
        triangle_fills(window).len()
    }

    /// The centre of the 오류 표시 색 dropdown bar and the colour it shows (18 by 3 points, `indicator_dropdown`).
    fn indicator_bar(window: &Window) -> Option<(Pos2, Color32)> {
        painted(window).into_iter().find_map(|shape| match shape {
            Shape::Rect(rect) if (rect.rect.size() - Vec2::new(18.0, 3.0)).length() < 0.01 => Some((rect.rect.center(), rect.fill)),
            _ => None,
        })
    }

    /// The centre of the gallery swatch of `colour` the frame draws.
    fn swatch_at(window: &Window, colour: Color32) -> Option<Pos2> {
        painted(window).into_iter().find_map(|shape| match shape {
            Shape::Rect(rect) if rect.fill == colour && (rect.rect.size() - Vec2::splat(GALLERY_SWATCH)).length() < 0.01 => Some(rect.rect.center()),
            _ => None,
        })
    }

    /// Opens the 오류 표시 색 gallery by a click on the dropdown, then draws the frame that shows it.
    fn open_indicator_gallery(window: &mut Window, host: &mut Host) {
        window.draw(host, 1.0);
        let (bar, _) = indicator_bar(window).expect("the 오류 표시 색 dropdown is drawn");
        window.click(host, 1.0, bar, false);
        window.draw(host, 1.0);
    }

    /// Picks `colour` in the open gallery (`None` is 자동), then draws the frame in which the gallery has closed.
    fn pick_indicator(window: &mut Window, host: &mut Host, colour: Option<Color32>) {
        let point = match colour {
            Some(colour) => swatch_at(window, colour).expect("the gallery shows the swatch"),
            None => menu_item_at(window, AUTOMATIC_LABEL).expect("the gallery shows 자동"),
        };
        window.click(host, 1.0, point, false);
        window.draw(host, 1.0);
    }

    /// Clicks the smart tag of the active cell, then the menu item `label`. Each point is where the frame drew it.
    fn click_smart_tag_item(window: &mut Window, host: &mut Host, label: &str) {
        window.draw(host, 1.0);
        let button = smart_tag_button(window).expect("the smart tag button is drawn");
        window.click(host, 1.0, button, false);
        window.draw(host, 1.0);
        let item = menu_item_at(window, label).unwrap_or_else(|| panic!("the menu shows {label:?}"));
        window.click(host, 1.0, item, false);
        window.draw(host, 1.0);
    }

    #[test]
    fn ignore_from_the_smart_tag_reaches_the_host_and_removes_the_triangle() {
        let mut host = Host::start();
        let id = host.create("xlsx", "오류");
        host.apply(&id, vec![set_text("A1", "=1/0")], [Intent::Content].into()).expect("the formula");
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.app.workbook_grids.get_mut(&id).expect("the grid").destination_for_test((1, 1), (1, 1));
        window.draw(&mut host, 1.0);
        assert_eq!(triangles(&window), 1, "A1 is flagged before it is ignored");
        click_smart_tag_item(&mut window, &mut host, "오류 무시");
        let sheets = host_sheets(&mut host, &id);
        assert_eq!(
            sheets[0].ignored_errors,
            vec![designllm_contracts::WorkbookIgnoredError { sqref: "A1".into(), rules: vec!["evalError".into()] }],
            "the host records the ignore for A1"
        );
        assert!(evaluate(&sheets[0], DEFAULT_RULES).is_empty(), "the ignored error is not flagged");
        assert_eq!(triangles(&window), 0, "the triangle is gone");
        assert!(smart_tag_button(&window).is_none(), "the smart tag goes with it");
    }

    #[test]
    fn copy_formula_and_convert_number_from_the_smart_tag_reach_the_host() {
        let mut host = Host::start();
        let id = host.create("xlsx", "수식");
        let edits = vec![set_text("B1", "=A1*2"), set_text("B2", "=A2*3"), set_text("B3", "=A3*2"), set_text("A5", "'123")];
        host.apply(&id, edits, [Intent::Content].into()).expect("the cells");
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.app.workbook_grids.get_mut(&id).expect("the grid").destination_for_test((2, 2), (2, 2));
        click_smart_tag_item(&mut window, &mut host, "위쪽에서 수식 복사");
        let sheets = host_sheets(&mut host, &id);
        assert_eq!(sheets[0].cells.get("B2").map(|cell| cell.input.as_str()), Some("=A2*2"), "B2 takes the formula above it");
        window.app.workbook_grids.get_mut(&id).expect("the grid").destination_for_test((5, 1), (5, 1));
        click_smart_tag_item(&mut window, &mut host, "숫자로 변환");
        let sheets = host_sheets(&mut host, &id);
        assert_eq!(sheets[0].cells.get("A5").map(|cell| cell.input.as_str()), Some("123"), "A5 becomes the number 123");
    }

    /// The text shapes of the last frame, in drawing order, with the point each one is drawn at.
    fn drawn_texts(window: &Window) -> Vec<(String, Pos2)> {
        painted(window)
            .into_iter()
            .filter_map(|shape| match shape {
                Shape::Text(text) => Some((text.galley.text().to_owned(), text.pos)),
                _ => None,
            })
            .collect()
    }

    /// Where the frame draws the text `label` (its first drawing).
    fn text_at(window: &Window, label: &str) -> Pos2 {
        match drawn_texts(window).into_iter().find(|(text, _)| text == label) {
            Some((_, pos)) => pos,
            None => panic!("the frame draws {label:?}; it draws {:?}", drawn_texts(window)),
        }
    }

    /// A workbook with `=1/0` in A1, and the 오류 검사 옵션 dialog opened from the smart tag of A1.
    fn options_dialog_open(host: &mut Host) -> (String, Window) {
        let id = host.create("xlsx", "오류");
        host.apply(&id, vec![set_text("A1", "=1/0")], [Intent::Content].into()).expect("the formula");
        let mut window = Window::open(host, &id);
        window.draw(host, 1.0);
        window.app.workbook_grids.get_mut(&id).expect("the grid").destination_for_test((1, 1), (1, 1));
        click_smart_tag_item(&mut window, host, "오류 검사 옵션...");
        // The dialog's first frame is a sizing pass; the frame after it draws the controls at their places.
        window.draw(host, 1.0);
        (id, window)
    }

    #[test]
    fn the_options_page_has_the_sections_and_the_rules_in_excel_order() {
        let mut host = Host::start();
        let (_, window) = options_dialog_open(&mut host);
        let background = text_at(&window, BACKGROUND_LABEL);
        let indicator = text_at(&window, INDICATOR_LABEL);
        let reset = text_at(&window, RESET_LABEL);
        let heading = text_at(&window, RULES_HEADING);
        let (ok, cancel) = (text_at(&window, OK_LABEL), text_at(&window, CANCEL_LABEL));
        assert!(text_at(&window, GROUP_LABEL).y < background.y, "the 오류 검사 section holds the switch");
        assert!(background.y < indicator.y, "the 오류 표시 색 row is under the switch");
        assert!(reset.x > background.x, "무시한 오류를 원래대로 is beside the switch");
        assert!(heading.y > indicator.y, "the 오류 검사 규칙 section follows the 오류 검사 section");
        // Excel draws the nine rules in two columns: the first five down the left, the other four down the right.
        let left: Vec<Pos2> = DISPLAY_ORDER[..5].iter().map(|&index| text_at(&window, RULES[index].0)).collect();
        let right: Vec<Pos2> = DISPLAY_ORDER[5..].iter().map(|&index| text_at(&window, RULES[index].0)).collect();
        assert!(heading.y < left[0].y, "the rules come below their heading");
        assert!(left.windows(2).all(|pair| pair[0].y < pair[1].y), "the left column runs down");
        for (row, point) in right.iter().enumerate() {
            assert!((point.y - left[row].y).abs() < 2.0, "right-column rule {} shares a row with left-column rule {}", row + 6, row + 1);
            assert!(point.x > left[row].x, "the right column is to the right of the left one");
        }
        assert!(left[4].y < ok.y, "확인 and 취소 come below the rules");
        assert!(ok.x < cancel.x, "확인 is left of 취소");
        assert!(!drawn_texts(&window).iter().any(|(text, _)| text == "오류 무시"), "the options page has no 오류 무시 button");
    }

    #[test]
    fn cancel_puts_back_the_rules_and_the_background_checking_the_dialog_found() {
        let mut host = Host::start();
        let (id, mut window) = options_dialog_open(&mut host);
        let rule = menu_item_at(&window, RULES[DISPLAY_ORDER[0]].0).expect("the first rule");
        window.click(&mut host, 1.0, rule, false);
        window.draw(&mut host, 1.0);
        let switch = menu_item_at(&window, BACKGROUND_LABEL).expect("the switch");
        window.click(&mut host, 1.0, switch, false);
        window.draw(&mut host, 1.0);
        let grid = window.app.workbook_grids.get(&id).expect("the grid");
        assert_eq!((grid.error.rules & 1, grid.error.background), (0, false), "the rule and the switch are changed");
        let cancel = menu_item_at(&window, CANCEL_LABEL).expect("취소");
        window.click(&mut host, 1.0, cancel, false);
        window.draw(&mut host, 1.0);
        let grid = window.app.workbook_grids.get(&id).expect("the grid");
        assert!(!grid.error.dialog_open, "취소 closes the dialog");
        assert_eq!((grid.error.rules, grid.error.background), (DEFAULT_RULES, true), "취소 puts the rules and the switch back");
    }

    #[test]
    fn ok_keeps_the_changes_and_a_later_cancel_does_not_undo_them() {
        let _lock = indicator_lock();
        let mut host = Host::start();
        let (id, mut window) = options_dialog_open(&mut host);
        let rule = menu_item_at(&window, RULES[DISPLAY_ORDER[0]].0).expect("the first rule");
        window.click(&mut host, 1.0, rule, false);
        window.draw(&mut host, 1.0);
        let ok = menu_item_at(&window, OK_LABEL).expect("확인");
        window.click(&mut host, 1.0, ok, false);
        window.draw(&mut host, 1.0);
        assert!(!window.app.workbook_grids.get(&id).expect("the grid").error.dialog_open, "확인 closes the dialog");
        window.app.workbook_error_command("workbook.error_check_options").expect("the options dialog opens again");
        window.draw(&mut host, 1.0);
        let cancel = menu_item_at(&window, CANCEL_LABEL).expect("취소");
        window.click(&mut host, 1.0, cancel, false);
        window.draw(&mut host, 1.0);
        let grid = window.app.workbook_grids.get(&id).expect("the grid");
        assert_eq!(grid.error.rules & 1, 0, "the rule that 확인 switched off stays off");
    }

    #[test]
    fn the_automatic_triangle_is_excel_green() {
        let _lock = indicator_lock();
        set_indicator_choice(None);
        let mut host = Host::start();
        let (_, window) = options_dialog_open(&mut host);
        assert_eq!(triangle_fills(&window), vec![Color32::from_rgb(0x00, 0x80, 0x00)], "A1 is drawn in 자동, Excel's green #008000");
        assert_eq!(indicator_bar(&window).map(|(_, colour)| colour), Some(AUTOMATIC_TRIANGLE), "the dropdown shows 자동");
    }

    #[test]
    fn a_colour_picked_in_the_gallery_draws_the_triangles_after_ok() {
        let _lock = indicator_lock();
        set_indicator_choice(None);
        let mut host = Host::start();
        let (id, mut window) = options_dialog_open(&mut host);
        open_indicator_gallery(&mut window, &mut host);
        pick_indicator(&mut window, &mut host, Some(RED));
        assert_eq!(indicator_bar(&window).map(|(_, colour)| colour), Some(RED), "the dropdown shows the pick");
        assert_eq!(indicator_choice(), None, "the pick is a draft until 확인");
        assert_eq!(triangle_fills(&window), vec![AUTOMATIC_TRIANGLE], "the sheet keeps its colour until 확인");
        let ok = menu_item_at(&window, OK_LABEL).expect("확인");
        window.click(&mut host, 1.0, ok, false);
        window.draw(&mut host, 1.0);
        assert_eq!(indicator_choice(), Some(RED), "확인 applies the pick");
        assert_eq!(triangle_fills(&window), vec![RED], "the triangle is drawn in the picked colour");
        assert!(!window.app.workbook_grids.get(&id).expect("the grid").error.dialog_open, "확인 closes the dialog");
        set_indicator_choice(None);
    }

    #[test]
    fn cancel_keeps_the_colour_saved_when_the_dialog_opened() {
        let _lock = indicator_lock();
        let lime = Color32::from_rgb(0x00, 0xFF, 0x00);
        set_indicator_choice(Some(lime));
        let mut host = Host::start();
        let (id, mut window) = options_dialog_open(&mut host);
        assert_eq!(indicator_bar(&window).map(|(_, colour)| colour), Some(lime), "the dialog starts from the saved colour");
        open_indicator_gallery(&mut window, &mut host);
        pick_indicator(&mut window, &mut host, Some(RED));
        let cancel = menu_item_at(&window, CANCEL_LABEL).expect("취소");
        window.click(&mut host, 1.0, cancel, false);
        window.draw(&mut host, 1.0);
        assert!(!window.app.workbook_grids.get(&id).expect("the grid").error.dialog_open, "취소 closes the dialog");
        assert_eq!(indicator_choice(), Some(lime), "취소 keeps the saved colour");
        assert_eq!(triangle_fills(&window), vec![lime], "the triangle keeps it");
        window.app.workbook_error_command("workbook.error_check_options").expect("the options dialog opens again");
        window.draw(&mut host, 1.0);
        assert_eq!(indicator_bar(&window).map(|(_, colour)| colour), Some(lime), "the next opening starts from the saved colour again");
        set_indicator_choice(None);
    }

    #[test]
    fn picking_automatic_restores_the_green_triangle() {
        let _lock = indicator_lock();
        set_indicator_choice(Some(RED));
        let mut host = Host::start();
        let (_, mut window) = options_dialog_open(&mut host);
        open_indicator_gallery(&mut window, &mut host);
        pick_indicator(&mut window, &mut host, None);
        let ok = menu_item_at(&window, OK_LABEL).expect("확인");
        window.click(&mut host, 1.0, ok, false);
        window.draw(&mut host, 1.0);
        assert_eq!(indicator_choice(), None, "자동 is the automatic colour again");
        assert_eq!(triangle_fills(&window), vec![Color32::from_rgb(0x00, 0x80, 0x00)], "the triangle is Excel's green");
        set_indicator_choice(None);
    }

    #[test]
    fn the_indicator_setting_is_a_hex_colour_or_automatic() {
        let _lock = indicator_lock();
        set_indicator_choice(Some(Color32::from_rgb(0x12, 0xAB, 0xEF)));
        assert_eq!(indicator_setting(), "#12ABEF");
        load_indicator_setting("#00FF00");
        assert_eq!(indicator_choice(), Some(Color32::from_rgb(0x00, 0xFF, 0x00)));
        for text in ["", "00FF00", "#00FF0", "#GG0000", "#+00FF0"] {
            load_indicator_setting(text);
            assert_eq!(indicator_choice(), None, "{text:?} is automatic");
        }
        set_indicator_choice(None);
        assert_eq!(indicator_setting(), "");
    }

    #[test]
    fn the_evaluate_item_opens_the_evaluate_formula_dialog_of_the_cell() {
        let mut host = Host::start();
        let id = host.create("xlsx", "오류");
        host.apply(&id, vec![set_text("A1", "=1/0")], [Intent::Content].into()).expect("the formula");
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.app.workbook_grids.get_mut(&id).expect("the grid").destination_for_test((1, 1), (1, 1));
        click_smart_tag_item(&mut window, &mut host, "계산 단계 표시...");
        assert!(window.app.workbook_grids.get(&id).expect("the grid").evaluate.is_some(), "the formula of A1 is open in the evaluate dialog");
        assert!(drawn_texts(&window).iter().any(|(text, _)| text == evaluate::TITLE), "the 수식 계산 dialog is drawn");
    }

    #[test]
    fn the_edit_in_formula_bar_item_focuses_the_formula_bar_with_the_caret_at_the_end() {
        let mut host = Host::start();
        let id = host.create("xlsx", "오류");
        host.apply(&id, vec![set_text("A1", "=1/0")], [Intent::Content].into()).expect("the formula");
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        {
            let grid = window.app.workbook_grids.get_mut(&id).expect("the grid");
            grid.destination_for_test((1, 1), (1, 1));
            grid.set_formula_for_test("=1/0");
        }
        window.draw(&mut host, 1.0);
        click_smart_tag_item(&mut window, &mut host, "수식 입력줄에서 편집");
        let grid = window.app.workbook_grids.get(&id).expect("the grid");
        assert!(grid.editing, "the formula bar has the keyboard focus");
        assert_eq!(grid.formula_cursor, Some((4, 4)), "the caret is at the end of =1/0");
    }
}
