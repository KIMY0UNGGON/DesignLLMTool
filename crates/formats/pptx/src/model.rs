//! Engine-specific mapping records stored in `NativeSource.mappings`.
//!
//! Each record ties a model id to its PresentationML source: slide part, shape id, relationship, and
//! paragraph/run structure. Records hold identifiers and formatting values only. They never hold package
//! bytes, so the artifact JSON stays small.

use std::collections::BTreeMap;

use designllm_contracts::{DltError, DltResult, ErrorCode, Node, Style};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const KIND_PAGE: &str = "page";
pub const KIND_SHAPE: &str = "shape";
pub const KIND_PICTURE: &str = "picture";
pub const KIND_CONNECTOR: &str = "connector";
pub const ORIGIN_SOURCE: &str = "source";
pub const ORIGIN_ADDED: &str = "added";
/// A slide copied from a slide of the original package. Its part is new; its shapes and relationships come from `copy_of`.
pub const ORIGIN_COPY: &str = "copy";

fn is_false(value: &bool) -> bool { !*value }

/// Mapping of a slide page (`Page.id`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PageMap {
    pub kind: String,
    pub origin: String,
    /// Slide part name, for example `ppt/slides/slide1.xml`. Allocated at prepare time for added pages.
    pub part: String,
    /// `p:sldId/@id`. Unique in the presentation and at least 256.
    pub sld_id: u32,
    /// Relationship id in `ppt/_rels/presentation.xml.rels`. Empty for added pages until the writer assigns one.
    pub rel_id: String,
    /// Notes slide part name when the page has notes, allocated at prepare time.
    pub notes_part: Option<String>,
    /// Largest `p:cNvPr/@id` in the slide, including unmodelled objects. New shapes use the next id.
    pub max_shape_id: u32,
    /// For a copy (`ORIGIN_COPY`): the slide part of the original package that the copy is made from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_of: Option<String>,
    /// The slide is hidden (`p:sld/@show="0"`). PDF export skips it, as PowerPoint does.
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
    /// Drawn with the slide but not part of it: the background, the layout's and the master's shapes, and SmartArt
    /// drawings. Display only. It is never edited and never written back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub display: Vec<DisplayItem>,
}

/// A display-only item of a slide (`PageMap.display`). `after` names the slide node the item is drawn after; `None`
/// draws it before every node of the slide.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DisplayItem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    pub node: Node,
    pub map: ShapeMap,
}

/// Compared by their JSON form, because `Node` has no equality. A `PageMap` keeps its derived equality.
impl PartialEq for DisplayItem {
    fn eq(&self, other: &Self) -> bool {
        serde_json::to_value(self).ok() == serde_json::to_value(other).ok()
    }
}

impl Eq for DisplayItem {}

/// Mapping of a shape, picture, or connector (`Node.id`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ShapeMap {
    pub kind: String,
    pub origin: String,
    /// `p:cNvPr/@id` in the owning slide. Unique within the slide.
    pub cnvpr_id: u32,
    /// Preset geometry name, for example `rect`, `roundRect`, `ellipse`, `line`.
    pub geometry: String,
    /// Adjust values of the preset geometry (`a:prstGeom/a:avLst`), by guide name. Empty: the preset defaults.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub adjust: Vec<(String, i64)>,
    /// True for `p:cNvSpPr/@txBox="1"`.
    pub text_box: bool,
    /// True when the source has a `p:txBody` (or the node was created with one).
    pub has_text_body: bool,
    pub paragraphs: Vec<ParagraphMap>,
    pub body: BodyMap,
    /// Media part for pictures.
    pub media_part: Option<String>,
    /// Relationship id used by `a:blip/@r:embed` for pictures.
    pub rel_id: Option<String>,
    pub flip_h: bool,
    pub flip_v: bool,
    /// `a:xfrm/@rot` in 60000ths of a degree.
    pub rotation: i64,
    /// True when a connector has a tail or head end.
    pub arrow: bool,
    /// Source endpoint markers whose OOXML types are outside the contract's Open/Filled mapping.
    /// They remain in the source XML and cannot be edited through StyleField.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unmapped_head_end: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub unmapped_tail_end: bool,
    /// Endpoint size attributes are preserved in source XML but are not represented by LineEnd.
    #[serde(default, skip_serializing_if = "is_false")]
    pub custom_head_end_size: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub custom_tail_end_size: bool,
    /// Placeholder type when the shape is a placeholder (`title`, `body`, and so on).
    pub placeholder: Option<String>,
    /// `p:ph/@idx` of a placeholder. `layout_plan::ORPHAN_IDX` when it takes no layout placeholder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder_idx: Option<u32>,
    /// `p:ph/@sz` of a placeholder (`half`, `quarter`, ...), when the element has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder_sz: Option<String>,
    /// Render features that this engine does not draw exactly (for example `rotation`, `crop`).
    pub render_notes: Vec<String>,
    /// Anchor of the shape element in its slide part. Used to drop preservation regions when the shape is removed.
    pub anchor: String,
}

/// Text body insets and layout, from `a:bodyPr`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BodyMap {
    /// Left, top, right, bottom insets in EMU.
    pub insets: [i64; 4],
    /// `t`, `ctr`, or `b`.
    pub anchor: String,
    /// True for `wrap="square"`, false for `wrap="none"`.
    pub wrap_square: bool,
    /// A bare normAutofit also opts in to recalculation on text edits.
    #[serde(default, skip_serializing_if = "is_false")]
    pub shrink_fit: bool,
    /// `a:normAutofit fontScale` in thousandths of a percent; 100000 when the text is not shrunk.
    #[serde(default = "full_scale")]
    pub font_scale: u32,
    /// `a:normAutofit lnSpcReduction` in thousandths of a percent; 0 when the line spacing is not reduced.
    #[serde(default)]
    pub line_reduction: u32,
    /// True for `a:spAutoFit`: the shape height follows the text when the text changes (PowerPoint measured: the
    /// height includes both insets and the 517/512 factor, also when the text gets shorter).
    #[serde(default)]
    pub shape_fit: bool,
    /// The first paragraph mark determines the line height when the shape is cleared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_font_size: Option<i64>,
}

fn full_scale() -> u32 {
    100_000
}

impl Default for BodyMap {
    fn default() -> Self {
        Self {
            insets: [91_440, 45_720, 91_440, 45_720], anchor: "t".into(), wrap_square: true,
            shrink_fit: false, font_scale: 100_000, line_reduction: 0, shape_fit: false, end_font_size: None,
        }
    }
}

/// One paragraph: alignment, spacing, and its segments in order.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ParagraphMap {
    /// `left`, `center`, `right`, `justify`, or `distributed`.
    pub align: String,
    /// `a:spcBef` in EMU (stored as whole hundredths of a point times 127). Zero when the spacing is a percentage.
    pub space_before: i64,
    pub space_after: i64,
    /// `a:spcBef` / `a:spcAft` as whole percent of the line. Zero is left out of the JSON.
    #[serde(default, skip_serializing_if = "is_zero_pct")]
    pub space_before_pct: u32,
    #[serde(default, skip_serializing_if = "is_zero_pct")]
    pub space_after_pct: u32,
    /// `a:lnSpc/a:spcPct` in whole percent (100 = single).
    pub line_spacing_pct: u32,
    /// `a:lnSpc/a:spcPts` in EMU. Zero when the line spacing is a percentage. Zero is left out of the JSON.
    #[serde(default, skip_serializing_if = "is_zero_emu")]
    pub line_spacing_pts: i64,
    /// `a:pPr/@marL`, `@indent` (first line, negative = hanging), and `@marR` in EMU. Zero is left out of the JSON,
    /// so mappings without indents keep their bytes.
    #[serde(default, skip_serializing_if = "is_zero_emu")]
    pub left_indent: i64,
    #[serde(default, skip_serializing_if = "is_zero_emu")]
    pub indent: i64,
    #[serde(default, skip_serializing_if = "is_zero_emu")]
    pub right_indent: i64,
    /// The bullet or number of the paragraph, from its own bullet element or the list style it inherits. `None` is left
    /// out of the JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<designllm_contracts::ParagraphList>,
    /// `buClr` as `#RRGGBB`, `buFont/@typeface`, `buSzPct` in whole percent, and `buAutoNum/@startAt`. Each is left out
    /// of the JSON while unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bullet_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bullet_font: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bullet_size_pct: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_at: Option<u32>,
    pub segments: Vec<SegmentMap>,
}

fn is_zero_emu(value: &i64) -> bool {
    *value == 0
}

fn is_zero_pct(value: &u32) -> bool {
    *value == 0
}

/// Formatting underneath the hyperlink's theme colour and underline.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct LinkStyle {
    pub id: String,
    pub color: String,
    pub underline: Option<bool>,
}

impl LinkStyle {
    pub fn restore(&self, style: &mut Style) {
        style.color.clone_from(&self.color);
        style.underline = self.underline;
    }
}

/// A run of characters with one style, a line break, or a protected inline element.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SegmentMap {
    /// `chars` Unicode scalar values that share `style`.
    Run {
        chars: u32,
        style: Style,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link: Option<Box<LinkStyle>>,
    },
    /// `a:br`. One logical character, U+000B.
    Break,
    /// `a:fld` or any unmodelled paragraph child. One logical character, U+FFFC. Never edited as text.
    Atom { element: String, display: String, style: Style },
}

/// Converts a mapping record to JSON for storage.
pub fn to_value<T: Serialize>(value: &T) -> DltResult<Value> {
    serde_json::to_value(value).map_err(|e| DltError::new(ErrorCode::Internal, e.to_string()))
}

/// Reads a mapping record from JSON, reporting the id when it is malformed.
pub fn from_value<T: for<'de> Deserialize<'de>>(id: &str, value: &Value) -> DltResult<T> {
    T::deserialize(value)
        .map_err(|e| DltError::new(ErrorCode::IntegrityError, format!("mapping {id} is malformed: {e}")))
}

/// Mapping table: model id to record JSON. Keys are page ids and node ids.
pub type Mappings = BTreeMap<String, Value>;

#[test]
fn scale_audit_page_mapping_preserves_defaults_and_error_id() {
    let mut value = serde_json::json!({
        "kind": "page", "origin": "source", "part": "ppt/slides/slide1.xml",
        "sld_id": 256, "rel_id": "rId1", "notes_part": null, "max_shape_id": 3
    });
    let page: PageMap = from_value("p1", &value).unwrap();
    assert_eq!(to_value(&page).unwrap(), value);
    value["sld_id"] = Value::Null;
    let err = from_value::<PageMap>("p1", &value).unwrap_err();
    assert_eq!(err.code, ErrorCode::IntegrityError);
    assert!(err.message.contains("mapping p1 is malformed"));
}
