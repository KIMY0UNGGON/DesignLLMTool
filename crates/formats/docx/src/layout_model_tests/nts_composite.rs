//! Korean HWP converter forms, Word 16.0.10417 ko-KR PDF, record 335.
use super::{hwp_form_case, pt, Assets, Primitive, Product, W};
use serde_json::json;

fn run(text: &str, font: &str, east: bool) -> String {
    let ea = if east { format!(r#" w:eastAsia="{font}""#) } else { String::new() };
    let fonts = if font.is_empty() { String::new() } else { format!(r#"<w:rFonts w:ascii="{font}"{ea}/>"#) };
    format!(r#"<w:r><w:rPr>{fonts}<w:spacing w:val="-9"/></w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#)
}

fn para(runs: &str, pitch: i32, after: i32) -> String {
    let (line, rule) = if pitch == 0 { (240, "auto") } else { (pitch, "exact") };
    format!(r#"<w:p><w:pPr><w:pStyle w:val="0"/><w:widowControl w:val="0"/><w:spacing w:before="0" w:after="{after}" w:line="{line}" w:lineRule="{rule}"/></w:pPr>{runs}</w:p>"#)
}

fn label(text: &str) -> String {
    para(&run(text, "함초롬바탕", true), 0, 0)
}

fn cell(span: usize, merge: &str, body: &str) -> String {
    let vm = if merge.is_empty() { String::new() } else { format!(r#"<w:vMerge w:val="{merge}"/>"#) };
    format!(r#"<w:tc><w:tcPr><w:gridSpan w:val="{span}"/>{vm}<w:vAlign w:val="center"/></w:tcPr>{body}</w:tc>"#)
}

fn row(cells: &str, rule: &str, height: i32, keep: bool) -> String {
    let cant = if keep { "<w:cantSplit/>" } else { "" };
    format!(r#"<w:tr><w:trPr>{cant}<w:trHeight w:val="{height}" w:hRule="{rule}"/></w:trPr>{cells}</w:tr>"#)
}

fn header(count: usize, height: i32) -> String {
    ["납세 신청서", "성 명", "생년월일", "사업자 등록번호", "상 호", "주 소", "전화번호", "신청 내용", "첨부 서류", "확인 사항"][..count]
        .iter().map(|s| row(&cell(4, "", &label(s)), "exact", height, true)).collect()
}

fn form(rows: &str, east: bool, mode: bool, color: &str) -> Vec<u8> {
    let borders: String = ["top", "left", "bottom", "right", "insideH", "insideV"].iter()
        .map(|s| format!(r#"<w:{s} w:val="single" w:sz="4"{color}/>"#)).collect();
    let margins: String = ["top", "left", "bottom", "right"].iter()
        .map(|s| format!(r#"<w:{s} w:w="57" w:type="dxa"/>"#)).collect();
    let ea = if east { r#" w:eastAsia="함초롬바탕""# } else { "" };
    let compat = if mode { r#"<w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="12"/>"# } else { "" };
    let end = para(&run("세무서장 귀하", "함초롬바탕", true), 0, 60);
    hwp_form_case("nts", &json!({"parts": {
        "styles": format!(r#"<w:styles {W}><w:style w:type="paragraph" w:default="1" w:styleId="0"><w:name w:val="Normal"/><w:rPr><w:rFonts w:ascii="함초롬바탕"{ea}/><w:sz w:val="20"/></w:rPr></w:style></w:styles>"#),
        "settings": format!(r#"<w:settings {W}><w:compat><w:spaceForUL/><w:balanceSingleByteDoubleByteWidth/><w:doNotLeaveBackslashAlone/><w:ulTrailSpace/><w:doNotExpandShiftReturn/><w:adjustLineHeightInTable/><w:useFELayout/>{compat}</w:compat></w:settings>"#),
        "document": format!(r#"<w:document {W}><w:body><w:tbl><w:tblPr><w:tblW w:w="9000" w:type="dxa"/><w:tblBorders>{borders}</w:tblBorders><w:tblLayout w:type="fixed"/><w:tblCellMar>{margins}</w:tblCellMar></w:tblPr>
            <w:tblGrid><w:gridCol w:w="700"/><w:gridCol w:w="1600"/><w:gridCol w:w="1200"/><w:gridCol w:w="5500"/></w:tblGrid>{rows}</w:tbl>{end}
            <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:bottom="1021" w:left="1440" w:right="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr></w:body></w:document>"#)
    }}))
}

// Rows 9–14 and 10–14 overlap. Row 11 breaks inside its second paragraph.
fn delegation(color: &str) -> Vec<u8> {
    let mut rows = header(8, 1378);
    let cont = cell(1, "continue", "<w:p/>");
    let title: String = ["위", "", "임", "", "장"].map(|s| para(&run(s, "함초롬바탕", true), 540, 0)).concat();
    let who: String = ["위 임 자", "(신 청 인)"].map(|s| para(&run(s, "함초롬바탕", true), 540, 0)).concat();
    rows += &row(&(cell(1, "restart", &title) + &cell(3, "", &label("위임 사항"))), "exact", 338, true);
    rows += &row(&(cont.clone() + &cell(1, "restart", &who) + &cell(2, "", &label("대리인 성명"))), "atLeast", 680, true);
    let body = para(&run("□ 세무사   □ 공인회계사", "함초롬바탕", true), 528, 0)
        + &para(&["※ 대리인이 신청하는 경우", "위임인의 신분증과", "위임장을 첨부합니다."].map(|s| run(s, "함초롬바탕", true)).join("<w:r><w:br/></w:r>"), 528, 0);
    let merged = cont.repeat(2);
    rows += &row(&(merged.clone() + &cell(1, "", &label("구 분")) + &cell(1, "", &body)), "atLeast", 1299, false);
    for s in ["위임인 주소", "연락처", "서명 또는 날인"] {
        rows += &row(&(merged.clone() + &cell(2, "", &label(s))), "auto", 0, true);
    }
    form(&rows, true, false, color)
}

fn application(font: &str, east: bool, mixed: bool, color: &str) -> Vec<u8> {
    let mut rows = header(6, 1029);
    for (i, item) in ["신청인의 사업", "거래내역", "사업장 소재지", "사업 기간", "신청 금액", "지급명세", "정보교환협정"].iter().enumerate() {
        let text = if i % 2 == 0 { format!(" {item} ABC") } else { item.to_string() };
        let runs = if mixed {
            run(&format!("․{text}"), font, east)
        } else {
            run("․", "", east) + &run(&text, font, east)
        };
        let first = if i == 0 { cell(1, "restart", &label("내역")) } else { cell(1, "continue", "<w:p/>") };
        rows += &row(&(first + &cell(3, "", &para(&runs, 0, 0))), "auto", 0, false);
        rows += &row(&(cell(1, "continue", "<w:p/>") + &cell(3, "", &label(&format!("확인 {}", i + 1)))), "atLeast", 360, false);
    }
    rows += &row(&cell(4, "", &label("위와 같이 신청합니다.")), "exact", 1150, true);
    let sign = ["년   월   일", "신청인   (인)", "접수 번호", "처리 기간"].map(label).concat();
    rows += &row(&cell(4, "", &sign), "atLeast", 1150, false);
    form(&rows, east, false, color)
}

fn declaration(minimum: i32, align: &str, before: bool) -> Vec<u8> {
    let mut rows = header(10, 1302);
    let body: String = ["신고인 성명", "사업장 주소", "신고 기간", "공급 가액", "납부 세액", "환급 세액", "계좌 번호", "신고 일자", "신고인 서명"]
        .map(|s| para(&run(s, "함초롬바탕", true), 360, 40)).concat();
    let body = if before { body.replace(r#"w:before="0" w:after="40""#, r#"w:before="40" w:after="0""#) } else { body };
    rows += &row(&cell(4, "", &body).replace("center", align), "atLeast", minimum, false);
    rows += &row(&cell(4, "", &label("접수 확인")), "auto", 0, true);
    form(&rows, true, true, "")
}

// PDF baselines, one slice per page. Labels are in (page, baseline, x) order without whitespace.
const DELEGATION: &str = "납세신청서 성명 생년월일 사업자등록번호 상호 주소 전화번호 신청내용 위임사항 위 대리인성명 위임자 임 □세무사□공인회계사 (신청인) 구분 ※대리인이신청하는경우 위임인의신분증과 장 위임장을첨부합니다. 위임인주소 연락처 서명또는날인 세무서장귀하";
const APPLICATION: &str = "납세신청서 성명 생년월일 사업자등록번호 상호 주소 ․신청인의사업ABC 확인1 ․거래내역 확인2 ․사업장소재지ABC 확인3 ․사업기간 내역 확인4 ․신청금액ABC 확인5 ․지급명세 확인6 ․정보교환협정ABC 확인7 위와같이신청합니다. 년월일 신청인(인) 접수번호 처리기간 세무서장귀하";
const DECLARATION: &str = "납세신청서 성명 생년월일 사업자등록번호 상호 주소 전화번호 신청내용 첨부서류 확인사항 신고인성명 사업장주소 신고기간 공급가액 납부세액 환급세액 계좌번호 신고일자 신고인서명 접수확인 세무서장귀하";
type Pages = [&'static [f64]; 2];
const MERGES: Pages = [&[112.34, 184.10, 255.86, 327.65, 399.41, 471.19, 542.95, 614.71, 662.14, 679.54, 690.46, 716.38, 733.54, 736.54, 743.38, 746.14, 762.94], &[96.50, 96.98, 122.90, 159.26, 182.30, 205.46, 225.74]];
const BATANG: Pages = [&[103.70, 157.94, 212.30, 266.54, 320.93, 375.17, 411.29, 433.61, 454.73, 477.07, 498.07, 520.51, 541.51, 554.35, 563.95, 584.95, 607.27, 628.39, 650.74, 671.74, 694.18, 736.42], &[88.10, 105.02, 121.82, 138.74, 159.02]];
const HCR: Pages = [&[103.70, 157.94, 212.30, 266.54, 320.93, 375.17, 413.93, 437.57, 461.23, 484.87, 508.51, 532.15, 555.79, 567.91, 579.43, 603.07, 626.83, 650.50, 674.14, 697.78, 721.42, 763.66], &[88.10, 105.02, 121.82, 138.74, 159.02]];
const NO_EAST: Pages = [&[103.70, 157.94, 212.30, 266.54, 320.93, 375.17, 414.05, 437.93, 461.71, 485.71, 509.47, 533.35, 557.11, 569.35, 581.11, 604.87, 628.75, 652.54, 676.42, 700.30, 724.18], &[106.70, 148.46, 165.38, 182.18, 199.10, 219.38]];
const WHOLE: Pages = [&[110.54, 178.46, 246.38, 314.33, 382.37, 450.29, 518.23, 586.15, 654.22, 722.14], &[89.78, 109.82, 129.74, 149.78, 169.82, 189.74, 209.78, 229.82, 249.74, 274.25, 294.53]];
const CONTINUED: &[f64] = &[89.78, 109.82, 129.74, 149.78, 169.82, 189.74, 209.78, 229.82, 254.30, 274.61];
const BEFORE: Pages = [&[110.54, 178.46, 246.38, 314.33, 382.37, 450.29, 518.23, 586.15, 654.22, 722.14, 777.34], &[91.82, 111.74, 131.78, 151.82, 171.74, 191.78, 211.82, 231.74, 254.30, 274.61]];

#[test]
fn word_16_nts_composite() {
    let product = Product::new();
    if !product.has_fonts("nts", &["Batang", "Malgun Gothic", "MS Gothic", "HCR Batang"]) { return; }
    let mut failures = Vec::new();
    let mut check = |name: &str, bytes: Vec<u8>, labels: &str, word: [&[f64]; 2]| {
        let assets = Assets::default();
        let doc = product.open(&bytes, &assets).unwrap();
        let scene = product.layout(&doc, &assets).unwrap();
        let pages: Vec<_> = scene.pages.iter().map(|page| {
            let mut spans: Vec<_> = page.primitives.iter().filter_map(|p| match p {
                Primitive::Text { origin, text, shaped, .. } if !text.trim().is_empty() =>
                    Some((pt(origin.x), pt(origin.y), shaped.fonts_used.iter().map(|f| &f.postscript_name).collect::<Vec<_>>(),text)),
                _ => None,
            }).collect();
            spans.sort_by(|a,b| a.1.total_cmp(&b.1).then(a.0.total_cmp(&b.0)));
            spans
        }).collect();
        if let Some(dir) = std::env::var_os("DLT_NTS_DIR") {
            let file = std::path::PathBuf::from(dir).join(format!("kr-nts__{name}"));
            std::fs::write(file.with_extension("docx"), bytes).unwrap();
            std::fs::write(file.with_extension("product.json"), serde_json::to_vec(&pages).unwrap()).unwrap();
        }

        assert_eq!(pages.len(), word.len(), "{name}");
        let mut labels = labels.split_whitespace();
        for (page, (spans, expected)) in pages.iter().zip(word).enumerate() {
            let lines: Vec<_> = spans.chunk_by(|a, b| a.1 == b.1).collect();
            let (mut lo, mut hi) = (0.0_f64, 0.0_f64);
            if lines.len() != expected.len() {
                failures.push(format!("{name} page {}: {} lines, Word {}", page + 1, lines.len(), expected.len()));
                return;
            }
            for (line, y) in lines.iter().zip(expected) {
                let text: String = line.iter().flat_map(|s| s.3.split_whitespace()).collect();
                let dy = line[0].1 - y;
                lo = lo.min(dy);
                hi = hi.max(dy);
                if Some(text.as_str()) != labels.next() || hi - lo > 0.5 {
                    failures.push(format!("{name} page {} {text}: {:.3}, Word {y}, drift {:.3}", page + 1, line[0].1, hi - lo));
                    return;
                }
            }
        }
        assert_eq!(labels.next(), None, "{name}");
    };
    let auto = r#" w:color="auto""#;
    check("09", delegation(""), DELEGATION, MERGES);
    check("09-color", delegation(auto), DELEGATION, MERGES);
    for (name, font, heights) in [("11", "신명 중명조", BATANG), ("11-bat", "Batang", BATANG), ("11-hcr", "함초롬바탕", HCR)] {
        for (e, east) in [("", true), ("-noea", false)] {
            for (m, mixed) in [("", false), ("-mixed", true)] {
                check(&format!("{name}{e}{m}"), application(font, east, mixed, ""), APPLICATION, if east { heights } else { NO_EAST });
            }
        }
    }
    check("11-color", application("신명 중명조", true, false, auto), APPLICATION, BATANG);
    check("12", declaration(3430, "center", false), DECLARATION, WHOLE);
    check("12-move", declaration(653, "center", false), DECLARATION, WHOLE);
    check("12-before", declaration(640, "center", true), DECLARATION, BEFORE);
    for (name, minimum, align, last) in [
        ("12-fit", 640, "center", 775.30),
        ("12-last", 652, "center", 775.66),
        ("12-top", 640, "top", 769.30),
        ("12-bottom", 640, "bottom", 781.30),
    ] {
        let first = [110.54, 178.46, 246.38, 314.33, 382.37, 450.29, 518.23, 586.15, 654.22, 722.14, last];
        check(name, declaration(minimum, align, false), DECLARATION, [&first, CONTINUED]);
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

fn settings(bytes: &[u8], before_compat: &str, compat: &str) -> Vec<u8> {
    let mut package = super::Package::open(bytes).unwrap();
    let xml = std::str::from_utf8(package.part("word/settings.xml").unwrap()).unwrap()
        .replace("<w:compat>", &format!("{before_compat}<w:compat>{compat}"));
    package.set_part("word/settings.xml", xml.into_bytes()).unwrap();
    package.encode().unwrap()
}

// Reduced from the public forms. Word 16 PDF coordinates of the first visible glyph, in points.
fn check_native(bytes: &[u8], expected: &[(&str, usize, f64, f64)]) {
    let product = Product::new();
    if !product.has_fonts("nts", &["Batang", "Malgun Gothic", "HCR Batang"]) { return; }
    let assets = Assets::default();
    let doc = product.open(bytes, &assets).unwrap();
    let scene = product.layout(&doc, &assets).unwrap();
    assert_eq!(Some(scene.pages.len()), expected.iter().map(|s| s.1).max());
    let mut got = Vec::new();
    for (index, page) in scene.pages.iter().enumerate() {
        for item in &page.primitives {
            if let Primitive::Text { text, origin, shaped, .. } = item {
                let first = text.trim_start();
                if !first.is_empty() {
                    let spaces = text.chars().take_while(|c| c.is_whitespace()).count();
                    got.push((first, index + 1, pt(origin.x + shaped.caret_x[spaces]), pt(origin.y)));
                }
            }
        }
    }
    let saved = product.save(&doc, &assets).unwrap();
    product.open(&saved, &assets).unwrap();
    for &(label, page, x, y) in expected {
        let &(_, _, a, b) = got.iter().find(|s| s.0.starts_with(label) && s.1 == page).unwrap_or_else(|| panic!("{label} page {page}"));
        assert!((a - x).abs() <= 0.5 && (b - y).abs() <= 0.5, "{label}: ({a}, {b}), Word ({x}, {y})");
    }
}

#[test]
fn native_run_widths_and_line_heights() {
    let centered = |r: &str| para(r, 0, 0).replace("</w:pPr>", r#"<w:jc w:val="center"/></w:pPr>"#);
    let body = centered(r#"<w:r><w:rPr><w:b/><w:sz w:val="32"/></w:rPr><w:t>세법해석 사전답변의 신속 처리 요청서</w:t></w:r>"#)
        + &para(r#"<w:r><w:rPr><w:rFonts w:ascii="신명 중명조" w:eastAsia="신명 중명조"/></w:rPr><w:t>체크 란의 “아니오”가 하나라도 있습니다.</w:t></w:r>"#, 0, 0)
        + &centered(r#"<w:r><w:rPr><w:rFonts w:eastAsia="신명 중명조"/><w:spacing w:val="-33"/><w:w w:val="85"/></w:rPr><w:t>아니오</w:t></w:r>"#)
        + &para(r#"<w:r><w:t>(</w:t></w:r><w:r><w:t>󰂕</w:t></w:r><w:r><w:t>)</w:t></w:r>"#, 0, 0)
        + &para(r#"<w:r><w:tab/></w:r><w:r><w:tab/><w:rPr><w:shd w:val="clear"/></w:rPr><w:t>신청인 성명</w:t></w:r>"#, 0, 0);
    let rows = row(&cell(4, "", &body), "auto", 0, false);
    let bytes = settings(&form(&rows, true, false, ""), r#"<w:defaultTabStop w:val="800"/>"#, "");
    check_native(&bytes, &[
        ("세법해석", 1, 159.86, 95.66), ("체크", 1, 74.90, 115.22), ("아니오", 1, 289.27, 129.74),
        ("(", 1, 74.90, 145.46), ("신청인", 1, 154.94, 162.26), ("세무서장", 1, 72.02, 182.54),
    ]);
}

#[test]
fn native_cell_borders_and_empty_end_marks() {
    let mut rows = String::new();
    for (i, (name, align)) in [("기본", "center"), ("가운데", "center"), ("아래", "bottom")].iter().enumerate() {
        let mark = if i == 0 { "" } else { "<w:hideMark/>" };
        let left = cell(2, "restart", &(label(name) + &para("", 0, 0))).replace("center", align).replace("</w:tcPr>", &format!("{mark}</w:tcPr>"));
        let cont = cell(2, "continue", "<w:p/>").replace("</w:tcPr>", r#"<w:tcBorders><w:top w:val="single" w:sz="16"/></w:tcBorders></w:tcPr>"#);
        for (side, text) in [(left, "시작"), (cont, "종료")] {
            let right = cell(2, "", &label(text)).replace("</w:tcPr>", r#"<w:tcBorders><w:top w:val="single" w:sz="3"/><w:bottom w:val="single" w:sz="9"/></w:tcBorders></w:tcPr>"#);
            rows += &format!(r#"<w:tr><w:trPr><w:trHeight w:val="600"/></w:trPr>{side}{right}</w:tr>"#);
        }
    }
    let left = cell(2, "", &(label("외부 활동") + &para("", 0, 0))).replace("</w:tcPr>", "<w:hideMark/></w:tcPr>");
    rows += &row(&(left + &cell(2, "", &label("검토").repeat(3))), "atLeast", 904, false);
    check_native(&form(&rows, true, true, ""), &[
        ("기본", 1, 74.90, 105.02), ("종료", 1, 189.89, 132.38), ("가운데", 1, 74.90, 187.34),
        ("아래", 1, 74.90, 286.73), ("외부 활동", 1, 74.90, 326.69), ("세무서장", 1, 72.02, 363.89),
    ]);
}

#[test]
fn korean_last_row_and_page_field_spacing() {
    let props = r#"<w:rPr><w:rFonts w:ascii="맑은 고딕" w:eastAsia="맑은 고딕"/><w:sz w:val="20"/></w:rPr>"#;
    let footer = format!(r#"<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r>{props}<w:t xml:space="preserve">- </w:t></w:r><w:fldSimple w:instr="PAGE"><w:r>{props}<w:t>1</w:t></w:r></w:fldSimple><w:r>{props}<w:t xml:space="preserve"> / </w:t></w:r><w:fldSimple w:instr="NUMPAGES"><w:r>{props}<w:t>2</w:t></w:r></w:fldSimple></w:p>"#);
    let mut body = String::from(r#"<w:tbl><w:tblPr><w:tblW w:type="dxa" w:w="9000"/></w:tblPr><w:tblGrid><w:gridCol w:w="9000"/></w:tblGrid>"#);
    for n in 0..=24 {
        let header = if n == 0 { "<w:tblHeader/>" } else { "" };
        body += &format!(r#"<w:tr><w:trPr>{header}</w:trPr><w:tc><w:p><w:pPr><w:spacing w:line="259" w:lineRule="auto" w:after="160"/></w:pPr><w:r>{props}<w:t>자산{n:02}</w:t></w:r></w:p></w:tc></w:tr>"#);
    }
    body += "</w:tbl><w:p/>";
    let lead = para(r#"<w:r><w:t>목록</w:t></w:r>"#, 1190, 0);
    let bytes = settings(&super::package5(&(lead + &body), None, Some(&footer), None), "", "<w:balanceSingleByteDoubleByteWidth/>");
    check_native(&bytes, &[
        ("자산22", 1, 77.42, 731.02), ("자산00", 2, 77.42, 84.84), ("자산23", 2, 77.42, 111.50),
        ("-", 1, 280.15, 802.18), ("-", 2, 280.15, 802.18),
    ]);
}
