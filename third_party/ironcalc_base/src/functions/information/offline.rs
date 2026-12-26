use crate::{
    calc_result::CalcResult,
    expressions::{parser::Node, token::Error, types::CellReferenceIndex},
    model::Model,
};

type FilterXml = fn(&str, &str) -> Option<String>;
static FILTER_XML: std::sync::OnceLock<FilterXml> = std::sync::OnceLock::new();

impl Model<'_> {
    pub fn register_filterxml(select: FilterXml) {
        let _ = FILTER_XML.set(select);
    }

    // Called only after resolving local variables and workbook lambdas.
    pub(crate) fn offline_function(
        &mut self,
        name: &str,
        args: &[Node],
        cell: CellReferenceIndex,
    ) -> CalcResult {
        let upper = name.to_ascii_uppercase();
        let name = upper.strip_prefix("_XLFN.").unwrap_or(&upper);
        let error = |kind| {
            CalcResult::new_error(
                kind,
                cell,
                format!("{name}: unavailable or invalid argument"),
            )
        };
        let arity = match name {
            "DBCS" | "PHONETIC" | "BAHTTEXT" | "WEBSERVICE" | "CUBESETCOUNT" => 1..=1,
            "FILTERXML" => 2..=2,
            "RTD" => 3..=255,
            "CUBEKPIMEMBER" | "CUBERANKEDMEMBER" => 3..=4,
            "CUBEMEMBER" => 2..=3,
            "CUBEMEMBERPROPERTY" => 3..=3,
            "CUBESET" => 2..=5,
            "CUBEVALUE" => 1..=255,
            "GETPIVOTDATA" => 2..=254,
            _ => return error(Error::NAME),
        };
        if !arity.contains(&args.len()) {
            return CalcResult::new_args_number_error(cell);
        }
        match name {
            "BAHTTEXT" => match self.fn_round(&[args[0].clone(), Node::NumberKind(2.0)], cell) {
                CalcResult::Number(n) if n.is_finite() => CalcResult::String(baht(n)),
                err => err,
            },
            "DBCS" => match self.get_string(&args[0], cell) {
                Ok(s) => CalcResult::String(double_byte(&s)),
                Err(e) => e,
            },
            "FILTERXML" => {
                let xml = match self.get_string(&args[0], cell) {
                    Ok(s) => s,
                    Err(e) => return e,
                };
                let path = match self.get_string(&args[1], cell) {
                    Ok(s) => s,
                    Err(e) => return e,
                };
                let Some(select) = FILTER_XML.get() else {
                    return error(Error::NIMPL);
                };
                let Some(text) = select(&xml, path.trim()) else {
                    return error(Error::VALUE);
                };
                match self.cast_number(&text) {
                    Some(n) => CalcResult::Number(n),
                    None => CalcResult::String(text),
                }
            }
            "PHONETIC" => {
                let r = match self.get_reference(&args[0], cell) {
                    Ok(r) => r,
                    Err(e) => return e,
                };
                // shortcut: IronCalc retains base text only, use rPh runs when the importer exposes them.
                match self.evaluate_cell(r.left) {
                    s @ CalcResult::String(_) => s,
                    _ => CalcResult::String(String::new()),
                }
            }
            "GETPIVOTDATA" => error(Error::REF),
            _ => {
                for (i, arg) in args.iter().enumerate() {
                    if (i == 2 && matches!(name, "CUBEKPIMEMBER" | "CUBERANKEDMEMBER"))
                        || (i == 3 && name == "CUBESET")
                    {
                        if let Err(e) = self.get_number(arg, cell) {
                            return e;
                        }
                    } else if let e @ CalcResult::Error { .. } =
                        self.evaluate_node_in_context(arg, cell)
                    {
                        return e;
                    }
                }
                error(if name == "WEBSERVICE" {
                    Error::VALUE
                } else {
                    Error::NA
                })
            }
        }
    }
}

fn double_byte(mut text: &str) -> String {
    let mut out = String::new();
    while let Some(ch) = text.chars().next() {
        // The import retains OOXML escapes for XML-forbidden control characters.
        if let Some(code) = text
            .get(..7)
            .filter(|v| v.starts_with("_x") && v.ends_with('_'))
        {
            if u16::from_str_radix(&code[2..6], 16).is_ok_and(|n| n < 32) {
                out.push_str(code);
                text = &text[7..];
                continue;
            }
        }
        out.push(match ch {
            ' ' => '\u{3000}',
            '!'..='~' => char::from_u32(ch as u32 + 0xfee0).unwrap_or(ch),
            _ => ch,
        });
        text = &text[ch.len_utf8()..];
    }
    out
}

fn baht(amount: f64) -> String {
    fn speak(digits: &str, out: &mut String) {
        let units = ["", "สิบ", "ร้อย", "พัน", "หมื่น", "แสน"];
        let names = [
            "",
            "หนึ่ง",
            "สอง",
            "สาม",
            "สี่",
            "ห้า",
            "หก",
            "เจ็ด",
            "แปด",
            "เก้า",
        ];
        for (i, digit) in digits.bytes().enumerate() {
            let place = digits.len() - i - 1;
            let pos = place % 6;
            let n = (digit - b'0') as usize;
            if n != 0 {
                out.push_str(match (n, pos) {
                    (1, 1) => "",
                    (2, 1) => "ยี่",
                    (1, 0) if i > 0 && digits[..i].bytes().any(|v| v != b'0') => "เอ็ด",
                    _ => names[n],
                });
                out.push_str(units[pos]);
            }
            if pos == 0 && place > 0 {
                out.push_str("ล้าน");
            }
        }
    }
    let value = amount.abs();
    let whole = value.trunc();
    let cents = (value.fract() * 100.0).round() as u32;
    if whole == 0.0 && cents == 0 {
        return "ศูนย์บาทถ้วน".into();
    }
    let mut out = String::new();
    if amount < 0.0 {
        out.push_str("ลบ");
    }
    if whole != 0.0 {
        speak(&format!("{whole:.0}"), &mut out);
        out.push_str("บาท");
    }
    if cents == 0 {
        out.push_str("ถ้วน");
    } else {
        speak(&cents.to_string(), &mut out);
        out.push_str("สตางค์");
    }
    out
}
