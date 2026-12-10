//! `RRGGBB` colour text, as the workbook model and its views write it. The parsing and formatting are
//! `designllm_contracts::color`'s, shared with every other format.

/// Six hex digits (`4472C4`, no `#`) as the red, green and blue channels. `None` for any other text, non-ASCII included.
pub use designllm_contracts::color::parse_rgb6 as parse_rgb;
/// `#RRGGBB` of three channels, in capitals.
pub use designllm_contracts::color::rgb_to_hex as rgb_text;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn six_hex_digits_parse_and_anything_else_is_refused_without_a_panic() {
        assert_eq!(parse_rgb("4472c4"), Some([0x44, 0x72, 0xC4]));
        assert_eq!(rgb_text([0x44, 0x72, 0xC4]), "#4472C4");
        for bad in ["", "#4472C4", "4472C", "4472C4F", "GG0000", "abc€", "ab€c", "€€"] {
            assert_eq!(parse_rgb(bad), None, "{bad}");
        }
    }
}
