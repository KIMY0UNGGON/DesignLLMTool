//! Five-colour palettes (`design_guide` topic `palette`): three recommended ones for a mode and subject, or one generated from a
//! seed colour with a colour scheme. Deterministic and offline: the same input gives the same palettes.
//!
//! Every palette holds the same five roles and the same contrast floor: `ink` at least 4.5:1 on `ground` and on `surface`,
//! `accent` and `secondary` at least 3.0:1 on both, and the suggested button label at least 4.5:1 on the accent.

use crate::design_history::{hue_bucket, HUE_BUCKETS};
use crate::directions::{fnv1a, tag_matches, DesignMode};
use designllm_contracts::color::{self, Rgba};
use designllm_contracts::{DltError, DltResult};
use serde::Serialize;
use serde_json::{json, Value};

/// Topic name of `design_guide`.
pub const TOPIC: &str = "palette";
const INK_MIN: f64 = 4.5;
const ACCENT_MIN: f64 = 3.0;

/// How the accent, secondary and tint hues relate to the seed hue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scheme {
    Monochromatic,
    Analogous,
    Complementary,
    SplitComplementary,
    Triadic,
    NeutralAccent,
}

impl Scheme {
    pub const ALL: [Scheme; 6] =
        [Scheme::Monochromatic, Scheme::Analogous, Scheme::Complementary, Scheme::SplitComplementary, Scheme::Triadic, Scheme::NeutralAccent];

    pub fn as_str(self) -> &'static str {
        match self {
            Scheme::Monochromatic => "monochromatic",
            Scheme::Analogous => "analogous",
            Scheme::Complementary => "complementary",
            Scheme::SplitComplementary => "split_complementary",
            Scheme::Triadic => "triadic",
            Scheme::NeutralAccent => "neutral_accent",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let name = text.trim().to_ascii_lowercase().replace(['-', ' '], "_");
        Self::ALL.into_iter().find(|scheme| scheme.as_str() == name)
    }

    /// Degrees from the seed hue to the secondary colour's hue and to the hue that tints the surface.
    fn turns(self) -> (f64, f64) {
        match self {
            Scheme::Monochromatic | Scheme::NeutralAccent => (0.0, 0.0),
            Scheme::Analogous => (30.0, 330.0),
            Scheme::Complementary => (180.0, 0.0),
            Scheme::SplitComplementary => (150.0, 210.0),
            Scheme::Triadic => (120.0, 240.0),
        }
    }

    /// The scheme a seed colour gets when none is asked for.
    fn default_for(mode: DesignMode) -> Self {
        Self::order_for(mode)[0]
    }

    /// The schemes of the three recommended palettes.
    fn order_for(mode: DesignMode) -> [Scheme; 3] {
        match mode {
            DesignMode::Persuade => [Scheme::Complementary, Scheme::SplitComplementary, Scheme::Triadic],
            DesignMode::Operate => [Scheme::NeutralAccent, Scheme::Analogous, Scheme::Monochromatic],
            DesignMode::Read => [Scheme::NeutralAccent, Scheme::Monochromatic, Scheme::Analogous],
            DesignMode::Experience => [Scheme::SplitComplementary, Scheme::Monochromatic, Scheme::Triadic],
        }
    }
}

/// Whether the page is light with dark text or the reverse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GroundPolarity {
    Light,
    Dark,
}

impl GroundPolarity {
    pub fn as_str(self) -> &'static str {
        match self {
            GroundPolarity::Light => "light",
            GroundPolarity::Dark => "dark",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "light" => Some(GroundPolarity::Light),
            "dark" => Some(GroundPolarity::Dark),
            _ => None,
        }
    }
}

/// The five roles: name, share of the page in percent, and use.
pub const ROLES: [(&str, u8, &str); 5] = [
    ("ground", 60, "Page or slide background."),
    ("surface", 25, "Cards, panels, table headers and input fields on the ground."),
    ("ink", 10, "Headings and body text on ground and surface."),
    ("accent", 3, "The one thing to act on or look at: primary button, key figure, active state."),
    ("secondary", 2, "Supporting marks: a second data series, tags, links, icons. Never competes with the accent."),
];

/// The five colours, `#RRGGBB`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PaletteColors {
    pub ground: String,
    pub surface: String,
    pub ink: String,
    pub accent: String,
    pub secondary: String,
}

impl PaletteColors {
    /// The colours in the order of [`ROLES`].
    fn in_order(&self) -> [&str; 5] {
        [&self.ground, &self.surface, &self.ink, &self.accent, &self.secondary]
    }
}

/// WCAG 2.1 contrast ratios, rounded down to two decimals so that a printed 4.5 is never less.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PaletteContrast {
    pub ink_on_ground: f64,
    pub ink_on_surface: f64,
    pub accent_on_ground: f64,
    pub accent_on_surface: f64,
    pub secondary_on_ground: f64,
    pub secondary_on_surface: f64,
    /// The role to use for text on an accent fill, and its ratio.
    pub text_on_accent: &'static str,
    pub text_on_accent_ratio: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Palette {
    pub name: String,
    pub scheme: Scheme,
    pub polarity: GroundPolarity,
    pub seed_color: String,
    /// Whether the accent is the seed moved in lightness to reach its contrast floor.
    pub seed_adjusted: bool,
    pub colors: PaletteColors,
    pub contrast: PaletteContrast,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// The colour of a hue in degrees, a saturation and a lightness (`0.0..=1.0`).
fn hsl(hue: f64, saturation: f64, lightness: f64) -> Rgba {
    Rgba::from_rgb(color::rgb_of_unit(color::hsl_to_rgb([hue.rem_euclid(360.0) / 360.0, saturation.clamp(0.0, 1.0), lightness.clamp(0.0, 1.0)])))
}

/// Hue in degrees, saturation and lightness.
fn hsl_of(rgba: Rgba) -> (f64, f64, f64) {
    let [hue, saturation, lightness] = color::rgb_to_hsl(color::unit_rgb(rgba.rgb()));
    (hue * 360.0, saturation, lightness)
}

fn hex_ratio(a: Rgba, b: Rgba) -> f64 {
    (a.contrast_ratio(b) * 100.0).floor() / 100.0
}

/// `color`, moved in lightness away from the grounds until it reaches `least` on each of them. Black on a light ground and white
/// on a dark one end the search.
fn with_contrast(color: Rgba, grounds: &[Rgba], polarity: GroundPolarity, least: f64) -> Rgba {
    let enough = |candidate: Rgba| grounds.iter().all(|ground| candidate.contrast_ratio(*ground) >= least);
    if enough(color) {
        return color;
    }
    let (hue, saturation, lightness) = hsl_of(color);
    let step = if polarity == GroundPolarity::Light { -0.01 } else { 0.01 };
    (1..=100).map(|n| hsl(hue, saturation, lightness + step * f64::from(n))).find(|candidate| enough(*candidate)).unwrap_or(match polarity {
        GroundPolarity::Light => Rgba::BLACK,
        GroundPolarity::Dark => Rgba::WHITE,
    })
}

/// A page tint of `hue`. Light tints stay below the saturation at which a warm off-white reads as the stock cream ground.
fn tint(hue: f64, saturation: f64, lightness: f64) -> Rgba {
    (0..=20).map(|n| hsl(hue, saturation - 0.01 * f64::from(n), lightness)).find(|color| lightness < 0.5 || hsl_of(*color).1 < 0.15).unwrap_or(hsl(0.0, 0.0, lightness))
}

fn is_stock(color: Rgba) -> bool {
    let hex = color.to_hex();
    designllm_quality::stock_color(&hex).is_some() || designllm_quality::navy(&hex)
}

/// A colour of about `hue`, `saturation` and `lightness` with at least [`ACCENT_MIN`] on both backgrounds that is no stock default and no
/// dark navy: the hue turns in small steps until one fits.
fn own_color(hue: f64, saturation: f64, lightness: f64, grounds: &[Rgba], polarity: GroundPolarity) -> Rgba {
    let at = |turn: f64| with_contrast(hsl(hue + turn, saturation, lightness), grounds, polarity, ACCENT_MIN);
    [0.0, 5.0, -5.0, 10.0, -10.0, 15.0, -15.0].into_iter().map(at).find(|color| !is_stock(*color)).unwrap_or_else(|| {
        // A dark hue inside the navy range: greyer until it is no navy.
        (1..=20).map(|n| with_contrast(hsl(hue, saturation - 0.04 * f64::from(n), lightness), grounds, polarity, ACCENT_MIN)).find(|color| !is_stock(*color)).unwrap_or(at(0.0))
    })
}

/// The palette of `seed` in `scheme` and `polarity`. The accent is the seed itself where it has the contrast.
pub fn generate(seed: Rgba, scheme: Scheme, polarity: GroundPolarity) -> Palette {
    let seed = Rgba::from_rgb(seed.rgb());
    let (hue, saturation, _) = hsl_of(seed);
    let grey_seed = saturation < 0.05;
    let (secondary_turn, surface_turn) = scheme.turns();
    let tinted = scheme != Scheme::NeutralAccent && !grey_seed;
    let page_tint = if tinted { 0.12 } else { 0.0 };
    let (ground, surface, ink) = match polarity {
        GroundPolarity::Light => (tint(hue, page_tint, 0.975), tint(hue + surface_turn, page_tint, 0.93), hsl(hue, page_tint, 0.10)),
        GroundPolarity::Dark => (tint(hue, page_tint, 0.075), tint(hue + surface_turn, page_tint, 0.135), hsl(hue, page_tint / 2.0, 0.95)),
    };
    let ink = with_contrast(ink, &[ground, surface], polarity, INK_MIN);
    let grounds = [ground, surface];
    let mut accent = with_contrast(seed, &grounds, polarity, ACCENT_MIN);
    if accent.contrast_ratio(ground).max(accent.contrast_ratio(ink)) < INK_MIN {
        accent = with_contrast(accent, &grounds, polarity, INK_MIN);
    }
    let accent_lightness = hsl_of(accent).2;

    let same_hue = secondary_turn == 0.0 || grey_seed;
    let mut secondary = if same_hue {
        // The same hue again: set apart by lightness, greyer in a neutral scheme.
        let apart = if polarity == GroundPolarity::Light { -0.18 } else { 0.18 };
        let lightness = if (0.12..=0.92).contains(&(accent_lightness + apart)) { accent_lightness + apart } else { accent_lightness - apart };
        let greyer = if scheme == Scheme::NeutralAccent { saturation * 0.15 } else { saturation * 0.7 };
        own_color(hue, greyer, lightness, &grounds, polarity)
    } else {
        own_color(hue + secondary_turn, saturation.min(0.6), accent_lightness, &grounds, polarity)
    };

    // A near-black or near-white seed can round a hue rotation back to the same RGB triplet.
    if secondary == accent {
        let lightness = if polarity == GroundPolarity::Light { 0.30 } else { 0.70 };
        secondary = own_color(hue + secondary_turn, 0.4, lightness, &grounds, polarity);
    }
    // Keep all five roles distinct even when a supplied neutral equals the default ink.
    let ink = if ink == accent || ink == secondary {
        let shades = if polarity == GroundPolarity::Light { [0, 4, 8] } else { [255, 251, 247] };
        shades.map(|v| Rgba::from_rgb([v; 3])).into_iter().find(|c| *c != accent && *c != secondary).unwrap()
    } else {
        ink
    };
    let (on_ground, on_ink) = (accent.contrast_ratio(ground), accent.contrast_ratio(ink));
    let (text_on_accent, best) = if on_ground >= on_ink { ("ground", on_ground) } else { ("ink", on_ink) };
    let mut notes = Vec::new();
    if accent != seed {
        notes.push(format!("The seed {} was adjusted in lightness to meet 3:1 on both backgrounds and 4.5:1 for the button label. Keep the exact seed for the logo only.", seed.to_hex()));
    }
    if let Some(stock) = designllm_quality::stock_color(&accent.to_hex()) {
        notes.push(format!("The accent is close to {stock}, a stock default; fine for a given brand colour, otherwise choose another seed."));
    }
    if grey_seed && scheme != Scheme::NeutralAccent {
        notes.push("The seed is a grey and has no hue to build the scheme on, so the palette stays neutral.".to_owned());
    }
    Palette {
        name: format!("{} {}, {}", hue_bucket(&accent.to_hex()), scheme.as_str().replace('_', " "), polarity.as_str()),
        scheme,
        polarity,
        seed_color: seed.to_hex(),
        seed_adjusted: accent != seed,
        contrast: PaletteContrast {
            ink_on_ground: hex_ratio(ink, ground),
            ink_on_surface: hex_ratio(ink, surface),
            accent_on_ground: hex_ratio(accent, ground),
            accent_on_surface: hex_ratio(accent, surface),
            secondary_on_ground: hex_ratio(secondary, ground),
            secondary_on_surface: hex_ratio(secondary, surface),
            text_on_accent,
            text_on_accent_ratio: (best * 100.0).floor() / 100.0,
        },
        colors: PaletteColors { ground: ground.to_hex(), surface: surface.to_hex(), ink: ink.to_hex(), accent: accent.to_hex(), secondary: secondary.to_hex() },
        notes,
    }
}

/// Subject words with a hue readers expect of them, in degrees.
const SUBJECT_HUES: &[(f64, &[&str])] = &[
    (25.0, &["coffee", "cafe", "bakery", "wood", "craft", "커피", "카페", "베이커리", "목공", "공예"]),
    (10.0, &["food", "restaurant", "pizza", "spicy", "음식", "맛집", "식당", "레스토랑"]),
    (45.0, &["kids", "children", "toy", "summer", "sun", "gold", "어린이", "키즈", "여름", "태양"]),
    (140.0, &["nature", "eco", "forest", "garden", "farm", "plant", "sustainability", "자연", "환경", "친환경", "숲", "정원", "농장", "식물"]),
    (175.0, &["health", "medical", "clinic", "hospital", "wellness", "건강", "의료", "병원", "웰니스"]),
    (200.0, &["ocean", "sea", "water", "travel", "marine", "바다", "해양", "여행", "물"]),
    (225.0, &["finance", "bank", "law", "security", "tech", "software", "금융", "은행", "법률", "보안", "기술"]),
    (280.0, &["music", "concert", "night", "game", "음악", "콘서트", "공연", "게임"]),
    (335.0, &["beauty", "fashion", "wedding", "festival", "love", "뷰티", "패션", "웨딩", "결혼식", "축제"]),
];

fn subject_hue(subject_lower: &str) -> Option<f64> {
    SUBJECT_HUES.iter().find(|(_, words)| words.iter().any(|word| tag_matches(subject_lower, word))).map(|(hue, _)| *hue)
}

fn hue_distance(a: f64, b: f64) -> f64 {
    let apart = (a - b).rem_euclid(360.0);
    apart.min(360.0 - apart)
}

/// Three palettes for `mode` and `subject`, in different hue families, schemes and polarities (an asked `scheme` or `polarity`
/// holds for all three). Hue families in `avoid` are left out, as are stock default colours.
pub fn recommend(mode: DesignMode, subject: &str, scheme: Option<Scheme>, polarity: Option<GroundPolarity>, avoid: &[String]) -> Vec<Palette> {
    let subject: String = subject.trim().chars().take(1000).collect::<String>().to_lowercase();
    let hash = fnv1a(&format!("palette|{}|{subject}", mode.as_str()));
    let (saturation, lightness) = match mode {
        DesignMode::Persuade => (0.72, 0.45),
        DesignMode::Operate => (0.52, 0.40),
        DesignMode::Read => (0.40, 0.37),
        DesignMode::Experience => (0.60, 0.42),
    };
    let polarities = match mode {
        DesignMode::Read | DesignMode::Operate => [GroundPolarity::Light, GroundPolarity::Light, GroundPolarity::Dark],
        DesignMode::Persuade | DesignMode::Experience => [GroundPolarity::Light, GroundPolarity::Dark, GroundPolarity::Light],
    };
    let wanted = subject_hue(&subject).unwrap_or((hash % 360) as f64);
    let mut picked: Vec<(f64, Palette)> = Vec::new();
    for (slot, default_polarity) in polarities.into_iter().enumerate() {
        let slot_scheme = scheme.unwrap_or(Scheme::order_for(mode)[slot]);
        let slot_polarity = polarity.unwrap_or(default_polarity);
        let candidate = |family: usize| {
            // The wanted hue itself in its own family, else the family's middle.
            let middle = family as f64 * 30.0;
            let hue = if hue_distance(middle, wanted) < 15.0 { wanted } else { middle };
            let base = generate(Rgba::BLACK, slot_scheme, slot_polarity);
            let ground = color::parse_hex(&base.colors.ground).unwrap_or(Rgba::WHITE);
            let lightness = if slot_polarity == GroundPolarity::Dark { lightness + 0.18 } else { lightness };
            // A little above the floor: the tinted ground of the final palette is not quite this grey one.
            let seed = with_contrast(own_color(hue, saturation, lightness, &[ground], slot_polarity), &[ground], slot_polarity, ACCENT_MIN + 0.3);
            (hsl_of(seed).0, generate(seed, slot_scheme, slot_polarity))
        };
        let usable = |fresh_only: bool| -> Vec<(f64, Palette)> {
            (0..HUE_BUCKETS.len())
                .map(candidate)
                .filter(|(_, palette)| {
                    let family = hue_bucket(&palette.colors.accent);
                    !picked.iter().any(|(_, other)| hue_bucket(&other.colors.accent) == family)
                        && (!fresh_only || !avoid.iter().any(|used| used == family))
                        && designllm_quality::stock_color(&palette.colors.accent).is_none()
                })
                .collect()
        };
        let mut options = usable(true);
        if options.is_empty() {
            options = usable(false);
        }
        // The first palette is nearest to the subject's hue, each other one farthest from those already picked.
        let score = |hue: f64| match picked.is_empty() {
            true => -hue_distance(hue, wanted),
            false => picked.iter().map(|(other, _)| hue_distance(hue, *other)).fold(f64::MAX, f64::min),
        };
        if let Some(best) = options.into_iter().max_by(|(a, _), (b, _)| score(*a).total_cmp(&score(*b))) {
            picked.push(best);
        }
    }
    picked.into_iter().map(|(_, palette)| palette).collect()
}

/// The `design_guide` arguments of topic `palette`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Request<'a> {
    pub seed_color: Option<&'a str>,
    pub scheme: Option<&'a str>,
    pub polarity: Option<&'a str>,
}

impl Request<'_> {
    /// The palettes asked for: one from the seed colour, else three recommended ones.
    pub fn palettes(self, mode: DesignMode, subject: &str, avoid: &[String]) -> DltResult<Vec<Palette>> {
        let scheme = match self.scheme {
            Some(text) => Some(Scheme::parse(text).ok_or_else(|| DltError::invalid(format!("unknown scheme {text}; use one of {}", Scheme::ALL.map(Scheme::as_str).join(", "))))?),
            None => None,
        };
        let polarity = match self.polarity {
            Some(text) => Some(GroundPolarity::parse(text).ok_or_else(|| DltError::invalid(format!("unknown polarity {text}; use light or dark")))?),
            None => None,
        };
        let Some(seed) = self.seed_color else { return Ok(recommend(mode, subject, scheme, polarity, avoid)) };
        let seed = seed.trim();
        let parsed = color::parse_hex(seed).or_else(|| color::parse_hex(&format!("#{seed}"))).ok_or_else(|| DltError::invalid(format!("seed_color must be a hex colour such as #2F5D62, got {seed}")))?;
        Ok(vec![generate(parsed, scheme.unwrap_or(Scheme::default_for(mode)), polarity.unwrap_or(GroundPolarity::Light))])
    }
}

impl Palette {
    /// The palette with the same seed and scheme on the other ground.
    fn dark_counterpart(&self) -> Palette {
        let seed = color::parse_hex(&self.seed_color).unwrap_or(Rgba::BLACK);
        generate(seed, self.scheme, GroundPolarity::Dark)
    }

    /// Ready-to-send forms: the Canvas tokens, the Slides theme and the CSS custom properties.
    pub fn apply(&self) -> Value {
        // Canvas shows the light values unless the document is switched to dark, so they hold the palette itself.
        let dark = match self.polarity {
            GroundPolarity::Light => self.dark_counterpart().colors,
            GroundPolarity::Dark => self.colors.clone(),
        };
        let tokens: Vec<Value> = ROLES
            .iter()
            .zip(self.colors.in_order().into_iter().zip(dark.in_order()))
            .map(|((role, _, _), (light, dark))| {
                let name = format!("{}{}", role[..1].to_uppercase(), &role[1..]);
                json!({ "op": "put_token", "token_id": role, "name": name, "values": { "kind": "color", "light": light, "dark": dark } })
            })
            .collect();
        let c = &self.colors;
        let parse = |hex: &str| color::parse_hex(hex).unwrap_or(Rgba::BLACK);
        let mix = |a: &str, b: &str| {
            let (a, b) = (parse(a).rgb(), parse(b).rgb());
            let channel = |i: usize| ((f64::from(a[i]) * 0.65) + (f64::from(b[i]) * 0.35)).round() as u8;
            Rgba::from_rgb([channel(0), channel(1), channel(2)]).to_hex()
        };
        let theme = json!({ "op": "set_theme", "patch": { "colors": {
            "dk1": c.ink, "lt1": c.ground, "dk2": c.ink, "lt2": c.surface, "accent1": c.accent, "accent2": c.secondary,
            "accent3": mix(&c.accent, &c.ink), "accent4": mix(&c.secondary, &c.ink), "accent5": mix(&c.accent, &c.ground), "accent6": mix(&c.secondary, &c.ground),
            "hlink": c.accent, "folHlink": c.secondary,
        } } });
        let properties: Vec<String> = ROLES.iter().zip(c.in_order()).map(|((role, _, _), hex)| format!("  --color-{role}: {hex};")).collect();
        json!({
            "canvas": { "allowed_intents": ["design"], "operations": tokens },
            "slides": { "allowed_intents": ["design"], "operations": [theme] },
            "webcode": { "css": format!(":root {{\n  color-scheme: {};\n{}\n}}", self.polarity.as_str(), properties.join("\n")) },
        })
    }
}

/// The structured answer: the roles once, then each palette with its ready-to-send forms.
pub fn payload(mode: DesignMode, subject: &str, palettes: &[Palette], generated: bool) -> Value {
    let roles: Vec<Value> = ROLES.iter().map(|(role, percent, usage)| json!({ "role": role, "usage_percent": percent, "description": usage })).collect();
    let items: Vec<Value> = palettes
        .iter()
        .map(|palette| {
            let mut item = json!(palette);
            item["apply"] = palette.apply();
            item
        })
        .collect();
    json!({
        "topic": TOPIC,
        "action": if generated { "generated" } else { "recommended" },
        "mode": mode.as_str(),
        "subject": subject,
        "roles": roles,
        "palettes": items,
    })
}

/// The compact Markdown answer.
pub fn markdown(mode: DesignMode, subject: &str, palettes: &[Palette], generated: bool) -> String {
    let subject = if subject.trim().is_empty() { "general" } else { subject.trim() };
    let usage: Vec<String> = ROLES.iter().map(|(role, percent, _)| format!("{role} {percent}%")).collect();
    let mut out = format!("# 5-color palette — mode `{}` (subject: {subject})\n\nUsage: {}.\n\n| Palette | ground | surface | ink | accent | secondary |\n|---|---|---|---|---|---|\n", mode.as_str(), usage.join(", "));
    for (index, palette) in palettes.iter().enumerate() {
        out.push_str(&format!("| {}. {} | `{}` |\n", index + 1, palette.name, palette.colors.in_order().join("` | `")));
    }
    out.push('\n');
    for (index, palette) in palettes.iter().enumerate() {
        let c = &palette.contrast;
        out.push_str(&format!(
            "{}. Contrast: ink {:.2}:1 on ground, {:.2}:1 on surface; accent {:.2}:1 and secondary {:.2}:1 on ground ({:.2}:1 and {:.2}:1 on surface); text on an accent fill: {} ({:.2}:1).\n",
            index + 1, c.ink_on_ground, c.ink_on_surface, c.accent_on_ground, c.secondary_on_ground, c.accent_on_surface, c.secondary_on_surface, c.text_on_accent, c.text_on_accent_ratio
        ));
        for note in &palette.notes {
            out.push_str(&format!("   - {note}\n"));
        }
    }
    let choose = if generated { "" } else { "Pick the palette that fits the subject, tell the user which one, then apply it. " };
    out.push_str(&format!(
        "\n{choose}Apply with changes_apply (allowed_intents [\"design\"]): `structuredContent.palettes[n].apply` holds the Canvas put_token operations, the Slides set_theme operation and the WebCode `:root` CSS. Accent and secondary are for shapes, icons and large text; keep body text in ink. No other hues without a reason.\n"
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use designllm_contracts::Operation;
    use std::collections::BTreeSet;

    fn ratio(a: &str, b: &str) -> f64 {
        color::css_contrast_ratio(a, b).unwrap()
    }

    fn assert_floors(palette: &Palette, what: &str) {
        let c = &palette.colors;
        for (name, fore, back, least) in [
            ("ink/ground", &c.ink, &c.ground, 4.5),
            ("ink/surface", &c.ink, &c.surface, 4.5),
            ("accent/ground", &c.accent, &c.ground, 3.0),
            ("secondary/ground", &c.secondary, &c.ground, 3.0),
            ("accent/surface", &c.accent, &c.surface, 3.0),
            ("secondary/surface", &c.secondary, &c.surface, 3.0),
            ("label/accent", if palette.contrast.text_on_accent == "ink" { &c.ink } else { &c.ground }, &c.accent, 4.5),
        ] {
            assert!(ratio(fore, back) >= least, "{what}: {name} is {:.3} ({c:?})", ratio(fore, back));
        }
        let reported = &palette.contrast;
        for (value, exact) in [
            (reported.ink_on_ground, ratio(&c.ink, &c.ground)),
            (reported.ink_on_surface, ratio(&c.ink, &c.surface)),
            (reported.accent_on_ground, ratio(&c.accent, &c.ground)),
            (reported.accent_on_surface, ratio(&c.accent, &c.surface)),
            (reported.secondary_on_ground, ratio(&c.secondary, &c.ground)),
            (reported.secondary_on_surface, ratio(&c.secondary, &c.surface)),
        ] {
            assert!((exact - value).abs() <= 0.0101, "{what}: reported {value}, is {exact}");
        }
        assert_eq!(c.in_order().iter().collect::<BTreeSet<_>>().len(), 5, "{what}: five different colours {c:?}");
        let (ground, ink) = (color::parse_hex(&c.ground).unwrap(), color::parse_hex(&c.ink).unwrap());
        assert_eq!(ground.relative_luminance() > ink.relative_luminance(), palette.polarity == GroundPolarity::Light, "{what}: polarity");
    }

    #[test]
    fn contrast_on_the_full_step_15_rgb_grid() {
        let channels = (0..=255).step_by(15);
        for r in channels.clone() {
            for g in channels.clone() {
                for b in channels.clone() {
                    let seed = Rgba::from_rgb([r, g, b]);
                    for scheme in Scheme::ALL {
                        for polarity in [GroundPolarity::Light, GroundPolarity::Dark] {
                            let palette = generate(seed, scheme, polarity);
                            assert_floors(&palette, &palette.seed_color);
                            assert!(palette.contrast.text_on_accent_ratio >= 4.5);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn every_scheme_and_polarity_meets_the_contrast_floors_for_any_seed() {
        let mut seeds: Vec<Rgba> = (0..36).map(|n| hsl(f64::from(n) * 10.0, 0.8, 0.5)).collect();
        seeds.extend(["#000000", "#FFFFFF", "#1A1A1A", "#F2F2F2", "#010000", "#FFFEFE", "#808080", "#FFFF00", "#00FFFF", "#0000FF", "#FFF8E7", "#0B1E3B", "#2F5D62"].map(|hex| color::parse_hex(hex).unwrap()));
        for seed in seeds {
            for scheme in Scheme::ALL {
                for polarity in [GroundPolarity::Light, GroundPolarity::Dark] {
                    let what = format!("{} {} {}", seed.to_hex(), scheme.as_str(), polarity.as_str());
                    let palette = generate(seed, scheme, polarity);
                    assert_floors(&palette, &what);
                    assert_eq!(palette, generate(seed, scheme, polarity), "{what}: deterministic");
                    assert_eq!(palette.seed_adjusted, palette.colors.accent != seed.to_hex(), "{what}");
                }
            }
        }
    }

    #[test]
    fn a_seed_with_enough_contrast_is_the_accent_and_the_scheme_sets_the_secondary_hue() {
        let seed = color::parse_hex("#B73517").unwrap();
        let hue = hsl_of(seed).0;
        for (scheme, turn) in [(Scheme::Analogous, 30.0), (Scheme::Complementary, 180.0), (Scheme::SplitComplementary, 150.0), (Scheme::Triadic, 120.0), (Scheme::Monochromatic, 0.0)] {
            let palette = generate(seed, scheme, GroundPolarity::Light);
            assert_eq!(palette.colors.accent, "#B73517");
            let secondary = hsl_of(color::parse_hex(&palette.colors.secondary).unwrap()).0;
            assert!(hue_distance(secondary, hue + turn) <= 16.0, "{}: {secondary} from {hue}", scheme.as_str());
        }
        let neutral = generate(seed, Scheme::NeutralAccent, GroundPolarity::Light).colors;
        for hex in [&neutral.ground, &neutral.surface, &neutral.ink, &neutral.secondary] {
            assert_eq!(hue_bucket(hex), "neutral", "{hex}");
        }
    }

    #[test]
    fn three_recommended_palettes_differ_and_avoid_recent_hues_and_stock_colours() {
        let modes = [DesignMode::Persuade, DesignMode::Operate, DesignMode::Read, DesignMode::Experience];
        for mode in modes {
            for subject in ["", "coffee shop opening", "친환경 축제", "금융 앱", "quarterly report", "ocean travel", "music night"] {
                let what = format!("{} {subject:?}", mode.as_str());
                let palettes = recommend(mode, subject, None, None, &[]);
                assert_eq!(palettes.len(), 3, "{what}");
                for palette in &palettes {
                    assert_floors(palette, &what);
                    for hex in palette.colors.in_order() {
                        assert_eq!(designllm_quality::stock_color(hex), None, "{what}: {hex}");
                        assert!(!designllm_quality::navy(hex), "{what}: {hex} is navy");
                    }
                }
                let families: BTreeSet<&str> = palettes.iter().map(|p| hue_bucket(&p.colors.accent)).collect();
                assert_eq!(families.len(), 3, "{what}: {families:?}");
                assert_eq!(palettes.iter().map(|p| p.scheme.as_str()).collect::<BTreeSet<_>>().len(), 3, "{what}");
                assert_eq!(palettes.iter().map(|p| p.polarity.as_str()).collect::<BTreeSet<_>>().len(), 2, "{what}");
                assert_eq!(palettes, recommend(mode, subject, None, None, &[]), "{what}: deterministic");

                let used: Vec<String> = families.iter().map(|family| (*family).to_owned()).collect();
                let next = recommend(mode, subject, None, None, &used);
                assert_eq!(next.len(), 3);
                assert!(next.iter().all(|p| !families.contains(hue_bucket(&p.colors.accent))), "{what}: recent hues {families:?} come back");
            }
        }
        let coffee = recommend(DesignMode::Persuade, "coffee shop opening", None, None, &[]);
        assert_eq!(hue_bucket(&coffee[0].colors.accent), "orange", "the first palette takes the subject's hue");
        let pinned = recommend(DesignMode::Read, "", Some(Scheme::Triadic), Some(GroundPolarity::Dark), &[]);
        assert!(pinned.iter().all(|p| p.scheme == Scheme::Triadic && p.polarity == GroundPolarity::Dark));
    }

    #[test]
    fn grounds_are_no_cream_and_the_forms_are_operations_the_core_reads() {
        use designllm_contracts::{Node, NodeExt, NodeKind, Page, Rect, Size, Style};
        for scheme in Scheme::ALL {
            for polarity in [GroundPolarity::Light, GroundPolarity::Dark] {
                let palette = generate(color::parse_hex("#C9721A").unwrap(), scheme, polarity);
                for hex in [&palette.colors.ground, &palette.colors.surface] {
                    let size = Size { width: 10_000_000, height: 5_000_000 };
                    let bounds = Rect { x: 0, y: 0, width: size.width, height: size.height };
                    let node = Node {
                        id: "bg".into(), kind: NodeKind::Rectangle, bounds, text: String::new(), style: Style { fill: hex.clone(), stroke_width: 0, ..Style::default() },
                        asset: None, children: vec![], layout: None, interactions: vec![], variants: Default::default(), ext: NodeExt::default(),
                    };
                    let page = Page { id: "p".into(), size, nodes: vec![node], notes: String::new(), name: None, role: None };
                    let options = designllm_quality::DesignQualityOptions { include_taste_advisories: true };
                    let found = designllm_quality::design_quality_warnings_with_options(&[page], &[("bg".to_owned(), bounds)].into(), options);
                    assert!(found.iter().all(|d| d.code == designllm_quality::PAGE_EMPTY), "{hex}: {found:?}");
                }

                let apply = palette.apply();
                let canvas: Vec<Operation> = serde_json::from_value(apply["canvas"]["operations"].clone()).unwrap();
                assert_eq!(canvas.len(), 5);
                assert_eq!(apply["canvas"]["operations"][3]["values"]["light"], json!(palette.colors.accent), "the shown value is the palette's own");
                let slides: Vec<Operation> = serde_json::from_value(apply["slides"]["operations"].clone()).unwrap();
                assert!(matches!(&slides[0], Operation::SetTheme { patch } if patch.colors.len() == 12 && patch.colors["lt1"] == palette.colors.ground));
                let css = apply["webcode"]["css"].as_str().unwrap();
                assert!(css.starts_with(":root {"));
                for (role, _, _) in ROLES {
                    assert!(css.contains(&format!("--color-{role}: #")), "{css}");
                }
            }
        }
        assert_eq!(ROLES.iter().map(|(_, percent, _)| u32::from(*percent)).sum::<u32>(), 100);
    }

    #[test]
    fn a_request_takes_hex_forms_and_names_the_allowed_values() {
        let ask = |request: Request| request.palettes(DesignMode::Persuade, "", &[]);
        for seed in ["#B73517", "b73517"] {
            let palettes = ask(Request { seed_color: Some(seed), scheme: Some("split-complementary"), polarity: Some("Dark") }).unwrap();
            assert_eq!((palettes.len(), palettes[0].scheme, palettes[0].polarity, palettes[0].seed_color.as_str()), (1, Scheme::SplitComplementary, GroundPolarity::Dark, "#B73517"));
        }
        assert!(ask(Request { seed_color: Some("brand red"), ..Default::default() }).unwrap_err().message.contains("seed_color"));
        assert!(ask(Request { scheme: Some("rainbow"), ..Default::default() }).unwrap_err().message.contains("neutral_accent"));
        assert!(ask(Request { polarity: Some("dim"), ..Default::default() }).unwrap_err().message.contains("light or dark"));
        let text = markdown(DesignMode::Persuade, "", &ask(Request::default()).unwrap(), false);
        assert!(text.len() < 3_000, "{} bytes", text.len());
    }
}
