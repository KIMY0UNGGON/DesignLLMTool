//! Design-quality warnings (tokens `text.lint-rules`) for Canvas pages and slides: patterns that can make a page
//! read as a default generated layout. The rules are pure functions of the page model (`Page`, `Node`, `Style`) and of each
//! node's frame, so the Canvas engine and the slides engine share one set. They are non-blocking warnings: no edit is
//! refused by them. Each rule fires only on a clear pattern (conservative thresholds). Nothing here is serialized, so the
//! schemas do not change. The built-in Canvas templates must pass every rule (`canvas::quality` pins it).
//!
//! The rules are a crate of their own, apart from `designllm-contracts`: the data model and the colour math they read stay in
//! contracts (`designllm_contracts::color`), and only the engines that lint (canvas, slides, figures, docx, hwp, hwpx) and
//! the MCP bridge depend on this crate, so a rule change rebuilds those alone.

use designllm_contracts::{
    Diagnostic, FigureDocument, FlowBlock, FlowDocument, Gradient, Node, NodeKind, Page, PanelBody, Primitive, Rect,
    RenderPage, RenderScene, Shadow, Style, EMU_PER_CSS_PX, EMU_PER_MM, EMU_PER_PT,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

mod web_rules;
pub use web_rules::{web_quality_warnings, web_style_colors};

/// Severity tier of a design-quality diagnostic: `error` (objective legibility/layout defect),
/// `warning` (structural/readability weakness), or `advisory` (taste / generic AI-pattern hint).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum QualitySeverity {
    Error,
    Warning,
    Advisory,
}

impl QualitySeverity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Advisory => "advisory",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "error" => Some(Self::Error),
            "warning" => Some(Self::Warning),
            "advisory" => Some(Self::Advisory),
            _ => None,
        }
    }
}

/// Codes of the design-quality warnings. The desktop words them in `strings::lint_label`.
pub const ICON_EMOJI: &str = "ICON_EMOJI";
pub const TEXT_PLACEHOLDER: &str = "TEXT_PLACEHOLDER";
pub const TEXT_VAGUE_WORDING: &str = "TEXT_VAGUE_WORDING";
pub const FILL_STOCK_GRADIENT: &str = "FILL_STOCK_GRADIENT";
pub const SHADOW_HEAVY: &str = "SHADOW_HEAVY";
pub const LAYOUT_REPEATED_CARDS: &str = "LAYOUT_REPEATED_CARDS";
pub const LAYOUT_ALL_CENTERED: &str = "LAYOUT_ALL_CENTERED";
pub const TEXT_SIZE_SPREAD: &str = "TEXT_SIZE_SPREAD";
pub const BACKGROUND_CREAM: &str = "BACKGROUND_CREAM";
pub const TEXT_EXTRA_LABEL: &str = "TEXT_EXTRA_LABEL";
pub const TITLE_LINE_BREAKS: &str = "TITLE_LINE_BREAKS";
/// Slides only: the last page's text is nothing but a closing line.
pub const SLIDE_PLAIN_CLOSING: &str = "SLIDE_PLAIN_CLOSING";
/// Slides only: a slide holds more body text than a listener takes in, or one text box is a wall of points.
pub const SLIDE_TEXT_DENSE: &str = "SLIDE_TEXT_DENSE";
/// Slides only: most content slides are titled with a topic label instead of the claim the slide makes.
pub const SLIDE_TOPIC_TITLES: &str = "SLIDE_TOPIC_TITLES";
/// A fill or text colour is a stock framework or assistant default (Tailwind, Bootstrap, Material, assistant brand colours),
/// or a sizeable shape is filled with dark navy: the colours generated designs fall back to when no palette was chosen.
pub const COLOR_STOCK_DEFAULT: &str = "COLOR_STOCK_DEFAULT";
/// Text contrast against its composited background falls below WCAG 2.1 minimums (4.5:1 body, 3.0:1 large text).
pub const CONTRAST_LOW: &str = "CONTRAST_LOW";
/// Low-chroma mid-tone grey text placed on a chromatic surface (chroma >= 0.15).
pub const GRAY_ON_COLOR: &str = "GRAY_ON_COLOR";
/// Page has 3+ laid-out text nodes whose largest heading is less than 1.25x the representative body size.
pub const TYPE_HIERARCHY_FLAT: &str = "TYPE_HIERARCHY_FLAT";
/// Text smaller than readable minimum (Canvas UI < 11 px, Slides < 12 pt).
pub const TEXT_TINY: &str = "TEXT_TINY";
/// Text extends past its page boundary or clearly overflows its box.
pub const TEXT_CLIPPED: &str = "TEXT_CLIPPED";
/// Text is significantly occluded by a higher z-order opaque node or collides with another text node.
pub const NODE_OVERLAP_TEXT: &str = "NODE_OVERLAP_TEXT";
/// Text inside a visible filled or outlined container sits closer than 6 px (4 px for compact chips/buttons) to an inner edge.
pub const PADDING_CRAMPED: &str = "PADDING_CRAMPED";
/// Text sits inside the page but intrudes into the page edge safe margin.
pub const EDGE_FLUSH: &str = "EDGE_FLUSH";
/// Non-whitespace leaf content occupies too much of the page area (leaving too little breathing room).
pub const WHITESPACE_CROWDED: &str = "WHITESPACE_CROWDED";
/// A Canvas page or a slide shows nothing: no text, picture, path, line or shape besides a page-sized background.
pub const PAGE_EMPTY: &str = "PAGE_EMPTY";
/// Recorded waiver no longer matches any active diagnostic (the underlying defect was fixed).
pub const UNUSED_WAIVER: &str = "UNUSED_WAIVER";
/// Figure text or series swatch has insufficient contrast against its background.
pub const FIGURE_CONTRAST_LOW: &str = "FIGURE_CONTRAST_LOW";
/// Flow document (DOCX/HWPX) skips one or more heading levels (e.g. Heading 1 -> Heading 3).
pub const SKIPPED_HEADING: &str = "SKIPPED_HEADING";
/// Flow document uses 4+ consecutive empty paragraphs as manual spacing.
pub const DOC_EXCESS_EMPTY_PARAGRAPHS: &str = "DOC_EXCESS_EMPTY_PARAGRAPHS";
/// Flow document table cell packs excessive text into a narrow column.
pub const DOC_TABLE_CELL_CROWDED: &str = "DOC_TABLE_CELL_CROWDED";
/// DOCX: a cell of an exact-height row, a cell box or a text box hides part of its content (the DOCX layout reports it,
/// `designllm_flow::DOC_CONTENT_CLIPPED`). Word hides the same content without telling; a warning, so it never blocks an export.
pub const DOC_CONTENT_CLIPPED: &str = "DOC_CONTENT_CLIPPED";
/// WebCode: a chromatic 2 to 8 px stripe on the left (inline-start) edge of a card, row or callout.
pub const WEB_COLORED_LEFT_BORDER: &str = "WEB_COLORED_LEFT_BORDER";
/// WebCode: a dialog inside another dialog.
pub const WEB_NESTED_MODAL: &str = "WEB_NESTED_MODAL";
/// WebCode: many badges on one page that only say everything is normal (Active, On time, Delivered).
pub const WEB_BADGE_SPAM: &str = "WEB_BADGE_SPAM";
/// WebCode: an `<img>` whose box has no size before the file loads, so the page shifts when it does.
pub const WEB_IMG_NO_DIMENSIONS: &str = "WEB_IMG_NO_DIMENSIONS";
/// WebCode: table or list rows that each end in a bare View or Details link instead of being the target themselves.
pub const WEB_ROW_VIEW_LINK: &str = "WEB_ROW_VIEW_LINK";
/// WebCode: the CSS moves things and the project never asks for `prefers-reduced-motion`.
pub const MOTION_NO_REDUCED: &str = "MOTION_NO_REDUCED";
/// WebCode: a transition or keyframe animates a property that makes the browser lay the page out again on every frame.
pub const MOTION_LAYOUT_PROP: &str = "MOTION_LAYOUT_PROP";
/// WebCode: a control's transition takes over 600 ms or starts slowly (`ease-in`).
pub const MOTION_SLOW_UI: &str = "MOTION_SLOW_UI";

/// Default severity classification for a design-quality diagnostic code and its measured params.
pub fn default_severity(code: &str, params: &BTreeMap<String, Value>) -> QualitySeverity {
    match code {
        TEXT_PLACEHOLDER | TEXT_CLIPPED => QualitySeverity::Error,
        CONTRAST_LOW | FIGURE_CONTRAST_LOW => {
            if params.get("ratio").and_then(Value::as_f64).is_some_and(|r| r < 3.0) {
                QualitySeverity::Error
            } else {
                QualitySeverity::Warning
            }
        }
        PAGE_EMPTY | NODE_OVERLAP_TEXT | GRAY_ON_COLOR | TYPE_HIERARCHY_FLAT | TEXT_TINY | PADDING_CRAMPED | EDGE_FLUSH | WHITESPACE_CROWDED
        | SLIDE_TEXT_DENSE | SLIDE_TOPIC_TITLES | SLIDE_PLAIN_CLOSING | TEXT_SIZE_SPREAD | LAYOUT_ALL_CENTERED
        | TITLE_LINE_BREAKS | "TOUCH_TARGET_SMALL" | "OUT_OF_PAGE" | "CHILD_OUTSIDE_PARENT"
        | SKIPPED_HEADING | DOC_EXCESS_EMPTY_PARAGRAPHS
        | DOC_TABLE_CELL_CROWDED | DOC_CONTENT_CLIPPED | WEB_NESTED_MODAL | WEB_IMG_NO_DIMENSIONS | MOTION_NO_REDUCED => QualitySeverity::Warning,
        _ => QualitySeverity::Advisory,
    }
}

/// Severity of a diagnostic, reading `params["severity"]` when present and falling back to [`default_severity`].
pub fn severity_of(diagnostic: &Diagnostic) -> QualitySeverity {
    diagnostic
        .params
        .get("severity")
        .and_then(Value::as_str)
        .and_then(QualitySeverity::parse)
        .unwrap_or_else(|| default_severity(&diagnostic.code, &diagnostic.params))
}

/// Stock colours generated designs reach for without a chosen palette: Tailwind's blue, indigo, violet, purple, emerald, green,
/// teal, sky, red and rose accents with their 100-step tints (the 50-step tints sit too close to neutral off-whites to tell apart), Bootstrap's and Material's primaries, and assistant brand
/// colours. A colour within `STOCK_DISTANCE` of one of them counts as that colour.
pub const STOCK_COLORS: &[(&str, &str)] = &[
    ("#3B82F6", "Tailwind blue-500"), ("#2563EB", "Tailwind blue-600"), ("#1D4ED8", "Tailwind blue-700"), ("#1E40AF", "Tailwind blue-800"),
    ("#1E3A8A", "Tailwind blue-900"), ("#60A5FA", "Tailwind blue-400"), ("#DBEAFE", "Tailwind blue-100"),
    ("#6366F1", "Tailwind indigo-500"), ("#4F46E5", "Tailwind indigo-600"), ("#4338CA", "Tailwind indigo-700"), ("#312E81", "Tailwind indigo-900"),
    ("#E0E7FF", "Tailwind indigo-100"),
    ("#8B5CF6", "Tailwind violet-500"), ("#7C3AED", "Tailwind violet-600"), ("#A855F7", "Tailwind purple-500"), ("#9333EA", "Tailwind purple-600"),
    ("#10B981", "Tailwind emerald-500"), ("#059669", "Tailwind emerald-600"), ("#D1FAE5", "Tailwind emerald-100"),
    ("#22C55E", "Tailwind green-500"), ("#16A34A", "Tailwind green-600"), ("#14B8A6", "Tailwind teal-500"), ("#0EA5E9", "Tailwind sky-500"),
    ("#EF4444", "Tailwind red-500"), ("#DC2626", "Tailwind red-600"), ("#F43F5E", "Tailwind rose-500"),
    ("#0D6EFD", "Bootstrap primary"), ("#198754", "Bootstrap success"), ("#DC3545", "Bootstrap danger"), ("#6F42C1", "Bootstrap purple"),
    ("#1A73E8", "Google blue"), ("#4285F4", "Google blue"), ("#34A853", "Google green"), ("#EA4335", "Google red"),
    ("#6200EE", "Material purple"), ("#3F51B5", "Material indigo"), ("#2196F3", "Material blue"), ("#4CAF50", "Material green"),
    ("#F44336", "Material red"), ("#10A37F", "ChatGPT green"), ("#D97757", "Claude orange"), ("#CC785C", "Claude orange"),
    ("#9B72CB", "Gemini violet"),
];
/// Largest RGB distance (Euclidean, 0..=441) at which a colour counts as a stock colour.
const STOCK_DISTANCE: f64 = 12.0;
/// Dark navy: blue hues, low lightness, clearly saturated (Tailwind slate-900 #0F172A, #1E293B and their kin).
const NAVY_HUE_MIN: f64 = 205.0;
const NAVY_HUE_MAX: f64 = 250.0;
const NAVY_LIGHTNESS_MAX: f64 = 0.32;
const NAVY_SATURATION_MIN: f64 = 0.25;
/// And a visible tint: the channels differ by at least this (0..=1). #000001 is black to the eye, though its HSL saturation is 1.
const NAVY_CHROMA_MIN: f64 = 0.05;
/// A navy fill counts from this share of its page: a dot or a thin rule is not a navy surface.
const NAVY_SHARE: f64 = 0.01;
/// A coloured bar along one edge of a box (the blog-callout stripe of generated designs).
pub const ACCENT_BAR: &str = "ACCENT_BAR";
/// A shadow with no blur cast at an offset: the hard block shadow of a neobrutalist costume, worn without that world.
pub const SHADOW_HARD_OFFSET: &str = "SHADOW_HARD_OFFSET";
/// A coloured shadow with no offset: a glow around the shape, decoration rather than depth.
pub const SHADOW_GLOW: &str = "SHADOW_GLOW";
/// A box with an outline and a wide soft shadow at once: two elevation cues on one card (the ghost card).
pub const CARD_GHOST: &str = "CARD_GHOST";
/// A shadowed card drawn inside another shadowed card.
pub const CARD_NESTED: &str = "CARD_NESTED";
/// A short upper-case or letter-spaced label right above a heading: an eyebrow (kicker) instead of a heading that speaks for itself.
pub const TEXT_EYEBROW: &str = "TEXT_EYEBROW";
/// Zero-padded section numbers (01, 02, 03) used as decoration.
pub const TEXT_SECTION_NUMBER: &str = "TEXT_SECTION_NUMBER";

/// A hard shadow is offset at least this far (EMU, 2 CSS px) and at least this opaque.
const HARD_OFFSET_MIN: i64 = 2 * EMU_PER_CSS_PX;
const HARD_OPACITY: f64 = 0.25;
/// A glow blurs at least this much (EMU, 4 CSS px), is at least this opaque, and has at least `ACCENT_CHROMA_MIN` chroma.
const GLOW_BLUR_MIN: i64 = 4 * EMU_PER_CSS_PX;
const GLOW_OPACITY: f64 = 0.2;
/// A ghost card: an outline of at most this width (EMU, 2 CSS px) under a shadow blurred at least `GHOST_BLUR` (16 CSS px).
const GHOST_STROKE_MAX: i64 = 2 * EMU_PER_CSS_PX;
const GHOST_BLUR: i64 = 16 * EMU_PER_CSS_PX;
/// A shadow counts as a card's from this opacity.
const CARD_SHADOW_OPACITY: f64 = 0.02;
/// An eyebrow: at most this many words and characters, at most 60 % of the heading's size, at most one heading font size above it.
const EYEBROW_WORDS: usize = 4;
const EYEBROW_CHARS: usize = 32;
/// Section numbers on one page, from this count (01, 02 and 03 all present).
const SECTION_NUMBERS: u32 = 3;
/// A line runs through a text when at least this much of it (EMU, 4 CSS px) and this share of the text's shorter inner side lies
/// inside the text's inner box. The inner box leaves out this share of the font size on each side: an underline, or a connector
/// that ends at the text, stays outside it.
const LINE_THROUGH_MIN: f64 = 4.0 * EMU_PER_CSS_PX as f64;
const LINE_THROUGH_SHARE: f64 = 0.5;
const LINE_TEXT_INSET: f64 = 0.25;
/// An accent bar is at most this thick (EMU, 8 CSS px) and at least this many times as long as it is thick.
const ACCENT_BAR_MAX: i64 = 8 * EMU_PER_CSS_PX;
const ACCENT_BAR_RATIO: i64 = 4;
/// A line draws a bar from this stroke width (EMU, 3 CSS px).
const ACCENT_LINE_MIN: i64 = 3 * EMU_PER_CSS_PX;
/// Edges this close (EMU, 2 CSS px) touch.
const ACCENT_BAR_SLACK: i64 = 2 * EMU_PER_CSS_PX;
/// A bar's colour is chromatic from this chroma (0..=1): grey rules and black underlines are not accent bars.
const ACCENT_CHROMA_MIN: f64 = 0.15;

/// A shadow is heavy from 32 CSS px of blur (EMU) at 0.25 opacity or more.
const HEAVY_BLUR: i64 = 32 * EMU_PER_CSS_PX;
const HEAVY_OPACITY: f64 = 0.25;
/// Purple and indigo hues in degrees. A stop counts only with at least `MIN_CHROMA` (0..=1): a greyer stop has no hue to speak of.
const PURPLE_HUE_MIN: f64 = 230.0;
const PURPLE_HUE_MAX: f64 = 300.0;
const MIN_CHROMA: f64 = 0.2;
/// A large shape covers at least this share of its page.
const LARGE_SHARE: f64 = 0.25;
/// Corner radius of a generic card (EMU): 12 to 24 CSS px.
const CARD_RADIUS_MIN: i64 = 12 * EMU_PER_CSS_PX;
const CARD_RADIUS_MAX: i64 = 24 * EMU_PER_CSS_PX;
/// Cards in one row. Two cards are a pair, not a pattern.
const CARD_ROW: usize = 3;
/// Edges and sizes that differ by at most this (EMU, one CSS px) count as the same.
const SAME_EMU: i64 = EMU_PER_CSS_PX;
/// Text nodes on one page, from this count, that are all centred while one of them is a body paragraph.
const CENTRED_TEXTS: usize = 4;
/// A body paragraph has at least this many non-empty lines, or at least `BODY_CHARS` characters.
const BODY_LINES: usize = 3;
const BODY_CHARS: usize = 120;
/// Text sizes on one page, counted in whole points, from this count.
const TEXT_SIZES: usize = 7;
/// A dense slide: more than this many words outside its title, more than `DENSE_CJK_CHARS` CJK characters,
/// or one text box with at least `DENSE_LINES` non-empty lines.
const DENSE_WORDS: usize = 60;
const DENSE_CJK_CHARS: usize = 180;
const DENSE_LINES: usize = 7;
/// Perceptual / structural invariant thresholds.
const CONTRAST_BODY_MIN: f64 = 4.5;
const CONTRAST_LARGE_MIN: f64 = 3.0;
const LARGE_TEXT_PT: i64 = 18 * EMU_PER_PT;
const LARGE_BOLD_TEXT_PT: i64 = 14 * EMU_PER_PT;
const GRAY_TEXT_CHROMA_MAX: f64 = 0.08;
const GRAY_TEXT_LIGHTNESS_MIN: f64 = 0.35;
const GRAY_TEXT_LIGHTNESS_MAX: f64 = 0.72;
const HIERARCHY_RATIO_MIN: f64 = 1.25;
const MIN_CANVAS_TEXT_EMU: i64 = 11 * EMU_PER_CSS_PX;
const MIN_DIAGRAM_TEXT_EMU: i64 = 6 * EMU_PER_PT;
const MIN_SLIDE_TEXT_EMU: i64 = 12 * EMU_PER_PT;
const PADDING_MIN_EMU: i64 = 6 * EMU_PER_CSS_PX;
const PADDING_COMPACT_MIN_EMU: i64 = 4 * EMU_PER_CSS_PX;
const EDGE_SAFE_CANVAS_EMU: i64 = 12 * EMU_PER_CSS_PX;
const EDGE_SAFE_COMPACT_EMU: i64 = 8 * EMU_PER_CSS_PX;
const EDGE_SAFE_SLIDE_EMU: i64 = 16 * EMU_PER_PT;
const BACKGROUND_PANEL_SHARE: f64 = 0.30;
const OVERLAP_MIN_PX: i64 = 4 * EMU_PER_CSS_PX;
const OVERLAP_AREA_SHARE: f64 = 0.15;
const SLIDE_OCCUPANCY_MAX: f64 = 0.75;
const CANVAS_OCCUPANCY_MAX: f64 = 0.80;
/// A topic title has at most this many words and no digit. The deck is reported when at least `TOPIC_SLIDES` content
/// slides have one and they are more than half of its titled content slides.
const TOPIC_WORDS: usize = 3;
const TOPIC_SLIDES: usize = 3;

/// Configuration options for design-quality checks.
///
/// Taste-based high-false-positive advisory rules (`BACKGROUND_CREAM`, `COLOR_STOCK_DEFAULT`,
/// `TEXT_SECTION_NUMBER`, `SHADOW_HARD_OFFSET`, `LAYOUT_REPEATED_CARDS`, `TEXT_EYEBROW`) are
/// opt-in (`include_taste_advisories: false` by default) so legitimate dark-navy, brand, editorial,
/// and card-grid designs are not nagged with false positives.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DesignQualityOptions {
    pub include_taste_advisories: bool,
}

/// The rules [`DesignQualityOptions::include_taste_advisories`] turns on.
pub const TASTE_ADVISORY_CODES: &[&str] =
    &[BACKGROUND_CREAM, COLOR_STOCK_DEFAULT, TEXT_EYEBROW, TEXT_SECTION_NUMBER, SHADOW_HARD_OFFSET, LAYOUT_REPEATED_CARDS];

/// Filler clichés, matched as whole words in lower case. A hyphen or space inside an entry is a word break.
/// Ordinary verbs (`unlock`, `leverage`, `elevate`, `empower`) are excluded to avoid legitimate-copy false positives.
const FILLER_WORDS: &[&str] =
    &["seamless", "seamlessly", "revolutionize", "cutting-edge", "next-generation", "game-changing", "world-class"];
/// Filler phrases of Korean copy, matched as substrings.
const FILLER_PHRASES: &[&str] = &["혁신적인", "원활한", "차원이 다른", "새로운 차원"];
/// Placeholder copy, matched as whole words or Korean names with particles.
const PLACEHOLDER_WORDS: &[&str] = &["lorem ipsum", "john doe", "jane doe", "techcorp"];
const PLACEHOLDER_PHRASES: &[&str] = &["홍길동", "oo회사"];
/// Prompt texts an empty field shows (PowerPoint's and design tools'). They count only as a whole line, trailing punctuation
/// aside: inside a sentence (`Untitled is a film`, `제목을 입력하세요 버튼`) they are ordinary words.
const PLACEHOLDER_PROMPTS: &[&str] = &[
    "제목을 입력하세요", "부제목을 입력하세요", "내용을 입력하세요", "텍스트를 입력하세요", "여기에 입력", "여기에 입력하세요", "여기에 제목 입력",
    "여기에 내용 입력", "여기에 텍스트 입력", "click to add title", "click to add subtitle", "click to add text", "click to add notes",
    "add title", "add subtitle", "add a title", "add a subtitle", "untitled",
];

/// The bracketed fields the built-in Canvas templates insert for the author to replace (`designllm-canvas` templates.rs), as
/// written there. A field counts only as a whole piece of a text: the whole text, or a piece between separators
/// (`FIELD_SEPARATORS`) outside brackets. So `[회사명] · [연락처]` edited to `새봄 · [연락처]` still names `[연락처]`, while a
/// bracketed label before its value (`[장소] 성수동 새봄홀`, `[이메일] hello@saebom.kr`) or a field named in a sentence
/// (`입력란의 [이름]을 적으세요`) is ordinary text. Whitespace, zero-width characters, NFD Hangul, the bracket forms `［］【】〔〕`,
/// dash variants and case do not matter.
/// Entries stay after a template stops using them: files saved from the older template still hold them
/// (crates/canvas/tests/fixtures/templates-5389522). Left out on purpose: the login input hints `[이메일 주소]` and
/// `[비밀번호]`, which a finished login screen shows in its empty fields.
pub const TEMPLATE_FIELDS: &[&str] = &[
    // landing_page
    "[브랜드]", "[핵심 가치 제안]", "[짧은 설명 문장]", "[기능 설명 문장 1]", "[기능 설명 문장 2]", "[기능 설명 문장 3]", "[회사명]", "[연락처]",
    // resume
    "[이름]", "[직무 / 전문 분야]", "[이메일]", "[전화번호]", "[포트폴리오 주소]", "[경력과 강점을 두세 문장으로 요약하세요]", "[직무]",
    "[YYYY.MM – YYYY.MM]", "[담당 업무와 성과를 작성하세요]", "[학교명]", "[전공]", "[졸업 연도]", "[선택 사항: 관련 과정 또는 학업 성과]",
    "[관련 기술과 도구를 구분 기호로 입력하세요]", "[자격명 또는 수상명]", "[연도]",
    // login
    "[서비스 이름]", "[서비스 안내 문구]", "[계정 만들기 안내]",
    // dashboard
    "[사용자 이름]", "[수치]", "[기간 또는 설명]", "[차트 영역]", "[활동 항목 1]", "[활동 항목 2]", "[활동 항목 3]", "[날짜]",
    // invitation
    "[행사명]", "[초대 문구를 작성하세요]", "[시간]", "[장소]", "[주소]", "[주최자]", "[회신 방법]", "[회신 기한]",
    // banner
    "[배너 제목]", "[브랜드 이름]", "[짧은 설명]",
    // mobile_app
    "[앱 이름]", "[할 일 제목]", "[항목 1]", "[항목 2]", "[항목 3]",
    // social_post
    "[캠페인 제목]", "[부제]", "[계정 이름]",
    // poster_a3
    "[이벤트 이름]", "[핵심 메시지]", "[주최]", "[문의 번호]",
];

/// Template texts that hold a field inside a sentence. They count only as the whole text, as the template writes it.
pub const TEMPLATE_PHRASES: &[&str] = &["안녕하세요, [이름]님"];

/// Template button labels. They count only as the whole text, an arrow or punctuation around it aside (`[시작하기] →`): inside a
/// sentence (`[확인]을 누르세요`) a bracketed button name is ordinary Korean manual style.
pub const TEMPLATE_LABELS: &[&str] = &["[시작하기]", "[계속하기]", "[확인]", "[행동]"];

/// What separates the pieces of a text outside brackets, as the templates join fields (`[날짜] · [시간]`). A `(` right after a
/// closing bracket starts a piece too, so `[연락처](mailto:…)` and `[회사명](주)` still name the field.
const FIELD_SEPARATORS: &[char] = &['·', '•', '|', '/', ',', ';', '–', '—', '―', '\n', '\r', '\u{2028}', '\u{2029}'];

/// Composes conjoining Hangul jamo into syllables (the Hangul part of NFC), so a pasted NFD `[회사명]` is the same field.
fn compose_hangul(text: &str) -> String {
    let mut out: Vec<char> = Vec::with_capacity(text.len());
    for c in text.chars() {
        let u = c as u32;
        if let Some(last) = out.last_mut() {
            let l = *last as u32;
            if (0x1100..=0x1112).contains(&l) && (0x1161..=0x1175).contains(&u) {
                *last = char::from_u32(0xAC00 + ((l - 0x1100) * 21 + (u - 0x1161)) * 28).unwrap_or(*last);
                continue;
            }
            if (0xAC00..=0xD7A3).contains(&l) && (l - 0xAC00).is_multiple_of(28) && (0x11A8..=0x11C2).contains(&u) {
                *last = char::from_u32(l + (u - 0x11A7)).unwrap_or(*last);
                continue;
            }
        }
        out.push(c);
    }
    out.into_iter().collect()
}

/// The text with Hangul composed and every bracket form written `[` `]`.
fn fold_brackets(text: &str) -> String {
    compose_hangul(text)
        .chars()
        .map(|c| match c {
            '［' | '【' | '〔' => '[',
            '］' | '】' | '〕' => ']',
            other => other,
        })
        .collect()
}

/// The comparison form of a bracket's inside: no whitespace or zero-width characters, one dash, lower case.
fn field_key(inside: &str) -> String {
    inside
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}' | '\u{00AD}'))
        .map(|c| match c {
            '\u{2010}'..='\u{2015}' | '\u{2212}' | '\u{FF0D}' => '-',
            other => other,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

/// The key of a piece that is exactly one bracket (`[x]`, or doubled `[[x]]`) with nothing around it.
fn token_key(piece: &str) -> Option<String> {
    let mut piece = piece.trim();
    loop {
        let inner = piece.strip_prefix('[')?.strip_suffix(']')?.trim();
        if inner.starts_with('[') && inner.ends_with(']') {
            piece = inner;
            continue;
        }
        if inner.contains(['[', ']']) {
            return None;
        }
        let key = field_key(inner);
        return (!key.is_empty()).then_some(key);
    }
}

/// The pieces of a folded text: split at `FIELD_SEPARATORS` outside brackets, and before a `(` that follows a closing bracket.
fn field_pieces(folded: &str) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    let mut closed = false;
    for c in folded.chars() {
        let after_bracket = std::mem::take(&mut closed);
        match c {
            '[' => {
                depth += 1;
                current.push(c);
            }
            ']' => {
                depth = depth.saturating_sub(1);
                current.push(c);
                closed = depth == 0;
            }
            '(' if after_bracket => {
                pieces.push(std::mem::take(&mut current));
                current.push(c);
            }
            c if depth == 0 && FIELD_SEPARATORS.contains(&c) => pieces.push(std::mem::take(&mut current)),
            c => current.push(c),
        }
    }
    pieces.push(current);
    pieces
}

fn entry_key(entry: &str) -> String {
    token_key(entry).unwrap_or_default()
}

/// The template fields left in `text`, as the template writes them (`TEMPLATE_FIELDS`, `TEMPLATE_PHRASES`' fields or
/// `TEMPLATE_LABELS`), in order. Linear in the length of `text`.
pub fn template_fields(text: &str) -> Vec<String> {
    static KEYS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    let keys = KEYS.get_or_init(|| TEMPLATE_FIELDS.iter().map(|entry| entry_key(entry)).collect());
    if !text.contains(['[', '［', '【', '〔']) {
        return Vec::new();
    }
    let folded = fold_brackets(text);
    let whole = field_key(&folded);
    if let Some(phrase) = TEMPLATE_PHRASES.iter().find(|phrase| field_key(phrase) == whole) {
        return field_pieces(phrase)
            .iter()
            .flat_map(|piece| piece.split_inclusive(']'))
            .filter_map(|part| part.find('[').map(|start| &part[start..]))
            .filter(|token| TEMPLATE_FIELDS.contains(token))
            .map(str::to_owned)
            .collect();
    }
    let core = folded.trim_matches(|c: char| !c.is_alphanumeric() && c != '[' && c != ']');
    if let Some(label) = token_key(core).and_then(|key| TEMPLATE_LABELS.iter().find(|label| entry_key(label) == key)) {
        return vec![(*label).to_owned()];
    }
    field_pieces(&folded)
        .iter()
        .filter_map(|piece| token_key(piece))
        .filter_map(|key| keys.iter().position(|known| *known == key).map(|index| TEMPLATE_FIELDS[index].to_owned()))
        .collect()
}

/// WCAG 2.1 contrast ratio of two style colours (alpha ignored); the luminance and contrast of RGB triples.
pub use designllm_contracts::color::{contrast_ratio_rgb, css_contrast_ratio as contrast_ratio, relative_luminance_rgb};

/// The colour channels of a style colour (`designllm_contracts::color::parse_css`: `#RGB`, `#RGBA`, `#RRGGBB`, `#RRGGBBAA` or a CSS
/// name the formats write). Alpha is 255 when absent. None for `"none"` or unsupported names.
pub fn rgba(color: &str) -> Option<(u8, u8, u8, u8)> {
    designllm_contracts::color::parse_css(color).map(|c| (c.r, c.g, c.b, c.a))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PageSurface {
    Canvas,
    Slides,
}

/// The warnings of a list of pages. `frames` gives the drawn frame of each node by ID (a laid-out Canvas document's).
/// Uses default [`DesignQualityOptions`] (taste-based advisories disabled).
pub fn design_quality_warnings(pages: &[Page], frames: &BTreeMap<String, Rect>) -> Vec<Diagnostic> {
    design_quality_warnings_with_options(pages, frames, DesignQualityOptions::default())
}

/// Same as [`design_quality_warnings`], with explicit [`DesignQualityOptions`].
pub fn design_quality_warnings_with_options(
    pages: &[Page],
    frames: &BTreeMap<String, Rect>,
    options: DesignQualityOptions,
) -> Vec<Diagnostic> {
    warnings_for(pages, frames, PageSurface::Canvas, &BTreeMap::new(), options)
}

/// The warnings of a deck: the page rules over the nodes' own bounds (slide nodes are placed in absolute coordinates), and
/// slide-specific rules (`SLIDE_TEXT_DENSE`, `SLIDE_PLAIN_CLOSING`, `SLIDE_TOPIC_TITLES`).
pub fn deck_quality_warnings(pages: &[Page]) -> Vec<Diagnostic> {
    deck_quality_warnings_with_options(pages, &BTreeMap::new(), DesignQualityOptions::default())
}

/// Same as [`deck_quality_warnings`], supplying resolved master/layout/theme background colours per page ID
/// so dark-ground slides evaluate `CONTRAST_LOW` accurately.
pub fn deck_quality_warnings_with_backgrounds(pages: &[Page], page_backgrounds: &BTreeMap<String, String>) -> Vec<Diagnostic> {
    deck_quality_warnings_with_options(pages, page_backgrounds, DesignQualityOptions::default())
}

/// Same as [`deck_quality_warnings_with_backgrounds`] for a deck whose file holds slide objects the pages do not: an imported
/// chart, table, group or SmartArt graphic is kept as it is in the file, not as a node. `with_kept_objects` names the pages
/// that have one. Such a page shows something, so it is not reported as `PAGE_EMPTY`.
pub fn deck_quality_warnings_with_kept_objects(
    pages: &[Page],
    page_backgrounds: &BTreeMap<String, String>,
    with_kept_objects: &BTreeSet<String>,
) -> Vec<Diagnostic> {
    let mut out = deck_quality_warnings_with_backgrounds(pages, page_backgrounds);
    out.retain(|d| d.code != PAGE_EMPTY || !d.node_id.as_ref().is_some_and(|page| with_kept_objects.contains(page)));
    out
}

/// Same as [`deck_quality_warnings_with_backgrounds`], with explicit [`DesignQualityOptions`].
pub fn deck_quality_warnings_with_options(
    pages: &[Page],
    page_backgrounds: &BTreeMap<String, String>,
    options: DesignQualityOptions,
) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for page in pages {
        let bounds: BTreeMap<String, Rect> = flatten(&page.nodes).into_iter().map(|node| (node.id.clone(), node.bounds)).collect();
        out.extend(warnings_for(std::slice::from_ref(page), &bounds, PageSurface::Slides, page_backgrounds, options));
        out.extend(dense_warning(page));
    }
    out.extend(closing_warning(pages));
    out.extend(topic_titles_warning(pages));
    out
}

#[derive(Clone, Copy)]
struct FlatNode<'a> {
    node: &'a Node,
    parent_index: Option<usize>,
    /// Cumulative opacity (0.0..=1.0) multiplying ancestor `Group` opacities with this node's own opacity.
    effective_opacity: f64,
}

fn flatten_with_meta(nodes: &[Node]) -> Vec<FlatNode<'_>> {
    fn walk<'a>(nodes: &'a [Node], parent_index: Option<usize>, ancestor_op: f64, out: &mut Vec<FlatNode<'a>>) {
        for node in nodes {
            if node.ext.hidden == Some(true) {
                continue;
            }
            let own_op = f64::from(node.style.opacity_milli.unwrap_or(1000).min(1000)) / 1000.0;
            let eff_op = (ancestor_op * own_op).clamp(0.0, 1.0);
            // A completely transparent Group hides its entire subtree (shapes, text, and shadows alike, `MCP-05`).
            if node.kind == NodeKind::Group && eff_op <= 0.0 {
                continue;
            }
            let idx = out.len();
            if eff_op > 0.0 {
                out.push(FlatNode { node, parent_index, effective_opacity: eff_op });
            }
            let child_anc_op = if node.kind == NodeKind::Group { eff_op } else { ancestor_op };
            let child_parent = if eff_op > 0.0 { Some(idx) } else { parent_index };
            walk(&node.children, child_parent, child_anc_op, out);
        }
    }
    let mut out = Vec::new();
    walk(nodes, None, 1.0, &mut out);
    out
}

fn is_ancestor(flat: &[FlatNode<'_>], maybe_ancestor: usize, mut idx: usize) -> bool {
    while let Some(parent) = flat.get(idx).and_then(|f| f.parent_index) {
        if parent == maybe_ancestor {
            return true;
        }
        idx = parent;
    }
    false
}

fn warnings_for(
    pages: &[Page],
    frames: &BTreeMap<String, Rect>,
    surface: PageSurface,
    page_backgrounds: &BTreeMap<String, String>,
    options: DesignQualityOptions,
) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for page in pages {
        let flat = flatten_with_meta(&page.nodes);
        let nodes: Vec<&Node> = flat.iter().map(|f| f.node).collect();
        let page_bg = page_backgrounds
            .get(&page.id)
            .and_then(|c| rgba(c))
            .map(|(r, g, b, _)| (f64::from(r), f64::from(g), f64::from(b)))
            .unwrap_or((255.0, 255.0, 255.0));
        let diagram_like = surface == PageSurface::Canvas && is_print_diagram_page(&nodes);
        let visible_containers = precompute_visible_containers(&flat, page, frames, surface, page_bg);
        let checks = PageChecks { page, frames, surface, diagram_like, page_bg, options };
        for index in 0..flat.len() {
            out.extend(node_warnings(index, &flat, &nodes, &visible_containers, &checks));
        }
        out.extend(page_warnings(&nodes, page, frames, surface, diagram_like, options));
        out.extend(page_empty_warning(&flat, page, frames));
    }
    out
}

/// PAGE_EMPTY: nothing on the page is visible except, at most, page-sized backgrounds. A component page is a source that default
/// exports leave out, so it may be empty.
fn page_empty_warning(flat: &[FlatNode<'_>], page: &Page, frames: &BTreeMap<String, Rect>) -> Option<Diagnostic> {
    if page.role == Some(designllm_contracts::PageRole::Component) || flat.iter().any(|item| is_page_content(item.node, page, frames)) {
        return None;
    }
    Some(warning(
        PAGE_EMPTY,
        &page.id,
        format!(
            "page {} has no visible text, image, table, path or shape besides a background; add its content or delete the page",
            page.id
        ),
    ))
}

/// Whether a visible node is content of its page rather than its background or an empty box.
fn is_page_content(node: &Node, page: &Page, frames: &BTreeMap<String, Rect>) -> bool {
    // Rows and cells draw on any kind of node that holds a table.
    if node.ext.table.is_some() {
        return true;
    }
    match node.kind {
        NodeKind::Text => !node.text.trim().is_empty(),
        NodeKind::Image | NodeKind::Video | NodeKind::Path | NodeKind::Line => true,
        // A group is content through its children, or when it draws rows, cells or a component without them.
        NodeKind::Group => node.ext.repeat.is_some() || node.ext.instance.is_some(),
        NodeKind::Rectangle | NodeKind::Ellipse => {
            let painted = node.style.gradient.is_some()
                || visible_color(&node.style.fill, &node.style)
                || (node.style.stroke_width > 0 && visible_color(&node.style.stroke, &node.style))
                || !node.style.shadows.is_empty();
            let background = frames.get(&node.id).is_some_and(|frame| covers_share(*frame, page, 0.85));
            !node.text.trim().is_empty() || (painted && !background)
        }
    }
}

/// The visible text of a slide, in draw order.
fn slide_texts(page: &Page) -> Vec<&Node> {
    flatten(&page.nodes).into_iter().filter(|node| live_text(node)).collect()
}

/// The title of a slide: prefers the uniquely largest short text in the top title band (`y < 28%` of slide height)
/// so large body KPI numbers (e.g. 60 pt stat) do not steal the title role; falls back to whole-slide largest text.
fn slide_title<'a>(page: &Page, texts: &[&'a Node]) -> Option<&'a Node> {
    let is_short_text = |node: &&Node| {
        node.kind == NodeKind::Text
            && node.style.font_size > 0
            && node.text.lines().filter(|line| !line.trim().is_empty()).count() <= 2
    };
    let top_band_limit = if page.size.height > 0 { page.size.height * 28 / 100 } else { i64::MAX };
    let top_candidates: Vec<&'a Node> = texts
        .iter()
        .copied()
        .filter(|n| is_short_text(n) && n.bounds.y < top_band_limit)
        .collect();
    if let Some(top_title) = top_candidates.iter().copied().find(|node| {
        top_candidates.iter().all(|other| std::ptr::eq(*other, *node) || node.style.font_size > other.style.font_size)
    }) {
        return Some(top_title);
    }
    texts.iter().copied().find(|node| {
        is_short_text(node)
            && texts.iter().all(|other| std::ptr::eq(*other, *node) || node.style.font_size > other.style.font_size)
    })
}

/// Whether a slide is a references/bibliography/appendix listing (exempt from density and claim-title checks).
fn is_references_slide(title: Option<&Node>) -> bool {
    let Some(t) = title else { return false };
    let clean = t.text.trim().trim_end_matches([':', '.', '·']).trim().to_ascii_lowercase();
    matches!(
        clean.as_str(),
        "references" | "bibliography" | "appendix" | "sources" | "citations" | "참고문헌" | "참고 자료" | "참고자료" | "부록" | "출처"
    )
}

/// Whether a slide is a section divider (at most 3 visible non-background nodes: either a lone large title >= 28 pt,
/// or a display-scale title >= 36 pt with at most one short subtitle <= 6 words).
fn is_section_divider_slide(page: &Page, texts: &[&Node], title: Option<&Node>) -> bool {
    let Some(t) = title else { return false };
    let non_bg_nodes = flatten(&page.nodes)
        .into_iter()
        .filter(|n| !(n.kind == NodeKind::Rectangle && n.text.trim().is_empty() && covers_share(n.bounds, page, BACKGROUND_PANEL_SHARE)))
        .count();
    if non_bg_nodes > 3 {
        return false;
    }
    if texts.len() == 1 && t.style.font_size >= 28 * EMU_PER_PT {
        return true;
    }
    if texts.len() == 2 && t.style.font_size >= 36 * EMU_PER_PT {
        let body_words: usize = texts
            .iter()
            .filter(|n| !std::ptr::eq(**n, t))
            .map(|n| n.text.split_whitespace().count())
            .sum();
        return body_words <= 6;
    }
    false
}

/// Whether `c` is a Hangul, Han (CJK), Hiragana, or Katakana character.
fn is_cjk(c: char) -> bool {
    matches!(
        u32::from(c),
        0x1100..=0x11FF | 0x3040..=0x30FF | 0x3130..=0x318F | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF
    )
}

/// SLIDE_TEXT_DENSE: more than `DENSE_WORDS` words (or > `DENSE_CJK_CHARS` CJK characters, or combined equivalent)
/// outside the title, or a text box of `DENSE_LINES` or more lines.
fn dense_warning(page: &Page) -> Option<Diagnostic> {
    let texts = slide_texts(page);
    let title = slide_title(page, &texts);
    if is_references_slide(title) {
        return None;
    }
    let body: Vec<&Node> = texts.iter().copied().filter(|node| !title.is_some_and(|title| std::ptr::eq(title, *node))).collect();
    let count = |node: &&Node| node.text.split_whitespace().count();
    let cjk_count = |node: &&Node| node.text.chars().filter(|&c| is_cjk(c)).count();
    let non_cjk_words = |node: &&Node| node.text.split_whitespace().filter(|tok| !tok.chars().any(is_cjk)).count();
    let words: usize = body.iter().map(count).sum();
    let cjk_chars: usize = body.iter().map(cjk_count).sum();
    let equivalent_words: usize = body.iter().map(non_cjk_words).sum::<usize>() + cjk_chars / 3;
    let lines = |node: &&Node| node.text.lines().filter(|line| !line.trim().is_empty()).count();
    if let Some(wall) = body.iter().find(|node| lines(node) >= DENSE_LINES) {
        return Some(
            warning(SLIDE_TEXT_DENSE, &wall.id, format!(
                "{} holds {} lines of points; keep 3 to 5 on a slide and split the rest onto another slide, the notes or the appendix",
                wall.id, lines(wall)
            ))
            .with_param("count", lines(wall)),
        );
    }
    if words > DENSE_WORDS {
        let anchor = body.iter().max_by_key(|node| count(node))?;
        return Some(
            warning(SLIDE_TEXT_DENSE, &anchor.id, format!(
                "this slide carries {words} words besides its title; keep about 40, and move detail to the speaker notes or another slide"
            ))
            .with_param("count", words),
        );
    }
    if cjk_chars > DENSE_CJK_CHARS || equivalent_words > DENSE_WORDS {
        let anchor = body.iter().max_by_key(|node| cjk_count(node) + non_cjk_words(node) * 3)?;
        return Some(
            warning(SLIDE_TEXT_DENSE, &anchor.id, format!(
                "this slide carries {cjk_chars} CJK characters ({words} tokens) besides its title; keep under 180 CJK characters and move detail to speaker notes or another slide"
            ))
            .with_param("count", cjk_chars)
            .with_param("cjk_chars", cjk_chars),
        );
    }
    None
}

/// Whether a short Korean/CJK title reads as a claim/predicate rather than a bare topic label.
fn is_korean_claim_title(text: &str) -> bool {
    let trimmed = text.trim().trim_end_matches(['.', '!', '?', '…']);
    let cjk_chars = trimmed.chars().filter(|&c| is_cjk(c)).count();
    if cjk_chars >= 10 {
        return true;
    }
    if cjk_chars == 0 {
        return false;
    }
    const ENDINGS: &[&str] = &["한다", "했다", "된다", "이다", "였다", "있다", "없다", "다", "됨", "함"];
    if ENDINGS.iter().any(|suffix| trimmed.ends_with(suffix)) {
        return true;
    }
    const ACTION_STEMS: &[&str] = &["증가", "감소", "개선", "달성", "필요", "절감", "확대", "단축", "줄", "높"];
    ACTION_STEMS.iter().any(|stem| trimmed.contains(stem))
}

/// SLIDE_TOPIC_TITLES: most content slides (not the first or the last) are titled with a short label without a number
/// instead of a sentence that states the slide's point.
fn topic_titles_warning(pages: &[Page]) -> Option<Diagnostic> {
    let content = pages.get(1..pages.len().saturating_sub(1))?;
    let titles: Vec<&Node> = content
        .iter()
        .filter_map(|page| {
            let texts = slide_texts(page);
            let title = slide_title(page, &texts)?;
            if is_references_slide(Some(title)) || is_section_divider_slide(page, &texts, Some(title)) {
                return None;
            }
            Some(title)
        })
        .collect();
    let topic = |node: &&&Node| {
        node.text.split_whitespace().count() <= TOPIC_WORDS
            && !node.text.chars().any(|c| c.is_ascii_digit())
            && !is_korean_claim_title(&node.text)
    };
    let topics: Vec<&&Node> = titles.iter().filter(topic).collect();
    if topics.len() < TOPIC_SLIDES || topics.len() * 2 <= titles.len() {
        return None;
    }
    let first = topics[0];
    Some(
        warning(SLIDE_TOPIC_TITLES, &first.id, format!(
            "{} of {} content slide titles are topic labels such as \"{}\"; title each slide with the one-sentence claim it shows",
            topics.len(), titles.len(), first.text.trim()
        ))
        .with_param("count", topics.len()),
    )
}

fn warning_with_severity(code: &str, node_id: &str, message: String, severity: QualitySeverity) -> Diagnostic {
    Diagnostic { code: code.into(), message, node_id: Some(node_id.into()), blocking: false, params: Default::default() }
        .with_param("severity", severity.as_str())
}

fn warning(code: &str, node_id: &str, message: String) -> Diagnostic {
    let severity = default_severity(code, &BTreeMap::new());
    warning_with_severity(code, node_id, message, severity)
}

/// A visible node whose kind can draw text (excludes faint/watermark text with opacity < 0.30).
fn live_text(node: &Node) -> bool {
    matches!(node.kind, NodeKind::Text | NodeKind::Rectangle | NodeKind::Ellipse)
        && node.ext.hidden != Some(true)
        && node.style.opacity_milli.is_none_or(|op| op >= 300)
        && !node.text.trim().is_empty()
}

fn live_text_flat(item: &FlatNode<'_>) -> bool {
    live_text(item.node) && item.effective_opacity >= 0.30
}

/// The node tree in draw order, parents before their children. Like `flatten_with_meta`, a fully transparent
/// Group paints nothing, so its subtree is skipped (`MCP-05`).
fn flatten(nodes: &[Node]) -> Vec<&Node> {
    let mut out = Vec::new();
    for node in nodes {
        let transparent_group = node.kind == NodeKind::Group && node.style.opacity_milli == Some(0);
        if node.ext.hidden != Some(true) && !transparent_group {
            out.push(node);
            out.extend(flatten(&node.children));
        }
    }
    out
}

struct PageChecks<'a> {
    page: &'a Page,
    frames: &'a BTreeMap<String, Rect>,
    surface: PageSurface,
    diagram_like: bool,
    page_bg: (f64, f64, f64),
    options: DesignQualityOptions,
}

fn node_warnings(
    index: usize,
    flat: &[FlatNode<'_>],
    nodes: &[&Node],
    visible_containers: &[bool],
    checks: &PageChecks<'_>,
) -> Vec<Diagnostic> {
    let PageChecks { page, frames, surface, diagram_like, page_bg, options } = *checks;
    let node = flat[index].node;
    let above = &nodes[index + 1..];
    let eff_op = flat[index].effective_opacity;
    let mut out = Vec::new();
    // Template fields are a Canvas finding: the templates are Canvas templates, and a deck or manual names buttons in brackets.
    // Faint text counts too (every node `flat` keeps is painted, and HTML keeps even near-invisible text). A component page is
    // a source that default exports leave out.
    let fields = if surface == PageSurface::Canvas
        && page.role != Some(designllm_contracts::PageRole::Component)
        && matches!(node.kind, NodeKind::Text | NodeKind::Rectangle | NodeKind::Ellipse)
    {
        template_fields(&node.text)
    } else {
        Vec::new()
    };
    let holds_fields = !fields.is_empty();
    if holds_fields {
        out.push(
            warning(TEXT_PLACEHOLDER, &node.id, format!("text {} still holds template fields to fill in or delete: {}", node.id, fields.join(", ")))
                .with_param("fields", fields),
        );
    }
    if live_text_flat(&flat[index]) {
        if emoji_as_icon(&node.text) {
            out.push(warning(ICON_EMOJI, &node.id, format!("text {} starts with an emoji or is only emoji, so it reads as an icon", node.id)));
        }
        if !holds_fields {
            out.extend(placeholder_warning(&node.id, &node.text));
        }
        if let Some(diag) = contrast_and_gray_warnings(node, index, flat, frames, surface, page_bg, eff_op) {
            out.extend(diag);
        }
        if let Some(diag) = tiny_text_warning(node, surface, diagram_like) {
            out.push(diag);
        }
        // On Canvas, real font shaping (`TEXT_OVERFLOW -> TEXT_CLIPPED`) handles box overflow;
        // heuristic box clipping only runs on Slides (where validate does not run font shaping).
        if let Some(diag) = text_clipped_warning(node, page, frames, surface == PageSurface::Slides) {
            out.push(diag);
        }
        let line = || (surface == PageSurface::Canvas).then(|| line_through_text_warning(node, index, flat, frames)).flatten();
        if let Some(diag) = text_overlap_warning(node, index, flat, frames).or_else(line) {
            out.push(diag);
        }
        if let Some(diag) = padding_cramped_warning(node, index, nodes, page, frames, surface, visible_containers) {
            out.push(diag);
        }
        if let Some(diag) = edge_flush_warning(node, page, frames, surface, diagram_like) {
            out.push(diag);
        }
    }
    // shortcut: a path frame does not establish its filled area; inspect path geometry before warning on it.
    if let Some(gradient) = node.style.gradient.as_ref().filter(|_| matches!(node.kind, NodeKind::Rectangle | NodeKind::Ellipse)) {
        let large = frames.get(&node.id).is_some_and(|frame| covers_page(*frame, page));
        if large && purple_gradient(gradient, &node.style) {
            out.push(warning(FILL_STOCK_GRADIENT, &node.id, format!("large shape {} is filled with a purple or indigo gradient", node.id)));
        }
    }
    if options.include_taste_advisories
        && node.kind == NodeKind::Rectangle
        && node.style.gradient.is_none()
        && frames.get(&node.id).is_some_and(|frame| covers_share(*frame, page, 0.5))
        && cream_fill(&node.style)
        && !above.iter().any(|other| covers_background(node, other, page, frames))
    {
        out.push(warning(BACKGROUND_CREAM, &node.id, format!("large background {} has a warm off-white fill", node.id)));
    }
    if matches!(node.kind, NodeKind::Rectangle | NodeKind::Ellipse) && heavy_shadow(&node.style) {
        out.push(warning(SHADOW_HEAVY, &node.id, format!("the shadow on {} blurs at least 32 px and is at least 0.25 opaque", node.id)));
    }
    if matches!(node.kind, NodeKind::Rectangle | NodeKind::Ellipse | NodeKind::Image) {
        if options.include_taste_advisories && node.style.shadows.iter().any(|shadow| hard_offset_shadow(shadow, &node.style)) {
            out.push(warning(SHADOW_HARD_OFFSET, &node.id, format!(
                "the shadow on {} has no blur and is cast at an offset, the hard block shadow of a neobrutalist costume; give it a soft blur or remove it",
                node.id
            )));
        }
        if node.style.shadows.iter().any(|shadow| glow_shadow(shadow, &node.style)) {
            out.push(warning(SHADOW_GLOW, &node.id, format!(
                "the shadow on {} is a coloured glow with no offset, decoration rather than depth; use a neutral shadow with an offset, or none",
                node.id
            )));
        }
    }
    if node.kind == NodeKind::Rectangle && ghost_card(&node.style) {
        out.push(warning(CARD_GHOST, &node.id, format!(
            "{} has both an outline and a wide soft shadow; show its elevation once, with the outline or with the shadow",
            node.id
        )));
    }
    if options.include_taste_advisories {
        if let Some(message) = stock_color_message(node, page, frames) {
            out.push(warning(COLOR_STOCK_DEFAULT, &node.id, message));
        }
    }
    out
}

/// The stock colour `color` is (within `STOCK_DISTANCE`), by its name.
pub fn stock_color(color: &str) -> Option<&'static str> {
    let (r, g, b, _) = rgba(color)?;
    STOCK_COLORS.iter().find_map(|(stock, name)| {
        let (sr, sg, sb, _) = rgba(stock)?;
        let distance = [(r, sr), (g, sg), (b, sb)].iter().map(|(a, b)| (f64::from(*a) - f64::from(*b)).powi(2)).sum::<f64>().sqrt();
        (distance <= STOCK_DISTANCE).then_some(*name)
    })
}

/// Whether `color` is dark navy (blue hue, lightness at most 0.32, saturation at least 0.25).
pub fn navy(color: &str) -> bool {
    let Some((r, g, b, _)) = rgba(color) else { return false };
    let Some((hue, chroma)) = hue_and_chroma(color) else { return false };
    if chroma < NAVY_CHROMA_MIN { return false; }
    let max = f64::from(r.max(g).max(b)) / 255.0;
    let min = f64::from(r.min(g).min(b)) / 255.0;
    let lightness = (max + min) / 2.0;
    if lightness == 0.0 { return false; }
    let saturation = (max - min) / (1.0 - (2.0 * lightness - 1.0).abs());
    (NAVY_HUE_MIN..=NAVY_HUE_MAX).contains(&hue) && lightness <= NAVY_LIGHTNESS_MAX && saturation >= NAVY_SATURATION_MIN
}

/// Whether a colour paints at least half opaque on this node.
fn visible_color(color: &str, style: &Style) -> bool {
    rgba(color).is_some_and(|(_, _, _, alpha)| u32::from(alpha) * style.opacity_milli.unwrap_or(1000).min(1000) >= 255 * 500)
}

/// COLOR_STOCK_DEFAULT: a visible solid shape fill or a text colour that is a stock colour, or a shape of at least
/// `NAVY_SHARE` of the page filled with dark navy. Gradients are left to FILL_STOCK_GRADIENT.
fn stock_color_message(node: &Node, page: &Page, frames: &BTreeMap<String, Rect>) -> Option<String> {
    let shape = matches!(node.kind, NodeKind::Rectangle | NodeKind::Ellipse | NodeKind::Path);
    if shape && node.style.gradient.is_none() && visible_color(&node.style.fill, &node.style) {
        if let Some(name) = stock_color(&node.style.fill) {
            return Some(format!("{} is filled with {} ({name}), a stock default colour; choose a palette of your own", node.id, node.style.fill));
        }
        let sizeable = frames.get(&node.id).is_some_and(|frame| covers_share(*frame, page, NAVY_SHARE));
        if sizeable && navy(&node.style.fill) {
            return Some(format!("{} is filled with dark navy {}, the default dark surface of generated designs; use a neutral near-black or a palette colour", node.id, node.style.fill));
        }
    }
    if live_text(node) && visible_color(&node.style.color, &node.style) {
        if let Some(name) = stock_color(&node.style.color) {
            return Some(format!("text {} uses {} ({name}), a stock default colour; choose a palette of your own", node.id, node.style.color));
        }
    }
    None
}

fn page_warnings(
    nodes: &[&Node],
    page: &Page,
    frames: &BTreeMap<String, Rect>,
    surface: PageSurface,
    diagram_like: bool,
    options: DesignQualityOptions,
) -> Vec<Diagnostic> {
    let texts: Vec<&Node> = nodes.iter().copied().filter(|node| live_text(node)).collect();
    let mut out = Vec::new();
    let mut labelled: BTreeSet<&str> = BTreeSet::new();

    // Use a uniquely largest short text as the title; compare measured frames and font sizes for labels.
    let heading = texts.iter().copied().find(|node| node.kind == NodeKind::Text && node.style.font_size > 0
        && node.text.chars().count() <= 60 && !is_body(&node.text)
        && texts.iter().all(|other| std::ptr::eq(*other, *node) || node.style.font_size > other.style.font_size));
    if let Some(heading) = heading {
        if title_fits_one_line(heading, frames) {
            out.push(warning(TITLE_LINE_BREAKS, &heading.id, "short title contains an explicit line break".into()));
        }
        if let Some(label) = texts.iter().copied().find(|node| extra_label(node, heading, frames)) {
            out.push(warning(TEXT_EXTRA_LABEL, &label.id, "short auxiliary label is close to the title".into()));
            labelled.insert(label.id.as_str());
        }
    }

    if options.include_taste_advisories {
        for (label, heading) in eyebrows(&texts, frames) {
            if labelled.insert(label.id.as_str()) {
                out.push(warning(TEXT_EYEBROW, &label.id, format!(
                    "{} is a short upper-case or letter-spaced label right above the heading {}, an eyebrow of generated designs; delete it and let the heading speak",
                    label.id, heading.id
                )));
            }
        }

        if let Some(first) = section_numbers(&texts) {
            out.push(warning(TEXT_SECTION_NUMBER, &first.id, format!(
                "{} starts a run of section numbers (01, 02, 03) used as decoration; remove them unless the reader needs the order",
                first.id
            )));
        }
    }

    for (inner, outer) in nested_cards(nodes, frames) {
        out.push(warning(CARD_NESTED, &inner.id, format!(
            "{} is a shadowed card inside the shadowed card {}; keep one card and group the inner content with spacing or a hairline",
            inner.id, outer.id
        )));
    }

    // A title must be short and uniquely larger than the other text on the page.
    let hits: Vec<usize> = texts.iter().map(|node| filler_count(&node.text)).collect();
    let total: usize = hits.iter().sum();
    let title = (0..texts.len()).find(|&i| {
        !is_body(&texts[i].text) && texts.len() > 1
            && texts.iter().enumerate().all(|(j, other)| i == j || texts[i].style.font_size > other.style.font_size)
    });
    let title_hit = title.is_some_and(|i| hits[i] > 0);
    if title_hit || total >= 2 {
        let anchor = match title {
            Some(i) if title_hit => i,
            _ => hits.iter().position(|&n| n > 0).unwrap_or(0),
        };
        out.push(warning(TEXT_VAGUE_WORDING, &texts[anchor].id, format!("{total} filler words on this page, or one in its title")).with_param("count", total));
    }

    if options.include_taste_advisories {
        if let Some(card) = card_row(nodes, frames) {
            out.push(warning(LAYOUT_REPEATED_CARDS, &card.id, format!("a row of identical shadowed cards starts at {}", card.id)));
        }
    }

    for (bar, card, edge) in accent_bars(nodes, frames) {
        out.push(warning(ACCENT_BAR, &bar.id, format!(
            "{} is a coloured bar along the {edge} edge of {}, the blog-callout look of generated designs; remove it and show emphasis with size, weight or position",
            bar.id, card.id
        )));
    }

    let text_nodes: Vec<&Node> = texts.iter().copied().filter(|node| node.kind == NodeKind::Text).collect();
    let total_centred_lines: usize = text_nodes
        .iter()
        .map(|node| {
            node.text
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| line.chars().count().div_ceil(55).max(1))
                .sum::<usize>()
        })
        .sum();
    // Exempt concise centred posters, invitations, and CenteredMonument heroes (<= 6 total visual lines).
    if text_nodes.len() >= CENTRED_TEXTS
        && total_centred_lines > 6
        && text_nodes.iter().all(|node| node.style.align == "center")
        && text_nodes.iter().any(|node| is_body(&node.text))
    {
        out.push(
            warning(LAYOUT_ALL_CENTERED, &text_nodes[0].id, format!("all {} text nodes on this page are centred, body copy included", text_nodes.len()))
                .with_param("count", text_nodes.len()),
        );
    }

    let sizes: BTreeSet<i64> = text_nodes.iter().map(|node| node.style.font_size.saturating_add(EMU_PER_PT / 2) / EMU_PER_PT).collect();
    if sizes.len() >= TEXT_SIZES {
        out.push(warning(TEXT_SIZE_SPREAD, &text_nodes[0].id, format!("this page uses {} text sizes", sizes.len())).with_param("count", sizes.len()));
    }

    if !diagram_like {
        if let Some(diag) = type_hierarchy_warning(&texts, frames) {
            out.push(diag);
        }
    }

    if let Some(diag) = whitespace_crowded_warning(nodes, page, frames, surface) {
        out.push(diag);
    }
    out
}

/// Whether a Canvas page looks like a print-size technical/paper diagram (connecting arrows and uniform small labels).
fn is_print_diagram_page(nodes: &[&Node]) -> bool {
    let lines = nodes.iter().filter(|n| n.kind == NodeKind::Line).count();
    let arrows = nodes.iter().filter(|n| n.kind == NodeKind::Line && (n.style.stroke_start.is_some() || n.style.stroke_end.is_some())).count();
    let max_font = nodes.iter().filter(|n| live_text(n)).map(|n| n.style.font_size).max().unwrap_or(0);
    (arrows >= 2 || lines >= 4) && max_font > 0 && max_font <= 11 * EMU_PER_PT
}

fn composite_over(fg: (f64, f64, f64), alpha: f64, bg: (f64, f64, f64)) -> (f64, f64, f64) {
    let a = alpha.clamp(0.0, 1.0);
    (fg.0 * a + bg.0 * (1.0 - a), fg.1 * a + bg.1 * (1.0 - a), fg.2 * a + bg.2 * (1.0 - a))
}

fn rgb_to_hex(rgb: (f64, f64, f64)) -> String {
    format!(
        "#{:02X}{:02X}{:02X}",
        rgb.0.round().clamp(0.0, 255.0) as u8,
        rgb.1.round().clamp(0.0, 255.0) as u8,
        rgb.2.round().clamp(0.0, 255.0) as u8
    )
}

fn chroma_and_lightness_rgb(rgb: (f64, f64, f64)) -> (f64, f64) {
    let max = rgb.0.max(rgb.1).max(rgb.2) / 255.0;
    let min = rgb.0.min(rgb.1).min(rgb.2) / 255.0;
    (max - min, (max + min) / 2.0)
}

fn rgb_distance(a: (f64, f64, f64), b: (f64, f64, f64)) -> f64 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2) + (a.2 - b.2).powi(2)).sqrt()
}

fn frame_contains_point(kind: NodeKind, frame: Rect, cx: i64, cy: i64) -> bool {
    if frame.width <= 0 || frame.height <= 0 {
        return false;
    }
    if cx < frame.x || cx >= frame.x + frame.width || cy < frame.y || cy >= frame.y + frame.height {
        return false;
    }
    if kind == NodeKind::Ellipse {
        let rx = frame.width as f64 / 2.0;
        let ry = frame.height as f64 / 2.0;
        let dx = (cx as f64 - (frame.x as f64 + rx)) / rx;
        let dy = (cy as f64 - (frame.y as f64 + ry)) / ry;
        return dx * dx + dy * dy <= 1.0;
    }
    true
}

/// CSS linear-gradient parameter `t` in `[0.0, 1.0]` at point `(px, py)` inside `bounds`,
/// matching `designllm_render::effects::gradient_line` (0 deg = bottom to top, clockwise).
fn gradient_t_at_point(bounds: Rect, angle_millideg: i32, px: i64, py: i64) -> f64 {
    let theta = f64::from(angle_millideg.rem_euclid(360_000)) / 1000.0 * std::f64::consts::PI / 180.0;
    let (w, h) = (bounds.width as f64, bounds.height as f64);
    let len = (w * theta.sin()).abs() + (h * theta.cos()).abs();
    if len <= 1e-6 {
        return 0.5;
    }
    let (ux, uy) = (theta.sin(), -theta.cos());
    let (cx, cy) = (bounds.x as f64 + w / 2.0, bounds.y as f64 + h / 2.0);
    let proj = (px as f64 - cx) * ux + (py as f64 - cy) * uy;
    (proj / len + 0.5).clamp(0.0, 1.0)
}

/// Linearly interpolates RGBA (`r, g, b` in `0..=255`, `a` in `0..=1`) along a gradient at `t ∈ [0, 1]`.
fn sample_gradient_rgba(gradient: &Gradient, t: f64) -> Option<(f64, f64, f64, f64)> {
    let mut stops: Vec<(f64, (f64, f64, f64, f64))> = gradient
        .stops
        .iter()
        .filter_map(|s| {
            let (r, g, b, a) = rgba(&s.color)?;
            let pos = (f64::from(s.pos_milli) / 1000.0).clamp(0.0, 1.0);
            Some((pos, (f64::from(r), f64::from(g), f64::from(b), f64::from(a) / 255.0)))
        })
        .collect();
    if stops.is_empty() {
        return None;
    }
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    if t <= stops[0].0 {
        return Some(stops[0].1);
    }
    let last = *stops.last()?;
    if t >= last.0 {
        return Some(last.1);
    }
    for win in stops.windows(2) {
        let (p0, c0) = win[0];
        let (p1, c1) = win[1];
        if t <= p1 {
            let span = (p1 - p0).max(1e-9);
            let u = ((t - p0) / span).clamp(0.0, 1.0);
            return Some((
                c0.0 + (c1.0 - c0.0) * u,
                c0.1 + (c1.1 - c0.1) * u,
                c0.2 + (c1.2 - c0.2) * u,
                c0.3 + (c1.3 - c0.3) * u,
            ));
        }
    }
    Some(last.1)
}

fn apply_node_paint_over(
    node: &Node,
    eff_op: f64,
    frame: Option<Rect>,
    sample_point: Option<(i64, i64)>,
    surface: PageSurface,
    bgs: &mut Vec<(f64, f64, f64)>,
    obscured_by_image: &mut bool,
) {
    let op = eff_op.clamp(0.0, 1.0);
    if op <= 0.0 {
        return;
    }
    if node.kind == NodeKind::Image && node.asset.is_some() {
        if op >= 0.4 {
            *obscured_by_image = true;
        }
        return;
    }
    let paints_fill = matches!(node.kind, NodeKind::Rectangle | NodeKind::Ellipse | NodeKind::Path)
        || (surface == PageSurface::Slides && node.kind == NodeKind::Text);
    if !paints_fill {
        return;
    }
    if let Some(gradient) = node.style.gradient.as_ref().filter(|g| !g.stops.is_empty() && node.kind != NodeKind::Path) {
        let mut next = Vec::new();
        let mut all_opaque = true;
        // Interpolate the gradient locally around the text center `(cx, cy)` (+/- 10%) so bottom scrims
        // and directional gradients are measured where the text actually sits instead of at distant stops.
        let samples: Vec<(f64, f64, f64, f64)> = match (frame, sample_point) {
            (Some(rect), Some((px, py))) if rect.width > 0 && rect.height > 0 => {
                let t = gradient_t_at_point(rect, gradient.angle_millideg, px, py);
                [(t - 0.10).clamp(0.0, 1.0), t, (t + 0.10).clamp(0.0, 1.0)]
                    .into_iter()
                    .filter_map(|pos| sample_gradient_rgba(gradient, pos))
                    .collect()
            }
            _ => gradient
                .stops
                .iter()
                .filter_map(|s| rgba(&s.color).map(|(r, g, b, a)| (f64::from(r), f64::from(g), f64::from(b), f64::from(a) / 255.0)))
                .collect(),
        };
        for (r, g, b, a) in samples {
            let eff_a = a * op;
            if eff_a < 0.99 {
                all_opaque = false;
            }
            for &bg in bgs.iter() {
                next.push(composite_over((r, g, b), eff_a, bg));
            }
        }
        if !next.is_empty() {
            if next.len() > 8 {
                next.sort_by(|a, b| relative_luminance_rgb(*a).total_cmp(&relative_luminance_rgb(*b)));
                let first = next[0];
                let mid = next[next.len() / 2];
                let last = *next.last().unwrap();
                let max_chroma = *next.iter().max_by(|a, b| chroma_and_lightness_rgb(**a).0.total_cmp(&chroma_and_lightness_rgb(**b).0)).unwrap();
                next = vec![first, mid, last, max_chroma];
            }
            *bgs = next;
            if all_opaque {
                *obscured_by_image = false;
            }
        }
    } else if let Some((r, g, b, a)) = rgba(&node.style.fill) {
        let eff_a = (f64::from(a) / 255.0) * op;
        if eff_a > 0.0 {
            for bg in bgs.iter_mut() {
                *bg = composite_over((f64::from(r), f64::from(g), f64::from(b)), eff_a, *bg);
            }
            if eff_a >= 0.99 {
                *obscured_by_image = false;
            }
        }
    }
}

/// Alpha-composited candidate background RGB colours behind `target` (at `target_index` in draw order).
/// Returns `None` when an opaque raster image sits behind the text and prevents exact static measurement.
fn effective_backgrounds(
    target_index: usize,
    target: &Node,
    flat: &[FlatNode<'_>],
    frames: &BTreeMap<String, Rect>,
    surface: PageSurface,
    page_bg: (f64, f64, f64),
    include_self_fill: bool,
) -> Option<Vec<(f64, f64, f64)>> {
    let mut bgs = vec![page_bg];
    let mut obscured_by_image = false;
    let tf = frames.get(&target.id).copied().filter(|f| f.width > 0 && f.height > 0);
    let sample_pt = tf.map(|f| (f.x + f.width / 2, f.y + f.height / 2));
    if let Some((cx, cy)) = sample_pt {
        for other in &flat[..target_index] {
            let Some(of) = frames.get(&other.node.id).copied() else { continue };
            if !frame_contains_point(other.node.kind, of, cx, cy) {
                continue;
            }
            apply_node_paint_over(other.node, other.effective_opacity, Some(of), sample_pt, surface, &mut bgs, &mut obscured_by_image);
        }
    }
    if include_self_fill
        && (matches!(target.kind, NodeKind::Rectangle | NodeKind::Ellipse)
            || (surface == PageSurface::Slides && target.kind == NodeKind::Text))
    {
        let own_op = flat.get(target_index).map_or_else(
            || f64::from(target.style.opacity_milli.unwrap_or(1000).min(1000)) / 1000.0,
            |f| f.effective_opacity,
        );
        apply_node_paint_over(target, own_op, tf, sample_pt, surface, &mut bgs, &mut obscured_by_image);
    }
    if obscured_by_image { None } else { Some(bgs) }
}

fn is_large_text(style: &Style) -> bool {
    let bold = style.bold || style.font_weight.is_some_and(|w| w >= 700);
    style.font_size >= LARGE_TEXT_PT || (bold && style.font_size >= LARGE_BOLD_TEXT_PT)
}

/// Computes the worst-case WCAG contrast ratio of a text node against its composited background.
pub fn text_contrast_ratio(node_index: usize, node: &Node, nodes: &[&Node], frames: &BTreeMap<String, Rect>) -> Option<(f64, (f64, f64, f64))> {
    if !live_text(node) {
        return None;
    }
    let (tr, tg, tb, ta) = rgba(&node.style.color)?;
    let node_op = f64::from(node.style.opacity_milli.unwrap_or(1000).min(1000)) / 1000.0;
    let text_alpha = (f64::from(ta) / 255.0) * node_op;
    if text_alpha < 0.01 {
        return None;
    }
    let flat: Vec<FlatNode<'_>> = nodes
        .iter()
        .copied()
        .map(|n| FlatNode {
            node: n,
            parent_index: None,
            effective_opacity: f64::from(n.style.opacity_milli.unwrap_or(1000).min(1000)) / 1000.0,
        })
        .collect();
    let bgs = effective_backgrounds(node_index, node, &flat, frames, PageSurface::Canvas, (255.0, 255.0, 255.0), true)?;
    let fg_raw = (f64::from(tr), f64::from(tg), f64::from(tb));
    bgs.into_iter()
        .map(|bg| {
            let fg = composite_over(fg_raw, text_alpha, bg);
            (contrast_ratio_rgb(fg, bg), bg)
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
}

/// CONTRAST_LOW and GRAY_ON_COLOR for one visible text node.
fn contrast_and_gray_warnings(
    node: &Node,
    index: usize,
    flat: &[FlatNode<'_>],
    frames: &BTreeMap<String, Rect>,
    surface: PageSurface,
    page_bg: (f64, f64, f64),
    eff_op: f64,
) -> Option<Vec<Diagnostic>> {
    let (tr, tg, tb, ta) = rgba(&node.style.color)?;
    let text_alpha = (f64::from(ta) / 255.0) * eff_op.clamp(0.0, 1.0);
    if text_alpha < 0.01 {
        return None;
    }
    let bgs = effective_backgrounds(index, node, flat, frames, surface, page_bg, true)?;
    let fg_raw = (f64::from(tr), f64::from(tg), f64::from(tb));
    let mut out = Vec::new();

    let min_required = if is_large_text(&node.style) { CONTRAST_LARGE_MIN } else { CONTRAST_BODY_MIN };
    if let Some((worst_ratio, worst_bg)) = bgs
        .iter()
        .map(|&bg| (contrast_ratio_rgb(composite_over(fg_raw, text_alpha, bg), bg), bg))
        .min_by(|a, b| a.0.total_cmp(&b.0))
    {
        if worst_ratio < min_required {
            let severity = if worst_ratio < CONTRAST_LARGE_MIN { QualitySeverity::Error } else { QualitySeverity::Warning };
            let rounded = (worst_ratio * 10.0).round() / 10.0;
            let bg_hex = rgb_to_hex(worst_bg);
            out.push(
                warning_with_severity(
                    CONTRAST_LOW,
                    &node.id,
                    format!(
                        "text {} ({}) on {} has contrast {:.2}:1; at least {:.1}:1 is required",
                        node.id, node.style.color, bg_hex, worst_ratio, min_required
                    ),
                    severity,
                )
                .with_param("ratio", rounded)
                .with_param("min", min_required),
            );
        }
    }

    let (text_chroma, text_lightness) = chroma_and_lightness_rgb(fg_raw);
    let is_mid_gray_text = text_chroma < GRAY_TEXT_CHROMA_MAX
        && (GRAY_TEXT_LIGHTNESS_MIN..=GRAY_TEXT_LIGHTNESS_MAX).contains(&text_lightness);
    if is_mid_gray_text {
        if let Some(bg) = bgs.iter().copied().find(|&bg| {
            chroma_and_lightness_rgb(bg).0 >= ACCENT_CHROMA_MIN
                && contrast_ratio_rgb(composite_over(fg_raw, text_alpha, bg), bg) < 7.0
        }) {
            let bg_hex = rgb_to_hex(bg);
            out.push(warning_with_severity(
                GRAY_ON_COLOR,
                &node.id,
                format!(
                    "text {} uses low-chroma grey {} on chromatic surface {}; tint the ink to match the hue or use near-black/white",
                    node.id, node.style.color, bg_hex
                ),
                QualitySeverity::Warning,
            ));
        }
    }
    Some(out)
}

/// TYPE_HIERARCHY_FLAT: 3+ laid-out text nodes on a page whose largest heading is < 1.25x the representative body size.
/// Uses character-count-weighted mode (falling back to lower 25th percentile when display lines dominate char count)
/// so posters with 2 huge headings + 1 body do not produce `72/72 = 1.0`.
fn type_hierarchy_warning(text_nodes: &[&Node], frames: &BTreeMap<String, Rect>) -> Option<Diagnostic> {
    let mut laid_out: Vec<(&Node, i64, usize)> = text_nodes
        .iter()
        .copied()
        .filter(|node| node.style.font_size > 0 && frames.get(&node.id).is_some_and(|f| f.width > 0 && f.height > 0))
        .map(|node| (node, node.style.font_size, node.text.trim().chars().count().max(1)))
        .collect();
    if laid_out.len() < 3 {
        return None;
    }
    laid_out.sort_by_key(|(_, size, _)| *size);
    let (largest, max_size, _) = *laid_out.last()?;
    // Bucket sizes in whole points to find the character-weighted mode.
    let mut buckets: BTreeMap<i64, (usize, i64)> = BTreeMap::new();
    for &(_, size, chars) in &laid_out {
        let pt_key = size.saturating_add(EMU_PER_PT / 2) / EMU_PER_PT;
        let entry = buckets.entry(pt_key).or_insert((0, size));
        entry.0 += chars;
        entry.1 = entry.1.min(size);
    }
    let weighted_mode_size = buckets
        .values()
        .max_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)))
        .map(|&(_, size)| size)
        .unwrap_or(laid_out[0].1);
    let body_size = if buckets.len() >= 2 && weighted_mode_size == max_size {
        laid_out[laid_out.len() / 4].1
    } else {
        weighted_mode_size
    };
    if body_size <= 0 {
        return None;
    }
    let ratio = max_size as f64 / body_size as f64;
    if ratio < HIERARCHY_RATIO_MIN {
        let rounded = (ratio * 100.0).round() / 100.0;
        return Some(
            warning_with_severity(
                TYPE_HIERARCHY_FLAT,
                &largest.id,
                format!(
                    "typographic hierarchy is flat: largest text {} ({:.1} pt) is {:.2}x the body size ({:.1} pt); keep at least {:.2}x",
                    largest.id,
                    max_size as f64 / EMU_PER_PT as f64,
                    ratio,
                    body_size as f64 / EMU_PER_PT as f64,
                    HIERARCHY_RATIO_MIN
                ),
                QualitySeverity::Warning,
            )
            .with_param("ratio", rounded)
            .with_param("min", HIERARCHY_RATIO_MIN),
        );
    }
    None
}

/// TEXT_TINY: text smaller than the readable floor (Canvas UI < 11 px, print diagram < 6 pt, Slides < 12 pt).
fn tiny_text_warning(node: &Node, surface: PageSurface, diagram_like: bool) -> Option<Diagnostic> {
    if node.style.font_size <= 0 {
        return None;
    }
    let (min_emu, unit_label, unit_emu) = match surface {
        PageSurface::Slides => (MIN_SLIDE_TEXT_EMU, "pt", EMU_PER_PT),
        PageSurface::Canvas if diagram_like => (MIN_DIAGRAM_TEXT_EMU, "pt", EMU_PER_PT),
        PageSurface::Canvas => (MIN_CANVAS_TEXT_EMU, "px", EMU_PER_CSS_PX),
    };
    if node.style.font_size < min_emu {
        let actual = (node.style.font_size as f64 / unit_emu as f64 * 10.0).round() / 10.0;
        let min_shown = (min_emu as f64 / unit_emu as f64 * 10.0).round() / 10.0;
        return Some(
            warning_with_severity(
                TEXT_TINY,
                &node.id,
                format!("text {} is {actual} {unit_label}, below the {min_shown} {unit_label} readability minimum", node.id),
                QualitySeverity::Warning,
            )
            .with_param("size", node.style.font_size)
            .with_param("min", min_emu),
        );
    }
    None
}

/// Conservative minimum character width factor relative to `font_size`, chosen strictly below real font metrics
/// so well-sized laid-out boxes never trigger false positives.
fn conservative_char_width(c: char) -> f64 {
    if is_cjk(c) {
        0.78
    } else if c.is_whitespace() || matches!(c, 'i' | 'l' | 'I' | '1' | '.' | ',' | ':' | ';' | '|' | '!' | '\'' | '(' | ')' | '[' | ']' | '·' | '-') {
        0.24
    } else if c.is_ascii() {
        0.42
    } else {
        0.55
    }
}

/// Estimates the visual glyph-occupied rectangle inside `tf` (taking horizontal alignment,
/// vertical alignment, wrapping, and font size into account) so empty box slack does not trigger
/// false overlap, padding, or edge-flush warnings.
fn estimated_text_bounds(node: &Node, tf: Rect) -> (i64, i64, i64, i64) {
    let fs = node.style.font_size.max(0) as f64;
    if fs <= 0.0 || tf.width <= 0 || tf.height <= 0 {
        return (tf.x, tf.y, tf.width, tf.height);
    }
    let spacing = node.style.letter_spacing.unwrap_or(0).max(0) as f64;
    let line_width = |line: &str| -> f64 {
        let count = line.chars().count();
        let glyphs: f64 = line
            .chars()
            .map(|c| {
                if is_cjk(c) { 1.0 }
                else if c.is_whitespace() || "ilI.,:;|!'()[]·-".contains(c) { 0.30 }
                else if c.is_ascii_uppercase() || "mw".contains(c) { 0.70 }
                else { 0.54 }
            })
            .sum::<f64>()
            * fs;
        glyphs + spacing * count.saturating_sub(1) as f64
    };
    let explicit_lines: Vec<&str> = node.text.lines().collect();
    let max_line_w = explicit_lines
        .iter()
        .map(|l| line_width(l).round() as i64)
        .max()
        .unwrap_or(0)
        .min(tf.width);
    let slack_x = (tf.width - max_line_w).max(0);
    let vis_x = match node.style.align.as_str() {
        "center" => tf.x + slack_x / 2,
        "right" => tf.x + slack_x,
        _ => tf.x,
    };
    let wrapped_lines: usize = explicit_lines
        .iter()
        .map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                1
            } else {
                ((line_width(trimmed) / (tf.width as f64).max(1.0)).ceil() as usize).max(1)
            }
        })
        .sum::<usize>()
        .max(1);
    let lh_factor = node.style.line_height_milli.map_or(1.30, |m| (f64::from(m) / 1000.0).clamp(1.0, 2.5));
    let est_h = ((wrapped_lines as f64) * fs * lh_factor).round() as i64;
    let vis_h = est_h.max(fs.round() as i64).min(tf.height);
    let slack_y = (tf.height - vis_h).max(0);
    let vis_y = match node.style.vertical_align {
        Some(designllm_contracts::VerticalAlign::Middle) => tf.y + slack_y / 2,
        Some(designllm_contracts::VerticalAlign::Bottom) => tf.y + slack_y,
        _ => tf.y,
    };
    (vis_x, vis_y, max_line_w.max(1), vis_h)
}

/// TEXT_CLIPPED: text box extends outside the page bounds (`Error`), or (on Slides when `check_heuristic_clip`
/// is true) heuristically overflows its box (`Warning`; real `ShapedText` overflow on Canvas stays `Error`).
fn text_clipped_warning(node: &Node, page: &Page, frames: &BTreeMap<String, Rect>, check_heuristic_clip: bool) -> Option<Diagnostic> {
    let frame = frames.get(&node.id).copied().filter(|f| f.width > 0 && f.height > 0)?;
    let slack = EMU_PER_CSS_PX;
    if page.size.width > 0 && page.size.height > 0 {
        let out_of_page = frame.x < -slack
            || frame.y < -slack
            || i128::from(frame.x) + i128::from(frame.width) > i128::from(page.size.width) + i128::from(slack)
            || i128::from(frame.y) + i128::from(frame.height) > i128::from(page.size.height) + i128::from(slack);
        if out_of_page {
            return Some(warning_with_severity(
                TEXT_CLIPPED,
                &node.id,
                format!("text {} extends outside the page frame and will be clipped", node.id),
                QualitySeverity::Error,
            ));
        }
    }
    if !check_heuristic_clip || node.style.font_size <= 0 {
        return None;
    }
    let fs = node.style.font_size as f64;
    let spacing = node.style.letter_spacing.unwrap_or(0).max(0) as f64;
    let width = frame.width as f64;
    let height = frame.height as f64;
    let explicit_lines: Vec<&str> = node.text.lines().collect();
    if explicit_lines.is_empty() {
        return None;
    }
    let line_min_width = |line: &str| -> f64 {
        let count = line.chars().count();
        let glyphs: f64 = line.chars().map(conservative_char_width).sum::<f64>() * fs;
        glyphs + spacing * count.saturating_sub(1) as f64
    };
    // Single-line box (cannot vertically fit 2 lines): check horizontal clipping.
    if explicit_lines.len() == 1 && height < fs * 1.8 {
        let need_w = line_min_width(explicit_lines[0]);
        if need_w > width * 1.12 {
            return Some(
                warning_with_severity(
                    TEXT_CLIPPED,
                    &node.id,
                    format!("text {} overflows its single-line box horizontally", node.id),
                    QualitySeverity::Warning,
                )
                .with_param("axis", "width"),
            );
        }
    }
    // Multi-line vertical clipping estimate (apply the same 1.12 width slack to wrapping so 1.001x does not jump to 2 lines).
    let effective_width = (width * 1.12).max(1.0);
    let total_lines: usize = explicit_lines
        .iter()
        .map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                1
            } else {
                ((line_min_width(trimmed) / effective_width).ceil() as usize).max(1)
            }
        })
        .sum();
    let need_h = total_lines as f64 * fs;
    if need_h > height * 1.18 {
        return Some(
            warning_with_severity(
                TEXT_CLIPPED,
                &node.id,
                format!("text {} needs about {} lines and overflows its box vertically", node.id, total_lines),
                QualitySeverity::Warning,
            )
            .with_param("axis", "height"),
        );
    }
    None
}

fn rect_intersection(a: Rect, b: Rect) -> Option<(i64, i64)> {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = a.x.saturating_add(a.width).min(b.x.saturating_add(b.width));
    let y1 = a.y.saturating_add(a.height).min(b.y.saturating_add(b.height));
    let w = x1 - x0;
    let h = y1 - y0;
    (w > 0 && h > 0).then_some((w, h))
}

fn is_opaque_occluder_with_opacity(node: &Node, eff_op: f64) -> bool {
    if eff_op < 0.5 {
        return false;
    }
    let visible_with_op = |color: &str| {
        rgba(color).is_some_and(|(_, _, _, alpha)| (f64::from(alpha) / 255.0) * eff_op >= 0.5)
    };
    match node.kind {
        NodeKind::Image => node.asset.is_some(),
        NodeKind::Rectangle | NodeKind::Ellipse => {
            node.style.gradient.as_ref().is_some_and(|g| !g.stops.is_empty() && g.stops.iter().any(|s| visible_with_op(&s.color)))
                || visible_with_op(&node.style.fill)
        }
        // Only filled Paths occlude; stroke-only brackets/rings have no opaque fill.
        NodeKind::Path => visible_with_op(&node.style.fill),
        _ => false,
    }
}

fn text_ink(node: &Node, frame: Rect) -> Rect {
    let (x, y, width, height) = estimated_text_bounds(node, frame);
    Rect { x, y, width, height }
}

/// Compare aligned text spans. Opaque covers still occupy their entire frame.
fn text_overlap_warning(node: &Node, index: usize, flat: &[FlatNode<'_>], frames: &BTreeMap<String, Rect>) -> Option<Diagnostic> {
    let raw_tf = frames.get(&node.id).copied().filter(|f| f.width > 0 && f.height > 0)?;
    let tf = text_ink(node, raw_tf);
    let t_area = i128::from(tf.width) * i128::from(tf.height);
    if t_area <= 0 {
        return None;
    }
    for (offset, cover_item) in flat[index + 1..].iter().enumerate() {
        let cover_idx = index + 1 + offset;
        if is_ancestor(flat, index, cover_idx) || is_ancestor(flat, cover_idx, index) {
            continue;
        }
        let cover = cover_item.node;
        let Some(raw_cf) = frames.get(&cover.id).copied().filter(|f| f.width > 0 && f.height > 0) else { continue };
        let is_text = live_text_flat(cover_item);
        let is_cover = is_opaque_occluder_with_opacity(cover, cover_item.effective_opacity);
        if !is_text && !is_cover {
            continue;
        }
        let cf = if is_text && !is_cover { text_ink(cover, raw_cf) } else { raw_cf };
        let Some((iw, ih)) = rect_intersection(tf, cf) else { continue };
        if iw < OVERLAP_MIN_PX || ih < OVERLAP_MIN_PX {
            continue;
        }
        let inter_area = i128::from(iw) * i128::from(ih);
        let ref_area = if is_text { t_area.min(i128::from(cf.width) * i128::from(cf.height)) } else { t_area };
        let height_share_ok = !is_text || ih * 4 >= tf.height.min(cf.height);
        if height_share_ok && (inter_area as f64) >= (ref_area as f64) * OVERLAP_AREA_SHARE {
            let kind_note = if is_text { "overlaps text" } else { "is occluded by" };
            return Some(
                warning_with_severity(
                    NODE_OVERLAP_TEXT,
                    &node.id,
                    format!("text {} {kind_note} {}; separate their frames or fix z-order", node.id, cover.id),
                    QualitySeverity::Warning,
                )
                .with_param("other", cover.id.clone()),
            );
        }
    }
    None
}

/// The box inside a text's own glyphs that a line must enter to run through it: the text's conservative width and line count,
/// placed by its alignment, less `LINE_TEXT_INSET` of the font size on each side.
fn inner_text_box(node: &Node, frame: Rect) -> Option<(f64, f64, f64, f64)> {
    let fs = node.style.font_size as f64;
    if fs <= 0.0 {
        return None;
    }
    let (frame_w, frame_h) = (frame.width as f64, frame.height as f64);
    let line_width = |line: &str| line.trim().chars().map(conservative_char_width).sum::<f64>() * fs;
    let width = node.text.lines().map(line_width).fold(0.0, f64::max).min(frame_w);
    let lines: f64 = node.text.lines().map(|line| (line_width(line) / frame_w).ceil().max(1.0)).sum();
    let line_height = node.style.line_height_milli.map_or(1.2, |m| (f64::from(m) / 1000.0).clamp(1.0, 2.5));
    let height = (lines * fs * line_height).min(frame_h);
    let x = frame.x as f64
        + match node.style.align.as_str() {
            "center" => (frame_w - width) / 2.0,
            "right" => frame_w - width,
            _ => 0.0,
        };
    let y = frame.y as f64
        + match node.style.vertical_align {
            Some(designllm_contracts::VerticalAlign::Middle) => (frame_h - height) / 2.0,
            Some(designllm_contracts::VerticalAlign::Bottom) => frame_h - height,
            _ => 0.0,
        };
    let inset = fs * LINE_TEXT_INSET;
    let (x0, y0, x1, y1) = (x + inset, y + inset, x + width - inset, y + height - inset);
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
}

/// Length of the part of the segment `from`-`to` inside the box (Liang-Barsky clipping).
fn length_inside(from: (f64, f64), to: (f64, f64), (x0, y0, x1, y1): (f64, f64, f64, f64)) -> f64 {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let (mut start, mut end) = (0.0_f64, 1.0_f64);
    for (step, room) in [(-dx, from.0 - x0), (dx, x1 - from.0), (-dy, from.1 - y0), (dy, y1 - from.1)] {
        if step == 0.0 {
            if room < 0.0 {
                return 0.0;
            }
        } else if step < 0.0 {
            start = start.max(room / step);
        } else {
            end = end.min(room / step);
        }
    }
    (end - start).max(0.0) * dx.hypot(dy)
}

/// NODE_OVERLAP_TEXT for a visible line drawn through a label, above or below it. A line that an opaque node hides under
/// the text (a connector behind its block, a label with its own fill) does not count, nor one that only touches the text's edge.
fn line_through_text_warning(node: &Node, index: usize, flat: &[FlatNode<'_>], frames: &BTreeMap<String, Rect>) -> Option<Diagnostic> {
    let turned = |node: &Node| node.ext.rotation_millidegrees.is_some_and(|turn| turn != 0);
    if turned(node) {
        return None;
    }
    let frame = frames.get(&node.id).copied().filter(|f| f.width > 0 && f.height > 0)?;
    let inner = inner_text_box(node, frame)?;
    let least = LINE_THROUGH_MIN.max((inner.2 - inner.0).min(inner.3 - inner.1) * LINE_THROUGH_SHARE);
    let hides = |cover: &FlatNode<'_>| {
        is_opaque_occluder_with_opacity(cover.node, cover.effective_opacity)
            && frames.get(&cover.node.id).is_some_and(|c| {
                (c.x as f64) <= inner.0 && (c.y as f64) <= inner.1 && (c.x + c.width) as f64 >= inner.2 && (c.y + c.height) as f64 >= inner.3
            })
    };
    let own_fill = rgba(&node.style.fill).is_some_and(|(_, _, _, alpha)| f64::from(alpha) / 255.0 * flat[index].effective_opacity >= 0.5);
    for (line_index, item) in flat.iter().enumerate() {
        let line = item.node;
        let stroke = rgba(&line.style.stroke).map_or(0.0, |(_, _, _, alpha)| f64::from(alpha) / 255.0 * item.effective_opacity);
        if line.kind != NodeKind::Line || line.style.stroke_width <= 0 || stroke < 0.3 || turned(line) {
            continue;
        }
        let Some(lf) = frames.get(&line.id) else { continue };
        let (left, right) = (lf.x as f64, (lf.x + lf.width) as f64);
        let (top, bottom) = if line.ext.flip_h == line.ext.flip_v { (lf.y as f64, (lf.y + lf.height) as f64) } else { ((lf.y + lf.height) as f64, lf.y as f64) };
        if length_inside((left, top), (right, bottom), inner) < least {
            continue;
        }
        if line_index < index && (own_fill || flat[line_index + 1..index].iter().any(hides)) {
            continue;
        }
        return Some(
            warning_with_severity(
                NODE_OVERLAP_TEXT,
                &node.id,
                format!("line {} runs through text {}; route the line around the text or move the text off it", line.id, node.id),
                QualitySeverity::Warning,
            )
            .with_param("other", line.id.clone()),
        );
    }
    None
}

/// Precomputes once per page which nodes are visible non-page Rectangle containers for `PADDING_CRAMPED`,
/// keeping per-page complexity O(N^2) instead of O(N^3).
fn precompute_visible_containers(
    flat: &[FlatNode<'_>],
    page: &Page,
    frames: &BTreeMap<String, Rect>,
    surface: PageSurface,
    page_bg: (f64, f64, f64),
) -> Vec<bool> {
    flat.iter()
        .enumerate()
        .map(|(box_idx, item)| {
            let candidate = item.node;
            if candidate.kind != NodeKind::Rectangle {
                return false;
            }
            let Some(bf) = frames.get(&candidate.id).copied().filter(|f| f.width > 0 && f.height > 0) else {
                return false;
            };
            if covers_share(bf, page, 0.85) || bf.width <= 80 * EMU_PER_CSS_PX || bf.height <= 28 * EMU_PER_CSS_PX {
                return false;
            }
            let has_stroke = candidate.style.stroke_width > 0 && visible_color(&candidate.style.stroke, &candidate.style);
            if has_stroke || card_shadow(&candidate.style) || candidate.style.gradient.is_some() {
                return true;
            }
            if visible_color(&candidate.style.fill, &candidate.style) {
                if let Some((fr, fg, fb, _)) = rgba(&candidate.style.fill) {
                    let fill_rgb = (f64::from(fr), f64::from(fg), f64::from(fb));
                    return effective_backgrounds(box_idx, candidate, flat, frames, surface, page_bg, false)
                        .is_some_and(|bgs| bgs.iter().any(|&bg| rgb_distance(fill_rgb, bg) > 8.0));
                }
            }
            false
        })
        .collect()
}

/// PADDING_CRAMPED: text inside a visible filled or outlined container sits closer than 6 px (4 px for compact chips/cells)
/// to an inner edge. Accounts for horizontal and vertical alignment and also checks `Rectangle.text`.
fn padding_cramped_warning(
    node: &Node,
    index: usize,
    nodes: &[&Node],
    page: &Page,
    frames: &BTreeMap<String, Rect>,
    surface: PageSurface,
    visible_containers: &[bool],
) -> Option<Diagnostic> {
    let tf = frames.get(&node.id).copied().filter(|f| f.width > 0 && f.height > 0)?;
    if node.kind == NodeKind::Rectangle {
        // Slides shapes use DrawingML text-body insets.
        if surface == PageSurface::Slides {
            return None;
        }
        if covers_share(tf, page, 0.85) || tf.width <= 80 * EMU_PER_CSS_PX || tf.height <= 28 * EMU_PER_CSS_PX {
            return None;
        }
        if !visible_containers.get(index).copied().unwrap_or(false) {
            return None;
        }
        let (vx, vy, vw, vh) = estimated_text_bounds(node, tf);
        let vis_left = vx - tf.x;
        let vis_right = (tf.x + tf.width) - (vx + vw);
        let vis_top = vy - tf.y;
        let vis_bottom = (tf.y + tf.height) - (vy + vh);
        let compact = tf.height <= 48 * EMU_PER_CSS_PX || tf.width <= 160 * EMU_PER_CSS_PX;
        let min_req = if compact { PADDING_COMPACT_MIN_EMU } else { PADDING_MIN_EMU };
        let min_gap = vis_left.min(vis_right).min(vis_top).min(vis_bottom);
        if min_gap < min_req {
            let gap_px = (min_gap as f64 / EMU_PER_CSS_PX as f64 * 10.0).round() / 10.0;
            let min_px = min_req / EMU_PER_CSS_PX;
            return Some(
                warning_with_severity(
                    PADDING_CRAMPED,
                    &node.id,
                    format!("text inside {} sits only {gap_px} px from its edge; leave at least {min_px} px of padding", node.id),
                    QualitySeverity::Warning,
                )
                .with_param("gap_px", gap_px)
                .with_param("min_px", min_px)
                .with_param("container", node.id.clone()),
            );
        }
        return None;
    }
    if node.kind != NodeKind::Text {
        return None;
    }
    // Find the innermost visible Rectangle container drawn before this text that contains `tf`.
    let mut best: Option<(&Node, Rect, i128)> = None;
    for (box_idx, candidate) in nodes[..index].iter().copied().enumerate() {
        if !visible_containers.get(box_idx).copied().unwrap_or(false) {
            continue;
        }
        let Some(bf) = frames.get(&candidate.id).copied().filter(|f| f.width > 0 && f.height > 0) else { continue };
        // Must contain `tf` (edges included).
        if tf.x < bf.x || tf.y < bf.y || tf.x + tf.width > bf.x + bf.width || tf.y + tf.height > bf.y + bf.height {
            continue;
        }
        let area = i128::from(bf.width) * i128::from(bf.height);
        if best.is_none_or(|(_, _, prev_area)| area < prev_area) {
            best = Some((candidate, bf, area));
        }
    }
    let (container, bf, _) = best?;
    let (vx, vy, vw, vh) = estimated_text_bounds(node, tf);
    let vis_left = vx - bf.x;
    let vis_right = (bf.x + bf.width) - (vx + vw);
    let vis_top = vy - bf.y;
    let vis_bottom = (bf.y + bf.height) - (vy + vh);
    let compact = bf.height <= 48 * EMU_PER_CSS_PX || bf.width <= 160 * EMU_PER_CSS_PX;
    let min_req = if compact { PADDING_COMPACT_MIN_EMU } else { PADDING_MIN_EMU };
    let min_gap = vis_left.min(vis_right).min(vis_top).min(vis_bottom);
    if min_gap < min_req {
        let gap_px = (min_gap as f64 / EMU_PER_CSS_PX as f64 * 10.0).round() / 10.0;
        let min_px = min_req / EMU_PER_CSS_PX;
        return Some(
            warning_with_severity(
                PADDING_CRAMPED,
                &node.id,
                format!(
                    "text {} sits only {gap_px} px from the inner edge of {}; leave at least {min_px} px of padding",
                    node.id, container.id
                ),
                QualitySeverity::Warning,
            )
            .with_param("gap_px", gap_px)
            .with_param("min_px", min_px)
            .with_param("container", container.id.clone()),
        );
    }
    None
}

/// EDGE_FLUSH: text inside the page intrudes into the page edge safe margin.
/// Uses alignment-adjusted visual glyph bounds so full-width centred titles do not false-positive,
/// and relaxes mobile top/bottom chrome bars and slide page-number footers.
fn edge_flush_warning(node: &Node, page: &Page, frames: &BTreeMap<String, Rect>, surface: PageSurface, diagram_like: bool) -> Option<Diagnostic> {
    if diagram_like || page.size.width <= 0 || page.size.height <= 0 {
        return None;
    }
    let tf = frames.get(&node.id).copied().filter(|f| f.width > 0 && f.height > 0)?;
    // Out-of-page text is reported by TEXT_CLIPPED / OUT_OF_PAGE, not EDGE_FLUSH.
    if tf.x < 0 || tf.y < 0 || tf.x + tf.width > page.size.width || tf.y + tf.height > page.size.height {
        return None;
    }
    let (vx, vy, vw, vh) = estimated_text_bounds(node, tf);
    let left = vx;
    let top = vy;
    let right = page.size.width - (vx + vw);
    let bottom = page.size.height - (vy + vh);
    let mobile_chrome = surface == PageSurface::Canvas
        && page.size.width <= 480 * EMU_PER_CSS_PX
        && (vy <= 56 * EMU_PER_CSS_PX || vy + vh >= page.size.height - 64 * EMU_PER_CSS_PX);
    let slide_page_num = surface == PageSurface::Slides
        && node.text.trim().chars().count() <= 8
        && vy >= page.size.height - 48 * EMU_PER_PT;
    let safe_margin = if mobile_chrome {
        4 * EMU_PER_CSS_PX
    } else if slide_page_num {
        8 * EMU_PER_PT
    } else {
        match surface {
            PageSurface::Slides => EDGE_SAFE_SLIDE_EMU,
            PageSurface::Canvas => {
                if page.size.width < 360 * EMU_PER_CSS_PX || page.size.height < 200 * EMU_PER_CSS_PX {
                    EDGE_SAFE_COMPACT_EMU
                } else {
                    EDGE_SAFE_CANVAS_EMU
                }
            }
        }
    };
    let min_edge = left.min(right).min(top).min(bottom);
    if min_edge < safe_margin {
        let edge_px = (min_edge as f64 / EMU_PER_CSS_PX as f64 * 10.0).round() / 10.0;
        let min_px = (safe_margin as f64 / EMU_PER_CSS_PX as f64).round() as i64;
        return Some(
            warning_with_severity(
                EDGE_FLUSH,
                &node.id,
                format!("text {} is only {edge_px} px from the page edge; keep at least {min_px} px outer margin", node.id),
                QualitySeverity::Warning,
            )
            .with_param("margin_px", edge_px)
            .with_param("min_px", min_px),
        );
    }
    None
}

/// Exact union area (in EMU^2) of axis-aligned rectangles clipped to `(0..width, 0..height)`.
fn union_area_clipped(rects: &[Rect], page_w: i64, page_h: i64) -> f64 {
    let clipped: Vec<(i64, i64, i64, i64)> = rects
        .iter()
        .filter_map(|r| {
            let x0 = r.x.clamp(0, page_w);
            let y0 = r.y.clamp(0, page_h);
            let x1 = r.x.saturating_add(r.width).clamp(0, page_w);
            let y1 = r.y.saturating_add(r.height).clamp(0, page_h);
            (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
        })
        .collect();
    if clipped.is_empty() {
        return 0.0;
    }
    let mut xs: Vec<i64> = clipped.iter().flat_map(|&(x0, _, x1, _)| [x0, x1]).collect();
    xs.sort_unstable();
    xs.dedup();
    let mut area = 0.0f64;
    let mut ys: Vec<(i64, i64)> = Vec::new();
    for pair in xs.windows(2) {
        let (sx0, sx1) = (pair[0], pair[1]);
        if sx1 <= sx0 {
            continue;
        }
        ys.clear();
        for &(x0, y0, x1, y1) in &clipped {
            if x0 <= sx0 && x1 >= sx1 {
                ys.push((y0, y1));
            }
        }
        if ys.is_empty() {
            continue;
        }
        ys.sort_unstable();
        let mut covered_y = 0i64;
        let (mut cur_start, mut cur_end) = ys[0];
        for &(y0, y1) in &ys[1..] {
            if y0 <= cur_end {
                cur_end = cur_end.max(y1);
            } else {
                covered_y += cur_end - cur_start;
                cur_start = y0;
                cur_end = y1;
            }
        }
        covered_y += cur_end - cur_start;
        area += (sx1 - sx0) as f64 * covered_y as f64;
    }
    area
}

fn content_rects_for_page(nodes: &[&Node], page: &Page, frames: &BTreeMap<String, Rect>) -> Vec<Rect> {
    nodes
        .iter()
        .copied()
        .filter_map(|node| {
            let frame = frames.get(&node.id).copied().filter(|f| f.width > 0 && f.height > 0)?;
            if node.style.opacity_milli == Some(0) {
                return None;
            }
            match node.kind {
                NodeKind::Text if !node.text.trim().is_empty() => Some(frame),
                NodeKind::Image | NodeKind::Video => (!covers_share(frame, page, 0.85)).then_some(frame),
                NodeKind::Rectangle | NodeKind::Ellipse | NodeKind::Path => {
                    if !node.children.is_empty() {
                        return None;
                    }
                    // Exclude structural background / split panels (>= 30% of page area with no own text).
                    if node.text.trim().is_empty() && covers_share(frame, page, BACKGROUND_PANEL_SHARE) {
                        return None;
                    }
                    let painted = !node.text.trim().is_empty()
                        || node.style.gradient.is_some()
                        || visible_color(&node.style.fill, &node.style)
                        || (node.style.stroke_width > 0 && visible_color(&node.style.stroke, &node.style));
                    painted.then_some(frame)
                }
                _ => None,
            }
        })
        .collect()
}

/// Share of the page left as open whitespace (`0.0..=1.0`), computed from the exact 2D union of foreground leaf content.
pub fn whitespace_ratio(page: &Page, frames: &BTreeMap<String, Rect>) -> f64 {
    if page.size.width <= 0 || page.size.height <= 0 {
        return 1.0;
    }
    let nodes = flatten(&page.nodes);
    let rects = content_rects_for_page(&nodes, page, frames);
    let page_area = page.size.width as f64 * page.size.height as f64;
    let occupied = union_area_clipped(&rects, page.size.width, page.size.height);
    (1.0 - occupied / page_area).clamp(0.0, 1.0)
}

/// WHITESPACE_CROWDED: non-whitespace leaf content occupies too much of the page area.
fn whitespace_crowded_warning(nodes: &[&Node], page: &Page, frames: &BTreeMap<String, Rect>, surface: PageSurface) -> Option<Diagnostic> {
    if page.size.width <= 0 || page.size.height <= 0 {
        return None;
    }
    let rects = content_rects_for_page(nodes, page, frames);
    if rects.len() < 2 {
        return None;
    }
    let page_area = page.size.width as f64 * page.size.height as f64;
    let occupied_ratio = (union_area_clipped(&rects, page.size.width, page.size.height) / page_area).clamp(0.0, 1.0);
    let max_occupied = match surface {
        PageSurface::Slides => SLIDE_OCCUPANCY_MAX,
        PageSurface::Canvas => CANVAS_OCCUPANCY_MAX,
    };
    if occupied_ratio > max_occupied {
        let whitespace_pct = ((1.0 - occupied_ratio) * 100.0).round();
        let min_ws_pct = ((1.0 - max_occupied) * 100.0).round();
        let anchor = nodes.iter().copied().find(|n| live_text(n)).or_else(|| nodes.first().copied())?;
        return Some(
            warning_with_severity(
                WHITESPACE_CROWDED,
                &anchor.id,
                format!(
                    "page {} leaves only {whitespace_pct:.0}% open whitespace; leave at least {min_ws_pct:.0}% breathing room",
                    page.id
                ),
                QualitySeverity::Warning,
            )
            .with_param("whitespace_pct", whitespace_pct)
            .with_param("min_whitespace_pct", min_ws_pct),
        );
    }
    None
}

/// ACCENT_BAR: a thin coloured rectangle (or a thick line) lying along one edge (top, bottom, left or right) of a larger filled or outlined
/// rectangle, inside it or touching it from outside, and covering at least half of that edge: the coloured stripe of a
/// blog callout. Each bar is reported once, against the first box it marks.
fn accent_bars<'a>(nodes: &[&'a Node], frames: &BTreeMap<String, Rect>) -> Vec<(&'a Node, &'a Node, &'static str)> {
    let frame = |node: &Node| frames.get(&node.id).copied().filter(|frame| frame.width >= 0 && frame.height >= 0);
    let mut out = Vec::new();
    for (bar_index, bar) in nodes.iter().copied().enumerate() {
        let Some(f) = frame(bar) else { continue };
        // `b` is what the bar paints: a rectangle's frame, or a line's stroke band centred on the line.
        let (thickness, length, horizontal, b) = match bar.kind {
            NodeKind::Rectangle if bar.children.is_empty() && bar.style.gradient.is_none() && accent_colour(&bar.style.fill, &bar.style) => {
                (f.width.min(f.height), f.width.max(f.height), f.width >= f.height, f)
            }
            NodeKind::Line if bar.style.stroke_width >= ACCENT_LINE_MIN && accent_colour(&bar.style.stroke, &bar.style) && (f.width == 0 || f.height == 0) => {
                let sw = bar.style.stroke_width;
                let horizontal = f.height == 0;
                let band = if horizontal {
                    Rect { x: f.x, y: f.y - sw / 2, width: f.width, height: sw }
                } else {
                    Rect { x: f.x - sw / 2, y: f.y, width: sw, height: f.height }
                };
                (sw, f.width.max(f.height), horizontal, band)
            }
            _ => continue,
        };
        if thickness <= 0 || thickness > ACCENT_BAR_MAX || length < thickness * ACCENT_BAR_RATIO {
            continue;
        }
        // A bar that any opaque rectangle drawn after it covers completely is not seen. Opaque: a solid fill, or a gradient whose
        // every stop is, at full opacity. A rounded cover shows its corners, so the bar must stay clear of them.
        let opaque = |colour: &str| rgba(colour).is_some_and(|(_, _, _, alpha)| alpha == 255);
        // What must be covered: the bar with its own visible outline (a rectangle's stroke straddles its edge).
        let outline = if bar.kind == NodeKind::Rectangle && bar.style.stroke_width > 0 && visible_color(&bar.style.stroke, &bar.style) { bar.style.stroke_width / 2 } else { 0 };
        let seen = Rect { x: b.x - outline, y: b.y - outline, width: b.width + 2 * outline, height: b.height + 2 * outline };
        let hidden = nodes.iter().copied().enumerate().skip(bar_index + 1).any(|(_, cover)| {
            let paint = match &cover.style.gradient {
                Some(gradient) => !gradient.stops.is_empty() && gradient.stops.iter().all(|stop| opaque(&stop.color)),
                None => opaque(&cover.style.fill),
            };
            let r = cover.style.corner_radius.unwrap_or(0).max(0);
            // An opaque solid outline paints half its width outside the cover too (a dashed one leaves gaps).
            let solid = cover.style.stroke_dash.as_ref().is_none_or(|dash| *dash == designllm_contracts::StrokeDash::Solid);
            let o = if cover.style.stroke_width > 0 && solid && opaque(&cover.style.stroke) { cover.style.stroke_width / 2 } else { 0 };
            cover.kind == NodeKind::Rectangle
                && paint
                && cover.style.opacity_milli.unwrap_or(1000) >= 1000
                && frame(cover).is_some_and(|c| {
                    // Inside the painted rounded rectangle: it is convex, so the bar is inside when its four corners are. A point is
                    // inside when it lies within r + o of the rectangle shrunk by r (the radius is capped at half the shorter side;
                    // o is the outline outside the edge).
                    let r = r.min(c.width / 2).min(c.height / 2);
                    let (x0, y0, x1, y1) = (c.x + r, c.y + r, c.x + c.width - r, c.y + c.height - r);
                    let painted = |x: i64, y: i64| {
                        let (dx, dy) = (x - x.clamp(x0, x1), y - y.clamp(y0, y1));
                        i128::from(dx) * i128::from(dx) + i128::from(dy) * i128::from(dy) <= i128::from(r + o) * i128::from(r + o)
                    };
                    let (sx1, sy1) = (seen.x + seen.width, seen.y + seen.height);
                    if r == 0 {
                        // Square corners: the outline's outer edge is the rectangle grown by o (mitred corners).
                        return seen.x >= c.x - o && seen.y >= c.y - o && sx1 <= c.x + c.width + o && sy1 <= c.y + c.height + o;
                    }
                    painted(seen.x, seen.y) && painted(sx1, seen.y) && painted(seen.x, sy1) && painted(sx1, sy1)
                })
        });
        if hidden {
            continue;
        }
        let marked = nodes.iter().copied().enumerate().filter(|(index, card)| *index != bar_index && card.kind == NodeKind::Rectangle).find_map(|(_, card)| {
            let c = frame(card)?;
            let boxed = visible_color(&card.style.fill, &card.style) || (card.style.stroke_width > 0 && visible_color(&card.style.stroke, &card.style));
            if !boxed {
                return None;
            }
            // The painted band reaches the edge: it lies on it, just inside it or just outside it, or straddles it.
            let touches = |start: i64, size: i64, edge: i64| start - ACCENT_BAR_SLACK <= edge && edge <= start + size + ACCENT_BAR_SLACK;
            if horizontal {
                // Along the top or the bottom edge.
                let spans = b.x >= c.x - ACCENT_BAR_SLACK && b.x + b.width <= c.x + c.width + ACCENT_BAR_SLACK && b.width * 2 >= c.width;
                let edge = if touches(b.y, b.height, c.y) {
                    Some("top")
                } else if touches(b.y, b.height, c.y + c.height) {
                    Some("bottom")
                } else {
                    None
                };
                // Exempt progress-bar tracks (short container height <= 24 px), bottom tab indicators /
                // table header underlines (compact strip height <= 64 px, or wide strip <= 80 px),
                // and partial bottom progress bars (< 90% of card width).
                let is_progress_or_tab = c.height <= 24 * EMU_PER_CSS_PX
                    || (edge == Some("bottom")
                        && (c.height <= 64 * EMU_PER_CSS_PX
                            || (c.height <= 80 * EMU_PER_CSS_PX && c.width >= c.height * 4)
                            || b.width * 10 < c.width * 9));
                edge.filter(|_| spans && c.height > thickness * 3 && !is_progress_or_tab).map(|edge| (card, edge))
            } else {
                // Along the left or the right edge.
                let spans = b.y >= c.y - ACCENT_BAR_SLACK && b.y + b.height <= c.y + c.height + ACCENT_BAR_SLACK && b.height * 2 >= c.height;
                let edge = if touches(b.x, b.width, c.x) {
                    Some("left")
                } else if touches(b.x, b.width, c.x + c.width) {
                    Some("right")
                } else {
                    None
                };
                edge.filter(|_| spans && c.width > thickness * 3).map(|edge| (card, edge))
            }
        });
        if let Some((card, edge)) = marked {
            out.push((bar, card, edge));
        }
    }
    out
}

/// A colour that marks rather than divides: visible and clearly chromatic (a grey hairline between sections is not a bar).
fn accent_colour(color: &str, style: &Style) -> bool {
    visible_color(color, style) && hue_and_chroma(color).is_some_and(|(_, chroma)| chroma >= ACCENT_CHROMA_MIN)
}

/// SLIDE_PLAIN_CLOSING: the last page has text, and all of it is a closing line.
fn closing_warning(pages: &[Page]) -> Option<Diagnostic> {
    let last = pages.last()?;
    let texts: Vec<&Node> = flatten(&last.nodes).into_iter().filter(|node| live_text(node)).collect();
    let first = texts.first()?;
    if texts.iter().all(|node| closing_line(&node.text)) {
        Some(warning(SLIDE_PLAIN_CLOSING, &first.id, "the last page holds only a closing line".to_owned()))
    } else {
        None
    }
}

/// Whether a text is a closing line. Case, spacing and trailing punctuation do not count.
fn closing_line(text: &str) -> bool {
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    matches!(words.trim_end_matches(['.', '!', '?', '~']), "thank you" | "감사합니다" | "q&a" | "질문")
}

/// A body paragraph: at least `BODY_LINES` non-empty lines, or at least `BODY_CHARS` characters.
fn is_body(text: &str) -> bool {
    text.lines().filter(|line| !line.trim().is_empty()).count() >= BODY_LINES || text.chars().count() >= BODY_CHARS
}

/// Whether a text node starts with an emoji, or is made of emoji only: an emoji used in place of an icon.
/// Functional monochrome typographic symbols (`✓`, `✗`, `→`, `▸`, `★`) used in tables and lists are excluded.
fn emoji_as_icon(text: &str) -> bool {
    let mut chars = text.trim_start().chars();
    let Some(first) = chars.next() else { return false };
    let second = chars.next();
    let third = chars.next();
    let regional = |c: char| ('\u{1F1E6}'..='\u{1F1FF}').contains(&c);
    let flag = regional(first) && second.is_some_and(regional);
    let keycap = (first.is_ascii_digit() || matches!(first, '#' | '*'))
        && (second == Some('\u{20E3}') || (second == Some('\u{FE0F}') && third == Some('\u{20E3}')));
    let emoji_variant = second == Some('\u{FE0F}') && matches!(u32::from(first),
        0x00A9 | 0x00AE | 0x203C | 0x2049 | 0x2122 | 0x2139 | 0x2194..=0x2199 | 0x21A9..=0x21AA | 0x2328 | 0x23CF | 0x23F8..=0x23FA
        | 0x24C2 | 0x25AA..=0x25AB | 0x25B6 | 0x25C0 | 0x25FB..=0x25FC | 0x2600..=0x2604 | 0x260E | 0x2611 | 0x2618 | 0x261D
        | 0x2620 | 0x2622..=0x2623 | 0x2626 | 0x262A | 0x262E..=0x262F | 0x2638..=0x263A | 0x2640 | 0x2642 | 0x265F..=0x2660
        | 0x2663 | 0x2665..=0x2666 | 0x2668 | 0x267B | 0x267E | 0x2692..=0x2697 | 0x2699 | 0x269B..=0x269C | 0x26A0 | 0x26A7
        | 0x26B0..=0x26B1 | 0x26C8 | 0x26CF | 0x26D1 | 0x26D3 | 0x26E9 | 0x26F0..=0x26F1 | 0x26F4 | 0x26F7..=0x26F9
        | 0x2702 | 0x2708..=0x2709 | 0x270C..=0x270D | 0x270F | 0x2712 | 0x2714 | 0x2716 | 0x271D | 0x2721 | 0x2733..=0x2734
        | 0x2744 | 0x2747 | 0x2763..=0x2764 | 0x27A1 | 0x2934..=0x2935 | 0x2B05..=0x2B07 | 0x1F5A5 | 0x1F6E0 | 0x1F5D3);
    flag || keycap || emoji_variant || (is_emoji(first) && second != Some('\u{FE0E}'))
}

/// Pictographs that show as emoji by default, in the common Unicode ranges.
fn is_emoji(c: char) -> bool {
    !matches!(u32::from(c), 0x1F3FB..=0x1F3FF | 0x1F9B0..=0x1F9B3) && matches!(
        u32::from(c),
        0x231A..=0x231B | 0x23E9..=0x23EC | 0x23F0 | 0x23F3 | 0x25FD..=0x25FE | 0x2614..=0x2615 | 0x2648..=0x2653 | 0x267F | 0x2693
            | 0x26A1 | 0x26AA..=0x26AB | 0x26BD..=0x26BE | 0x26C4..=0x26C5 | 0x26CE | 0x26D4 | 0x26EA | 0x26F2..=0x26F3 | 0x26F5 | 0x26FA
            | 0x26FD | 0x2705 | 0x270A..=0x270B | 0x2728 | 0x274C | 0x274E | 0x2753..=0x2755 | 0x2757 | 0x2795..=0x2797 | 0x27B0 | 0x27BF
            | 0x2B1B..=0x2B1C | 0x2B50 | 0x2B55 | 0x1F004 | 0x1F0CF | 0x1F18E | 0x1F191..=0x1F19A | 0x1F201 | 0x1F21A | 0x1F22F
            | 0x1F232..=0x1F236 | 0x1F238..=0x1F23A | 0x1F250..=0x1F251 | 0x1F300..=0x1F320 | 0x1F32D..=0x1F335 | 0x1F337..=0x1F37C
            | 0x1F37E..=0x1F393 | 0x1F3A0..=0x1F3CA | 0x1F3CF..=0x1F3D3 | 0x1F3E0..=0x1F3F0 | 0x1F3F4 | 0x1F3F8..=0x1F43E
            | 0x1F440 | 0x1F442..=0x1F4FC | 0x1F4FF..=0x1F53D | 0x1F54B..=0x1F54E | 0x1F550..=0x1F567 | 0x1F57A
            | 0x1F595..=0x1F596 | 0x1F5A4 | 0x1F5FB..=0x1F64F | 0x1F680..=0x1F6C5 | 0x1F6CC | 0x1F6D0..=0x1F6D2
            | 0x1F6D5..=0x1F6D7 | 0x1F6DC..=0x1F6DF | 0x1F6EB..=0x1F6EC | 0x1F6F4..=0x1F6FC | 0x1F7E0..=0x1F7EB | 0x1F7F0
            | 0x1F90C..=0x1F93A | 0x1F93C..=0x1F945 | 0x1F947..=0x1F9FF | 0x1FA70..=0x1FA7C | 0x1FA80..=0x1FA89
            | 0x1FA8F..=0x1FAC6 | 0x1FACE..=0x1FADC | 0x1FADF..=0x1FAE9 | 0x1FAF0..=0x1FAF8
    )
}

/// The words of `text` in lower case. Anything that is not a letter or a digit ends a word.
fn words(text: &str) -> Vec<String> {
    text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).map(str::to_owned).collect()
}

/// How often `phrase` occurs in `words` as whole words. The phrase's own hyphens and spaces are word breaks too.
fn count_phrase(words: &[String], phrase: &str) -> usize {
    let wanted: Vec<&str> = phrase.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).collect();
    if wanted.is_empty() {
        return 0;
    }
    words.windows(wanted.len()).filter(|window| window.iter().zip(&wanted).all(|(word, want)| word.as_str() == *want)).count()
}

fn filler_count(text: &str) -> usize {
    let words = words(text);
    let english: usize = FILLER_WORDS.iter().map(|phrase| count_phrase(&words, phrase)).sum();
    let korean: usize = FILLER_PHRASES.iter().map(|phrase| text.matches(*phrase).count()).sum();
    english + korean
}

fn placeholder_warning(id: &str, text: &str) -> Option<Diagnostic> {
    if placeholder(text) {
        return Some(warning(TEXT_PLACEHOLDER, id, format!("{id} contains placeholder copy")));
    }
    text.split(|c: char| !c.is_alphanumeric()).any(|word| word.eq_ignore_ascii_case("acme")).then(|| {
        let explicit = ["[acme]", "<acme>", "{{acme}}"].iter().any(|field| text.to_ascii_lowercase().contains(field));
        let severity = if explicit { QualitySeverity::Error } else { QualitySeverity::Advisory };
        warning_with_severity(TEXT_PLACEHOLDER, id, format!("Check whether ACME in {id} is a template name"), severity)
    })
}

fn placeholder(text: &str) -> bool {
    // Exact fields from slides_example_operations and their Korean equivalents.
    const FIELDS: &[&str] = &[
        "<presenter>", "<team>", "<date>", "<venue>", "<the user's churn report>", "<contact>",
        "<발표자>", "<팀>", "<날짜>", "<장소>", "<출처>", "<연락처>",
    ];
    if FIELDS.iter().any(|field| text.contains(field)) {
        return true;
    }
    let words = words(text);
    let particles = ["", "은", "는", "이", "가", "을", "를", "의", "과", "와", "도", "만", "에게", "께", "께서", "에서", "으로", "로", "입니다", "이다"];
    PLACEHOLDER_WORDS.iter().any(|phrase| count_phrase(&words, phrase) > 0)
        || words.iter().any(|word| PLACEHOLDER_PHRASES.iter().any(|phrase| {
            word.strip_prefix(*phrase).is_some_and(|suffix| {
                let suffix = suffix.strip_prefix("님").or_else(|| suffix.strip_prefix("씨")).unwrap_or(suffix);
                particles.contains(&suffix) || ["에게", "께", "께서", "에서", "으로", "로"].iter().any(|base| {
                    suffix.strip_prefix(*base).is_some_and(|rest| matches!(rest, "는" | "도" | "만"))
                })
            })
        }))
        || text.lines().any(prompt_line)
}

/// Whether a line is nothing but one of `PLACEHOLDER_PROMPTS`.
fn prompt_line(line: &str) -> bool {
    let line = compose_hangul(line).to_lowercase();
    let words = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let bare = words.trim_matches(|c: char| !c.is_alphanumeric());
    PLACEHOLDER_PROMPTS.contains(&bare)
}

/// Hue in degrees (0..360) and chroma (0..=1) of a colour. A grey has chroma 0.
fn hue_and_chroma(color: &str) -> Option<(f64, f64)> {
    let (r, g, b, _) = rgba(color)?;
    let (r, g, b) = (f64::from(r), f64::from(g), f64::from(b));
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let delta = max - min;
    if delta == 0.0 {
        return Some((0.0, 0.0));
    }
    let hue = if max == r {
        60.0 * ((g - b) / delta).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    Some((hue, delta / 255.0))
}

fn cream_fill(style: &Style) -> bool {
    let Some((r, g, b, alpha)) = rgba(&style.fill) else { return false };
    if u32::from(alpha) * style.opacity_milli.unwrap_or(1000).min(1000) < 255 * 950 { return false; }
    let Some((hue, _)) = hue_and_chroma(&style.fill) else { return false };
    let max = f64::from(r.max(g).max(b)) / 255.0;
    let min = f64::from(r.min(g).min(b)) / 255.0;
    let lightness = (max + min) / 2.0;
    let saturation = if lightness == 1.0 { 0.0 } else { (max - min) / (1.0 - (2.0 * lightness - 1.0).abs()) };
    (30.0..=60.0).contains(&hue) && (0.15..=0.6).contains(&saturation) && lightness >= 0.88
}

// shortcut: image pixels and fitted bounds are unavailable; treat a full-opacity image frame as potentially covering its background.
fn covers_background(background: &Node, other: &Node, page: &Page, frames: &BTreeMap<String, Rect>) -> bool {
    let painted = other.style.opacity_milli.unwrap_or(1000) >= 1000 && other.style.corner_radius.is_none_or(|r| r <= 0)
        && match other.kind {
            NodeKind::Image => other.asset.is_some(),
            NodeKind::Rectangle => other.style.gradient.as_ref().map_or_else(
                || rgba(&other.style.fill).is_some_and(|(_, _, _, alpha)| alpha == 255),
                |gradient| !gradient.stops.is_empty() && gradient.stops.iter().all(|s| rgba(&s.color).is_some_and(|(_, _, _, a)| a == 255)),
            ),
            _ => false,
        };
    if !painted { return false; }
    let (Some(a), Some(b)) = (frames.get(&background.id), frames.get(&other.id)) else { return false };
    if a.width <= 0 || a.height <= 0 || b.width <= 0 || b.height <= 0 || page.size.width <= 0 || page.size.height <= 0 { return false; }
    let interval = |start: i64, length: i64, limit: i64| (i128::from(start).max(0), (i128::from(start) + i128::from(length)).min(i128::from(limit)));
    let (ax1, ax2) = interval(a.x, a.width, page.size.width);
    let (ay1, ay2) = interval(a.y, a.height, page.size.height);
    let (bx1, bx2) = interval(b.x, b.width, page.size.width);
    let (by1, by2) = interval(b.y, b.height, page.size.height);
    let area = (ax2 - ax1).max(0) as f64 * (ay2 - ay1).max(0) as f64;
    let overlap = (ax2.min(bx2) - ax1.max(bx1)).max(0) as f64 * (ay2.min(by2) - ay1.max(by1)).max(0) as f64;
    area > 0.0 && overlap >= area * 0.5
}

// shortcut: glyph widths are unavailable; use generous character estimates until shaped text metrics are provided.
fn title_fits_one_line(title: &Node, frames: &BTreeMap<String, Rect>) -> bool {
    if !title.text.contains('\n') && !title.text.contains('\r') { return false; }
    let Some(frame) = frames.get(&title.id).filter(|frame| frame.width > 0) else { return false };
    let units: f64 = title.text.chars().map(|c| if c == '\t' { 5.0 } else if c.is_ascii() { 1.25 } else { 1.5 }).sum();
    let spacing = title.style.letter_spacing.unwrap_or(0).max(0) as f64 * title.text.chars().count().saturating_sub(1) as f64;
    units * title.style.font_size as f64 + spacing <= frame.width as f64
}

// At most four words/24 characters, <= 60% of the title size, with overlapping frames and a gap <= one title font size.
// Require a repeated title phrase or an uppercase/spaced generic category directly above the title.
fn extra_label(node: &Node, title: &Node, frames: &BTreeMap<String, Rect>) -> bool {
    if std::ptr::eq(node, title) || node.style.font_size <= 0
        || i128::from(node.style.font_size) * 5 > i128::from(title.style.font_size) * 3
        || node.text.chars().count() > 24 || node.text.split_whitespace().count() > 4
        || node.text.chars().any(|c| c.is_numeric()) { return false; }
    let (Some(a), Some(b)) = (frames.get(&node.id), frames.get(&title.id)) else { return false };
    if a.width <= 0 || a.height <= 0 || b.width <= 0 || b.height <= 0 { return false; }
    let (ax, ay, aw, ah) = (i128::from(a.x), i128::from(a.y), i128::from(a.width), i128::from(a.height));
    let (bx, by, bw, bh) = (i128::from(b.x), i128::from(b.y), i128::from(b.width), i128::from(b.height));
    let gap = i128::from(title.style.font_size);
    let above = ax < bx + bw && bx < ax + aw && ay + ah <= by && by - (ay + ah) <= gap;
    let beside = ay < by + bh && by < ay + ah && ((ax + aw <= bx && bx - (ax + aw) <= gap) || (bx + bw <= ax && ax - (bx + bw) <= gap));
    if !(above || beside) { return false; }
    let label_words = words(&node.text);
    let title_words = words(&title.text);
    let repeated = label_words.len() >= 2 && title_words.windows(label_words.len()).any(|window| window == label_words.as_slice());
    let category = matches!(node.text.trim().to_ascii_lowercase().as_str(), "overview" | "introduction" | "section" | "chapter" | "category" | "summary")
        && (node.text.chars().any(|c| c.is_ascii_uppercase()) && !node.text.chars().any(|c| c.is_ascii_lowercase())
            || node.style.letter_spacing.is_some_and(|spacing| spacing > 0));
    repeated || (above && category)
}

/// Whether every stop of a gradient is a saturated purple or indigo.
fn purple_gradient(gradient: &Gradient, style: &Style) -> bool {
    let opacity = style.opacity_milli.unwrap_or(1000).min(1000);
    let mut visible = false;
    let purple = !gradient.stops.is_empty() && gradient.stops.iter().all(|stop| {
        let Some((_, _, _, alpha)) = rgba(&stop.color) else { return false };
        visible |= (u32::from(alpha) * opacity + 500) / 1000 > 0;
        hue_and_chroma(&stop.color).is_some_and(|(hue, chroma)| chroma >= MIN_CHROMA && (PURPLE_HUE_MIN..=PURPLE_HUE_MAX).contains(&hue))
    });
    purple && visible
}

/// Whether a frame covers at least `LARGE_SHARE` of its page.
fn covers_page(frame: Rect, page: &Page) -> bool {
    covers_share(frame, page, LARGE_SHARE)
}

fn covers_share(frame: Rect, page: &Page, share: f64) -> bool {
    if frame.width <= 0 || frame.height <= 0 || page.size.width <= 0 || page.size.height <= 0 { return false; }
    let visible = |start: i64, length: i64, page_length: i64| {
        (i128::from(start) + i128::from(length)).min(i128::from(page_length)).saturating_sub(i128::from(start).max(0)).max(0) as f64
    };
    let page_area = page.size.width as f64 * page.size.height as f64;
    visible(frame.x, frame.width, page.size.width) * visible(frame.y, frame.height, page.size.height) >= share * page_area
}

/// Opacity a shadow paints with: its colour's alpha times the opacity of the node.
fn shadow_opacity(shadow: &Shadow, style: &Style) -> Option<f64> {
    let (_, _, _, alpha) = rgba(&shadow.color)?;
    let node = style.opacity_milli.map_or(1.0, |milli| f64::from(milli.min(1000)) / 1000.0);
    Some(f64::from(alpha) / 255.0 * node)
}

fn heavy_shadow(style: &Style) -> bool {
    style.shadows.iter().any(|shadow| shadow.blur >= HEAVY_BLUR && shadow_opacity(shadow, style).is_some_and(|opacity| opacity >= HEAVY_OPACITY))
}

/// SHADOW_HARD_OFFSET: no blur, cast at least `HARD_OFFSET_MIN` away, at least `HARD_OPACITY` opaque.
fn hard_offset_shadow(shadow: &Shadow, style: &Style) -> bool {
    let offset = i128::from(shadow.x) * i128::from(shadow.x) + i128::from(shadow.y) * i128::from(shadow.y);
    shadow.blur == 0
        && offset >= i128::from(HARD_OFFSET_MIN) * i128::from(HARD_OFFSET_MIN)
        && shadow_opacity(shadow, style).is_some_and(|opacity| opacity >= HARD_OPACITY)
}

/// SHADOW_GLOW: no offset, a blur of at least `GLOW_BLUR_MIN`, a clearly chromatic colour at least `GLOW_OPACITY` opaque.
fn glow_shadow(shadow: &Shadow, style: &Style) -> bool {
    shadow.x == 0
        && shadow.y == 0
        && shadow.blur >= GLOW_BLUR_MIN
        && hue_and_chroma(&shadow.color).is_some_and(|(_, chroma)| chroma >= ACCENT_CHROMA_MIN)
        && shadow_opacity(shadow, style).is_some_and(|opacity| opacity >= GLOW_OPACITY)
}

/// A visible shadow of a card (at least `CARD_SHADOW_OPACITY` opaque).
fn card_shadow(style: &Style) -> bool {
    style.shadows.iter().any(|shadow| shadow_opacity(shadow, style).is_some_and(|opacity| opacity >= CARD_SHADOW_OPACITY))
}

/// CARD_GHOST: a visible solid outline of at most `GHOST_STROKE_MAX` under a visible shadow blurred at least `GHOST_BLUR`.
fn ghost_card(style: &Style) -> bool {
    let solid = style.stroke_dash.as_ref().is_none_or(|dash| *dash == designllm_contracts::StrokeDash::Solid);
    let outlined = style.stroke_width > 0 && style.stroke_width <= GHOST_STROKE_MAX && solid && visible_color(&style.stroke, style);
    outlined
        && style.shadows.iter().any(|shadow| {
            shadow.blur >= GHOST_BLUR && shadow_opacity(shadow, style).is_some_and(|opacity| opacity >= CARD_SHADOW_OPACITY)
        })
}

/// CARD_NESTED: each shadowed, filled rectangle drawn inside a larger shadowed, filled rectangle drawn before it, with the outer card.
fn nested_cards<'a>(nodes: &[&'a Node], frames: &BTreeMap<String, Rect>) -> Vec<(&'a Node, &'a Node)> {
    let cards: Vec<(usize, &'a Node, Rect)> = nodes
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, node)| node.kind == NodeKind::Rectangle && visible_color(&node.style.fill, &node.style) && card_shadow(&node.style))
        .filter_map(|(index, node)| frames.get(&node.id).filter(|frame| frame.width > 0 && frame.height > 0).map(|frame| (index, node, *frame)))
        .collect();
    let mut out = Vec::new();
    for &(inner_index, inner, i) in &cards {
        let outer = cards.iter().find(|&&(outer_index, _, o)| {
            outer_index < inner_index
                && i.x >= o.x && i.y >= o.y && i.x + i.width <= o.x + o.width && i.y + i.height <= o.y + o.height
                && i128::from(i.width) * i128::from(i.height) < i128::from(o.width) * i128::from(o.height)
        });
        if let Some(&(_, outer, _)) = outer {
            out.push((inner, outer));
        }
    }
    out
}

/// TEXT_EYEBROW: each short text label styled as an eyebrow (upper case with at least two letters and no lower case, or
/// positive letter spacing), at most 60 % of a heading's size, right above that heading (overlapping it across, at most one
/// heading font size above it), with that heading. A heading is a text node that is not a body paragraph.
fn eyebrows<'a>(texts: &[&'a Node], frames: &BTreeMap<String, Rect>) -> Vec<(&'a Node, &'a Node)> {
    let styled = |node: &Node| {
        let letters = node.text.chars().filter(|c| c.is_alphabetic()).count();
        let upper = node.text.chars().filter(|c| c.is_ascii_uppercase()).count() >= 2 && !node.text.chars().any(|c| c.is_lowercase());
        letters >= 2 && (upper || node.style.letter_spacing.is_some_and(|spacing| spacing > 0))
    };
    let mut out = Vec::new();
    for label in texts.iter().copied().filter(|node| node.kind == NodeKind::Text && node.style.font_size > 0) {
        let text = label.text.trim();
        if text.contains('\n') || text.chars().count() > EYEBROW_CHARS || text.split_whitespace().count() > EYEBROW_WORDS || !styled(label) {
            continue;
        }
        let Some(a) = frames.get(&label.id).filter(|frame| frame.width > 0 && frame.height > 0) else { continue };
        let heading = texts.iter().copied().find(|heading| {
            if std::ptr::eq(*heading, label) || heading.kind != NodeKind::Text || is_body(&heading.text)
                || i128::from(label.style.font_size) * 5 > i128::from(heading.style.font_size) * 3
            {
                return false;
            }
            let Some(b) = frames.get(&heading.id).filter(|frame| frame.width > 0 && frame.height > 0) else { return false };
            let across = a.x < b.x + b.width && b.x < a.x + a.width;
            let gap = i128::from(b.y) - (i128::from(a.y) + i128::from(a.height));
            across && gap >= 0 && gap <= i128::from(heading.style.font_size)
        });
        if let Some(heading) = heading {
            out.push((label, heading));
        }
    }
    out
}

/// TEXT_SECTION_NUMBER: the first of the page's zero-padded section numbers (`01`, `02.`, `03)`) when 01, 02 and 03 are all there.
fn section_numbers<'a>(texts: &[&'a Node]) -> Option<&'a Node> {
    let number = |node: &Node| -> Option<u32> {
        let text = node.text.trim().trim_end_matches(['.', ')']);
        let digits = text.strip_prefix('0').filter(|rest| rest.len() == 1)?;
        digits.parse::<u32>().ok().filter(|n| *n >= 1)
    };
    let found: BTreeMap<u32, &Node> = texts.iter().copied().filter_map(|node| number(node).map(|n| (n, node))).rev().collect();
    (1..=SECTION_NUMBERS).all(|n| found.contains_key(&n)).then(|| found[&1])
}

/// The first card of a row of `CARD_ROW` or more identical shadowed rectangles: the same size and corner radius (12 to 24 px),
/// the same top edge, and non-overlapping positions.
fn card_row<'a>(nodes: &[&'a Node], frames: &BTreeMap<String, Rect>) -> Option<&'a Node> {
    let cards: Vec<(&'a Node, Rect)> = nodes
        .iter()
        .copied()
        .filter(|node| node.kind == NodeKind::Rectangle && node.style.shadows.iter().any(|shadow| shadow_opacity(shadow, &node.style).is_some_and(|opacity| opacity >= 0.02)))
        .filter(|node| node.style.corner_radius.is_some_and(|radius| (CARD_RADIUS_MIN..=CARD_RADIUS_MAX).contains(&radius)))
        .filter_map(|node| frames.get(&node.id).filter(|frame| frame.width > 0 && frame.height > 0).map(|frame| (node, *frame)))
        .collect();
    let tolerance = i128::from(SAME_EMU);
    let close = |a: i64, b: i64| (i128::from(a) - i128::from(b)).abs() <= tolerance;
    // shortcut: two initial outliers may mask a row; use a multidimensional range index if missed warnings matter.
    for shifts in 0..8 {
        let bucket = |value: i64, bit: u32| (i128::from(value) + if shifts & (1 << bit) != 0 { 2 * tolerance } else { 0 }).div_euclid(4 * tolerance);
        let mut groups = BTreeMap::<_, Vec<_>>::new();
        for &(card, frame) in &cards {
            let key = (card.style.corner_radius.unwrap_or_default(), bucket(frame.y, 0), bucket(frame.width, 1), bucket(frame.height, 2));
            groups.entry(key).or_default().push((card, frame));
        }
        for group in groups.values_mut() {
            if group.len() < CARD_ROW { continue; }
            group.sort_by_key(|(_, frame)| frame.x);
            for start in 0..group.len().min(2) {
                let (first, anchor) = group[start];
                let mut right = i128::from(anchor.x) + i128::from(anchor.width);
                let mut count = 1;
                for &(_, frame) in &group[start + 1..] {
                    if close(frame.y, anchor.y) && close(frame.width, anchor.width) && close(frame.height, anchor.height)
                        && i128::from(frame.x) >= right
                    {
                        count += 1;
                        if count >= CARD_ROW { return Some(first); }
                        right = i128::from(frame.x) + i128::from(frame.width);
                    }
                }
            }
        }
    }
    None
}

/// Explicit, reason-documented waiver suppressing one non-blocking quality rule on one node (or whole artifact when `target_id` is `None`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QualityWaiver {
    pub rule_code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_id: Option<String>,
    pub reason: String,
}

/// Applies explicit waivers to a diagnostic list.
///
/// Matching non-blocking diagnostics are suppressed; any waiver that matched zero active diagnostics produces an
/// advisory `UNUSED_WAIVER` diagnostic so stale waivers are cleaned up once the underlying issue is resolved.
/// Returns `(filtered_diagnostics, waived_count)`.
pub fn apply_waivers(diagnostics: Vec<Diagnostic>, waivers: &[QualityWaiver]) -> (Vec<Diagnostic>, usize) {
    if waivers.is_empty() {
        return (diagnostics, 0);
    }
    let mut matched = vec![false; waivers.len()];
    let mut kept = Vec::with_capacity(diagnostics.len());
    let mut waived_count = 0usize;
    for diag in diagnostics {
        if diag.blocking {
            kept.push(diag);
            continue;
        }
        let mut suppressed = false;
        for (idx, waiver) in waivers.iter().enumerate() {
            let code_match = waiver.rule_code.eq_ignore_ascii_case(&diag.code);
            let target_match = waiver.target_id.is_none() || waiver.target_id.as_deref() == diag.node_id.as_deref();
            if code_match && target_match {
                matched[idx] = true;
                suppressed = true;
            }
        }
        if suppressed {
            waived_count += 1;
        } else {
            kept.push(diag);
        }
    }
    for (waiver, was_used) in waivers.iter().zip(matched) {
        if !was_used {
            let target_label = waiver.target_id.as_deref().unwrap_or("artifact");
            let mut stale = Diagnostic {
                code: UNUSED_WAIVER.into(),
                message: format!(
                    "waiver for {} on {} is stale because no matching warning remains (reason was: \"{}\"); remove this waiver",
                    waiver.rule_code, target_label, waiver.reason
                ),
                node_id: waiver.target_id.clone(),
                blocking: false,
                params: Default::default(),
            }
            .with_param("severity", QualitySeverity::Advisory.as_str())
            .with_param("waived_rule", waiver.rule_code.clone())
            .with_param("reason", waiver.reason.clone());
            if let Some(target) = &waiver.target_id {
                stale = stale.with_param("target_id", target.clone());
            }
            kept.push(stale);
        }
    }
    (kept, waived_count)
}

/// Counts of non-blocking quality diagnostics by severity tier.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SeverityCounts {
    pub error: usize,
    pub warning: usize,
    pub advisory: usize,
}

/// Counts non-blocking diagnostics by severity (`error` / `warning` / `advisory`).
pub fn counts_by_severity(diagnostics: &[Diagnostic]) -> SeverityCounts {
    let mut counts = SeverityCounts::default();
    for d in diagnostics.iter().filter(|d| !d.blocking) {
        match severity_of(d) {
            QualitySeverity::Error => counts.error += 1,
            QualitySeverity::Warning => counts.warning += 1,
            QualitySeverity::Advisory => counts.advisory += 1,
        }
    }
    counts
}

/// Lightweight quantitative visual & layout summary of one rendered page (attached to `render_get`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PageQualityMetrics {
    pub page_index: u32,
    pub page_id: String,
    pub whitespace_ratio: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_contrast_ratio: Option<f64>,
    pub font_sizes_pt: Vec<f64>,
    pub overlap_count: usize,
    pub clipped_count: usize,
    /// The findings on this page's nodes.
    pub counts_by_severity: SeverityCounts,
    /// The findings about the whole document (no node), kept apart because every page's metrics repeat them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_counts_by_severity: Option<SeverityCounts>,
}

fn page_metrics_from_render(page: &RenderPage, diagnostics: &[Diagnostic]) -> PageQualityMetrics {
    let page_area = if page.size.width > 0 && page.size.height > 0 {
        page.size.width as f64 * page.size.height as f64
    } else {
        0.0
    };
    let mut content_rects: Vec<Rect> = Vec::new();
    let mut font_sizes: BTreeSet<i64> = BTreeSet::new(); // tenths of a pt
    let mut min_contrast: Option<f64> = None;
    let mut clipped_nodes: BTreeSet<String> = BTreeSet::new();
    let mut overlap_pairs: BTreeSet<(String, String)> = BTreeSet::new();

    // Shapes drawn so far for contrast compositing: (node_id, bounds, style, is_image)
    let mut painted_below: Vec<(&str, Rect, Option<&Style>, bool)> = Vec::new();
    let mut text_boxes: Vec<(usize, &str, Rect)> = Vec::new();
    let ink = |bounds: &Rect, x, width| if width > 0 { Rect { x, width, ..*bounds } } else { *bounds };
    let slack = EMU_PER_CSS_PX;

    for (idx, prim) in page.primitives.iter().enumerate() {
        match prim {
            Primitive::Shape { node_id, bounds, style, .. } => {
                if bounds.width > 0 && bounds.height > 0 {
                    let area = bounds.width as f64 * bounds.height as f64;
                    let is_bg = page_area > 0.0 && area >= page_area * BACKGROUND_PANEL_SHARE;
                    let visible = style.gradient.is_some()
                        || visible_color(&style.fill, style)
                        || (style.stroke_width > 0 && visible_color(&style.stroke, style));
                    if visible && !is_bg {
                        content_rects.push(*bounds);
                    }
                    painted_below.push((node_id.as_str(), *bounds, Some(style), false));
                }
            }
            Primitive::Path { node_id, bounds, style, .. } => {
                if bounds.width > 0 && bounds.height > 0 {
                    let area = bounds.width as f64 * bounds.height as f64;
                    if !(page_area > 0.0 && area >= page_area * BACKGROUND_PANEL_SHARE) {
                        content_rects.push(*bounds);
                    }
                    if visible_color(&style.fill, style) {
                        painted_below.push((node_id.as_str(), *bounds, Some(style), false));
                    }
                }
            }
            Primitive::Image { node_id, bounds, style, .. } => {
                if bounds.width > 0 && bounds.height > 0 {
                    let area = bounds.width as f64 * bounds.height as f64;
                    if !(page_area > 0.0 && area >= page_area * 0.85) {
                        content_rects.push(*bounds);
                    }
                    painted_below.push((node_id.as_str(), *bounds, style.as_ref(), true));
                }
            }
            Primitive::Text { node_id, bounds, style, text, origin, shaped } => {
                if text.trim().is_empty() || bounds.width <= 0 || bounds.height <= 0 {
                    continue;
                }
                content_rects.push(*bounds);
                if style.font_size > 0 {
                    let tenths = ((style.font_size as f64 / EMU_PER_PT as f64) * 10.0).round() as i64;
                    font_sizes.insert(tenths);
                }
                if page.size.width > 0 && page.size.height > 0 {
                    let out = bounds.x < -slack
                        || bounds.y < -slack
                        || i128::from(bounds.x) + i128::from(bounds.width) > i128::from(page.size.width) + i128::from(slack)
                        || i128::from(bounds.y) + i128::from(bounds.height) > i128::from(page.size.height) + i128::from(slack);
                    if out {
                        clipped_nodes.insert(node_id.clone());
                    }
                }
                // Contrast against composited primitives below this text's center.
                if let Some((tr, tg, tb, ta)) = rgba(&style.color) {
                    let node_op = f64::from(style.opacity_milli.unwrap_or(1000).min(1000)) / 1000.0;
                    let text_a = (f64::from(ta) / 255.0) * node_op;
                    if text_a >= 0.01 {
                        let (cx, cy) = (bounds.x + bounds.width / 2, bounds.y + bounds.height / 2);
                        let mut bgs = vec![(255.0, 255.0, 255.0)];
                        let mut obscured = false;
                        for &(_, r, st, is_img) in &painted_below {
                            if cx < r.x || cx >= r.x + r.width || cy < r.y || cy >= r.y + r.height {
                                continue;
                            }
                            if is_img {
                                let op = st.and_then(|s| s.opacity_milli).unwrap_or(1000);
                                if op >= 400 {
                                    obscured = true;
                                }
                                continue;
                            }
                            if let Some(s) = st {
                                let op = f64::from(s.opacity_milli.unwrap_or(1000).min(1000)) / 1000.0;
                                if let Some(grad) = s.gradient.as_ref().filter(|g| !g.stops.is_empty()) {
                                    let mut next = Vec::new();
                                    let mut all_opaque = true;
                                    let samples: Vec<(f64, f64, f64, f64)> = if r.width > 0 && r.height > 0 {
                                        let t = gradient_t_at_point(r, grad.angle_millideg, cx, cy);
                                        [(t - 0.10).clamp(0.0, 1.0), t, (t + 0.10).clamp(0.0, 1.0)]
                                            .into_iter()
                                            .filter_map(|pos| sample_gradient_rgba(grad, pos))
                                            .collect()
                                    } else {
                                        grad.stops
                                            .iter()
                                            .filter_map(|stop| {
                                                rgba(&stop.color).map(|(fr, fg, fb, fa)| {
                                                    (f64::from(fr), f64::from(fg), f64::from(fb), f64::from(fa) / 255.0)
                                                })
                                            })
                                            .collect()
                                    };
                                    for (fr, fg, fb, fa) in samples {
                                        let ea = fa * op;
                                        if ea < 0.99 { all_opaque = false; }
                                        for &bg in &bgs {
                                            next.push(composite_over((fr, fg, fb), ea, bg));
                                        }
                                    }
                                    if !next.is_empty() {
                                        if next.len() > 8 {
                                            next.sort_by(|a, b| relative_luminance_rgb(*a).total_cmp(&relative_luminance_rgb(*b)));
                                            let first = next[0];
                                            let mid = next[next.len() / 2];
                                            let last = *next.last().unwrap();
                                            let max_chroma = *next
                                                .iter()
                                                .max_by(|a, b| chroma_and_lightness_rgb(**a).0.total_cmp(&chroma_and_lightness_rgb(**b).0))
                                                .unwrap();
                                            next = vec![first, mid, last, max_chroma];
                                        }
                                        bgs = next;
                                        if all_opaque { obscured = false; }
                                    }
                                } else if let Some((fr, fg, fb, fa)) = rgba(&s.fill) {
                                    let ea = (f64::from(fa) / 255.0) * op;
                                    if ea > 0.0 {
                                        for bg in &mut bgs {
                                            *bg = composite_over((f64::from(fr), f64::from(fg), f64::from(fb)), ea, *bg);
                                        }
                                        if ea >= 0.99 { obscured = false; }
                                    }
                                }
                            }
                        }
                        if !obscured {
                            let fg_raw = (f64::from(tr), f64::from(tg), f64::from(tb));
                            if let Some(worst) = bgs
                                .into_iter()
                                .map(|bg| contrast_ratio_rgb(composite_over(fg_raw, text_a, bg), bg))
                                .min_by(f64::total_cmp)
                            {
                                min_contrast = Some(min_contrast.map_or(worst, |prev| prev.min(worst)));
                            }
                        }
                    }
                }
                text_boxes.push((idx, node_id.as_str(), ink(bounds, origin.x, shaped.size.width)));
            }
            Primitive::Line { .. } => {}
        }
    }

    // Count distinct colliding text-text or higher-z opaque-over-text node pairs.
    for &(t_idx, t_id, tb) in &text_boxes {
        let t_area = i128::from(tb.width) * i128::from(tb.height);
        for other in page.primitives.iter().skip(t_idx + 1) {
            let (o_id, ob, is_text) = match other {
                Primitive::Text { node_id, bounds, text, origin, shaped, .. } if !text.trim().is_empty() => (node_id.as_str(), ink(bounds, origin.x, shaped.size.width), true),
                Primitive::Shape { node_id, bounds, style, .. }
                    if style.gradient.is_some() || visible_color(&style.fill, style) =>
                {
                    (node_id.as_str(), *bounds, false)
                }
                Primitive::Image { node_id, bounds, style, .. }
                    if style.as_ref().and_then(|s| s.opacity_milli).unwrap_or(1000) >= 500 =>
                {
                    (node_id.as_str(), *bounds, false)
                }
                _ => continue,
            };
            if o_id == t_id {
                continue;
            }
            let Some((iw, ih)) = rect_intersection(tb, ob) else { continue };
            if iw < OVERLAP_MIN_PX || ih < OVERLAP_MIN_PX {
                continue;
            }
            let inter_area = i128::from(iw) * i128::from(ih);
            let ref_area = if is_text { t_area.min(i128::from(ob.width) * i128::from(ob.height)) } else { t_area };
            let height_ok = !is_text || ih * 4 >= tb.height.min(ob.height);
            if height_ok && (inter_area as f64) >= (ref_area as f64) * OVERLAP_AREA_SHARE {
                let pair = if t_id <= o_id { (t_id.to_owned(), o_id.to_owned()) } else { (o_id.to_owned(), t_id.to_owned()) };
                overlap_pairs.insert(pair);
            }
        }
    }

    let (of_document, on_nodes): (Vec<Diagnostic>, Vec<Diagnostic>) = diagnostics.iter().cloned().partition(|d| d.node_id.is_none());
    for d in diagnostics {
        if matches!(d.code.as_str(), TEXT_CLIPPED | "TEXT_OVERFLOW" | DOC_CONTENT_CLIPPED) {
            clipped_nodes.insert(d.node_id.clone().unwrap_or_else(|| d.code.clone()));
        }
        if d.code == NODE_OVERLAP_TEXT {
            let a = d.node_id.clone().unwrap_or_default();
            let b = d.params.get("other").and_then(Value::as_str).unwrap_or_default().to_owned();
            let pair = if a <= b { (a, b) } else { (b, a) };
            overlap_pairs.insert(pair);
        }
    }

    let ws = if page_area > 0.0 {
        let occupied = union_area_clipped(&content_rects, page.size.width, page.size.height);
        (((1.0 - occupied / page_area).clamp(0.0, 1.0)) * 1000.0).round() / 1000.0
    } else {
        1.0
    };

    PageQualityMetrics {
        page_index: page.page_index,
        page_id: page.id.clone(),
        whitespace_ratio: ws,
        min_contrast_ratio: min_contrast.map(|r| (r * 100.0).round() / 100.0),
        font_sizes_pt: font_sizes.into_iter().map(|t| t as f64 / 10.0).collect(),
        overlap_count: overlap_pairs.len(),
        clipped_count: clipped_nodes.len(),
        counts_by_severity: counts_by_severity(&on_nodes),
        document_counts_by_severity: (!of_document.is_empty()).then(|| counts_by_severity(&of_document)),
    }
}

/// `diagnostics` without the repeats: a finding with the code, node and message of an earlier one. The render and the validation
/// of a revision report the same finding twice.
pub fn dedup_diagnostics(diagnostics: impl IntoIterator<Item = Diagnostic>) -> Vec<Diagnostic> {
    let mut seen = BTreeSet::new();
    diagnostics.into_iter().filter(|d| seen.insert((d.code.clone(), d.node_id.clone(), d.message.clone()))).collect()
}

/// The ids a laid-out page draws or maps: its own, and its nodes'. A node that draws nothing itself (a group) is not among them.
pub fn drawn_ids(page: &RenderPage) -> BTreeSet<&str> {
    let drawn = page.primitives.iter().map(|primitive| match primitive {
        Primitive::Shape { node_id, .. }
        | Primitive::Text { node_id, .. }
        | Primitive::Image { node_id, .. }
        | Primitive::Line { node_id, .. }
        | Primitive::Path { node_id, .. } => node_id.as_str(),
    });
    std::iter::once(page.id.as_str()).chain(drawn).chain(page.source_map.iter().map(|region| region.node_id.as_str())).collect()
}

/// Computes quantitative layout/visual metrics for every page of a `RenderScene` from its own findings and `diagnostics`, each
/// finding once. A finding on a node counts on the page that draws the node. One on a node that no page draws counts on the
/// first page of a whole-document scene. A one-page scene cut from a longer document counts every finding given, so the caller
/// passes only that page's.
pub fn scene_metrics(scene: &RenderScene, diagnostics: &[Diagnostic]) -> Vec<PageQualityMetrics> {
    let combined = dedup_diagnostics(scene.diagnostics.iter().chain(diagnostics).cloned());
    if scene.pages.len() <= 1 {
        return scene.pages.iter().map(|page| page_metrics_from_render(page, &combined)).collect();
    }
    let page_nodes: Vec<BTreeSet<&str>> = scene.pages.iter().map(drawn_ids).collect();
    scene
        .pages
        .iter()
        .enumerate()
        .map(|(idx, page)| {
            let owned = &page_nodes[idx];
            let scoped: Vec<Diagnostic> = combined
                .iter()
                .filter(|d| match d.node_id.as_deref() {
                    Some(id) => owned.contains(id) || (idx == 0 && !page_nodes.iter().any(|s| s.contains(id))),
                    None => idx == 0,
                })
                .cloned()
                .collect();
            page_metrics_from_render(page, &scoped)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Phase 3: Non-Canvas quality diagnostics (Figure, Flow DOCX/HWPX, WebCode)
// ---------------------------------------------------------------------------

/// Non-blocking design-quality diagnostics for a `FigureDocument`:
/// - `FIGURE_CONTRAST_LOW`: low-contrast text, diagram labels (properly alpha-composited over white paper),
///   plot series colours (`0..N`), or common legend swatches against white ground.
///
/// (Missing axis units are enforced by `plot::build`'s `UNIT_REQUIRED`, and legend overlaps by `layout::check_fixed`'s `LABEL_COLLISION`.)
pub fn figure_quality_warnings(doc: &FigureDocument, _scene: Option<&RenderScene>) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let paper = (255.0, 255.0, 255.0);
    if doc.panels.is_empty() {
        out.push(warning(PAGE_EMPTY, "figure", "Figure has no panels".into()));
    }
    out.extend(placeholder_warning("caption", &doc.caption));
    for panel in &doc.panels {
        out.extend(placeholder_warning(&panel.id, &panel.label));
        if let PanelBody::Plot(plot) = &panel.body {
            for axis in [&plot.x_axis, &plot.y_axis] {
                out.extend(placeholder_warning(&panel.id, &axis.label));
            }
            // Check panel text colour contrast on white paper ground.
            if let Some((tr, tg, tb, ta)) = rgba(&panel.style.color) {
                let fg = composite_over((f64::from(tr), f64::from(tg), f64::from(tb)), f64::from(ta) / 255.0, paper);
                let ratio = contrast_ratio_rgb(fg, paper);
                if ratio < CONTRAST_BODY_MIN {
                    let sev = if ratio < CONTRAST_LARGE_MIN { QualitySeverity::Error } else { QualitySeverity::Warning };
                    out.push(
                        warning_with_severity(
                            FIGURE_CONTRAST_LOW,
                            &panel.id,
                            format!("panel {} text colour {} on white has contrast {:.2}:1; use at least 4.5:1", panel.id, panel.style.color, ratio),
                            sev,
                        )
                        .with_param("ratio", (ratio * 10.0).round() / 10.0)
                        .with_param("min", CONTRAST_BODY_MIN),
                    );
                }
            }
            // Check all series colours `0..N` on white paper ground (including white-on-white; excluding Okabe-Ito yellow #F0E442).
            let series_count = plot.y_columns.len().max(1);
            let colors = designllm_contracts::figure_rules::series_colors(&panel.style.fill, series_count);
            for (idx, series_color) in colors.iter().enumerate() {
                if series_color.eq_ignore_ascii_case("#F0E442") {
                    continue;
                }
                if let Some((sr, sg, sb, sa)) = rgba(series_color) {
                    let composited = composite_over((f64::from(sr), f64::from(sg), f64::from(sb)), f64::from(sa) / 255.0, paper);
                    let ratio = contrast_ratio_rgb(composited, paper);
                    if ratio < 1.5 {
                        out.push(
                            warning_with_severity(
                                FIGURE_CONTRAST_LOW,
                                &panel.id,
                                format!("panel {} series {} colour {} has very low contrast ({:.2}:1) against white; pick a stronger colour", panel.id, idx + 1, series_color, ratio),
                                QualitySeverity::Warning,
                            )
                            .with_param("ratio", (ratio * 10.0).round() / 10.0)
                            .with_param("min", 1.5)
                            .with_param("series_index", idx),
                        );
                        break;
                    }
                }
            }
        }
        if let PanelBody::Diagram(diagram) = &panel.body {
            if diagram.nodes.iter().all(|n| n.ext.hidden == Some(true) || n.style.opacity_milli == Some(0) || (n.kind == NodeKind::Text && n.text.trim().is_empty())) {
                out.push(warning(PAGE_EMPTY, &panel.id, format!("Diagram panel {} has no visible content", panel.id)));
            }
            for edge in &diagram.edges {
                out.extend(placeholder_warning(&edge.id, &edge.label));
            }
            for dnode in &diagram.nodes {
                if dnode.ext.hidden == Some(true) || dnode.style.opacity_milli == Some(0) { continue; }
                out.extend(placeholder_warning(&dnode.id, &dnode.text));
                if !dnode.text.trim().is_empty() {
                    // Alpha-composite diagram node fill over white paper so 8-digit transparent fills
                    // (`#00000000`, `#FFFFFF00`, `"transparent"`) resolve to `#FFFFFF` instead of black.
                    let bg_rgb = rgba(&dnode.style.fill)
                        .map(|(r, g, b, a)| composite_over((f64::from(r), f64::from(g), f64::from(b)), f64::from(a) / 255.0, paper))
                        .unwrap_or(paper);
                    if let Some((tr, tg, tb, ta)) = rgba(&dnode.style.color) {
                        let fg_rgb = composite_over((f64::from(tr), f64::from(tg), f64::from(tb)), f64::from(ta) / 255.0, bg_rgb);
                        let ratio = contrast_ratio_rgb(fg_rgb, bg_rgb);
                        if ratio < CONTRAST_BODY_MIN {
                            let sev = if ratio < CONTRAST_LARGE_MIN { QualitySeverity::Error } else { QualitySeverity::Warning };
                            let bg_hex = rgb_to_hex(bg_rgb);
                            out.push(
                                warning_with_severity(
                                    FIGURE_CONTRAST_LOW,
                                    &dnode.id,
                                    format!("diagram node {} text {} on {} has contrast {:.2}:1; at least 4.5:1 is required", dnode.id, dnode.style.color, bg_hex, ratio),
                                    sev,
                                )
                                .with_param("ratio", (ratio * 10.0).round() / 10.0)
                                .with_param("min", CONTRAST_BODY_MIN),
                            );
                        }
                    }
                }
            }
        }
    }
    if let Some(legend) = &doc.common_legend {
        if let Some(title) = &legend.title {
            out.extend(placeholder_warning("common-legend", title));
        }
        for item in &legend.items {
            out.extend(placeholder_warning("common-legend", &item.label));
            if !item.color.eq_ignore_ascii_case("#F0E442") {
                if let Some((r, g, b, a)) = rgba(&item.color) {
                    let swatch = composite_over((f64::from(r), f64::from(g), f64::from(b)), f64::from(a) / 255.0, paper);
                    let ratio = contrast_ratio_rgb(swatch, paper);
                    if ratio < 1.5 {
                        out.push(
                            warning_with_severity(
                                FIGURE_CONTRAST_LOW,
                                "common-legend",
                                format!("legend swatch \"{}\" ({}) has very low contrast ({:.2}:1) against white", item.label, item.color, ratio),
                                QualitySeverity::Warning,
                            )
                            .with_param("ratio", (ratio * 10.0).round() / 10.0)
                            .with_param("min", 1.5),
                        );
                    }
                }
            }
        }
    }
    out
}

/// Parses a heading level `1..=6` from a style ID or display name (English, Korean, German, French, Japanese, Chinese).
pub fn heading_level(style_ref: Option<&str>) -> Option<u32> {
    let raw = style_ref?.trim().to_lowercase();
    for prefix in ["heading ", "heading", "h", "제목 ", "제목", "개요 ", "개요", "überschrift ", "überschrift", "titre ", "titre", "見出し ", "見出し", "标题 ", "标题"] {
        if let Some(rest) = raw.strip_prefix(prefix) {
            if let Ok(level) = rest.trim().parse::<u32>() {
                if (1..=6).contains(&level) {
                    return Some(level);
                }
            }
        }
    }
    None
}

fn paragraph_text(runs: &[designllm_contracts::TextRun]) -> String {
    runs.iter().map(|r| r.text.as_str()).collect()
}

fn collect_cell_text(blocks: &[FlowBlock], out: &mut String) {
    for block in blocks {
        match block {
            FlowBlock::Paragraph(p) => {
                if !out.is_empty() {
                    out.push('\n');
                }
                for r in &p.runs {
                    out.push_str(&r.text);
                }
            }
            FlowBlock::Table(t) => {
                for row in &t.rows {
                    for cell in row {
                        collect_cell_text(&cell.blocks, out);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Non-blocking design-quality diagnostics for a `FlowDocument` (DOCX / HWPX / HWP):
/// - `SKIPPED_HEADING`: heading level jumps by more than 1 (e.g. Heading 1 -> Heading 3).
/// - `DOC_EXCESS_EMPTY_PARAGRAPHS`: 4+ consecutive empty paragraphs used as manual vertical spacing (page-break paragraphs excluded).
/// - `DOC_TABLE_CELL_CROWDED`: table cell packs excessive copy into a narrow column (tracks `row_span` grid and CJK 1.8x weight).
pub fn flow_quality_warnings(doc: &FlowDocument) -> Vec<Diagnostic> {
    flow_quality_warnings_with_headings(doc, &BTreeMap::new())
}

/// Same as [`flow_quality_warnings`], using an optional map of `style_id -> heading_level (1..=6)`
/// resolved from DOCX `styles.xml` (`<w:outlineLvl>` and `<w:name>`) so localized Word styles
/// (such as Korean `styleId="1"` -> `heading 1`) are detected accurately.
pub fn flow_quality_warnings_with_headings(doc: &FlowDocument, style_heading_levels: &BTreeMap<String, u32>) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let mut prev_heading: Option<u32> = None;

    for section in &doc.sections {
        let mut empty_run_start: Option<String> = None;
        let mut empty_run_count = 0usize;
        let flush_empty = |start: &mut Option<String>, count: &mut usize, out: &mut Vec<Diagnostic>| {
            if *count >= 4 {
                if let Some(id) = start.take() {
                    out.push(
                        warning_with_severity(
                            DOC_EXCESS_EMPTY_PARAGRAPHS,
                            &id,
                            format!("{count} consecutive empty paragraphs start at {id}; use paragraph space_before/space_after or a page break instead"),
                            QualitySeverity::Warning,
                        )
                        .with_param("count", *count),
                    );
                }
            }
            *start = None;
            *count = 0;
        };

        for block in &section.blocks {
            match block {
                FlowBlock::Paragraph(p) => {
                    let text = paragraph_text(&p.runs);
                    let has_protected = p.runs.iter().any(|r| r.protected);
                    // Exclude explicit page breaks and HWPX/DOCX page-break carriers from manual blank-line runs.
                    if text.trim().is_empty() && !has_protected && !p.format.page_break_before {
                        if empty_run_start.is_none() {
                            empty_run_start = Some(p.id.clone());
                        }
                        empty_run_count += 1;
                    } else {
                        flush_empty(&mut empty_run_start, &mut empty_run_count, &mut out);
                    }
                    let resolved_level = p
                        .style_ref
                        .as_deref()
                        .and_then(|s| style_heading_levels.get(s).copied())
                        .or_else(|| heading_level(p.style_ref.as_deref()));
                    if let Some(level) = resolved_level {
                        if let Some(prev) = prev_heading {
                            if level > prev + 1 {
                                out.push(
                                    warning_with_severity(
                                        SKIPPED_HEADING,
                                        &p.id,
                                        format!("heading {} jumps from level {prev} to level {level}; do not skip heading levels", p.id),
                                        QualitySeverity::Warning,
                                    )
                                    .with_param("from", prev)
                                    .with_param("to", level),
                                );
                            }
                        }
                        prev_heading = Some(level);
                    }
                }
                FlowBlock::Table(table) => {
                    flush_empty(&mut empty_run_start, &mut empty_run_count, &mut out);
                    // Track row_span occupancy sparsely so adversarial `column_span`/`row_span` values cannot OOM.
                    const MAX_QUALITY_TABLE_COLS: usize = 1_024;
                    const MAX_OCCUPIED_CELLS: usize = 100_000;
                    let row_count = table.rows.len();
                    let mut occupied: BTreeSet<(usize, usize)> = BTreeSet::new();
                    for (row_idx, row) in table.rows.iter().enumerate() {
                        let mut col_idx = 0usize;
                        for cell in row {
                            while col_idx < MAX_QUALITY_TABLE_COLS && occupied.contains(&(row_idx, col_idx)) {
                                col_idx += 1;
                            }
                            if col_idx >= MAX_QUALITY_TABLE_COLS {
                                break;
                            }
                            let cspan = (cell.column_span.max(1) as usize).min(MAX_QUALITY_TABLE_COLS - col_idx);
                            let rspan = (cell.row_span.max(1) as usize).min(row_count.saturating_sub(row_idx));
                            if rspan > 1 && occupied.len() < MAX_OCCUPIED_CELLS {
                                'mark: for r in (row_idx + 1)..row_idx + rspan {
                                    for c in col_idx..col_idx + cspan {
                                        if occupied.len() >= MAX_OCCUPIED_CELLS {
                                            break 'mark;
                                        }
                                        occupied.insert((r, c));
                                    }
                                }
                            }
                            let width_emu: i64 = (col_idx..(col_idx + cspan).min(table.column_widths.len()))
                                .map(|i| table.column_widths[i].max(0))
                                .sum();
                            col_idx = col_idx.saturating_add(cspan);
                            let mut text = String::new();
                            collect_cell_text(&cell.blocks, &mut text);
                            let trimmed = text.trim();
                            let weighted_chars: f64 = trimmed
                                .chars()
                                .map(|c| if is_cjk(c) { 1.8 } else { 1.0 })
                                .sum();
                            let chars = trimmed.chars().count();
                            let crowded = (width_emu > 0 && width_emu < 25 * EMU_PER_MM && weighted_chars >= 80.0)
                                || (width_emu > 0 && width_emu < 50 * EMU_PER_MM && weighted_chars >= 320.0);
                            if crowded {
                                let width_mm = (width_emu as f64 / EMU_PER_MM as f64 * 10.0).round() / 10.0;
                                out.push(
                                    warning_with_severity(
                                        DOC_TABLE_CELL_CROWDED,
                                        &cell.id,
                                        format!("table cell {} packs {chars} characters into a {width_mm} mm column; widen the column or tighten the text", cell.id),
                                        QualitySeverity::Warning,
                                    )
                                    .with_param("chars", chars)
                                    .with_param("width_mm", width_mm),
                                );
                            }
                        }
                    }
                }
                _ => flush_empty(&mut empty_run_start, &mut empty_run_count, &mut out),
            }
        }
        flush_empty(&mut empty_run_start, &mut empty_run_count, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use designllm_contracts::{GradientStop, NodeExt, Size};

    fn px(value: i64) -> i64 {
        value * EMU_PER_CSS_PX
    }

    fn rect(x: i64, y: i64, width: i64, height: i64) -> Rect {
        Rect { x: px(x), y: px(y), width: px(width), height: px(height) }
    }

    fn node(id: &str, kind: NodeKind, text: &str, style: Style) -> Node {
        Node {
            id: id.into(),
            kind,
            bounds: rect(0, 0, 0, 0),
            text: text.into(),
            style,
            asset: None,
            children: Vec::new(),
            layout: None,
            interactions: Vec::new(),
            variants: BTreeMap::new(),
            ext: NodeExt::default(),
        }
    }

    fn text(id: &str, copy: &str, size_pt: i64, align: &str) -> Node {
        node(id, NodeKind::Text, copy, Style { font_size: size_pt * EMU_PER_PT, align: align.into(), ..Style::default() })
    }

    fn shadowed(id: &str, blur_px: i64, color: &str) -> Node {
        node(id, NodeKind::Rectangle, "", Style { stroke_width: 0, shadows: vec![Shadow { x: 0, y: 0, blur: px(blur_px), spread: 0, color: color.into(), direction_60000ths: None, distance_emu: None }], ..Style::default() })
    }

    /// One 1920 x 1080 px page with the given nodes.
    fn pages(nodes: Vec<Node>) -> Vec<Page> {
        vec![Page { id: "page".into(), size: Size { width: px(1920), height: px(1080) }, nodes, notes: String::new(), name: None, role: None }]
    }

    fn codes(pages: &[Page], frames: &BTreeMap<String, Rect>) -> Vec<String> {
        let found = design_quality_warnings(pages, frames);
        assert!(found.iter().all(|d| !d.blocking), "design-quality warnings never block: {found:?}");
        found.into_iter().map(|d| d.code).collect()
    }

    fn codes_with_taste(pages: &[Page], frames: &BTreeMap<String, Rect>) -> Vec<String> {
        let found = design_quality_warnings_with_options(pages, frames, DesignQualityOptions { include_taste_advisories: true });
        assert!(found.iter().all(|d| !d.blocking), "design-quality warnings never block: {found:?}");
        found.into_iter().map(|d| d.code).collect()
    }

    fn purple(from: &str, to: &str) -> Style {
        Style {
            gradient: Some(Gradient {
                angle_millideg: 135_000,
                stops: vec![GradientStop { pos_milli: 0, color: from.into() }, GradientStop { pos_milli: 1000, color: to.into() }],
            }),
            ..Style::default()
        }
    }

    #[test]
    fn warm_background_requires_a_large_visible_opaque_fill() {
        let frames = BTreeMap::from([("bg".into(), rect(0, 0, 1920, 1080))]);
        let make = |kind, fill: &str| node("bg", kind, "", Style { fill: fill.into(), ..Style::default() });
        assert!(!codes(&pages(vec![make(NodeKind::Rectangle, "#F2EADB")]), &frames).contains(&BACKGROUND_CREAM.to_owned()), "opt-in by default");
        assert!(codes_with_taste(&pages(vec![make(NodeKind::Rectangle, "#F2EADB")]), &frames).contains(&BACKGROUND_CREAM.to_owned()));
        for color in ["#FFFFFF", "#EEEEEE", "#EEF3F6", "#F2EADB00", "#F4DAB0"] {
            assert!(!codes_with_taste(&pages(vec![make(NodeKind::Rectangle, color)]), &frames).contains(&BACKGROUND_CREAM.to_owned()), "{color}");
        }
        assert!(!codes_with_taste(&pages(vec![make(NodeKind::Image, "#F2EADB")]), &frames).contains(&BACKGROUND_CREAM.to_owned()));
        let faded = node("bg", NodeKind::Rectangle, "", Style { fill: "#F2EADB".into(), opacity_milli: Some(500), ..Style::default() });
        assert!(!codes_with_taste(&pages(vec![faded]), &frames).contains(&BACKGROUND_CREAM.to_owned()));
        let small = BTreeMap::from([("bg".into(), rect(0, 0, 400, 300))]);
        assert!(!codes_with_taste(&pages(vec![make(NodeKind::Rectangle, "#F2EADB")]), &small).contains(&BACKGROUND_CREAM.to_owned()));
    }

    #[test]
    fn covering_layers_hide_a_warm_background_only_when_above_it() {
        let background = node("bg", NodeKind::Rectangle, "", Style { fill: "#F2EADB".into(), ..Style::default() });
        let mut image = node("photo", NodeKind::Image, "", Style::default());
        image.asset = Some(designllm_contracts::AssetRef { sha256: "a".repeat(64), mime: "image/jpeg".into(), bytes: 1 });
        let mut frames = BTreeMap::from([("bg".into(), rect(0, 0, 1920, 1080)), ("photo".into(), rect(0, 0, 1920, 1080))]);
        assert!(!codes_with_taste(&pages(vec![background.clone(), image.clone()]), &frames).contains(&BACKGROUND_CREAM.to_owned()));
        assert!(codes_with_taste(&pages(vec![image.clone(), background.clone()]), &frames).contains(&BACKGROUND_CREAM.to_owned()));
        image.style.opacity_milli = Some(500);
        assert!(codes_with_taste(&pages(vec![background.clone(), image.clone()]), &frames).contains(&BACKGROUND_CREAM.to_owned()));
        image.style.opacity_milli = None;
        frames.insert("photo".into(), rect(0, 0, 400, 300));
        assert!(codes_with_taste(&pages(vec![background.clone(), image]), &frames).contains(&BACKGROUND_CREAM.to_owned()));
        let cover = node("cover", NodeKind::Rectangle, "", Style { fill: "#FFFFFF".into(), ..Style::default() });
        frames.insert("cover".into(), rect(0, 0, 1920, 1080));
        assert!(!codes_with_taste(&pages(vec![background, cover]), &frames).contains(&BACKGROUND_CREAM.to_owned()));
    }

    #[test]
    fn extra_labels_require_a_short_small_text_close_to_the_title() {
        let frames = BTreeMap::from([("title".into(), rect(100, 120, 400, 60)), ("label".into(), rect(100, 90, 100, 20))]);
        let title = text("title", "Annual report", 30, "left");
        let label = text("label", "OVERVIEW", 12, "left");
        assert!(codes(&pages(vec![title.clone(), label.clone()]), &frames).contains(&TEXT_EXTRA_LABEL.to_owned()));
        let mut large = label.clone(); large.style.font_size = 20 * EMU_PER_PT;
        assert!(!codes(&pages(vec![title.clone(), large]), &frames).contains(&TEXT_EXTRA_LABEL.to_owned()));
        let distant = BTreeMap::from([("title".into(), rect(100, 120, 400, 60)), ("label".into(), rect(100, 0, 100, 20))]);
        assert!(!codes(&pages(vec![title.clone(), label.clone()]), &distant).contains(&TEXT_EXTRA_LABEL.to_owned()));
        let beside = BTreeMap::from([("title".into(), rect(100, 120, 400, 60)), ("label".into(), rect(0, 130, 90, 20))]);
        assert!(!codes(&pages(vec![title.clone(), label.clone()]), &beside).contains(&TEXT_EXTRA_LABEL.to_owned()));
        let repeated = text("label", "Annual report", 12, "left");
        assert!(codes(&pages(vec![title.clone(), repeated]), &beside).contains(&TEXT_EXTRA_LABEL.to_owned()));
        for copy in ["Seoul", "20 June 2026", "Overview"] {
            assert!(!codes(&pages(vec![title.clone(), text("label", copy, 12, "left")]), &frames).contains(&TEXT_EXTRA_LABEL.to_owned()), "{copy}");
        }
        let equal = text("other", "Another heading", 30, "left");
        assert!(!codes(&pages(vec![title.clone(), label.clone(), equal]), &frames).contains(&TEXT_EXTRA_LABEL.to_owned()));
        let mut badge = label; badge.kind = NodeKind::Rectangle; badge.text = "Annual report".into();
        assert!(codes(&pages(vec![title.clone(), badge.clone()]), &frames).contains(&TEXT_EXTRA_LABEL.to_owned()));
        badge.text = "New".into();
        assert!(!codes(&pages(vec![title, badge]), &frames).contains(&TEXT_EXTRA_LABEL.to_owned()));
    }

    #[test]
    fn short_title_explicit_break_warns_but_long_title_does_not() {
        let frames = BTreeMap::from([("title".into(), rect(0, 0, 1000, 100))]);
        assert!(codes(&pages(vec![text("title", "Annual\nreport", 30, "left")]), &frames).contains(&TITLE_LINE_BREAKS.to_owned()));
        let narrow = BTreeMap::from([("title".into(), rect(0, 0, 120, 100))]);
        assert!(!codes(&pages(vec![text("title", "Annual\nreport", 30, "left")]), &narrow).contains(&TITLE_LINE_BREAKS.to_owned()));
        assert!(!codes(&pages(vec![text("title", "Annual\nreport", 30, "left")]), &BTreeMap::new()).contains(&TITLE_LINE_BREAKS.to_owned()));
        let cjk = text("title", "한글\n제목", 30, "left");
        assert!(codes(&pages(vec![cjk.clone()]), &frames).contains(&TITLE_LINE_BREAKS.to_owned()));
        assert!(!codes(&pages(vec![cjk]), &narrow).contains(&TITLE_LINE_BREAKS.to_owned()));
        assert!(!codes(&pages(vec![text("title", "Annual report", 30, "left")]), &frames).contains(&TITLE_LINE_BREAKS.to_owned()));
        assert!(!codes(&pages(vec![text("body", "First line\nSecond line\nThird line", 30, "left"), text("other", "Copy", 12, "left")]), &frames).contains(&TITLE_LINE_BREAKS.to_owned()));
        let long = format!("{}\n{}", "A".repeat(35), "B".repeat(35));
        assert!(!codes(&pages(vec![text("title", &long, 30, "left")]), &frames).contains(&TITLE_LINE_BREAKS.to_owned()));
    }

    #[test]
    fn colour_channels_read_hex_with_or_without_alpha_and_basic_css_keywords() {
        assert_eq!(rgba("#0F172A"), Some((15, 23, 42, 255)));
        assert_eq!(rgba("#0F172A80"), Some((15, 23, 42, 128)));
        assert_eq!(rgba("#FFF"), Some((255, 255, 255, 255)));
        assert_eq!(rgba("#0008"), Some((0, 0, 0, 136)));
        assert_eq!(rgba("white"), Some((255, 255, 255, 255)));
        assert_eq!(rgba("black"), Some((0, 0, 0, 255)));
        assert_eq!(rgba("transparent"), Some((0, 0, 0, 0)));
        assert_eq!(rgba("#GGGGGG"), None);
        // The names the renderer paints are read as it reads them (contracts::color), so their contrast is checked too.
        assert_eq!(rgba("red"), Some((255, 0, 0, 255)));
        assert_eq!(rgba("teal"), None);
        assert_eq!(rgba("none"), None);
        assert_eq!(rgba("#abc€"), None);
    }

    #[test]
    fn an_emoji_in_front_of_the_copy_or_alone_reads_as_an_icon() {
        let frames = BTreeMap::new();
        assert_eq!(codes(&pages(vec![text("a", "🚀 Launch", 12, "left")]), &frames), [ICON_EMOJI]);
        assert_eq!(codes(&pages(vec![text("a", "🚀", 12, "left")]), &frames), [ICON_EMOJI]);
        assert!(codes(&pages(vec![text("a", "Launch 🚀", 12, "left")]), &frames).is_empty(), "an emoji at the end is not an icon");
        assert!(codes(&pages(vec![text("a", "☀ sunny", 12, "left")]), &frames).is_empty(), "a text-default symbol is not an emoji");
        assert!(codes(&pages(vec![text("a", "Launch", 12, "left")]), &frames).is_empty());
    }

    #[test]
    fn emoji_sequences_and_text_variants_are_distinguished() {
        for copy in ["\u{1F1F0}\u{1F1F7} 대한민국", "1\u{FE0F}\u{20E3}", "☀\u{FE0F} 날씨", "#\u{20E3} 번호"] {
            assert!(emoji_as_icon(copy), "{copy}");
        }
        for copy in ["대한민국 \u{1F1F0}\u{1F1F7}", "1번", "☀ 날씨", "☀\u{FE0E} 날씨", "A\u{FE0F} title", "∑\u{FE0F} 매출", "\u{1F321} 날씨", "1\u{FE0F}번", "\u{1F1F0} alone"] {
            assert!(!emoji_as_icon(copy), "{copy}");
        }
    }

    #[test]
    fn text_default_technical_symbols_need_emoji_presentation_selector() {
        for copy in ["\u{1F5A5}\u{FE0F} 컴퓨터", "\u{1F6E0}\u{FE0F} 도구", "\u{1F5D3}\u{FE0F} 일정"] {
            assert!(emoji_as_icon(copy), "{copy}");
        }
        for copy in ["\u{1F5A5} 컴퓨터", "\u{1F6E0} 도구", "\u{1F5D3} 일정", "∑\u{FE0F} 매출"] {
            assert!(!emoji_as_icon(copy), "{copy}");
        }
    }

    #[test]
    fn placeholder_copy_is_named_and_similar_words_are_not() {
        let frames = BTreeMap::new();
        for copy in ["Lorem ipsum dolor", "John Doe", "Acme", "TechCorp launch", "홍길동", "OO회사 소개"] {
            assert_eq!(codes(&pages(vec![text("a", copy, 12, "left")]), &frames), [TEXT_PLACEHOLDER], "{copy}");
        }
        assert!(codes(&pages(vec![text("a", "Acmeware", 12, "left")]), &frames).is_empty(), "a longer word is not the name");
    }

    #[test]
    fn slide_example_fields_are_blocking_even_inside_a_line() {
        for field in [
            "<presenter>", "<team>", "<date>", "<venue>", "<the user's churn report>", "<contact>",
            "<발표자>", "<팀>", "<날짜>", "<장소>", "<출처>", "<연락처>",
            "<presenter>, <team>", "<date> · <venue>", "Source: <the user's churn report>",
        ] {
            let deck = pages(vec![text("byline", &format!("Info · {field}."), 12, "left")]);
            let found = deck_quality_warnings(&deck);
            let fields: Vec<_> = found.iter().filter(|d| d.code == TEXT_PLACEHOLDER).collect();
            assert_eq!(fields.len(), 1, "{field}");
            assert_eq!(severity_of(fields[0]), QualitySeverity::Error);
        }
        for filled in [
            "x < 5", "a < b > c", "< 10%", "0 < p < 0.05", "<update>", "<teamwork>",
            "Kim, Research team", "2026-12-26 · 서울", "Source: churn report", "연락처 · kim@example.org",
        ] {
            assert!(!placeholder(filled), "{filled}");
        }
    }

    #[test]
    fn korean_placeholder_requires_a_word_boundary_or_known_particle() {
        for copy in ["홍길동", "홍길동은 발표자", "홍길동의 소개", "홍길동에게는", "홍길동님", "홍길동씨가", "홍길동께서", "OO회사에서도", "OO회사의 제품", "(홍길동)"] {
            assert!(placeholder(copy), "{copy}");
        }
        for copy in ["홍길동전", "홍길동전은 소설", "김홍길동", "OO회사원", "홍길동123"] {
            assert!(!placeholder(copy), "{copy}");
        }
    }

    /// Bug 10: the bracketed fields of the Canvas templates, compared one bracket at a time.
    #[test]
    fn template_fields_are_found_per_bracket_and_ordinary_brackets_pass() {
        assert_eq!(template_fields("[회사명] · [연락처]"), ["[회사명]", "[연락처]"]);
        assert_eq!(template_fields("새봄 · [연락처]"), ["[연락처]"], "a partial edit keeps the field left");
        assert!(template_fields("새봄 · hello@saebom.kr").is_empty());
        assert_eq!(template_fields("안녕하세요, [이름]님"), ["[이름]"], "the mobile greeting phrase");
        assert!(template_fields("안녕하세요, 민수님").is_empty());
        assert_eq!(template_fields("[날짜] , [시간]"), ["[날짜]", "[시간]"]);
        assert_eq!(template_fields("[활동 항목 1] | 3일 전"), ["[활동 항목 1]"]);
        // Spacing, line breaks, zero-width characters, bracket forms, NFD Hangul, dash variants and case are the same field.
        let nfd_company = "[\u{1112}\u{116C}\u{1109}\u{1161}\u{1106}\u{1167}\u{11BC}]";
        for copy in ["[ 회사명 ]", "[회사 명]", "［회사명］", "【회사명】", "〔회사명〕", "[회사\n명]", "[\u{200B}회사명]", "\t[회사명]\n", nfd_company] {
            assert_eq!(template_fields(copy), ["[회사명]"], "{copy:?}");
        }
        for copy in ["[YYYY.MM - YYYY.MM]", "[yyyy.mm—yyyy.mm]", "[YYYY.MM – YYYY.MM]"] {
            assert_eq!(template_fields(copy).len(), 1, "{copy:?}");
        }
        assert_eq!(template_fields("[[회사명]]"), ["[회사명]"], "a doubled bracket still holds the field");
        // A parenthesis right after a field does not hide it: Canvas draws a Markdown link literally.
        for copy in ["[회사명](주)", "[연락처](mailto:hi@saebom.kr)", "[회사명]( 주 )"] {
            assert_eq!(template_fields(copy).len(), 1, "{copy:?}");
        }
        // A field counts only as a whole piece. Bracketed labels before a value and fields named in a sentence are text.
        for copy in [
            "[일시] 12월 20일 [장소] 코엑스 3층",
            "[장소] 성수동 새봄홀",
            "[주최] 새봄재단",
            "[이메일] hello@saebom.kr",
            "입력란의 [이름]을 적으세요",
            "[날짜]와 [시간]을 정해 주세요",
            "[연락처] 02-123-4567 · [주소] 서울",
        ] {
            assert!(template_fields(copy).is_empty(), "{copy:?}");
        }
        // Ordinary brackets: references, units, tags, unclosed or empty brackets, a filled name, other words.
        for copy in ["효과가 확인되었다 [1]", "무게 [kg]", "[Beta] 출시", "[소개](https://saebom.kr)", "[회사명", "회사명]", "새봄", "[새봄] 소식", "[]", "[ ]", "[연락처 안내]", "[회사명은 새봄]", "[회사명] [연락처]"] {
            assert!(template_fields(copy).is_empty(), "{copy:?}");
        }
        // The login input hints are shown by a finished screen and are not fields.
        assert!(template_fields("[이메일 주소]").is_empty() && template_fields("[비밀번호]").is_empty());
        // Button labels count only as a whole text, an arrow or punctuation aside: in a sentence a bracketed button name is manual style.
        for copy in ["[시작하기]", " [ 시작하기 ] ", "[시작하기] →", "[시작하기]!", "→ [시작하기]"] {
            assert_eq!(template_fields(copy), ["[시작하기]"], "{copy:?}");
        }
        assert!(template_fields("[확인]을 누르세요").is_empty());
        assert!(template_fields("[시작하기] 버튼으로 계속합니다").is_empty());
    }

    /// A pathological 200,000-byte text is checked in linear time.
    #[test]
    fn template_fields_stay_linear_on_long_text() {
        let long = "[(".repeat(50_000) + &"[회사명](".repeat(10_000);
        assert!(long.len() >= 200_000);
        let started = std::time::Instant::now();
        let _ = template_fields(&long);
        let _ = template_fields(&"]".repeat(200_000));
        let _ = template_fields(&"[".repeat(200_000));
        assert!(started.elapsed() < std::time::Duration::from_secs(2), "{:?}", started.elapsed());
    }

    #[test]
    fn template_fields_are_one_canvas_placeholder_error_per_node() {
        let frames = BTreeMap::new();
        let found = design_quality_warnings(&pages(vec![text("footer", "[회사명] · [연락처]", 12, "left")]), &frames);
        let placeholders: Vec<&Diagnostic> = found.iter().filter(|d| d.code == TEXT_PLACEHOLDER).collect();
        assert_eq!(placeholders.len(), 1, "{found:?}");
        assert_eq!(placeholders[0].node_id.as_deref(), Some("footer"));
        assert_eq!(severity_of(placeholders[0]), QualitySeverity::Error);
        assert_eq!(placeholders[0].params.get("fields"), Some(&serde_json::json!(["[회사명]", "[연락처]"])));
        // A field and a known placeholder word in one text are still one finding.
        let both = design_quality_warnings(&pages(vec![text("a", "[이름] 홍길동", 12, "left")]), &frames);
        assert_eq!(both.iter().filter(|d| d.code == TEXT_PLACEHOLDER).count(), 1, "{both:?}");
        // A copy of a template node under another id is flagged on its own id.
        let copies = design_quality_warnings(&pages(vec![text("a", "[회사명]", 12, "left"), text("a-copy", "[회사명]", 12, "left")]), &frames);
        let ids: Vec<_> = copies.iter().filter(|d| d.code == TEXT_PLACEHOLDER).filter_map(|d| d.node_id.as_deref()).collect();
        assert_eq!(ids, ["a", "a-copy"]);
        // Faint text is still printed; hidden text is not.
        let mut faint = text("faint", "[회사명]", 12, "left");
        faint.style.opacity_milli = Some(200);
        let mut hidden = text("hidden", "[회사명]", 12, "left");
        hidden.ext.hidden = Some(true);
        let ids: Vec<String> =
            design_quality_warnings(&pages(vec![faint, hidden]), &frames).into_iter().filter(|d| d.code == TEXT_PLACEHOLDER).filter_map(|d| d.node_id).collect();
        assert_eq!(ids, ["faint"]);
        // Text on a shape counts; a group's text is not drawn.
        let mut shape = text("shape", "[연락처]", 12, "left");
        shape.kind = NodeKind::Rectangle;
        assert!(codes(&pages(vec![shape.clone()]), &frames).contains(&TEXT_PLACEHOLDER.to_owned()));
        shape.kind = NodeKind::Group;
        assert!(!codes(&pages(vec![shape]), &frames).contains(&TEXT_PLACEHOLDER.to_owned()));
        // A component page is a source left out of exports.
        let mut component = pages(vec![text("master", "[회사명]", 12, "left")]);
        component[0].role = Some(designllm_contracts::PageRole::Component);
        assert!(!codes(&component, &frames).contains(&TEXT_PLACEHOLDER.to_owned()));
        // Decks keep the old rule: a deck may name a field in brackets on purpose.
        assert!(!deck_quality_warnings(&pages(vec![text("a", "[회사명]", 12, "left")])).iter().any(|d| d.code == TEXT_PLACEHOLDER));
    }

    #[test]
    fn text_on_shapes_uses_every_text_rule_and_counts_as_closing_content() {
        let mut shape = text("shape", "홍길동", 40, "left");
        for kind in [NodeKind::Rectangle, NodeKind::Ellipse] {
            shape.kind = kind;
            assert!(codes(&pages(vec![shape.clone()]), &BTreeMap::new()).contains(&TEXT_PLACEHOLDER.to_owned()));
            shape.text = "🚀 Launch".into();
            assert!(codes(&pages(vec![shape.clone()]), &BTreeMap::new()).contains(&ICON_EMOJI.to_owned()));
            shape.text = "혁신적인 서비스".into();
            assert!(codes(&pages(vec![shape.clone(), text("body", "내용", 12, "left")]), &BTreeMap::new()).contains(&TEXT_VAGUE_WORDING.to_owned()));
            shape.text = "매출 10% 증가".into();
            let deck = pages(vec![text("end", "Thank you", 40, "left"), shape.clone()]);
            assert!(!deck_quality_warnings(&deck).iter().any(|d| d.code == SLIDE_PLAIN_CLOSING));
            shape.text = "홍길동".into();
        }
        let body = "First line\nSecond line\nThird line";
        let mut centered: Vec<Node> = (0..4).map(|i| text(&format!("t{i}"), if i == 0 { body } else { "Heading" }, 12, "center")).collect();
        for node in &mut centered { node.kind = NodeKind::Rectangle; }
        assert!(!codes(&pages(centered), &BTreeMap::new()).contains(&LAYOUT_ALL_CENTERED.to_owned()));
        let scaled: Vec<Node> = (10..17).map(|size| { let mut n = text(&format!("t{size}"), "Copy", size, "left"); n.kind = NodeKind::Ellipse; n }).collect();
        assert!(!codes(&pages(scaled), &BTreeMap::new()).contains(&TEXT_SIZE_SPREAD.to_owned()));
        shape.kind = NodeKind::Group;
        assert!(!codes(&pages(vec![shape]), &BTreeMap::new()).contains(&TEXT_PLACEHOLDER.to_owned()));
    }

    #[test]
    fn hidden_ancestors_exclude_descendants_from_page_and_closing_warnings() {
        let mut group = node("group", NodeKind::Group, "", Style::default());
        let mut inner = node("inner", NodeKind::Group, "", Style::default());
        inner.children = vec![text("placeholder", "홍길동", 12, "left"), text("closing", "감사합니다", 12, "left")];
        group.children.push(inner);
        group.ext.hidden = Some(true);
        let nothing_seen: Vec<String> = deck_quality_warnings(&pages(vec![group.clone()])).into_iter().map(|d| d.code).collect();
        assert_eq!(nothing_seen, [PAGE_EMPTY]);
        group.ext.hidden = Some(false);
        let found = deck_quality_warnings(&pages(vec![group.clone()]));
        assert!(found.iter().any(|d| d.code == TEXT_PLACEHOLDER && d.node_id.as_deref() == Some("placeholder")));
        group.children[0].children.remove(0);
        assert!(deck_quality_warnings(&pages(vec![group])).iter().any(|d| d.code == SLIDE_PLAIN_CLOSING));
    }

    #[test]
    fn fully_transparent_groups_exclude_descendants_from_slide_checks() {
        let mut group = node("group", NodeKind::Group, "", Style { opacity_milli: Some(0), ..Style::default() });
        group.children = vec![text("placeholder", "홍길동", 12, "left"), text("closing", "감사합니다", 12, "left")];
        let nothing_seen: Vec<String> = deck_quality_warnings(&pages(vec![group.clone()])).into_iter().map(|d| d.code).collect();
        assert_eq!(nothing_seen, [PAGE_EMPTY]);
        group.style.opacity_milli = Some(1000);
        assert!(deck_quality_warnings(&pages(vec![group])).iter().any(|d| d.code == TEXT_PLACEHOLDER));
    }

    #[test]
    fn group_opacity_does_not_change_a_childs_own_opacity() {
        // A partly transparent group leaves the child's own shadow check alone.
        let mut group = node("group", NodeKind::Group, "", Style { opacity_milli: Some(500), ..Style::default() });
        group.children.push(shadowed("child", 32, "#000000"));
        let found = design_quality_warnings(&pages(vec![group.clone()]), &BTreeMap::new());
        assert!(found.iter().any(|d| d.code == SHADOW_HEAVY && d.node_id.as_deref() == Some("child")));
        // A fully transparent group paints nothing, so its subtree is not checked (`MCP-05`).
        group.style.opacity_milli = Some(0);
        assert!(!design_quality_warnings(&pages(vec![group.clone()]), &BTreeMap::new()).iter().any(|d| d.code == SHADOW_HEAVY));
        group.style.opacity_milli = Some(1000);
        group.children[0].style.opacity_milli = Some(0);
        assert!(!design_quality_warnings(&pages(vec![group]), &BTreeMap::new()).iter().any(|d| d.code == SHADOW_HEAVY));
    }

    #[test]
    fn filler_title_must_be_short_and_uniquely_larger() {
        let frames = BTreeMap::new();
        let body = "Our seamless data\nSecond line\nThird line";
        let mut same = vec![text("first", body, 12, "left"), text("second", "Ordinary paragraph", 12, "left")];
        assert!(codes(&pages(same.clone()), &frames).is_empty());
        same.reverse();
        assert!(codes(&pages(same), &frames).is_empty());
        assert!(codes(&pages(vec![text("body", body, 30, "left"), text("other", "Copy", 12, "left")]), &frames).is_empty());
        assert!(codes(&pages(vec![text("only", "Revolutionize growth", 30, "left")]), &frames).is_empty());
        assert_eq!(codes(&pages(vec![text("title", "Revolutionize growth", 30, "left"), text("body", "Copy", 12, "left")]), &frames), [TEXT_VAGUE_WORDING]);
        assert_eq!(codes(&pages(vec![text("first", "cutting-edge", 12, "left"), text("second", "next-generation", 12, "left")]), &frames), [TEXT_VAGUE_WORDING]);
        // Ordinary single verbs (`unlock`, `leverage`, `elevate`) are no longer flagged.
        assert!(codes(&pages(vec![text("title", "Unlock financial leverage", 30, "left"), text("body", "Elevate care", 12, "left")]), &frames).is_empty());
    }

    #[test]
    fn button_labels_do_not_count_toward_centered_body_warning() {
        let body = "First line\nSecond line\nThird line\nFourth line";
        let mut nodes = vec![text("hero", body, 20, "center")];
        for i in 0..3 {
            let mut button = text(&format!("button{i}"), "Open", 12, "center");
            button.kind = if i == 0 { NodeKind::Ellipse } else { NodeKind::Rectangle };
            nodes.push(button);
        }
        assert!(!codes(&pages(nodes.clone()), &BTreeMap::new()).contains(&LAYOUT_ALL_CENTERED.to_owned()));
        for i in 0..3 { nodes.push(text(&format!("heading{i}"), "Heading", 12, "center")); }
        assert!(codes(&pages(nodes), &BTreeMap::new()).contains(&LAYOUT_ALL_CENTERED.to_owned()));
    }

    #[test]
    fn button_sizes_do_not_count_toward_type_scale() {
        let mut nodes: Vec<Node> = (10..16).map(|size| text(&format!("t{size}"), "Copy", size, "left")).collect();
        let mut button = text("button", "Open", 32, "center");
        button.kind = NodeKind::Rectangle;
        nodes.push(button);
        assert!(!codes(&pages(nodes.clone()), &BTreeMap::new()).contains(&TEXT_SIZE_SPREAD.to_owned()));
        nodes.push(text("seventh", "Copy", 32, "left"));
        assert!(codes(&pages(nodes), &BTreeMap::new()).contains(&TEXT_SIZE_SPREAD.to_owned()));
    }

    #[test]
    fn type_scale_rounding_handles_maximum_font_size() {
        let mut nodes: Vec<Node> = (10..16).map(|size| text(&format!("t{size}"), "Copy", size, "left")).collect();
        assert!(!codes(&pages(nodes.clone()), &BTreeMap::new()).contains(&TEXT_SIZE_SPREAD.to_owned()));
        let mut extreme = text("extreme", "Copy", 12, "left");
        extreme.style.font_size = i64::MAX;
        nodes.push(extreme);
        assert!(codes(&pages(nodes), &BTreeMap::new()).contains(&TEXT_SIZE_SPREAD.to_owned()));
    }

    #[test]
    fn filler_words_warn_from_two_on_a_page_or_from_one_in_the_title() {
        let frames = BTreeMap::new();
        let two_in_body = pages(vec![text("title", "Quarterly results", 28, "left"), text("a", "Our seamless next-generation platform", 12, "left")]);
        assert_eq!(codes(&two_in_body, &frames), [TEXT_VAGUE_WORDING]);
        let one_in_body = pages(vec![text("title", "Quarterly results", 28, "left"), text("a", "Our seamless workflow", 12, "left")]);
        assert!(codes(&one_in_body, &frames).is_empty(), "one filler word in the body is left alone");
        let one_in_title = pages(vec![text("title", "Cutting-edge analytics", 28, "left"), text("a", "Plain body copy", 12, "left")]);
        let found = design_quality_warnings(&one_in_title, &frames);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].node_id.as_deref(), Some("title"), "the title takes the warning");
        assert_eq!(codes(&pages(vec![text("a", "Our cutting edge product", 12, "left"), text("b", "혁신적인 원활한 서비스", 12, "left")]), &frames), [TEXT_VAGUE_WORDING]);
    }

    #[test]
    fn a_large_purple_or_indigo_gradient_is_the_default_look() {
        let mut frames = BTreeMap::new();
        let big = node("bg", NodeKind::Rectangle, "", purple("#7C3AED", "#4338CA"));
        frames.insert("bg".to_string(), rect(0, 0, 1920, 1080));
        assert_eq!(codes(&pages(vec![big]), &frames), [FILL_STOCK_GRADIENT, PAGE_EMPTY]);

        let small = node("chip", NodeKind::Rectangle, "", purple("#7C3AED", "#4338CA"));
        frames.insert("chip".to_string(), rect(0, 0, 300, 200));
        assert!(codes(&pages(vec![small]), &frames).is_empty(), "a small shape is not the background");

        let blue = node("bg", NodeKind::Rectangle, "", purple("#2563EB", "#1E3A8A"));
        frames.insert("bg".to_string(), rect(0, 0, 1920, 1080));
        assert_eq!(codes(&pages(vec![blue]), &frames), [PAGE_EMPTY], "blue stops are not purple");

        let grey = node("bg", NodeKind::Rectangle, "", purple("#6B6B80", "#707070"));
        assert_eq!(codes(&pages(vec![grey]), &frames), [PAGE_EMPTY], "greys have no purple hue");
    }

    #[test]
    fn gradient_requires_visible_purple_stops_after_node_opacity() {
        let frames = BTreeMap::from([("bg".to_owned(), rect(0, 0, 1920, 1080))]);
        for style in [purple("#8000FF00", "#4000FF00"), Style { opacity_milli: Some(0), ..purple("#7C3AED", "#4338CA") }, Style { opacity_milli: Some(1), ..purple("#8000FF01", "#4000FF01") }] {
            assert_eq!(codes(&pages(vec![node("bg", NodeKind::Rectangle, "", style)]), &frames), [PAGE_EMPTY]);
        }
        for style in [purple("#8000FF80", "#4000FF00"), Style { opacity_milli: Some(500), ..purple("#7C3AED", "#4338CA") }] {
            assert_eq!(codes(&pages(vec![node("bg", NodeKind::Rectangle, "", style)]), &frames), [FILL_STOCK_GRADIENT, PAGE_EMPTY]);
        }
        assert_eq!(codes(&pages(vec![node("bg", NodeKind::Rectangle, "", purple("#00FF0000", "#4338CA"))]), &frames), [PAGE_EMPTY]);
    }

    #[test]
    fn gradient_area_is_clipped_to_the_page() {
        let page = pages(Vec::new()).remove(0);
        assert!(!covers_page(rect(2000, 0, 1920, 1080), &page));
        assert!(!covers_page(rect(-1800, 0, 1920, 1080), &page));
        assert!(!covers_page(rect(0, 0, -1920, 1080), &page));
        assert!(covers_page(rect(-1440, 0, 1920, 1080), &page));
        assert!(!covers_page(rect(-1441, 0, 1920, 1080), &page));
        assert!(!covers_page(Rect { x: i64::MAX, y: 0, width: i64::MAX, height: i64::MAX }, &page));
    }

    #[test]
    fn deck_bounds_are_isolated_per_page_even_with_reused_node_ids() {
        let mut background = node("bg", NodeKind::Rectangle, "", purple("#7C3AED", "#4338CA"));
        background.bounds = rect(0, 0, 1920, 1080);
        let mut small = background.clone();
        small.bounds = rect(0, 0, 20, 20);
        let mut deck = pages(vec![background]);
        let mut other = pages(vec![small]).remove(0);
        other.id = "other".into();
        deck.push(other);
        assert_eq!(deck_quality_warnings(&deck).iter().filter(|d| d.code == FILL_STOCK_GRADIENT).count(), 1);
        deck.reverse();
        assert_eq!(deck_quality_warnings(&deck).iter().filter(|d| d.code == FILL_STOCK_GRADIENT).count(), 1);

        let mut row: Vec<Node> = (0..3).map(|i| {
            let mut card = shadowed(&format!("card{i}"), 16, "#000000");
            card.style.corner_radius = Some(px(16));
            card.bounds = rect(i * 100, 0, 80, 100);
            card
        }).collect();
        let mut stacked = row.clone();
        for card in &mut stacked { card.bounds.x = 0; }
        let mut deck = pages(std::mem::take(&mut row));
        let mut other = pages(stacked).remove(0);
        other.id = "other".into();
        deck.push(other);
        let taste = DesignQualityOptions { include_taste_advisories: true };
        assert_eq!(deck_quality_warnings_with_options(&deck, &BTreeMap::new(), taste).iter().filter(|d| d.code == LAYOUT_REPEATED_CARDS).count(), 1);
        deck.reverse();
        assert_eq!(deck_quality_warnings_with_options(&deck, &BTreeMap::new(), taste).iter().filter(|d| d.code == LAYOUT_REPEATED_CARDS).count(), 1);
    }

    #[test]
    fn only_drawable_shapes_get_gradient_and_shadow_warnings() {
        use designllm_contracts::{FillRule, PathCommand, PathSpec};
        let frames = BTreeMap::from([("item".to_owned(), rect(0, 0, 1920, 1080))]);
        let mut style = purple("#7C3AED", "#4338CA");
        style.shadows.push(Shadow { x: 0, y: 0, blur: px(40), spread: 0, color: "#000000".into(), direction_60000ths: None, distance_emu: None });
        for kind in [NodeKind::Rectangle, NodeKind::Ellipse] {
            let found = codes(&pages(vec![node("item", kind, "", style.clone())]), &frames);
            assert!(found.contains(&FILL_STOCK_GRADIENT.to_owned()));
            assert!(found.contains(&SHADOW_HEAVY.to_owned()));
        }
        for kind in [NodeKind::Group, NodeKind::Image, NodeKind::Video, NodeKind::Line, NodeKind::Text] {
            let found = codes(&pages(vec![node("item", kind, "", style.clone())]), &frames);
            assert!(!found.contains(&FILL_STOCK_GRADIENT.to_owned()), "{kind:?}");
            assert!(!found.contains(&SHADOW_HEAVY.to_owned()), "{kind:?}");
        }
        let mut path = node("item", NodeKind::Path, "", style);
        assert!(codes(&pages(vec![path.clone()]), &frames).is_empty());
        path.ext.path = Some(PathSpec { view_box: rect(0, 0, 1, 1), fill_rule: FillRule::Nonzero, commands: vec![PathCommand::MoveTo { x: 0, y: 0 }, PathCommand::LineTo { x: px(1), y: 0 }, PathCommand::Close] });
        let found = codes(&pages(vec![path]), &frames);
        assert!(!found.contains(&FILL_STOCK_GRADIENT.to_owned()));
        assert!(!found.contains(&SHADOW_HEAVY.to_owned()));
    }

    #[test]
    fn a_heavy_shadow_is_wide_and_strong() {
        let frames = BTreeMap::new();
        assert_eq!(codes(&pages(vec![shadowed("a", 32, "#000000")]), &frames), [SHADOW_HEAVY]);
        assert!(codes(&pages(vec![shadowed("a", 31, "#000000")]), &frames).is_empty(), "31 px is not heavy");
        assert!(codes(&pages(vec![shadowed("a", 40, "#0F172A1A")]), &frames).is_empty(), "a 0.10 alpha shadow is light");
        let faded = node(
            "a",
            NodeKind::Rectangle,
            "",
            Style {
                shadows: vec![Shadow { x: 0, y: 0, blur: px(40), spread: 0, color: "#00000080".into(), direction_60000ths: None, distance_emu: None }],
                opacity_milli: Some(400),
                ..Style::default()
            },
        );
        assert!(codes(&pages(vec![faded]), &frames).is_empty(), "alpha 0.5 at node opacity 0.4 is 0.2, below 0.25");
    }

    #[test]
    fn a_row_of_three_identical_shadowed_cards_is_the_uniform_card_pattern() {
        let mut frames = BTreeMap::new();
        let cards: Vec<Node> = (0..3)
            .map(|i| {
                let mut card = shadowed(&format!("card{i}"), 16, "#0F172A1A");
                card.style.corner_radius = Some(px(16));
                frames.insert(card.id.clone(), rect(100 + i * 250, 300, 200, 120));
                card
            })
            .collect();
        assert!(codes(&pages(cards.clone()), &frames).is_empty(), "opt-in by default");
        let found = design_quality_warnings_with_options(&pages(cards.clone()), &frames, DesignQualityOptions { include_taste_advisories: true });
        assert_eq!(found.iter().map(|d| d.code.as_str()).collect::<Vec<_>>(), [LAYOUT_REPEATED_CARDS]);
        assert_eq!(found[0].node_id.as_deref(), Some("card0"));

        assert!(codes_with_taste(&pages(cards[..2].to_vec()), &frames).is_empty(), "two cards are not a pattern");

        let mut round = cards.clone();
        for card in round.iter_mut() {
            card.style.corner_radius = Some(px(40));
        }
        assert!(codes_with_taste(&pages(round), &frames).is_empty(), "a radius outside 12 to 24 px is not a card");

        let stacked = cards.clone();
        for (i, card) in stacked.iter().enumerate() {
            frames.insert(card.id.clone(), rect(100 + i as i64 * 250, 300 + i as i64 * 200, 200, 120));
        }
        assert!(codes_with_taste(&pages(stacked), &frames).is_empty(), "cards on different rows are not one row");
    }

    #[test]
    fn card_rows_require_three_non_overlapping_positions() {
        let mut frames = BTreeMap::new();
        let cards: Vec<Node> = (0..3).map(|i| {
            let mut card = shadowed(&format!("card{i}"), 16, "#000000");
            card.style.corner_radius = Some(px(16));
            frames.insert(card.id.clone(), rect([0, 100, 100][i], 0, 80, 120));
            card
        }).collect();
        assert!(codes_with_taste(&pages(cards.clone()), &frames).is_empty());
        frames.insert("card2".into(), rect(150, 0, 80, 120));
        assert!(codes_with_taste(&pages(cards.clone()), &frames).is_empty());
        frames.insert("card2".into(), rect(200, 0, 80, 120));
        assert_eq!(codes_with_taste(&pages(cards), &frames), [LAYOUT_REPEATED_CARDS]);
    }

    #[test]
    fn invisible_shadows_do_not_form_a_card_row() {
        let mut frames = BTreeMap::new();
        let mut cards: Vec<Node> = (0..3).map(|i| {
            let mut card = shadowed(&format!("card{i}"), 16, "#00000000");
            card.style.corner_radius = Some(px(16));
            frames.insert(card.id.clone(), rect(i * 100, 0, 80, 100));
            card
        }).collect();
        assert!(codes_with_taste(&pages(cards.clone()), &frames).is_empty());
        for card in &mut cards { card.style.shadows[0].color = "#000000".into(); card.style.opacity_milli = Some(0); }
        assert_eq!(codes_with_taste(&pages(cards.clone()), &frames), [PAGE_EMPTY]);
        for card in &mut cards { card.style.opacity_milli = Some(1000); }
        assert_eq!(codes_with_taste(&pages(cards), &frames), [LAYOUT_REPEATED_CARDS]);
    }

    #[test]
    fn card_shadows_require_effective_opacity_at_least_two_percent() {
        let mut frames = BTreeMap::new();
        let mut cards: Vec<Node> = (0..3).map(|i| {
            let mut card = shadowed(&format!("card{i}"), 16, "#000000");
            card.style.corner_radius = Some(px(16));
            card.style.opacity_milli = Some(19);
            frames.insert(card.id.clone(), rect(i * 100, 0, 80, 100));
            card
        }).collect();
        assert!(!codes_with_taste(&pages(cards.clone()), &frames).contains(&LAYOUT_REPEATED_CARDS.to_owned()));
        for card in &mut cards { card.style.opacity_milli = Some(20); }
        assert!(codes_with_taste(&pages(cards.clone()), &frames).contains(&LAYOUT_REPEATED_CARDS.to_owned()));
        for card in &mut cards { card.style.opacity_milli = Some(1000); card.style.shadows[0].color = "#00000005".into(); }
        assert!(!codes_with_taste(&pages(cards), &frames).contains(&LAYOUT_REPEATED_CARDS.to_owned()));
    }

    #[test]
    fn one_outlier_before_a_card_row_does_not_hide_it() {
        let mut frames = BTreeMap::new();
        let cards: Vec<Node> = (0..4).map(|i| {
            let mut card = shadowed(&format!("card{i}"), 16, "#000000");
            card.style.corner_radius = Some(px(16));
            let mut frame = rect(i * 100, 0, 50, 100);
            if i > 0 { frame.y = px(1) + px(1) / 2; }
            frames.insert(card.id.clone(), frame);
            card
        }).collect();
        assert_eq!(codes_with_taste(&pages(cards.clone()), &frames), [LAYOUT_REPEATED_CARDS]);
        assert!(codes_with_taste(&pages(cards[..3].to_vec()), &frames).is_empty());
    }

    #[test]
    fn five_thousand_cards_on_separate_rows_and_a_large_page_with_a_row() {
        let mut frames = BTreeMap::new();
        let mut cards: Vec<Node> = (0..5000).map(|i| {
            let mut card = shadowed(&format!("card{i}"), 16, "#000000");
            card.style.corner_radius = Some(px(16));
            frames.insert(card.id.clone(), rect(0, i * 10, 80, 100));
            card
        }).collect();
        assert!(codes_with_taste(&pages(cards.clone()), &frames).is_empty());
        for (i, card) in cards.iter().take(3).enumerate() {
            frames.insert(card.id.clone(), rect(i as i64 * 100, 0, 80, 100));
        }
        assert_eq!(codes_with_taste(&pages(std::mem::take(&mut cards)), &frames), [LAYOUT_REPEATED_CARDS]);
    }

    #[test]
    fn four_centred_text_nodes_with_a_body_paragraph_are_the_all_centred_pattern() {
        let frames = BTreeMap::new();
        let body = "Our team builds tools for designers who need to ship pages every week without losing the details that make a layout their own, and this paragraph is long enough to count as body copy.";
        let headings: Vec<Node> = (0..3).map(|i| text(&format!("h{i}"), "Heading", 12, "center")).collect();
        assert!(codes(&pages(headings.clone()), &frames).is_empty(), "short centred headings alone are not the pattern");
        let mut with_body = headings.clone();
        with_body.push(text("body", body, 12, "center"));
        assert_eq!(codes(&pages(with_body.clone()), &frames), [LAYOUT_ALL_CENTERED]);
        let mut one_left = with_body.clone();
        one_left[0].style.align = "left".into();
        assert!(codes(&pages(one_left), &frames).is_empty(), "one node that is not centred breaks the pattern");
        // Concise 6-line centered invitation / poster rhythm is exempt.
        let three_lines = text("lines", "Saturday, Oct 18\n7:00 PM\nSeoul Arts Center", 12, "center");
        let mut invitation = headings.clone();
        invitation.push(three_lines);
        assert!(codes(&pages(invitation), &frames).is_empty(), "concise <=6-line centered poster/invitation is exempt");
        // > 6 total lines with centered body copy still warns.
        let four_lines = text("lines", "First line\nSecond line\nThird line\nFourth line", 12, "center");
        let mut with_lines = headings.clone();
        with_lines.push(four_lines);
        assert_eq!(codes(&pages(with_lines), &frames), [LAYOUT_ALL_CENTERED], "dense centered copy (>6 total lines) warns");
        let mut with_empty = with_body;
        with_empty.push(text("empty", "  ", 12, "left"));
        assert_eq!(codes(&pages(with_empty), &frames), [LAYOUT_ALL_CENTERED], "an empty text box does not count");
    }

    #[test]
    fn seven_text_sizes_on_a_page_are_too_many_and_sizes_round_to_whole_points() {
        let frames = BTreeMap::new();
        let sizes = [10, 12, 14, 16, 18, 24, 32];
        let seven: Vec<Node> = sizes.iter().enumerate().map(|(i, size)| text(&format!("t{i}"), "Copy", *size, "left")).collect();
        assert_eq!(codes(&pages(seven.clone()), &frames), [TEXT_SIZE_SPREAD]);
        assert!(codes(&pages(seven[..6].to_vec()), &frames).is_empty(), "six sizes are not too many");
        let mut near = seven[..6].to_vec();
        // 0.2 pt is 2 540 EMU: 12.2 pt and 11.8 pt round to the same whole point as 12 pt.
        near.push(Node { style: Style { font_size: 12 * EMU_PER_PT + 2_540, ..Style::default() }, ..text("a", "Copy", 12, "left") });
        near.push(Node { style: Style { font_size: 12 * EMU_PER_PT - 2_540, ..Style::default() }, ..text("b", "Copy", 12, "left") });
        assert!(codes(&pages(near), &frames).is_empty(), "12.2 pt and 11.8 pt round to 12 pt, so the page keeps six sizes");
    }

    #[test]
    fn a_closing_last_page_is_the_generic_closing_of_a_deck() {
        let mut deck = pages(vec![text("hero", "Quarterly results", 40, "left")]);
        deck.push(Page { id: "last".into(), size: Size { width: px(1920), height: px(1080) }, nodes: vec![text("end", "Thank you!", 40, "center")], notes: String::new(), name: None, role: None });
        let found = deck_quality_warnings(&deck);
        let closing = found.iter().find(|d| d.code == SLIDE_PLAIN_CLOSING).expect("the closing warning");
        assert_eq!(closing.node_id.as_deref(), Some("end"));
        assert!(!closing.blocking);

        for line in ["감사합니다", "Q&A", "질문", "thank you"] {
            deck[1].nodes = vec![text("end", line, 40, "center")];
            assert!(deck_quality_warnings(&deck).iter().any(|d| d.code == SLIDE_PLAIN_CLOSING), "{line}");
        }
        deck[1].nodes = vec![text("end", "Thank you, Ana Kim", 40, "center")];
        assert!(!deck_quality_warnings(&deck).iter().any(|d| d.code == SLIDE_PLAIN_CLOSING), "a name after the line is content");
        deck[1].nodes = vec![text("end", "Thank you", 40, "center"), text("more", "Ask us about the Q3 plan", 20, "left")];
        assert!(!deck_quality_warnings(&deck).iter().any(|d| d.code == SLIDE_PLAIN_CLOSING), "other text on the last page is content");
        deck[1].nodes = vec![node("picture", NodeKind::Image, "", Style::default())];
        assert!(!deck_quality_warnings(&deck).iter().any(|d| d.code == SLIDE_PLAIN_CLOSING), "a last page with no text is not a closing line");
        deck[1].nodes = vec![text("end", "Thank you", 40, "center")];
        deck[0].nodes = vec![text("only", "Thank you", 40, "center")];
        assert_eq!(deck_quality_warnings(&deck).iter().filter(|d| d.code == SLIDE_PLAIN_CLOSING).count(), 1, "only the last page is judged");
    }

    fn slide(id: &str, nodes: Vec<Node>) -> Page {
        Page { id: id.into(), size: Size { width: px(1920), height: px(1080) }, nodes, notes: String::new(), name: None, role: None }
    }

    fn deck_codes(deck: &[Page], code: &str) -> Vec<Diagnostic> {
        deck_quality_warnings(deck).into_iter().filter(|d| d.code == code).collect()
    }

    #[test]
    fn a_slide_with_a_wall_of_text_is_dense() {
        let title = || text("title", "Churn fell after onboarding calls", 28, "left");
        let words = |n: usize| vec!["word"; n].join(" ");
        let found = deck_codes(&[slide("s", vec![title(), text("body", &words(61), 20, "left")])], SLIDE_TEXT_DENSE);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].node_id.as_deref(), Some("body"));
        assert!(!found[0].blocking);
        assert!(deck_codes(&[slide("s", vec![title(), text("body", &words(60), 20, "left")])], SLIDE_TEXT_DENSE).is_empty(), "60 words fit");
        let split = vec![title(), text("a", &words(35), 20, "left"), text("b", &words(30), 18, "left")];
        assert_eq!(deck_codes(&[slide("s", split)], SLIDE_TEXT_DENSE).len(), 1, "words of every box outside the title add up");
        // The title's own words are not body text.
        let long_title = vec![text("title", &words(20), 28, "left"), text("body", &words(50), 20, "left")];
        assert!(deck_codes(&[slide("s", long_title)], SLIDE_TEXT_DENSE).is_empty());
        let lines = (1..=7).map(|n| format!("Point {n}")).collect::<Vec<_>>().join("\n");
        let wall = deck_codes(&[slide("s", vec![title(), text("points", &lines, 20, "left")])], SLIDE_TEXT_DENSE);
        assert_eq!(wall.len(), 1, "seven lines of points are a wall");
        let six = (1..=6).map(|n| format!("Point {n}")).collect::<Vec<_>>().join("\n\n");
        assert!(deck_codes(&[slide("s", vec![title(), text("points", &six, 20, "left")])], SLIDE_TEXT_DENSE).is_empty(), "blank lines are not points");
        assert!(design_quality_warnings(&[slide("s", vec![title(), text("body", &words(80), 20, "left")])], &BTreeMap::new()).is_empty(), "a Canvas page is not a slide");
    }

    #[test]
    fn a_deck_of_topic_titles_asks_for_claims() {
        let titled = |id: &str, heading: &str| slide(id, vec![text(&format!("{id}.title"), heading, 28, "left"), text(&format!("{id}.body"), "Point", 20, "left")]);
        let cover = titled("cover", "Onboarding review");
        let end = titled("end", "Next steps");
        let topics = vec![cover.clone(), titled("a", "Background"), titled("b", "시장 현황"), titled("c", "Results"), titled("d", "Churn fell 13 points in Q4"), end.clone()];
        let found = deck_codes(&topics, SLIDE_TOPIC_TITLES);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].node_id.as_deref(), Some("a.title"));
        assert!(found[0].message.contains("3 of 4"), "{}", found[0].message);

        let claims = vec![cover.clone(), titled("a", "Background"), titled("b", "시장 현황"), titled("c", "First-week churn drives most losses"),
            titled("d", "Calls cut churn in every quarter"), titled("e", "Results"), titled("f", "Calls pay back within two months"), end.clone()];
        assert!(deck_codes(&claims, SLIDE_TOPIC_TITLES).is_empty(), "three topics among six content slides are not more than half");
        let two = vec![cover.clone(), titled("a", "Background"), titled("b", "Results"), end.clone()];
        assert!(deck_codes(&two, SLIDE_TOPIC_TITLES).is_empty(), "two topic titles are not a pattern");
        let numbers = vec![cover, titled("a", "Q3 2025"), titled("b", "Revenue 23%"), titled("c", "Churn 18%"), end];
        assert!(deck_codes(&numbers, SLIDE_TOPIC_TITLES).is_empty(), "a title with a number states a value");
    }

    #[test]
    fn a_deck_reads_the_node_bounds_for_its_card_rows() {
        let mut cards: Vec<Node> = (0..3).map(|i| shadowed(&format!("card{i}"), 16, "#0F172A1A")).collect();
        for (i, card) in cards.iter_mut().enumerate() {
            card.bounds = rect(100 + i as i64 * 250, 300, 200, 120);
            card.style.corner_radius = Some(px(16));
        }
        assert!(deck_quality_warnings(&pages(cards.clone())).is_empty(), "opt-in by default");
        let found = deck_quality_warnings_with_options(&pages(cards), &BTreeMap::new(), DesignQualityOptions { include_taste_advisories: true });
        assert_eq!(found.iter().map(|d| d.code.as_str()).collect::<Vec<_>>(), [LAYOUT_REPEATED_CARDS]);
    }

    #[test]
    fn stock_default_colours_and_navy_surfaces_are_reported_once_per_node() {
        let frames = BTreeMap::from([("card".into(), rect(0, 0, 400, 300)), ("dot".into(), rect(0, 0, 12, 12))]);
        let fill = |id: &str, color: &str| node(id, NodeKind::Rectangle, "", Style { fill: color.into(), ..Style::default() });
        let has = |nodes: Vec<Node>| codes_with_taste(&pages(nodes), &frames).iter().filter(|code| *code == COLOR_STOCK_DEFAULT).count();
        assert!(codes(&pages(vec![fill("card", "#2563EB")]), &frames).is_empty(), "COLOR_STOCK_DEFAULT is opt-in by default");
        for stock in ["#2563EB", "#2664EA", "#4F46E5", "#10B981", "#EF4444", "#1A73E8", "#10A37F", "#DBEAFE"] {
            assert_eq!(has(vec![fill("card", stock)]), 1, "{stock} is a stock colour");
        }
        for navy_fill in ["#0F172A", "#1E293B", "#172033"] {
            assert_eq!(has(vec![fill("card", navy_fill)]), 1, "{navy_fill} is a navy surface");
            assert_eq!(has(vec![fill("dot", navy_fill)]), 0, "a 12 px navy dot is no surface");
        }
        for own in ["#FFFFFF", "#18181B", "#2B2B2B", "#B4532A", "#E8E4DA", "#5B6B4E", "#2E5E7E00"] {
            assert_eq!(has(vec![fill("card", own)]), 0, "{own} is not a stock colour");
        }
        let faded = node("card", NodeKind::Rectangle, "", Style { fill: "#2563EB".into(), opacity_milli: Some(300), ..Style::default() });
        assert_eq!(has(vec![faded]), 0, "a faint fill does not count");
        let label = node("label", NodeKind::Text, "Sign in", Style { color: "#2563EB".into(), ..Style::default() });
        assert_eq!(has(vec![label]), 1, "stock text colour");
        let ink = node("label", NodeKind::Text, "Sign in", Style { color: "#0F172A".into(), ..Style::default() });
        assert_eq!(has(vec![ink]), 0, "navy is judged on surfaces, not on text");
        let both = node("card", NodeKind::Rectangle, "Go", Style { fill: "#2563EB".into(), color: "#EF4444".into(), ..Style::default() });
        assert_eq!(has(vec![both]), 1, "one warning per node");
        assert_eq!(has(vec![node("card", NodeKind::Rectangle, "", purple("#2563EB", "#1E3A8A"))]), 0, "gradients are FILL_STOCK_GRADIENT's");
        assert_eq!(stock_color("#2563EB"), Some("Tailwind blue-600"));
        assert!(navy("#0F172A") && !navy("#000000") && !navy("#000001") && !navy("#18181B") && !navy("#2E5E7E"));
    }

    #[test]
    fn a_coloured_bar_along_the_top_or_left_edge_of_a_box_is_an_accent_bar_and_rules_and_progress_bars_are_not() {
        let filled = |id: &str, fill: &str| node(id, NodeKind::Rectangle, "", Style { fill: fill.into(), ..Style::default() });
        let card = || filled("card", "#FFFFFF");
        let bar = || filled("bar", "#B4532A");
        let found = |nodes: Vec<Node>, frames: Vec<(&str, Rect)>| {
            let frames: BTreeMap<String, Rect> = frames.into_iter().map(|(id, r)| (id.to_owned(), r)).collect();
            codes(&pages(nodes), &frames).iter().filter(|code| *code == ACCENT_BAR).count()
        };
        // A 4 px stripe inside the top edge, across the card, and one against the left edge.
        assert_eq!(found(vec![card(), bar()], vec![("card", rect(100, 100, 400, 240)), ("bar", rect(100, 100, 400, 4))]), 1, "top stripe");
        assert_eq!(found(vec![card(), bar()], vec![("card", rect(100, 100, 400, 240)), ("bar", rect(96, 100, 4, 240))]), 1, "left stripe outside");
        let thick = node("bar", NodeKind::Line, "", Style { stroke: "#2F5D62".into(), stroke_width: px(4), ..Style::default() });
        assert_eq!(found(vec![card(), thick], vec![("card", rect(100, 100, 400, 240)), ("bar", rect(102, 100, 0, 240))]), 1, "a thick coloured line");
        // Not bars: a grey rule, a short tick, a stripe away from any box, a progress bar in its track, a coloured block.
        assert_eq!(found(vec![card(), filled("bar", "#BDBDBD")], vec![("card", rect(100, 100, 400, 240)), ("bar", rect(100, 100, 400, 2))]), 0, "grey rule");
        assert_eq!(found(vec![card(), bar()], vec![("card", rect(100, 100, 400, 240)), ("bar", rect(100, 100, 40, 4))]), 0, "short tick");
        assert_eq!(found(vec![card(), bar()], vec![("card", rect(100, 100, 400, 240)), ("bar", rect(100, 400, 400, 4))]), 0, "away from the box");
        assert_eq!(found(vec![filled("card", "#EEEEEE"), bar()], vec![("card", rect(100, 100, 400, 6)), ("bar", rect(100, 100, 200, 6))]), 0, "progress bar");
        assert_eq!(found(vec![card(), bar()], vec![("card", rect(100, 100, 400, 240)), ("bar", rect(100, 100, 400, 40))]), 0, "a header block is no stripe");
        // Paint order: a stripe drawn before an opaque card that covers it is hidden; one beside the card still shows.
        assert_eq!(found(vec![bar(), card()], vec![("card", rect(100, 100, 400, 240)), ("bar", rect(100, 100, 400, 4))]), 0, "covered by the card");
        assert_eq!(found(vec![bar(), card()], vec![("card", rect(100, 100, 400, 240)), ("bar", rect(96, 100, 4, 240))]), 1, "beside the card, drawn first");
        assert_eq!(found(vec![bar(), filled("card", "#FFFFFF80")], vec![("card", rect(100, 100, 400, 240)), ("bar", rect(100, 100, 400, 4))]), 1, "a see-through card does not hide it");
        // A line's stroke counts: an 8 px line centred 4 px left of the card paints right up to its edge.
        let wide = node("bar", NodeKind::Line, "", Style { stroke: "#2F5D62".into(), stroke_width: px(8), ..Style::default() });
        assert_eq!(found(vec![card(), wide], vec![("card", rect(100, 100, 400, 240)), ("bar", rect(96, 100, 0, 240))]), 1, "stroke band touches the edge");
        // Card A, the stripe, then an opaque card B over both: hidden, whichever card the search meets first.
        let cover = || filled("cover", "#FFFFFF");
        assert_eq!(found(vec![card(), bar(), cover()], vec![("card", rect(100, 100, 400, 240)), ("bar", rect(100, 100, 400, 4)), ("cover", rect(90, 90, 420, 260))]), 0, "covered by a later card");
        // An 8 px line centred on the top edge straddles it.
        let straddle = node("bar", NodeKind::Line, "", Style { stroke: "#2F5D62".into(), stroke_width: px(8), ..Style::default() });
        assert_eq!(found(vec![card(), straddle], vec![("card", rect(100, 100, 400, 240)), ("bar", rect(100, 100, 400, 0))]), 1, "a stroke centred on the edge");
        // A stripe 3 px inside the edge is not on it.
        assert_eq!(found(vec![card(), bar()], vec![("card", rect(100, 100, 400, 240)), ("bar", rect(100, 103, 400, 4))]), 0, "inside, off the edge");
        // An opaque gradient cover hides the stripe; a rounded cover whose corner the stripe reaches does not.
        let stops = vec![designllm_contracts::GradientStop { pos_milli: 0, color: "#FFFFFF".into() }, designllm_contracts::GradientStop { pos_milli: 1000, color: "#F2EFE9".into() }];
        let graded = node("cover", NodeKind::Rectangle, "", Style { gradient: Some(designllm_contracts::Gradient { angle_millideg: 0, stops }), ..Style::default() });
        assert_eq!(found(vec![card(), bar(), graded], vec![("card", rect(100, 100, 400, 240)), ("bar", rect(100, 100, 400, 4)), ("cover", rect(90, 90, 420, 260))]), 0, "opaque gradient cover");
        let rounded = node("cover", NodeKind::Rectangle, "", Style { fill: "#FFFFFF".into(), corner_radius: Some(px(16)), ..Style::default() });
        // The stripe's corners lie within the cover's 16 px arcs (8.5 px from their centres): hidden.
        assert_eq!(found(vec![card(), bar(), rounded], vec![("card", rect(100, 100, 400, 240)), ("bar", rect(100, 100, 400, 4)), ("cover", rect(90, 90, 420, 260))]), 0, "within the rounded corners");
        // A cover whose rounded corner starts where the stripe does leaves the stripe's corner showing.
        let rounded = node("cover", NodeKind::Rectangle, "", Style { fill: "#FFFFFF".into(), corner_radius: Some(px(16)), ..Style::default() });
        assert_eq!(found(vec![card(), bar(), rounded], vec![("card", rect(100, 100, 400, 240)), ("bar", rect(100, 100, 400, 4)), ("cover", rect(100, 100, 400, 260))]), 1, "seen through a rounded corner");
        // A cover over the stripe's fill leaves its 4 px outline showing 2 px above the cover.
        let outlined = node("bar", NodeKind::Rectangle, "", Style { fill: "#B4532A".into(), stroke: "#B4532A".into(), stroke_width: px(4), ..Style::default() });
        assert_eq!(found(vec![card(), outlined, cover()], vec![("card", rect(100, 100, 400, 240)), ("bar", rect(100, 100, 400, 4)), ("cover", rect(100, 100, 400, 260))]), 1, "the outline shows above the cover");
        // A stripe along the straight part of a rounded cover's top edge is hidden.
        let rounded = node("cover", NodeKind::Rectangle, "", Style { fill: "#FFFFFF".into(), corner_radius: Some(px(16)), ..Style::default() });
        assert_eq!(found(vec![card(), bar(), rounded], vec![("card", rect(120, 100, 240, 240)), ("bar", rect(120, 100, 240, 4)), ("cover", rect(100, 100, 280, 260))]), 0, "under the straight part of a rounded cover");
        // Bottom tab indicator, table header underline, and partial bottom progress bar are exempt.
        assert_eq!(found(vec![card(), bar()], vec![("card", rect(100, 100, 120, 44)), ("bar", rect(100, 141, 120, 3))]), 0, "bottom tab indicator");
        assert_eq!(found(vec![card(), bar()], vec![("card", rect(100, 100, 800, 48)), ("bar", rect(100, 145, 800, 3))]), 0, "table header underline");
        assert_eq!(found(vec![card(), bar()], vec![("card", rect(100, 100, 400, 120)), ("bar", rect(100, 216, 260, 4))]), 0, "partial bottom progress bar");
        // The full-width bottom and right edges of a real card count too.
        assert_eq!(found(vec![card(), bar()], vec![("card", rect(100, 100, 400, 240)), ("bar", rect(100, 336, 400, 4))]), 1, "bottom stripe");
        assert_eq!(found(vec![card(), bar()], vec![("card", rect(100, 100, 400, 240)), ("bar", rect(496, 100, 4, 240))]), 1, "right stripe");
        let message = design_quality_warnings(&pages(vec![card(), bar()]), &BTreeMap::from([("card".into(), rect(100, 100, 400, 240)), ("bar".into(), rect(496, 100, 4, 240))]));
        assert!(message.iter().any(|d| d.code == ACCENT_BAR && d.message.contains("right edge")), "{message:?}");
    }

    fn with_shadow(id: &str, x: i64, y: i64, blur: i64, color: &str) -> Node {
        node(id, NodeKind::Rectangle, "", Style { fill: "#FFFFFF".into(), stroke_width: 0, shadows: vec![Shadow { x: px(x), y: px(y), blur: px(blur), spread: 0, color: color.into(), direction_60000ths: None, distance_emu: None }], ..Style::default() })
    }

    fn count(nodes: Vec<Node>, frames: Vec<(&str, Rect)>, code: &str) -> usize {
        let frames: BTreeMap<String, Rect> = frames.into_iter().map(|(id, r)| (id.to_owned(), r)).collect();
        codes(&pages(nodes), &frames).iter().filter(|found| *found == code).count()
    }

    fn count_with_taste(nodes: Vec<Node>, frames: Vec<(&str, Rect)>, code: &str) -> usize {
        let frames: BTreeMap<String, Rect> = frames.into_iter().map(|(id, r)| (id.to_owned(), r)).collect();
        codes_with_taste(&pages(nodes), &frames).iter().filter(|found| *found == code).count()
    }

    #[test]
    fn a_hard_offset_block_shadow_and_a_coloured_glow_are_costume_and_a_soft_offset_shadow_is_not() {
        let at = || vec![("card", rect(100, 100, 300, 200))];
        assert_eq!(count(vec![with_shadow("card", 4, 4, 0, "#1C1C1C")], at(), SHADOW_HARD_OFFSET), 0, "SHADOW_HARD_OFFSET is opt-in by default");
        assert_eq!(count_with_taste(vec![with_shadow("card", 4, 4, 0, "#1C1C1C")], at(), SHADOW_HARD_OFFSET), 1, "zero blur at 4 px");
        assert_eq!(count_with_taste(vec![with_shadow("card", 0, 6, 0, "#1C1C1CFF")], at(), SHADOW_HARD_OFFSET), 1, "straight down");
        assert_eq!(count_with_taste(vec![with_shadow("card", 1, 1, 0, "#1C1C1C")], at(), SHADOW_HARD_OFFSET), 0, "a 1 px hairline offset");
        assert_eq!(count_with_taste(vec![with_shadow("card", 4, 4, 0, "#1C1C1C20")], at(), SHADOW_HARD_OFFSET), 0, "too faint");
        assert_eq!(count_with_taste(vec![with_shadow("card", 0, 4, 12, "#1C1C1C33")], at(), SHADOW_HARD_OFFSET), 0, "a soft drop shadow");
        assert_eq!(count(vec![with_shadow("card", 0, 0, 24, "#B4532A80")], at(), SHADOW_GLOW), 1, "a coloured halo");
        assert_eq!(count(vec![with_shadow("card", 0, 0, 24, "#1C1C1C40")], at(), SHADOW_GLOW), 0, "a grey halo has no colour");
        assert_eq!(count(vec![with_shadow("card", 0, 4, 24, "#B4532A80")], at(), SHADOW_GLOW), 0, "a coloured shadow with an offset");
        assert_eq!(count(vec![with_shadow("card", 0, 0, 24, "#B4532A10")], at(), SHADOW_GLOW), 0, "too faint");
    }

    #[test]
    fn an_outline_under_a_wide_soft_shadow_is_a_ghost_card() {
        let outlined = |stroke_px: i64, blur: i64| {
            let mut card = with_shadow("card", 0, 8, blur, "#1C1C1C1A");
            card.style.stroke = "#E5E5E5".into();
            card.style.stroke_width = px(stroke_px);
            card
        };
        let at = || vec![("card", rect(100, 100, 300, 200))];
        assert_eq!(count(vec![outlined(1, 24)], at(), CARD_GHOST), 1, "1 px border under a 24 px shadow");
        assert_eq!(count(vec![outlined(1, 8)], at(), CARD_GHOST), 0, "a tight shadow");
        assert_eq!(count(vec![outlined(4, 24)], at(), CARD_GHOST), 0, "a heavy frame is not a hairline");
        assert_eq!(count(vec![with_shadow("card", 0, 8, 24, "#1C1C1C1A")], at(), CARD_GHOST), 0, "shadow only");
    }

    #[test]
    fn a_shadowed_card_inside_a_shadowed_card_is_nested() {
        let card = |id: &str| with_shadow(id, 0, 4, 12, "#1C1C1C26");
        assert_eq!(count(vec![card("outer"), card("inner")], vec![("outer", rect(100, 100, 600, 400)), ("inner", rect(140, 140, 200, 120))], CARD_NESTED), 1);
        assert_eq!(count(vec![card("outer"), card("inner")], vec![("outer", rect(100, 100, 600, 400)), ("inner", rect(800, 140, 200, 120))], CARD_NESTED), 0, "side by side");
        let flat = node("inner", NodeKind::Rectangle, "", Style { fill: "#F2F2F2".into(), ..Style::default() });
        assert_eq!(count(vec![card("outer"), flat], vec![("outer", rect(100, 100, 600, 400)), ("inner", rect(140, 140, 200, 120))], CARD_NESTED), 0, "a flat tint inside a card");
        assert_eq!(count(vec![card("inner"), card("outer")], vec![("outer", rect(100, 100, 600, 400)), ("inner", rect(140, 140, 200, 120))], CARD_NESTED), 0, "drawn under the larger card");
    }

    #[test]
    fn an_upper_case_or_letter_spaced_label_right_above_a_heading_is_an_eyebrow() {
        let heading = || text("heading", "Plan a quiet week", 40, "left");
        let label = |copy: &str| text("label", copy, 12, "left");
        let at = |label_y: i64| vec![("label", rect(100, label_y, 200, 16)), ("heading", rect(100, 120, 700, 52))];
        assert_eq!(count(vec![label("NEW FEATURE"), heading()], at(92), TEXT_EYEBROW), 0, "opt-in by default");
        assert_eq!(count_with_taste(vec![label("NEW FEATURE"), heading()], at(92), TEXT_EYEBROW), 1, "upper case just above");
        let mut spaced = label("새 기능");
        spaced.style.letter_spacing = Some(px(2));
        assert_eq!(count_with_taste(vec![spaced, heading()], at(92), TEXT_EYEBROW), 1, "letter-spaced Korean label");
        assert_eq!(count_with_taste(vec![label("New feature"), heading()], at(92), TEXT_EYEBROW), 0, "sentence case without spacing");
        assert_eq!(count_with_taste(vec![label("NEW FEATURE"), heading()], at(20), TEXT_EYEBROW), 0, "far above");
        assert_eq!(count_with_taste(vec![label("NEW FEATURE"), heading()], at(200), TEXT_EYEBROW), 0, "below the heading");
        let big = text("label", "NEW FEATURE", 30, "left");
        assert_eq!(count_with_taste(vec![big, heading()], at(92), TEXT_EYEBROW), 0, "nearly the heading's size");
        // One warning per label: the generic category label the title rule reports is not reported again.
        let found = codes_with_taste(&pages(vec![label("OVERVIEW"), heading()]), &at(92).into_iter().map(|(id, r)| (id.to_owned(), r)).collect());
        assert_eq!(found.iter().filter(|code| *code == TEXT_EXTRA_LABEL || *code == TEXT_EYEBROW).count(), 1, "{found:?}");
    }

    #[test]
    fn zero_padded_section_numbers_01_02_03_are_decoration() {
        let numbers = |copies: &[&str]| copies.iter().enumerate().map(|(i, copy)| text(&format!("n{i}"), copy, 14, "left")).collect::<Vec<_>>();
        let frames = |n: usize| (0..n).map(|i| (format!("n{i}"), rect(100, 100 + 80 * i as i64, 40, 20))).collect::<BTreeMap<String, Rect>>();
        let found = |copies: &[&str]| codes_with_taste(&pages(numbers(copies)), &frames(copies.len())).iter().filter(|code| *code == TEXT_SECTION_NUMBER).count();
        assert_eq!(codes(&pages(numbers(&["01", "02", "03"])), &frames(3)).iter().filter(|c| *c == TEXT_SECTION_NUMBER).count(), 0, "opt-in by default");
        assert_eq!(found(&["01", "02", "03"]), 1);
        assert_eq!(found(&["01.", "02.", "03.", "04."]), 1);
        assert_eq!(found(&["01", "02"]), 0, "two are a pair");
        assert_eq!(found(&["1", "2", "3"]), 0, "plain numbers are not padded");
        assert_eq!(found(&["01", "03", "05"]), 0, "not a run");
    }

    #[test]
    fn functional_list_glyphs_are_allowed_while_true_emoji_icons_are_flagged() {
        let found = |copy: &str| codes(&pages(vec![text("t", copy, 14, "left")]), &BTreeMap::new()).iter().filter(|code| *code == ICON_EMOJI).count();
        // Functional monochrome glyphs in tables/lists no longer false-positive.
        for copy in ["✓ Fast setup", "✗ No lock-in", "★ Featured", "→ Learn more", "✦ New", "✓", "★★★★☆", "A → B", "Learn more →", "✓✓ done"] {
            assert_eq!(found(copy), 0, "{copy}");
        }
        // True Unicode emoji used in place of icons remain flagged.
        for copy in ["✅ Fast setup", "❌ No lock-in", "⭐ Featured", "✨ New", "🚀 Launch"] {
            assert_eq!(found(copy), 1, "{copy}");
        }
    }

    #[test]
    fn contrast_low_uses_alpha_composited_background_and_large_text_threshold() {
        // Low-contrast light grey on white: ratio ~1.6:1 -> error severity.
        let low = node("t", NodeKind::Text, "Muted copy", Style { color: "#CCCCCC".into(), font_size: 12 * EMU_PER_PT, ..Style::default() });
        let frames = BTreeMap::from([("t".into(), rect(100, 100, 200, 40))]);
        let found = design_quality_warnings(&pages(vec![low]), &frames);
        let d = found.iter().find(|d| d.code == CONTRAST_LOW).expect("contrast low");
        assert_eq!(severity_of(d), QualitySeverity::Error);

        // Borderline 3.5:1 (#878787 on #FFFFFF = ~3.6:1): warning on 12 pt body, passes on 20 pt large text and 14 pt bold.
        let body = node("t", NodeKind::Text, "Body", Style { color: "#878787".into(), font_size: 12 * EMU_PER_PT, ..Style::default() });
        let found = design_quality_warnings(&pages(vec![body]), &frames);
        let d = found.iter().find(|d| d.code == CONTRAST_LOW).expect("body contrast warning");
        assert_eq!(severity_of(d), QualitySeverity::Warning);

        let large = node("t", NodeKind::Text, "Heading", Style { color: "#878787".into(), font_size: 20 * EMU_PER_PT, ..Style::default() });
        assert!(!codes(&pages(vec![large]), &frames).contains(&CONTRAST_LOW.to_owned()));

        let bold14 = node("t", NodeKind::Text, "Subhead", Style { color: "#878787".into(), font_size: 14 * EMU_PER_PT, bold: true, ..Style::default() });
        assert!(!codes(&pages(vec![bold14]), &frames).contains(&CONTRAST_LOW.to_owned()));

        // White text on dark rectangle (#1C1C1C) passes; white text on semi-transparent dark overlay (#1C1C1C40 over #FFFFFF) fails.
        let dark_bg = node("bg", NodeKind::Rectangle, "", Style { fill: "#1C1C1C".into(), stroke_width: 0, ..Style::default() });
        let white_text = node("t", NodeKind::Text, "Title", Style { color: "#FFFFFF".into(), font_size: 14 * EMU_PER_PT, ..Style::default() });
        let bg_frames = BTreeMap::from([("bg".into(), rect(0, 0, 1920, 1080)), ("t".into(), rect(100, 100, 200, 40))]);
        assert!(!codes(&pages(vec![dark_bg, white_text.clone()]), &bg_frames).contains(&CONTRAST_LOW.to_owned()));

        let faint_bg = node("bg", NodeKind::Rectangle, "", Style { fill: "#1C1C1C40".into(), stroke_width: 0, ..Style::default() });
        assert!(codes(&pages(vec![faint_bg, white_text.clone()]), &bg_frames).contains(&CONTRAST_LOW.to_owned()));

        // Text on an opaque raster image is skipped (pixel brightness unknown statically).
        let mut photo = node("img", NodeKind::Image, "", Style::default());
        photo.asset = Some(designllm_contracts::AssetRef { sha256: "a".repeat(64), mime: "image/jpeg".into(), bytes: 1 });
        let photo_frames = BTreeMap::from([("img".into(), rect(0, 0, 1920, 1080)), ("t".into(), rect(100, 100, 200, 40))]);
        assert!(!codes(&pages(vec![photo, white_text]), &photo_frames).contains(&CONTRAST_LOW.to_owned()));
    }

    #[test]
    fn gray_on_color_flags_mid_gray_text_on_chromatic_surfaces_but_allows_near_black_and_white() {
        let frames = BTreeMap::from([("bg".into(), rect(100, 100, 400, 200)), ("t".into(), rect(140, 140, 200, 40))]);
        let chromatic = node("bg", NodeKind::Rectangle, "", Style { fill: "#FCE3C7".into(), stroke_width: 0, ..Style::default() });
        let gray_text = node("t", NodeKind::Text, "Caption", Style { color: "#767676".into(), font_size: 14 * EMU_PER_PT, ..Style::default() });
        assert!(codes(&pages(vec![chromatic.clone(), gray_text.clone()]), &frames).contains(&GRAY_ON_COLOR.to_owned()));

        // Near-black on soft chromatic surface is clean.
        let ink_text = node("t", NodeKind::Text, "Caption", Style { color: "#1C1C1C".into(), font_size: 14 * EMU_PER_PT, ..Style::default() });
        assert!(!codes(&pages(vec![chromatic.clone(), ink_text]), &frames).contains(&GRAY_ON_COLOR.to_owned()));

        // White on dark chromatic surface is clean.
        let deep_teal = node("bg", NodeKind::Rectangle, "", Style { fill: "#2F5D62".into(), stroke_width: 0, ..Style::default() });
        let white_text = node("t", NodeKind::Text, "Caption", Style { color: "#FFFFFF".into(), font_size: 14 * EMU_PER_PT, ..Style::default() });
        assert!(!codes(&pages(vec![deep_teal, white_text]), &frames).contains(&GRAY_ON_COLOR.to_owned()));

        // Mid-grey on neutral grey/white surface is clean.
        let neutral = node("bg", NodeKind::Rectangle, "", Style { fill: "#F5F5F5".into(), stroke_width: 0, ..Style::default() });
        assert!(!codes(&pages(vec![neutral, gray_text]), &frames).contains(&GRAY_ON_COLOR.to_owned()));
    }

    #[test]
    fn type_hierarchy_flat_checks_laid_out_pages_with_at_least_three_text_nodes() {
        let frames = BTreeMap::from([
            ("a".into(), rect(100, 100, 400, 40)),
            ("b".into(), rect(100, 180, 400, 40)),
            ("c".into(), rect(100, 260, 400, 40)),
        ]);
        let flat = vec![text("a", "Title", 16, "left"), text("b", "Body one", 14, "left"), text("c", "Body two", 14, "left")];
        // 16 / 14 = 1.14 < 1.25 -> warns.
        assert!(codes(&pages(flat), &frames).contains(&TYPE_HIERARCHY_FLAT.to_owned()));

        let clear = vec![text("a", "Title", 24, "left"), text("b", "Body one", 14, "left"), text("c", "Body two", 14, "left")];
        // 24 / 14 = 1.71 >= 1.25 -> clean.
        assert!(!codes(&pages(clear), &frames).contains(&TYPE_HIERARCHY_FLAT.to_owned()));

        // Two nodes are below the 3-node minimum.
        let pair = vec![text("a", "Title", 14, "left"), text("b", "Body", 14, "left")];
        assert!(!codes(&pages(pair), &frames).contains(&TYPE_HIERARCHY_FLAT.to_owned()));
    }

    #[test]
    fn text_tiny_enforces_canvas_px_and_slide_pt_floors() {
        let frames = BTreeMap::from([("t".into(), rect(100, 100, 300, 40))]);
        let tiny_canvas = node("t", NodeKind::Text, "Fine print", Style { font_size: 10 * EMU_PER_CSS_PX, ..Style::default() });
        assert!(codes(&pages(vec![tiny_canvas]), &frames).contains(&TEXT_TINY.to_owned()));

        let ok_canvas = node("t", NodeKind::Text, "Readable", Style { font_size: 11 * EMU_PER_CSS_PX, ..Style::default() });
        assert!(!codes(&pages(vec![ok_canvas]), &frames).contains(&TEXT_TINY.to_owned()));

        let mut slide_small = text("t", "Footnote", 11, "left");
        slide_small.bounds = rect(100, 100, 300, 40);
        assert!(deck_quality_warnings(&[slide("s", vec![slide_small])]).iter().any(|d| d.code == TEXT_TINY));

        let mut slide_ok = text("t", "Source: Q4 report", 12, "left");
        slide_ok.bounds = rect(100, 100, 300, 40);
        assert!(!deck_quality_warnings(&[slide("s", vec![slide_ok])]).iter().any(|d| d.code == TEXT_TINY));
    }

    #[test]
    fn text_clipped_and_node_overlap_text_report_expected_severities() {
        // Out of page -> TEXT_CLIPPED (error).
        let oop = text("t", "Headline", 24, "left");
        let oop_frames = BTreeMap::from([("t".into(), rect(1800, 100, 200, 50))]);
        let found = design_quality_warnings(&pages(vec![oop]), &oop_frames);
        let d = found.iter().find(|d| d.code == TEXT_CLIPPED).expect("clipped out of page");
        assert_eq!(severity_of(d), QualitySeverity::Error);

        // Long text crammed into a tiny box on Slides -> heuristic TEXT_CLIPPED (warning); Canvas delegates box overflow to ShapedText.
        let mut long = text("t", "This is a much longer sentence that cannot possibly fit inside a tiny 60px box without overflowing", 16, "left");
        let tiny_box = BTreeMap::from([("t".into(), rect(100, 100, 60, 24))]);
        assert!(!codes(&pages(vec![long.clone()]), &tiny_box).contains(&TEXT_CLIPPED.to_owned()), "Canvas skips heuristic clip");
        long.bounds = rect(100, 100, 60, 24);
        let slide_clipped = deck_quality_warnings(&[slide("s", vec![long])]);
        let sd = slide_clipped.iter().find(|d| d.code == TEXT_CLIPPED).expect("slide heuristic clipped");
        assert_eq!(severity_of(sd), QualitySeverity::Warning);

        // Higher z-order opaque rectangle occluding text -> NODE_OVERLAP_TEXT (warning).
        let label = text("label", "Visible heading", 20, "left");
        let cover = node("cover", NodeKind::Rectangle, "", Style { fill: "#1C1C1C".into(), stroke_width: 0, ..Style::default() });
        let overlap_frames = BTreeMap::from([("label".into(), rect(100, 100, 300, 40)), ("cover".into(), rect(100, 100, 200, 40))]);
        let found = design_quality_warnings(&pages(vec![label.clone(), cover.clone()]), &overlap_frames);
        let d = found.iter().find(|d| d.code == NODE_OVERLAP_TEXT).expect("occluded text");
        assert_eq!(severity_of(d), QualitySeverity::Warning);

        // Same rectangle drawn BEFORE text is a background, NOT an occluder.
        assert!(!codes(&pages(vec![cover, label.clone()]), &overlap_frames).contains(&NODE_OVERLAP_TEXT.to_owned()));

        // Two overlapping text nodes -> NODE_OVERLAP_TEXT.
        let other_text = text("other", "Colliding text", 20, "left");
        let text_collision = BTreeMap::from([("label".into(), rect(100, 100, 300, 40)), ("other".into(), rect(140, 110, 300, 40))]);
        assert!(codes(&pages(vec![label, other_text]), &text_collision).contains(&NODE_OVERLAP_TEXT.to_owned()));
    }

    #[test]
    fn opposing_labels_share_a_frame_without_sharing_ink() {
        let frame = rect(100, 100, 300, 40);
        let frames = BTreeMap::from([("a".into(), frame), ("b".into(), frame)]);
        for (align, overlap) in [("left", true), ("right", false)] {
            let mut labels = vec![text("a", "Left", 14, "left"), text("b", "Right", 14, align)];
            for label in &mut labels { label.bounds = frame; label.style.fill = "none".into(); }
            let p = pages(labels);
            for found in [design_quality_warnings(&p, &frames), deck_quality_warnings(&p)] {
                assert_eq!(found.iter().any(|d| d.code == NODE_OVERLAP_TEXT), overlap, "{found:?}");
            }
        }
    }

    #[test]
    fn padding_cramped_and_edge_flush_flag_tight_spacing() {
        let card = node("card", NodeKind::Rectangle, "", Style { fill: "#F2F2F2".into(), stroke: "#D4D4D4".into(), stroke_width: px(1), ..Style::default() });
        let inner = text("inner", "Card copy", 14, "left");

        let cramped = BTreeMap::from([("card".into(), rect(100, 100, 300, 160)), ("inner".into(), rect(103, 104, 260, 40))]);
        assert!(codes(&pages(vec![card.clone(), inner.clone()]), &cramped).contains(&PADDING_CRAMPED.to_owned()));

        let padded = BTreeMap::from([("card".into(), rect(100, 100, 300, 160)), ("inner".into(), rect(116, 116, 260, 40))]);
        assert!(!codes(&pages(vec![card, inner.clone()]), &padded).contains(&PADDING_CRAMPED.to_owned()));

        // Text flush against page edge (x = 4 px < 12 px).
        let flush = BTreeMap::from([("inner".into(), rect(4, 100, 300, 40))]);
        assert!(codes(&pages(vec![inner.clone()]), &flush).contains(&EDGE_FLUSH.to_owned()));

        let inset = BTreeMap::from([("inner".into(), rect(48, 48, 300, 40))]);
        assert!(!codes(&pages(vec![inner]), &inset).contains(&EDGE_FLUSH.to_owned()));
    }

    #[test]
    fn whitespace_crowded_measures_exact_leaf_content_union_excluding_backgrounds() {
        // Full-page background + small text leaves > 95% whitespace.
        let bg = node("bg", NodeKind::Rectangle, "", Style { fill: "#F5F5F5".into(), stroke_width: 0, ..Style::default() });
        let title = text("title", "Quiet page", 32, "left");
        let body = text("body", "Short note", 16, "left");
        let open_frames = BTreeMap::from([
            ("bg".into(), rect(0, 0, 1920, 1080)),
            ("title".into(), rect(80, 80, 600, 60)),
            ("body".into(), rect(80, 180, 600, 40)),
        ]);
        let page = pages(vec![bg.clone(), title, body]).remove(0);
        assert!(whitespace_ratio(&page, &open_frames) > 0.90);
        assert!(!codes(&[page], &open_frames).contains(&WHITESPACE_CROWDED.to_owned()));

        // Slide packed with two giant text boxes covering > 75% of the 960x540 pt slide -> WHITESPACE_CROWDED.
        let mut s_a = text("a", "Block A", 20, "left");
        s_a.bounds = Rect { x: 48 * EMU_PER_PT, y: 40 * EMU_PER_PT, width: 420 * EMU_PER_PT, height: 470 * EMU_PER_PT };
        let mut s_b = text("b", "Block B", 20, "left");
        s_b.bounds = Rect { x: 492 * EMU_PER_PT, y: 40 * EMU_PER_PT, width: 420 * EMU_PER_PT, height: 470 * EMU_PER_PT };
        let crowded_slide = Page {
            id: "crowded".into(),
            size: Size::slide(),
            nodes: vec![s_a, s_b],
            notes: String::new(),
            name: None,
            role: None,
        };
        assert!(deck_quality_warnings(&[crowded_slide]).iter().any(|d| d.code == WHITESPACE_CROWDED));
    }

    #[test]
    fn korean_slide_density_catches_high_cjk_character_count_even_with_few_spaces() {
        let title = || text("title", "온보딩 전화가 첫 주 이탈을 절반으로 줄였다", 28, "left");
        // 40 space-separated tokens, ~200 Hangul chars -> catches Korean density!
        let dense_ko = vec!["신규고객이탈"; 35].join(" "); // 35 tokens, 210 Hangul chars
        let found = deck_codes(&[slide("s", vec![title(), text("body", &dense_ko, 20, "left")])], SLIDE_TEXT_DENSE);
        assert_eq!(found.len(), 1, "210 Hangul chars in 35 tokens must trigger SLIDE_TEXT_DENSE");

        // Concise Korean slide (~96 Hangul chars) stays clean.
        let concise_ko = vec!["첫주이탈"; 24].join(" "); // 24 tokens, 96 Hangul chars
        assert!(deck_codes(&[slide("s", vec![title(), text("body", &concise_ko, 20, "left")])], SLIDE_TEXT_DENSE).is_empty());
    }

    #[test]
    fn severity_tiers_distinguish_error_warning_and_advisory() {
        let placeholder_diag = warning(TEXT_PLACEHOLDER, "a", "placeholder".into());
        assert_eq!(severity_of(&placeholder_diag), QualitySeverity::Error);
        let dense_diag = warning(SLIDE_TEXT_DENSE, "a", "dense".into());
        assert_eq!(severity_of(&dense_diag), QualitySeverity::Warning);
        let cream_diag = warning(BACKGROUND_CREAM, "a", "cream".into());
        assert_eq!(severity_of(&cream_diag), QualitySeverity::Advisory);
        // D2: hidden DOCX content is a warning (the strict export gate counts only errors), with or without its params.
        let clipped = Diagnostic { code: DOC_CONTENT_CLIPPED.into(), message: "hidden".into(), node_id: Some("cell".into()), blocking: false, params: Default::default() };
        assert_eq!(severity_of(&clipped), QualitySeverity::Warning);
        assert_eq!(default_severity(DOC_CONTENT_CLIPPED, &BTreeMap::new()), QualitySeverity::Warning);
        assert!(QualitySeverity::Error < QualitySeverity::Warning);
        assert!(QualitySeverity::Warning < QualitySeverity::Advisory);
    }

    #[test]
    fn waivers_suppress_matching_warnings_and_flag_stale_waivers_when_fixed() {
        let active = vec![
            warning(COLOR_STOCK_DEFAULT, "cta", "brand blue".into()),
            warning(TEXT_TINY, "caption", "tiny".into()),
            Diagnostic { code: "ENGINE_BLOCK".into(), message: "hard error".into(), node_id: Some("cta".into()), blocking: true, params: Default::default() },
        ];
        let waivers = vec![
            QualityWaiver { rule_code: COLOR_STOCK_DEFAULT.into(), target_id: Some("cta".into()), reason: "user brand colour".into() },
            QualityWaiver { rule_code: "ENGINE_BLOCK".into(), target_id: Some("cta".into()), reason: "cannot waive blocking".into() },
        ];
        let (filtered, waived) = apply_waivers(active, &waivers);
        assert_eq!(waived, 1);
        assert!(!filtered.iter().any(|d| d.code == COLOR_STOCK_DEFAULT), "waived warning suppressed");
        assert!(filtered.iter().any(|d| d.code == TEXT_TINY), "unrelated warning preserved");
        assert!(filtered.iter().any(|d| d.code == "ENGINE_BLOCK" && d.blocking), "blocking errors cannot be waived");
        assert!(filtered.iter().any(|d| d.code == UNUSED_WAIVER && d.params.get("waived_rule").and_then(Value::as_str) == Some("ENGINE_BLOCK")));

        // Once the waived warning is fixed, the waiver becomes UNUSED_WAIVER.
        let fixed = vec![warning(TEXT_TINY, "caption", "tiny".into())];
        let (after_fix, waived_after) = apply_waivers(fixed, &waivers[..1]);
        assert_eq!(waived_after, 0);
        let stale = after_fix.iter().find(|d| d.code == UNUSED_WAIVER).expect("stale waiver detected");
        assert_eq!(stale.node_id.as_deref(), Some("cta"));
        assert_eq!(stale.params.get("waived_rule").and_then(Value::as_str), Some(COLOR_STOCK_DEFAULT));
    }

    #[test]
    fn scene_metrics_computes_whitespace_contrast_font_sizes_overlaps_and_severity_counts() {
        use designllm_contracts::{Point, ShapedText};
        let shaped = ShapedText { win_descent: 0, east_asian_line: 0, east_asian_depth: 0, scripts: None, east_asian_spacing: Vec::new(),
            size: Size { width: px(200), height: px(24) },
            baseline: 0, ascent: 0, descent: 0, line_gap: 0, cap_height: 0,
            glyphs: vec![], caret_x: vec![], grapheme_rects: vec![], fonts_used: vec![], missing_glyphs: vec![],
        };
        let page = RenderPage {
            id: "p0".into(),
            page_index: 0,
            size: Size { width: px(1000), height: px(500) },
            primitives: vec![
                Primitive::Shape {
                    node_id: "bg".into(),
                    bounds: rect(0, 0, 1000, 500),
                    shape: "rect".into(),
                    style: Style { fill: "#FFFFFF".into(), stroke_width: 0, ..Style::default() },
                },
                Primitive::Text {
                    node_id: "title".into(),
                    bounds: rect(50, 50, 400, 40),
                    origin: Point { x: px(50), y: px(80) },
                    text: "Heading".into(),
                    style: Style { font_size: 24 * EMU_PER_PT, color: "#1C1C1C".into(), ..Style::default() },
                    shaped: shaped.clone(),
                },
                Primitive::Text {
                    node_id: "muted".into(),
                    bounds: rect(50, 120, 300, 24),
                    origin: Point { x: px(50), y: px(140) },
                    text: "Subtitle".into(),
                    style: Style { font_size: 14 * EMU_PER_PT, color: "#CCCCCC".into(), ..Style::default() },
                    shaped,
                },
            ],
            source_map: vec![],
            node_transforms: vec![],
            node_clips: vec![],
        };
        let scene = RenderScene {
            pages: vec![page],
            font_fingerprint: String::new(),
            diagnostics: vec![warning(TEXT_PLACEHOLDER, "muted", "placeholder".into())],
            metadata: BTreeMap::new(),
            links: vec![],
        };
        let metrics = scene_metrics(&scene, &[warning(TEXT_TINY, "muted", "tiny".into())]);
        assert_eq!(metrics.len(), 1);
        let m = &metrics[0];
        assert!(m.whitespace_ratio > 0.90 && m.whitespace_ratio < 1.0);
        assert!(m.min_contrast_ratio.unwrap() < 2.0, "light grey #CCCCCC contrast should be ~1.61");
        assert_eq!(m.font_sizes_pt, vec![14.0, 24.0]);
        assert_eq!(m.overlap_count, 0);
        assert_eq!(m.clipped_count, 0);
        assert_eq!(m.counts_by_severity, SeverityCounts { error: 1, warning: 1, advisory: 0 });
        let mut page = scene.pages[0].clone();
        for (x, count) in [(250, 0), (50, 1)] {
            if let Primitive::Text { bounds, origin, .. } = &mut page.primitives[2] {
                *bounds = rect(50, 50, 400, 40);
                origin.x = px(x);
            }
            assert_eq!(page_metrics_from_render(&page, &[]).overlap_count, count);
        }
    }

    #[test]
    fn blank_figures_empty_panels_and_editable_labels() {
        use designllm_contracts::{Diagram, FigurePanel};
        let mut doc = FigureDocument::new(Size { width: px(400), height: px(300) });
        assert_eq!(figure_quality_warnings(&doc, None)[0].code, PAGE_EMPTY);
        doc.panels.push(FigurePanel {
            id: "p".into(), label: "A".into(), bounds: rect(0,0,400,300), style: Style::default(),
            body: PanelBody::Diagram(Diagram { nodes: vec![], edges: vec![], evidence_ids: BTreeMap::new(), node_origins: BTreeMap::new() }),
        });
        assert_eq!(figure_quality_warnings(&doc, None)[0].code, PAGE_EMPTY);
        let PanelBody::Diagram(diagram) = &mut doc.panels[0].body else { unreachable!() };
        let mut label = text("label", "Lorem ipsum", 12, "left");
        label.kind = NodeKind::Rectangle;
        label.bounds = rect(20, 20, 180, 50);
        diagram.nodes.push(label);
        let found = figure_quality_warnings(&doc, None);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].code.as_str(), found[0].node_id.as_deref(), severity_of(&found[0])), (TEXT_PLACEHOLDER, Some("label"), QualitySeverity::Error));
    }

    #[test]
    fn figure_quality_warnings_detect_low_contrast_white_bars_and_transparent_diagram_fills() {
        use designllm_contracts::{AxisSpec, CommonLegend, CommonLegendItem, CommonLegendPlacement, DataColumn, Dataset, DatasetRef, Diagram, FigurePanel, PlotSpec};
        let ds = Dataset {
            id: "ds1".into(),
            version_hash: "1".repeat(64),
            original_asset_hash: "0".repeat(64),
            origin: "csv".into(),
            derived_from: None,
            transforms: vec![],
            columns: vec![
                DataColumn { id: "c_x".into(), name: "Latency".into(), data_type: "numeric".into(), unit: Some("ms".into()) },
                DataColumn { id: "c_y".into(), name: "Accuracy".into(), data_type: "numeric".into(), unit: Some("%".into()) },
            ],
            rows: vec![],
        };
        let panel = FigurePanel {
            id: "p1".into(),
            bounds: rect(0, 0, 400, 300),
            label: "(a)".into(),
            body: PanelBody::Plot(PlotSpec {
                kind: "line".into(),
                dataset_ref: DatasetRef { dataset_id: "ds1".into(), version_hash: "1".repeat(64) },
                x_column: "c_x".into(),
                y_columns: vec!["c_y".into()],
                x_axis: AxisSpec { label: "Latency".into(), unit: Some("ms".into()), scale: "linear".into(), minimum: None, maximum: None, tick_step: None },
                y_axis: AxisSpec { label: "Accuracy".into(), unit: Some("%".into()), scale: "linear".into(), minimum: None, maximum: None, tick_step: None },
                error: None,
                display: None,
            }),
            // White bar fill on white paper ground MUST now be caught as FIGURE_CONTRAST_LOW.
            style: Style { color: "#1C1C1C".into(), fill: "#FFFFFF".into(), ..Style::default() },
        };
        let mut dnode = node("dn1", NodeKind::Rectangle, "Encoder", Style { color: "#1C1C1C".into(), fill: "#00000000".into(), ..Style::default() });
        dnode.bounds = rect(10, 10, 120, 40);
        let diagram_panel = FigurePanel {
            id: "d1".into(),
            bounds: rect(0, 310, 400, 100),
            label: "(b)".into(),
            body: PanelBody::Diagram(Diagram {
                nodes: vec![dnode],
                edges: vec![],
                evidence_ids: BTreeMap::new(),
                node_origins: BTreeMap::new(),
            }),
            style: Style::default(),
        };
        let doc = FigureDocument {
            size: Size { width: px(500), height: px(450) },
            panels: vec![panel, diagram_panel],
            caption: String::new(),
            datasets: vec![ds],
            evidence: vec![],
            source_scopes: vec![],
            common_legend: Some(CommonLegend {
                items: vec![CommonLegendItem { label: "Ours".into(), color: "#F5F5F5".into() }],
                placement: CommonLegendPlacement::Bottom,
                title: None,
            }),
            visual_review: None,
        };
        let diags = figure_quality_warnings(&doc, None);
        assert!(diags.iter().any(|d| d.code == FIGURE_CONTRAST_LOW && d.node_id.as_deref() == Some("p1")), "white bar on white must trigger FIGURE_CONTRAST_LOW");
        assert!(diags.iter().any(|d| d.code == FIGURE_CONTRAST_LOW && d.node_id.as_deref() == Some("common-legend")));
        assert!(!diags.iter().any(|d| d.node_id.as_deref() == Some("dn1")), "transparent 8-digit diagram fill over white must not be misread as black");
    }

    #[test]
    fn flow_quality_warnings_detect_skipped_headings_empty_paragraphs_and_crowded_cells() {
        use designllm_contracts::{CellPadding, PageSetup, Paragraph, ParagraphFormat, Section, Table, TableCell, TextRun};
        let para = |id: &str, style_ref: Option<&str>, txt: &str| FlowBlock::Paragraph(Paragraph {
            id: id.into(),
            runs: vec![TextRun { id: format!("{id}.r0"), text: txt.into(), style: Style::default(), protected: false }],
            style_ref: style_ref.map(str::to_owned),
            format: ParagraphFormat::default(),
        });
        let crowded_cell = TableCell {
            id: "cell1".into(),
            blocks: vec![para("cp1", None, &"Dense table cell prose ".repeat(6))],
            column_span: 1,
            row_span: 1,
            fill: None,
            vertical_align: None,
            padding: CellPadding::default(),
        };
        // Row-span check: col 0 is narrow (18mm) and spans 2 rows; row 1's single cell sits in col 1 (80mm wide) and must NOT be flagged as narrow!
        let span_cell = TableCell {
            id: "span0".into(),
            blocks: vec![para("sp0", None, "A")],
            column_span: 1,
            row_span: 2,
            fill: None,
            vertical_align: None,
            padding: CellPadding::default(),
        };
        let wide_cell_row0 = TableCell {
            id: "w0".into(),
            blocks: vec![para("wp0", None, "Header")],
            column_span: 1,
            row_span: 1,
            fill: None,
            vertical_align: None,
            padding: CellPadding::default(),
        };
        let wide_cell_row1 = TableCell {
            id: "w1".into(),
            blocks: vec![para("wp1", None, &"Wide column body text ".repeat(6))],
            column_span: 1,
            row_span: 1,
            fill: None,
            vertical_align: None,
            padding: CellPadding::default(),
        };
        let mut pb = Paragraph {
            id: "pb".into(),
            runs: vec![],
            style_ref: None,
            format: ParagraphFormat { page_break_before: true, ..ParagraphFormat::default() },
        };
        let doc = FlowDocument {
            sections: vec![Section {
                id: "s1".into(),
                setup: PageSetup::default(),
                blocks: vec![
                    para("h1", Some("1"), "Introduction"),
                    para("h3", Some("3"), "Deep jump"),
                    para("e1", None, ""),
                    para("e2", None, "   "),
                    para("e3", None, ""),
                    para("e4", None, ""),
                    FlowBlock::Paragraph(std::mem::replace(&mut pb, Paragraph { id: "pb2".into(), runs: vec![], style_ref: None, format: ParagraphFormat::default() })),
                    FlowBlock::Table(Table {
                        id: "t1".into(),
                        column_widths: vec![18 * EMU_PER_MM, 80 * EMU_PER_MM],
                        rows: vec![vec![crowded_cell, wide_cell_row0]],
                        style: Style::default(),
                    }),
                    FlowBlock::Table(Table {
                        id: "t2".into(),
                        column_widths: vec![18 * EMU_PER_MM, 80 * EMU_PER_MM],
                        rows: vec![vec![span_cell, TableCell { id: "w0b".into(), blocks: vec![para("wp0b", None, "X")], column_span: 1, row_span: 1, fill: None, vertical_align: None, padding: CellPadding::default() }], vec![wide_cell_row1]],
                        style: Style::default(),
                    }),
                ],
            }],
            styles: BTreeMap::new(),
        };
        let headings = BTreeMap::from([("1".into(), 1), ("3".into(), 3)]);
        let diags = flow_quality_warnings_with_headings(&doc, &headings);
        assert!(diags.iter().any(|d| d.code == SKIPPED_HEADING && d.node_id.as_deref() == Some("h3")));
        assert!(diags.iter().any(|d| d.code == DOC_EXCESS_EMPTY_PARAGRAPHS && d.node_id.as_deref() == Some("e1")));
        assert!(diags.iter().any(|d| d.code == DOC_TABLE_CELL_CROWDED && d.node_id.as_deref() == Some("cell1")));
        assert!(!diags.iter().any(|d| d.code == DOC_TABLE_CELL_CROWDED && d.node_id.as_deref() == Some("w1")), "row_span must preserve column 1 width for w1");
    }

    #[test]
    fn phase_b2_perceptual_and_structural_false_positive_fixes() {
        // 1. Gradient scrim interpolation: white text at bottom of a top-transparent -> bottom-dark scrim passes CONTRAST_LOW.
        let scrim = node(
            "scrim",
            NodeKind::Rectangle,
            "",
            Style {
                gradient: Some(Gradient {
                    angle_millideg: 180_000, // top to bottom
                    stops: vec![
                        GradientStop { pos_milli: 0, color: "#00000000".into() },
                        GradientStop { pos_milli: 1000, color: "#111111FF".into() },
                    ],
                }),
                stroke_width: 0,
                ..Style::default()
            },
        );
        let bottom_white = node("caption", NodeKind::Text, "Bottom caption", Style { color: "#FFFFFF".into(), font_size: 16 * EMU_PER_PT, ..Style::default() });
        let scrim_frames = BTreeMap::from([("scrim".into(), rect(0, 0, 800, 600)), ("caption".into(), rect(40, 520, 400, 40))]);
        assert!(!codes(&pages(vec![scrim, bottom_white]), &scrim_frames).contains(&CONTRAST_LOW.to_owned()), "bottom scrim should pass white text");

        // 2. Slides master dark background & Slides Text own fill.
        let mut white_slide_text = text("t", "Dark stage headline", 28, "left");
        white_slide_text.style.color = "#FFFFFF".into();
        white_slide_text.style.fill = "none".into();
        white_slide_text.bounds = rect(48, 48, 600, 50);
        let dark_deck = vec![slide("dark", vec![white_slide_text])];
        let dark_bgs = BTreeMap::from([("dark".into(), "#141416".into())]);
        assert!(!deck_quality_warnings_with_backgrounds(&dark_deck, &dark_bgs).iter().any(|d| d.code == CONTRAST_LOW));

        let mut filled_slide_box = text("pill", "Filled badge", 14, "center");
        filled_slide_box.style.color = "#FFFFFF".into();
        filled_slide_box.style.fill = "#1C1C1C".into();
        filled_slide_box.bounds = rect(48, 120, 180, 40);
        assert!(!deck_quality_warnings(&[slide("s", vec![filled_slide_box])]).iter().any(|d| d.code == CONTRAST_LOW));

        // 3. NODE_OVERLAP_TEXT excludes faint watermarks (< 0.30 opacity), parent-child pairs, and empty vertical box slack.
        let mut watermark = text("wm", "DRAFT", 64, "center");
        watermark.style.opacity_milli = Some(150);
        let fg_text = text("fg", "Real heading", 24, "left");
        let wm_frames = BTreeMap::from([("wm".into(), rect(100, 100, 400, 100)), ("fg".into(), rect(100, 100, 400, 40))]);
        assert!(!codes(&pages(vec![watermark, fg_text]), &wm_frames).contains(&NODE_OVERLAP_TEXT.to_owned()));

        let mut parent = node("card", NodeKind::Rectangle, "Parent", Style { fill: "#F5F5F5".into(), stroke_width: 0, ..Style::default() });
        parent.children.push(text("child", "Child label", 14, "left"));
        let pc_frames = BTreeMap::from([("card".into(), rect(100, 100, 300, 120)), ("child".into(), rect(120, 120, 200, 30))]);
        assert!(!codes(&pages(vec![parent]), &pc_frames).contains(&NODE_OVERLAP_TEXT.to_owned()));

        // Tall top-aligned text box with empty bottom space does not collide with text positioned below its actual glyphs.
        let tall_top = text("top", "One short line", 14, "left");
        let below = text("below", "Second line below", 14, "left");
        let slack_frames = BTreeMap::from([("top".into(), rect(100, 100, 300, 120)), ("below".into(), rect(100, 160, 300, 30))]);
        assert!(!codes(&pages(vec![tall_top, below]), &slack_frames).contains(&NODE_OVERLAP_TEXT.to_owned()));

        // 4. GRAY_ON_COLOR allows high-contrast AAA dark charcoal on soft pastel (#3A3A3A on #FCE3C7 >= 8:1).
        let pastel = node("bg", NodeKind::Rectangle, "", Style { fill: "#FCE3C7".into(), stroke_width: 0, ..Style::default() });
        let charcoal = node("t", NodeKind::Text, "Readable", Style { color: "#3A3A3A".into(), font_size: 14 * EMU_PER_PT, ..Style::default() });
        let gc_frames = BTreeMap::from([("bg".into(), rect(100, 100, 400, 200)), ("t".into(), rect(140, 140, 200, 40))]);
        assert!(!codes(&pages(vec![pastel, charcoal]), &gc_frames).contains(&GRAY_ON_COLOR.to_owned()));

        // 5. EDGE_FLUSH ignores full-width centered title whose glyphs sit cleanly away from edges.
        let full_center = text("h", "Centered Title", 32, "center");
        let fc_frames = BTreeMap::from([("h".into(), rect(0, 80, 1440, 50))]);
        assert!(!codes(&pages(vec![full_center]), &fc_frames).contains(&EDGE_FLUSH.to_owned()));

        // 6. WHITESPACE_CROWDED excludes 48% split background panels (>= 30% share).
        let left_panel = node("left", NodeKind::Rectangle, "", Style { fill: "#EFECE6".into(), stroke_width: 0, ..Style::default() });
        let right_panel = node("right", NodeKind::Rectangle, "", Style { fill: "#202024".into(), stroke_width: 0, ..Style::default() });
        let split_frames = BTreeMap::from([("left".into(), rect(0, 0, 920, 1080)), ("right".into(), rect(960, 0, 960, 1080))]);
        let split_page = pages(vec![left_panel, right_panel]).remove(0);
        assert!(whitespace_ratio(&split_page, &split_frames) > 0.99, "empty split panels must not count as 96% occupancy");

        // 7. TYPE_HIERARCHY_FLAT: 2 huge display headings (72 pt) + 1 body (18 pt) is 4.0x, NOT 72/72=1.0.
        let poster_frames = BTreeMap::from([
            ("h1".into(), rect(80, 80, 800, 100)),
            ("h2".into(), rect(80, 200, 800, 100)),
            ("sub".into(), rect(80, 340, 800, 40)),
        ]);
        let poster_nodes = vec![text("h1", "AUTUMN", 72, "left"), text("h2", "FESTIVAL", 72, "left"), text("sub", "October 12, Seoul", 18, "left")];
        assert!(!codes(&pages(poster_nodes), &poster_frames).contains(&TYPE_HIERARCHY_FLAT.to_owned()));

        // 8. SLIDE_TOPIC_TITLES recognizes Korean predicate claims, skips section dividers & References, and prefers top-band title over huge body KPI.
        let titled_at = |id: &str, heading: &str| {
            let mut t = text(&format!("{id}.title"), heading, 28, "left");
            t.bounds = rect(48, 40, 800, 50);
            let mut b = text(&format!("{id}.body"), "Supporting point here", 20, "left");
            b.bounds = rect(48, 160, 800, 120);
            let mut kpi = text(&format!("{id}.kpi"), "42%", 60, "left");
            kpi.bounds = rect(48, 300, 300, 80);
            slide(id, vec![t, b, kpi])
        };
        let ko_claims = vec![
            titled_at("cover", "Q4 리뷰"),
            titled_at("s1", "이탈률이 감소했다"),
            titled_at("s2", "전환율 크게 개선"),
            titled_at("s3", "자동화 도입 필요"),
            titled_at("refs", "References"),
            titled_at("end", "다음 분기 실행 계획"),
        ];
        assert!(deck_codes(&ko_claims, SLIDE_TOPIC_TITLES).is_empty(), "Korean claim titles and References must not trigger SLIDE_TOPIC_TITLES");
    }

    #[test]
    fn phase1_bug06_table_span_oom_stacked_gradients_and_multipage_scoping() {
        use designllm_contracts::{GradientStop, Point, Section, ShapedText, Table, TableCell};

        // 1. Adversarial column_span = u32::MAX in FlowBlock::Table must not OOM.
        let doc = FlowDocument {
            sections: vec![Section {
                id: "s1".into(),
                setup: Default::default(),
                blocks: vec![FlowBlock::Table(Table {
                    id: "t1".into(),
                    column_widths: vec![px(200)],
                    rows: vec![vec![TableCell {
                        id: "c1".into(),
                        column_span: u32::MAX,
                        row_span: u32::MAX,
                        blocks: vec![],
                        fill: None,
                        vertical_align: None,
                        padding: Default::default(),
                    }]],
                    style: Style::default(),
                })],
            }],
            styles: Default::default(),
        };
        let _ = flow_quality_warnings(&doc);

        // 2. 25 stacked 2-stop gradient shapes behind text must stay bounded (no 2^25 blowup).
        let grad = Gradient {
            angle_millideg: 90_000,
            stops: vec![
                GradientStop { pos_milli: 0, color: "#11223380".into() },
                GradientStop { pos_milli: 1000, color: "#44556680".into() },
            ],
        };
        let mut prims: Vec<Primitive> = (0..25)
            .map(|i| Primitive::Shape {
                node_id: format!("g{i}"),
                bounds: rect(0, 0, 800, 600),
                shape: "rect".into(),
                style: Style { gradient: Some(grad.clone()), ..Style::default() },
            })
            .collect();
        let shaped = ShapedText { win_descent: 0, east_asian_line: 0, east_asian_depth: 0, scripts: None, east_asian_spacing: Vec::new(),
            size: Size { width: px(120), height: px(20) },
            baseline: 0,
            ascent: 0,
            descent: 0,
            line_gap: 0,
            cap_height: 0,
            glyphs: vec![],
            caret_x: vec![],
            grapheme_rects: vec![],
            fonts_used: vec![],
            missing_glyphs: vec![],
        };
        prims.push(Primitive::Text {
            node_id: "p1_txt".into(),
            bounds: rect(100, 100, 120, 20),
            origin: Point { x: px(100), y: px(116) },
            text: "Hello".into(),
            style: Style { color: "#FFFFFF".into(), font_size: 16 * EMU_PER_PT, ..Style::default() },
            shaped: shaped.clone(),
        });
        let page0 = RenderPage {
            id: "page0".into(),
            page_index: 0,
            size: Size { width: px(800), height: px(600) },
            primitives: prims,
            source_map: vec![],
            node_transforms: vec![],
            node_clips: Vec::new(),
        };
        let page1 = RenderPage {
            id: "page1".into(),
            page_index: 1,
            size: Size { width: px(800), height: px(600) },
            primitives: vec![Primitive::Text {
                node_id: "p2_txt".into(),
                bounds: rect(100, 100, 120, 20),
                origin: Point { x: px(100), y: px(116) },
                text: "World".into(),
                style: Style { color: "#111111".into(), font_size: 16 * EMU_PER_PT, ..Style::default() },
                shaped,
            }],
            source_map: vec![],
            node_transforms: vec![],
            node_clips: vec![],
        };
        let scene = RenderScene {
            pages: vec![page0, page1],
            font_fingerprint: String::new(),
            diagnostics: vec![],
            metadata: BTreeMap::new(),
            links: vec![],
        };
        let diag_p0 = warning(TEXT_CLIPPED, "p1_txt", "clipped on page 0".into());
        let metrics = scene_metrics(&scene, &[diag_p0]);
        assert_eq!(metrics.len(), 2);
        assert_eq!(metrics[0].clipped_count, 1, "page 0 owns p1_txt");
        assert_eq!(metrics[1].clipped_count, 0, "page 1 must not inherit page 0's diagnostic");
    }
    #[test]
    fn scene_metrics_count_a_repeated_finding_once_and_keep_document_findings_apart() {
        let page = |index: u32, id: &str| RenderPage {
            id: format!("page{index}"),
            page_index: index,
            size: Size { width: px(800), height: px(600) },
            primitives: vec![Primitive::Shape { node_id: id.into(), bounds: rect(10, 10, 50, 50), shape: "rect".into(), style: Style::default() }],
            source_map: vec![],
            node_transforms: vec![],
            node_clips: vec![],
        };
        let mut of_document = warning(LAYOUT_ALL_CENTERED, "x", "document finding".into());
        of_document.node_id = None;
        let tiny = warning(TEXT_TINY, "b", "tiny".into());
        let scene = RenderScene {
            pages: vec![page(0, "a"), page(1, "b")],
            font_fingerprint: String::new(),
            diagnostics: vec![tiny.clone(), of_document.clone()],
            metadata: BTreeMap::new(),
            links: vec![],
        };
        let metrics = scene_metrics(&scene, &[tiny.clone(), warning(TEXT_TINY, "b", "another".into()), of_document]);
        let one = |warning| SeverityCounts { error: 0, warning, advisory: 0 };
        assert_eq!((metrics[0].counts_by_severity, metrics[0].document_counts_by_severity), (one(0), Some(one(1))));
        assert_eq!((metrics[1].counts_by_severity, metrics[1].document_counts_by_severity), (one(2), None));
        assert_eq!(dedup_diagnostics([tiny.clone(), tiny]).len(), 1);
    }

    #[test]
    fn a_page_without_visible_content_is_reported_unless_it_is_a_component() {
        let empty = |nodes: Vec<Node>, frames: &BTreeMap<String, Rect>| codes(&pages(nodes), frames).contains(&PAGE_EMPTY.to_owned());
        let filled = |id: &str| node(id, NodeKind::Rectangle, "", Style { fill: "#1C1C1C".into(), stroke_width: 0, ..Style::default() });
        let frames = BTreeMap::from([("bg".into(), rect(0, 0, 1920, 1080)), ("a".into(), rect(100, 100, 400, 200))]);

        assert!(empty(vec![], &frames));
        assert!(empty(vec![filled("bg")], &frames), "a page-sized shape is the background");
        assert!(empty(vec![text("a", "  ", 20, "left")], &frames), "an empty text box shows nothing");
        let mut hidden = text("a", "Hidden", 20, "left");
        hidden.ext.hidden = Some(true);
        assert!(empty(vec![hidden], &frames));
        assert!(empty(vec![node("a", NodeKind::Rectangle, "", Style { fill: "none".into(), stroke_width: 0, ..Style::default() })], &frames));

        assert!(!empty(vec![text("a", "Launch", 20, "left")], &frames));
        assert!(!empty(vec![filled("bg"), filled("a")], &frames));
        for kind in [NodeKind::Image, NodeKind::Path, NodeKind::Line] {
            assert!(!empty(vec![node("a", kind, "", Style::default())], &frames), "{kind:?}");
        }

        let found = design_quality_warnings(&pages(vec![]), &frames);
        assert_eq!((found[0].code.as_str(), found[0].node_id.as_deref(), severity_of(&found[0])), (PAGE_EMPTY, Some("page"), QualitySeverity::Warning));
        assert!(deck_quality_warnings(&pages(vec![])).iter().any(|d| d.code == PAGE_EMPTY), "a slide is checked too");

        // A group shows what is in it, and rows and cells show on whichever node holds the table.
        let group = |children: Vec<Node>| Node { children, ..node("g", NodeKind::Group, "", Style::default()) };
        assert!(empty(vec![group(vec![])], &frames), "a group without children draws nothing");
        assert!(empty(vec![group(vec![text("a", " ", 20, "left")])], &frames));
        assert!(!empty(vec![group(vec![group(vec![text("a", "Launch", 20, "left")])])], &frames));
        assert!(!empty(vec![group(vec![node("a", NodeKind::Image, "", Style::default())])], &frames));
        for kind in [NodeKind::Group, NodeKind::Rectangle, NodeKind::Text] {
            let mut table = node("a", kind, "", Style { fill: "none".into(), stroke_width: 0, ..Style::default() });
            table.ext.table = Some(designllm_contracts::CanvasTable { rows: vec![], header_row_id: None, column_widths: None, cell_spans: BTreeMap::new() });
            assert!(!empty(vec![table], &frames), "{kind:?} with a table");
        }

        // A deck names the slides whose file holds a chart, table or group that is no node; only their PAGE_EMPTY goes.
        let slides = || [pages(vec![]), vec![Page { id: "other".into(), ..pages(vec![]).remove(0) }]].concat();
        let reported = |kept: &[&str]| -> Vec<String> {
            let kept = kept.iter().map(|id| id.to_string()).collect();
            deck_quality_warnings_with_kept_objects(&slides(), &BTreeMap::new(), &kept).into_iter().filter(|d| d.code == PAGE_EMPTY).filter_map(|d| d.node_id).collect()
        };
        assert_eq!(reported(&[]), ["page", "other"]);
        assert_eq!(reported(&["page"]), ["other"]);

        let mut component = pages(vec![]);
        component[0].role = Some(designllm_contracts::PageRole::Component);
        assert!(design_quality_warnings(&component, &frames).is_empty());
    }

    #[test]
    fn prompt_text_of_an_empty_field_is_a_placeholder_as_a_whole_line() {
        for copy in [
            "제목을 입력하세요", "제목을 입력하세요.", "내용을 입력하세요", "여기에 입력", "[여기에 입력]", "Click to add title", "CLICK TO ADD TITLE", "Add subtitle",
            "Untitled", "Quarterly review\nClick to add subtitle",
        ] {
            assert!(placeholder(copy), "{copy}");
        }
        for copy in ["Untitled is a film", "제목을 입력하세요 버튼을 누릅니다", "여기에 입력한 값은 저장됩니다", "Add subtitles to a video", "입력", "제목"] {
            assert!(!placeholder(copy), "{copy}");
        }
    }

    #[test]
    fn a_line_through_a_text_is_an_overlap_and_a_touching_connector_is_not() {
        let stroked = |id: &str| node(id, NodeKind::Line, "", Style { stroke: "#1C1C1C".into(), stroke_width: px(2), fill: "none".into(), ..Style::default() });
        let mut label = text("label", "Feature encoder", 20, "left");
        label.style.fill = "none".into();
        // The text is at (100, 100), 20 pt (27 px) high letters in a 40 px box.
        let through = |line: Rect, nodes: Vec<Node>| {
            let frames = BTreeMap::from([("label".into(), rect(100, 100, 300, 40)), ("line".into(), line), ("block".into(), rect(80, 80, 340, 80))]);
            design_quality_warnings(&pages(nodes), &frames).into_iter().find(|d| d.code == NODE_OVERLAP_TEXT)
        };
        let pair = || vec![label.clone(), stroked("line")];

        for (what, line) in [
            ("a vertical connector", rect(160, 40, 0, 200)),
            ("a horizontal line through the letters", rect(60, 115, 400, 0)),
            ("a diagonal", rect(120, 60, 100, 120)),
        ] {
            let found = through(line, pair()).unwrap_or_else(|| panic!("{what}"));
            assert_eq!((found.node_id.as_deref(), severity_of(&found)), (Some("label"), QualitySeverity::Warning), "{what}");
            assert_eq!(found.params["other"], "line");
            assert!(through(line, vec![stroked("line"), label.clone()]).is_some(), "{what}, below the text");
        }
        for (what, line) in [
            ("a connector that ends at the top edge", rect(160, 40, 0, 62)),
            ("a connector that starts at the left edge", rect(40, 115, 62, 0)),
            ("an underline", rect(100, 134, 200, 0)),
            ("a rule beside the text", rect(390, 40, 0, 200)),
        ] {
            assert!(through(line, pair()).is_none(), "{what}");
        }

        let vertical = rect(160, 40, 0, 200);
        for kind in [NodeKind::Rectangle, NodeKind::Ellipse] {
            let mut shape = label.clone();
            shape.kind = kind;
            shape.style.fill = "#FFFFFF".into();
            assert!(through(vertical, vec![shape.clone(), stroked("line")]).is_some());
            assert!(through(vertical, vec![stroked("line"), shape.clone()]).is_none());
            shape.style.fill = "none".into();
            assert!(through(vertical, vec![stroked("line"), shape]).is_some());
        }
        let mut unseen = stroked("line");
        unseen.style.stroke = "none".into();
        assert!(through(vertical, vec![label.clone(), unseen]).is_none(), "a line without a stroke draws nothing");
        let block = node("block", NodeKind::Rectangle, "", Style { fill: "#F4F4F2".into(), stroke_width: 0, ..Style::default() });
        assert!(through(vertical, vec![stroked("line"), block, label.clone()]).is_none(), "the block hides the connector under its label");
        let mut masked = label.clone();
        masked.style.fill = "#FFFFFF".into();
        assert!(through(vertical, vec![stroked("line"), masked]).is_none(), "a label with its own fill masks the line");
    }
}
