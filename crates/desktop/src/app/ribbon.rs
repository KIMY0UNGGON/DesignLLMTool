use super::*;
pub(super) mod widgets;
mod slides;
mod docx;
mod docx_tabs;
mod hangul;
mod hangul_tabs;
pub(super) use docx::{docx_characters, word_at as docx_word_at};
pub(super) use docx_tabs::{dialog_open, open_native_dialog, open_split_dialog, NativeDialog};
pub(super) use hangul::{RibbonFocus, FIRST_LINE_MM};
pub(super) use widgets::east_asian_font;
mod workbook_page;
mod workbook_data;
mod workbook_review;
mod workbook_formulas;
mod x5g;
mod table_design;
mod pivot_tools;
mod docx_table_layout;
#[cfg(test)]
mod tests;
use crate::{theme, widgets as app_widgets};
use egui::{Frame, Margin, TopBottomPanel};

// Collapse whole groups from the right, leaving the remaining groups in their original order.
fn collapsed_groups(available: f32, widths: &[f32], compact: f32) -> Vec<bool> {
    let mut collapsed = vec![false; widths.len()];
    let mut used: f32 = widths.iter().sum();
    for i in (0..widths.len()).rev() {
        if used <= available { break; }
        collapsed[i] = true;
        used -= (widths[i] - compact).max(0.0);
    }
    collapsed
}

/// Draws one ribbon group and returns the width it took (expanded or collapsed to its menu button).
fn ribbon_group(ui: &mut Ui, p: &theme::Palette, label: &str, collapsed: bool, mut contents: impl FnMut(&mut Ui)) -> f32 {
    let width = ui
        .scope(|ui| {
            if collapsed {
                ui.menu_button(crate::i18n::tr(label), |ui| {
                    contents(ui);
                });
            } else {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| contents(ui));
                    ui.add_space(2.0);
                    ui.label(egui::RichText::new(crate::i18n::tr(label)).small().color(p.ink_3));
                });
            }
        })
        .response
        .rect
        .width();
    ui.separator();
    width
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tab {
    Home,
    Insert,
    Design,
    PageLayout,
    References,
    Formulas,
    Data,
    Review,
    View,
    WordTable,
    TableDesign,
    PivotAnalyze,
    PivotDesign,
}

impl Tab {
    pub(super) fn id(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Insert => "insert",
            Self::Design => "design",
            Self::PageLayout => "page_layout",
            Self::References => "references",
            Self::Formulas => "formulas",
            Self::Data => "data",
            Self::Review => "review",
            Self::View => "view",
            Self::WordTable => "word_table",
            Self::TableDesign => "table_design",
            Self::PivotAnalyze => "pivot_analyze",
            Self::PivotDesign => "pivot_design",
        }
    }

    pub(super) fn parse(value: &str) -> Result<Self, String> {
        match value {
            "home" => Ok(Self::Home),
            "insert" => Ok(Self::Insert),
            "design" => Ok(Self::Design),
            "page_layout" => Ok(Self::PageLayout),
            "references" => Ok(Self::References),
            "formulas" => Ok(Self::Formulas),
            "data" => Ok(Self::Data),
            "review" => Ok(Self::Review),
            "view" => Ok(Self::View),
            "word_table" => Ok(Self::WordTable),
            "table_design" => Ok(Self::TableDesign),
            "pivot_analyze" => Ok(Self::PivotAnalyze),
            "pivot_design" => Ok(Self::PivotDesign),
            _ => Err("알 수 없는 리본 탭입니다".into()),
        }
    }

    /// Whether a work of `kind` has the tab (the table and pivot tabs also need the active cell in a table).
    pub(super) fn offered(self, kind: ArtifactKind) -> bool {
        let word = kind == ArtifactKind::Docx;
        let hangul = matches!(kind, ArtifactKind::Hwp | ArtifactKind::Hwpx);
        match self {
            Self::Home | Self::View => true,
            Self::Insert => kind != ArtifactKind::WebCode,
            Self::Design | Self::References => word,
            Self::WordTable => word || hangul,
            Self::PageLayout => word || hangul || kind.is_workbook(),
            Self::Review => word || kind.is_workbook(),
            Self::Formulas | Self::Data | Self::TableDesign | Self::PivotAnalyze | Self::PivotDesign => kind.is_workbook(),
        }
    }
}

impl DesktopApp {
    pub(super) fn draw_ribbon(&mut self, ctx: &Context, palette: &theme::Palette) {
        let Some(kind) = self.active.as_ref().map(|a| a.kind) else { return };
        let band = theme::band(ctx);
        let ribbon = theme::ribbon_tones(*palette, band);
        let panel = TopBottomPanel::top("editor-ribbon")
            .exact_height(155.0)
            .show_separator_line(false)
            // The frame is the strip colour; the tab row's band colour is painted behind the tabs once their height is known.
            .frame(Frame::new().fill(band.strip).inner_margin(Margin::symmetric(12, 3)))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(theme::GROUP_GAP, 3.0);
                let outer = ui.max_rect().expand2(egui::vec2(12.0, 3.0));
                let behind_tabs = ui.painter().add(egui::Shape::Noop);
                let in_table = self.x5g_sheet().is_ok_and(|sheet| crate::app::workbook::table_tools::table_at(sheet.data, sheet.active).is_some());
                let in_pivot = self.in_pivot_table();
                let in_word_table = self.word_table_cells().is_some();
                let mut tab = self.view_ref().ribbon_tab;
                if tab == Tab::TableDesign && !in_table {
                    tab = Tab::Home;
                }
                if tab == Tab::WordTable && !in_word_table {
                    tab = Tab::Home;
                }
                if matches!(tab, Tab::PivotAnalyze | Tab::PivotDesign) && !in_pivot {
                    tab = Tab::Home;
                }
                if !tab.offered(kind) {
                    tab = Tab::Home;
                }
                ui.data_mut(|data| data.insert_temp(egui::Id::new("ribbon-kind"), kind));
                let word = kind == ArtifactKind::Docx;
                let hangul = matches!(kind, ArtifactKind::Hwp | ArtifactKind::Hwpx);
                let (page_label, page_record) = match (word, hangul) {
                    (true, _) => ("레이아웃", "리본 레이아웃"),
                    (_, true) => ("쪽", "리본 쪽"),
                    _ => ("페이지 레이아웃", "리본 페이지 레이아웃"),
                };
                let mut selected = None;
                let row = ui.horizontal(|ui| {
                    ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
                        node.set_role(egui::accesskit::Role::TabList);
                        node.set_label(crate::i18n::tr("리본").as_ref());
                    });
                    // Word's order is 홈, 삽입, 디자인, 레이아웃, 참조, 검토, 보기; Excel's is 홈, 삽입, 페이지 레이아웃, 수식, 데이터,
                    // 검토, 보기. HWP and HWPX call 삽입 입력 and the page tab 쪽, as Hangul does. Each kind shows the tabs it offers, in this one order.
                    for (next, label, record) in [
                        (Tab::Home, "홈", "리본 홈"),
                        (Tab::Insert, if hangul { docx_tabs::word_label("입력", "Insert") } else { "삽입" }, "리본 삽입"),
                        (Tab::Design, "디자인", "리본 디자인"),
                        (Tab::PageLayout, page_label, page_record),
                        (Tab::References, "참조", "리본 참조"),
                        (Tab::Formulas, docx_tabs::word_label("수식", "Formulas"), "리본 수식"),
                        (Tab::Data, "데이터", "리본 데이터"),
                        (Tab::Review, "검토", "리본 검토"),
                        (Tab::View, "보기", "리본 보기"),
                        (Tab::WordTable, "표 레이아웃", "리본 표 레이아웃"),
                        (Tab::TableDesign, "표 디자인", "리본 표 디자인"),
                        (Tab::PivotAnalyze, "피벗 분석", "리본 피벗 분석"),
                        (Tab::PivotDesign, "피벗 디자인", "리본 피벗 디자인"),
                    ] {
                        if !next.offered(kind) {
                            continue;
                        }
                        if next == Tab::TableDesign && !in_table {
                            continue;
                        }
                        if next == Tab::WordTable && !in_word_table {
                            continue;
                        }
                        if matches!(next, Tab::PivotAnalyze | Tab::PivotDesign) && !in_pivot {
                            continue;
                        }
                        let response = widgets::ribbon_tab(ui, label, next == tab, record);
                        if next == tab {
                            selected = Some(response.rect);
                        }
                        if response.clicked() {
                            self.invoke_ui("nav.ribbon_tab", json!({"tab":next.id()}));
                            tab = self.view_ref().ribbon_tab;
                        }
                    }
                }).response.rect;
                // The band runs edge to edge down to the bottom of the tabs; the selected tab has the strip colour, so it joins the strip.
                ui.painter().set(behind_tabs, egui::Shape::rect_filled(egui::Rect::from_min_max(outer.left_top(), egui::pos2(outer.right(), row.bottom())), egui::CornerRadius::ZERO, band.tabs));
                // The border: the strip's outline, open under the selected tab, whose own outline joins it (Office's tab and strip).
                let stroke = egui::Stroke::new(theme::hairline(ui.ctx()), band.separator);
                let half = stroke.width / 2.0;
                let strip = egui::Rect::from_min_max(egui::pos2(outer.left() + half, row.bottom()), egui::pos2(outer.right() - half, outer.bottom() - half));
                let painter = ui.painter().clone();
                match selected {
                    Some(on) => {
                        painter.hline(strip.left()..=on.left(), strip.top(), stroke);
                        painter.hline(on.right()..=strip.right(), strip.top(), stroke);
                        painter.vline(on.left(), on.top()..=strip.top(), stroke);
                        painter.vline(on.right(), on.top()..=strip.top(), stroke);
                        painter.hline(on.left()..=on.right(), on.top(), stroke);
                    }
                    None => {
                        painter.hline(strip.x_range(), strip.top(), stroke);
                    }
                }
                painter.vline(strip.left(), strip.y_range(), stroke);
                painter.vline(strip.right(), strip.y_range(), stroke);
                // The dividers that `ui.separator()` draws between the groups take the border colour too.
                ui.visuals_mut().widgets.noninteractive.bg_stroke.color = band.separator;
                let available = ui.available_width();
                egui::ScrollArea::horizontal().id_salt(("ribbon-tools", tab.id())).auto_shrink([false, true]).show(ui, |ui| {
                    ui.horizontal_top(|ui| match tab {
                        Tab::Home => self.ribbon_home(ui, &ribbon, kind, available),
                        Tab::Insert if word => self.docx_insert(ui, &ribbon, available),
                        Tab::Insert => {
                            self.ribbon_insert(ui, &ribbon, kind, available);
                            if hangul { self.hangul_insert(ui, available); }
                        }
                        Tab::Design => self.docx_design(ui, &ribbon, available),
                        Tab::PageLayout if word => self.docx_layout(ui, &ribbon, available),
                        Tab::PageLayout if hangul => self.hangul_page(ui, available),
                        Tab::PageLayout => self.ribbon_page_layout(ui, available),
                        Tab::References => self.docx_references(ui, &ribbon, available),
                        Tab::Formulas => self.ribbon_formulas(ui, available),
                        Tab::Data => self.ribbon_data(ui, available),
                        Tab::Review if word => self.docx_review(ui, &ribbon, available),
                        Tab::Review => self.ribbon_review(ui, available),
                        Tab::View if word => self.docx_view(ui, &ribbon, available),
                        Tab::View => self.ribbon_view(ui, &ribbon, kind, available),
                        Tab::WordTable if hangul => self.hangul_table(ui, available),
                        Tab::WordTable => self.docx_table_layout(ui, &ribbon, available),
                        Tab::TableDesign => self.ribbon_table_design(ui, palette, available),
                        Tab::PivotAnalyze => self.ribbon_pivot_analyze(ui, palette),
                        Tab::PivotDesign => self.ribbon_pivot_design(ui, palette, available),
                    });
                });
            });
        let rect = panel.response.rect;
        ctx.layer_painter(egui::LayerId::background()).hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            egui::Stroke::new(theme::hairline(ctx), band.separator),
        );
    }

    fn ribbon_command(&mut self, ui: &mut Ui, p: &theme::Palette, id: &str, icon: &str, enabled: bool) {
        let Some(spec) = crate::commands::find(id) else { return };
        let usable = enabled && self.command_enabled_for_current_kind(id);
        let response =
            ui.add_enabled_ui(usable, |ui| app_widgets::labeled_button(ui, p, Some(icon), spec.label, false)).inner;
            if !usable { app_widgets::disabled_reason(&response, &crate::i18n::tr("현재 작업물에서는 사용할 수 없는 명령입니다")); }
        if response.on_hover_text(crate::i18n::tr(&super::chrome::tooltip_for(id))).clicked() {
            match id {
                "edit.undo" | "edit.redo" => self.ui_history(ui.ctx(), id == "edit.redo"),
                _ => self.invoke_ui(id, json!({})),
            }
        }
    }

    fn ribbon_ready(&self) -> bool {
        self.artifact.as_ref().zip(self.context.as_ref()).is_some_and(|(a, c)| {
            self.active.as_ref().is_some_and(|item| item.id == a.id && item.revision == a.revision)
                && c.artifact_id == a.id
                && c.revision == a.revision
        })
    }

    fn ribbon_home(&mut self, ui: &mut Ui, p: &theme::Palette, kind: ArtifactKind, available: f32) {
        let ready = self.ribbon_ready();
        if kind.is_workbook() {
            self.workbook_home(ui, p, available, ready);
            return;
        }
        if kind == ArtifactKind::Slides {
            self.slides_home(ui, p, available, ready);
            return;
        }
        if kind == ArtifactKind::Docx {
            self.docx_home(ui, p, available, ready);
            return;
        }
        if matches!(kind, ArtifactKind::Hwp | ArtifactKind::Hwpx) {
            self.hangul_home(ui, p, kind, available, ready);
            return;
        }
        let has_style = matches!(
            kind,
            ArtifactKind::Docx | ArtifactKind::Hwp | ArtifactKind::Hwpx | ArtifactKind::Slides | ArtifactKind::Canvas
        );
        let office = super::office_objects::label(kind);
        let mut widths = vec![205.0, 220.0];
        if has_style { widths.push(165.0); }
        if office.is_some() { widths.push(180.0); }
        let collapsed = collapsed_groups(available, &widths, 90.0);
        let mut index = 0;
        ribbon_group(ui, p, "파일", collapsed[index], |ui| {
            self.ribbon_command(ui, p, "nav.open_file", "open", true);
            self.ribbon_command(ui, p, "file.save", "save", ready && self.feature_write_supported(Feature::NativeRoundtrip));
        });
        index += 1;
        ribbon_group(ui, p, "편집", collapsed[index], |ui| {
            self.ribbon_command(ui, p, "edit.undo", "undo", ready);
            self.ribbon_command(ui, p, "edit.redo", "redo", ready);
        });
        index += 1;
        if has_style {
            ribbon_group(ui, p, "글꼴", collapsed[index], |ui| self.ribbon_text_style(ui, p, kind, ready));
            index += 1;
        }
        if let Some(label) = office {
            ribbon_group(ui, p, "개체", collapsed[index], |ui| {
                if ui.add_enabled_ui(ready, |ui| app_widgets::labeled_button(ui, p, Some("data-sheet"), label, false)).inner.clicked() {
                    self.open_office_editor();
                }
            });
        }
    }

    fn workbook_home(&mut self, ui: &mut Ui, p: &theme::Palette, available: f32, ready: bool) {
        use widgets::{RibbonGroup, SplitAction};
        let widths_id = Id::new("workbook-ribbon-widths");
        let mut widths = ui.ctx().data(|data| data.get_temp::<[f32; 8]>(widths_id)).unwrap_or([180.0, 100.0, 260.0, 290.0, 200.0, 120.0, 170.0, 150.0]);
        let previous_widths = widths;
        let compact = if crate::i18n::language() == crate::i18n::Language::English { 90.0 } else { 68.0 };
        let collapsed = collapsed_groups(available, &widths, compact);
        #[cfg(test)]
        ui.ctx().data_mut(|data| data.remove::<Vec<(egui::Rect, egui::Rect)>>(Id::new("workbook-ribbon-groups-test")));
        let clip_ready = ready && self.x5g_cells_ready();
        let paste_ready = clip_ready && self.workbook_has_clip();
        let mut clipboard = |ui: &mut Ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(paste_ready, |ui| {
                    if let Some(action) = widgets::large_split_button(ui, "paste-style", "붙여넣기", &["붙여넣기", "값 붙여넣기", "서식 붙여넣기"]) {
                        let command = match action { SplitAction::Main | SplitAction::Menu(0) => "workbook.paste", SplitAction::Menu(1) => "workbook.paste_values", _ => "workbook.paste_formats" };
                        self.invoke_ui(command, json!({}));
                    }
                });
                ui.add_enabled_ui(clip_ready, |ui| ui.vertical(|ui| {
                    if widgets::small_button(ui, "cut", "잘라내기", false).clicked() { self.invoke_ui("workbook.cut", json!({})); }
                    if widgets::small_button(ui, "duplicate", "복사", false).clicked() { self.invoke_ui("workbook.copy", json!({})); }
                    self.x5g_painter_button(ui, clip_ready);
                }));
            });
        };
        if collapsed[0] { ui.menu_button(crate::i18n::tr("클립보드"), |ui| clipboard(ui)); }
        else { widths[0] = RibbonGroup { label: &crate::i18n::tr("클립보드") }.show(ui, |ui| clipboard(ui)).response.rect.width() + 8.0; }
        let mut undo = |ui: &mut Ui| {
            ui.vertical(|ui| {
                self.ribbon_command(ui, p, "edit.undo", "undo", ready);
                self.ribbon_command(ui, p, "edit.redo", "redo", ready);
            });
        };
        if collapsed[1] { ui.menu_button(crate::i18n::tr("실행 취소"), |ui| undo(ui)); }
        else { widths[1] = RibbonGroup { label: &crate::i18n::tr("실행 취소") }.show(ui, |ui| undo(ui)).response.rect.width() + 8.0; }
        if collapsed[2] { ui.menu_button(crate::i18n::tr("글꼴"), |ui| self.workbook_font_group(ui, ready)); }
        else { widths[2] = RibbonGroup { label: &crate::i18n::tr("글꼴") }.show(ui, |ui| self.workbook_font_group(ui, ready)).response.rect.width() + 8.0; }
        if collapsed[3] { ui.menu_button(crate::i18n::tr("맞춤"), |ui| self.workbook_alignment_group(ui, ready)); }
        else { widths[3] = RibbonGroup { label: &crate::i18n::tr("맞춤") }.show(ui, |ui| self.workbook_alignment_group(ui, ready)).response.rect.width() + 8.0; }
        if collapsed[4] { ui.menu_button(crate::i18n::tr("표시 형식"), |ui| self.workbook_number_group(ui, ready)); }
        else { widths[4] = RibbonGroup { label: &crate::i18n::tr("표시 형식") }.show(ui, |ui| self.workbook_number_group(ui, ready)).response.rect.width() + 8.0; }
        let style_enabled = ready && self.x5g_cells_ready();
        // One icon button (24 px, tooltip 조건부 서식) keeps the 스타일 group narrow, so 맞춤 stays expanded at 1280 px.
        let mut style = |ui: &mut Ui| {
            self.x5g_style_buttons(ui, style_enabled);
            ui.add_enabled_ui(style_enabled, |ui| {
                let button = widgets::icon_button(ui, "layout-grid", "조건부 서식", None);
                egui::Popup::menu(&button).show(|ui| {
                    if ui.button(crate::i18n::tr("새 규칙…")).clicked() { self.invoke_ui("workbook.cf_new", json!({})); }
                    if ui.button(crate::i18n::tr("규칙 관리…")).clicked() { self.invoke_ui("workbook.cf_manage", json!({})); }
                    if ui.button(crate::i18n::tr("선택 영역의 규칙 지우기")).clicked() { self.invoke_ui("workbook.cf_clear", json!({})); }
                    ui.separator();
                    for (label, preset) in [("데이터 막대", 8), ("색조", 7), ("중복 값", 5)] {
                        if ui.button(crate::i18n::tr(label)).clicked() {
                            self.invoke_ui("workbook.cf_add", json!({"rule": super::workbook::conditional::preset_rule(preset)}));
                        }
                    }
                });
            });
        };
        if collapsed[5] { ui.menu_button(crate::i18n::tr("스타일"), |ui| style(ui)); }
        else { widths[5] = RibbonGroup { label: &crate::i18n::tr("스타일") }.show(ui, |ui| style(ui)).response.rect.width() + 8.0; }
        let enabled = ready && self.x5g_cells_ready();
        let mut cells = |ui: &mut Ui| {
            ui.add_enabled_ui(enabled, |ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        for (label, icon, commands, items) in [
                            ("삽입", "add", ["workbook.insert_rows", "workbook.insert_columns", "workbook.insert_cells_right", "workbook.insert_cells_down"], ["시트 행", "시트 열", "셀 오른쪽으로 밀기", "셀 아래로 밀기"]),
                            ("삭제", "delete", ["workbook.delete_rows", "workbook.delete_columns", "workbook.delete_cells_left", "workbook.delete_cells_up"], ["시트 행", "시트 열", "셀 왼쪽으로 밀기", "셀 위로 밀기"]),
                        ] {
                            if let Some(action) = widgets::split_button(ui, icon, label, false, &items) {
                                let index = match action { SplitAction::Main => 0, SplitAction::Menu(index) => index };
                                self.invoke_ui(commands[index], json!({}));
                            }
                        }
                    });
                    let format = ui.menu_button(crate::i18n::tr("서식"), |ui| {
                        for (label, command) in [("행 높이…", "workbook.row_height"), ("열 너비…", "workbook.column_width")] {
                            if ui.button(crate::i18n::tr(label)).clicked() {
                                let state = (command.to_owned(), self.active.as_ref().map(|a| a.id.clone()).unwrap_or_default(), self.workbook_selection_key(), String::new());
                                ui.ctx().data_mut(|data| data.insert_temp(Id::new("workbook-dimension-dialog"), state));
                                ui.close();
                            }
                        }
                        ui.separator();
                        for (label, command) in [("행 숨기기", "workbook.hide_rows"), ("행 숨기기 취소", "workbook.unhide_rows"), ("열 숨기기", "workbook.hide_columns"), ("열 숨기기 취소", "workbook.unhide_columns")] {
                            if ui.button(crate::i18n::tr(label)).clicked() {
                                self.invoke_ui(command, json!({}));
                                ui.close();
                            }
                        }
                    });
                    crate::ui_record::note(ui, "서식", &format.response);
                });
            });
        };
        if collapsed[6] { ui.menu_button(crate::i18n::tr("셀"), |ui| cells(ui)); }
        else { widths[6] = RibbonGroup { label: &crate::i18n::tr("셀") }.show(ui, |ui| cells(ui)).response.rect.width() + 8.0; }
        let mut editing = |ui: &mut Ui| {
            self.x5g_find_menu(ui, enabled);
            ui.add_enabled_ui(enabled, |ui| {
                ui.vertical(|ui| {
                    if let Some(action) = widgets::split_button(ui, "add", "자동 합계", false, &["합계", "평균", "숫자 개수", "최대값", "최소값"]) {
                        let command = match action { SplitAction::Main | SplitAction::Menu(0) => "workbook.sum", SplitAction::Menu(1) => "workbook.average", SplitAction::Menu(2) => "workbook.count", SplitAction::Menu(3) => "workbook.max", _ => "workbook.min" };
                        self.invoke_ui(command, json!({}));
                    }
                    if let Some(action) = widgets::split_button(ui, "delete", "지우기", false, &["모두 지우기", "서식 지우기", "내용 지우기"]) {
                        let command = match action { SplitAction::Menu(0) => "workbook.clear_all", SplitAction::Menu(1) => "workbook.clear_formats", _ => "workbook.clear_contents" };
                        self.invoke_ui(command, json!({}));
                    }
                    let sort_label = if crate::i18n::language() == crate::i18n::Language::English { "Sort" } else { "정렬" };
                    if let Some(action) = widgets::split_button(ui, "content:sort", sort_label, false, &["오름차순 정렬", "내림차순 정렬"]) {
                        self.invoke_ui(if action == SplitAction::Menu(1) { "workbook.sort_descending" } else { "workbook.sort_ascending" }, json!({}));
                    }
                    ui.horizontal(|ui| {
                        if let Some(action) = widgets::split_button(ui, "lock", crate::i18n::tr("틀 고정").as_ref(), false, &["틀 고정", "첫 행 고정", "첫 열 고정", "틀 고정 취소"]) {
                            let command = match action { SplitAction::Main | SplitAction::Menu(0) => "workbook.freeze_panes", SplitAction::Menu(1) => "workbook.freeze_top_row", SplitAction::Menu(2) => "workbook.freeze_first_column", _ => "workbook.unfreeze" };
                            self.invoke_ui(command, json!({}));
                        }
                        if widgets::button(ui, "content:filter", crate::i18n::tr("필터").as_ref(), Some(self.workbook_filter_on()), false).clicked() {
                            self.invoke_ui("workbook.filter_toggle", json!({}));
                        }
                    });
                });
            });
        };
        if collapsed[7] { ui.menu_button(crate::i18n::tr("편집"), |ui| editing(ui)); }
        else { widths[7] = RibbonGroup { label: &crate::i18n::tr("편집") }.show(ui, |ui| editing(ui)).response.rect.width() + 8.0; }
        ui.ctx().data_mut(|data| data.insert_temp(widths_id, widths));
        if widths != previous_widths { ui.ctx().request_repaint(); }
        let dialog_id = Id::new("workbook-dimension-dialog");
        let dialog = ui.ctx().data(|data| data.get_temp::<(String, String, Option<(usize, u32, u32, u32, u32, u64)>, String)>(dialog_id));
        if let Some((command, artifact, selection, mut value)) = dialog {
            let valid_selection = self.active.as_ref().is_some_and(|a| a.id == artifact) && self.workbook_selection_key() == selection && self.x5g_cells_ready();
            let mut open = true;
            let mut submit = false;
            egui::Window::new(crate::i18n::tr(if command == "workbook.row_height" { "행 높이…" } else { "열 너비…" }))
                .id(dialog_id).collapsible(false).resizable(false).open(&mut open).show(ui.ctx(), |ui| {
                    ui.add(egui::TextEdit::singleline(&mut value).desired_width(100.0));
                    let max = if command == "workbook.row_height" { 409.0 } else { 255.0 };
                    let valid = value.parse::<f64>().ok().is_some_and(|v| v.is_finite() && (0.0..=max).contains(&v));
                    if ui.add_enabled(valid && valid_selection, egui::Button::new(crate::i18n::tr("확인"))).clicked() { submit = true; }
                });
            if submit { self.invoke_ui(&command, json!({"value": value.parse::<f64>().unwrap()})); }
            ui.ctx().data_mut(|data| if open && !submit && valid_selection { data.insert_temp(dialog_id, (command, artifact, selection, value)); } else { data.remove::<(String, String, Option<(usize, u32, u32, u32, u32, u64)>, String)>(dialog_id); });
        }
    }

    fn workbook_number_group(&mut self, ui: &mut Ui, ready: bool) {
        let category = self.workbook_number_category();
        ui.add_enabled_ui(ready && self.x5g_cells_ready(), |ui| {
            ui.vertical(|ui| {
                let selected = super::workbook::NUMBER_FORMATS.iter().find(|(id, _, _)| *id == category).unwrap().1;
                let combo = egui::ComboBox::from_id_salt("workbook-number-format").width(155.0).selected_text(crate::i18n::tr(selected)).show_ui(ui, |ui| {
                    for (id, label, _) in super::workbook::NUMBER_FORMATS {
                        if ui.selectable_label(id == category, crate::i18n::tr(label)).clicked() {
                            self.invoke_ui("workbook.number_format", json!({"value":id}));
                        }
                    }
                });
                crate::ui_record::note(ui, "표시 형식", &combo.response);
                ui.horizontal(|ui| {
                    for (text, label, command) in [("%", "백분율 스타일", "workbook.percent_style"), (",", "쉼표 스타일", "workbook.comma_style"), (".0→.00", "자릿수 늘림", "workbook.decimal_increase"), (".00→.0", "자릿수 줄임", "workbook.decimal_decrease")] {
                        let response = ui.button(text).on_hover_text(crate::i18n::tr(label));
                        crate::ui_record::note(ui, label, &response);
                        if response.clicked() { self.invoke_ui(command, json!({})); }
                    }
                });
            });
        });
    }

    fn workbook_font_group(&mut self, ui: &mut Ui, ready: bool) {
        let Some((family, size, bold, italic, underline, strike)) = self.workbook_active_font() else { return };
        let key = Id::new(("workbook-font-input", self.active.as_ref().map(|a| &a.id), self.workbook_selection_key()));
        let (mut family_input, mut size_input) = ui.ctx().data(|data| data.get_temp::<(String, String)>(key))
            .unwrap_or((family, size.to_string()));
        ui.add_enabled_ui(ready && self.x5g_cells_ready(), |ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    if let Some(value) = widgets::font_family_combo(ui, &mut family_input) {
                        self.invoke_ui("workbook.font_family", json!({"value": value}));
                    }
                    if let Some(value) = widgets::font_size_combo(ui, &mut size_input) {
                        self.invoke_ui("workbook.font_size", json!({"value": value}));
                    }
                    for (label, command, icon) in [("글꼴 크기 크게", "workbook.font_grow", "add"), ("글꼴 크기 작게", "workbook.font_shrink", "minus")] {
                        if widgets::icon_button(ui, icon, label, None).clicked() { self.invoke_ui(command, json!({})); }
                    }
                });
                ui.horizontal(|ui| {
                    for (label, command, icon, on) in [("굵게", "workbook.bold", "bold", bold), ("기울임", "workbook.italic", "italic", italic)] {
                        if widgets::icon_button(ui, icon, label, Some(on)).clicked() { self.invoke_ui(command, json!({})); }
                    }
                    if let Some(action) = widgets::split_button(ui, "underline", "밑줄", underline, &["밑줄", "이중 밑줄"]) {
                        self.invoke_ui(match action { widgets::SplitAction::Menu(1) => "workbook.underline_double", _ => "workbook.underline" }, json!({}));
                    }
                    if widgets::icon_button(ui, "strike", "취소선", Some(strike)).clicked() { self.invoke_ui("workbook.strikethrough", json!({})); }
                    let border_label = if crate::i18n::language() == crate::i18n::Language::English { "Borders" } else { "테두리" };
                    if let Some(action) = widgets::split_button(ui, "ins-table", border_label, false, &["모든 테두리", "바깥쪽 테두리", "테두리 없음", "아래쪽 테두리", "위쪽 테두리", "왼쪽 테두리", "오른쪽 테두리", "굵은 바깥쪽 테두리"]) {
                        let command = match action { widgets::SplitAction::Main | widgets::SplitAction::Menu(0) => "workbook.border_all", widgets::SplitAction::Menu(1) => "workbook.border_outside", widgets::SplitAction::Menu(2) => "workbook.border_none", widgets::SplitAction::Menu(3) => "workbook.border_bottom", widgets::SplitAction::Menu(4) => "workbook.border_top", widgets::SplitAction::Menu(5) => "workbook.border_left", widgets::SplitAction::Menu(6) => "workbook.border_right", _ => "workbook.border_thick_outside" };
                        self.invoke_ui(command, json!({}));
                    }
                    let colours = [egui::Color32::WHITE, egui::Color32::BLACK, egui::Color32::from_rgb(231,230,230), egui::Color32::from_rgb(68,84,106), egui::Color32::from_rgb(91,155,213), egui::Color32::from_rgb(237,125,49), egui::Color32::from_rgb(165,165,165), egui::Color32::from_rgb(255,192,0), egui::Color32::from_rgb(68,114,196), egui::Color32::from_rgb(112,173,71)];
                    for (label, command, icon, default) in [("채우기 색", "workbook.fill_color", "fill-solid", egui::Color32::YELLOW), ("글꼴 색", "workbook.font_color", "text-color", egui::Color32::BLACK)] {
                        let color_id = Id::new(("workbook-last-color", command));
                        let last = ui.ctx().data(|data| data.get_temp::<Option<egui::Color32>>(color_id)).unwrap_or(Some(default));
                        if let Some(color) = widgets::colour_split_button(ui, icon, label, false, last, colours) {
                            ui.ctx().data_mut(|data| data.insert_temp(color_id, color));
                            let value = color.map_or_else(|| "none".to_owned(), |c| format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b()));
                            self.invoke_ui(command, json!({"color":value}));
                        }
                    }
                });
            });
        });
        ui.ctx().data_mut(|data| data.insert_temp(key, (family_input, size_input)));
    }

    fn workbook_alignment_group(&mut self, ui: &mut Ui, ready: bool) {
        use widgets::SplitAction;
        let Some((horizontal, vertical, wrap, merged)) = self.workbook_active_alignment() else { return };
        ui.add_enabled_ui(ready && self.x5g_cells_ready(), |ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    for (label, command, icon, on) in [("위쪽 맞춤", "workbook.align_top", "text-valign-top", vertical == "top"), ("중간 맞춤", "workbook.align_middle", "text-valign-middle", vertical == "center" || vertical == "middle"), ("아래쪽 맞춤", "workbook.align_bottom", "text-valign-bottom", vertical == "bottom"), ("텍스트 줄 바꿈", "workbook.wrap_text", "wrap", wrap)] {
                        if widgets::icon_button(ui, icon, label, Some(on)).clicked() { self.invoke_ui(command, json!({})); }
                    }
                });
                ui.horizontal(|ui| {
                    for (label, command, icon, on) in [("왼쪽 맞춤", "workbook.align_left", "text-align-left", horizontal == "left"), ("가운데 맞춤", "workbook.align_center", "text-align-center", horizontal == "center"), ("오른쪽 맞춤", "workbook.align_right", "text-align-right", horizontal == "right")] {
                        if widgets::icon_button(ui, icon, label, Some(on)).clicked() { self.invoke_ui(command, json!({})); }
                    }
                    for (label, command, icon) in [("들여쓰기 줄임", "workbook.indent_decrease", "indent-decrease"), ("들여쓰기 늘림", "workbook.indent_increase", "indent-increase")] {
                        if widgets::icon_button(ui, icon, label, None).clicked() { self.invoke_ui(command, json!({})); }
                    }
                    if let Some(action) = widgets::split_button(ui, "ins-table", "병합하고 가운데 맞춤", merged, &["병합하고 가운데 맞춤", "가로로 병합", "셀 병합", "병합 해제"]) {
                        let command = match action { SplitAction::Main if merged => "workbook.unmerge", SplitAction::Main | SplitAction::Menu(0) => "workbook.merge_center", SplitAction::Menu(1) => "workbook.merge_across", SplitAction::Menu(2) => "workbook.merge_cells", _ => "workbook.unmerge" };
                        self.invoke_ui(command, json!({}));
                    }
                });
            });
        });
    }

    fn ribbon_text_style(&mut self, ui: &mut Ui, p: &theme::Palette, kind: ArtifactKind, ready: bool) {
        let flow = matches!(kind, ArtifactKind::Docx | ArtifactKind::Hwpx | ArtifactKind::Hwp);
        let range = self.context.as_ref().and_then(|c| c.selection.text_range.as_ref()).filter(|r| r.start < r.end);
        let style = if flow {
            range.and_then(|r| {
                let para = super::doc_tree::find_paragraph(self.artifact.as_ref()?, &r.paragraph_id)?;
                let text = designllm_flow::LogicalParagraph::new(&para);
                let span = text.graphemes.get(r.start as usize..r.end as usize)?;
                if span.iter().any(|g| g.protected) {
                    return None;
                }
                let run = para.runs.get(span.first()?.pieces.first()?.run)?;
                Some((run.style.bold, run.style.italic))
            })
        } else {
            self.selected_node.as_deref().filter(|_| self.selected_nodes.len() <= 1).and_then(|id| {
                let node = super::doc_tree::find_node(self.artifact.as_ref()?, id)?;
                (node.kind == NodeKind::Text || !node.text.is_empty()).then_some((node.style.bold, node.style.italic))
            })
        };
        let command = if flow { "text.style_range" } else { "props.text_style" };
        let (bold, italic) = style.unwrap_or_default();
        let enabled = ready && style.is_some() && self.feature_edit_supported(Feature::TextStyle);
        for (key, icon, label, on) in [("bold", "bold", "굵게", bold), ("italic", "italic", "기울임", italic)] {
            if ui
                .add_enabled_ui(enabled, |ui| app_widgets::labeled_button_with(ui, p, Some(icon), label, false, on, false))
                .inner
                .clicked()
            {
                self.invoke_ui(command, json!({(key): !on}));
            }
        }
    }

    fn ribbon_insert(&mut self, ui: &mut Ui, p: &theme::Palette, kind: ArtifactKind, available: f32) {
        let collapsed = collapsed_groups(available, &[500.0], 90.0)[0];
        let hangul = matches!(kind, ArtifactKind::Hwp | ArtifactKind::Hwpx);
        ribbon_group(ui, p, if hangul { docx_tabs::word_label("입력", "Insert") } else { "삽입" }, collapsed, |ui| self.ribbon_insert_contents(ui, p, kind));
    }

    fn ribbon_insert_contents(&mut self, ui: &mut Ui, p: &theme::Palette, kind: ArtifactKind) {
        let ready = self.ribbon_ready();
        match kind {
            ArtifactKind::Docx | ArtifactKind::Hwpx | ArtifactKind::Hwp => {
                self.ribbon_command(
                    ui,
                    p,
                    "add.paragraph",
                    "ins-paragraph",
                    ready && self.feature_write_supported(Feature::Text),
                );
                self.ribbon_command(
                    ui,
                    p,
                    "add.table",
                    "ins-table",
                    ready && self.feature_write_supported(Feature::Tables),
                );
                self.ribbon_command(
                    ui,
                    p,
                    "add.image",
                    "ins-image",
                    ready && self.feature_write_supported(Feature::Images),
                );
                if kind != ArtifactKind::Docx {
                    let on = ready && self.hangul_break_on();
                    self.ribbon_command(ui, p, "doc.page_break", "ins-paragraph", on);
                    let picture = self.flow_picture(None).filter(|_| ready && self.command_enabled_for_current_kind("doc.picture_size"));
                    let button = ui.add_enabled_ui(picture.is_some(), |ui| app_widgets::labeled_button(ui, p, Some("ins-image"), "그림 크기", false)).inner;
                    app_widgets::disabled_reason(&button, &crate::i18n::tr("크기를 바꿀 그림을 고르세요"));
                    if let Some((image_id, width, height)) = picture.filter(|_| button.clicked()) {
                        docx_tabs::open_dialog(ui.ctx(), docx_tabs::DocxDialog::PictureSize { image_id, width: docx_tabs::mm(width), height: docx_tabs::mm(height) });
                    }
                }
                if kind == ArtifactKind::Docx {
                    self.ribbon_command(
                        ui,
                        p,
                        "add.page_break",
                        "ins-paragraph",
                        ready && self.feature_write_supported(Feature::Text),
                    );
                }
            }
            ArtifactKind::Canvas | ArtifactKind::Slides => {
                let page = if kind == ArtifactKind::Slides { "add.slide" } else { "add.page" };
                self.ribbon_command(ui, p, page, "add-slide", ready);
                ui.separator();
                for (id, icon, feature) in [
                    ("add.text", "tool-text", Feature::Text),
                    ("add.rect", "tool-rect", Feature::Geometry),
                    ("add.oval", "tool-oval", Feature::Geometry),
                    ("add.line", "tool-line", Feature::Geometry),
                    ("add.image", "ins-image", Feature::Images),
                ] {
                    self.ribbon_command(ui, p, id, icon, ready && self.feature_write_supported(feature));
                }
                self.ribbon_command(ui, p, "canvas.table.add", "ins-table", ready);
            }
            ArtifactKind::Xlsx | ArtifactKind::Xlsm => {
                if ui
                    .add_enabled_ui(self.can_add_workbook_sheet(), |ui| {
                        app_widgets::labeled_button(ui, p, Some("add"), "시트 추가", false)
                    })
                    .inner
                    .clicked()
                {
                    self.invoke_ui("workbook.add_sheet", json!({}));
                }
                self.ribbon_chart_menu(ui, ready);
                self.ribbon_command(ui, p, "workbook.pivot_new", "ins-table", ready);
            }
            ArtifactKind::Figure => {
                self.ribbon_command(ui, p, "add.chart", "ins-chart", ready);
                self.ribbon_command(ui, p, "add.figure_panel", "ins-diagram", ready);
                self.ribbon_command(ui, p, "add.figure_image", "ins-image", ready);
            }
            ArtifactKind::WebCode => {}
        }
    }

    fn ribbon_view(&mut self, ui: &mut Ui, p: &theme::Palette, kind: ArtifactKind, available: f32) {
        if kind.is_workbook() {
            self.x5g_view_groups(ui, p, kind, available);
            return;
        }
        let hangul = matches!(kind, ArtifactKind::Hwp | ArtifactKind::Hwpx);
        let shown = if hangul { 400.0 } else { 230.0 };
        let widths = if !kind.is_workbook() && kind != ArtifactKind::WebCode { vec![shown, 260.0] } else { vec![shown] };
        let collapsed = collapsed_groups(available, &widths, 90.0);
        ribbon_group(ui, p, "표시", collapsed[0], |ui| {
            self.ribbon_view_panels(ui, p, kind);
            if hangul {
                self.view_checks(ui, &[("view.formatting_marks", self.view_ref().formatting_marks), ("view.ruler", self.view_ref().ruler)]);
            }
        });
        if widths.len() > 1 {
            ribbon_group(ui, p, "확대/축소", collapsed[1], |ui| {
                for (id, icon) in [("view.zoom_out", "zoom-out"), ("view.zoom_in", "zoom-in"), ("view.zoom_fit", "zoom-fit")] {
                    self.ribbon_command(ui, p, id, icon, true);
                }
            });
        }
    }

    /// The 보기 tab's check boxes: a view command each, and whether it is on.
    fn view_checks(&mut self, ui: &mut Ui, checks: &[(&str, bool)]) {
        ui.vertical(|ui| {
            for (id, on) in checks {
                let label = crate::commands::find(id).expect("view command").label;
                let mut checked = *on;
                let response = ui.checkbox(&mut checked, crate::i18n::tr(label));
                crate::ui_record::note(ui, label, &response);
                if response.changed() {
                    self.invoke_ui(id, json!({}));
                }
            }
        });
    }

    fn ribbon_view_panels(&mut self, ui: &mut Ui, p: &theme::Palette, kind: ArtifactKind) {
        let view = self.view_ref();
        for (id, icon, on) in
            [("nav.toggle_left", "panel-left", view.left_open), ("nav.toggle_right", "panel-right", view.right_open)]
        {
            if id == "nav.toggle_right" && kind.is_workbook() {
                continue;
            }
            let label = crate::commands::find(id).expect("panel command").label;
            if app_widgets::labeled_button_with(ui, p, Some(icon), label, false, on, false).clicked() {
                self.invoke_ui(id, json!({}));
            }
        }
    }
}
