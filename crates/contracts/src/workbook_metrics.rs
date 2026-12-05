//! Print metrics of a workbook's Normal-style font, as Excel lays out printed sheets.
//!
//! Excel prints on a 600 dpi device grid: a column is a whole number of device pixels, and so is a default row. One device
//! pixel is 0.12 pt. The values below are measured from Excel's PDF output (ExportAsFixedFormat, 100 %, Excel 16 on Windows
//! with Print to PDF; the calibration sheets are in target/agile/x5/e/grid). Fonts not in the table use an estimate.

/// One device pixel of Excel's print grid (600 dpi), in points.
pub const DEVICE_PT: f64 = 0.12;

/// Default row height used for a font that is not in the table, relative to the screen default row height.
/// The four measured fonts give 7.83 to 8.34 device pixels per screen point; 8.15 is their mean.
const FALLBACK_ROW_PX_PER_PT: f64 = 8.15;

/// Print metrics of one Normal-style font at one size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PrintMetrics {
    /// Digit width in device pixels (the widest digit at 600 dpi).
    pub digit_px: u32,
    /// Characters Excel adds to a displayed column width in the file (stored width = displayed width + padding).
    pub padding: f64,
    /// Displayed width of a column without a stored width, in characters.
    pub default_width: f64,
    /// Printed height of a default row, in device pixels.
    pub default_row_px: f64,
    /// Default row height on screen, in points, as Excel stores it in `sheetFormatPr/@defaultRowHeight`.
    pub screen_row_pt: f64,
    /// True when the font and size are in the measured table.
    pub measured: bool,
}

/// Font family key of the measured table, or `None` for other families.
fn family_key(family: &str) -> Option<&'static str> {
    match family.trim().to_ascii_lowercase().as_str() {
        "맑은 고딕" | "malgun gothic" => Some("malgun"),
        "calibri" => Some("calibri"),
        "arial" => Some("arial"),
        "굴림" | "gulim" => Some("gulim"),
        _ => None,
    }
}

/// The print metrics of a Normal-style font. `screen_row_pt` is the sheet's `defaultRowHeight` when the file has one.
pub fn print_metrics(family: &str, size_pt: f64, screen_row_pt: Option<f64>) -> PrintMetrics {
    let measured = match (family_key(family), size_pt) {
        (Some("malgun"), s) if s == 11.0 => Some((51, 149.0 / 256.0, 8.08, 139.0, 17.0)),
        (Some("calibri"), s) if s == 11.0 => Some((47, 162.0 / 256.0, 8.09, 121.0, 14.5)),
        (Some("arial"), s) if s == 10.0 => Some((46, 162.0 / 256.0, 8.09, 103.0, 12.5)),
        (Some("gulim"), s) if s == 9.0 => Some((43, 179.0 / 256.0, 8.1, 94.0, 12.0)),
        _ => None,
    };
    if let Some((digit_px, padding, default_width, default_row_px, table_screen_pt)) = measured {
        return PrintMetrics {
            digit_px,
            padding,
            default_width,
            default_row_px,
            screen_row_pt: screen_row_pt.filter(|v| *v > 0.0).unwrap_or(table_screen_pt),
            measured: true,
        };
    }
    // Estimate: digits are about 0.55 em wide, and the 30-device-pixel column padding is the same for all fonts we measured.
    let size = if size_pt > 0.0 { size_pt } else { 11.0 };
    let digit_px = (0.55 * size / 72.0 * 600.0).round().max(1.0) as u32;
    let screen = screen_row_pt.filter(|v| *v > 0.0).unwrap_or(15.0);
    PrintMetrics {
        digit_px,
        padding: 30.0 / f64::from(digit_px),
        default_width: 8.09,
        default_row_px: (screen * FALLBACK_ROW_PX_PER_PT).round(),
        screen_row_pt: screen,
        measured: false,
    }
}

/// Characters Excel adds to a displayed column width when it stores the width of a column in this font.
pub fn normal_width_padding(family: &str, size_pt: f64) -> f64 {
    print_metrics(family, size_pt, None).padding
}

/// Width of a column in device pixels for a displayed width in characters. Excel stores `width + padding` in 1/256 units and
/// lays the column out as `TRUNC(((256 * stored + TRUNC(128 / digit)) / 256) * digit)` pixels.
pub fn column_device_px(display: f64, metrics: &PrintMetrics) -> f64 {
    let digit = f64::from(metrics.digit_px.max(1));
    let stored = ((display.max(0.0) + metrics.padding) * 256.0).trunc();
    (((stored + (128.0 / digit).trunc()) / 256.0) * digit).trunc().max(0.0)
}

/// Width of the row-heading column (print headings) in device pixels. It holds three digits, and each further digit of the
/// largest row number adds one digit width. Excel 16 PDF (headings calibration): `(digits + 0.5) * digit + 8.5` pixels for
/// Malgun Gothic 11 (51 px digit), Calibri 11 (47) and Gulim 9 (43) alike.
pub fn row_heading_device_px(largest_row: u32, metrics: &PrintMetrics) -> f64 {
    let digits = largest_row.max(1).to_string().len().max(3) as f64;
    (digits + 0.5) * f64::from(metrics.digit_px) + 8.5
}

/// Height of a row in device pixels for a height in points. The printed height scales with the font's default row:
/// a row of the screen default height prints as the printed default row.
pub fn row_device_px(height_pt: f64, metrics: &PrintMetrics) -> f64 {
    (height_pt.max(0.0) * metrics.default_row_px / metrics.screen_row_pt).floor()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measured_columns_match_excel_print_pixels() {
        // Excel 16 PDF (grid calibration): displayed widths 1, 2, 5, 8.43, 10, 12 in Malgun Gothic 11.
        let m = print_metrics("Malgun Gothic", 11.0, Some(17.0));
        let px: Vec<f64> = [1.0, 2.0, 5.0, 8.43, 10.0, 12.0].iter().map(|w| column_device_px(*w, &m)).collect();
        assert_eq!(px, vec![81.0, 132.0, 285.0, 459.0, 540.0, 642.0]);
        // Default column (StandardWidth 8.08) prints 442 device pixels (53.04 pt).
        assert_eq!(column_device_px(m.default_width, &m), 442.0);
    }

    #[test]
    fn measured_rows_match_excel_print_pixels() {
        let m = print_metrics("Malgun Gothic", 11.0, Some(17.0));
        assert!((m.default_row_px * DEVICE_PT - 16.68).abs() < 1e-9);
        let rows: Vec<f64> = [13.0, 15.75, 17.0, 20.0, 50.0].iter().map(|h| row_device_px(*h, &m)).collect();
        assert_eq!(rows, vec![106.0, 128.0, 139.0, 163.0, 408.0]);
        let c = print_metrics("Calibri", 11.0, Some(14.5));
        assert!((c.default_row_px * DEVICE_PT - 14.52).abs() < 1e-9);
        assert_eq!(row_device_px(13.0, &c), 108.0);
    }

    #[test]
    fn padding_matches_stored_widths() {
        // Excel stores displayed width 1 as 405/256 in Malgun Gothic 11 and as 418/256 in Calibri 11.
        assert_eq!(((1.0 + normal_width_padding("Malgun Gothic", 11.0)) * 256.0).trunc(), 405.0);
        assert_eq!(((1.0 + normal_width_padding("Calibri", 11.0)) * 256.0).trunc(), 418.0);
        assert!(normal_width_padding("Unknown Sans", 0.0) > 0.0);
    }
}
