//! Words the window shows for codes that come from the engines. Only facts the screen cannot show otherwise are put
//! into words (GUI_DESIGN §1 rule 2): an engine's refusal, a lint finding.

/// The short label of a lint or template rule code (tokens `text.lint-rules.*.label`), for the refusal callout.
/// Codes match without regard to case (`table_overflow` = `TABLE_OVERFLOW`), and the engines' own names map to the
/// rule they report. `None` for a code the table does not know: the callout then uses the engine's Korean reason.
#[cfg_attr(not(test), allow(dead_code))]
pub fn lint_label(code: &str) -> Option<&'static str> {
    Some(match code.to_ascii_uppercase().as_str() {
        // The canvas template lint reports TOUCH_TARGET_SMALL, CONTRAST_LOW and TEXT_CLIPPED (templates.rs).
        "TOUCH_TARGET" | "TOUCH_TARGET_SMALL" => "누르는 영역이 작음",
        "CONTRAST" | "CONTRAST_LOW" => "글자 대비 부족",
        // The flow engine's text_overflow and content_overflow are clipped text too.
        "CLIPPED" | "TEXT_CLIPPED" | "TEXT_OVERFLOW" | "CONTENT_OVERFLOW" => "글이 잘림",
        "CHILD_OUTSIDE_PARENT" => "부모 밖으로 나감",
        "OUT_OF_PAGE" => "페이지 밖",
        "TEMPLATE_FIT" => "템플릿 크기 맞지 않음",
        "TABLE_OVERFLOW" => "표가 본문보다 넓음",
        // The design-quality warnings (`designllm-quality`): non-blocking, shown on the node they name.
        "ICON_EMOJI" => "이모지를 아이콘으로 씀",
        "TEXT_PLACEHOLDER" => "자리표시 글",
        "TEXT_VAGUE_WORDING" => "빈 수사 문구",
        "FILL_STOCK_GRADIENT" => "보라·남색 그라디언트",
        "BACKGROUND_CREAM" => "따뜻한 미색 배경",
        "TEXT_EXTRA_LABEL" => "제목 옆 보조 글",
        "TITLE_LINE_BREAKS" => "제목 줄바꿈",
        "COLOR_STOCK_DEFAULT" => "AI 기본 색",
        "ACCENT_BAR" => "가장자리 색 띠",
        "SHADOW_HEAVY" => "짙고 넓은 그림자",
        "LAYOUT_REPEATED_CARDS" => "같은 카드가 줄지어 반복",
        "LAYOUT_ALL_CENTERED" => "글이 모두 가운데 정렬",
        "TEXT_SIZE_SPREAD" => "글 크기 종류가 많음",
        "SLIDE_PLAIN_CLOSING" => "마지막 쪽이 인사말뿐",
        "SLIDE_TEXT_DENSE" => "슬라이드 글이 너무 많음",
        "SLIDE_TOPIC_TITLES" => "주제어뿐인 슬라이드 제목",
        "SHADOW_HARD_OFFSET" => "흐림 없는 블록 그림자",
        "SHADOW_GLOW" => "색 후광 그림자",
        "CARD_GHOST" => "테두리와 넓은 그림자를 함께 씀",
        "CARD_NESTED" => "카드 안의 카드",
        "TEXT_EYEBROW" => "제목 위 꼬리표",
        "TEXT_SECTION_NUMBER" => "장식용 번호(01·02·03)",
        "GRAY_ON_COLOR" => "유채색 배경 위 회색 글자",
        "TYPE_HIERARCHY_FLAT" => "제목·본문 크기 차이 부족",
        "TEXT_TINY" => "글자가 너무 작음",
        "NODE_OVERLAP_TEXT" => "다른 요소가 글자를 가림",
        "PADDING_CRAMPED" => "상자 안쪽 여백 부족",
        "EDGE_FLUSH" => "페이지 가장자리에 너무 붙음",
        "WHITESPACE_CROWDED" => "페이지 여백 부족",
        "PAGE_EMPTY" => "빈 페이지",
        "UNUSED_WAIVER" => "사용되지 않은 면제 규칙",
        "FIGURE_CONTRAST_LOW" => "피규어 색상 대비 부족",
        "SKIPPED_HEADING" => "제목 수준을 건너뜀",
        "DOC_EXCESS_EMPTY_PARAGRAPHS" => "빈 단락이 연속으로 많음",
        "DOC_TABLE_CELL_CROWDED" => "표 셀이 너무 좁고 과밀함",
        "DOC_CONTENT_CLIPPED" => "행·글상자에 가려진 글",
        // The source checks of a WebCode project, shown on the file they name.
        "WEB_COLORED_LEFT_BORDER" => "왼쪽 가장자리 색 띠",
        "WEB_NESTED_MODAL" => "대화 상자 안의 대화 상자",
        "WEB_BADGE_SPAM" => "정상 상태 배지가 많음",
        "WEB_IMG_NO_DIMENSIONS" => "크기 없는 이미지",
        "WEB_ROW_VIEW_LINK" => "행마다 반복되는 보기 링크",
        "MOTION_NO_REDUCED" => "동작 줄이기 설정 미지원",
        "MOTION_LAYOUT_PROP" => "레이아웃 속성 애니메이션",
        "MOTION_SLOW_UI" => "느린 조작 애니메이션",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The labels are the ones tokens.json defines.
    #[test]
    fn every_lint_code_has_the_tokens_label_and_unknown_codes_have_none() {
        let tokens: serde_json::Value =
            serde_json::from_str(include_str!("../../../design/tokens.json")).expect("tokens.json parses");
        let rules = tokens.pointer("/text/lint-rules").expect("text.lint-rules");
        for code in [
            "TOUCH_TARGET", "CONTRAST", "CLIPPED", "CHILD_OUTSIDE_PARENT", "OUT_OF_PAGE", "TEMPLATE_FIT", "TABLE_OVERFLOW", "ICON_EMOJI",
            "TEXT_PLACEHOLDER", "TEXT_VAGUE_WORDING", "FILL_STOCK_GRADIENT", "SHADOW_HEAVY", "LAYOUT_REPEATED_CARDS", "LAYOUT_ALL_CENTERED",
            "TEXT_SIZE_SPREAD", "SLIDE_PLAIN_CLOSING", "BACKGROUND_CREAM", "TEXT_EXTRA_LABEL", "TITLE_LINE_BREAKS", "COLOR_STOCK_DEFAULT", "ACCENT_BAR",
            "SHADOW_HARD_OFFSET", "SHADOW_GLOW", "CARD_GHOST", "CARD_NESTED", "TEXT_EYEBROW", "TEXT_SECTION_NUMBER", "SLIDE_TEXT_DENSE",
            "SLIDE_TOPIC_TITLES", "GRAY_ON_COLOR", "TYPE_HIERARCHY_FLAT", "TEXT_TINY", "NODE_OVERLAP_TEXT", "PADDING_CRAMPED",
            "EDGE_FLUSH", "WHITESPACE_CROWDED", "PAGE_EMPTY", "UNUSED_WAIVER", "FIGURE_CONTRAST_LOW",
            "SKIPPED_HEADING", "DOC_EXCESS_EMPTY_PARAGRAPHS", "DOC_TABLE_CELL_CROWDED", "DOC_CONTENT_CLIPPED",
            "WEB_COLORED_LEFT_BORDER", "WEB_NESTED_MODAL", "WEB_BADGE_SPAM", "WEB_IMG_NO_DIMENSIONS", "WEB_ROW_VIEW_LINK",
            "MOTION_NO_REDUCED", "MOTION_LAYOUT_PROP", "MOTION_SLOW_UI",
        ] {
            assert_eq!(lint_label(code), rules[code]["label"].as_str(), "{code}");
        }
        assert_eq!(lint_label("table_overflow"), lint_label("TABLE_OVERFLOW"), "case does not matter");
        assert_eq!(lint_label("text_overflow"), lint_label("CLIPPED"));
        assert_eq!(lint_label("TOUCH_TARGET_SMALL"), lint_label("TOUCH_TARGET"));
        assert_eq!(lint_label("SOMETHING_ELSE"), None);
    }

    /// Every rule code `designllm-quality` declares has a label. One without a label is worded by the generic "일부 요소를 완전히
    /// 표현하지 못했습니다" notice after each edit, as `PAGE_EMPTY` was on a page left empty.
    #[test]
    fn every_declared_quality_code_has_a_label() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../quality/src/lib.rs");
        let source = std::fs::read_to_string(&path).expect("the quality crate's source");
        let codes: Vec<&str> = source
            .lines()
            .filter_map(|line| line.strip_prefix("pub const ")?.split_once(": &str = \""))
            .filter_map(|(name, value)| (value.strip_suffix("\";") == Some(name)).then_some(name))
            .collect();
        assert!(codes.contains(&"PAGE_EMPTY") && codes.len() > 30, "the codes are read: {codes:?}");
        let unlabelled: Vec<&str> = codes.into_iter().filter(|code| lint_label(code).is_none()).collect();
        assert!(unlabelled.is_empty(), "no label: {unlabelled:?}");
    }
}
