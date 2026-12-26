//! Drawing metadata shared by the workbook reader and page renderer.
use designllm_contracts::WorkbookCfPoint;

// shortcut: two-corner drawings have no extent in use, replace with a print flag when the workbook schema changes.
pub const SCREEN_ONLY_EXTENT: (i64, i64) = (-1, -1);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BarLayout {
    pub min: u8,
    pub max: u8,
    pub rtl: bool,
}

impl Default for BarLayout {
    fn default() -> Self {
        Self { min: 0, max: 100, rtl: false }
    }
}

impl BarLayout {
    // shortcut: keep non-default geometry with its threshold until WorkbookDataBarOptions has length and direction fields.
    // U+001F cannot occur in an XML threshold. Strip the view-only suffix before evaluation or XML output.
    pub fn attach(self, point: &mut WorkbookCfPoint) {
        if self != Self::default() {
            point.value.push_str(&format!("\x1f{},{},{}", self.min, self.max, self.rtl));
        }
    }

    pub fn take(point: &mut WorkbookCfPoint) -> Self {
        let Some((value, layout)) = point.value.split_once('\x1f') else { return Self::default() };
        let mut fields = layout.split(',');
        let parsed = (
            fields.next().and_then(|s| s.parse::<u8>().ok()),
            fields.next().and_then(|s| s.parse::<u8>().ok()),
            fields.next().and_then(|s| s.parse().ok()),
        );
        if let (Some(min), Some(max), Some(rtl)) = parsed {
            if min <= max && max <= 100 && fields.next().is_none() {
                point.value.truncate(value.len());
                return Self { min, max, rtl };
            }
        }
        Self::default()
    }
}
