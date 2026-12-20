//! Pivot tables of a worksheet (X5-F): the layout that the desktop and MCP read and send. The engine computes the table from its
//! source range, writes the pivot cache and the pivot table part, and the grid shows the result as ordinary cells.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The summary function of a value field (`dataField/@subtotal`). Sum is the default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkbookPivotFunction {
    #[default]
    Sum,
    Count,
    Average,
    Max,
    Min,
    Product,
    CountNums,
    StdDev,
    StdDevP,
    Var,
    VarP,
}

/// `Show values as` of a value field: the value itself, or a share of the grand total, of its row or of its column.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkbookPivotShowAs {
    #[default]
    None,
    PercentOfTotal,
    PercentOfRow,
    PercentOfColumn,
}

/// The report layout (보고서 레이아웃): 압축 (compact), 개요 (outline) or 테이블 (tabular).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkbookPivotLayout {
    #[default]
    Compact,
    Outline,
    Tabular,
}

/// A value field (값 영역): `field` summarised by `function`, shown under `name` (default `함수 : 필드`) with an optional number format.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookPivotValue {
    pub field: String,
    #[serde(default)]
    pub function: WorkbookPivotFunction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number_format: Option<String>,
    #[serde(default)]
    pub show_as: WorkbookPivotShowAs,
}

/// A report filter (필터 영역) field. `item` is the one selected item (its label); absent means (모두).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookPivotPage {
    pub field: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
}

/// The items of a row or column field that are hidden (the check boxes cleared in the item list). `hidden` holds item labels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookPivotFilter {
    pub field: String,
    #[serde(default)]
    pub hidden: Vec<String>,
}

/// Sorts the items of a row or column field by their label (오름차순 or 내림차순).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookPivotSort {
    pub field: String,
    #[serde(default)]
    pub descending: bool,
}

/// The configuration of a pivot table. Field names are the source's header texts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookPivotSpec {
    #[serde(default)]
    pub rows: Vec<String>,
    #[serde(default)]
    pub columns: Vec<String>,
    #[serde(default)]
    pub pages: Vec<WorkbookPivotPage>,
    #[serde(default)]
    pub values: Vec<WorkbookPivotValue>,
    #[serde(default)]
    pub layout: WorkbookPivotLayout,
    /// 행 총합계: the total column at the right. Excel's `rowGrandTotals`.
    #[serde(default = "pivot_true")]
    pub row_grand_totals: bool,
    /// 열 총합계: the total row at the bottom. Excel's `colGrandTotals`.
    #[serde(default = "pivot_true")]
    pub column_grand_totals: bool,
    /// Row and column fields whose subtotals are off (부분합 없음).
    #[serde(default)]
    pub subtotals_off: Vec<String>,
    #[serde(default)]
    pub filters: Vec<WorkbookPivotFilter>,
    #[serde(default)]
    pub sorts: Vec<WorkbookPivotSort>,
    /// Built-in pivot style name, e.g. `PivotStyleLight16`. Absent means the default style.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
}

fn pivot_true() -> bool {
    true
}

impl Default for WorkbookPivotSpec {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            columns: Vec::new(),
            pages: Vec::new(),
            values: Vec::new(),
            layout: WorkbookPivotLayout::Compact,
            row_grand_totals: true,
            column_grand_totals: true,
            subtotals_off: Vec::new(),
            filters: Vec::new(),
            sorts: Vec::new(),
            style: None,
        }
    }
}

/// The source of a pivot table: a worksheet (zero-based index) and an A1 range whose first row holds the field names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookPivotSource {
    pub sheet: u32,
    pub range: String,
}

/// The items of one axis field, in display order, with the hidden ones listed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookPivotItems {
    pub field: String,
    pub items: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<String>,
}

/// A pivot table of a worksheet as the file holds it. `range` is the body (the page fields sit above it); `source_sheet` and
/// `source_range` name its data; `fields` lists the source's field names in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkbookPivotTable {
    pub name: String,
    pub source_sheet: String,
    pub source_range: String,
    pub range: String,
    pub fields: Vec<String>,
    pub spec: WorkbookPivotSpec,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<WorkbookPivotItems>,
}

/// The family of a built-in pivot style: `PivotStyleLight`, `PivotStyleMedium` or `PivotStyleDark`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkbookPivotStyleFamily {
    Light,
    Medium,
    Dark,
}

/// A built-in pivot style (`PivotStyleLight16`): its family, its number 1..=28 and its accent. Excel lays the numbers out in rows of
/// seven accents (none, then Accent 1 to 6), so the accent of number `n` is the column `(n - 1) % 7`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkbookPivotStyleLook {
    pub family: WorkbookPivotStyleFamily,
    pub number: u32,
    /// The accent as `#RRGGBB`: black for the first column, then the Office accents 1 to 6.
    pub accent: &'static str,
}

const PIVOT_STYLE_ACCENTS: [&str; 7] = ["#000000", "#4472C4", "#ED7D31", "#A5A5A5", "#FFC000", "#5B9BD5", "#70AD47"];

impl WorkbookPivotStyleLook {
    /// The look of a built-in style name such as `PivotStyleLight16`, `PivotStyleMedium1` or `PivotStyleDark28`. Any other name gives None.
    pub fn of(name: &str) -> Option<Self> {
        let (family, digits) = [
            ("PivotStyleLight", WorkbookPivotStyleFamily::Light),
            ("PivotStyleMedium", WorkbookPivotStyleFamily::Medium),
            ("PivotStyleDark", WorkbookPivotStyleFamily::Dark),
        ]
        .into_iter()
        .find_map(|(prefix, family)| name.strip_prefix(prefix).map(|digits| (family, digits)))?;
        let number: u32 = digits.parse().ok()?;
        if !(1..=28).contains(&number) || digits != number.to_string() {
            return None;
        }
        Some(Self { family, number, accent: PIVOT_STYLE_ACCENTS[((number - 1) % 7) as usize] })
    }

    /// The fill of the header rows: none on Light, the accent on Medium, a darker accent on Dark.
    pub fn header_fill(&self) -> Option<String> {
        match self.family {
            WorkbookPivotStyleFamily::Light => None,
            WorkbookPivotStyleFamily::Medium => Some(self.accent.to_owned()),
            WorkbookPivotStyleFamily::Dark => Some(mix_hex(self.accent, 0, 0.25)),
        }
    }

    /// The text colour of the header rows: the accent on Light, white on the filled header of Medium and Dark.
    pub fn header_text(&self) -> String {
        match self.family {
            WorkbookPivotStyleFamily::Light => self.accent.to_owned(),
            WorkbookPivotStyleFamily::Medium | WorkbookPivotStyleFamily::Dark => "#FFFFFF".to_owned(),
        }
    }

    /// The fill of the subtotal and grand total rows and columns: a light tint of the accent.
    pub fn total_fill(&self) -> String {
        let amount = match self.family {
            WorkbookPivotStyleFamily::Light => 0.8,
            WorkbookPivotStyleFamily::Medium => 0.6,
            WorkbookPivotStyleFamily::Dark => 0.75,
        };
        mix_hex(self.accent, 255, amount)
    }
}

/// `hex` (`#RRGGBB`) moved `amount` of the way toward the channel value `toward` (0 is black, 255 white).
fn mix_hex(hex: &str, toward: u8, amount: f32) -> String {
    let channel = |range: std::ops::Range<usize>| {
        let value = f32::from(u8::from_str_radix(&hex[range], 16).unwrap_or(0));
        (value + (f32::from(toward) - value) * amount).round() as u8
    };
    format!("#{:02X}{:02X}{:02X}", channel(1..3), channel(3..5), channel(5..7))
}

/// The style of a pivot table whose spec names none.
pub const DEFAULT_PIVOT_STYLE: &str = "PivotStyleLight16";

/// The built-in pivot style names in gallery order: Light, Medium and Dark, each numbered 1 to 28.
pub fn pivot_style_names() -> Vec<String> {
    ["Light", "Medium", "Dark"].into_iter().flat_map(|family| (1..=28).map(move |n| format!("PivotStyle{family}{n}"))).collect()
}

#[cfg(test)]
mod look_tests {
    use super::*;

    #[test]
    fn the_default_style_is_a_light_blue_accent_one() {
        let look = WorkbookPivotStyleLook::of("PivotStyleLight16").unwrap();
        assert_eq!((look.family, look.number, look.accent), (WorkbookPivotStyleFamily::Light, 16, "#4472C4"));
        assert_eq!(look.header_fill(), None);
        assert_eq!(look.header_text(), "#4472C4");
    }

    #[test]
    fn only_the_numbered_built_in_names_have_a_look() {
        assert!(WorkbookPivotStyleLook::of("PivotStyleMedium1").is_some());
        assert!(WorkbookPivotStyleLook::of("PivotStyleDark28").is_some());
        for name in ["PivotStyleLight0", "PivotStyleLight29", "PivotStyleLight016", "PivotStyleLight+5", "PivotStyleLight", "TableStyleLight1", ""] {
            assert_eq!(WorkbookPivotStyleLook::of(name), None, "{name}");
        }
    }

    #[test]
    fn the_first_column_is_black_and_the_fills_follow_the_family() {
        let none = WorkbookPivotStyleLook::of("PivotStyleMedium1").unwrap();
        assert_eq!(none.accent, "#000000");
        assert_eq!(none.header_fill().as_deref(), Some("#000000"));
        assert_eq!(none.header_text(), "#FFFFFF");
        let medium = WorkbookPivotStyleLook::of("PivotStyleMedium9").unwrap();
        assert_eq!(medium.accent, "#4472C4");
        assert_eq!(medium.header_fill().as_deref(), Some("#4472C4"));
        assert_eq!(medium.total_fill(), "#B4C7E7");
        let dark = WorkbookPivotStyleLook::of("PivotStyleDark9").unwrap();
        assert_eq!(dark.header_fill().as_deref(), Some("#335693"));
    }

    #[test]
    fn the_gallery_lists_every_built_in_name_once_in_order() {
        let names = pivot_style_names();
        assert_eq!(names.len(), 84);
        assert_eq!(names.first().map(String::as_str), Some("PivotStyleLight1"));
        assert_eq!(names.last().map(String::as_str), Some("PivotStyleDark28"));
        assert!(names.iter().all(|name| WorkbookPivotStyleLook::of(name).is_some()));
    }
}
