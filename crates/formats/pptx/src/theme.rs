//! Theme colours and fonts, colour-map lookup, colour modifiers, and theme edits.
//!
//! Resolution produces an explicit `#RRGGBB` value. The model stores that value, and the writer
//! compares resolved values, so an unedited scheme colour is never rewritten. Modifiers that cannot be
//! applied exactly are approximated and reported through `render_notes`.
//!
//! A theme edit (`SetTheme`) rewrites only the colour slot and font face elements it names, in the theme of the
//! slide master and of the notes master (`theme_parts`). Every other byte of those parts is kept.

use std::collections::BTreeMap;
use std::ops::Range;

use designllm_contracts::color::parse_rgb6 as parse_hex;
use designllm_contracts::{DltError, DltResult, Style, ThemePatch, THEME_COLOR_SLOTS};
use designllm_package::opc;
use designllm_package::xml::{self as pxml, Splice};
use designllm_package::Package;
use roxmltree::{Document, Node};

use crate::ns::{self, NS_A, NS_P, NS_R};
use crate::xmlx::{attr_i64, child, children, is_el, malformed, span};

/// A colour as written in the source: an sRGB or system value, or a scheme reference, plus modifiers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorSpec {
    pub base: ColorBase,
    /// Modifier name and value, in document order (for example `("lumMod", 75000)`).
    pub modifiers: Vec<(String, i64)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ColorBase {
    /// `a:srgbClr/@val`, uppercase hex.
    Srgb(String),
    /// `a:schemeClr/@val`, for example `accent1`, `bg1`, or `phClr`.
    Scheme(String),
    /// `a:sysClr/@lastClr`, uppercase hex.
    System(String),
}

/// Theme fill style from `a:fmtScheme/a:fillStyleLst`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FillStyle {
    Solid(ColorSpec),
    /// Linear gradient: `a:lin/@ang` (60000ths of a degree, clockwise from the x axis) and the stops in document order.
    Linear { angle: i64, stops: Vec<ColorStop> },
    /// Radial gradient, pattern, or picture fills. Named for diagnostics.
    Other(String),
}

/// One stop of a gradient: position in 1000ths of a percent (0 to 100000) and colour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorStop {
    pub pos: i64,
    pub color: ColorSpec,
}

/// Theme line style from `a:fmtScheme/a:lnStyleLst`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineStyle {
    pub width: Option<i64>,
    pub color: Option<ColorSpec>,
}

/// Theme colours, fonts, and style matrix.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Theme {
    /// Colour name (`dk1`, `lt1`, `accent1`, ...) to uppercase hex.
    pub colors: BTreeMap<String, String>,
    pub major_latin: String,
    pub minor_latin: String,
    /// East Asian faces (`a:ea`) of the major and minor fonts. Empty when the theme names none.
    pub major_ea: String,
    pub minor_ea: String,
    /// The `a:font script="Hang"` faces of the major and minor fonts: the face Hangul text is drawn with.
    pub major_hang: String,
    pub minor_hang: String,
    pub fill_styles: Vec<FillStyle>,
    pub line_styles: Vec<LineStyle>,
}

/// Maps the logical colour names that slides use (`bg1`, `tx1`, ...) to theme colour names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorMap {
    pub map: BTreeMap<String, String>,
}

impl Default for ColorMap {
    fn default() -> Self {
        let map = [
            ("bg1", "lt1"),
            ("tx1", "dk1"),
            ("bg2", "lt2"),
            ("tx2", "dk2"),
        ]
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        Self { map }
    }
}

impl ColorMap {
    /// Reads `p:clrMap` attributes. Missing attributes keep the standard mapping.
    pub fn from_clr_map(node: Node<'_, '_>) -> Self {
        let mut out = Self::default();
        for attribute in node.attributes() {
            out.map.insert(attribute.name().to_string(), attribute.value().to_string());
        }
        out
    }
}

/// Everything needed to turn a colour spec into hex.
pub struct ColorContext<'a> {
    pub theme: &'a Theme,
    pub map: &'a ColorMap,
    /// Colour that `phClr` resolves to inside a style reference, as uppercase hex.
    pub placeholder: Option<String>,
}

/// Result of resolving a colour: the hex value, or `None` when the reference cannot be resolved,
/// and notes for modifiers that were approximated or ignored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    pub hex: Option<String>,
    pub notes: Vec<String>,
}

impl Theme {
    /// Parses a theme part.
    pub fn parse(xml: &[u8]) -> DltResult<Self> {
        let (doc, _) = crate::xmlx::parse(xml)?;
        let root = doc.root_element();
        if root.tag_name().name() != "theme" {
            return Err(malformed("theme part root is not a:theme"));
        }
        let mut theme = Theme::default();
        let Some(elements) = child(root, NS_A, "themeElements") else {
            return Err(malformed("theme has no themeElements"));
        };
        if let Some(scheme) = child(elements, NS_A, "clrScheme") {
            for node in scheme.children().filter(|n| n.is_element()) {
                let name = node.tag_name().name().to_string();
                let spec = node.children().find(|c| c.is_element()).and_then(parse_color_element);
                if let Some(hex) = spec.as_ref().and_then(base_hex) {
                    theme.colors.insert(name, hex);
                }
            }
        }
        if let Some(fonts) = child(elements, NS_A, "fontScheme") {
            theme.major_latin = font_face(child(fonts, NS_A, "majorFont"), "latin");
            theme.minor_latin = font_face(child(fonts, NS_A, "minorFont"), "latin");
            theme.major_ea = font_face(child(fonts, NS_A, "majorFont"), "ea");
            theme.minor_ea = font_face(child(fonts, NS_A, "minorFont"), "ea");
            theme.major_hang = hang_face(child(fonts, NS_A, "majorFont"));
            theme.minor_hang = hang_face(child(fonts, NS_A, "minorFont"));
        }
        if let Some(fmt) = child(elements, NS_A, "fmtScheme") {
            if let Some(list) = child(fmt, NS_A, "fillStyleLst") {
                for fill in list.children().filter(|n| n.is_element()) {
                    theme.fill_styles.push(parse_fill_style(fill));
                }
            }
            if let Some(list) = child(fmt, NS_A, "lnStyleLst") {
                for line in children(list, NS_A, "ln") {
                    theme.line_styles.push(LineStyle {
                        width: attr_i64(line, "w"),
                        color: child_color(line),
                    });
                }
            }
        }
        Ok(theme)
    }

    /// Resolves a colour spec in this theme.
    pub fn resolve(&self, spec: &ColorSpec, context: &ColorContext<'_>) -> Resolved {
        let mut notes = Vec::new();
        let base_hex = match &spec.base {
            ColorBase::Srgb(hex) | ColorBase::System(hex) => Some(hex.clone()),
            ColorBase::Scheme(name) => {
                if name == "phClr" {
                    // `resolve` writes `#RRGGBB`, and `parse_hex` takes the six digits only. Without the strip, every
                    // style fill and line from `fillRef` or `lnRef` failed to resolve.
                    context.placeholder.as_deref().map(|h| h.trim_start_matches('#').to_string())
                } else {
                    let theme_name = context.map.map.get(name.as_str()).cloned().unwrap_or_else(|| name.clone());
                    self.colors.get(&theme_name).cloned()
                }
            }
        };
        let Some(rgb) = base_hex.and_then(|h| parse_hex(&h)) else {
            return Resolved { hex: None, notes };
        };
        let rgb = transformed_rgb(rgb, &spec.modifiers);
        for (modifier, _) in &spec.modifiers {
            match modifier.as_str() {
                "lumMod" | "lumOff" => {}
                "tint" | "shade" => notes.push(format!("color_{modifier}_approximated")),
                other => notes.push(format!("color_modifier_{other}_ignored")),
            }
        }
        Resolved { hex: Some(designllm_contracts::color::rgb_to_hex(rgb)), notes }
    }
}

fn transformed_rgb(rgb: [u8; 3], modifiers: &[(String, i64)]) -> [u8; 3] {
    use designllm_contracts::color;
    if !modifiers.iter().any(|(m, _)| matches!(m.as_str(), "lumMod" | "lumOff"))
        || modifiers.iter().any(|(m, _)| matches!(m.as_str(), "tint" | "shade"))
    {
        return color::apply_drawingml_transforms(rgb, modifiers.iter().map(|(m, v)| (m.as_str(), *v as f64)));
    }
    // PowerPoint's HSL input and output round-trip through DrawingML's 100000-step linear RGB (see ppt-frame-model).
    let quantize = |channel: f64| {
        let light = (color::srgb_to_linear(channel * 255.0) * 100_000.0).round() / 100_000.0;
        if light <= 0.003_130_8 { 12.92 * light } else { 1.055 * light.powf(1.0 / 2.4) - 0.055 }
    };
    let [h, s, mut l] = color::rgb_to_hsl(color::unit_rgb(rgb).map(quantize));
    for (name, value) in modifiers {
        let amount = *value as f64 / 100_000.0;
        l = match name.as_str() {
            "lumMod" => l * amount,
            "lumOff" => l + amount,
            _ => continue,
        }.clamp(0.0, 1.0);
    }
    color::rgb_of_unit(color::hsl_to_rgb([h, s, l]).map(quantize))
}

/// Parses a colour element (`srgbClr`, `schemeClr`, `sysClr`) and its modifier children.
pub fn parse_color_element(node: Node<'_, '_>) -> Option<ColorSpec> {
    if node.tag_name().namespace() != Some(NS_A) {
        return None;
    }
    let base = match node.tag_name().name() {
        "srgbClr" => ColorBase::Srgb(node.attribute("val")?.to_ascii_uppercase()),
        "schemeClr" => ColorBase::Scheme(node.attribute("val")?.to_string()),
        "sysClr" => ColorBase::System(node.attribute("lastClr")?.to_ascii_uppercase()),
        _ => return None,
    };
    let modifiers = node
        .children()
        .filter(|c| c.is_element())
        .filter_map(|c| Some((c.tag_name().name().to_string(), attr_i64(c, "val")?)))
        .collect();
    Some(ColorSpec { base, modifiers })
}

/// The colour element that is a direct child of `node` (for example the `solidFill` colour), if any.
pub fn child_color(node: Node<'_, '_>) -> Option<ColorSpec> {
    let fill = child(node, NS_A, "solidFill")?;
    parse_color_element(fill.children().find(|c| c.is_element())?)
}

fn base_hex(spec: &ColorSpec) -> Option<String> {
    match &spec.base {
        ColorBase::Srgb(hex) | ColorBase::System(hex) if hex.len() == 6 => Some(hex.clone()),
        _ => None,
    }
}

/// `typeface` of the `a:latin` or `a:ea` (`local`) child of a major or minor font.
fn font_face(font: Option<Node<'_, '_>>, local: &str) -> String {
    font.and_then(|f| child(f, NS_A, local))
        .and_then(|l| l.attribute("typeface"))
        .unwrap_or("")
        .to_string()
}

/// `typeface` of the `a:font script="Hang"` entry of a major or minor font (empty when there is none).
fn hang_face(font: Option<Node<'_, '_>>) -> String {
    font.into_iter()
        .flat_map(|f| f.children())
        .find(|c| is_el(*c, NS_A, "font") && c.attribute("script") == Some("Hang"))
        .and_then(|c| c.attribute("typeface"))
        .unwrap_or("")
        .to_string()
}
/// A named East Asian face wins on a run. Theme references for Korean use the Hang script face,
/// even if the theme also names a generic East Asian face (ppt-frame-model.md).
pub fn east_asia_face(run_ea: Option<&str>, theme: &Theme) -> Option<String> {
    let hang = |face: &str| if face.is_empty() { None } else { Some(face.to_string()) };
    match run_ea {
        Some("+mj-ea") => hang(&theme.major_hang),
        Some("+mn-ea") => hang(&theme.minor_hang),
        Some(name) if !name.is_empty() => Some(name.to_string()),
        _ => hang(&theme.minor_hang),
    }
}
fn parse_fill_style(node: Node<'_, '_>) -> FillStyle {
    if is_el(node, NS_A, "solidFill") {
        if let Some(spec) = node.children().find(|c| c.is_element()).and_then(parse_color_element) {
            return FillStyle::Solid(spec);
        }
    }
    if let Some((angle, stops)) = linear_gradient(node) {
        return FillStyle::Linear { angle, stops };
    }
    FillStyle::Other(node.tag_name().name().to_string())
}

/// Angle and stops of a linear `a:gradFill`. A path (radial or shape) gradient, a gradient without a readable stop,
/// and any other element give None.
pub fn linear_gradient(node: Node<'_, '_>) -> Option<(i64, Vec<ColorStop>)> {
    if !is_el(node, NS_A, "gradFill") || child(node, NS_A, "path").is_some() {
        return None;
    }
    let stops: Vec<ColorStop> = children(child(node, NS_A, "gsLst")?, NS_A, "gs")
        .into_iter()
        .filter_map(|gs| {
            let pos = attr_i64(gs, "pos")?;
            let color = gs.children().find(|c| c.is_element()).and_then(parse_color_element)?;
            Some(ColorStop { pos, color })
        })
        .collect();
    if stops.is_empty() {
        return None;
    }
    let angle = child(node, NS_A, "lin").and_then(|lin| attr_i64(lin, "ang")).unwrap_or(0);
    Some((angle, stops))
}

#[cfg(test)]
mod gradient_tests {
    use super::*;

    #[test]
    fn a_linear_gradient_reads_its_angle_and_stops_in_order() {
        let xml = r#"<a:gradFill xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:gsLst><a:gs pos="0"><a:schemeClr val="phClr"/></a:gs><a:gs pos="100000"><a:srgbClr val="ffffff"/></a:gs></a:gsLst><a:lin ang="5400000" scaled="0"/></a:gradFill>"#;
        let (doc, _) = crate::xmlx::parse(xml.as_bytes()).unwrap();
        let (angle, stops) = linear_gradient(doc.root_element()).unwrap();
        assert_eq!(angle, 5_400_000);
        assert_eq!(stops.len(), 2);
        assert_eq!(stops[0].pos, 0);
        assert_eq!(stops[0].color, ColorSpec { base: ColorBase::Scheme("phClr".into()), modifiers: vec![] });
        assert_eq!(stops[1].pos, 100_000);
        assert_eq!(stops[1].color, ColorSpec { base: ColorBase::Srgb("FFFFFF".into()), modifiers: vec![] });
    }

    #[test]
    fn a_path_gradient_is_not_read_as_linear() {
        let xml = r#"<a:gradFill xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:gsLst><a:gs pos="0"><a:srgbClr val="000000"/></a:gs></a:gsLst><a:path path="circle"/></a:gradFill>"#;
        let (doc, _) = crate::xmlx::parse(xml.as_bytes()).unwrap();
        assert!(linear_gradient(doc.root_element()).is_none());
    }
}

/// Normalizes a `#RRGGBB` or `RRGGBB` string to `#RRGGBB`. Returns `None` for other input.
pub fn normalize_hex(value: &str) -> Option<String> {
    designllm_contracts::color::parse_rgb6_lenient(value).map(designllm_contracts::color::rgb_to_hex)
}

/// Font face used when neither the run nor the theme names one.
pub const FALLBACK_FONT: &str = "Pretendard";

/// Builds the explicit font family value for a run from its `latin` element and theme.
pub fn font_from_theme(typeface: &str, theme: &Theme) -> String {
    match typeface {
        "+mj-lt" => non_empty_or(&theme.major_latin),
        "+mn-lt" => non_empty_or(&theme.minor_latin),
        "" => non_empty_or(&theme.minor_latin),
        other => other.to_string(),
    }
}

fn non_empty_or(value: &str) -> String {
    if value.is_empty() {
        FALLBACK_FONT.to_string()
    } else {
        value.to_string()
    }
}

/// Copies the font fields of a style into a fresh run style with neutral shape-level fields.
pub fn run_style(font_family: String, font_size: i64, color: String, bold: bool, italic: bool, align: &str) -> Style {
    Style {
        font_family,
        font_size,
        color,
        fill: "none".into(),
        stroke: "none".into(),
        stroke_width: 0,
        bold,
        italic,
        align: align.to_string(),
        ..Style::default()
    }
}

/// Longest theme font face, in characters, that `checked_patch` accepts.
pub const THEME_FONT_MAX_CHARS: usize = 64;

/// The font fields of a patch: field name, font (`majorFont`/`minorFont`), face element (`latin`/`ea`), and value.
fn font_fields(patch: &ThemePatch) -> [(&'static str, &'static str, &'static str, Option<&str>); 4] {
    [
        ("major_latin", "majorFont", "latin", patch.major_latin.as_deref()),
        ("minor_latin", "minorFont", "latin", patch.minor_latin.as_deref()),
        ("major_ea", "majorFont", "ea", patch.major_ea.as_deref()),
        ("minor_ea", "minorFont", "ea", patch.minor_ea.as_deref()),
    ]
}

/// The patch with every colour written as uppercase `#RRGGBB`. Refused with INVALID_ARGUMENT: an empty patch, a slot
/// outside `THEME_COLOR_SLOTS`, a colour that is not `#RRGGBB`, and a font face that is empty, longer than
/// `THEME_FONT_MAX_CHARS`, or holds a control character, `<`, or `&`.
pub fn checked_patch(patch: &ThemePatch) -> DltResult<ThemePatch> {
    if patch.is_empty() {
        return Err(DltError::invalid("set_theme needs at least one colour or font"));
    }
    let mut out = patch.clone();
    for (slot, value) in out.colors.iter_mut() {
        if !THEME_COLOR_SLOTS.contains(&slot.as_str()) {
            return Err(DltError::invalid(format!("theme colour {slot:?} is not one of {}", THEME_COLOR_SLOTS.join(", "))));
        }
        // `normalize_hex` also takes a value without `#` or with spaces; a theme colour is exactly `#RRGGBB`.
        let normalized = (value.len() == 7 && value.starts_with('#')).then(|| normalize_hex(value)).flatten();
        let Some(normalized) = normalized else {
            return Err(DltError::invalid(format!("theme colour {slot} {value:?} must be #RRGGBB")));
        };
        *value = normalized;
    }
    for (field, _, _, value) in font_fields(&out) {
        let Some(face) = value else { continue };
        if face.trim().is_empty() {
            return Err(DltError::invalid(format!("theme font {field} cannot be empty")));
        }
        if face.chars().count() > THEME_FONT_MAX_CHARS {
            return Err(DltError::invalid(format!("theme font {field} is longer than {THEME_FONT_MAX_CHARS} characters")));
        }
        if face.chars().any(|c| c.is_control() || c == '<' || c == '&') || pxml::check_xml_chars(face).is_err() {
            return Err(DltError::invalid(format!("theme font {field} cannot hold a control character, < or &")));
        }
    }
    Ok(out)
}

/// `theme` with the values of `patch`: what a theme part reads as after the patch is written into it.
pub fn edited_theme(mut theme: Theme, patch: &ThemePatch) -> Theme {
    for (slot, value) in &patch.colors {
        theme.colors.insert(slot.clone(), value.trim_start_matches('#').to_ascii_uppercase());
    }
    for (target, value) in [
        (&mut theme.major_latin, &patch.major_latin), (&mut theme.minor_latin, &patch.minor_latin),
        (&mut theme.major_ea, &patch.major_ea), (&mut theme.minor_ea, &patch.minor_ea),
    ] {
        if let Some(value) = value {
            value.clone_into(target);
        }
    }
    theme
}

/// The theme part of the slide master, then the theme part of each notes master that is a different part. A deck
/// with more than one slide master, or a master without a theme, is refused (UNSUPPORTED_OPERATION): a theme edit
/// names one theme.
pub fn theme_parts(package: &Package) -> DltResult<Vec<String>> {
    let (doc, _) = crate::xmlx::parse(package.part(ns::PRESENTATION_PART)?)?;
    let root = doc.root_element();
    let rels = opc::parse_rels(package.part(ns::PRESENTATION_RELS_PART)?)?;
    let masters = child(root, NS_P, "sldMasterIdLst").map(|list| children(list, NS_P, "sldMasterId")).unwrap_or_default();
    let [master] = masters.as_slice() else {
        return Err(DltError::unsupported(format!("a theme edit needs a deck with one slide master; this deck has {}", masters.len())));
    };
    let master = listed_part(&rels, *master)?;
    let mut parts = vec![related_theme(package, &master)?.ok_or_else(|| DltError::unsupported("the slide master has no theme to edit"))?];
    // The schema allows one notes master; every listed one is taken, so none is left unedited or unchecked.
    let notes = child(root, NS_P, "notesMasterIdLst").map(|list| children(list, NS_P, "notesMasterId")).unwrap_or_default();
    for entry in notes {
        if let Some(theme) = related_theme(package, &listed_part(&rels, entry)?)? {
            if !parts.contains(&theme) {
                parts.push(theme);
            }
        }
    }
    Ok(parts)
}

/// The part that a presentation list entry (`p:sldMasterId`, `p:notesMasterId`) names through its relationship.
fn listed_part(rels: &[opc::Relationship], entry: Node<'_, '_>) -> DltResult<String> {
    let id = entry.attribute((NS_R, "id")).ok_or_else(|| malformed("a master entry has no r:id"))?;
    let rel = rels.iter().find(|r| r.id == id).ok_or_else(|| malformed(format!("relationship {id} is missing")))?;
    opc::resolve_target(ns::PRESENTATION_PART, &rel.target)
}

fn related_theme(package: &Package, owner: &str) -> DltResult<Option<String>> {
    let Ok(bytes) = package.part(&opc::rels_part_for(owner)) else { return Ok(None) };
    opc::parse_rels(bytes)?
        .iter()
        .find(|r| r.rel_type == ns::REL_THEME && !r.external)
        .map(|r| opc::resolve_target(owner, &r.target))
        .transpose()
}

/// One element that a patch rewrites: a colour slot gets the colour, a font face element gets the face.
enum ThemeEdit<'p> {
    Color(&'p str),
    Face(&'p str),
}

/// The elements `patch` rewrites, in document order: `a:clrScheme/a:<slot>` for each colour and
/// `a:fontScheme/a:majorFont|a:minorFont/a:latin|a:ea` for each face. A missing element is refused.
fn theme_edits<'p>(doc: &Document<'_>, offset: usize, patch: &'p ThemePatch) -> DltResult<Vec<(Range<usize>, ThemeEdit<'p>)>> {
    let root = doc.root_element();
    if !is_el(root, NS_A, "theme") {
        return Err(malformed("theme part root is not a:theme"));
    }
    let elements = child(root, NS_A, "themeElements").ok_or_else(|| malformed("theme has no themeElements"))?;
    let mut out = Vec::new();
    if !patch.colors.is_empty() {
        let scheme = child(elements, NS_A, "clrScheme").ok_or_else(|| DltError::unsupported("the theme has no colour scheme"))?;
        for (slot, value) in &patch.colors {
            let element = child(scheme, NS_A, slot).ok_or_else(|| DltError::unsupported(format!("the theme colour scheme has no {slot}")))?;
            out.push((span(element, offset), ThemeEdit::Color(value)));
        }
    }
    for (field, font, face, value) in font_fields(patch) {
        let Some(value) = value else { continue };
        let element = child(elements, NS_A, "fontScheme")
            .and_then(|scheme| child(scheme, NS_A, font))
            .and_then(|font| child(font, NS_A, face))
            .ok_or_else(|| DltError::unsupported(format!("the theme font scheme has no {font} {face} face for {field}")))?;
        out.push((span(element, offset), ThemeEdit::Face(value)));
    }
    out.sort_by_key(|(range, _)| range.start);
    Ok(out)
}

/// Byte ranges of the elements `patch` rewrites in a theme part, in document order. Bytes outside them are the bytes
/// a theme edit keeps.
pub fn edited_element_ranges(xml: &[u8], patch: &ThemePatch) -> DltResult<Vec<Range<usize>>> {
    let (doc, offset) = crate::xmlx::parse(xml)?;
    Ok(theme_edits(&doc, offset, patch)?.into_iter().map(|(range, _)| range).collect())
}

/// Writes `patch` into a theme part. A colour slot's content becomes one `a:srgbClr`, and a face is set as the
/// `typeface` of its `a:latin` or `a:ea`. Every other byte is kept.
pub fn splice_theme(xml: &[u8], patch: &ThemePatch) -> DltResult<Vec<u8>> {
    let patch = checked_patch(patch)?;
    let (doc, offset) = crate::xmlx::parse(xml)?;
    let mut splices = Vec::new();
    for (range, edit) in theme_edits(&doc, offset, &patch)? {
        match edit {
            ThemeEdit::Color(hex) => {
                // The slot's own prefix is bound to the DrawingML namespace, the namespace of `srgbClr`.
                let name = pxml::qname(xml, range.start)?;
                let prefix = name.rsplit_once(':').map_or(String::new(), |(prefix, _)| format!("{prefix}:"));
                let fragment = format!("<{prefix}srgbClr val=\"{}\"/>", hex.trim_start_matches('#'));
                splices.push(match pxml::content_range(xml, &range)? {
                    Some(content) => Splice { range: content, replacement: fragment.into_bytes() },
                    None => pxml::insert_child(xml, &range, None, &fragment)?,
                });
            }
            ThemeEdit::Face(face) => splices.push(pxml::set_attribute(xml, &range, "typeface", face)?),
        }
    }
    pxml::apply_checked(xml, splices)
}

/// `package` with `patch` written into each part of `theme_parts`.
pub fn with_theme(mut package: Package, patch: &ThemePatch) -> DltResult<Package> {
    for part in theme_parts(&package)? {
        let bytes = splice_theme(package.part(&part)?, patch)?;
        package.set_part(&part, bytes)?;
    }
    Ok(package)
}

/// Writes into `target` the theme parts of `original` with `patch`: `target` is a copy of `original` whose other parts
/// are kept. One copy can then take several patches in turn, each from the original theme bytes.
pub fn write_theme_from(target: &mut Package, original: &Package, patch: &ThemePatch) -> DltResult<()> {
    for part in theme_parts(original)? {
        target.set_part(&part, splice_theme(original.part(&part)?, patch)?)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_hex_accepts_only_six_digits() {
        assert_eq!(normalize_hex("17365d").as_deref(), Some("#17365D"));
        assert_eq!(normalize_hex("#17365D").as_deref(), Some("#17365D"));
        assert_eq!(normalize_hex("1736"), None);
        assert_eq!(normalize_hex("GGGGGG"), None);
    }

    #[test]
    fn placeholder_colour_of_a_style_reference_resolves_from_the_hex_that_resolve_returns() {
        let theme = Theme::default();
        let map = ColorMap::default();
        let context = ColorContext { theme: &theme, map: &map, placeholder: Some("#4472C4".into()) };
        let phclr = ColorSpec { base: ColorBase::Scheme("phClr".into()), modifiers: vec![] };
        assert_eq!(theme.resolve(&phclr, &context).hex.as_deref(), Some("#4472C4"));
        let unset = ColorContext { theme: &theme, map: &map, placeholder: None };
        assert_eq!(theme.resolve(&phclr, &unset).hex, None);
    }

    #[test]
    fn powerpoint_half_lightness_rounds_both_ways() {
        let mods = [("lumMod".into(), 50_000), ("lumOff".into(), 50_000)];
        for (input, expected) in [
            ("000000", "7F7F7F"), ("010101", "808080"), ("020202", "818181"), ("030303", "818181"),
            ("101010", "878787"), ("202020", "8F8F8F"), ("303030", "989898"), ("404040", "9F9F9F"),
            ("606060", "B0B0B0"), ("808080", "BFBFBF"), ("C0C0C0", "DFDFDF"), ("FEFEFE", "FEFEFE"),
            ("FFFFFF", "FFFFFF"), ("FF0000", "FF7F7F"), ("203040", "7598BA"), ("304050", "889FB7"),
            ("4472C4", "A2B9E2"), ("4682B4", "A1C1DB"), ("112233", "5991C8"), ("123456", "5799DC"),
            ("7F8000", "FEFF40"), ("A5A5A5", "D2D2D2"),
        ] {
            assert_eq!(transformed_rgb(parse_hex(input).unwrap(), &mods), parse_hex(expected).unwrap(), "{input}");
        }
    }

    #[test]
    fn shade_scales_linear_light_as_office_does() {
        let theme = Theme::default();
        let map = ColorMap::default();
        let context = ColorContext { theme: &theme, map: &map, placeholder: None };
        // accent1 4472C4 at a 50 % shade: PowerPoint shows 2F528F. A plain sRGB halving gives 223962.
        let shaded = theme.resolve(
            &ColorSpec { base: ColorBase::Srgb("4472C4".into()), modifiers: vec![("shade".into(), 50_000)] },
            &context,
        );
        let hex = shaded.hex.expect("a resolved colour");
        let channel = |i: usize| i64::from_str_radix(&hex[1 + 2 * i..3 + 2 * i], 16).unwrap();
        for (i, want) in [0x2F_i64, 0x52, 0x8F].into_iter().enumerate() {
            assert!((channel(i) - want).abs() <= 2, "{hex}");
        }
    }

    #[test]
    fn scheme_colour_resolves_through_colour_map_and_reports_unhandled_modifiers() {
        let theme = Theme {
            colors: BTreeMap::from([("dk1".to_string(), "000000".to_string()), ("accent1".to_string(), "315A7D".to_string())]),
            ..Theme::default()
        };
        let map = ColorMap::default();
        let context = ColorContext { theme: &theme, map: &map, placeholder: None };
        let tx1 = theme.resolve(&ColorSpec { base: ColorBase::Scheme("tx1".into()), modifiers: vec![] }, &context);
        assert_eq!(tx1.hex.as_deref(), Some("#000000"));
        let accent = theme.resolve(
            &ColorSpec { base: ColorBase::Scheme("accent1".into()), modifiers: vec![("alpha".into(), 50_000)] },
            &context,
        );
        assert_eq!(accent.hex.as_deref(), Some("#315A7D"));
        assert_eq!(accent.notes, vec!["color_modifier_alpha_ignored".to_string()]);
        let tinted = theme.resolve(
            &ColorSpec { base: ColorBase::Scheme("accent1".into()), modifiers: vec![("tint".into(), 50_000), ("satMod".into(), 1)] },
            &context,
        );
        assert_eq!(tinted.notes, vec!["color_tint_approximated".to_string(), "color_modifier_satMod_ignored".to_string()]);
        let unknown = theme.resolve(&ColorSpec { base: ColorBase::Scheme("accent9".into()), modifiers: vec![] }, &context);
        assert_eq!(unknown.hex, None);
    }

    fn patch(colors: &[(&str, &str)]) -> ThemePatch {
        ThemePatch { colors: colors.iter().map(|(slot, value)| (slot.to_string(), value.to_string())).collect(), ..ThemePatch::default() }
    }

    fn blank_theme() -> Vec<u8> {
        let deck = Package::open(&crate::blank_deck("theme", designllm_contracts::Size::slide()).unwrap()).unwrap();
        deck.part("ppt/theme/theme1.xml").unwrap().to_vec()
    }

    #[test]
    fn theme_patch_check_normalizes_colours_and_refuses_bad_values() {
        let checked = checked_patch(&patch(&[("accent1", "#a1b2c3")])).unwrap();
        assert_eq!(checked.colors["accent1"], "#A1B2C3");
        let face = |value: &str| ThemePatch { minor_ea: Some(value.into()), ..ThemePatch::default() };
        for bad in [
            ThemePatch::default(),
            patch(&[("accent7", "#000000")]),
            patch(&[("accent1", "A1B2C3")]),
            patch(&[("accent1", "#A1B2C")]),
            patch(&[("accent1", "#GGGGGG")]),
            face(""),
            face("   "),
            face(&"가".repeat(THEME_FONT_MAX_CHARS + 1)),
            face("A\u{0007}B"),
            face("A<B"),
            face("A&B"),
        ] {
            let error = checked_patch(&bad).expect_err("refused");
            assert_eq!(error.code, designllm_contracts::ErrorCode::InvalidArgument, "{bad:?}");
        }
        assert!(checked_patch(&face(&"가".repeat(THEME_FONT_MAX_CHARS))).is_ok());
    }

    #[test]
    fn theme_splice_rewrites_only_the_named_elements() {
        let original = blank_theme();
        let edit = ThemePatch { minor_ea: Some("맑은 \"고딕\"".into()), ..patch(&[("dk1", "#102030"), ("accent1", "#a1b2c3")]) };
        let saved = splice_theme(&original, &edit).unwrap();
        let before = edited_element_ranges(&original, &edit).unwrap();
        let after = edited_element_ranges(&saved, &edit).unwrap();
        assert_eq!(before.len(), 3);
        let outside = |xml: &[u8], ranges: &[Range<usize>]| {
            let mut parts = Vec::new();
            let mut cursor = 0;
            for range in ranges {
                parts.push(xml[cursor..range.start].to_vec());
                cursor = range.end;
            }
            parts.push(xml[cursor..].to_vec());
            parts
        };
        assert_eq!(outside(&original, &before), outside(&saved, &after), "bytes outside the edited elements are kept");
        let text = String::from_utf8(saved.clone()).unwrap();
        assert!(text.contains("<a:dk1><a:srgbClr val=\"102030\"/></a:dk1>"), "a system colour slot becomes sRGB: {text}");
        assert!(text.contains("<a:accent1><a:srgbClr val=\"A1B2C3\"/></a:accent1>"));
        let theme = Theme::parse(&saved).unwrap();
        assert_eq!(theme, edited_theme(Theme::parse(&original).unwrap(), &edit));
        assert_eq!(theme.minor_ea, "맑은 \"고딕\"");
        assert_eq!((theme.major_ea.as_str(), theme.minor_latin.as_str()), ("", "Pretendard"));
    }

    #[test]
    fn theme_splice_keeps_the_prefix_of_the_scheme_and_refuses_a_missing_slot() {
        let xml = br#"<theme xmlns="http://schemas.openxmlformats.org/drawingml/2006/main"><themeElements><clrScheme name="x"><accent1/></clrScheme><fontScheme name="x"><majorFont><latin typeface="A"/></majorFont><minorFont><latin typeface="B"/></minorFont></fontScheme></themeElements></theme>"#;
        let saved = splice_theme(xml, &patch(&[("accent1", "#010203")])).unwrap();
        assert!(String::from_utf8(saved).unwrap().contains("<accent1><srgbClr val=\"010203\"/></accent1>"));
        let missing = splice_theme(xml, &patch(&[("accent2", "#010203")])).expect_err("no accent2 slot");
        assert_eq!(missing.code, designllm_contracts::ErrorCode::UnsupportedOperation);
        let no_ea = splice_theme(xml, &ThemePatch { major_ea: Some("C".into()), ..ThemePatch::default() }).expect_err("no a:ea");
        assert_eq!(no_ea.code, designllm_contracts::ErrorCode::UnsupportedOperation);
    }

    #[test]
    fn theme_parts_of_a_blank_deck_is_its_master_theme() {
        let deck = Package::open(&crate::blank_deck("theme", designllm_contracts::Size::slide()).unwrap()).unwrap();
        assert_eq!(theme_parts(&deck).unwrap(), vec!["ppt/theme/theme1.xml".to_string()]);
        let edited = with_theme(deck.clone(), &patch(&[("accent2", "#000001")])).unwrap();
        assert_eq!(Theme::parse(edited.part("ppt/theme/theme1.xml").unwrap()).unwrap().colors["accent2"], "000001");
        assert_eq!(edited.part("ppt/slideMasters/slideMaster1.xml").unwrap(), deck.part("ppt/slideMasters/slideMaster1.xml").unwrap());
    }
}
