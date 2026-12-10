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
            Self::Persuade => "Mode: Persuade (landing page, poster, social post, pitch). Do not collapse to a plain white minimal report: Committed, Full, or Drenched colour grounds are encouraged when contrast stays WCAG-compliant (>= 4.5:1 body, >= 3.0:1 large text). Use a bold typographic scale (>= 2.5x headline-to-body ratio), one clear focal anchor, and generous negative space. When no brand palette or visual reference is given, call design_guide with topic directions (mode persuade) and preview 3 distinct directions with proposal_create and proposal_preview before full build.",
            Self::Operate => "Mode: Operate (mobile screen, app UI, dashboard, interactive tool). Prioritize scanability, clarity, and ergonomics over drama: use a Restrained palette (clean neutral surfaces + one functional accent for primary actions/states), keep interactive controls at least 44 x 44 px, body text at least 14 px, and show elevation once (a hairline or a soft shadow, never both).",
            Self::Read => "Mode: Read (document, paper diagram, paper figure, reading-first slides). Prioritize effortless comprehension: clean neutral grounds, objective or functional colour (Okabe-Ito for plots, soft role tints for diagrams), clear heading scale (>= 1.25x per level), comfortable line lengths, generous outer margins, and zero decorative clutter.",
            Self::Experience => "Mode: Experience (showcase, portfolio, gallery, editorial feature). Let the subject visual or typography command the frame with minimal chrome. Committed, Full, or Drenched grounds and asymmetric editorial rhythms are encouraged when legibility invariants hold. When no reference is given, call design_guide with topic directions (mode experience) and compare 3 distinct directions with proposal_create and proposal_preview.",
        }
    }

    /// Whether this mode benefits from the 3-direction explore-then-build proposal preview workflow.
    pub fn prefers_exploration(self) -> bool {
        matches!(self, Self::Persuade | Self::Experience)
    }
}

/// Matches an ASCII keyword on whole-word boundaries (preventing `"app"` in `"happy"` or
/// `"art"` in `"startup"`), while allowing substring matching for non-ASCII / Korean words
/// where grammatical particles attach directly.
fn matches_keyword(lower: &str, keyword: &str) -> bool {
    if !keyword.is_ascii() {
        return lower.contains(keyword);
    }
    lower.match_indices(keyword).any(|(start, _)| {
        let before = lower[..start].chars().next_back();
        let after = lower[start + keyword.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    })
}

/// Infer the best-fit design mode from artifact kind and title/prompt hint.
pub fn mode_for(kind: ArtifactKind, hint: &str) -> DesignMode {
    let lower = hint.to_lowercase();
    let has_any = |words: &[&str]| words.iter().any(|w| matches_keyword(&lower, w));
    match kind {
        ArtifactKind::Docx | ArtifactKind::Hwpx | ArtifactKind::Hwp | ArtifactKind::Figure | ArtifactKind::Xlsx | ArtifactKind::Xlsm => {
            DesignMode::Read
        }
        ArtifactKind::Slides => {
            if has_any(&["pitch", "keynote", "launch", "발표", "피치", "론칭", "소개서", "제안서"]) {
                DesignMode::Persuade
            } else {
                DesignMode::Read
            }
        }
        ArtifactKind::WebCode => {
            if has_any(&["dashboard", "admin", "app", "settings", "form", "login", "대시보드", "관리자", "앱", "로그인"]) {
                DesignMode::Operate
            } else if has_any(&["portfolio", "gallery", "showcase", "exhibition", "포트폴리오", "전시", "쇼케이스"]) {
                DesignMode::Experience
            } else {
                DesignMode::Persuade
            }
        }
        ArtifactKind::Canvas => {
            if crate::manual::mentions_paper_figure(hint)
                || has_any(&["resume", "report", "whitepaper", "이력서", "보고서", "문서"])
            {
                DesignMode::Read
            } else if has_any(&[
                "portfolio", "showcase", "gallery", "exhibition", "lookbook", "museum", "art",
                "포트폴리오", "쇼케이스", "전시", "갤러리", "화보",
            ]) {
                DesignMode::Experience
            } else if has_any(&[
                "mobile", "screen", "app", "dashboard", "login", "ui", "settings", "console", "tool", "form",
                "모바일", "화면", "앱", "대시보드", "로그인", "설정",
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
    VisualArchetype {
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
    },
];

/// One selected direction with its diversity role (`restrained`, `bold`, or `subject_fit`).
#[derive(Debug, Clone, Serialize)]
pub struct SelectedDirection {
    pub role: &'static str,
    pub archetype: &'static VisualArchetype,
}

/// Deterministic FNV-1a 64-bit hash so identical inputs always select the same 3 directions offline.
fn fnv1a(text: &str) -> u64 {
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

fn subject_affinity(archetype: &VisualArchetype, subject_lower: &str) -> usize {
    if subject_lower.is_empty() {
        return 0;
    }
    archetype
        .tags
        .iter()
        .filter(|tag| matches_keyword(subject_lower, tag))
        .count()
}

/// Selects 3 maximally distinct directions (`restrained`, `bold`, `subject_fit`) deterministically from the
/// local archetype pool, preferring archetypes that match `mode` and avoiding IDs in `recent`.
pub fn select_directions(mode: DesignMode, subject: &str, recent: &[String]) -> Vec<SelectedDirection> {
    let recent_set: BTreeSet<&str> = recent.iter().map(String::as_str).collect();
    let subject_lower = subject.trim().to_lowercase();
    let seed = fnv1a(&format!("{}|{}", mode.as_str(), subject_lower));

    let mode_pool: Vec<&VisualArchetype> = ARCHETYPES.iter().filter(|a| a.modes.contains(&mode)).collect();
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
        let remaining_for_fit: Vec<&VisualArchetype> = ARCHETYPES
            .iter()
            .filter(|a| a.id != slot1.id && a.id != slot2.id)
            .filter(|a| a.modes.contains(&mode))
            .collect();
        let fit_pool = if remaining_for_fit.is_empty() {
            ARCHETYPES.iter().filter(|a| a.id != slot1.id && a.id != slot2.id).collect()
        } else {
            fresh_first(&remaining_for_fit)
        };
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

    vec![
        SelectedDirection { role: "restrained", archetype: slot1 },
        SelectedDirection { role: "bold", archetype: slot2 },
        SelectedDirection { role: "subject_fit", archetype: slot3 },
    ]
}

/// Structured JSON payload built from pre-selected directions (`MCP-03` avoids double selection).
pub fn directions_json_from(mode: DesignMode, subject: &str, picked: &[SelectedDirection]) -> Value {
    json!({
        "mode": mode.as_str(),
        "mode_guidance": mode.guidance(),
        "subject": subject,
        "prefers_exploration": mode.prefers_exploration(),
        "directions": picked,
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
            "{}. **{}** (`{}` — role: `{}`)\n   - Strategy: `{:?}` · Polarity: `{:?}` · Temperature: `{:?}` · Typography: `{:?}` ({} / {}, headline scale {:.2}x) · Elevation: `{:?}` · Rhythm: `{:?}` · Radius: {} px\n   - Palette: ground `{}`, surface `{}`, ink `{}`, muted `{}`, accent `{}`, on_accent `{}`, hairline `{}`\n   - Direction: {}\n",
            idx + 1,
            a.name,
            a.id,
            item.role,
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
            "\nNext step (Explore stage): create 3 real-content hero/cover previews using `proposal_create` (one per direction, no placeholder labels like \"Option A\"), render each with `proposal_preview` (`page_index: 0`) + `asset_read`, let the user choose or remix one, and apply the winning proposal with `proposal_apply` before building the rest of the artifact.\n",
        );
    } else {
        out.push_str(
            "\nNext step: pick the best-fit direction above, set its palette as design tokens (`put_token` on Canvas or `set_theme` on Slides), and build cleanly with `artifact_validate` + `render_get`.\n",
        );
    }
    out
}

/// Human/agent-readable markdown summary of 3 selected directions + Canvas/Slides proposal instructions.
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
    fn mode_for_routes_different_tasks_to_distinct_modes() {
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
    }
}
