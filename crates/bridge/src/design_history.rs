//! The looks recently applied in a workspace, kept in `<workspace>/.designllm/design_history.json`, so that the next design
//! differs from the last ones after a restart too (`design_guide` topics `directions` and `palette`).
//!
//! Best effort: without a workspace folder nothing is stored, a file that cannot be read counts as empty, and a failed write
//! never fails the call that caused it. The history holds ids and style axes only, no document content.

use crate::directions::{DesignMode, LayoutRhythm, Polarity, SelectedDirection, VisualArchetype, ARCHETYPES};
use crate::palette::Palette;
use designllm_contracts::color::{self, Rgba};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Artifacts kept, the oldest dropped first.
pub const MAX_ENTRIES: usize = 20;
/// Latest artifacts a new design is compared with.
pub const COMPARED: usize = 3;
const DATA_DIR: &str = ".designllm";
const FILE: &str = "design_history.json";
/// An axis a look says nothing about (a palette sets no layout). It overlaps nothing.
const UNSPECIFIED: &str = "unspecified";
/// A colour below this chroma (0..=1) has no hue to compare.
const NEUTRAL_CHROMA: f64 = 0.10;

/// The accent hue families, 30 degrees each, centred on multiples of 30.
pub const HUE_BUCKETS: [&str; 12] = ["red", "orange", "yellow", "lime", "green", "mint", "cyan", "azure", "blue", "violet", "magenta", "rose"];

/// The hue family of a colour, or `neutral`.
pub fn hue_bucket(hex: &str) -> &'static str {
    let Some(rgba) = color::parse_hex(hex) else { return UNSPECIFIED };
    let rgb = color::unit_rgb(rgba.rgb());
    let chroma = rgb.iter().copied().fold(0.0, f64::max) - rgb.iter().copied().fold(1.0, f64::min);
    if chroma < NEUTRAL_CHROMA {
        return "neutral";
    }
    HUE_BUCKETS[(color::rgb_to_hsl(rgb)[0] * 12.0).round() as usize % 12]
}

/// The look one artifact got.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub artifact_id: String,
    /// The direction's archetype id, or `palette:<scheme>` for a generated palette.
    pub archetype_id: String,
    pub mode: String,
    pub ground_polarity: String,
    pub accent_hue_bucket: String,
    pub font_family: String,
    pub layout_rhythm: String,
}

fn polarity_name(polarity: Polarity) -> &'static str {
    match polarity {
        Polarity::Light => "light",
        Polarity::Dark => "dark",
        Polarity::SaturatedGround => "saturated_ground",
    }
}

fn rhythm_name(rhythm: LayoutRhythm) -> &'static str {
    match rhythm {
        LayoutRhythm::AsymmetricEditorial => "asymmetric_editorial",
        LayoutRhythm::ModularGrid => "modular_grid",
        LayoutRhythm::CenteredMonument => "centered_monument",
        LayoutRhythm::SplitShowcase => "split_showcase",
        LayoutRhythm::CompactFunctional => "compact_functional",
    }
}

/// A look the guide offered, with the colours that show in a change set when the agent applies it.
#[derive(Debug, Clone)]
pub struct Look {
    entry: HistoryEntry,
    ground: String,
    ink: String,
    accent: String,
}

impl Look {
    pub fn of_archetype(archetype: &VisualArchetype, mode: DesignMode) -> Self {
        Look {
            entry: HistoryEntry {
                artifact_id: String::new(),
                archetype_id: archetype.id.to_owned(),
                mode: mode.as_str().to_owned(),
                ground_polarity: polarity_name(archetype.polarity).to_owned(),
                accent_hue_bucket: hue_bucket(archetype.palette.accent).to_owned(),
                font_family: archetype.heading_font.to_owned(),
                layout_rhythm: rhythm_name(archetype.rhythm).to_owned(),
            },
            ground: archetype.palette.ground.to_uppercase(),
            ink: archetype.palette.ink.to_uppercase(),
            accent: archetype.palette.accent.to_uppercase(),
        }
    }

    pub fn of_palette(palette: &Palette, mode: DesignMode) -> Self {
        Look {
            entry: HistoryEntry {
                artifact_id: String::new(),
                archetype_id: format!("palette:{}", palette.scheme.as_str()),
                mode: mode.as_str().to_owned(),
                ground_polarity: palette.polarity.as_str().to_owned(),
                accent_hue_bucket: hue_bucket(&palette.colors.accent).to_owned(),
                font_family: UNSPECIFIED.to_owned(),
                layout_rhythm: UNSPECIFIED.to_owned(),
            },
            ground: palette.colors.ground.clone(),
            ink: palette.colors.ink.clone(),
            accent: palette.colors.accent.clone(),
        }
    }

    fn applied_with(&self, colors: &BTreeSet<String>) -> bool {
        [&self.ground, &self.ink, &self.accent].into_iter().all(|color| colors.contains(color))
    }
}

fn add_color(value: &str, out: &mut BTreeSet<String>) {
    if let Some(c) = color::parse_hex(value.trim()) {
        out.insert(Rgba::from_rgb(c.rgb()).to_hex());
    }
}

/// Only colour fields of design operations count. Copy, node names, notes and IDs are not style evidence.
fn style_colors(value: &Value, out: &mut BTreeSet<String>) {
    match value {
        Value::Array(items) => items.iter().for_each(|item| style_colors(item, out)),
        Value::Object(fields) => {
            for (key, item) in fields {
                if matches!(key.as_str(), "color" | "fill" | "stroke" | "background_color") {
                    if let Some(color) = item.as_str() { add_color(color, out); }
                } else if item.is_object() || item.is_array() {
                    style_colors(item, out);
                }
            }
        }
        _ => {}
    }
}

fn operation_colors(op: &Value, out: &mut BTreeSet<String>) {
    match op["op"].as_str().unwrap_or("") {
        "put_token" if op["values"]["kind"] == "color" => {
            for field in ["light", "dark"] {
                if let Some(value) = op["values"][field].as_str() { add_color(value, out); }
            }
        }
        "set_theme" => {
            if let Some(colors) = op["patch"]["colors"].as_object() {
                for value in colors.values().filter_map(Value::as_str) { add_color(value, out); }
            }
        }
        "replace_web_source" => {
            if let (Some(path), Some(source)) = (op["path"].as_str(), op["content"].as_str()) {
                out.extend(designllm_quality::web_style_colors(path, source));
            }
        }
        "set_style" | "set_text_style_range" | "add_node" | "insert_page" | "add_diagram_node" | "add_panel" => style_colors(op, out),
        _ => {}
    }
}

/// The font family an operation list sets first: a theme's heading face or a style's family.
fn font_family(value: &Value) -> Option<String> {
    match value {
        Value::Array(items) => items.iter().find_map(font_family),
        Value::Object(fields) => ["major_latin", "font_family"]
            .iter()
            .find_map(|key| fields.get(*key).and_then(Value::as_str).filter(|name| !name.trim().is_empty()).map(str::to_owned))
            .or_else(|| fields.values().find_map(font_family)),
        _ => None,
    }
}

/// The look the `operations` of a change apply to `artifact_id`: the newest of the `offered` ones, else a built-in direction,
/// whose ground, ink and accent all occur in them. `mode` is the artifact's, for a built-in direction that was not offered.
pub fn applied_look(artifact_id: &str, operations: &Value, offered: &[Look], mode: DesignMode) -> Option<HistoryEntry> {
    let mut colors = BTreeSet::new();
    for op in operations.as_array()? {
        operation_colors(op, &mut colors);
    }
    if colors.len() < 3 {
        return None;
    }
    let look = offered
        .iter()
        .rev()
        .find(|look| look.applied_with(&colors))
        .cloned()
        .or_else(|| ARCHETYPES.iter().map(|archetype| Look::of_archetype(archetype, mode)).find(|look| look.applied_with(&colors)))?;
    let mut entry = look.entry;
    entry.artifact_id = artifact_id.to_owned();
    if let Some(font) = font_family(operations) {
        entry.font_family = font;
    }
    Some(entry)
}

/// The history file of one workspace.
#[derive(Debug, Clone, Default)]
pub struct DesignHistory {
    path: Option<PathBuf>,
}

impl DesignHistory {
    /// The history of the workspace folder `workspace`, or one that stores nothing.
    pub fn of(workspace: Option<&Path>) -> Self {
        // A project's workspace folder is itself named `.designllm`.
        let path = workspace.map(|root| if root.file_name().is_some_and(|name| name == DATA_DIR) { root.join(FILE) } else { root.join(DATA_DIR).join(FILE) });
        Self { path }
    }

    /// The stored entries, oldest first. An entry this version cannot read is left out.
    pub fn load(&self) -> Vec<HistoryEntry> {
        let Some(bytes) = self.path.as_ref().and_then(|path| std::fs::read(path).ok()) else { return Vec::new() };
        let items: Vec<Value> = serde_json::from_slice(&bytes).unwrap_or_default();
        items.into_iter().filter_map(|item| serde_json::from_value(item).ok()).collect()
    }

    /// Stores `entry` as the newest one, in place of an earlier entry of its artifact. Returns whether it was written.
    pub fn record(&self, entry: HistoryEntry) -> bool {
        let Some(path) = &self.path else { return false };
        let Some(parent) = path.parent() else { return false };
        if std::fs::create_dir_all(parent).is_err() { return false; }
        // Lock a stable sibling: atomic replacement changes the file being updated.
        let Ok(lock) = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path.with_extension("lock")) else { return false };
        if lock.lock().is_err() { return false; }
        let mut entries = self.load();
        if entries.last() == Some(&entry) {
            return true;
        }
        entries.retain(|earlier| earlier.artifact_id != entry.artifact_id);
        entries.push(entry);
        let oldest = entries.len().saturating_sub(MAX_ENTRIES);
        entries.drain(..oldest);
        let Ok(bytes) = serde_json::to_vec_pretty(&entries) else { return false };
        designllm_fsx::write_atomic(path, &bytes).is_ok()
    }

    /// The last [`COMPARED`] entries of artifacts other than `artifact_id`, newest first.
    pub fn latest_besides(&self, artifact_id: Option<&str>) -> Vec<HistoryEntry> {
        let mut entries = self.load();
        entries.retain(|entry| Some(entry.artifact_id.as_str()) != artifact_id);
        entries.reverse();
        entries.truncate(COMPARED);
        entries
    }
}

/// The style axes two looks share.
fn shared_axes(a: &HistoryEntry, b: &HistoryEntry) -> Vec<&'static str> {
    [
        ("archetype", &a.archetype_id, &b.archetype_id),
        ("ground_polarity", &a.ground_polarity, &b.ground_polarity),
        ("accent_hue", &a.accent_hue_bucket, &b.accent_hue_bucket),
        ("font_family", &a.font_family, &b.font_family),
        ("layout_rhythm", &a.layout_rhythm, &b.layout_rhythm),
    ]
    .into_iter()
    .filter(|(_, x, y)| x == y && *x != UNSPECIFIED)
    .map(|(axis, _, _)| axis)
    .collect()
}

/// What the offered looks have in common with the `latest` artifacts, as JSON and as a Markdown section.
#[derive(Debug, Clone, PartialEq)]
pub struct Diversity {
    pub report: Value,
    pub markdown: String,
}

/// The check of `offered` looks (by name) against `latest`. `skipped` says why it does not apply (an explicit brand colour, an
/// existing document): the report then holds that reason alone.
pub fn diversity(offered: &[(String, Look)], latest: &[HistoryEntry], skipped: Option<&str>) -> Diversity {
    if let Some(reason) = skipped {
        return Diversity { report: json!({ "checked": false, "reason": reason }), markdown: String::new() };
    }
    if latest.is_empty() {
        return Diversity { report: json!({ "checked": true, "compared_with": [], "overlaps": [] }), markdown: String::new() };
    }
    let mut overlaps = Vec::new();
    let mut lines = Vec::new();
    for (name, look) in offered {
        for entry in latest {
            let axes = shared_axes(&look.entry, entry);
            if !axes.is_empty() {
                lines.push(format!("- {name} shares {} with {} (`{}`)", axes.join(", "), entry.artifact_id, entry.archetype_id));
                overlaps.push(json!({ "option": name, "artifact_id": entry.artifact_id, "axes": axes }));
            }
        }
    }
    let verdict = if lines.is_empty() {
        "no option shares an axis with them.".to_owned()
    } else {
        format!("choose the option that repeats the fewest axes, or change the repeated ones, unless the user wants a matching look:\n{}", lines.join("\n"))
    };
    Diversity {
        report: json!({ "checked": true, "compared_with": latest, "overlaps": overlaps }),
        markdown: format!("\nDiversity check against the last {} design(s) of this workspace: {verdict}\n", latest.len()),
    }
}

/// The named looks of picked directions, for [`diversity`].
pub fn looks_of(picked: &[SelectedDirection], mode: DesignMode) -> Vec<(String, Look)> {
    picked.iter().map(|item| (item.archetype.id.to_owned(), Look::of_archetype(item.archetype, mode))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!("dlt-design-history-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn entry(artifact_id: &str, archetype: &VisualArchetype) -> HistoryEntry {
        HistoryEntry { artifact_id: artifact_id.into(), ..Look::of_archetype(archetype, DesignMode::Persuade).entry }
    }

    #[test]
    fn the_history_survives_a_reload_keeps_twenty_artifacts_and_the_newest_look_of_each() {
        let dir = TempDir::new("reload");
        let history = DesignHistory::of(Some(&dir.0));
        assert!(history.load().is_empty());
        for index in 0..25 {
            assert!(history.record(entry(&format!("a{index}"), &ARCHETYPES[index % ARCHETYPES.len()])));
        }
        let reloaded = DesignHistory::of(Some(&dir.0)).load();
        assert_eq!(reloaded.len(), MAX_ENTRIES);
        assert_eq!((reloaded[0].artifact_id.as_str(), reloaded[19].artifact_id.as_str()), ("a5", "a24"));

        assert!(history.record(entry("a10", &ARCHETYPES[0])));
        let updated = history.load();
        assert_eq!(updated.iter().filter(|e| e.artifact_id == "a10").count(), 1);
        assert_eq!(updated.last().unwrap(), &entry("a10", &ARCHETYPES[0]));
        let latest: Vec<String> = history.latest_besides(Some("a10")).into_iter().map(|e| e.artifact_id).collect();
        assert_eq!(latest, ["a24", "a23", "a22"], "newest first, without the artifact itself");
        assert!(dir.0.join(".designllm").join("design_history.json").is_file());
    }

    #[test]
    fn a_missing_folder_a_broken_file_and_a_project_store_are_handled() {
        let nowhere = DesignHistory::of(None);
        assert!(!nowhere.record(entry("a", &ARCHETYPES[0])));
        assert!(nowhere.load().is_empty());

        let dir = TempDir::new("store");
        let store = dir.0.join(".designllm");
        let history = DesignHistory::of(Some(&store));
        assert!(history.record(entry("a", &ARCHETYPES[0])));
        assert!(store.join("design_history.json").is_file(), "the store folder is not nested in itself");
        std::fs::write(store.join("design_history.json"), b"{ broken").unwrap();
        assert!(history.load().is_empty());
        std::fs::write(store.join("design_history.json"), br#"[{"artifact_id":"other version"}]"#).unwrap();
        assert!(history.load().is_empty());
        assert!(history.record(entry("b", &ARCHETYPES[1])));
        assert_eq!(history.load().len(), 1);
    }

    #[test]
    fn independent_writers_keep_all_twelve_artifacts() {
        let dir = TempDir::new("concurrent");
        let barrier = std::sync::Barrier::new(12);
        std::thread::scope(|scope| {
            for n in 0..12 {
                let (root, start) = (&dir.0, &barrier);
                scope.spawn(move || {
                    let history = DesignHistory::of(Some(root));
                    start.wait();
                    assert!(history.record(entry(&n.to_string(), &ARCHETYPES[0])));
                });
            }
        });
        let saved = DesignHistory::of(Some(&dir.0)).load();
        assert_eq!(saved.iter().map(|e| &e.artifact_id).collect::<BTreeSet<_>>().len(), 12);
    }

    #[test]
    fn an_applied_direction_is_recognised_by_its_colours() {
        let archetype = &ARCHETYPES[1];
        let p = archetype.palette;
        let token = |id: &str, hex: &str| json!({ "op": "put_token", "token_id": id, "name": id, "values": { "kind": "color", "light": hex, "dark": hex } });
        let operations = json!([token("ground", p.ground), token("ink", &p.ink.to_lowercase()), token("accent", p.accent)]);
        let found = applied_look("a1", &operations, &[], DesignMode::Persuade).unwrap();
        assert_eq!((found.artifact_id.as_str(), found.archetype_id.as_str()), ("a1", archetype.id));

        let copy = format!("Print {} {} {} in the appendix", p.ground, p.ink, p.accent);
        for op in [
            json!({"op":"set_text","text": copy}),
            json!({"op":"add_node","node":{"text":copy}}),
            json!({"op":"replace_web_source","path":"index.html","content":copy}),
        ] {
            assert!(applied_look("a1", &json!([op]), &[], DesignMode::Persuade).is_none());
        }
        let style = json!([{"op":"set_style","patch":{"color":p.ink, "fill":p.ground, "stroke":p.accent}}]);
        assert!(applied_look("a1", &style, &[], DesignMode::Persuade).is_some());
        let declarations = format!("--bg:{}; --fg:{}; --accent:{};", p.ground, p.ink, p.accent);
        for (path, source, applied) in [
            ("index.html", format!("<p>{declarations}</p>"), false),
            ("main.css", format!("/* :root {{{declarations}}} */"), false),
            ("main.css", format!("p{{content:'{declarations}'}}"), false),
            ("index.html", format!("<style>:root {{{declarations}}}</style>"), true),
        ] {
            let ops = json!([{"op":"replace_web_source", "path":path, "content":source}]);
            assert_eq!(applied_look("a1", &ops, &[], DesignMode::Persuade).is_some(), applied, "{path} {source}");
        }
        let css = json!([{ "op": "replace_web_source", "path":"main.css", "content": format!(":root {{ --bg: {}; --fg: {}; --accent: {}; font: x }}", p.ground, p.ink, p.accent) }]);
        assert_eq!(applied_look("a1", &css, &[], DesignMode::Persuade).unwrap().archetype_id, archetype.id);
        assert!(applied_look("a1", &json!([token("ground", p.ground), token("ink", p.ink)]), &[], DesignMode::Persuade).is_none(), "two of its colours are not the look");
    }

    #[test]
    fn overlapping_axes_are_named_and_a_skipped_check_says_why() {
        let archetype = &ARCHETYPES[0];
        let offered = vec![(archetype.id.to_owned(), Look::of_archetype(archetype, DesignMode::Read))];
        let same = diversity(&offered, &[entry("old", archetype)], None);
        assert_eq!(same.report["overlaps"][0]["axes"], json!(["archetype", "ground_polarity", "accent_hue", "font_family", "layout_rhythm"]));
        assert!(same.markdown.contains("with old"), "{}", same.markdown);

        let mut other = entry("old", archetype);
        for axis in [&mut other.archetype_id, &mut other.ground_polarity, &mut other.accent_hue_bucket, &mut other.font_family, &mut other.layout_rhythm] {
            *axis = "different".into();
        }
        assert_eq!(diversity(&offered, &[other], None).report["overlaps"], json!([]));
        assert_eq!(diversity(&offered, &[entry("old", archetype)], Some("brand")).report, json!({ "checked": false, "reason": "brand" }));
    }

    #[test]
    fn hue_buckets_are_centred_on_their_hue() {
        for (hex, bucket) in [("#FF0000", "red"), ("#FF1100", "red"), ("#FF8000", "orange"), ("#00FF00", "green"), ("#0000FF", "blue"), ("#808080", "neutral"), ("#FFFFFF", "neutral")] {
            assert_eq!(hue_bucket(hex), bucket, "{hex}");
        }
    }
}
