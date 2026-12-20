//! Function categories, uncommitted argument drafts, and formula-bar insertion.


use super::*;
pub use serde_json::Value;

/// Recently used functions kept per view, newest first.
const RECENT_LIMIT: usize = 10;

/// The ribbon categories in ribbon order: the label as the ribbon shows it, then the functions by Excel's English name.
pub const CATEGORIES: &[(&str, &[&str])] = &[
    ("재무", &["DB", "DDB", "FV", "IPMT", "IRR", "MIRR", "NPER", "NPV", "PMT", "PPMT", "PV", "RATE", "SLN", "SYD", "XIRR", "XNPV"]),
    ("논리", &["AND", "FALSE", "IF", "IFERROR", "IFNA", "IFS", "NOT", "OR", "SWITCH", "TRUE", "XOR"]),
    ("텍스트", &["CHAR", "CLEAN", "CODE", "CONCAT", "DOLLAR", "EXACT", "FIND", "LEFT", "LEN", "LOWER", "MID", "PROPER", "REPLACE", "REPT", "RIGHT", "SEARCH", "SUBSTITUTE", "TEXT", "TEXTJOIN", "TRIM", "UPPER", "VALUE"]),
    ("날짜 및 시간", &["DATE", "DATEDIF", "DATEVALUE", "DAY", "DAYS", "DAYS360", "EDATE", "EOMONTH", "HOUR", "MINUTE", "MONTH", "NETWORKDAYS", "NOW", "SECOND", "TIME", "TIMEVALUE", "TODAY", "WEEKDAY", "WEEKNUM", "WORKDAY", "YEAR", "YEARFRAC"]),
    ("찾기/참조 영역", &["ADDRESS", "AREAS", "CHOOSE", "COLUMN", "COLUMNS", "HLOOKUP", "HYPERLINK", "INDEX", "INDIRECT", "LOOKUP", "MATCH", "OFFSET", "ROW", "ROWS", "TRANSPOSE", "VLOOKUP", "XLOOKUP", "XMATCH"]),
    ("수학/삼각", &["ABS", "ACOS", "AGGREGATE", "ASIN", "ATAN", "ATAN2", "CEILING", "COS", "DEGREES", "EVEN", "EXP", "FACT", "FLOOR", "GCD", "INT", "LCM", "LN", "LOG", "LOG10", "MOD", "MROUND", "ODD", "PI", "POWER", "PRODUCT", "QUOTIENT", "RADIANS", "RAND", "RANDBETWEEN", "ROUND", "ROUNDDOWN", "ROUNDUP", "SIGN", "SIN", "SQRT", "SUM", "SUMIF", "SUMIFS", "SUMPRODUCT", "SUMSQ", "TAN", "TRUNC"]),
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
pub const DIALOG_CATEGORY_LABELS: [&str; 12] =
    ["재무", "논리", "텍스트", "날짜/시간", "찾기/참조 영역", "수학/삼각", "통계", "공학", "큐브", "정보", "호환성", "웹"];

/// Labels of the 함수 삽입 dialog, as Korean keys (`tr` gives the English).
pub const DIALOG_TITLE: &str = "함수 마법사";
pub const SEARCH_LABEL: &str = "함수 검색:";
pub const CATEGORY_LABEL: &str = "범주 선택:";
pub const FUNCTION_LABEL: &str = "함수 선택:";
pub const OK_LABEL: &str = "확인";
pub const CANCEL_LABEL: &str = "취소";

/// The ribbon shows the first `LIBRARY_CATEGORY_COUNT` categories as buttons; the rest are under 함수 더 보기.
pub const LIBRARY_CATEGORY_COUNT: usize = 6;

/// The 함수 삽입 window: the search text, the category shown, and the function chosen in the list.
#[derive(Default)]
pub struct FunctionDialog {
    pub search: String,
    pub category: usize,
    pub selected: Option<&'static str>,
    pub arguments: Option<FunctionArguments>,
}

/// An uncommitted function. Its original cell is left alone until the user confirms.
pub struct FunctionArguments {
    pub name: &'static str,
    pub values: Vec<String>,
    pub requested: String,
    pub result: Option<String>,
    pub argument_requests: Vec<String>,
    pub argument_results: Vec<Option<String>>,
    pub last_change: std::time::Instant,
    pub help_index: usize,
    pub picking: Option<usize>,
    pub selection_before_pick: Option<((u32, u32), (u32, u32))>,
    pub target: (usize, u32, u32),
}

impl FunctionArguments {
    pub fn new(name: &'static str, target: (usize, u32, u32)) -> Self {
        let labels = argument_labels(name).len();
        let count = if argument_limit(name) == 0 { 0 } else if labels == 0 { 2 } else { labels };
        Self { name, values: vec![String::new(); count], requested: String::new(), result: None, argument_requests: vec![String::new(); count], argument_results: vec![None; count], last_change: std::time::Instant::now(), help_index: 0, picking: None, selection_before_pick: None, target }
    }

    pub fn formula(&self) -> String {
        let end = self.values.iter().rposition(|value| !value.trim().is_empty()).map_or(0, |index| index + 1);
        format!("={}({})", self.name, self.values[..end].join(","))
    }
}

/// Fixed arities and functions that accept repeated arguments.
pub fn argument_limit(name: &str) -> usize {
    if matches!(name, "IFS" | "COUNTIFS" | "SWITCH") { return 254; }
    if matches!(name, "AND" | "OR" | "XOR" | "CHOOSE" | "CONCAT" | "TEXTJOIN" | "NPV" | "CUBEVALUE"
        | "GCD" | "LCM" | "PRODUCT" | "SUM" | "SUMIFS" | "SUMPRODUCT" | "SUMSQ" | "AGGREGATE" | "AVEDEV" | "AVERAGE" | "AVERAGEA" | "AVERAGEIFS"
        | "COUNT" | "COUNTA" | "MAX" | "MAXA" | "MEDIAN" | "MIN" | "MINA" | "MODE" | "MODE.SNGL" | "MODE.MULT"
        | "GEOMEAN" | "HARMEAN" | "DEVSQ" | "KURT" | "SKEW" | "SKEW.P" | "STDEV" | "STDEV.S" | "STDEVA" | "STDEVP"
        | "STDEV.P" | "STDEVPA" | "VAR" | "VAR.S" | "VARA" | "VARP" | "VAR.P" | "VARPA" | "IMPRODUCT" | "IMSUM") { 255 }
    else { argument_labels(name).len() }
}

/// Known argument names and descriptions; functions without a description still accept arbitrary arguments.
pub fn argument_labels(name: &str) -> &'static [(&'static str, &'static str)] {
    match name {
        "SUM" | "AVERAGE" | "COUNT" | "MAX" | "MIN" => &[("숫자1", "계산할 숫자 또는 셀 범위입니다."), ("숫자2", "추가할 숫자 또는 셀 범위입니다.")],
        "IF" => &[("논리식", "참인지 검사할 조건입니다."), ("참일 때 값", "조건이 참일 때 반환할 값입니다."), ("거짓일 때 값", "조건이 거짓일 때 반환할 값입니다.")],
        "IFERROR" => &[("값", "오류인지 검사할 값입니다."), ("오류일 때 값", "오류가 발생하면 반환할 값입니다.")],
        "VLOOKUP" => &[("찾을 값", "첫 열에서 찾을 값입니다."), ("표 범위", "검색할 셀 범위입니다."), ("열 번호", "결과를 가져올 열의 번호입니다."), ("검색 방법", "FALSE는 정확히 일치하는 값을 찾습니다.")],
        "XLOOKUP" => &[("찾을 값", "검색 범위에서 찾으려는 값이나 셀 참조입니다."), ("검색 범위", "찾을 값을 포함한 범위입니다."), ("반환 범위", "결과를 가져올 범위입니다."), ("없을 때 값", "일치하는 값이 없으면 반환할 값입니다."), ("일치 방식", "정확히 일치하거나 가까운 값을 찾는 방식을 지정합니다."), ("검색 방향", "앞에서 또는 뒤에서 찾는 방식을 지정합니다.")],
        "ROUND" => &[("숫자", "반올림할 숫자입니다."), ("자릿수", "반올림할 자릿수입니다.")],
        "ROUNDUP" => &[("숫자", "0에서 멀어지도록 올릴 숫자입니다."), ("자릿수", "처리할 자릿수입니다.")],
        "ROUNDDOWN" => &[("숫자", "0에 가까워지도록 내릴 숫자입니다."), ("자릿수", "처리할 자릿수입니다.")],
        "SUMIF" => &[("조건 범위", "조건을 검사할 범위입니다."), ("조건", "더할 셀을 고르는 조건입니다."), ("합계 범위", "실제로 더할 셀 범위입니다.")],
        "COUNTIF" => &[("범위", "조건을 검사할 셀 범위입니다."), ("조건", "셀을 고르는 조건입니다.")],
        "SUMIFS" => &[("합계 범위", "실제로 더할 셀 범위입니다."), ("조건 범위", "조건을 검사할 셀 범위입니다."), ("조건", "더할 셀을 고르는 조건입니다.")],
        "AVERAGEIF" => &[("조건 범위", "조건을 검사할 셀 범위입니다."), ("조건", "셀을 고르는 조건입니다."), ("평균 범위", "평균을 계산할 셀 범위입니다.")],
        "AGGREGATE" => &[("함수 번호", "수행할 계산을 지정하는 번호입니다."), ("옵션 번호", "오류나 숨겨진 행의 처리 방법을 지정합니다."), ("범위", "계산에 사용할 값이나 셀 범위입니다."), ("추가 값", "일부 계산에 필요한 순위나 백분위입니다.")],
        "DOLLAR" => &[("숫자", "통화 형식으로 표시할 숫자입니다."), ("소수 자릿수", "표시할 소수 자릿수입니다.")],
        "DATE" => &[("연도", "만들 날짜의 연도를 나타내는 숫자입니다."), ("월", "만들 날짜의 월을 나타내는 숫자입니다."), ("일", "만들 날짜의 일을 나타내는 숫자입니다.")],
        "TIME" => &[("시", "만들 시간의 시를 나타내는 숫자입니다."), ("분", "만들 시간의 분을 나타내는 숫자입니다."), ("초", "만들 시간의 초를 나타내는 숫자입니다.")],
        "LEFT" | "RIGHT" => &[("텍스트", "일부를 가져올 텍스트입니다."), ("글자 수", "가져올 글자의 수입니다.")],
        "MID" => &[("텍스트", "일부를 가져올 텍스트입니다."), ("시작 위치", "가져오기를 시작할 글자의 위치입니다."), ("글자 수", "가져올 글자의 수입니다.")],
        "LEN" | "LOWER" | "UPPER" | "TRIM" => &[("텍스트", "처리할 텍스트 또는 셀 참조입니다.")],
        "TEXT" => &[("값", "텍스트로 변환해 표시할 숫자 또는 날짜입니다."), ("표시 형식", "값에 적용할 표시 형식입니다.")],
        "INDEX" => &[("범위", "결과를 가져올 셀 범위입니다."), ("행 번호", "범위 안에서 가져올 행 번호입니다."), ("열 번호", "범위 안에서 가져올 열 번호입니다."), ("영역 번호", "여러 참조 영역 중 사용할 영역 번호입니다. 생략할 수 있습니다.")],
        "MATCH" => &[("찾을 값", "검색 범위에서 찾으려는 값이나 셀 참조입니다."), ("검색 범위", "찾을 값을 포함한 범위입니다."), ("검색 방법", "값의 일치 방법을 정합니다.")],
        _ => crate::function_help::arguments(name).unwrap_or(&[]),
    }
}

pub fn function_description(name: &str) -> Option<&'static str> { crate::function_help::description(name) }

/// Repeats the appropriate description when a function accepts more values or condition pairs.
pub fn argument_label(name: &str, index: usize) -> Option<(&'static str, &'static str)> {
    let labels = argument_labels(name);
    if let Some(label) = labels.get(index) { return Some(*label); }
    if name == "AGGREGATE" { return Some(("추가 범위", "일부 집계에서 함께 계산할 추가 값 또는 범위입니다.")); }
    if matches!(name, "AND" | "OR" | "XOR") { return Some(("추가 조건", "참 또는 거짓으로 판정할 추가 조건입니다.")); }
    if name == "CHOOSE" { return Some(("추가 값", "번호에 따라 반환할 추가 선택 항목입니다.")); }
    if name == "CONCAT" { return Some(("추가 텍스트", "뒤에 이어 붙일 텍스트 또는 셀 범위입니다.")); }
    if name == "SUMPRODUCT" { return Some(("추가 배열", "같은 위치의 값끼리 곱할 추가 배열 또는 셀 범위입니다.")); }
    if matches!(name, "IMSUM" | "IMPRODUCT") { return Some(("추가 복소수", "계산에 포함할 추가 복소수입니다.")); }
    if name == "SWITCH" && index % 2 == 1 {
        return Some(("비교값 또는 기본값", "기준값과 비교할 값입니다. 마지막 하나만 남으면 기본값으로 사용합니다."));
    }
    let repeated = match name {
        "SUMIFS" | "AVERAGEIFS" if index >= 1 => 1 + (index - 1) % 2,
        "COUNTIFS" | "IFS" => index % 2,
        "SWITCH" if index >= 1 => 1 + (index - 1) % 2,
        "NPV" | "CUBEVALUE" => 1,
        "TEXTJOIN" => 2,
        _ if argument_limit(name) == 255 => return Some(("추가 값", "계산에 포함할 추가 숫자 또는 셀 범위입니다.")),
        _ => return None,
    };
    labels.get(repeated).copied()
}

/// Displays the first cells of a same-sheet range without replacing the selected formula cell.
pub fn range_preview(sheet: &designllm_contracts::Worksheet, text: &str) -> Option<String> {
    if !text.contains(':') { return None; }
    let ((top, left), (bottom, right)) = merge_range(text.trim())?;
    let mut values = Vec::new();
    for row in top..=bottom {
        for col in left..=right {
            if values.len() == 6 { values.push("…".into()); return Some(format!("[{}]", values.join(", "))); }
            let address = format!("{}{row}", column_name(col));
            values.push(sheet.cells.get(&address).map_or_else(|| "∅".to_owned(), |cell| if cell.display.is_empty() { "∅".into() } else { cell.display.clone() }));
        }
    }
    Some(format!("[{}]", values.join(", ")))
}

/// Resolves a sheet-qualified range for the argument preview.
pub fn range_preview_in_book(sheets: &[designllm_contracts::Worksheet], target: usize, text: &str) -> Option<String> {
    let text = text.trim();
    let (sheet, range) = if let Some(rest) = text.strip_prefix('\'') {
        let mut name = String::new();
        let mut chars = rest.char_indices().peekable();
        let end = loop {
            let (at, ch) = chars.next()?;
            if ch == '\'' {
                if chars.peek().is_some_and(|(_, next)| *next == '\'') { chars.next(); name.push('\''); }
                else { break at + 1; }
            } else { name.push(ch); }
        };
        let range = rest.get(end..)?.strip_prefix('!')?;
        (sheets.iter().find(|sheet| sheet.name.to_lowercase() == name.to_lowercase())?, range)
    } else if let Some((name, range)) = text.split_once('!') {
        if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.')) { return None; }
        (sheets.iter().find(|sheet| sheet.name.to_lowercase() == name.to_lowercase())?, range)
    } else {
        (sheets.get(target)?, text)
    };
    range_preview(sheet, range)
}

/// Puts `NAME()` on the formula bar at the cursor, with the cursor between the parentheses, and moves the function to the
/// front of the recently used list.
pub fn insert_function(grid: &mut GridState, name: &'static str) {
    insert_at_cursor(grid, &format!("{name}()"), name.chars().count() + 1);
    grid.function_dialog = None;
    grid.recent_functions.retain(|recent| *recent != name);
    grid.recent_functions.insert(0, name);
    grid.recent_functions.truncate(RECENT_LIMIT);
}

/// Puts `text` on the formula bar where its cursor is, replacing the selected part, and takes the focus. The formula bar
/// keeps the cursor it last had, so a ribbon command lands in the formula. A cell with a text that is not a formula gets
/// `=` plus `text`. `cursor` is the caret's char position inside `text`.
pub fn insert_at_cursor(grid: &mut GridState, text: &str, cursor: usize) {
    let (before, after, at) = insertion_parts(grid);
    grid.input = format!("{before}{text}{after}");
    let caret = at + cursor;
    grid.formula_cursor = Some((caret, caret));
    grid.formula_cursor_set = Some(caret);
    grid.focus = true;
}

pub fn preview_insertion(grid: &GridState, text: &str) -> String {
    let (before, after, _) = insertion_parts(grid);
    format!("{before}{text}{after}")
}

fn insertion_parts(grid: &GridState) -> (String, String, usize) {
    if grid.input.starts_with('=') {
        let chars: Vec<char> = grid.input.chars().collect();
        let (from, to) = grid.formula_cursor.unwrap_or((chars.len(), chars.len()));
        let from = from.min(chars.len());
        let to = to.min(chars.len()).max(from);
        (chars[..from].iter().collect::<String>(), chars[to..].iter().collect::<String>(), from)
    } else {
        ("=".to_owned(), String::new(), 1)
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

    #[test]
    fn every_listed_function_and_every_available_argument_has_korean_help() {
        for (_, names) in CATEGORIES {
            for &name in *names {
                let description = function_description(name).unwrap_or_else(|| panic!("{name} has no description"));
                assert!(description.chars().any(|c| ('가'..='힣').contains(&c)) && description.chars().count() >= 12, "{name}: {description}");
                let limit = argument_limit(name);
                if limit > 0 { assert!(!argument_labels(name).is_empty(), "{name} has no argument labels"); }
                for index in 0..limit {
                    let (label, help) = argument_label(name, index).unwrap_or_else(|| panic!("{name} argument {} has no help", index + 1));
                    assert!(!label.is_empty() && help.chars().any(|c| ('가'..='힣').contains(&c)) && help.chars().count() >= 10, "{name} argument {}: {help}", index + 1);
                }
            }
        }
        assert_eq!(argument_label("SUMIFS", 3).unwrap().0, "조건 범위");
        assert_eq!(argument_label("SUMIFS", 4).unwrap().0, "조건");
        assert_eq!(argument_labels("XLOOKUP").len(), 6);
        assert_eq!(argument_limit("LEN"), 1);
    }

    #[test]
    fn arguments_keep_empty_interior_positions_and_do_not_edit_the_grid() {
        let mut grid = GridState::default();
        grid.input = "=1+2".into();
        grid.formula_cursor = Some((3, 4));
        let mut draft = FunctionArguments::new("IF", (0, 1, 1));
        draft.values = vec!["A1>0".into(), String::new(), "3".into(), String::new()];
        assert_eq!(draft.formula(), "=IF(A1>0,,3)");
        assert_eq!(preview_insertion(&grid, &draft.formula()[1..]), "=1+IF(A1>0,,3)");
        assert_eq!(grid.input, "=1+2");
        assert!(FunctionArguments::new("PI", (0, 1, 1)).values.is_empty());
        assert_eq!(FunctionArguments::new("LEN", (0, 1, 1)).values.len(), 1);
        assert_eq!(argument_limit("IF"), 3);
        assert_eq!(argument_limit("SUM"), 255);
    }

    #[test]
    fn range_preview_is_bounded_and_shows_existing_values() {
        let sheet: designllm_contracts::Worksheet = serde_json::from_value(serde_json::json!({
            "name": "S", "visible": true, "rows": 2, "columns": 1,
            "cells": {"A1": {"input":"2", "display":"2", "bold":false, "italic":false, "color":null, "fill":null}},
        })).unwrap();
        assert_eq!(range_preview(&sheet, "A1:A2").as_deref(), Some("[2, ∅]"));
        assert_eq!(range_preview(&sheet, "A1:A1048576").as_deref(), Some("[2, ∅, ∅, ∅, ∅, ∅, …]"));
        assert_eq!(range_preview(&sheet, "B1:A1"), None);
        assert_eq!(range_preview(&sheet, "A1"), None);
    }

    #[test]
    fn range_preview_resolves_quoted_sheet_names_and_keeps_the_target_sheet() {
        let make = |name: &str, value: &str| serde_json::from_value::<designllm_contracts::Worksheet>(serde_json::json!({
            "name": name, "visible": true, "rows": 1, "columns": 1,
            "cells": {"A1": {"input": value, "display": value, "bold": false, "italic": false, "color": null, "fill": null}}
        })).unwrap();
        let sheets = [make("원본", "1"), make("O'Brien!자료", "7")];
        assert_eq!(range_preview_in_book(&sheets, 0, "A1:A1").as_deref(), Some("[1]"));
        assert_eq!(range_preview_in_book(&sheets, 0, "'O''Brien!자료'!A1:A1").as_deref(), Some("[7]"));
        assert_eq!(range_preview_in_book(&sheets, 0, "'없는 시트'!A1:A1"), None);
    }
}
