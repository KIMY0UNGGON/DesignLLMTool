//! Where Excel puts a line of text inside a cell.
//!
//! Measured from Excel 16 PDF output of calibration sheets (30 pt rows, one 'H' per cell, 8 to 18 pt, Malgun Gothic,
//! Calibri, Arial, Gulim, Dotum, Batang and Times New Roman; Aptos Narrow was substituted by Arial on the measuring machine).
//! Each value is in device pixels at 600 dpi (1 px = 0.12 pt). The cell edges are the centres of the thin border lines,
//! which lie 4 px (0.48 pt) inside the margin; `ascent` and `descent` are the GDI TEXTMETRIC values at the same device size
//! (`round(size_pt * 600 / 72)` px em).
//!
//! Vertical: a top-aligned line's baseline is `top + ascent + pad_top`; a bottom-aligned line's is
//! `bottom - descent - pad_bottom`; a centred line's is `top + floor((row - (ascent + descent)) / 2) + ascent + pad_centre`.
//! Horizontal: a left-aligned origin sits `inset` from the left edge, a right-aligned advance ends `inset` from the right
//! edge, and a centred advance is centred and then shifted right by `CENTRE_SHIFT_PX`.

/// Device pixels per point at 600 dpi.
pub const DEVICE_PT: f64 = 0.12;
/// Right shift of centred text relative to the cell centre, device px (mean of the calibration, 3.8 +- 0.5 px).
pub const CENTRE_SHIFT_PX: f64 = 3.8;

/// Measured sizes in points, in table order.
const SIZES: [f64; 8] = [8.0, 9.0, 10.0, 11.0, 12.0, 14.0, 16.0, 18.0];

/// Per-face measurements at [`SIZES`].
struct Face {
    ascent: [f64; 8],
    descent: [f64; 8],
    pad_top: [f64; 8],
    pad_bottom: [f64; 8],
    pad_centre: [f64; 8],
    inset: [f64; 8],
}

const MALGUN: Face = Face {
    ascent: [72.0, 81.0, 89.0, 100.0, 108.0, 126.0, 142.0, 162.0],
    descent: [17.0, 19.0, 21.0, 23.0, 25.0, 29.0, 33.0, 37.0],
    pad_top: [4.0, 4.0, 4.0, 4.0, 4.0, 4.0, 4.0, 4.0],
    pad_bottom: [9.0, 15.0, 18.0, 16.0, 14.0, 18.0, 27.0, 19.0],
    pad_centre: [-3.0, -3.0, -3.0, -4.0, -4.0, -5.0, -5.0, -6.0],
    inset: [14.0, 15.0, 16.0, 17.0, 18.0, 20.0, 23.0, 25.0],
};

const CALIBRI: Face = Face {
    ascent: [64.0, 71.0, 79.0, 88.0, 95.0, 111.0, 127.0, 143.0],
    descent: [18.0, 20.0, 22.0, 25.0, 27.0, 31.0, 36.0, 40.0],
    pad_top: [4.0, 4.0, 4.0, 4.0, 4.0, 4.0, 4.0, 4.0],
    pad_bottom: [3.0, 6.0, 4.0, 5.0, 3.0, 8.0, 7.0, 7.0],
    pad_centre: [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    inset: [13.0, 14.0, 15.0, 16.0, 17.0, 19.0, 21.0, 23.0],
};

const ARIAL: Face = Face {
    ascent: [60.0, 67.0, 74.0, 83.0, 90.0, 105.0, 119.0, 135.0],
    descent: [15.0, 16.0, 18.0, 20.0, 22.0, 26.0, 30.0, 33.0],
    pad_top: [6.0, 6.0, 7.0, 7.0, 7.0, 8.0, 8.0, 9.0],
    pad_bottom: [2.0, 5.0, 3.0, 6.0, 8.0, 4.0, 4.0, 6.0],
    pad_centre: [1.0, 1.0, 2.0, 1.0, 2.0, 2.0, 2.0, 3.0],
    inset: [14.0, 15.0, 16.0, 17.0, 18.0, 21.0, 23.0, 25.0],
};

const GULIM: Face = Face {
    ascent: [58.0, 64.0, 71.0, 79.0, 86.0, 100.0, 114.0, 129.0],
    descent: [9.0, 11.0, 12.0, 13.0, 14.0, 17.0, 19.0, 21.0],
    pad_top: [13.0, 15.0, 16.0, 17.0, 18.0, 21.0, 24.0, 26.0],
    pad_bottom: [4.0, 10.0, 9.0, 8.0, 7.0, 9.0, 15.0, 13.0],
    pad_centre: [4.0, 5.0, 6.0, 7.0, 7.0, 8.0, 9.0, 10.0],
    inset: [14.0, 15.0, 16.0, 18.0, 19.0, 21.0, 23.0, 26.0],
};

const DOTUM: Face = Face {
    inset: [14.0, 15.0, 16.0, 18.0, 19.0, 21.0, 24.0, 26.0],
    ..GULIM
};

const BATANG: Face = Face {
    inset: [14.0, 16.0, 17.0, 18.0, 19.0, 22.0, 24.0, 27.0],
    ..GULIM
};

const TIMES: Face = Face {
    ascent: [60.0, 67.0, 74.0, 82.0, 90.0, 104.0, 119.0, 134.0],
    descent: [16.0, 18.0, 20.0, 22.0, 24.0, 28.0, 32.0, 36.0],
    pad_top: [7.0, 7.0, 8.0, 8.0, 8.0, 9.0, 10.0, 10.0],
    pad_bottom: [5.0, 3.0, 6.0, 4.0, 6.0, 6.0, 7.0, 7.0],
    pad_centre: [2.0, 1.0, 2.0, 2.0, 2.0, 3.0, 3.0, 3.0],
    inset: [13.0, 14.0, 15.0, 16.0, 17.0, 19.0, 21.0, 23.0],
};

/// Placement of one font at one size, in device pixels at 600 dpi.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub ascent: f64,
    pub descent: f64,
    pub pad_top: f64,
    pub pad_bottom: f64,
    pub pad_centre: f64,
    pub inset: f64,
}

impl Placement {
    /// Baseline offset below the top edge of a top-aligned line, in points at scale 1.
    pub fn top_baseline_pt(&self) -> f64 {
        (self.ascent + self.pad_top) * DEVICE_PT
    }

    /// Baseline offset above the bottom edge of a bottom-aligned line, in points at scale 1.
    pub fn bottom_baseline_pt(&self) -> f64 {
        (self.descent + self.pad_bottom) * DEVICE_PT
    }

    /// Baseline offset below the top edge of a centred line in a box `box_pt` high (a row, or one line pitch of wrapped
    /// text), in points. The box height and the offset are in the same units: device px at 600 dpi times [`DEVICE_PT`].
    pub fn centre_offset_pt(&self, box_pt: f64) -> f64 {
        let box_px = (box_pt / DEVICE_PT).round();
        let line = self.ascent + self.descent;
        ((box_px - line) / 2.0).floor() * DEVICE_PT + (self.ascent + self.pad_centre) * DEVICE_PT
    }

    /// Inset of the text from the cell edge, in points at scale 1.
    pub fn inset_pt(&self) -> f64 {
        self.inset * DEVICE_PT
    }
}

/// The measured face that a font family uses. Families not measured use Arial, a neutral sans face.
fn face_of(family: &str) -> &'static Face {
    let name = family.trim();
    match name.to_ascii_lowercase().as_str() {
        "malgun gothic" | "맑은 고딕" => &MALGUN,
        "calibri" => &CALIBRI,
        "gulim" | "굴림" => &GULIM,
        "dotum" | "돋움" => &DOTUM,
        "batang" | "바탕" => &BATANG,
        "times new roman" => &TIMES,
        // Aptos Narrow was not installed on the measuring machine (Excel printed it in Arial), so it is unmeasured here.
        "arial" | "aptos narrow" => &ARIAL,
        _ => &ARIAL,
    }
}

/// Linear interpolation of `values` (indexed by [`SIZES`]) at `size_pt`, clamped to the measured range.
fn interpolate(values: &[f64; 8], size_pt: f64) -> f64 {
    if size_pt <= SIZES[0] {
        return values[0];
    }
    if size_pt >= SIZES[7] {
        return values[7];
    }
    let i = SIZES.iter().rposition(|&s| s <= size_pt).unwrap_or(0).min(6);
    let t = (size_pt - SIZES[i]) / (SIZES[i + 1] - SIZES[i]);
    values[i] + (values[i + 1] - values[i]) * t
}

/// Font metric in device px: interpolated in device px between the measured sizes, scaled from the nearest one outside.
fn metric_px(values: &[f64; 8], size_pt: f64) -> f64 {
    let px = |s: f64| (s * 600.0 / 72.0).round();
    let p = px(size_pt);
    if size_pt <= SIZES[0] {
        return values[0] * p / px(SIZES[0]);
    }
    if size_pt >= SIZES[7] {
        return values[7] * p / px(SIZES[7]);
    }
    let i = SIZES.iter().rposition(|&s| s <= size_pt).unwrap_or(0).min(6);
    let t = (p - px(SIZES[i])) / (px(SIZES[i + 1]) - px(SIZES[i]));
    values[i] + (values[i + 1] - values[i]) * t
}

/// Placement of `family` at `size_pt` points.
pub fn placement(family: &str, size_pt: f64) -> Placement {
    let face = face_of(family);
    Placement {
        ascent: metric_px(&face.ascent, size_pt),
        descent: metric_px(&face.descent, size_pt),
        pad_top: interpolate(&face.pad_top, size_pt),
        pad_bottom: interpolate(&face.pad_bottom, size_pt),
        pad_centre: interpolate(&face.pad_centre, size_pt),
        inset: interpolate(&face.inset, size_pt),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measured_sizes_return_the_table_values() {
        let p = placement("Malgun Gothic", 11.0);
        assert_eq!(p.ascent, 100.0);
        assert_eq!(p.descent, 23.0);
        assert_eq!(p.pad_top, 4.0);
        assert_eq!(p.pad_bottom, 16.0);
        assert_eq!(p.inset, 17.0);
    }

    #[test]
    fn families_map_to_their_faces() {
        assert_eq!(placement("Calibri", 8.0).descent, 18.0);
        assert_eq!(placement("Batang", 14.0).inset, 22.0);
        assert_eq!(placement("Dotum", 14.0).inset, 21.0);
        assert_eq!(placement("Unlisted Face", 8.0), placement("Arial", 8.0));
    }

    #[test]
    fn unmeasured_sizes_interpolate_between_neighbours() {
        let a = placement("Calibri", 10.0).inset;
        let b = placement("Calibri", 11.0).inset;
        let mid = placement("Calibri", 10.5).inset;
        assert!((mid - (a + b) / 2.0).abs() < 1e-9);
    }

    #[test]
    fn centred_baseline_follows_the_floor_rule() {
        // 30 pt row = 245 device px; Malgun Gothic 9 pt: floor((245 - 100) / 2) + 81 - 3 = 150 px = 18 pt.
        let p = placement("Malgun Gothic", 9.0);
        assert!((p.centre_offset_pt(29.4) - 150.0 * DEVICE_PT).abs() < 1e-9);
    }
}
