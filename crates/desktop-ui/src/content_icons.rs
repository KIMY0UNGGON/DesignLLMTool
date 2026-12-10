//! The content icons a user can put into a canvas or slide (`design/icons/content`, 43 one-path line icons on a 24
//! grid). The picker finds them by their Korean or English keywords (`index.json`); the inserted node is a Path with
//! the icon's own path data and an `IconRef`, the same form the canvas templates use.

use std::sync::OnceLock;

use designllm_contracts::{IconRef, PathSpec, Rect};
use serde::Deserialize;

/// Name and SVG source of every content icon, re-exported from `designllm-render` (`BUILD-03`).
pub use designllm_render::content_icons::CONTENT_ICONS;

const INDEX: &str = include_str!("../../../design/icons/content/index.json");

#[derive(Deserialize)]
struct Index {
    version: u32,
    icons: Vec<Entry>,
}

#[derive(Clone, Deserialize)]
pub struct Entry {
    pub name: String,
    pub purpose: String,
    pub keywords: Vec<String>,
    #[serde(default)]
    pub keywords_en: Vec<String>,
}

fn index() -> &'static (u32, Vec<Entry>) {
    static INDEX_CELL: OnceLock<(u32, Vec<Entry>)> = OnceLock::new();
    INDEX_CELL.get_or_init(|| {
        let parsed: Index = serde_json::from_str(INDEX).expect("design/icons/content/index.json is valid");
        (parsed.version, parsed.icons)
    })
}

/// The SVG of a content icon.
pub fn source(name: &str) -> Option<&'static str> {
    designllm_render::content_icons::source(name)
}

/// The icons whose name, purpose or keywords contain `query` (case-insensitive, spaces ignored), in index order.
/// An empty query lists every icon.
pub fn search(query: &str) -> Vec<&'static Entry> {
    let wanted: String = query.split_whitespace().collect::<String>().to_lowercase();
    index()
        .1
        .iter()
        .filter(|entry| {
            wanted.is_empty()
                || entry.name.contains(&wanted)
                || entry.purpose.replace(' ', "").to_lowercase().contains(&wanted)
                || entry.keywords.iter().chain(&entry.keywords_en).any(|keyword| keyword.replace(' ', "").to_lowercase().contains(&wanted))
        })
        .collect()
}

/// The path of a content icon on its 24 grid and the reference the node keeps.
pub fn path_of(name: &str) -> Option<(PathSpec, IconRef)> {
    let svg = source(name)?;
    let start = svg.find(" d=\"")? + 4;
    let end = start + svg[start..].find('"')?;
    let path = PathSpec::from_svg(&svg[start..end], Rect { x: 0, y: 0, width: 24_000, height: 24_000 }).ok()?;
    Some((path, IconRef { set: "content".into(), name: name.into(), version: index().0.to_string() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_indexed_icon_has_a_source_and_a_path() {
        assert_eq!(index().1.len(), CONTENT_ICONS.len());
        for entry in &index().1 {
            assert!(path_of(&entry.name).is_some(), "{} has a usable path", entry.name);
        }
    }

    #[test]
    fn korean_and_english_keywords_find_icons() {
        let names = |query: &str| search(query).iter().map(|entry| entry.name.clone()).collect::<Vec<_>>();
        assert!(names("집").contains(&"home".to_owned()));
        assert!(names("돋보기").contains(&"search".to_owned()));
        assert!(names("Cart").contains(&"cart".to_owned()));
        assert_eq!(search("").len(), CONTENT_ICONS.len());
        assert!(search("없는말").is_empty());
    }
}
