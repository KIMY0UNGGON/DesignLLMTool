//! The 함수 라이브러리 of the 수식 tab (X5-D): the ribbon categories, the 함수 삽입 dialog and the recently used list. A chosen
//! function goes onto the formula bar as `=NAME()`, as Excel does, and is committed like any other entry; choosing it sends no
//! change. Not built: the 함수 인수 dialog (Excel's argument names are not verified) and the 함수 더 보기 submenus. Category
//! membership follows Excel's standard categories and is not checked against Excel.

use super::*;
use eframe::egui;
use serde_json::Value;

/// Recently used functions kept per view, newest first.
const RECENT_LIMIT: usize = 10;

/// The ribbon categories in ribbon order: the label as the ribbon shows it, then the functions by Excel's English name.
pub(in crate::app) const CATEGORIES: &[(&str, &[&str])] = &[
    ("재무", &["DB", "DDB", "FV", "IPMT", "IRR", "MIRR", "NPER", "NPV", "PMT", "PPMT", "PV", "RATE", "SLN", "SYD", "XIRR", "XNPV"]),
    ("논리", &["AND", "FALSE", "IF", "IFERROR", "IFNA", "IFS", "NOT", "OR", "SWITCH", "TRUE", "XOR"]),
    ("텍스트", &["CHAR", "CLEAN", "CODE", "CONCAT", "EXACT", "FIND", "LEFT", "LEN", "LOWER", "MID", "PROPER", "REPLACE", "REPT", "RIGHT", "SEARCH", "SUBSTITUTE", "TEXT", "TEXTJOIN", "TRIM", "UPPER", "VALUE"]),
    ("날짜 및 시간", &["DATE", "DATEDIF", "DATEVALUE", "DAY", "DAYS", "DAYS360", "EDATE", "EOMONTH", "HOUR", "MINUTE", "MONTH", "NETWORKDAYS", "NOW", "SECOND", "TIME", "TIMEVALUE", "TODAY", "WEEKDAY", "WEEKNUM", "WORKDAY", "YEAR", "YEARFRAC"]),
    ("찾기/참조 영역", &["ADDRESS", "AREAS", "CHOOSE", "COLUMN", "COLUMNS", "HLOOKUP", "HYPERLINK", "INDEX", "INDIRECT", "LOOKUP", "MATCH", "OFFSET", "ROW", "ROWS", "TRANSPOSE", "VLOOKUP", "XLOOKUP", "XMATCH"]),
    ("수학/삼각", &["ABS", "ACOS", "ASIN", "ATAN", "ATAN2", "CEILING", "COS", "DEGREES", "EVEN", "EXP", "FACT", "FLOOR", "GCD", "INT", "LCM", "LN", "LOG", "LOG10", "MOD", "MROUND", "ODD", "PI", "POWER", "PRODUCT", "QUOTIENT", "RADIANS", "RAND", "RANDBETWEEN", "ROUND", "ROUNDDOWN", "ROUNDUP", "SIGN", "SIN", "SQRT", "SUM", "SUMIF", "SUMIFS", "SUMPRODUCT", "SUMSQ", "TAN", "TRUNC"]),
    // 함수 더 보기 (the ribbon shows these under one button). Members follow Excel's function library categories
    // (English: Statistical, Engineering, Cube, Information, Compatibility, Web). The Korean names are Excel 16's (see
    // label_truth_tests.rs).
    ("통계", &["AVEDEV", "AVERAGE", "AVERAGEA", "AVERAGEIF", "AVERAGEIFS", "BETA.DIST", "BETA.INV", "BINOM.DIST", "BINOM.DIST.RANGE", "BINOM.INV", "CHISQ.DIST", "CHISQ.DIST.RT", "CHISQ.INV", "CHISQ.INV.RT", "CHISQ.TEST", "CONFIDENCE.NORM", "CONFIDENCE.T", "CORREL", "COUNT", "COUNTA", "COUNTBLANK", "COUNTIF", "COUNTIFS", "COVARIANCE.P", "COVARIANCE.S", "DEVSQ", "EXPON.DIST", "F.DIST", "F.DIST.RT", "F.INV", "F.INV.RT", "F.TEST", "FISHER", "FISHERINV", "FORECAST", "FORECAST.ETS", "FORECAST.LINEAR", "FREQUENCY", "GAMMA", "GAMMA.DIST", "GAMMA.INV", "GAMMALN", "GAMMALN.PRECISE", "GAUSS", "GEOMEAN", "GROWTH", "HARMEAN", "HYPGEOM.DIST", "INTERCEPT", "KURT", "LARGE", "LINEST", "LOGEST", "LOGNORM.DIST", "LOGNORM.INV", "MAX", "MAXA", "MEDIAN", "MIN", "MINA", "MODE.MULT", "MODE.SNGL", "NEGBINOM.DIST", "NORM.DIST", "NORM.INV", "NORM.S.DIST", "NORM.S.INV", "PEARSON", "PERCENTILE.EXC", "PERCENTILE.INC", "PERCENTRANK.EXC", "PERCENTRANK.INC", "PERMUT", "PERMUTATIONA", "PHI", "POISSON.DIST", "PROB", "QUARTILE.EXC", "QUARTILE.INC", "RANK.AVG", "RANK.EQ", "RSQ", "SKEW", "SKEW.P", "SLOPE", "SMALL", "STANDARDIZE", "STDEV.P", "STDEV.S", "STDEVA", "STDEVPA", "STEYX", "T.DIST", "T.DIST.2T", "T.DIST.RT", "T.INV", "T.INV.2T", "T.TEST", "TREND", "TRIMMEAN", "VAR.P", "VAR.S", "VARA", "VARPA", "WEIBULL.DIST", "Z.TEST"]),
    ("공학", &["BESSELI", "BESSELJ", "BESSELK", "BESSELY", "BIN2DEC", "BIN2HEX", "BIN2OCT", "BITAND", "BITLSHIFT", "BITOR", "BITRSHIFT", "BITXOR", "COMPLEX", "CONVERT", "DEC2BIN", "DEC2HEX", "DEC2OCT", "DELTA", "ERF", "ERF.PRECISE", "ERFC", "ERFC.PRECISE", "GESTEP", "HEX2BIN", "HEX2DEC", "HEX2OCT", "IMABS", "IMAGINARY", "IMARGUMENT", "IMCONJUGATE", "IMCOS", "IMCOSH", "IMCOT", "IMCSC", "IMCSCH", "IMDIV", "IMEXP", "IMLN", "IMLOG10", "IMLOG2", "IMPOWER", "IMPRODUCT", "IMREAL", "IMSEC", "IMSECH", "IMSIN", "IMSINH", "IMSQRT", "IMSUB", "IMSUM", "IMTAN", "OCT2BIN", "OCT2DEC", "OCT2HEX"]),
    ("정육면체", &["CUBEKPIMEMBER","CUBEMEMBER", "CUBEMEMBERPROPERTY", "CUBERANKEDMEMBER", "CUBESET", "CUBESETCOUNT", "CUBEVALUE"]),
    ("정보", &["CELL", "ERROR.TYPE", "INFO", "ISBLANK", "ISERR", "ISERROR", "ISEVEN", "ISFORMULA", "ISLOGICAL", "ISNA", "ISNONTEXT", "ISNUMBER", "ISODD", "ISREF", "ISTEXT", "N", "NA", "SHEET", "SHEETS", "TYPE"]),
    ("호환성", &["BETADIST", "BETAINV", "BINOMDIST", "CHIDIST", "CHIINV", "CHITEST", "CONFIDENCE", "COVAR", "CRITBINOM", "EXPONDIST", "FDIST", "FINV", "FTEST", "GAMMADIST", "GAMMAINV", "HYPGEOMDIST", "LOGINV", "LOGNORMDIST", "MODE", "NEGBINOMDIST", "NORMDIST", "NORMINV", "NORMSDIST", "NORMSINV", "PERCENTILE", "PERCENTRANK", "POISSON", "QUARTILE", "RANK", "STDEV", "STDEVP", "TDIST", "TINV", "TTEST", "VAR", "VARP", "WEIBULL", "ZTEST"]),
    ("웹", &["ENCODEURL", "FILTERXML", "WEBSERVICE"]),
];

/// The 함수 삽입 dialog's category names, one per `CATEGORIES` entry in the same order. The dialog says 날짜/시간 and 큐브 where the
/// ribbon and 함수 더 보기 say 날짜 및 시간 and 정육면체.
pub(super) const DIALOG_CATEGORY_LABELS: [&str; 12] =
    ["재무", "논리", "텍스트", "날짜/시간", "찾기/참조 영역", "수학/삼각", "통계", "공학", "큐브", "정보", "호환성", "웹"];

/// Labels of the 함수 삽입 dialog, as Korean keys (`tr` gives the English).
pub(super) const DIALOG_TITLE: &str = "함수 마법사";
pub(super) const SEARCH_LABEL: &str = "함수 검색:";
pub(super) const CATEGORY_LABEL: &str = "범주 선택:";
pub(super) const FUNCTION_LABEL: &str = "함수 선택:";
pub(super) const OK_LABEL: &str = "확인";
pub(super) const CANCEL_LABEL: &str = "취소";

/// The ribbon shows the first `LIBRARY_CATEGORY_COUNT` categories as buttons; the rest are under 함수 더 보기.
pub(in crate::app) const LIBRARY_CATEGORY_COUNT: usize = 6;

/// The 함수 삽입 window: the search text, the category shown, and the function chosen in the list.
#[derive(Default)]
pub(super) struct FunctionDialog {
    search: String,
    category: usize,
    selected: Option<&'static str>,
}

/// Puts `NAME()` on the formula bar at the cursor, with the cursor between the parentheses, and moves the function to the
/// front of the recently used list.
fn insert_function(grid: &mut GridState, name: &'static str) {
    insert_at_cursor(grid, &format!("{name}()"), name.chars().count() + 1);
    grid.function_dialog = None;
    grid.recent_functions.retain(|recent| *recent != name);
    grid.recent_functions.insert(0, name);
    grid.recent_functions.truncate(RECENT_LIMIT);
}

/// Puts `text` on the formula bar where its cursor is, replacing the selected part, and takes the focus. The formula bar
/// keeps the cursor it last had, so a ribbon command lands in the formula. A cell with a text that is not a formula gets
/// `=` plus `text`. `cursor` is the caret's char position inside `text`.
pub(in crate::app) fn insert_at_cursor(grid: &mut GridState, text: &str, cursor: usize) {
    let (before, after, at) = if grid.input.starts_with('=') {
        let chars: Vec<char> = grid.input.chars().collect();
        let (from, to) = grid.formula_cursor.unwrap_or((chars.len(), chars.len()));
        let from = from.min(chars.len());
        let to = to.min(chars.len()).max(from);
        (chars[..from].iter().collect::<String>(), chars[to..].iter().collect::<String>(), from)
    } else {
        ("=".to_owned(), String::new(), 1)
    };
    grid.input = format!("{before}{text}{after}");
    let caret = at + cursor;
    grid.formula_cursor = Some((caret, caret));
    grid.formula_cursor_set = Some(caret);
    grid.focus = true;
}

impl DesktopApp {
    /// `workbook.function_insert_dialog` opens the 함수 삽입 window, on the category named by `category` when given.
    /// `workbook.function_insert` puts the function named by `name` on the formula bar.
    pub(in crate::app) fn workbook_function_command(&mut self, id: &str, args: &Value) -> Result<(), String> {
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook()).ok_or("통합 문서가 아닙니다")?;
        let grid = self.workbook_grids.get_mut(&active.id).ok_or("셀을 선택해 주세요")?;
        match id {
            "workbook.function_insert_dialog" => {
                let category = args.get("category").and_then(Value::as_u64).map_or(0, |index| index as usize).min(CATEGORIES.len() - 1);
                grid.function_dialog = Some(FunctionDialog { category, ..FunctionDialog::default() });
            }
            "workbook.function_insert" => {
                let wanted = args.get("name").and_then(Value::as_str).unwrap_or_default();
                let name = CATEGORIES.iter().flat_map(|(_, names)| names.iter().copied()).find(|known| *known == wanted).ok_or("알 수 없는 함수입니다")?;
                insert_function(grid, name);
            }
            _ => return Err(format!("알 수 없는 함수 명령입니다: {id}")),
        }
        Ok(())
    }

    /// The 함수 삽입 window: the search text, the category, the functions (of every category while searching), 확인 and 취소.
    pub(in crate::app) fn draw_function_dialog(&mut self, ctx: &egui::Context) {
        let Some(active) = self.active.as_ref().filter(|a| a.kind.is_workbook()) else { return };
        let Some(grid) = self.workbook_grids.get_mut(&active.id) else { return };
        let Some(dialog) = grid.function_dialog.as_mut() else { return };
        let (mut open, mut confirm, mut cancel) = (true, false, false);
        egui::Window::new(crate::i18n::tr(DIALOG_TITLE))
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::tr(SEARCH_LABEL));
                    ui.text_edit_singleline(&mut dialog.search);
                });
                let needle = dialog.search.trim().to_ascii_uppercase();
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::tr(CATEGORY_LABEL));
                    egui::ComboBox::from_id_salt("function-category").selected_text(crate::i18n::tr(DIALOG_CATEGORY_LABELS[dialog.category])).show_ui(ui, |ui| {
                        for (index, label) in DIALOG_CATEGORY_LABELS.iter().enumerate() {
                            ui.selectable_value(&mut dialog.category, index, crate::i18n::tr(label));
                        }
                    });
                });
                let names: Vec<&'static str> = if needle.is_empty() {
                    CATEGORIES[dialog.category].1.to_vec()
                } else {
                    CATEGORIES.iter().flat_map(|(_, names)| names.iter().copied()).filter(|name| name.contains(needle.as_str())).collect()
                };
                ui.label(crate::i18n::tr(FUNCTION_LABEL));
                egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                    for name in names {
                        if ui.selectable_label(dialog.selected == Some(name), name).clicked() {
                            dialog.selected = Some(name);
                        }
                    }
                });
                ui.horizontal(|ui| {
                    confirm = ui.add_enabled_ui(dialog.selected.is_some(), |ui| ui.button(crate::i18n::tr(OK_LABEL)).clicked()).inner;
                    cancel = ui.button(crate::i18n::tr(CANCEL_LABEL)).clicked();
                });
            });
        if !open {
            cancel = true;
        }
        if cancel {
            grid.function_dialog = None;
        } else if confirm {
            let chosen = grid.function_dialog.as_ref().and_then(|dialog| dialog.selected);
            if let Some(name) = chosen {
                insert_function(grid, name);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_function_is_listed_once_by_its_excel_name() {
        let mut seen = std::collections::BTreeSet::new();
        for (_, names) in CATEGORIES {
            for name in names.iter() {
                assert!(seen.insert(*name), "{name} is listed twice");
                assert!(name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'.'), "{name} is not an Excel function name");
            }
        }
    }
}
