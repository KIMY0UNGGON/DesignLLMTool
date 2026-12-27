//! Conditional formats of the grid (X5-C). The commands send one edit each; the rule manager and the new-rule dialog build the rule.
//! The matching is the shared evaluator of `designllm-workbook-render` (X5-E): this module builds rules and paints the overrides
//! that evaluator returns for the cells on screen.


use super::*;
pub use designllm_contracts::{OfficeEdit, WorkbookCell, WorkbookCfKind, WorkbookCfPoint, WorkbookCfRule, WorkbookDataBarAxis, WorkbookDataBarOptions, WorkbookDxf, Worksheet};
pub use designllm_workbook_render::{evaluate, CfGrid, CfOverride, CfValue, DataBarMark, IconMark};
pub use egui::{Color32, Id, Pos2, Rect, Stroke};
pub use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};

/// `cellIs` operators in menu order: OOXML name and label.
const CELL_OPERATORS: [(&str, &str); 8] = [
    ("equal", "같음"), ("notEqual", "같지 않음"), ("greaterThan", "보다 큼"), ("greaterThanOrEqual", "크거나 같음"),
    ("lessThan", "보다 작음"), ("lessThanOrEqual", "작거나 같음"), ("between", "사이"), ("notBetween", "사이 아님"),
];
const TEXT_OPERATORS: [(&str, &str); 4] = [("containsText", "포함"), ("notContainsText", "포함하지 않음"), ("beginsWith", "다음으로 시작"), ("endsWith", "다음으로 끝")];
const KINDS: [&str; 10] = ["셀 값", "텍스트", "수식", "상위/하위", "평균 초과/미만", "중복 값", "날짜", "색조", "데이터 막대", "아이콘 집합"];
const PERIODS: [(&str, &str); 10] = [
    ("today", "오늘"), ("yesterday", "어제"), ("tomorrow", "내일"), ("last7Days", "지난 7일"), ("thisWeek", "이번 주"),
    ("lastWeek", "지난 주"), ("nextWeek", "다음 주"), ("thisMonth", "이번 달"), ("lastMonth", "지난 달"), ("nextMonth", "다음 달"),
];
/// Excel's built-in highlight formats: name, fill, font colour.
const HIGHLIGHTS: [(&str, &str, &str); 3] = [
    ("연한 빨강 채우기 / 진한 빨강 텍스트", "#FFC7CE", "#9C0006"),
    ("노랑 채우기 / 진한 노랑 텍스트", "#FFEB9C", "#9C5700"),
    ("녹색 채우기 / 진한 녹색 텍스트", "#C6EFCE", "#006100"),
];
/// Colour scales, lowest value first. Three colours put the midpoint at the 50th percentile.
const SCALES: [(&str, &[&str]); 4] = [
    ("빨강 - 노랑 - 초록", &["#F8696B", "#FFEB84", "#63BE7B"]),
    ("초록 - 노랑 - 빨강", &["#63BE7B", "#FFEB84", "#F8696B"]),
    ("흰색 - 빨강", &["#FFFFFF", "#F8696B"]),
    ("흰색 - 파랑", &["#FFFFFF", "#5A8AC6"]),
];
/// The icon sets the dialog offers: the Excel 2007 sets, then the three Excel 2010 sets (written as x14 entries).
pub const ICON_SETS: [&str; 7] = ["3TrafficLights1", "3Arrows", "3Symbols2", "3Flags", "3Stars", "3Triangles", "5Boxes"];
const ICON_LABELS: [&str; 7] = ["3색 원", "화살표 3개", "기호 3개", "깃발 3개", "별 3개", "삼각형 3개", "상자 5개"];
const DEFAULT_BAR: &str = "#638EC6";

/// The axis positions of a data bar, in the order the dialog lists them (Automatic, Cell midpoint, None).
const BAR_AXES: [(&str, WorkbookDataBarAxis); 3] = [
    ("자동", WorkbookDataBarAxis::Automatic),
    ("셀 중간점", WorkbookDataBarAxis::Midpoint),
    ("없음", WorkbookDataBarAxis::NoAxis),
];

/// The Excel 2010 options of a data bar, as the dialog edits them. They are sent as the rule's x14 options (`SetDataBarOptions`).
/// `touched` is set once the user changes an option: an edited rule keeps the options in its file until then.
#[derive(Clone, Debug, PartialEq)]
pub struct BarStyle {
    gradient: bool,
    border: bool,
    border_color: String,
    axis: usize,
    axis_color: String,
    negative_fill: bool,
    negative_fill_color: String,
    negative_border: bool,
    negative_border_color: String,
    pub touched: bool,
}

impl Default for BarStyle {
    fn default() -> Self {
        Self::new()
    }
}

impl BarStyle {
    pub fn new() -> Self {
        Self {
            gradient: true, border: false, border_color: DEFAULT_BAR.into(), axis: 2, axis_color: "#000000".into(),
            negative_fill: false, negative_fill_color: "#FF0000".into(), negative_border: false, negative_border_color: "#FF0000".into(),
            touched: false,
        }
    }

    fn from_options(options: &WorkbookDataBarOptions) -> Self {
        Self {
            gradient: options.gradient,
            border: options.border_color.is_some(),
            border_color: options.border_color.clone().unwrap_or_else(|| DEFAULT_BAR.into()),
            axis: BAR_AXES.iter().position(|(_, axis)| *axis == options.axis).unwrap_or(2),
            axis_color: options.axis_color.clone().unwrap_or_else(|| "#000000".into()),
            negative_fill: options.negative_fill_color.is_some(),
            negative_fill_color: options.negative_fill_color.clone().unwrap_or_else(|| "#FF0000".into()),
            negative_border: options.negative_border_color.is_some(),
            negative_border_color: options.negative_border_color.clone().unwrap_or_else(|| "#FF0000".into()),
            touched: false,
        }
    }

    /// The options of the dialog. A colour that is switched on must be `#RRGGBB`.
    pub fn options(&self) -> Result<WorkbookDataBarOptions, String> {
        let colour = |on: bool, text: &str| -> Result<Option<String>, String> {
            if !on {
                return Ok(None);
            }
            let text = text.trim();
            if widgets::parse_hex(text).is_none() {
                return Err("색은 #RRGGBB 형식으로 입력해 주세요".into());
            }
            Ok(Some(text.to_owned()))
        };
        let axis = BAR_AXES[self.axis.min(BAR_AXES.len() - 1)].1;
        Ok(WorkbookDataBarOptions {
            gradient: self.gradient,
            border_color: colour(self.border, &self.border_color)?,
            axis,
            axis_color: if axis == WorkbookDataBarAxis::NoAxis { None } else { colour(true, &self.axis_color)? },
            negative_fill_color: colour(self.negative_fill, &self.negative_fill_color)?,
            negative_border_color: colour(self.negative_border, &self.negative_border_color)?,
        })
    }
}

/// The rule dialog's fields. Every field is plain data, so the dialog keeps its input between frames.
#[derive(Clone, Debug, PartialEq)]
pub struct CfDraft {
    pub kind: usize,
    operator: usize,
    value1: String,
    value2: String,
    text_operator: usize,
    text: String,
    formula: String,
    bottom: bool,
    percent: bool,
    rank: String,
    above: bool,
    equal_average: bool,
    std_dev: String,
    unique: bool,
    period: usize,
    highlight: usize,
    fill: String,
    font_color: String,
    bold: bool,
    italic: bool,
    strike: bool,
    scale: usize,
    bar_color: String,
    show_value: bool,
    icon_set: usize,
    pub bar: BarStyle,
    pub range: String,
    stop_if_true: bool,
}

/// The thresholds of an icon set: one per icon, at Excel's default percentages (0, 33, 67 for three icons; 0, 25, 50, 75 for four;
/// 0, 20, 40, 60, 80 for five). The engine refuses a set whose threshold count differs from its icon count.
pub fn icon_thresholds(set: &str) -> Vec<WorkbookCfPoint> {
    let count = set.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse::<usize>().unwrap_or(3);
    let steps: &[u32] = match count {
        4 => &[0, 25, 50, 75],
        5 => &[0, 20, 40, 60, 80],
        _ => &[0, 33, 67],
    };
    steps.iter().map(|value| WorkbookCfPoint { kind: "percent".into(), value: value.to_string(), gte: true }).collect()
}

/// The conditional-format window open on a workbook: the rule manager, or the new-rule dialog. `priority` is the rule the dialog
/// edits; `None` adds a rule.
#[derive(Clone, Debug, PartialEq)]
pub enum CfDialog {
    Manager,
    Rule { draft: Box<CfDraft>, priority: Option<u32> },
}

/// The grid context of a conditional-format command.
pub struct CfContext {
    pub sheet: usize,
    pub range: String,
    pub rules: usize,
}

impl CfDraft {
    pub fn new(range: String) -> Self {
        let (fill, font_color) = (HIGHLIGHTS[0].1.to_owned(), HIGHLIGHTS[0].2.to_owned());
        Self {
            kind: 0, operator: 2, value1: String::new(), value2: String::new(), text_operator: 0, text: String::new(), formula: String::new(),
            bottom: false, percent: false, rank: "10".into(), above: true, equal_average: false, std_dev: "1".into(), unique: false,
            period: 0, highlight: 0, fill, font_color, bold: false, italic: false, strike: false, scale: 0,
            bar_color: DEFAULT_BAR.into(), show_value: true, icon_set: 0, bar: BarStyle::new(), range, stop_if_true: false,
        }
    }

    /// The draft of an existing rule, for editing it.
    pub fn from_rule(range: String, rule: &WorkbookCfRule) -> Self {
        let mut draft = Self::new(range);
        draft.stop_if_true = rule.stop_if_true;
        if let Some(format) = &rule.format {
            draft.fill = format.fill.clone().unwrap_or_default();
            draft.font_color = format.font_color.clone().unwrap_or_default();
            draft.bold = format.bold == Some(true);
            draft.italic = format.italic == Some(true);
            draft.strike = format.strikethrough == Some(true);
            draft.highlight = HIGHLIGHTS.iter().position(|(_, fill, font)| *fill == draft.fill && *font == draft.font_color).unwrap_or(HIGHLIGHTS.len());
        }
        match &rule.kind {
            WorkbookCfKind::CellIs { operator, formulas } => {
                draft.kind = 0;
                draft.operator = index_of(&CELL_OPERATORS, operator);
                draft.value1 = formulas.first().cloned().unwrap_or_default();
                draft.value2 = formulas.get(1).cloned().unwrap_or_default();
            }
            WorkbookCfKind::Text { operator, text } => {
                draft.kind = 1;
                draft.text_operator = index_of(&TEXT_OPERATORS, operator);
                draft.text = text.clone();
            }
            WorkbookCfKind::Expression { formula } => {
                draft.kind = 2;
                draft.formula = formula.clone();
            }
            WorkbookCfKind::TopBottom { bottom, percent, rank } => {
                draft.kind = 3;
                draft.bottom = *bottom;
                draft.percent = *percent;
                draft.rank = rank.to_string();
            }
            WorkbookCfKind::AboveAverage { above, equal_average, std_dev } => {
                draft.kind = 4;
                draft.above = *above;
                draft.equal_average = *equal_average;
                draft.std_dev = std_dev.to_string();
            }
            WorkbookCfKind::Duplicate { unique } => {
                draft.kind = 5;
                draft.unique = *unique;
            }
            WorkbookCfKind::TimePeriod { period } => {
                draft.kind = 6;
                draft.period = index_of(&PERIODS, period);
            }
            WorkbookCfKind::ColorScale { colors, .. } => {
                draft.kind = 7;
                draft.scale = SCALES.iter().position(|(_, c)| c.len() == colors.len() && c.first().copied() == colors.first().map(String::as_str)).unwrap_or(0);
            }
            WorkbookCfKind::DataBar { color, show_value, options, .. } => {
                draft.kind = 8;
                draft.bar_color = color.clone();
                draft.show_value = *show_value;
                if let Some(options) = options { draft.bar = BarStyle::from_options(options); }
            }
            WorkbookCfKind::IconSet { set, show_value, .. } => {
                draft.kind = 9;
                draft.icon_set = ICON_SETS.iter().position(|name| name == set).unwrap_or(0);
                draft.show_value = *show_value;
            }
        }
        draft
    }

    /// The rule this draft describes, or the message the dialog shows for a field that is missing or not a number.
    pub fn rule(&self) -> Result<WorkbookCfRule, String> {
        let required = |text: &str| if text.trim().is_empty() { Err("값을 입력해 주세요".to_owned()) } else { Ok(text.trim().to_owned()) };
        let number = |text: &str| text.trim().parse::<u32>().map_err(|_| "정수를 입력해 주세요".to_owned());
        let kind = match self.kind {
            0 => {
                let operator = CELL_OPERATORS[self.operator].0;
                let formulas = if matches!(operator, "between" | "notBetween") { vec![required(&self.value1)?, required(&self.value2)?] } else { vec![required(&self.value1)?] };
                WorkbookCfKind::CellIs { operator: operator.into(), formulas }
            }
            1 => WorkbookCfKind::Text { operator: TEXT_OPERATORS[self.text_operator].0.into(), text: required(&self.text)? },
            2 => WorkbookCfKind::Expression { formula: required(self.formula.trim_start_matches('='))? },
            3 => {
                let rank = number(&self.rank)?;
                if !(1..=1000).contains(&rank) { return Err("1부터 1000까지 입력해 주세요".into()); }
                WorkbookCfKind::TopBottom { bottom: self.bottom, percent: self.percent, rank }
            }
            4 => WorkbookCfKind::AboveAverage {
                above: self.above,
                equal_average: self.equal_average,
                std_dev: if self.std_dev.trim().is_empty() { 0 } else { number(&self.std_dev)? },
            },
            5 => WorkbookCfKind::Duplicate { unique: self.unique },
            6 => WorkbookCfKind::TimePeriod { period: PERIODS[self.period].0.into() },
            7 => {
                let colors: Vec<String> = SCALES[self.scale].1.iter().map(|c| (*c).to_owned()).collect();
                let point = |kind: &str, value: &str| WorkbookCfPoint { kind: kind.into(), value: value.into(), gte: true };
                let points = if colors.len() == 3 { vec![point("min", ""), point("percentile", "50"), point("max", "")] } else { vec![point("min", ""), point("max", "")] };
                WorkbookCfKind::ColorScale { points, colors }
            }
            8 => {
                // The Excel 2010 options are checked here too, so a bad colour keeps the dialog open.
                self.bar.options()?;
                WorkbookCfKind::DataBar {
                    min: WorkbookCfPoint { kind: "min".into(), value: String::new(), gte: true },
                    max: WorkbookCfPoint { kind: "max".into(), value: String::new(), gte: true },
                    color: self.bar_color.clone(),
                    show_value: self.show_value,
                    options: None,
                }
            }
            _ => WorkbookCfKind::IconSet {
                set: ICON_SETS[self.icon_set].into(),
                points: icon_thresholds(ICON_SETS[self.icon_set]),
                reverse: false,
                show_value: self.show_value,
            },
        };
        let format = (self.kind <= 6).then(|| WorkbookDxf {
            fill: (!self.fill.is_empty()).then(|| self.fill.clone()),
            font_color: (!self.font_color.is_empty()).then(|| self.font_color.clone()),
            bold: self.bold.then_some(true),
            italic: self.italic.then_some(true),
            strikethrough: self.strike.then_some(true),
        });
        Ok(WorkbookCfRule { priority: 1, stop_if_true: self.stop_if_true, kind, format })
    }
}

/// The rule of a quick-format preset, by the dialog's rule type: data bar (8), colour scale (7) or duplicate values (5).
pub fn preset_rule(kind: usize) -> Value {
    let mut draft = CfDraft::new(String::new());
    draft.kind = kind;
    draft.rule().ok().and_then(|rule| serde_json::to_value(rule).ok()).unwrap_or(Value::Null)
}

fn index_of(table: &[(&str, &str)], name: &str) -> usize {
    table.iter().position(|(id, _)| *id == name).unwrap_or(0)
}

fn label_of(table: &[(&'static str, &'static str)], name: &str) -> &'static str {
    table.iter().find(|(id, _)| *id == name).map_or("", |(_, label)| *label)
}

/// A1 bounds of `text` (`B2` or `B2:D9`) as ((top, left), (bottom, right)), one-based.
pub use designllm_workbook_render::a1::parse_area as range_bounds;

/// The A1 text of a one-based rectangle: `B2`, or `B2:D9`.
pub use designllm_workbook_render::a1::area_text;

/// What a rule tests, in words.
pub fn describe(kind: &WorkbookCfKind) -> String {
    match kind {
        WorkbookCfKind::CellIs { operator, formulas } => format!("{} {}", designllm_desktop_ui::i18n::tr(label_of(&CELL_OPERATORS, operator)), formulas.join(" ~ ")),
        WorkbookCfKind::Text { operator, text } => format!("{} \"{text}\"", designllm_desktop_ui::i18n::tr(label_of(&TEXT_OPERATORS, operator))),
        WorkbookCfKind::Expression { formula } => format!("{}: ={formula}", designllm_desktop_ui::i18n::tr("수식")),
        WorkbookCfKind::TopBottom { bottom, percent, rank } => {
            let side = if *bottom { "하위" } else { "상위" };
            format!("{} {rank}{}", designllm_desktop_ui::i18n::tr(side), if *percent { "%" } else { "" })
        }
        WorkbookCfKind::AboveAverage { above, .. } => designllm_desktop_ui::i18n::tr(if *above { "평균 초과" } else { "평균 미만" }).into_owned(),
        WorkbookCfKind::Duplicate { unique } => designllm_desktop_ui::i18n::tr(if *unique { "고유 값" } else { "중복 값" }).into_owned(),
        WorkbookCfKind::ColorScale { .. } => designllm_desktop_ui::i18n::tr("색조").into_owned(),
        WorkbookCfKind::DataBar { .. } => designllm_desktop_ui::i18n::tr("데이터 막대").into_owned(),
        WorkbookCfKind::IconSet { set, .. } => {
            let label = ICON_SETS.iter().position(|name| name == set).map_or(set.as_str(), |index| ICON_LABELS[index]);
            format!("{} {}", designllm_desktop_ui::i18n::tr("아이콘 집합"), designllm_desktop_ui::i18n::tr(label))
        }
        WorkbookCfKind::TimePeriod { period } => format!("{} {}", designllm_desktop_ui::i18n::tr("날짜"), designllm_desktop_ui::i18n::tr(label_of(&PERIODS, period))),
    }
}

/// The rules of a sheet in priority order: (priority, ranges, rule).
pub fn rule_list(ws: &Worksheet) -> Vec<(u32, String, WorkbookCfRule)> {
    let mut rules: Vec<(u32, String, WorkbookCfRule)> = ws
        .conditional_formats
        .iter()
        .flat_map(|block| block.rules.iter().map(move |rule| (rule.priority, block.ranges.join(" "), rule.clone())))
        .collect();
    rules.sort_by_key(|(priority, _, _)| *priority);
    rules
}

/// The Excel 2010 options of a data bar: fill, border, the axis and the negative bars. Collapsed by default, as in Excel's dialog.
fn bar_form(ui: &mut Ui, bar: &mut BarStyle) {
    egui::CollapsingHeader::new(designllm_desktop_ui::i18n::tr("막대 옵션")).id_salt("workbook-cf-bar-options").default_open(false).show(ui, |ui| {
        let before = bar.clone();
        ui.horizontal(|ui| {
            ui.label(designllm_desktop_ui::i18n::tr("채우기"));
            egui::ComboBox::from_id_salt("workbook-cf-bar-fill").selected_text(designllm_desktop_ui::i18n::tr(if bar.gradient { "그라데이션 채우기" } else { "단색 채우기" })).show_ui(ui, |ui| {
                ui.selectable_value(&mut bar.gradient, true, designllm_desktop_ui::i18n::tr("그라데이션 채우기"));
                ui.selectable_value(&mut bar.gradient, false, designllm_desktop_ui::i18n::tr("단색 채우기"));
            });
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut bar.border, designllm_desktop_ui::i18n::tr(if designllm_desktop_ui::i18n::language() == designllm_desktop_ui::i18n::Language::English { "Border" } else { "테두리" }));
            ui.add_enabled(bar.border, egui::TextEdit::singleline(&mut bar.border_color).desired_width(80.0));
        });
        ui.horizontal(|ui| {
            ui.label(designllm_desktop_ui::i18n::tr("축 위치"));
            egui::ComboBox::from_id_salt("workbook-cf-bar-axis").selected_text(designllm_desktop_ui::i18n::tr(BAR_AXES[bar.axis].0)).show_ui(ui, |ui| {
                for (index, (name, _)) in BAR_AXES.iter().enumerate() {
                    ui.selectable_value(&mut bar.axis, index, designllm_desktop_ui::i18n::tr(name));
                }
            });
            ui.add_enabled(bar.axis != 2, egui::TextEdit::singleline(&mut bar.axis_color).desired_width(80.0));
        });
        ui.label(designllm_desktop_ui::i18n::tr("음수 값"));
        ui.horizontal(|ui| {
            ui.checkbox(&mut bar.negative_fill, designllm_desktop_ui::i18n::tr("음수 막대 채우기 색"));
            ui.add_enabled(bar.negative_fill, egui::TextEdit::singleline(&mut bar.negative_fill_color).desired_width(80.0));
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut bar.negative_border, designllm_desktop_ui::i18n::tr("음수 막대 테두리 색"));
            ui.add_enabled(bar.negative_border, egui::TextEdit::singleline(&mut bar.negative_border_color).desired_width(80.0));
        });
        if *bar != before {
            bar.touched = true;
        }
    });
}

/// The fields of the new-rule dialog: rule type, its values, the format, the range and the stop option.
pub fn rule_form(ui: &mut Ui, draft: &mut CfDraft) {
    ui.horizontal(|ui| {
        ui.label(designllm_desktop_ui::i18n::tr("규칙 유형"));
        egui::ComboBox::from_id_salt("workbook-cf-kind").selected_text(designllm_desktop_ui::i18n::tr(KINDS[draft.kind])).show_ui(ui, |ui| {
            for (index, name) in KINDS.iter().enumerate() {
                ui.selectable_value(&mut draft.kind, index, designllm_desktop_ui::i18n::tr(name));
            }
        });
    });
    match draft.kind {
        0 => ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("workbook-cf-operator").selected_text(designllm_desktop_ui::i18n::tr(CELL_OPERATORS[draft.operator].1)).show_ui(ui, |ui| {
                for (index, (_, label)) in CELL_OPERATORS.iter().enumerate() {
                    ui.selectable_value(&mut draft.operator, index, designllm_desktop_ui::i18n::tr(label));
                }
            });
            ui.add(egui::TextEdit::singleline(&mut draft.value1).desired_width(120.0));
            if matches!(CELL_OPERATORS[draft.operator].0, "between" | "notBetween") {
                ui.label(designllm_desktop_ui::i18n::tr("과"));
                ui.add(egui::TextEdit::singleline(&mut draft.value2).desired_width(120.0));
            }
        }),
        1 => ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("workbook-cf-text-operator").selected_text(designllm_desktop_ui::i18n::tr(TEXT_OPERATORS[draft.text_operator].1)).show_ui(ui, |ui| {
                for (index, (_, label)) in TEXT_OPERATORS.iter().enumerate() {
                    ui.selectable_value(&mut draft.text_operator, index, designllm_desktop_ui::i18n::tr(label));
                }
            });
            ui.add(egui::TextEdit::singleline(&mut draft.text).desired_width(200.0));
        }),
        2 => ui.horizontal(|ui| {
            ui.label("=");
            ui.add(egui::TextEdit::singleline(&mut draft.formula).desired_width(300.0));
        }),
        3 => ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("workbook-cf-side").selected_text(designllm_desktop_ui::i18n::tr(if draft.bottom { "하위" } else { "상위" })).show_ui(ui, |ui| {
                ui.selectable_value(&mut draft.bottom, false, designllm_desktop_ui::i18n::tr("상위"));
                ui.selectable_value(&mut draft.bottom, true, designllm_desktop_ui::i18n::tr("하위"));
            });
            ui.add(egui::TextEdit::singleline(&mut draft.rank).desired_width(60.0));
            ui.checkbox(&mut draft.percent, designllm_desktop_ui::i18n::tr("백분율"));
        }),
        4 => ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("workbook-cf-above").selected_text(designllm_desktop_ui::i18n::tr(if draft.above { "평균 초과" } else { "평균 미만" })).show_ui(ui, |ui| {
                ui.selectable_value(&mut draft.above, true, designllm_desktop_ui::i18n::tr("평균 초과"));
                ui.selectable_value(&mut draft.above, false, designllm_desktop_ui::i18n::tr("평균 미만"));
            });
            ui.checkbox(&mut draft.equal_average, designllm_desktop_ui::i18n::tr("같거나 포함"));
            ui.label(designllm_desktop_ui::i18n::tr("평균 대비 표준 편차"));
            ui.add(egui::TextEdit::singleline(&mut draft.std_dev).desired_width(40.0));
        }),
        5 => ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("workbook-cf-unique").selected_text(designllm_desktop_ui::i18n::tr(if draft.unique { "고유 값" } else { "중복 값" })).show_ui(ui, |ui| {
                ui.selectable_value(&mut draft.unique, false, designllm_desktop_ui::i18n::tr("중복 값"));
                ui.selectable_value(&mut draft.unique, true, designllm_desktop_ui::i18n::tr("고유 값"));
            });
        }),
        6 => ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("workbook-cf-period").selected_text(designllm_desktop_ui::i18n::tr(label_of(&PERIODS, PERIODS[draft.period].0))).show_ui(ui, |ui| {
                for (index, (_, label)) in PERIODS.iter().enumerate() {
                    ui.selectable_value(&mut draft.period, index, designllm_desktop_ui::i18n::tr(label));
                }
            });
        }),
        7 => ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("workbook-cf-scale").selected_text(designllm_desktop_ui::i18n::tr(SCALES[draft.scale].0)).show_ui(ui, |ui| {
                for (index, (name, _)) in SCALES.iter().enumerate() {
                    ui.selectable_value(&mut draft.scale, index, designllm_desktop_ui::i18n::tr(name));
                }
            });
        }),
        8 => ui.horizontal(|ui| {
            ui.label(designllm_desktop_ui::i18n::tr("막대 색"));
            ui.add(egui::TextEdit::singleline(&mut draft.bar_color).desired_width(80.0));
            ui.checkbox(&mut draft.show_value, designllm_desktop_ui::i18n::tr("값 표시"));
        }),
        _ => ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("workbook-cf-icons").selected_text(designllm_desktop_ui::i18n::tr(ICON_LABELS[draft.icon_set])).show_ui(ui, |ui| {
                for (index, name) in ICON_LABELS.iter().enumerate() {
                    ui.selectable_value(&mut draft.icon_set, index, designllm_desktop_ui::i18n::tr(name));
                }
            });
            ui.checkbox(&mut draft.show_value, designllm_desktop_ui::i18n::tr("값 표시"));
        }),
    };
    if draft.kind == 8 {
        bar_form(ui, &mut draft.bar);
    }
    if draft.kind <= 6 {
        ui.horizontal(|ui| {
            ui.label(designllm_desktop_ui::i18n::tr("서식"));
            egui::ComboBox::from_id_salt("workbook-cf-highlight").selected_text(designllm_desktop_ui::i18n::tr(if draft.highlight < HIGHLIGHTS.len() { HIGHLIGHTS[draft.highlight].0 } else { "사용자 지정" })).show_ui(ui, |ui| {
                for (index, (name, fill, font)) in HIGHLIGHTS.iter().enumerate() {
                    if ui.selectable_value(&mut draft.highlight, index, designllm_desktop_ui::i18n::tr(name)).clicked() {
                        draft.fill = (*fill).to_owned();
                        draft.font_color = (*font).to_owned();
                    }
                }
                ui.selectable_value(&mut draft.highlight, HIGHLIGHTS.len(), designllm_desktop_ui::i18n::tr("사용자 지정"));
            });
        });
        if draft.highlight == HIGHLIGHTS.len() {
            ui.horizontal(|ui| {
                ui.label(designllm_desktop_ui::i18n::tr("채우기"));
                ui.add(egui::TextEdit::singleline(&mut draft.fill).desired_width(80.0));
                ui.label(designllm_desktop_ui::i18n::tr("글꼴 색"));
                ui.add(egui::TextEdit::singleline(&mut draft.font_color).desired_width(80.0));
                ui.checkbox(&mut draft.bold, designllm_desktop_ui::i18n::tr("굵게"));
                ui.checkbox(&mut draft.italic, designllm_desktop_ui::i18n::tr("기울임꼴"));
                ui.checkbox(&mut draft.strike, designllm_desktop_ui::i18n::tr("취소선"));
            });
        }
    }
    if draft.kind == 7 {
        ui.label(designllm_desktop_ui::i18n::tr("색조는 최소값, 중간값(50번째 백분위수), 최대값으로 정해집니다"));
    }
    ui.horizontal(|ui| {
        ui.label(designllm_desktop_ui::i18n::tr("적용 범위"));
        ui.add(egui::TextEdit::singleline(&mut draft.range).desired_width(160.0));
        ui.checkbox(&mut draft.stop_if_true, designllm_desktop_ui::i18n::tr("참이면 중지"));
    });
}

/// Evaluates the conditional formats of a sheet over its used cells and the rule ranges, and returns the overrides of the cells that
/// match. Rules that reach past the used area are evaluated only to a bounded margin.
pub fn cf_overrides(ws: &Worksheet) -> BTreeMap<(u32, u32), CfOverride> {
    if ws.conditional_formats.is_empty() {
        return BTreeMap::new();
    }
    let mut values: HashMap<(u32, u32), CfValue> = HashMap::new();
    let (mut used_rows, mut used_cols) = (1u32, 1u32);
    for (address, cell) in &ws.cells {
        if let Some((row, col)) = parse_address(address) {
            used_rows = used_rows.max(row);
            used_cols = used_cols.max(col);
            values.insert((row, col), cell_value(cell));
        }
    }
    let (mut rows, mut cols) = (used_rows, used_cols);
    for block in &ws.conditional_formats {
        for range in &block.ranges {
            if let Some((_, (bottom, right))) = range_bounds(range) {
                rows = rows.max(bottom.min(used_rows.saturating_add(200)));
                cols = cols.max(right.min(used_cols.saturating_add(50)));
            }
        }
    }
    evaluate(&ws.conditional_formats, &SheetValues(values), rows, cols)
}

fn cell_value(cell: &WorkbookCell) -> CfValue {
    if let Some(number) = cell.numeric_value {
        return CfValue::Number(number);
    }
    if cell.value_kind.as_deref() == Some("error") {
        return CfValue::Error(cell.display.clone());
    }
    if cell.display.is_empty() { CfValue::Blank } else { CfValue::Text(cell.display.clone()) }
}

struct SheetValues(HashMap<(u32, u32), CfValue>);

impl CfGrid for SheetValues {
    fn value(&self, row: u32, col: u32) -> CfValue {
        self.0.get(&(row, col)).cloned().unwrap_or(CfValue::Blank)
    }
}

/// The background of a cell after its conditional formats: a format fill, or a colour-scale fill.
pub fn cf_fill(overrides: &CfOverride) -> Option<Color32> {
    overrides.fill.as_deref().or(overrides.scale_fill.as_deref()).and_then(widgets::parse_hex)
}

/// The data bar and its optional zero axis.
pub fn paint_data_bar(painter: &egui::Painter, rect: Rect, bar: &DataBarMark) {
    let color = widgets::parse_hex(&bar.color).unwrap_or(Color32::from_rgb(0x63, 0x8E, 0xC6));
    let inside = rect.shrink(1.0);
    let start = inside.left() + inside.width() * bar.start.clamp(0.0, 1.0) as f32;
    let width = inside.width() * bar.fraction.clamp(0.0, 1.0) as f32;
    if width > 0.0 {
        let area = Rect::from_min_size(egui::pos2(start, inside.top()), egui::vec2(width, inside.height()));
        if bar.gradient {
            let tint = |channel: u8| (f32::from(channel) + (255.0 - f32::from(channel)) * 0.86).round() as u8;
            let light = Color32::from_rgb(tint(color.r()), tint(color.g()), tint(color.b()));
            let mut mesh = egui::Mesh::default();
            mesh.colored_vertex(area.left_top(), color);
            mesh.colored_vertex(area.right_top(), light);
            mesh.colored_vertex(area.right_bottom(), light);
            mesh.colored_vertex(area.left_bottom(), color);
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(0, 2, 3);
            painter.add(egui::Shape::mesh(mesh));
        } else {
            painter.rect_filled(area, 0.0, color);
        }
        if let Some(border) = bar.border_color.as_deref().and_then(widgets::parse_hex) {
            painter.rect_stroke(area, 0.0, Stroke::new(1.0, border), egui::StrokeKind::Inside);
        }
    }
    if let Some((position, color)) = &bar.axis {
        let x = inside.left() + inside.width() * position.clamp(0.0, 1.0) as f32;
        painter.vline(x, inside.y_range(), Stroke::new(1.0, widgets::parse_hex(color).unwrap_or(Color32::BLACK)));
    }
}

/// An icon of an icon set, drawn as a coloured dot from red (lowest) to green (highest).
pub fn paint_icon(painter: &egui::Painter, center: Pos2, icon: &IconMark) {
    let t = if icon.count <= 1 { 1.0 } else { icon.index as f32 / (icon.count - 1) as f32 };
    let color = if t < 0.5 {
        let s = t * 2.0;
        Color32::from_rgb(0xF8, 0x69 + ((0xEB - 0x69) as f32 * s) as u8, 0x6B + ((0x84 - 0x6B) as f32 * s) as u8)
    } else {
        let s = (t - 0.5) * 2.0;
        Color32::from_rgb(0xFF - ((0xFF - 0x63) as f32 * s) as u8, 0xEB - ((0xEB - 0xBE) as f32 * s) as u8, 0x84 - ((0x84 - 0x7B) as f32 * s) as u8)
    };
    painter.circle_filled(center, 4.0, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_builds_the_rule_the_engine_accepts() {
        let mut draft = CfDraft::new("A1:A5".into());
        draft.kind = 0;
        draft.operator = 6;
        draft.value1 = "1".into();
        draft.value2 = "10".into();
        let rule = draft.rule().unwrap();
        assert_eq!(serde_json::to_value(&rule.kind).unwrap(), json!({"type": "cell_is", "operator": "between", "formulas": ["1", "10"]}));
        assert_eq!(rule.format.as_ref().and_then(|f| f.fill.as_deref()), Some("#FFC7CE"));
        draft.value2.clear();
        assert!(draft.rule().is_err());
    }

    #[test]
    fn a_rule_round_trips_through_the_dialog() {
        let rule = WorkbookCfRule {
            priority: 2,
            stop_if_true: true,
            kind: WorkbookCfKind::TopBottom { bottom: true, percent: true, rank: 25 },
            format: Some(WorkbookDxf { fill: Some("#C6EFCE".into()), font_color: Some("#006100".into()), bold: Some(true), ..Default::default() }),
        };
        let draft = CfDraft::from_rule("B2:B9".into(), &rule);
        assert_eq!((draft.kind, draft.bottom, draft.percent, draft.rank.as_str(), draft.highlight), (3, true, true, "25", 2));
        assert_eq!(draft.rule().unwrap(), WorkbookCfRule { priority: 1, ..rule });
    }

    #[test]
    fn icon_sets_have_one_threshold_per_icon_and_the_x14_sets_are_offered() {
        assert_eq!(icon_thresholds("3Stars").iter().map(|p| p.value.as_str()).collect::<Vec<_>>(), ["0", "33", "67"]);
        assert_eq!(icon_thresholds("4Rating").iter().map(|p| p.value.as_str()).collect::<Vec<_>>(), ["0", "25", "50", "75"]);
        assert_eq!(icon_thresholds("5Boxes").iter().map(|p| p.value.as_str()).collect::<Vec<_>>(), ["0", "20", "40", "60", "80"]);
        for (index, name) in ICON_SETS.iter().enumerate() {
            let mut draft = CfDraft::new("A1:A5".into());
            draft.kind = 9;
            draft.icon_set = index;
            let rule = draft.rule().unwrap();
            let WorkbookCfKind::IconSet { points, .. } = &rule.kind else { panic!("not an icon set") };
            assert_eq!(points.len(), icon_thresholds(name).len(), "{name}");
            serde_json::from_value::<WorkbookCfRule>(serde_json::to_value(&rule).unwrap()).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        assert!(ICON_SETS.contains(&"3Stars") && ICON_SETS.contains(&"3Triangles") && ICON_SETS.contains(&"5Boxes"));
    }

    #[test]
    fn data_bar_paints_a_gradient_only_when_requested() {
        let draw = |gradient| {
            let ctx = egui::Context::default();
            ctx.run(egui::RawInput::default(), |ctx| {
                let painter = ctx.layer_painter(egui::LayerId::background());
                let bar = DataBarMark { start: 0.0, fraction: 0.5, color: "#638EC6".into(), show_value: true, gradient, border_color: None, axis: None };
                paint_data_bar(&painter, Rect::from_min_size(Pos2::ZERO, egui::vec2(100.0, 20.0)), &bar);
            }).shapes
        };
        let gradient = draw(true);
        let mesh = gradient.iter().find_map(|shape| match &shape.shape { egui::Shape::Mesh(mesh) => Some(mesh), _ => None }).unwrap();
        assert_ne!(mesh.vertices[0].color, mesh.vertices[1].color);
        assert!(draw(false).iter().all(|shape| !matches!(&shape.shape, egui::Shape::Mesh(_))));
    }

    #[test]
    fn a_data_bar_colour_must_be_hex_and_the_options_follow_the_dialog() {
        let mut draft = CfDraft::new("A1:A5".into());
        draft.kind = 8;
        assert_eq!(draft.bar.options().unwrap(), WorkbookDataBarOptions::default());
        draft.bar.border = true;
        draft.bar.border_color = "blue".into();
        assert!(draft.rule().unwrap_err().contains("#RRGGBB"));
        draft.bar.border_color = "#1E78D2".into();
        draft.bar.gradient = false;
        draft.bar.axis = 1;
        draft.bar.axis_color = "#202020".into();
        draft.bar.negative_fill = true;
        draft.bar.negative_fill_color = "#FF0000".into();
        let options = draft.bar.options().unwrap();
        assert_eq!(
            (options.gradient, options.border_color.as_deref(), options.axis, options.axis_color.as_deref(), options.negative_fill_color.as_deref(), options.negative_border_color.as_deref()),
            (false, Some("#1E78D2"), WorkbookDataBarAxis::Midpoint, Some("#202020"), Some("#FF0000"), None)
        );
        let rule = WorkbookCfRule { priority: 1, stop_if_true: false, kind: WorkbookCfKind::DataBar {
            min: WorkbookCfPoint { kind: "min".into(), value: String::new(), gte: true }, max: WorkbookCfPoint { kind: "max".into(), value: String::new(), gte: true },
            color: "#638EC6".into(), show_value: true, options: Some(options.clone()),
        }, format: None };
        assert_eq!(CfDraft::from_rule("A1:A5".into(), &rule).bar.options().unwrap(), options);
        draft.bar.axis = 2;
        assert_eq!(draft.bar.options().unwrap().axis_color, None);
        assert!(draft.rule().is_ok());
    }

    #[test]
    fn ranges_and_areas_are_one_based_and_normalised() {
        assert_eq!(range_bounds("D9:B2"), Some(((2, 2), (9, 4))));
        assert_eq!(area_text(2, 2, 9, 4), "B2:D9");
        assert_eq!(area_text(3, 3, 3, 3), "C3");
        assert_eq!(range_bounds("nonsense"), None);
    }

    #[test]
    fn evaluator_overrides_show_on_matching_cells() {
        let mut ws: Worksheet = serde_json::from_value(serde_json::json!({"name": "Data", "visible": true, "rows": 20, "columns": 10, "cells": {}})).unwrap();
        for (address, value) in [("A1", 5.0), ("A2", 15.0)] {
            let cell: WorkbookCell = serde_json::from_value(serde_json::json!({"input": value.to_string(), "display": value.to_string(), "bold": false, "italic": false, "numeric_value": value, "value_kind": "number"})).unwrap();
            ws.cells.insert(address.into(), cell);
        }
        ws.conditional_formats.push(designllm_contracts::WorkbookConditionalFormat {
            ranges: vec!["A1:A2".into()],
            rules: vec![WorkbookCfRule {
                priority: 1,
                stop_if_true: false,
                kind: WorkbookCfKind::CellIs { operator: "greaterThan".into(), formulas: vec!["10".into()] },
                format: Some(WorkbookDxf { fill: Some("#FFC7CE".into()), ..Default::default() }),
            }],
        });
        let overrides = cf_overrides(&ws);
        assert_eq!(overrides.len(), 1);
        assert_eq!(overrides[&(2, 1)].fill.as_deref(), Some("#FFC7CE"));
    }
}
