pub(super) fn format_summary_number(value: f64, code: &str) -> String {
    if code == "# ?/?" && value.is_finite() {
        let whole = value.abs().floor();
        let fraction = value.abs() - whole;
        let (numerator, denominator) = (1..=9).map(|d| ((fraction * f64::from(d)).round() as u32, d))
            .min_by(|(a, b), (c, d)| (fraction - f64::from(*a) / f64::from(*b)).abs().total_cmp(&(fraction - f64::from(*c) / f64::from(*d)).abs())).unwrap();
        let sign = if value < 0.0 { "-" } else { "" };
        if numerator == 0 { return format!("{sign}{whole:.0}"); }
        if numerator == denominator { return format!("{sign}{:.0}", whole + 1.0); }
        return if whole == 0.0 { format!("{sign}{numerator}/{denominator}") } else { format!("{sign}{whole:.0} {numerator}/{denominator}") };
    }
    let mut normalized = String::new();
    let (mut escaped, mut quoted) = (false, false);
    for ch in code.chars() {
        if ch == '₩' && !escaped && !quoted { normalized.push('\\'); }
        normalized.push(ch);
        if ch == '"' && !escaped { quoted = !quoted; }
        if escaped { escaped = false; } else if !quoted && matches!(ch, '\\' | '_' | '*') { escaped = true; }
    }
    ironcalc::base::number_format::format_number(value, &normalized, "en").text
}

#[cfg(test)]
mod tests {
    use super::format_summary_number;

    #[test]
    fn formats_status_values_with_the_active_cells_number_format() {
        for (value, code, expected) in [
            (0.3, "0%", "30%"),
            (-1.25, "# ?/?", "-1 1/4"),
            (0.99, "# ?/?", "1"),
            (1234.5, "₩#,##0.00", "₩1,234.50"),
            (1.5, "General", "1.5"),
        ] {
            assert_eq!(format_summary_number(value, code), expected, "{code}");
        }
    }
}
