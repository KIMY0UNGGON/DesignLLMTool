//! Local-first visual archetype pool and deterministic maximal-diversity direction selector.
//!
//! Provides 18 offline, Phase-1-verified visual archetypes organized across the four design modes
//! (`Persuade`, `Operate`, `Read`, `Experience`) so new Canvas and Slides designs explore genuinely
//! distinct visual directions without relying on remote catalogs or collapsing into one neutral default.

use designllm_contracts::ArtifactKind;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// Screen / artifact purpose mode that branches visual intensity, colour strategy, and typography scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesignMode {
    /// Landing pages, posters, social posts, pitches: high visual impact, Committed/Full/Drenched colour, bold scale (>= 2.5x).
    Persuade,
    /// Mobile screens, app UI, dashboards, forms: scanability, >= 44 px touch targets, Restrained colour.
    Operate,
    /// Documents, paper diagrams, paper figures, reading-first decks: clarity, hierarchy, margins, objective colour.
    Read,
    /// Showcases, portfolios, exhibitions, visual galleries: artwork-led composition, minimal chrome.
    Experience,
}

impl DesignMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Persuade => "persuade",
            Self::Operate => "operate",
            Self::Read => "read",
            Self::Experience => "experience",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "persuade" => Some(Self::Persuade),
            "operate" => Some(Self::Operate),
            "read" => Some(Self::Read),
            "experience" => Some(Self::Experience),
            _ => None,
        }
    }

    /// Concise mode-specific strategy injected into the matching task guide (keeping prompts slim).
    pub fn guidance(self) -> &'static str {
        match self {
            Self::Persuade => "Mode: Persuade (landing page, poster, social post, pitch). Do not collapse to a plain white minimal report: Committed, Full, or Drenched colour grounds are encouraged when contrast stays WCAG-compliant (>= 4.5:1 body, >= 3.0:1 large text). Use a bold typographic scale (>= 2.5x headline-to-body ratio), one clear focal anchor, and generous negative space. When no brand palette or visual reference is given, call design_guide with topic directions (mode persuade), pick the best-fit of its 3 distinct directions, tell the user which one, and apply it directly with changes_apply.",
            Self::Operate => "Mode: Operate (mobile screen, app UI, dashboard, interactive tool). Prioritize scanability, clarity, and ergonomics over drama: use a Restrained palette (clean neutral surfaces + one functional accent for primary actions/states), keep interactive controls at least 44 x 44 px, body text at least 14 px, and show elevation once (a hairline or a soft shadow, never both).",
            Self::Read => "Mode: Read (document, paper diagram, paper figure, reading-first slides). Prioritize effortless comprehension: clean neutral grounds, objective or functional colour (Okabe-Ito for plots, soft role tints for diagrams), clear heading scale (>= 1.25x per level), comfortable line lengths, generous outer margins, and zero decorative clutter.",
            Self::Experience => "Mode: Experience (showcase, portfolio, gallery, editorial feature). Let the subject visual or typography command the frame with minimal chrome. Committed, Full, or Drenched grounds and asymmetric editorial rhythms are encouraged when legibility invariants hold. When no reference is given, call design_guide with topic directions (mode experience), pick the best-fit of its 3 distinct directions, tell the user which one, and apply it directly with changes_apply.",
        }
    }

    /// Whether this mode starts from a choice among 3 distinct directions (explore, then build).
    pub fn prefers_exploration(self) -> bool {
        matches!(self, Self::Persuade | Self::Experience)
    }
}

/// Korean particles that may follow a style tag or a cue inside one eojeol (`커피를`, `읽기용으로`).
const KO_PARTICLES: &[&str] = &["에서", "으로", "은", "는", "이", "가", "을", "를", "의", "에", "와", "과", "로", "도", "만", "용", "및", "등"];
/// Nouns that may follow a Korean deck cue inside one eojeol (`발표자료`, `배포용문서`), each optionally with a particle.
const KO_DECK_NOUNS: &[&str] = &["슬라이드", "자료", "문서", "버전", "용", "회", "문", "본", "집", "안", "자", "덱"];

/// Whether `rest` (the rest of an eojeol) is empty or one particle from [`KO_PARTICLES`].
fn ko_particle_only(rest: &str) -> bool {
    rest.is_empty() || KO_PARTICLES.contains(&rest)
}

/// Whether `rest` is an optional deck noun followed by an optional particle (`자료를`, `용으로`, ``).
fn ko_deck_suffix(rest: &str) -> bool {
    ko_particle_only(rest) || KO_DECK_NOUNS.iter().any(|noun| rest.strip_prefix(noun).is_some_and(ko_particle_only))
}

/// The rest of the eojeol after byte `end`, or `None` when it runs past `limit` chars (no Korean ending is that long).
fn eojeol_rest(text: &str, end: usize, limit: usize) -> Option<&str> {
    let tail = &text[end..];
    for (count, (index, c)) in tail.char_indices().enumerate() {
        if !c.is_alphanumeric() {
            return Some(&tail[..index]);
        }
        if count >= limit {
            return None;
        }
    }
    Some(tail)
}

fn at_word_start(text: &str, start: usize) -> bool {
    !text[..start].chars().next_back().is_some_and(char::is_alphanumeric)
}

/// An ASCII keyword on word boundaries; any char that is not an ASCII letter or digit is a boundary, so `handout용` and
/// `pre-read용` count while `happy` holds no `app`.
fn ascii_word_at(text: &str, start: usize, end: usize) -> bool {
    !text[..start].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric())
        && !text[end..].chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
}

/// Whether a style tag occurs in the subject. An English tag needs whole words (non-ASCII is a boundary); a Korean tag
/// must be a whole eojeol, alone or with one particle (`커피`, `커피를`), so `카페인` holds no `카페` and `장인어른` no `장인`.
pub(crate) fn tag_matches(subject_lower: &str, tag: &str) -> bool {
    subject_lower.match_indices(tag).any(|(start, _)| {
        let end = start + tag.len();
        if tag.is_ascii() {
            ascii_word_at(subject_lower, start, end)
        } else {
            at_word_start(subject_lower, start) && eojeol_rest(subject_lower, end, 8).is_some_and(ko_particle_only)
        }
    })
}

/// Nouns made of `전시` (exhibition) and a suffix. `전시` alone starts other words too (`전시간`, all the time).
const KO_EXHIBITION_SUFFIXES: &[&str] = &["회", "장", "관", "실", "품", "작", "물", "용", "전", "기획", "디자인", "포스터", "안내", "소개", "홍보", "콘텐츠"];
/// Kinds of exhibition written as one word with `전시`. Any other word that ends in it is a place name (`대전시`, Daejeon City).
const KO_EXHIBITION_COMPOUNDS: &[&str] = &["상설전시", "기획전시", "특별전시", "사진전시", "작품전시", "미술전시", "온라인전시", "졸업전시", "개인전시", "단체전시"];

/// Whether a mode cue occurs in the text. An English cue needs whole words (non-ASCII is a boundary). A Korean cue starts its
/// eojeol (`앱스토어`, `포스터를`) or ends it, alone or with one particle (`쇼핑앱`, `행사포스터는`), so a cue inside another word does
/// not count. `전시` is matched more narrowly: see [`KO_EXHIBITION_COMPOUNDS`].
fn mode_cue(text_lower: &str, cue: &str) -> bool {
    if cue == "전시" {
        return KO_EXHIBITION_COMPOUNDS.iter().any(|word| tag_matches(text_lower, word))
            || text_lower.match_indices(cue).any(|(start, _)| {
                at_word_start(text_lower, start)
                    && eojeol_rest(text_lower, start + cue.len(), 12)
                        .is_some_and(|rest| ko_particle_only(rest) || KO_EXHIBITION_SUFFIXES.iter().any(|suffix| rest.strip_prefix(suffix).is_some_and(ko_particle_only)))
            });
    }
    text_lower.match_indices(cue).any(|(start, _)| {
        let end = start + cue.len();
        if cue.is_ascii() {
            ascii_word_at(text_lower, start, end)
        } else {
            at_word_start(text_lower, start) || eojeol_rest(text_lower, end, 8).is_some_and(ko_particle_only)
        }
    })
}

/// Deliverables that persuade whatever they are about: a poster for an app is a poster, not an app screen.
const PERSUADE_DELIVERABLES: &[&str] = &[
    "poster", "posters", "landing", "banner", "banners", "flyer", "flyers", "leaflet", "brochure", "billboard", "invitation", "social post",
    "포스터", "랜딩", "배너", "전단", "전단지", "리플렛", "브로슈어", "현수막", "초대장",
];

/// How a Korean deck cue may sit inside its eojeol.
#[derive(Clone, Copy, PartialEq, Eq)]
enum KoFit {
    /// A deck noun or particle must follow (`소개서를`, `배포용 자료`): `소개서비스` and `배포용량` do not count.
    Strict,
    /// As [`KoFit::Strict`], or the eojeol starts with the cue (`발표회`, `발표하는`): `개발표준` does not count.
    Loose,
}

/// One deck purpose cue: its spellings (Korean spaced variants listed explicitly) and how it sits in a word.
struct Cue {
    spellings: &'static [&'static str],
    fit: KoFit,
}

const fn cue(spellings: &'static [&'static str], fit: KoFit) -> Cue {
    Cue { spellings, fit }
}

/// Stated reading or distribution purposes of a deck.
const SLIDES_READING: &[Cue] = &[
    cue(&["handout", "handouts", "hand-out", "leave-behind", "leave behind", "pre-read", "preread", "read-ahead"], KoFit::Strict),
    cue(&["reading-first", "reading first", "for reading", "reading deck", "reading version", "reading copy", "self-read"], KoFit::Strict),
    cue(&["for distribution", "to be read", "printout", "print-out"], KoFit::Strict),
    cue(&["읽기용", "읽기 용", "배포용", "배포 용", "읽기자료", "읽기중심", "읽기 중심", "배포자료", "배포할 자료", "배포할자료"], KoFit::Strict),
    cue(&["읽을 자료", "유인물", "핸드아웃", "열람용", "사전배포", "사전 배포"], KoFit::Strict),
];
/// Explicit persuasive deck purposes (a pitch, keynote or launch), as opposed to a generic presentation.
const SLIDES_PITCH: &[Cue] = &[
    cue(&["pitch", "keynote", "launch", "피치", "론칭"], KoFit::Loose),
    cue(&["소개서", "제안서"], KoFit::Strict),
];
/// A deck that is presented: persuasive unless a stated purpose says otherwise.
const SLIDES_TALK: &[Cue] = &[cue(&["발표"], KoFit::Loose)];

/// Clause separators: a cue's negation, deferral and the reading-qualifies-the-pitch rule stay inside one clause.
fn clause_break(c: char) -> bool {
    matches!(c, '\n' | ',' | ';' | '.' | '!' | '?' | '(' | ')' | '[' | ']' | ':' | '|' | '/' | '+' | '·' | '—' | '–')
}

/// Characters skipped between a cue and the word after it, as in `배포용 (X)` or `handout: no`.
fn after_gap(c: char) -> bool {
    c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | ':' | '-' | '=' | '—' | '–')
}

/// The last `limit` chars of `text`, so look-backs stay bounded on long input.
fn last_chars(text: &str, limit: usize) -> &str {
    match text.char_indices().rev().nth(limit) {
        Some((index, c)) => &text[index + c.len_utf8()..],
        None => text,
    }
}

/// The first `limit` chars of `text`.
fn first_chars(text: &str, limit: usize) -> &str {
    match text.char_indices().nth(limit) {
        Some((index, _)) => &text[..index],
        None => text,
    }
}

/// Whether the words after a cue negate it or put it off (`읽기용 아님`, `읽기용은 따로`, `유인물 없이`, `배포용 X`,
/// `handout: no`, `a pre-read separately`). `handouts x 30` counts the handouts and negates nothing.
fn cancelled_after(rest: &str) -> bool {
    let rest = first_chars(rest, 24);
    let mut rest = rest.trim_start_matches(after_gap);
    if let Some(particle) = KO_PARTICLES.iter().find(|p| rest.starts_with(**p)) {
        rest = rest[particle.len()..].trim_start_matches(after_gap);
    }
    const KO: &[&str] = &["아님", "아닌", "아니", "말고", "제외", "금지", "불가", "없음", "없이", "따로", "별도", "첨부", "나중", "✗", "✘", "❌"];
    if KO.iter().any(|word| rest.starts_with(word)) {
        return true;
    }
    if let Some(after_x) = rest.strip_prefix('x') {
        let next = after_x.trim_start().chars().next();
        if !after_x.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) && !next.is_some_and(|c| c.is_ascii_digit()) {
            return true;
        }
    }
    let clause = rest.split(clause_break).next().unwrap_or("");
    // Within the next few words of the clause: `읽기용 자료는 별도로`, `읽기용으로 만들지 마`.
    let window = first_chars(clause, 12);
    if ["지마", "지 마", "지말", "지 말", "따로", "별도", "첨부", "나중", "없이", "말고"].iter().any(|word| window.contains(word)) {
        return true;
    }
    let words: Vec<&str> = clause.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).take(3).collect();
    // `handout: no`, `handout not needed`; but `pitch: not for reading` negates the reading, not the pitch.
    let negated = match words.as_slice() {
        ["no" | "none" | "excluded", ..] => true,
        ["not"] => true,
        ["not", next, ..] => matches!(*next, "needed" | "required" | "included" | "wanted"),
        _ => false,
    };
    negated || words.iter().any(|w| matches!(*w, "separately" | "separate" | "later" | "attached"))
}

/// Whether the words before a cue, within its clause, negate it or put it off (`not for distribution`,
/// `don't turn it into a handout`, `no handouts`, `non-handout`, `별도 배포용 자료`).
fn cancelled_before(before: &str) -> bool {
    let window = last_chars(before, 40);
    let clause = window.rsplit(clause_break).next().unwrap_or("");
    if clause.split_whitespace().next_back().is_some_and(|word| matches!(word, "따로" | "별도" | "별도로" | "별도의")) {
        return true;
    }
    const NEGATIONS: &[&str] = &[
        "not", "no", "non", "never", "without", "dont", "don't", "won't", "isn't", "doesn't", "didn't", "don’t", "won’t", "isn’t",
        "doesn’t", "didn’t",
    ];
    // The last negation word negates this cue only when no other cue stands between them (`non-handout launch deck`
    // negates the handout, not the launch).
    let Some((at, word)) = clause
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '\'' || c == '’'))
        .filter(|w| NEGATIONS.contains(w))
        .last()
        .map(|w| (w.as_ptr() as usize - clause.as_ptr() as usize, w))
    else {
        return false;
    };
    let between = &clause[at + word.len()..];
    ![SLIDES_READING, SLIDES_PITCH, SLIDES_TALK]
        .iter()
        .flat_map(|cues| cues.iter())
        .flat_map(|cue| cue.spellings.iter())
        .any(|spelling| between.contains(spelling))
}

/// Byte offsets where a new clause starts, for [`clause_of`].
fn clause_starts(text: &str) -> Vec<usize> {
    text.char_indices().filter(|(_, c)| clause_break(*c)).map(|(i, c)| i + c.len_utf8()).collect()
}

fn clause_of(starts: &[usize], position: usize) -> usize {
    starts.partition_point(|start| *start <= position)
}

/// The byte spans of the affirmed (neither negated nor put off) mentions of `cues` in `text`, in text order.
fn affirmed_spans(text: &str, cues: &[Cue]) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    for cue in cues {
        for spelling in cue.spellings {
            for (start, _) in text.match_indices(spelling) {
                let end = start + spelling.len();
                let fits = if spelling.is_ascii() {
                    ascii_word_at(text, start, end)
                } else {
                    match eojeol_rest(text, end, 12) {
                        Some(rest) => ko_deck_suffix(rest) || (cue.fit == KoFit::Loose && at_word_start(text, start)),
                        None => cue.fit == KoFit::Loose && at_word_start(text, start),
                    }
                };
                if fits && !cancelled_before(&text[..start]) && !cancelled_after(&text[end..]) {
                    spans.push((start, end));
                }
            }
        }
    }
    spans.sort_unstable();
    spans
}

/// Whether the words between a pitch cue and a reading cue join two things (`keynote with a handout`) rather than
/// name one deliverable (`investor pitch handout`).
fn joins_two_things(gap: &str) -> bool {
    let gap = gap.trim();
    ["와", "과", "하고", "랑"].iter().any(|particle| gap.starts_with(particle))
        || gap.split_whitespace().any(|word| matches!(word, "with" | "and" | "or" | "plus" | "&" | "및" | "또는" | "그리고"))
}

/// What a deck's text says about its purpose.
struct SlidesCues {
    text: String,
    starts: Vec<usize>,
    reading: Vec<(usize, usize)>,
    pitch: Vec<(usize, usize)>,
    talk: bool,
}

impl SlidesCues {
    fn of(hint: &str) -> Self {
        let text = hint.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
        let starts = clause_starts(&text);
        let reading = affirmed_spans(&text, SLIDES_READING);
        let pitch = affirmed_spans(&text, SLIDES_PITCH);
        let talk = !affirmed_spans(&text, SLIDES_TALK).is_empty();
        Self { text, starts, reading, pitch, talk }
    }

    /// Whether a reading cue names the same deliverable as an adjacent pitch cue in its clause (`investor pitch handout`).
    fn reading_qualifies_pitch(&self) -> bool {
        self.reading.iter().any(|&(r_start, r_end)| {
            let next = self.pitch.partition_point(|&(p_start, _)| p_start < r_start);
            let neighbours = [next.checked_sub(1).map(|i| self.pitch[i]), self.pitch.get(next).copied()];
            neighbours.into_iter().flatten().any(|(p_start, p_end)| {
                if clause_of(&self.starts, p_start) != clause_of(&self.starts, r_start) {
                    return false;
                }
                let (gap_start, gap_end) = if p_start < r_start { (p_end, r_start) } else { (r_end, p_start) };
                gap_start <= gap_end && !joins_two_things(&self.text[gap_start..gap_end])
            })
        })
    }

    /// A stated reading purpose decides the mode when no pitch is named, or when it names the same deliverable as the
    /// pitch. A reading cue elsewhere than the pitch is ambiguous and decides nothing.
    fn reading_decides(&self) -> bool {
        !self.reading.is_empty() && (self.pitch.is_empty() || self.reading_qualifies_pitch())
    }

    fn mode(&self) -> DesignMode {
        if self.reading_decides() {
            DesignMode::Read
        } else if !self.pitch.is_empty() || self.talk {
            DesignMode::Persuade
        } else {
            DesignMode::Read
        }
    }
}

/// The mode of a managed job's deck. A reading purpose the request states decides it; a request that turns a reading
/// purpose down and names a pitch (`읽기용 말고 투자 피치로`) switches to Persuade; otherwise a reading purpose in the title
/// wins over pitch words in the request; otherwise the title and the request are read together.
pub fn mode_for_request(kind: ArtifactKind, title: &str, request: &str) -> DesignMode {
    if kind == ArtifactKind::Slides {
        let asked = SlidesCues::of(request);
        if asked.reading_decides() {
            return DesignMode::Read;
        }
        let declines_reading = SLIDES_READING.iter().flat_map(|cue| cue.spellings).any(|spelling| asked.text.contains(spelling));
        if declines_reading && !asked.pitch.is_empty() {
            return DesignMode::Persuade;
        }
        if SlidesCues::of(title).reading_decides() {
            return DesignMode::Read;
        }
    }
    mode_for(kind, &format!("{title}\n{request}"))
}

/// Infer the best-fit design mode from artifact kind and title/prompt hint.
pub fn mode_for(kind: ArtifactKind, hint: &str) -> DesignMode {
    let lower = hint.to_lowercase();
    let has_any = |words: &[&str]| words.iter().any(|w| mode_cue(&lower, w));
    match kind {
        ArtifactKind::Docx | ArtifactKind::Hwpx | ArtifactKind::Hwp | ArtifactKind::Figure | ArtifactKind::Xlsx | ArtifactKind::Xlsm => {
            DesignMode::Read
        }
        ArtifactKind::Slides => SlidesCues::of(hint).mode(),
        ArtifactKind::WebCode | ArtifactKind::Canvas => {
            if kind == ArtifactKind::Canvas && (crate::manual::mentions_paper_figure(hint)
                || has_any(&["resume", "report", "whitepaper", "이력서", "보고서", "문서"]))
            {
                DesignMode::Read
            } else if has_any(&[
                "portfolio", "showcase", "gallery", "exhibition", "lookbook", "museum", "art",
                "포트폴리오", "쇼케이스", "전시", "갤러리", "화보", "박물관", "미술",
            ]) {
                DesignMode::Experience
            } else if !has_any(PERSUADE_DELIVERABLES) && has_any(&[
                "mobile", "screen", "app", "dashboard", "login", "ui", "settings", "console", "tool", "form",
                "admin", "모바일", "화면", "앱", "대시보드", "로그인", "설정", "관리자", "양식", "콘솔", "도구",
            ]) {
                DesignMode::Operate
            } else {
                // Landing pages, posters, social posts, banners, invitations, campaigns -> Persuade.
                DesignMode::Persuade
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorStrategy {
    Restrained,
    Committed,
    Full,
    Drenched,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Polarity {
    Light,
    Dark,
    SaturatedGround,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Temperature {
    Cool,
    Warm,
    Neutral,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TypeCharacter {
    GeometricSans,
    EditorialSerifPair,
    GrotesqueDisplay,
    HumanistClean,
    MonospaceTechnical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ElevationGrammar {
    HairlineFlat,
    TintedSurfaces,
    SoftDepth,
    ColorBlocking,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayoutRhythm {
    AsymmetricEditorial,
    ModularGrid,
    CenteredMonument,
    SplitShowcase,
    CompactFunctional,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct ArchetypePalette {
    pub ground: &'static str,
    pub surface: &'static str,
    pub ink: &'static str,
    pub muted: &'static str,
    pub accent: &'static str,
    pub on_accent: &'static str,
    pub hairline: &'static str,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct VisualArchetype {
    pub id: &'static str,
    pub name: &'static str,
    pub modes: &'static [DesignMode],
    pub color_strategy: ColorStrategy,
    pub polarity: Polarity,
    pub temperature: Temperature,
    pub type_character: TypeCharacter,
    pub elevation: ElevationGrammar,
    pub rhythm: LayoutRhythm,
    pub heading_font: &'static str,
    pub body_font: &'static str,
    pub type_scale_ratio: f64,
    pub radius_px: i64,
    pub palette: ArchetypePalette,
    pub tags: &'static [&'static str],
    pub summary: &'static str,
}

const SLATE_NOCTURNE: VisualArchetype = VisualArchetype {
    id: "slate-nocturne",
    name: "Slate Nocturne",
    modes: &[DesignMode::Read, DesignMode::Persuade],
    color_strategy: ColorStrategy::Restrained,
    polarity: Polarity::Dark,
    temperature: Temperature::Neutral,
    type_character: TypeCharacter::HumanistClean,
    elevation: ElevationGrammar::HairlineFlat,
    rhythm: LayoutRhythm::ModularGrid,
    heading_font: "Pretendard",
    body_font: "Pretendard",
    type_scale_ratio: 2.0,
    radius_px: 4,
    palette: ArchetypePalette {
        ground: "#161616",
        surface: "#242424",
        ink: "#F2F2F0",
        muted: "#A6A6A6",
        accent: "#E0A33A",
        on_accent: "#161616",
        hairline: "#3A3A3A",
    },
    tags: &["lecture", "demo", "night", "seminar", "keynote", "dark", "talk", "야간", "발표", "데모", "세미나", "다크"],
    summary: "Neutral matte-ink dark stage for dim-room talks and evening reading, with crisp off-white type and warm ochre highlights.",
};

/// 21 built-in offline visual archetypes. Every palette avoids stock defaults, navy surfaces, and cream slop,
/// and passes WCAG contrast (`ink/ground`, `muted/ground`, `ink/surface`, `on_accent/accent`, `accent/surface`)
/// and Phase 1 design-quality invariants (pinned by unit tests below).
pub const ARCHETYPES: &[VisualArchetype] = &[
    VisualArchetype {
        id: "monolith-paper",
        name: "Monolith Paper",
        modes: &[DesignMode::Read, DesignMode::Operate],
        color_strategy: ColorStrategy::Restrained,
        polarity: Polarity::Light,
        temperature: Temperature::Neutral,
        type_character: TypeCharacter::HumanistClean,
        elevation: ElevationGrammar::HairlineFlat,
        rhythm: LayoutRhythm::ModularGrid,
        heading_font: "Pretendard",
        body_font: "Pretendard",
        type_scale_ratio: 1.75,
        radius_px: 4,
        palette: ArchetypePalette {
            ground: "#FFFFFF",
            surface: "#F3F3F1",
            ink: "#191919",
            muted: "#5A5A5A",
            accent: "#2F5D62",
            on_accent: "#FFFFFF",
            hairline: "#D6D6D2",
        },
        tags: &["report", "business", "finance", "legal", "minimal", "clean", "보고서", "문서", "기업", "비즈니스"],
        summary: "Crisp white paper ground, deep charcoal ink, hairline dividers, and one restrained deep-teal focal accent.",
    },
    VisualArchetype {
        id: "swiss-signal",
        name: "Swiss Signal",
        modes: &[DesignMode::Persuade, DesignMode::Operate],
        color_strategy: ColorStrategy::Committed,
        polarity: Polarity::Light,
        temperature: Temperature::Warm,
        type_character: TypeCharacter::GrotesqueDisplay,
        elevation: ElevationGrammar::HairlineFlat,
        rhythm: LayoutRhythm::AsymmetricEditorial,
        heading_font: "Pretendard",
        body_font: "Pretendard",
        type_scale_ratio: 3.0,
        radius_px: 0,
        palette: ArchetypePalette {
            ground: "#FFFFFF",
            surface: "#F1F1EF",
            ink: "#0D0D0D",
            muted: "#595959",
            accent: "#B73517",
            on_accent: "#FFFFFF",
            hairline: "#D4D4D0",
        },
        tags: &["poster", "product", "launch", "design", "architecture", "conference", "포스터", "론칭", "전략", "컨퍼런스"],
        summary: "Sharp zero-radius Swiss grid with monumental grotesque headings and a single high-energy signal vermilion accent.",
    },
    VisualArchetype {
        id: "obsidian-cinema",
        name: "Obsidian Cinema",
        modes: &[DesignMode::Persuade, DesignMode::Experience],
        color_strategy: ColorStrategy::Committed,
        polarity: Polarity::Dark,
        temperature: Temperature::Warm,
        type_character: TypeCharacter::EditorialSerifPair,
        elevation: ElevationGrammar::TintedSurfaces,
        rhythm: LayoutRhythm::SplitShowcase,
        heading_font: "Georgia",
        body_font: "Pretendard",
        type_scale_ratio: 2.8,
        radius_px: 4,
        palette: ArchetypePalette {
            ground: "#141414",
            surface: "#222220",
            ink: "#F3F2EE",
            muted: "#A8A7A2",
            accent: "#D99B38",
            on_accent: "#141414",
            hairline: "#383834",
        },
        tags: &["cinema", "music", "festival", "luxury", "keynote", "showcase", "film", "영화", "음악", "전시", "공연", "쇼케이스"],
        summary: "Deep neutral-charcoal stage with warm editorial serif headlines and burnished ochre highlights.",
    },
    VisualArchetype {
        id: "forest-drenched",
        name: "Forest Drenched",
        modes: &[DesignMode::Persuade, DesignMode::Experience],
        color_strategy: ColorStrategy::Drenched,
        polarity: Polarity::SaturatedGround,
        temperature: Temperature::Cool,
        type_character: TypeCharacter::EditorialSerifPair,
        elevation: ElevationGrammar::ColorBlocking,
        rhythm: LayoutRhythm::CenteredMonument,
        heading_font: "Georgia",
        body_font: "Pretendard",
        type_scale_ratio: 2.8,
        radius_px: 6,
        palette: ArchetypePalette {
            ground: "#1A3A32",
            surface: "#234B41",
            ink: "#F4F7F5",
            muted: "#B5CBC4",
            accent: "#E6A84C",
            on_accent: "#162E28",
            hairline: "#346156",
        },
        tags: &["nature", "sustainability", "climate", "tea", "botanical", "outdoor", "자연", "친환경", "기후", "식물", "브랜드"],
        summary: "Full-bleed botanical pine ground drenched in colour, paired with crisp ivory-white ink and warm gold callouts.",
    },
    VisualArchetype {
        id: "terracotta-atelier",
        name: "Terracotta Atelier",
        modes: &[DesignMode::Persuade, DesignMode::Experience],
        color_strategy: ColorStrategy::Full,
        polarity: Polarity::Light,
        temperature: Temperature::Warm,
        type_character: TypeCharacter::EditorialSerifPair,
        elevation: ElevationGrammar::ColorBlocking,
        rhythm: LayoutRhythm::AsymmetricEditorial,
        heading_font: "Georgia",
        body_font: "Pretendard",
        type_scale_ratio: 2.75,
        radius_px: 4,
        palette: ArchetypePalette {
            ground: "#F4F3F1",
            surface: "#E5DED8",
            ink: "#241C18",
            muted: "#5A4E47",
            accent: "#9C3B1A",
            on_accent: "#FFFFFF",
            hairline: "#CFC4B8",
        },
        tags: &["craft", "ceramic", "food", "bakery", "cafe", "culture", "studio", "공예", "카페", "음식", "스튜디오", "베이커리"],
        summary: "Tactile stone-neutral gallery ground with clay surfaces, warm espresso ink, and terracotta accents.",
    },
    VisualArchetype {
        id: "cobalt-press",
        name: "Cobalt Press",
        modes: &[DesignMode::Persuade, DesignMode::Read],
        color_strategy: ColorStrategy::Committed,
        polarity: Polarity::Light,
        temperature: Temperature::Cool,
        type_character: TypeCharacter::GeometricSans,
        elevation: ElevationGrammar::HairlineFlat,
        rhythm: LayoutRhythm::ModularGrid,
        heading_font: "Pretendard",
        body_font: "Pretendard",
        type_scale_ratio: 2.6,
        radius_px: 6,
        palette: ArchetypePalette {
            ground: "#FFFFFF",
            surface: "#EDF2F7",
            ink: "#161B22",
            muted: "#525C68",
            accent: "#1E4D8C",
            on_accent: "#FFFFFF",
            hairline: "#CBD5E0",
        },
        tags: &["saas", "tech", "enterprise", "engineering", "cloud", "b2b", "기술", "소프트웨어", "클라우드", "엔지니어링"],
        summary: "Authoritative ink-cobalt editorial palette with cool slate tints and crisp modular grid structure.",
    },
    VisualArchetype {
        id: "burgundy-stage",
        name: "Burgundy Stage",
        modes: &[DesignMode::Persuade, DesignMode::Experience],
        color_strategy: ColorStrategy::Drenched,
        polarity: Polarity::SaturatedGround,
        temperature: Temperature::Warm,
        type_character: TypeCharacter::GrotesqueDisplay,
        elevation: ElevationGrammar::ColorBlocking,
        rhythm: LayoutRhythm::SplitShowcase,
        heading_font: "Pretendard",
        body_font: "Pretendard",
        type_scale_ratio: 3.0,
        radius_px: 0,
        palette: ArchetypePalette {
            ground: "#4A1826",
            surface: "#612234",
            ink: "#FAF5F6",
            muted: "#DFC2CA",
            accent: "#F0B86E",
            on_accent: "#2B0D16",
            hairline: "#7B3548",
        },
        tags: &["wine", "fashion", "theater", "gala", "event", "invitation", "art", "와인", "패션", "공연", "초대장", "행사"],
        summary: "Rich drenched burgundy ground with sharp editorial framing, luminous off-white typography, and champagne gold accents.",
    },
    VisualArchetype {
        id: "slate-workbench",
        name: "Slate Workbench",
        modes: &[DesignMode::Operate, DesignMode::Read],
        color_strategy: ColorStrategy::Restrained,
        polarity: Polarity::Light,
        temperature: Temperature::Cool,
        type_character: TypeCharacter::GeometricSans,
        elevation: ElevationGrammar::TintedSurfaces,
        rhythm: LayoutRhythm::CompactFunctional,
        heading_font: "Pretendard",
        body_font: "Pretendard",
        type_scale_ratio: 1.6,
        radius_px: 8,
        palette: ArchetypePalette {
            ground: "#F6F8FA",
            surface: "#FFFFFF",
            ink: "#1C2128",
            muted: "#57606A",
            accent: "#2A6073",
            on_accent: "#FFFFFF",
            hairline: "#D0D7DE",
        },
        tags: &["dashboard", "app", "mobile", "crm", "analytics", "productivity", "대시보드", "앱", "업무", "모바일", "관리"],
        summary: "Calm cool-neutral application canvas with crisp white cards, 1 px borders, and high-scanability petrol-blue actions.",
    },
    VisualArchetype {
        id: "carbon-console",
        name: "Carbon Console",
        modes: &[DesignMode::Operate, DesignMode::Experience],
        color_strategy: ColorStrategy::Restrained,
        polarity: Polarity::Dark,
        temperature: Temperature::Neutral,
        type_character: TypeCharacter::MonospaceTechnical,
        elevation: ElevationGrammar::HairlineFlat,
        rhythm: LayoutRhythm::CompactFunctional,
        heading_font: "Consolas",
        body_font: "Pretendard",
        type_scale_ratio: 1.75,
        radius_px: 4,
        palette: ArchetypePalette {
            ground: "#121315",
            surface: "#1D1F23",
            ink: "#ECEEF1",
            muted: "#9CA3AF",
            accent: "#4FB286",
            on_accent: "#0D1A14",
            hairline: "#30343B",
        },
        tags: &["developer", "devtools", "terminal", "ai", "security", "hardware", "api", "개발자", "보안", "인프라", "콘솔"],
        summary: "Zero-navy carbon dark interface with hairline structural dividers, high-contrast chalk text, and crisp sage-mint status cues.",
    },
    VisualArchetype {
        id: "moss-field",
        name: "Moss Field",
        modes: &[DesignMode::Persuade, DesignMode::Read],
        color_strategy: ColorStrategy::Full,
        polarity: Polarity::Light,
        temperature: Temperature::Warm,
        type_character: TypeCharacter::HumanistClean,
        elevation: ElevationGrammar::TintedSurfaces,
        rhythm: LayoutRhythm::ModularGrid,
        heading_font: "Pretendard",
        body_font: "Pretendard",
        type_scale_ratio: 2.5,
        radius_px: 8,
        palette: ArchetypePalette {
            ground: "#F6F7F4",
            surface: "#E8ECE2",
            ink: "#1F241B",
            muted: "#535D4B",
            accent: "#4A6330",
            on_accent: "#FFFFFF",
            hairline: "#CBD2C1",
        },
        tags: &["health", "wellness", "organic", "agriculture", "education", "public", "건강", "웰니스", "교육", "농업", "공공"],
        summary: "Fresh lichen-grey daylight surface with olive-moss emphasis and approachable humanist typography.",
    },
    VisualArchetype {
        id: "ochre-manifesto",
        name: "Ochre Manifesto",
        modes: &[DesignMode::Persuade, DesignMode::Experience],
        color_strategy: ColorStrategy::Drenched,
        polarity: Polarity::SaturatedGround,
        temperature: Temperature::Warm,
        type_character: TypeCharacter::GrotesqueDisplay,
        elevation: ElevationGrammar::ColorBlocking,
        rhythm: LayoutRhythm::AsymmetricEditorial,
        heading_font: "Pretendard",
        body_font: "Pretendard",
        type_scale_ratio: 3.2,
        radius_px: 0,
        palette: ArchetypePalette {
            ground: "#D99528",
            surface: "#E8B04D",
            ink: "#1A140A",
            muted: "#362A14",
            accent: "#1A140A",
            on_accent: "#F7ECD4",
            hairline: "#9C6916",
        },
        tags: &["poster", "campaign", "festival", "youth", "sport", "social", "energy", "캠페인", "페스티벌", "소셜", "이벤트"],
        summary: "Unapologetic sun-ochre drenched canvas with heavy pitch-black display typography and bold graphic blocking.",
    },
    VisualArchetype {
        id: "plum-monograph",
        name: "Plum Monograph",
        modes: &[DesignMode::Read, DesignMode::Experience],
        color_strategy: ColorStrategy::Committed,
        polarity: Polarity::Light,
        temperature: Temperature::Cool,
        type_character: TypeCharacter::EditorialSerifPair,
        elevation: ElevationGrammar::HairlineFlat,
        rhythm: LayoutRhythm::AsymmetricEditorial,
        heading_font: "Georgia",
        body_font: "Pretendard",
        type_scale_ratio: 2.2,
        radius_px: 2,
        palette: ArchetypePalette {
            ground: "#FAFAFA",
            surface: "#EFEBF0",
            ink: "#1D1720",
            muted: "#5B5061",
            accent: "#6B355C",
            on_accent: "#FFFFFF",
            hairline: "#D7CED8",
        },
        tags: &["magazine", "book", "editorial", "publishing", "culture", "museum", "매거진", "출판", "문화", "칼럼", "에세이"],
        summary: "Bookish gallery white paired with serif headlines, muted lavender-grey panels, and deep plum editorial accents.",
    },
    VisualArchetype {
        id: "arctic-instrument",
        name: "Arctic Instrument",
        modes: &[DesignMode::Operate, DesignMode::Read],
        color_strategy: ColorStrategy::Restrained,
        polarity: Polarity::Light,
        temperature: Temperature::Cool,
        type_character: TypeCharacter::MonospaceTechnical,
        elevation: ElevationGrammar::HairlineFlat,
        rhythm: LayoutRhythm::CompactFunctional,
        heading_font: "Consolas",
        body_font: "Pretendard",
        type_scale_ratio: 1.65,
        radius_px: 2,
        palette: ArchetypePalette {
            ground: "#FFFFFF",
            surface: "#EFF4F7",
            ink: "#151B20",
            muted: "#505D68",
            accent: "#006B8F",
            on_accent: "#FFFFFF",
            hairline: "#C9D4DC",
        },
        tags: &["medical", "biotech", "lab", "science", "data", "hardware", "의료", "바이오", "과학", "데이터", "계측"],
        summary: "Clinical precision white with crisp ice-grey tables, hairline rules, and calibrated deep-cyan data emphasis.",
    },
    VisualArchetype {
        id: "espresso-craft",
        name: "Espresso Craft",
        modes: &[DesignMode::Persuade, DesignMode::Experience],
        color_strategy: ColorStrategy::Drenched,
        polarity: Polarity::Dark,
        temperature: Temperature::Warm,
        type_character: TypeCharacter::EditorialSerifPair,
        elevation: ElevationGrammar::TintedSurfaces,
        rhythm: LayoutRhythm::CenteredMonument,
        heading_font: "Georgia",
        body_font: "Pretendard",
        type_scale_ratio: 2.7,
        radius_px: 6,
        palette: ArchetypePalette {
            ground: "#211A16",
            surface: "#302620",
            ink: "#F5EFEA",
            muted: "#C4B5A8",
            accent: "#D9824C",
            on_accent: "#1B120C",
            hairline: "#4A3B32",
        },
        tags: &["coffee", "roastery", "restaurant", "hospitality", "wood", "artisan", "커피", "로스터리", "레스토랑", "호텔", "장인"],
        summary: "Deep roasted-umber surface with tactile bronze accents and calm serif-led hospitality pacing.",
    },
    VisualArchetype {
        id: "cerulean-civic",
        name: "Cerulean Civic",
        modes: &[DesignMode::Operate, DesignMode::Read],
        color_strategy: ColorStrategy::Committed,
        polarity: Polarity::Light,
        temperature: Temperature::Cool,
        type_character: TypeCharacter::HumanistClean,
        elevation: ElevationGrammar::SoftDepth,
        rhythm: LayoutRhythm::ModularGrid,
        heading_font: "Pretendard",
        body_font: "Pretendard",
        type_scale_ratio: 1.8,
        radius_px: 8,
        palette: ArchetypePalette {
            ground: "#F8FAFC",
            surface: "#FFFFFF",
            ink: "#182026",
            muted: "#52606D",
            accent: "#1E6091",
            on_accent: "#FFFFFF",
            hairline: "#D3DCE4",
        },
        tags: &["fintech", "banking", "civic", "government", "travel", "mobile", "금융", "핀테크", "공공", "여행", "모바일"],
        summary: "Approachable daylight surface with soft single-cue card elevation and trustworthy civic cerulean primary controls.",
    },
    VisualArchetype {
        id: "vermilion-zine",
        name: "Vermilion Zine",
        modes: &[DesignMode::Persuade, DesignMode::Experience],
        color_strategy: ColorStrategy::Full,
        polarity: Polarity::Light,
        temperature: Temperature::Warm,
        type_character: TypeCharacter::GrotesqueDisplay,
        elevation: ElevationGrammar::ColorBlocking,
        rhythm: LayoutRhythm::SplitShowcase,
        heading_font: "Pretendard",
        body_font: "Pretendard",
        type_scale_ratio: 3.1,
        radius_px: 0,
        palette: ArchetypePalette {
            ground: "#F3F2F0",
            surface: "#FFFFFF",
            ink: "#141414",
            muted: "#575550",
            accent: "#B83227",
            on_accent: "#FFFFFF",
            hairline: "#CECAC2",
        },
        tags: &["zine", "street", "creative", "agency", "portfolio", "social", "디자인", "에이전시", "포트폴리오", "브랜딩"],
        summary: "Newsprint-grey zine canvas split into bold photographic/typographic blocks punctuated by crimson-vermilion ink.",
    },
    VisualArchetype {
        id: "graphite-gallery",
        name: "Graphite Gallery",
        modes: &[DesignMode::Experience, DesignMode::Operate],
        color_strategy: ColorStrategy::Restrained,
        polarity: Polarity::Dark,
        temperature: Temperature::Neutral,
        type_character: TypeCharacter::GeometricSans,
        elevation: ElevationGrammar::TintedSurfaces,
        rhythm: LayoutRhythm::SplitShowcase,
        heading_font: "Pretendard",
        body_font: "Pretendard",
        type_scale_ratio: 2.4,
        radius_px: 6,
        palette: ArchetypePalette {
            ground: "#1A1B1D",
            surface: "#26282B",
            ink: "#F4F5F6",
            muted: "#A6ABB2",
            accent: "#C9965E",
            on_accent: "#1A1610",
            hairline: "#3B3E43",
        },
        tags: &["photography", "industrial", "automotive", "portfolio", "3d", "hardware", "사진", "산업디자인", "포트폴리오", "하드웨어"],
        summary: "Neutral matte-graphite gallery canvas that recedes behind imagery, accented sparingly in brushed brass.",
    },
    VisualArchetype {
        id: "academic-okabe",
        name: "Academic Okabe",
        modes: &[DesignMode::Read],
        color_strategy: ColorStrategy::Restrained,
        polarity: Polarity::Light,
        temperature: Temperature::Neutral,
        type_character: TypeCharacter::HumanistClean,
        elevation: ElevationGrammar::HairlineFlat,
        rhythm: LayoutRhythm::ModularGrid,
        heading_font: "Pretendard",
        body_font: "Pretendard",
        type_scale_ratio: 1.8,
        radius_px: 4,
        palette: ArchetypePalette {
            ground: "#FFFFFF",
            surface: "#F3F4F6",
            ink: "#1C1C1C",
            muted: "#595959",
            accent: "#0072B2",
            on_accent: "#FFFFFF",
            hairline: "#D4D6D9",
        },
        tags: &["paper", "research", "academic", "seminar", "defense", "science", "논문", "연구", "학술", "세미나"],
        summary: "Clean academic paper ground calibrated for colour-blind-safe Okabe-Ito accents, figures, and dense citations.",
    },
    VisualArchetype {
        id: "alabaster-gallery",
        name: "Alabaster Gallery",
        modes: &[DesignMode::Experience],
        color_strategy: ColorStrategy::Restrained,
        polarity: Polarity::Light,
        temperature: Temperature::Neutral,
        type_character: TypeCharacter::GeometricSans,
        elevation: ElevationGrammar::HairlineFlat,
        rhythm: LayoutRhythm::SplitShowcase,
        heading_font: "Pretendard",
        body_font: "Pretendard",
        type_scale_ratio: 2.6,
        radius_px: 0,
        palette: ArchetypePalette {
            ground: "#FAFAFA",
            surface: "#EFEFEF",
            ink: "#141414",
            muted: "#575757",
            accent: "#2A5866",
            on_accent: "#FFFFFF",
            hairline: "#D4D4D4",
        },
        tags: &["gallery", "exhibition", "architecture", "photography", "sculpture", "portfolio", "minimal", "갤러리", "전시", "건축", "사진", "포트폴리오"],
        summary: "Gallery-white exhibition canvas with architectural hairlines, generous margins, and muted slate-teal accents.",
    },
    VisualArchetype {
        id: "mineral-folio",
        name: "Mineral Folio",
        modes: &[DesignMode::Experience, DesignMode::Read],
        color_strategy: ColorStrategy::Committed,
        polarity: Polarity::Light,
        temperature: Temperature::Cool,
        type_character: TypeCharacter::EditorialSerifPair,
        elevation: ElevationGrammar::TintedSurfaces,
        rhythm: LayoutRhythm::AsymmetricEditorial,
        heading_font: "Georgia",
        body_font: "Pretendard",
        type_scale_ratio: 2.5,
        radius_px: 2,
        palette: ArchetypePalette {
            ground: "#F6F8F7",
            surface: "#E7ECEA",
            ink: "#16201D",
            muted: "#4F5D58",
            accent: "#285943",
            on_accent: "#FFFFFF",
            hairline: "#C9D3CF",
        },
        tags: &["lookbook", "portfolio", "botanical", "journal", "showcase", "design", "editorial", "화보", "포트폴리오", "저널", "쇼케이스", "디자인"],
        summary: "Cool mineral-tinted folio pairing classical serif display titles with botanical spruce accents and airy editorial pacing.",
    },
    SLATE_NOCTURNE,
];

/// One selected direction with its diversity role: `restrained`, `bold`, and for the third slot `subject_fit` when its
/// style tags match the subject or `alternative` when none do.
#[derive(Debug, Clone, Serialize)]
pub struct SelectedDirection {
    pub role: &'static str,
    /// Whether any of the archetype's style tags occurs in the subject.
    pub subject_match: bool,
    /// The archetype's style tags found in the subject (the evidence for `subject_match`).
    pub matched_tags: Vec<&'static str>,
    pub archetype: &'static VisualArchetype,
    /// Whether a subject was given at all (an empty subject matches nothing and says nothing about fit).
    #[serde(skip)]
    subject_given: bool,
}

impl SelectedDirection {
    fn new(role: &'static str, archetype: &'static VisualArchetype, subject_lower: &str) -> Self {
        let matched_tags = matched_tags(archetype, subject_lower);
        Self { role, subject_match: !matched_tags.is_empty(), matched_tags, archetype, subject_given: !subject_lower.is_empty() }
    }

    /// One line on why this direction is in the set, shared by the markdown and the JSON payload. It speaks only of this
    /// direction's own colour and tags, so no two reasons in one answer contradict each other.
    pub fn reason(&self) -> String {
        let strategy = match self.archetype.color_strategy {
            ColorStrategy::Restrained => "restrained",
            ColorStrategy::Committed => "committed",
            ColorStrategy::Full => "full",
            ColorStrategy::Drenched => "drenched",
        };
        let ground = match self.archetype.polarity {
            Polarity::Light => "light",
            Polarity::Dark => "dark",
            Polarity::SaturatedGround => "saturated",
        };
        let colour = format!("{strategy} colour on a {ground} ground");
        let tags = format!("Its style tags match the subject: {}.", self.matched_tags.join(", "));
        let own_tags = if self.subject_match { format!(" {tags}") } else { String::new() };
        match self.role {
            "restrained" => format!("Restrained pick: {colour}.{own_tags}"),
            "bold" => format!("Bold pick, chosen for contrast with the first: {colour}.{own_tags}"),
            "subject_fit" => format!("Subject pick: {colour}. {tags}"),
            _ if self.subject_given => format!("Contrast pick: {colour}. Its style tags do not match the subject; offered as a contrast to the other two."),
            _ => format!("Contrast pick: {colour}. No subject was given; offered as a contrast to the other two."),
        }
    }
}

/// Deterministic FNV-1a 64-bit hash so identical inputs always select the same 3 directions offline.
pub(crate) fn fnv1a(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn accent_rgb_distance(a: &str, b: &str) -> f64 {
    let (Some((ar, ag, ab, _)), Some((br, bg, bb, _))) = (
        designllm_quality::rgba(a),
        designllm_quality::rgba(b),
    ) else {
        return 0.0;
    };
    (((f64::from(ar) - f64::from(br)).powi(2)
        + (f64::from(ag) - f64::from(bg)).powi(2)
        + (f64::from(ab) - f64::from(bb)).powi(2))
    .sqrt())
        / 441.67
}

/// Pairwise perceptual/structural attribute distance between two archetypes (higher = more visually distinct).
pub fn archetype_distance(a: &VisualArchetype, b: &VisualArchetype) -> f64 {
    let mut score = 0.0;
    if a.polarity != b.polarity {
        score += 3.0;
    }
    if a.color_strategy != b.color_strategy {
        score += 2.5;
    }
    if a.temperature != b.temperature {
        score += 2.0;
    }
    if a.type_character != b.type_character {
        if a.heading_font != b.heading_font || a.body_font != b.body_font {
            score += 2.0;
        } else {
            score += 0.5;
        }
    }
    if a.elevation != b.elevation {
        score += 1.5;
    }
    if a.rhythm != b.rhythm {
        score += 1.5;
    }
    score += accent_rgb_distance(a.palette.accent, b.palette.accent) * 2.0;
    score
}

fn matched_tags(archetype: &VisualArchetype, subject_lower: &str) -> Vec<&'static str> {
    if subject_lower.is_empty() {
        return Vec::new();
    }
    archetype.tags.iter().copied().filter(|tag| tag_matches(subject_lower, tag)).collect()
}

fn subject_affinity(archetype: &VisualArchetype, subject_lower: &str) -> usize {
    matched_tags(archetype, subject_lower).len()
}

/// Selects 3 maximally distinct directions (`restrained`, `bold`, then `subject_fit` or `alternative`) deterministically from the
/// local archetype pool, preferring archetypes that match `mode` and avoiding IDs in `recent`.
pub fn select_directions(mode: DesignMode, subject: &str, recent: &[String]) -> Vec<SelectedDirection> {
    let recent_set: BTreeSet<&str> = recent.iter().map(String::as_str).collect();
    // A subject is a few keywords; matching stays bounded when a whole document is passed as the subject.
    let subject_lower = first_chars(subject.trim(), 1000).to_lowercase();
    let seed = fnv1a(&format!("{}|{}", mode.as_str(), subject_lower));

    const PITCH_SLATE: VisualArchetype = VisualArchetype { type_scale_ratio: 2.5, ..SLATE_NOCTURNE };
    let mode_pool: Vec<&VisualArchetype> = ARCHETYPES.iter().filter(|a| a.modes.contains(&mode))
        .map(|a| if mode == DesignMode::Persuade && a.id == SLATE_NOCTURNE.id { &PITCH_SLATE } else { a })
        .collect();
    let pool: Vec<&VisualArchetype> = if mode_pool.len() >= 3 {
        mode_pool
    } else {
        ARCHETYPES.iter().collect()
    };

    let fresh_first = |items: &[&'static VisualArchetype]| -> Vec<&'static VisualArchetype> {
        let fresh: Vec<&VisualArchetype> = items.iter().copied().filter(|a| !recent_set.contains(a.id)).collect();
        if fresh.is_empty() { items.to_vec() } else { fresh }
    };

    // 1. Restrained pick: prefer Restrained/Committed light or neutral archetypes, rotated deterministically by seed.
    let restrained_candidates: Vec<&VisualArchetype> = {
        let primary: Vec<&VisualArchetype> = pool
            .iter()
            .copied()
            .filter(|a| matches!(a.color_strategy, ColorStrategy::Restrained | ColorStrategy::Committed) && a.polarity == Polarity::Light)
            .collect();
        if primary.is_empty() { pool.clone() } else { primary }
    };
    let restrained_pool = fresh_first(&restrained_candidates);
    let slot1 = restrained_pool[(seed as usize) % restrained_pool.len()];

    // 2 & 3. When the subject matches archetype tags within the mode-compatible pool, claim the best
    // `subject_fit` (slot 3) before picking `bold` (slot 2) so `bold` never steals the strongest
    // subject-aligned direction and cross-mode archetypes (e.g. Drenched posters in Operate mode) never leak (`MCP-04`).
    let affinity_candidates: Vec<&VisualArchetype> = pool
        .iter()
        .copied()
        .filter(|a| a.id != slot1.id && subject_affinity(a, &subject_lower) > 0)
        .collect();
    let pick_bold = |excluded: &[&str]| -> &'static VisualArchetype {
        let remaining: Vec<&VisualArchetype> = pool
            .iter()
            .copied()
            .filter(|a| !excluded.contains(&a.id))
            .collect();
        let bold_pool = fresh_first(&remaining);
        bold_pool
            .iter()
            .copied()
            .max_by(|a, b| {
                let bold_bonus = |x: &VisualArchetype| -> f64 {
                    let strat = match x.color_strategy {
                        ColorStrategy::Drenched => 2.2,
                        ColorStrategy::Full => 1.5,
                        ColorStrategy::Committed => 0.6,
                        ColorStrategy::Restrained => 0.0,
                    };
                    let pol = if x.polarity != Polarity::Light { 1.0 } else { 0.0 };
                    archetype_distance(x, slot1) + strat + pol
                };
                bold_bonus(a)
                    .total_cmp(&bold_bonus(b))
                    .then_with(|| fnv1a(&format!("{seed}|{}", a.id)).cmp(&fnv1a(&format!("{seed}|{}", b.id))))
            })
            .unwrap_or(slot1)
    };

    let (slot2, slot3) = if !affinity_candidates.is_empty() {
        let fit_pool = fresh_first(&affinity_candidates);
        let slot3 = fit_pool
            .iter()
            .copied()
            .max_by(|a, b| {
                let fit_score = |x: &VisualArchetype| -> f64 {
                    let tag_score = subject_affinity(x, &subject_lower) as f64 * 4.5;
                    let mode_bonus = if x.modes.contains(&mode) { 1.5 } else { 0.0 };
                    let div = archetype_distance(x, slot1);
                    tag_score + mode_bonus + div
                };
                fit_score(a)
                    .total_cmp(&fit_score(b))
                    .then_with(|| fnv1a(&format!("{seed}|fit|{}", a.id)).cmp(&fnv1a(&format!("{seed}|fit|{}", b.id))))
            })
            .unwrap_or(slot1);
        let slot2 = pick_bold(&[slot1.id, slot3.id]);
        (slot2, slot3)
    } else {
        let slot2 = pick_bold(&[slot1.id]);
        let remaining_for_fit: Vec<_> = pool.iter().copied().filter(|a| a.id != slot1.id && a.id != slot2.id).collect();
        let fit_pool = fresh_first(&remaining_for_fit);
        let slot3 = fit_pool
            .iter()
            .copied()
            .max_by(|a, b| {
                let fit_score = |x: &VisualArchetype| -> f64 {
                    let mode_bonus = if x.modes.contains(&mode) { 1.5 } else { 0.0 };
                    let div = archetype_distance(x, slot1).min(archetype_distance(x, slot2));
                    mode_bonus + div
                };
                fit_score(a)
                    .total_cmp(&fit_score(b))
                    .then_with(|| fnv1a(&format!("{seed}|fit|{}", a.id)).cmp(&fnv1a(&format!("{seed}|fit|{}", b.id))))
            })
            .unwrap_or(slot2);
        (slot2, slot3)
    };

    // The third slot is a subject fit only when the archetype actually chosen matches the subject. A match elsewhere in
    // the pool (for example the archetype already picked as `restrained`) or a place in `recent` is no evidence.
    let third_role = if subject_affinity(slot3, &subject_lower) > 0 { "subject_fit" } else { "alternative" };
    vec![
        SelectedDirection::new("restrained", slot1, &subject_lower),
        SelectedDirection::new("bold", slot2, &subject_lower),
        SelectedDirection::new(third_role, slot3, &subject_lower),
    ]
}

/// Structured JSON payload built from pre-selected directions (`MCP-03` avoids double selection).
pub fn directions_json_from(mode: DesignMode, subject: &str, picked: &[SelectedDirection]) -> Value {
    json!({
        "mode": mode.as_str(),
        "mode_guidance": mode.guidance(),
        "subject": subject,
        "prefers_exploration": mode.prefers_exploration(),
        "directions": picked
            .iter()
            .map(|item| {
                json!({
                    "role": item.role,
                    "subject_match": item.subject_match,
                    "matched_tags": item.matched_tags,
                    "reason": item.reason(),
                    "archetype": item.archetype,
                })
            })
            .collect::<Vec<_>>(),
    })
}

/// Structured JSON payload returned by `design_guide` when `topic == "directions"`.
pub fn directions_json(mode: DesignMode, subject: &str, recent: &[String]) -> Value {
    let picked = select_directions(mode, subject, recent);
    directions_json_from(mode, subject, &picked)
}

/// Human/agent-readable markdown summary built from pre-selected directions (`MCP-03`).
pub fn directions_markdown_from(mode: DesignMode, subject: &str, picked: &[SelectedDirection]) -> String {
    let subject_line = if subject.trim().is_empty() { "(general)".to_owned() } else { subject.trim().to_owned() };
    let mut out = format!(
        "# Local visual directions — mode `{}` (subject: {})\n\n{}\n\nThree maximally distinct local directions (offline pool of {} archetypes):\n\n",
        mode.as_str(),
        subject_line,
        mode.guidance(),
        ARCHETYPES.len()
    );
    for (idx, item) in picked.iter().enumerate() {
        let a = item.archetype;
        let p = a.palette;
        out.push_str(&format!(
            "{}. **{}** (`{}` — role: `{}`)\n   - Why: {}\n   - Strategy: `{:?}` · Polarity: `{:?}` · Temperature: `{:?}` · Typography: `{:?}` ({} / {}, headline scale {:.2}x) · Elevation: `{:?}` · Rhythm: `{:?}` · Radius: {} px\n   - Palette: ground `{}`, surface `{}`, ink `{}`, muted `{}`, accent `{}`, on_accent `{}`, hairline `{}`\n   - Direction: {}\n",
            idx + 1,
            a.name,
            a.id,
            item.role,
            item.reason(),
            a.color_strategy,
            a.polarity,
            a.temperature,
            a.type_character,
            a.heading_font,
            a.body_font,
            a.type_scale_ratio,
            a.elevation,
            a.rhythm,
            a.radius_px,
            p.ground,
            p.surface,
            p.ink,
            p.muted,
            p.accent,
            p.on_accent,
            p.hairline,
            a.summary
        ));
    }
    if mode.prefers_exploration() {
        out.push_str(
            "\nNext step (Explore stage): pick the direction above that best fits the subject and brief, tell the user in one line which one and why, and apply it straight to the artifact with `changes_apply` (its palette as design tokens: `put_token` on Canvas, `set_theme` on Slides), so the DesignLLMTool window shows it at once. Then build the rest of the artifact in that direction. Only when the user asks to compare looks, build each alternative in the artifact itself with real content (no placeholder labels like \"Option A\"): on Canvas one page per direction (`insert_page`), on Slides one candidate cover slide per direction at the front (`insert_page` at index 0, 1, 2); in other formats apply one look at a time. Let the user pick in the window, then delete the other pages with `remove_page` in one `changes_apply`.\n",
        );
    } else {
        out.push_str(
            "\nNext step: pick the best-fit direction above, set its palette as design tokens (`put_token` on Canvas or `set_theme` on Slides) with `changes_apply`, and build directly in the artifact; check it with `artifact_validate` + `render_get`.\n",
        );
    }
    out
}

/// Human/agent-readable markdown summary of 3 selected directions + how to apply the chosen one on Canvas/Slides.
pub fn directions_markdown(mode: DesignMode, subject: &str, recent: &[String]) -> String {
    let picked = select_directions(mode, subject, recent);
    directions_markdown_from(mode, subject, &picked)
}

#[cfg(test)]
mod tests {
    use super::*;
    use designllm_quality::{
        contrast_ratio, design_quality_warnings_with_options, navy, rgba, severity_of, stock_color, DesignQualityOptions, QualitySeverity,
    };
    use designllm_contracts::{Node, NodeExt, NodeKind, Page, Rect, Size, Style, EMU_PER_CSS_PX};
    use std::collections::BTreeMap;

    #[test]
    fn every_archetype_passes_palette_rules_contrast_and_phase1_quality_checks() {
        assert!(ARCHETYPES.len() >= 15 && ARCHETYPES.len() <= 24);
        let mut ids = BTreeSet::new();
        let px = EMU_PER_CSS_PX;

        for a in ARCHETYPES {
            assert!(ids.insert(a.id), "duplicate archetype id {}", a.id);
            let p = a.palette;
            for colour in [p.ground, p.surface, p.ink, p.muted, p.accent, p.on_accent, p.hairline] {
                assert!(rgba(colour).is_some() && colour.len() == 7, "{}: bad hex {colour}", a.id);
                assert!(stock_color(colour).is_none(), "{}: stock colour {colour}", a.id);
                assert!(!navy(colour), "{}: dark navy {colour}", a.id);
            }
            assert!(contrast_ratio(p.ink, p.ground).unwrap() >= 7.0, "{}: ink/ground contrast", a.id);
            assert!(contrast_ratio(p.muted, p.ground).unwrap() >= 4.5, "{}: muted/ground contrast", a.id);
            assert!(contrast_ratio(p.ink, p.surface).unwrap() >= 4.5, "{}: ink/surface contrast", a.id);
            assert!(contrast_ratio(p.on_accent, p.accent).unwrap() >= 4.5, "{}: on_accent/accent contrast", a.id);
            assert!(
                contrast_ratio(p.accent, p.surface).unwrap() >= 4.5,
                "{}: accent ({}) on surface ({}) contrast {:.2} < 4.5",
                a.id,
                p.accent,
                p.surface,
                contrast_ratio(p.accent, p.surface).unwrap()
            );
            assert!(
                contrast_ratio(p.accent, p.ground).unwrap() >= 4.5,
                "{}: accent ({}) on ground ({}) contrast {:.2} < 4.5",
                a.id,
                p.accent,
                p.ground,
                contrast_ratio(p.accent, p.ground).unwrap()
            );

            // Build a concrete sample Canvas page using this archetype and run Phase 1 quality checks.
            let body_px = 16i64;
            let title_px = ((body_px as f64 * a.type_scale_ratio).round() as i64).max(24);
            let make = |id: &str, kind: NodeKind, bounds: Rect, text: &str, style: Style| Node {
                id: id.into(),
                kind,
                bounds,
                text: text.into(),
                style,
                asset: None,
                children: Vec::new(),
                layout: None,
                interactions: Vec::new(),
                variants: BTreeMap::new(),
                ext: NodeExt::default(),
            };
            let bg = make(
                "bg",
                NodeKind::Rectangle,
                Rect { x: 0, y: 0, width: 1440 * px, height: 900 * px },
                "",
                Style { fill: p.ground.into(), stroke_width: 0, ..Style::default() },
            );
            let title = make(
                "title",
                NodeKind::Text,
                Rect { x: 80 * px, y: 80 * px, width: 960 * px, height: (title_px + 28) * px },
                "Spring Ceramic Exhibition",
                Style {
                    font_family: a.heading_font.into(),
                    font_size: title_px * px,
                    color: p.ink.into(),
                    bold: true,
                    ..Style::default()
                },
            );
            let card = make(
                "card",
                NodeKind::Rectangle,
                Rect { x: 80 * px, y: 240 * px, width: 640 * px, height: 220 * px },
                "",
                Style {
                    fill: p.surface.into(),
                    stroke: p.hairline.into(),
                    stroke_width: px,
                    corner_radius: Some(a.radius_px * px),
                    ..Style::default()
                },
            );
            let body = make(
                "body",
                NodeKind::Text,
                Rect { x: 112 * px, y: 272 * px, width: 576 * px, height: 80 * px },
                "Twelve studios gather in Seongsu with wheel-thrown stoneware.",
                Style {
                    font_family: a.body_font.into(),
                    font_size: body_px * px,
                    color: p.ink.into(),
                    ..Style::default()
                },
            );
            let caption = make(
                "caption",
                NodeKind::Text,
                Rect { x: 112 * px, y: 372 * px, width: 400 * px, height: 32 * px },
                "May 14 - 28, Seoul",
                Style {
                    font_family: a.body_font.into(),
                    font_size: 14 * px,
                    color: p.muted.into(),
                    ..Style::default()
                },
            );
            let cta = make(
                "cta",
                NodeKind::Rectangle,
                Rect { x: 80 * px, y: 500 * px, width: 200 * px, height: 52 * px },
                "Reserve visit",
                Style {
                    fill: p.accent.into(),
                    stroke_width: 0,
                    color: p.on_accent.into(),
                    font_size: 16 * px,
                    bold: true,
                    align: "center".into(),
                    vertical_align: Some(designllm_contracts::VerticalAlign::Middle),
                    corner_radius: Some(a.radius_px * px),
                    ..Style::default()
                },
            );
            let nodes = vec![bg, title, card, body, caption, cta];
            let frames: BTreeMap<String, Rect> = nodes.iter().map(|n| (n.id.clone(), n.bounds)).collect();
            let page = Page {
                id: "sample".into(),
                size: Size { width: 1440 * px, height: 900 * px },
                nodes,
                notes: String::new(),
                name: None,
                role: None,
            };
            let diags = design_quality_warnings_with_options(
                &[page],
                &frames,
                DesignQualityOptions { include_taste_advisories: true },
            );
            let bad: Vec<_> = diags
                .iter()
                .filter(|d| {
                    matches!(severity_of(d), QualitySeverity::Error | QualitySeverity::Warning)
                        || matches!(d.code.as_str(), "COLOR_STOCK_DEFAULT" | "BACKGROUND_CREAM")
                })
                .collect();
            assert!(bad.is_empty(), "archetype {} failed Phase 1 checks: {bad:#?}", a.id);

            // Also verify `surface` itself does not trip BACKGROUND_CREAM when used as a large panel.
            let large_surface = make(
                "surf",
                NodeKind::Rectangle,
                Rect { x: 0, y: 0, width: 1440 * px, height: 900 * px },
                "",
                Style { fill: p.surface.into(), stroke_width: 0, ..Style::default() },
            );
            let surf_frames = BTreeMap::from([("surf".into(), large_surface.bounds)]);
            let surf_page = Page {
                id: "surf-check".into(),
                size: Size { width: 1440 * px, height: 900 * px },
                nodes: vec![large_surface],
                notes: String::new(),
                name: None,
                role: None,
            };
            let surf_diags = design_quality_warnings_with_options(
                &[surf_page],
                &surf_frames,
                DesignQualityOptions { include_taste_advisories: true },
            );
            assert!(
                !surf_diags.iter().any(|d| d.code == "BACKGROUND_CREAM"),
                "archetype {} surface ({}) triggers BACKGROUND_CREAM",
                a.id,
                p.surface
            );
        }
    }

    #[test]
    fn select_directions_is_deterministic_diverse_and_respects_recent_history() {
        let first = select_directions(DesignMode::Persuade, "coffee festival poster", &[]);
        let again = select_directions(DesignMode::Persuade, "coffee festival poster", &[]);
        let ids1: Vec<&str> = first.iter().map(|d| d.archetype.id).collect();
        let ids2: Vec<&str> = again.iter().map(|d| d.archetype.id).collect();
        assert_eq!(ids1, ids2, "offline selection must be deterministic");
        assert_eq!(ids1.len(), 3);
        assert_eq!(ids1.iter().collect::<BTreeSet<_>>().len(), 3, "three distinct archetypes");
        // Pairwise distance between restrained and bold must be substantial.
        assert!(archetype_distance(first[0].archetype, first[1].archetype) >= 6.0);
        // Slot 3 reflects subject affinity when tags match (e.g. "festival" in "coffee festival poster").
        assert!(subject_affinity(first[2].archetype, "coffee festival poster") >= 1, "got {}", first[2].archetype.id);
        let coffee = select_directions(DesignMode::Persuade, "artisan coffee roastery", &[]);
        assert_eq!(coffee[2].archetype.id, "espresso-craft");

        // Passing previous picks in `recent` produces a rotated set.
        let recent: Vec<String> = ids1.iter().map(|s| (*s).to_owned()).collect();
        let next = select_directions(DesignMode::Persuade, "coffee festival poster", &recent);
        let next_ids: Vec<&str> = next.iter().map(|d| d.archetype.id).collect();
        assert_ne!(next_ids, ids1, "recent history shifts away from repeated directions");
    }

    #[test]
    fn a_persuasive_deliverable_wins_over_the_app_it_is_about_and_korean_cues_need_word_boundaries() {
        use ArtifactKind::{Canvas, WebCode};
        for (kind, title, mode) in [
            (Canvas, "앱 출시 포스터", DesignMode::Persuade),
            (Canvas, "SaaS app landing page", DesignMode::Persuade),
            (WebCode, "SaaS app landing page", DesignMode::Persuade),
            (WebCode, "앱 랜딩페이지", DesignMode::Persuade),
            (Canvas, "모바일앱 출시포스터를", DesignMode::Persuade),
            (Canvas, "대전시 축제 포스터", DesignMode::Persuade),
            (WebCode, "대전시 관광 안내", DesignMode::Persuade),
            (Canvas, "상설전시 안내", DesignMode::Experience),
            (Canvas, "전시회 포스터", DesignMode::Experience),
            (Canvas, "봄 전시를 위한 화면", DesignMode::Experience),
            (WebCode, "사진 전시", DesignMode::Experience),
            (Canvas, "쇼핑앱 결제", DesignMode::Operate),
            (Canvas, "로그인 화면", DesignMode::Operate),
            (WebCode, "관리자 대시보드", DesignMode::Operate),
            (WebCode, "Admin app", DesignMode::Operate),
        ] {
            assert_eq!(mode_for(kind, title), mode, "{kind:?} {title}");
        }
    }

    #[test]
    fn persuade_directions_meet_the_scale_floor_including_slate() {
        for subject in ["night seminar", ""] {
            for fresh in ARCHETYPES.iter().filter(|a| a.modes.contains(&DesignMode::Persuade)) {
                let recent: Vec<_> = ARCHETYPES.iter().filter(|a| a.id != fresh.id && a.id != SLATE_NOCTURNE.id).map(|a| a.id.to_owned()).collect();
                let picks = select_directions(DesignMode::Persuade, subject, &recent);
                assert!(picks.iter().any(|p| p.archetype.id == SLATE_NOCTURNE.id));
                for pick in picks {
                    assert!(pick.archetype.type_scale_ratio >= 2.5, "{}", pick.archetype.id);
                }
            }
        }
        assert_eq!(SLATE_NOCTURNE.type_scale_ratio, 2.0);
    }

    #[test]
    fn mode_for_routes_different_tasks_to_distinct_modes() {
        for (phrase, mode) in [("gallery", DesignMode::Experience), ("갤러리", DesignMode::Experience),
            ("settings", DesignMode::Operate), ("설정 화면", DesignMode::Operate)] {
            assert_eq!(mode_for(ArtifactKind::WebCode, phrase), mode);
        }
        assert_eq!(mode_for(ArtifactKind::Canvas, "Launch poster"), DesignMode::Persuade);
        assert_eq!(mode_for(ArtifactKind::Canvas, "Landing page"), DesignMode::Persuade);
        assert_eq!(mode_for(ArtifactKind::Canvas, "Happy Birthday"), DesignMode::Persuade, "'app' inside 'happy' must not route to Operate");
        assert_eq!(mode_for(ArtifactKind::Canvas, "Startup Landing"), DesignMode::Persuade, "'art' inside 'startup' must not route to Experience");
        assert_eq!(mode_for(ArtifactKind::Canvas, "Mobile app screen"), DesignMode::Operate);
        assert_eq!(mode_for(ArtifactKind::Canvas, "Analytics dashboard"), DesignMode::Operate);
        assert_eq!(mode_for(ArtifactKind::Canvas, "Transformer architecture"), DesignMode::Read);
        assert_eq!(mode_for(ArtifactKind::Canvas, "Photography portfolio showcase"), DesignMode::Experience);
        assert_eq!(mode_for(ArtifactKind::Canvas, "Art exhibition poster"), DesignMode::Experience);
        assert_eq!(mode_for(ArtifactKind::Docx, "Launch poster"), DesignMode::Read);
        assert_eq!(mode_for(ArtifactKind::Figure, "Launch poster"), DesignMode::Read);

        // Word-boundary affinity prevents `"ai"` from matching `"campaign"`.
        let console = ARCHETYPES.iter().find(|a| a.id == "carbon-console").expect("carbon-console");
        assert_eq!(subject_affinity(console, "autumn campaign"), 0);
        assert_eq!(subject_affinity(console, "ai devtools"), 2);

        // Experience slot 1 rotates across multiple light archetypes instead of locking on plum-monograph.
        let exp_subjects = ["ceramic exhibition", "architecture portfolio", "botanical lookbook", "sculpture gallery", "fashion monograph", "journal showcase"];
        let slot1_ids: BTreeSet<&str> = exp_subjects
            .iter()
            .map(|subj| select_directions(DesignMode::Experience, subj, &[])[0].archetype.id)
            .collect();
        assert!(slot1_ids.len() >= 2, "Experience slot 1 must rotate across light archetypes: {slot1_ids:?}");

        // Read mode includes at least one Dark archetype (for dim-room lectures/presentations).
        assert!(ARCHETYPES.iter().any(|a| a.modes.contains(&DesignMode::Read) && a.polarity == Polarity::Dark));

        // Slides: a stated reading or distribution purpose beats a generic 발표; a pitch stays Persuade; a negated or
        // deferred reading cue alone changes nothing (the pre-fix result stands).
        use DesignMode::{Persuade as P, Read as R};
        let table: &[(&str, DesignMode)] = &[
            // Stated reading purpose.
            ("읽기용 학회 연구 결과 발표 자료", R),
            ("읽기 용 학회 발표 자료", R),
            ("발표 후 배포할 읽기용 자료", R),
            ("발표 유인물", R),
            ("연구 발표 (배포용)", R),
            ("Conference talk handout", R),
            ("handout for investors", R),
            ("Board pre-read", R),
            ("handout용 학회 발표 자료", R),
            ("pre-read용 발표 자료", R),
            ("handouts x 30, 학회 발표", R),
            ("Handout: Q3 research", R),
            ("읽기 용이한 연구 요약", R),
            // Reading cue qualifying the pitch in the same clause.
            ("INVESTOR PITCH HANDOUT", R),
            ("Pitch deck handout", R),
            // Pitch negated, reading stated.
            ("피치 아님, 읽기용", R),
            ("Not a pitch: for reading", R),
            // Pitch and reading in different clauses, or joined by "with": ambiguous, the pitch (pre-fix result) stands.
            ("Keynote, reading-first version", P),
            ("keynote with a handout", P),
            ("Series A pitch + reading list", P),
            ("Reading list for the launch event", P),
            ("투자자 대상 신제품 피치", P),
            ("Investor pitch deck", P),
            ("신제품 론칭 발표", P),
            ("회사 소개서", P),
            // Negated or deferred reading cue with a pitch or 발표: Persuade from those.
            ("읽기용 아님, 투자 피치", P),
            ("읽기용이 아닌 발표 자료", P),
            ("읽기용 말고 발표용", P),
            ("읽기용으로 만들지 말고 발표용", P),
            ("읽기용은 따로 만들고 이건 무대 발표용", P),
            ("유인물 없이 발표", P),
            ("발표용 (배포 X)", P),
            ("발표용 (배포용 X)", P),
            ("학회 발표, 배포용 아님", P),
            ("사전 배포 금지 발표 자료", P),
            ("no handouts, live keynote", P),
            ("non-handout launch deck", P),
            ("Pitch deck — not for reading", P),
            ("handout: no, keynote", P),
            ("do not make it a handout, keynote", P),
            ("We'll send a pre-read separately, keynote", P),
            ("Pitch: not for reading", P),
            ("읽기용 자료는 별도로 만들고 발표용", P),
            ("별도 배포용 자료, 학회 발표", P),
            ("handout and keynote", P),
            ("keynote handout", R),
            // Negated or deferred reading cue alone: no pitch, no 발표, so the pre-fix Read stands.
            ("CONFIDENTIAL, not for distribution", R),
            ("대외비 · 외부 배포용 아님", R),
            ("사전 배포 금지", R),
            ("handout: no", R),
            ("don't turn it into a handout", R),
            ("do not make it a handout", R),
            ("유인물 없이", R),
            ("We'll send a pre-read separately", R),
            ("보도자료 배포자료 첨부 예정", R),
            ("not a handout", R),
            ("읽기용으로 만들지 마", R),
            ("피치 아님", R),
            ("발표용 아님", R),
            // No stated purpose: the pre-fix rule (발표 means Persuade, otherwise Read).
            ("연구 결과 발표", P),
            ("학회 발표 자료", P),
            ("학회발표 자료", P),
            ("발표회 안내", P),
            ("학회 발표 배포 자료", P),
            ("연구 결과", R),
            ("학회 연구 결과", R),
            ("Quarterly business review", R),
            ("배포 일정 정리", R),
            ("Deployment plan", R),
            // Cues are not found across word boundaries or inside other words.
            ("개발표준 정리", R),
            ("회사 소개 서비스", R),
            ("제안 서비스 정리", R),
            ("출발 표", R),
            ("앱 배포 용량 점검", R),
            ("앱 배포 용량 점검 발표", P),
        ];
        for (hint, expected) in table {
            assert_eq!(mode_for(ArtifactKind::Slides, hint), *expected, "{hint}");
        }
        // The Slides cues do not reach other kinds.
        assert_eq!(mode_for(ArtifactKind::Canvas, "읽기용 론칭 포스터"), DesignMode::Persuade);
        assert_eq!(mode_for(ArtifactKind::Docx, "투자 피치"), DesignMode::Read);

        // A managed job: a reading purpose in the request overrides the title, and so does a request that turns reading down
        // for a pitch; other pitch words in the request are read together with the title, whose reading purpose wins.
        let job: &[(&str, &str, DesignMode)] = &[
            ("발표 자료", "발표 후 배포할 읽기용 자료", R),
            ("읽기용 발표 자료", "발표 슬라이드 2장 추가", R),
            ("읽기용 발표 자료", "읽기용 말고 피치로", P),
            ("읽기용 연구 자료", "읽기용 말고 투자 피치로 바꿔 줘", P),
            ("Handout: Q3 research", "not a handout anymore, make it an investor pitch", P),
            ("Handout: Q3 research", "add a launch timeline slide", R),
            ("발표 자료", "글꼴 키우기", P),
            ("Investor pitch", "add a launch timeline slide", P),
            ("Investor pitch", "make it a handout for investors", R),
            ("발표 자료", "배포용 아님", P),
        ];
        for (title, request, expected) in job {
            assert_eq!(mode_for_request(ArtifactKind::Slides, title, request), *expected, "{title} / {request}");
        }
        assert_eq!(mode_for_request(ArtifactKind::Canvas, "Transformer architecture", "읽기용"), DesignMode::Read);
    }

    #[test]
    fn slides_mode_and_tag_matching_stay_fast_on_long_input() {
        let sized = |unit: &str| unit.repeat(200_000 / unit.len() + 1);
        let inputs = [
            sized("읽기용 아님 "),
            sized("not a handout, "),
            sized("do not make it a handout "),
            sized("발표"),
            sized("a"),
            sized("x "),
            sized("pitch handout "),
            sized("배포 용"),
            sized("handouts x 30 "),
        ];
        let timed = |label: &str, input: &str, run: &dyn Fn()| {
            let started = std::time::Instant::now();
            run();
            let elapsed = started.elapsed();
            // A wall-clock bound on an unoptimized test build: the macOS Intel CI runner took 1.19 s and 2.21 s for one
            // call on the v0.1.7 tag build, so 1 s failed there. 5 s still catches a scan that grows with the square of the
            // input (not measured on this input).
            assert!(elapsed < std::time::Duration::from_secs(5), "{label}: {} bytes took {elapsed:?}", input.len());
        };
        for input in &inputs {
            assert!(input.len() >= 200_000);
            timed("mode_for", input, &|| {
                mode_for(ArtifactKind::Slides, input);
            });
            timed("mode_for_request", input, &|| {
                mode_for_request(ArtifactKind::Slides, "발표 자료", input);
            });
            timed("select_directions", input, &|| {
                select_directions(DesignMode::Read, input, &[]);
            });
        }
    }

    /// The third direction is a subject fit only when the archetype actually chosen for it matches the subject, and the
    /// JSON payload and the markdown say the same thing.
    fn assert_third_slot_consistent(mode: DesignMode, subject: &str, recent: &[String]) -> Vec<SelectedDirection> {
        let picked = select_directions(mode, subject, recent);
        let lower = subject.trim().to_lowercase();
        let ids: BTreeSet<&str> = picked.iter().map(|d| d.archetype.id).collect();
        assert_eq!(ids.len(), 3, "{mode:?} {subject:?}: three distinct archetypes");
        assert!(picked.iter().all(|d| d.archetype.modes.contains(&mode)), "{mode:?} {subject:?}: every pick fits the mode");
        let third = &picked[2];
        let matched = subject_affinity(third.archetype, &lower) > 0;
        assert_eq!(third.role, if matched { "subject_fit" } else { "alternative" }, "{mode:?} {subject:?} {}", third.archetype.id);
        for item in &picked {
            assert_eq!(item.subject_match, subject_affinity(item.archetype, &lower) > 0, "{subject:?} {}", item.archetype.id);
            assert_eq!(item.subject_match, !item.matched_tags.is_empty());
        }
        let json = directions_json_from(mode, subject, &picked);
        let markdown = directions_markdown_from(mode, subject, &picked);
        for (index, item) in picked.iter().enumerate() {
            let entry = &json["directions"][index];
            assert_eq!(entry["role"], item.role);
            assert_eq!(entry["subject_match"], item.subject_match);
            assert_eq!(entry["archetype"]["id"], item.archetype.id);
            assert_eq!(entry["reason"], item.reason());
            assert!(markdown.contains(&format!("(`{}` — role: `{}`)\n   - Why: {}\n", item.archetype.id, item.role, item.reason())), "{markdown}");
        }
        assert_eq!(markdown.contains("subject_fit"), matched, "{subject:?}: {markdown}");
        // Each reason speaks only of its own direction, so no two reasons contradict each other.
        for item in &picked {
            let reason = item.reason();
            let claimed: Vec<&str> = reason
                .split_once("Its style tags match the subject: ")
                .map(|(_, tags)| tags.trim_end_matches('.').split(", ").collect())
                .unwrap_or_default();
            assert_eq!(claimed, item.matched_tags, "{subject:?}: {reason}");
            assert_eq!(reason.contains("do not match the subject"), item.role == "alternative" && !lower.is_empty(), "{reason}");
            assert_eq!(reason.starts_with("Contrast pick"), item.role == "alternative", "{reason}");
            for word in ["No style tag matched", "Quietest", "Boldest", "of the three", "also match"] {
                assert!(!reason.contains(word), "{reason}");
            }
        }
        picked
    }

    #[test]
    fn the_third_direction_is_a_subject_fit_only_when_it_matches_the_subject() {
        let none: Vec<String> = Vec::new();
        // No tag matches: described as a general alternative in JSON and markdown alike.
        let birds = assert_third_slot_consistent(DesignMode::Read, "조류 충돌 예방", &none);
        assert_eq!(birds[2].role, "alternative");
        assert!(!birds[2].subject_match);
        assert_eq!(assert_third_slot_consistent(DesignMode::Read, "", &none)[2].role, "alternative");
        assert_eq!(assert_third_slot_consistent(DesignMode::Persuade, "   ", &none)[2].role, "alternative");
        // A matching subject: espresso-craft matches on two tags.
        let coffee = assert_third_slot_consistent(DesignMode::Persuade, "artisan coffee roastery", &none);
        assert_eq!((coffee[2].archetype.id, coffee[2].role), ("espresso-craft", "subject_fit"));
        assert_eq!(coffee[2].matched_tags, ["coffee", "roastery", "artisan"]);
        // Korean tags match a whole eojeol, alone or with one particle; English tags need whole words.
        assert_eq!(assert_third_slot_consistent(DesignMode::Persuade, "커피 로스터리", &none)[2].role, "subject_fit");
        assert_eq!(assert_third_slot_consistent(DesignMode::Persuade, "커피를 볶는 집", &none)[2].role, "subject_fit");
        assert_eq!(assert_third_slot_consistent(DesignMode::Persuade, "커피숍 오픈", &none)[2].role, "alternative");
        assert_eq!(assert_third_slot_consistent(DesignMode::Persuade, "coffeehouses", &none)[2].role, "alternative");
        assert_eq!(assert_third_slot_consistent(DesignMode::Persuade, "COFFEE", &none)[2].role, "subject_fit");
        let tag_of = |id: &str| ARCHETYPES.iter().find(|a| a.id == id).expect(id);
        for (id, subject, count) in [
            ("terracotta-atelier", "카페인 줄이기", 0),
            ("terracotta-atelier", "카페에서 만나요", 1),
            ("espresso-craft", "장인어른 생신", 0),
            ("espresso-craft", "장인의 커피", 2),
            ("slate-workbench", "관리비 고지서", 0),
            ("slate-workbench", "업무 관리", 2),
            ("vermilion-zine", "Wall Street", 1),
            ("vermilion-zine", "streetwear", 0),
            ("espresso-craft", "coffee용 포스터", 1),
        ] {
            assert_eq!(subject_affinity(tag_of(id), &subject.to_lowercase()), count, "{id} / {subject}");
        }
        // A subject that matches only archetypes outside the mode does not make the third slot a fit.
        assert_eq!(assert_third_slot_consistent(DesignMode::Read, "coffee roastery", &none)[2].role, "alternative");
        assert_eq!(assert_third_slot_consistent(DesignMode::Operate, "wine gala invitation", &none)[2].role, "alternative");
        // `recent` is history, not evidence: a matching archetype in recent still matches, an unmatched subject stays unmatched.
        let coffee_recent = assert_third_slot_consistent(DesignMode::Persuade, "coffee", &["espresso-craft".to_owned()]);
        assert_eq!((coffee_recent[2].archetype.id, coffee_recent[2].role), ("espresso-craft", "subject_fit"));
        let read_ids: Vec<String> = ARCHETYPES.iter().filter(|a| a.modes.contains(&DesignMode::Read)).map(|a| a.id.to_owned()).collect();
        assert_eq!(assert_third_slot_consistent(DesignMode::Read, "조류 충돌 예방", &read_ids)[2].role, "alternative");

        // The only matching archetype of the mode already took slot 1: the third slot is not a fit.
        let mut cases = 0;
        for mode in [DesignMode::Persuade, DesignMode::Operate, DesignMode::Read, DesignMode::Experience] {
            let pool: Vec<&VisualArchetype> = ARCHETYPES.iter().filter(|a| a.modes.contains(&mode)).collect();
            let restrained: Vec<&VisualArchetype> = pool
                .iter()
                .copied()
                .filter(|a| matches!(a.color_strategy, ColorStrategy::Restrained | ColorStrategy::Committed) && a.polarity == Polarity::Light)
                .collect();
            for only in &restrained {
                for tag in only.tags {
                    if pool.iter().filter(|a| subject_affinity(a, tag) > 0).count() != 1 {
                        continue;
                    }
                    let recent: Vec<String> = restrained.iter().filter(|a| a.id != only.id).map(|a| a.id.to_owned()).collect();
                    let picked = assert_third_slot_consistent(mode, tag, &recent);
                    assert_eq!(picked[0].archetype.id, only.id, "{mode:?} {tag}");
                    assert!(picked[0].subject_match, "{mode:?} {tag}");
                    assert_eq!(picked[2].role, "alternative", "{mode:?} {tag}");
                    cases += 1;
                }
            }
        }
        assert!(cases >= 4, "expected slot-1-only matches to exercise, found {cases}");

        // Every tag of every archetype, in every mode, with and without history: role, flag, JSON and markdown agree.
        for mode in [DesignMode::Persuade, DesignMode::Operate, DesignMode::Read, DesignMode::Experience] {
            for archetype in ARCHETYPES {
                for tag in archetype.tags {
                    let first = assert_third_slot_consistent(mode, tag, &none);
                    let recent: Vec<String> = first.iter().map(|d| d.archetype.id.to_owned()).collect();
                    assert_third_slot_consistent(mode, tag, &recent);
                    assert_third_slot_consistent(mode, &format!("{tag} 행사 포스터"), &none);
                }
            }
        }
    }
}
