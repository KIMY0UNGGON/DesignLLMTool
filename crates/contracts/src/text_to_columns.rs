//! Data > Text to Columns: the parts of a text under a split, and the data format of each column the Text Import Wizard
//! offers. Shared by the engine (which writes the parts) and the wizard (which counts the columns of its preview).
use crate::TextSplit;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The data format of one column of a split (the wizard's 열 데이터 서식). `Skip` leaves the part out, and the parts after it
/// move one column to the left. The date formats name the order of day, month and year in the text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextColumnFormat {
    #[default]
    General,
    Text,
    Mdy,
    Dmy,
    Ymd,
    Ydm,
    Myd,
    Dym,
    Skip,
}

/// The parts of `text` under `split`. Delimited parts keep empty parts unless `consecutive` drops them; fixed parts follow the
/// breaks.
pub fn parts(text: &str, split: &TextSplit) -> Vec<String> {
    match split {
        TextSplit::Delimited { tab, semicolon, comma, space, other, consecutive, qualifier } => {
            let mut delimiters: Vec<char> = Vec::new();
            if *tab {
                delimiters.push('\t');
            }
            if *semicolon {
                delimiters.push(';');
            }
            if *comma {
                delimiters.push(',');
            }
            if *space {
                delimiters.push(' ');
            }
            delimiters.extend(other.as_deref().unwrap_or("").chars());
            let quote = qualifier.as_deref().and_then(|q| q.chars().next());
            let mut out = Vec::new();
            let mut current = String::new();
            let mut quoted = false;
            for ch in text.chars() {
                if Some(ch) == quote {
                    quoted = !quoted;
                } else if !quoted && delimiters.contains(&ch) {
                    out.push(std::mem::take(&mut current));
                } else {
                    current.push(ch);
                }
            }
            out.push(current);
            if *consecutive {
                // The empty part that a delimiter at the very start makes stays (Excel leaves its column blank); the other empty parts go.
                let leading = text.chars().next().is_some_and(|c| delimiters.contains(&c) && Some(c) != quote);
                let mut first = true;
                out.retain(|part| {
                    let keep = !part.is_empty() || (first && leading);
                    first = false;
                    keep
                });
            }
            out
        }
        TextSplit::Fixed { breaks } => {
            let chars: Vec<char> = text.chars().collect();
            let mut cuts: Vec<usize> = breaks.iter().map(|b| *b as usize).filter(|b| *b > 0 && *b < chars.len()).collect();
            cuts.sort_unstable();
            cuts.dedup();
            let mut out = Vec::new();
            let mut start = 0;
            for cut in cuts {
                out.push(chars[start..cut].iter().collect());
                start = cut;
            }
            out.push(chars[start..].iter().collect());
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn delimited(comma: bool, consecutive: bool, qualifier: Option<&str>) -> TextSplit {
        TextSplit::Delimited { tab: false, semicolon: false, comma, space: false, other: None, consecutive, qualifier: qualifier.map(str::to_owned) }
    }

    #[test]
    fn comma_keeps_empty_parts_and_consecutive_drops_them() {
        assert_eq!(parts("a,,b", &delimited(true, false, None)), vec!["a", "", "b"]);
        assert_eq!(parts("a,,b", &delimited(true, true, None)), vec!["a", "b"]);
        assert_eq!(parts("trail,", &delimited(true, true, None)), vec!["trail"]);
    }

    /// Excel 16 (COM): `,lead` with comma and consecutive delimiters gives a blank first column and `lead` in the second.
    #[test]
    fn a_leading_delimiter_keeps_its_blank_first_part_under_consecutive() {
        assert_eq!(parts(",lead", &delimited(true, true, None)), vec!["", "lead"]);
        assert_eq!(parts(",lead", &delimited(true, false, None)), vec!["", "lead"]);
        // Not measured in Excel: the rule for two leading delimiters is a hypothesis (bugs/workbook-text-split-leading-delimiter.md).
        assert_eq!(parts(",,lead", &delimited(true, true, None)), vec!["", "lead"]);
    }

    #[test]
    fn a_qualifier_keeps_its_delimiter_inside_the_text() {
        assert_eq!(parts("\"x,y\",z", &delimited(true, false, Some("\""))), vec!["x,y", "z"]);
    }

    #[test]
    fn other_delimiter_splits_on_its_character() {
        let split = TextSplit::Delimited { tab: false, semicolon: false, comma: false, space: false, other: Some("|".into()), consecutive: false, qualifier: None };
        assert_eq!(parts("k|v1", &split), vec!["k", "v1"]);
    }

    #[test]
    fn fixed_breaks_end_parts_after_the_given_characters() {
        assert_eq!(parts("abcdef", &TextSplit::Fixed { breaks: vec![2, 4] }), vec!["ab", "cd", "ef"]);
        // Excel 16: a break after the 3rd and the 5th character gives "ABC", "DE", "FG".
        assert_eq!(parts("ABCDEFG", &TextSplit::Fixed { breaks: vec![3, 5] }), vec!["ABC", "DE", "FG"]);
        assert_eq!(parts("ABCDEFG", &TextSplit::Fixed { breaks: vec![4, 6] }), vec!["ABCD", "EF", "G"]);
    }
}
