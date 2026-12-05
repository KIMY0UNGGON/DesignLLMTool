//! 셀 스타일 (홈 > 스타일). 적용 applies a named cell style to the selection. 새 셀 스타일 opens the 스타일 dialog with the
//! formats of the active cell, 수정 opens it for a style, 복제 adds a copy, and 삭제 removes a style. The gallery shows
//! the styles in Excel's sections. The engine keeps styles.xml in Excel's order: built-in styles are written in canonical
//! order and deleting a built-in hides it.


pub use designllm_contracts::{OfficeEdit, WorkbookCell, WorkbookCellStyle, WorkbookStyleIncludes, WorkbookStylePatch};
pub use egui::{self, Ui};

/// The gallery sections in Excel's order. Styles the user made come first.
const SECTIONS: [&str; 6] = ["사용자 지정", "좋음, 나쁨 및 보통", "데이터 및 모델", "제목 및 머리글", "테마 셀 스타일", "숫자 서식"];

/// The gallery section (an index into `SECTIONS`) of a style: a built-in style by its `builtinId`, a style the user made
/// under 사용자 지정.
pub fn section(style: &WorkbookCellStyle) -> usize {
    match style.builtin_id {
        Some(0 | 26..=28) => 1,
        Some(10 | 11 | 20..=24 | 53) => 2,
        Some(15..=19 | 25) => 3,
        Some(29..=52) => 4,
        Some(3..=7) => 5,
        _ => 0,
    }
}

/// The gallery: the non-empty sections with their styles, in section order and in the file's order within a section.
pub fn gallery(styles: &[WorkbookCellStyle]) -> Vec<(&'static str, Vec<&WorkbookCellStyle>)> {
    SECTIONS
        .iter()
        .enumerate()
        .filter_map(|(index, label)| {
            let members: Vec<_> = styles.iter().filter(|style| section(style) == index).collect();
            (!members.is_empty()).then_some((*label, members))
        })
        .collect()
}

/// The formats the cell sets, as a style patch. Parts the cell does not set stay out of the patch, so they keep the
/// style's own values.
pub fn patch_of(cell: Option<&WorkbookCell>) -> WorkbookStylePatch {
    let mut patch = WorkbookStylePatch::default();
    if let Some(cell) = cell {
        if cell.bold {
            patch.bold = Some(true);
        }
        if cell.italic {
            patch.italic = Some(true);
        }
        if !cell.font_family.is_empty() {
            patch.font_name = Some(cell.font_family.clone());
        }
        if cell.font_size > 0.0 {
            patch.font_size = Some(cell.font_size);
        }
        patch.font_color = cell.color.clone();
        patch.fill = cell.fill.clone();
        if !cell.number_format.is_empty() {
            patch.number_format = Some(cell.number_format.clone());
        }
    }
    patch
}

/// The formats of a style as the 서식… window edits them. Empty text means automatic (a font color), none (a fill or a border)
/// or General (a number format).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Format {
    pub font_name: String,
    pub font_size: String,
    pub bold: bool,
    pub italic: bool,
    pub font_color: String,
    pub fill: String,
    pub border_color: String,
    pub number_format: String,
    pub halign: String,
    pub wrap: bool,
    pub locked: bool,
    pub hidden: bool,
}

impl Format {
    /// The formats of an existing style.
    pub fn of_style(style: &WorkbookCellStyle) -> Self {
        Self {
            font_name: style.font_name.clone(),
            font_size: style.font_size.to_string(),
            bold: style.bold,
            italic: style.italic,
            font_color: style.font_color.clone().unwrap_or_default(),
            fill: style.fill.clone().unwrap_or_default(),
            border_color: style.border_color.clone().unwrap_or_default(),
            number_format: style.number_format.clone(),
            halign: style.halign.clone(),
            wrap: false,
            locked: style.locked,
            hidden: style.hidden,
        }
    }

    /// The formats of a cell, the start of a new style made from the active cell.
    fn of_cell(cell: Option<&WorkbookCell>) -> Self {
        let patch = patch_of(cell);
        Self {
            font_name: patch.font_name.unwrap_or_default(),
            font_size: patch.font_size.map(|size| size.to_string()).unwrap_or_default(),
            bold: patch.bold.unwrap_or(false),
            italic: patch.italic.unwrap_or(false),
            font_color: patch.font_color.unwrap_or_default(),
            fill: patch.fill.unwrap_or_default(),
            border_color: String::new(),
            number_format: patch.number_format.unwrap_or_default(),
            halign: String::new(),
            wrap: false,
            locked: true,
            hidden: false,
        }
    }

    /// The style patch of these formats. A group the 스타일 포함 checkboxes leave off is not part of the style.
    pub fn to_patch(&self, includes: WorkbookStyleIncludes) -> WorkbookStylePatch {
        let text = |value: &str, unset: &str| Some(if value.trim().is_empty() { unset.to_owned() } else { value.trim().to_owned() });
        let mut patch = WorkbookStylePatch { includes: Some(includes), ..WorkbookStylePatch::default() };
        if includes.number {
            patch.number_format = text(&self.number_format, "General");
        }
        if includes.font {
            patch.font_name = text(&self.font_name, "").filter(|name| !name.is_empty());
            patch.font_size = self.font_size.trim().parse::<f64>().ok().filter(|size| *size > 0.0);
            patch.bold = Some(self.bold);
            patch.italic = Some(self.italic);
            patch.font_color = text(&self.font_color, "automatic");
        }
        if includes.alignment {
            patch.halign = text(&self.halign, "general");
            patch.wrap = Some(self.wrap);
        }
        if includes.border {
            patch.border_color = text(&self.border_color, "none");
        }
        if includes.fill {
            patch.fill = text(&self.fill, "none");
        }
        if includes.protection {
            patch.locked = Some(self.locked);
            patch.hidden = Some(self.hidden);
        }
        patch
    }
}

/// The 스타일 dialog (Excel's 스타일): the style being made or changed, its name, the 스타일 포함 checkboxes and the formats.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dialog {
    /// The style being changed; None for a new style.
    pub original: Option<String>,
    pub name: String,
    pub includes: WorkbookStyleIncludes,
    pub format: Format,
    /// The 서식… window is open.
    pub format_open: bool,
    /// The last refusal (an empty or taken name, a bad font size), shown in the dialog.
    pub error: Option<String>,
}

impl Dialog {
    /// A new style with the formats of the active cell.
    pub fn new_from_cell(cell: Option<&WorkbookCell>) -> Self {
        Self { original: None, format: Format::of_cell(cell), ..Self::default() }
    }

    /// The dialog for changing the style `style`.
    pub fn of_style(style: &WorkbookCellStyle) -> Self {
        Self {
            original: Some(style.name.clone()),
            name: style.name.clone(),
            includes: style.includes,
            format: Format::of_style(style),
            ..Self::default()
        }
    }
}

/// The 서식… fields: number format, alignment, font, border, fill and protection. Colors are typed as `#RRGGBB`.
pub fn draw_format_fields(ui: &mut Ui, format: &mut Format) {
    egui::Grid::new("x5g-style-format").num_columns(2).show(ui, |ui| {
        ui.label(designllm_desktop_ui::i18n::tr("표시 형식").as_ref());
        ui.text_edit_singleline(&mut format.number_format);
        ui.end_row();
        ui.label(designllm_desktop_ui::i18n::tr("맞춤").as_ref());
        egui::ComboBox::from_id_salt("x5g-style-halign").selected_text(format.halign.clone()).show_ui(ui, |ui| {
            for value in ["general", "left", "center", "right"] {
                ui.selectable_value(&mut format.halign, value.to_owned(), value);
            }
        });
        ui.end_row();
        ui.label("");
        ui.checkbox(&mut format.wrap, designllm_desktop_ui::i18n::tr("텍스트 줄 바꿈").as_ref());
        ui.end_row();
        ui.label(designllm_desktop_ui::i18n::tr("글꼴").as_ref());
        ui.text_edit_singleline(&mut format.font_name);
        ui.end_row();
        ui.label(designllm_desktop_ui::i18n::tr("글꼴 크기").as_ref());
        ui.text_edit_singleline(&mut format.font_size);
        ui.end_row();
        ui.label("");
        ui.horizontal(|ui| {
            ui.checkbox(&mut format.bold, designllm_desktop_ui::i18n::tr("굵게").as_ref());
            ui.checkbox(&mut format.italic, designllm_desktop_ui::i18n::tr("기울임꼴").as_ref());
        });
        ui.end_row();
        ui.label(designllm_desktop_ui::i18n::tr("글꼴 색").as_ref());
        ui.text_edit_singleline(&mut format.font_color);
        ui.end_row();
        ui.label(designllm_desktop_ui::i18n::tr("테두리 색").as_ref());
        ui.text_edit_singleline(&mut format.border_color);
        ui.end_row();
        ui.label(designllm_desktop_ui::i18n::tr("채우기 색").as_ref());
        ui.text_edit_singleline(&mut format.fill);
        ui.end_row();
        ui.label("");
        ui.horizontal(|ui| {
            ui.checkbox(&mut format.locked, designllm_desktop_ui::i18n::tr("잠금").as_ref());
            ui.checkbox(&mut format.hidden, designllm_desktop_ui::i18n::tr("숨김").as_ref());
        });
        ui.end_row();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(name: &str, builtin_id: Option<u32>) -> WorkbookCellStyle {
        WorkbookCellStyle {
            name: name.to_owned(),
            builtin_id,
            font_name: "Calibri".to_owned(),
            font_size: 11.0,
            bold: false,
            italic: false,
            font_color: None,
            fill: None,
            border_color: None,
            number_format: "General".to_owned(),
            halign: "general".to_owned(),
            includes: WorkbookStyleIncludes::default(),
            locked: true,
            hidden: false,
        }
    }

    #[test]
    fn x5g_style_gallery_sections_follow_excel_groups() {
        let styles = vec![style("내 스타일", None), style("좋음", Some(26)), style("쉼표", Some(3)), style("입력", Some(20)), style("강조색1", Some(29)), style("제목 1", Some(16)), style("표준", Some(0))];
        let sections: Vec<_> = gallery(&styles).into_iter().map(|(label, members)| (label, members.iter().map(|s| s.name.as_str()).collect::<Vec<_>>())).collect();
        assert_eq!(sections, vec![
            ("사용자 지정", vec!["내 스타일"]),
            ("좋음, 나쁨 및 보통", vec!["좋음", "표준"]),
            ("데이터 및 모델", vec!["입력"]),
            ("제목 및 머리글", vec!["제목 1"]),
            ("테마 셀 스타일", vec!["강조색1"]),
            ("숫자 서식", vec!["쉼표"]),
        ]);
    }

    #[test]
    fn x5g_style_include_flags_leave_groups_out_of_the_patch() {
        let format = Format { number_format: "0.00".into(), font_name: "Arial".into(), font_size: "12".into(), halign: "center".into(), fill: "#FFEE00".into(), border_color: String::new(), ..Format::default() };
        let all = format.to_patch(WorkbookStyleIncludes::default());
        assert_eq!(all.number_format.as_deref(), Some("0.00"));
        assert_eq!(all.font_name.as_deref(), Some("Arial"));
        assert_eq!(all.font_size, Some(12.0));
        assert_eq!(all.halign.as_deref(), Some("center"));
        assert_eq!(all.fill.as_deref(), Some("#FFEE00"));
        assert_eq!(all.border_color.as_deref(), Some("none"));
        let none = WorkbookStyleIncludes { number: false, font: false, alignment: false, border: false, fill: false, protection: false };
        let off = format.to_patch(none);
        assert_eq!((off.number_format, off.font_name, off.font_size, off.halign, off.fill, off.border_color), (None, None, None, None, None, None));
        assert_eq!((off.locked, off.hidden, off.bold, off.wrap), (None, None, None, None));
        assert_eq!(off.includes, Some(none));
    }

    #[test]
    fn x5g_style_format_of_a_style_reads_its_values() {
        let mut existing = style("제목", Some(15));
        existing.font_color = Some("#1F4E79".into());
        existing.bold = true;
        let format = Format::of_style(&existing);
        assert_eq!((format.font_color.as_str(), format.bold, format.fill.as_str()), ("#1F4E79", true, ""));
        assert_eq!(Dialog::of_style(&existing).original.as_deref(), Some("제목"));
    }
}
