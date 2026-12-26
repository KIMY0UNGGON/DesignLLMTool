//! Refusals for contract v1.2 values that PresentationML does not store or draw yet (P0). A change or a write that
//! carries such a value is refused as a whole. The message and the diagnostic name the fields, and nothing is dropped
//! silently (R09). The reader produces a gradient only on rectangles, ellipses, and paths, and `check_gradient` accepts
//! exactly those, so existing decks are unaffected.

use designllm_contracts::{
    Diagnostic, DltError, DltResult, ErrorCode, FillRule, Gradient, Interaction, Node, NodeKind, Page, PathCommand, PathSpec,
    Shadow, Style, StyleField, StylePatch,
};
use designllm_package::{is_cfb_container, opc, Package};

use crate::editable::{parse_colour, MAX_COORDINATE};

/// Diagnostic code of every v1.2 refusal.
pub const UNSUPPORTED_V12: &str = "UNSUPPORTED_V12";
/// Refused before ZIP parsing: CFB bytes are not a PPTX package.
pub const COMPOUND_CONTAINER_UNSUPPORTED: &str = "pptx.compound_container_unsupported";
/// Refused because the package contains signature markers this codec cannot validate or renew.
pub const DIGITAL_SIGNATURE_UNSUPPORTED: &str = "pptx.digital_signature_unsupported";
/// Structural error while inspecting OPC signature metadata.
pub const OPC_ERROR: &str = "PPTX_OPC_ERROR";

/// Opens a PPTX package after checking its container and OPC signature markers.
pub fn open_package(bytes: &[u8]) -> DltResult<Package> {
    if is_cfb_container(bytes) {
        return Err(refuse_package(
            COMPOUND_CONTAINER_UNSUPPORTED,
            "PPTX input uses the OLE Compound File container, not a PPTX ZIP package; the CFB header alone does not identify the document type or protection state",
        ));
    }
    let package = Package::open(bytes)?;
    check_package(&package)?;
    Ok(package)
}

/// Refuses signature markers and malformed signature metadata in an already opened package.
pub fn check_package(package: &Package) -> DltResult<()> {
    match opc::has_digital_signature(package) {
        Ok(false) => Ok(()),
        Ok(true) => Err(refuse_package(
            DIGITAL_SIGNATURE_UNSUPPORTED,
            "PPTX package has OPC digital-signature markers; this codec cannot validate or renew signatures, so it is refused",
        )),
        Err(error) => {
            let message = format!("PPTX signature metadata is malformed and cannot be checked: {}", error.message);
            let mut refusal = DltError::new(ErrorCode::InvalidArgument, message.clone());
            refusal.diagnostics.push(Diagnostic {
                code: OPC_ERROR.into(),
                message,
                node_id: None,
                blocking: true,
                params: Default::default(),
            });
            Err(refusal)
        }
    }
}

fn refuse_package(code: &str, message: &str) -> DltError {
    let mut error = DltError::unsupported(message);
    error.diagnostics.push(Diagnostic {
        code: code.into(),
        message: message.into(),
        node_id: None,
        blocking: true,
        params: Default::default(),
    });
    error
}

/// An UNSUPPORTED_OPERATION error whose diagnostic repeats the message and names the node, when there is one.
pub fn refuse(message: impl Into<String>, node_id: Option<&str>) -> DltError {
    let message = message.into();
    let mut error = DltError::unsupported(message.clone());
    error.diagnostics.push(Diagnostic {
        code: UNSUPPORTED_V12.into(),
        message,
        node_id: node_id.map(str::to_string),
        blocking: true,
        params: Default::default(),
    });
    error
}

/// Refuses a style that carries a v1.2 value. `context` completes "not supported {context} yet".
/// The v1.2 fields the PPTX reader and writer hold natively: text underline and strikethrough, the vertical alignment of a
/// text body, and the dash of an outline. `check_node` refuses the dash on a text node, which has no outline.
fn written_field(field: StyleField) -> bool {
    matches!(field, StyleField::Underline | StyleField::Strikethrough | StyleField::VerticalAlign | StyleField::StrokeDash)
}

pub fn check_style(style: &Style, context: &str, node_id: Option<&str>) -> DltResult<()> {
    let names: Vec<String> = style
        .non_default_v12_fields()
        .into_iter()
        .filter(|field| !written_field(*field))
        .map(|field| field.name().to_string())
        .collect();
    if names.is_empty() {
        return Ok(());
    }
    Err(refuse(format!("style {} is not supported {context} yet", names.join(", ")), node_id))
}

/// Refuses a patch that sets or clears a v1.2 field, and every patch that clears a field (P0).
pub fn check_patch(patch: &StylePatch, context: &str, node_id: Option<&str>) -> DltResult<()> {
    if !patch.clear.is_empty() {
        let names: Vec<String> = patch.clear.iter().copied().map(|field| field.name().to_string()).collect();
        return Err(refuse(format!("clearing style fields ({}) is not supported {context} yet", names.join(", ")), node_id));
    }
    let names: Vec<String> = patch
        .set_fields()
        .into_iter()
        .filter(|field| field.is_v12() && !written_field(*field))
        .map(|field| field.name().to_string())
        .collect();
    if names.is_empty() {
        return Ok(());
    }
    Err(refuse(format!("style {} is not supported {context} yet", names.join(", ")), node_id))
}

/// Refuses a new shadow on a shape whose preset is not `rect` or `ellipse`. The reader keeps the shadow of an imported
/// preset outline (a rounded rectangle, a star) and draws it, but a shadow set in the app is refused on other presets.
/// The node model has no preset, so the caller passes the `geometry` of the shape's mapping record.
pub fn check_shadow_preset(preset: &str, node_id: &str, context: &str) -> DltResult<()> {
    if matches!(preset, "rect" | "ellipse") {
        return Ok(());
    }
    Err(refuse(format!("shadows on {preset} shapes are not supported {context} yet; only rectangles and ellipses take a shadow"), Some(node_id)))
}

/// Refuses the shadows of a node that the canonical form cannot hold (see `editable`): a rectangle or ellipse kind (the
/// preset is checked by `check_shadow_preset`), at most one shadow, no spread, a representable distance, and a colour of
/// `#RRGGBB` or `#RRGGBBAA`. A blur is written with a loss entry instead of being refused. An empty list is always
/// accepted, so a shadow can be cleared on any node.
pub fn check_shadows(shadows: &[Shadow], kind: NodeKind, node_id: &str, context: &str) -> DltResult<()> {
    let Some(shadow) = shadows.first() else { return Ok(()) };
    let id = Some(node_id);
    if !matches!(kind, NodeKind::Rectangle | NodeKind::Ellipse) {
        return Err(refuse(
            format!("shadows on {kind:?} nodes are not supported {context} yet; only rectangles and ellipses take a shadow"),
            id,
        ));
    }
    if shadows.len() > 1 {
        return Err(refuse(format!("more than one shadow is not supported {context} yet"), id));
    }
    if shadow.spread != 0 {
        return Err(refuse(format!("shadow spread is not supported {context} yet"), id));
    }
    if shadow.blur < 0 {
        return Err(DltError::invalid(format!("{node_id}: a shadow blur cannot be negative")));
    }
    let max = MAX_COORDINATE as u64;
    if [shadow.x, shadow.y, shadow.blur].iter().any(|value| value.unsigned_abs() > max) {
        return Err(refuse(format!("a shadow value is outside the range that PowerPoint stores {context}"), id));
    }
    if crate::editable::dir_dist_of(shadow.x, shadow.y, shadow.direction_60000ths.zip(shadow.distance_emu)).1 > MAX_COORDINATE {
        return Err(refuse(format!("shadow distance is outside the range that PowerPoint stores {context}"), id));
    }
    if parse_colour(&shadow.color).is_none() {
        return Err(DltError::invalid(format!("{node_id}: shadow colour {:?} must be #RRGGBB or #RRGGBBAA", shadow.color)));
    }
    Ok(())
}

/// Refuses a gradient fill that the canonical form cannot hold. A gradient belongs to a rectangle, an ellipse, or a vector
/// path, the kinds the writer paints it on, and it has exactly two stops: a position in 0..=1000 and a `#RRGGBB` colour.
/// The reader keeps the first and the last stop of a gradient with more stops, so every deck it reads is accepted.
fn check_gradient(gradient: Option<Gradient>, kind: NodeKind, node_id: &str, context: &str) -> DltResult<()> {
    let Some(gradient) = gradient else { return Ok(()) };
    let id = Some(node_id);
    if !matches!(kind, NodeKind::Rectangle | NodeKind::Ellipse | NodeKind::Path) {
        return Err(refuse(
            format!("gradient fills on {kind:?} nodes are not supported {context} yet; only rectangles, ellipses, and paths take a gradient"),
            id,
        ));
    }
    if gradient.stops.len() != 2 {
        return Err(refuse(
            format!("a gradient with {} stops is not supported {context} yet; a gradient has exactly two stops", gradient.stops.len()),
            id,
        ));
    }
    for stop in &gradient.stops {
        if stop.pos_milli > 1000 {
            return Err(DltError::invalid(format!("{node_id}: a gradient stop position must be 0 to 1000")));
        }
        let hex = stop.color.strip_prefix('#').unwrap_or("");
        if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(DltError::invalid(format!("{node_id}: gradient stop colour {:?} must be #RRGGBB", stop.color)));
        }
    }
    Ok(())
}

/// Refuses a vector path that the canonical custom geometry cannot hold (see `editable`): the nonzero fill rule, a view box
/// at the origin, a positive size, at least one command whose first command is `moveTo`, and coordinates in the DrawingML
/// range.
pub fn check_path(path: &PathSpec, node_id: &str, context: &str) -> DltResult<()> {
    let id = Some(node_id);
    if path.fill_rule != FillRule::Nonzero {
        return Err(refuse(format!("an even-odd fill rule is not supported {context} yet"), id));
    }
    if path.view_box.x != 0 || path.view_box.y != 0 {
        return Err(refuse(
            format!("a view box with an origin other than 0, 0 is not supported {context} yet"),
            id,
        ));
    }
    if path.view_box.width <= 0 || path.view_box.height <= 0 {
        return Err(DltError::invalid(format!("{node_id}: the path view box must be positive")));
    }
    let max = MAX_COORDINATE as u64;
    if path.view_box.width.unsigned_abs() > max || path.view_box.height.unsigned_abs() > max {
        return Err(refuse(format!("the path size is outside the range that PowerPoint stores {context}"), id));
    }
    if path.commands.is_empty() {
        return Err(refuse(format!("an empty vector path is not supported {context} yet"), id));
    }
    if !matches!(path.commands.first(), Some(PathCommand::MoveTo { .. })) {
        return Err(refuse(format!("a vector path that does not start with moveTo is not supported {context} yet"), id));
    }
    let in_range = |value: i64| value.unsigned_abs() <= max;
    let outside = path.commands.iter().any(|command| match *command {
        PathCommand::MoveTo { x, y } | PathCommand::LineTo { x, y } => !in_range(x) || !in_range(y),
        PathCommand::CubicTo { x1, y1, x2, y2, x, y } => [x1, y1, x2, y2, x, y].into_iter().any(|value| !in_range(value)),
        PathCommand::Close => false,
    });
    if outside {
        return Err(refuse(format!("a path coordinate is outside the range that PowerPoint stores {context}"), id));
    }
    Ok(())
}

/// Refuses a vector path that carries a text field away from its default: a path has no text body, so the writer keeps none
/// of these fields and they would be lost on save without a refusal. The reader gives a path the defaults.
fn check_path_text(style: &Style, node_id: &str, context: &str) -> DltResult<()> {
    let base = Style::default();
    let differs = [
        ("font_family", style.font_family != base.font_family),
        ("font_size", style.font_size != base.font_size),
        ("color", style.color != base.color),
        ("bold", style.bold != base.bold),
        ("italic", style.italic != base.italic),
        ("align", style.align != base.align),
    ];
    let names: Vec<&str> = differs.into_iter().filter(|(_, differ)| *differ).map(|(name, _)| name).collect();
    if names.is_empty() {
        return Ok(());
    }
    Err(refuse(
        format!("text formatting ({}) of a vector path is not supported {context} yet: a path has no text", names.join(", ")),
        Some(node_id),
    ))
}

/// Refuses a node that uses a v1.2 kind, field, or value: a vector path without its geometry, with text, or with a text
/// field away from its default, the `NodeExt` fields, a style value, layout fields and grid mode, `OpenUrl` and `Back`
/// interactions, and variant patches. A vector path and a preset shape's shadow are checked in their canonical forms.
/// Children are checked too.
pub fn check_node(node: &Node, context: &str) -> DltResult<()> {
    let id = Some(node.id.as_str());
    if node.kind == NodeKind::Video {
        return Err(refuse(format!("video nodes (NodeKind::Video) are not supported {context} yet"), id));
    }
    if node.kind == NodeKind::Path {
        let Some(path) = &node.ext.path else {
            return Err(refuse(format!("vector paths (NodeKind::Path) without ext.path are not supported {context} yet"), id));
        };
        check_path(path, &node.id, context)?;
        if !node.text.is_empty() {
            return Err(refuse(format!("text in a vector path is not supported {context} yet"), id));
        }
        check_path_text(&node.style, &node.id, context)?;
    }
    // `ext.path` belongs to a vector path only, and it has been checked above.
    let mut ext = node.ext.set_fields();
    if node.kind == NodeKind::Path {
        ext.retain(|field| *field != "path");
    }
    if node.kind != NodeKind::Group {
        // A turn and a mirror are read from the shape's xfrm, drawn, and written back with it.
        ext.retain(|field| !matches!(*field, "rotation_millidegrees" | "flip_h" | "flip_v"));
    }
    if node.kind == NodeKind::Image {
        // The crop of a picture is read from `a:srcRect` and drawn.
        ext.retain(|field| *field != "image_crop_pixel_rect");
    }
    if !ext.is_empty() {
        return Err(refuse(format!("node fields {} are not supported {context} yet", ext.join(", ")), id));
    }
    let mut style = node.style.clone();
    if node.kind == NodeKind::Line {
        style.stroke_start = None;
        style.stroke_end = None;
    }
    check_shadows(&style.shadows, node.kind, &node.id, context)?;
    style.shadows.clear();
    check_gradient(style.gradient.take(), node.kind, &node.id, context)?;
    check_style(&style, context, id)?;
    if node.kind == NodeKind::Text && node.style.stroke_dash.is_some() {
        return Err(refuse(format!("style stroke_dash is not supported {context} yet on text nodes; text has no outline"), id));
    }
    if let Some(layout) = &node.layout {
        let fields = layout.v12_fields();
        if !fields.is_empty() {
            return Err(refuse(format!("layout {} is not supported {context} yet", fields.join(", ")), id));
        }
    }
    for interaction in &node.interactions {
        let name = match interaction {
            Interaction::OpenUrl { .. } => Some("open_url"),
            Interaction::Back => Some("back"),
            _ => None,
        };
        if let Some(name) = name {
            return Err(refuse(format!("interaction {name} is not supported {context} yet"), id));
        }
    }
    for patch in node.variants.values() {
        check_patch(patch, context, id)?;
    }
    for child in &node.children {
        check_node(child, context)?;
    }
    Ok(())
}

/// Refuses a page that carries a value the PPTX adapter does not preserve: component role, page name, or unsupported node fields.
pub fn check_page(page: &Page, context: &str) -> DltResult<()> {
    if page.role.is_some() {
        return Err(refuse(format!("component page roles are not supported {context} yet"), None));
    }
    if page.name.is_some() {
        return Err(refuse(format!("page names are not supported {context} yet"), None));
    }
    page.nodes.iter().try_for_each(|node| check_node(node, context))
}

#[cfg(test)]
mod tests {
    use super::*;
    use designllm_contracts::{StrokeDash, VerticalAlign};

    #[test]
    fn written_decorations_pass_and_other_v12_fields_are_still_refused() {
        let decorated = Style {
            underline: Some(true),
            strikethrough: Some(true),
            vertical_align: Some(VerticalAlign::Middle),
            stroke_dash: Some(StrokeDash::Dashed),
            ..Style::default()
        };
        assert!(check_style(&decorated, "in slides", None).is_ok());
        let spaced = Style { letter_spacing: Some(100), ..Style::default() };
        assert!(check_style(&spaced, "in slides", None).is_err());

        let patch = StylePatch { underline: Some(true), stroke_dash: Some(StrokeDash::Dotted), ..StylePatch::default() };
        assert!(check_patch(&patch, "in slides", None).is_ok());
        let patch = StylePatch { letter_spacing: Some(100), ..StylePatch::default() };
        assert!(check_patch(&patch, "in slides", None).is_err());
    }

    fn two_stop_gradient() -> Gradient {
        Gradient {
            angle_millideg: 90_000,
            stops: vec![
                designllm_contracts::GradientStop { pos_milli: 0, color: "#FF0000".into() },
                designllm_contracts::GradientStop { pos_milli: 1000, color: "#0000FF".into() },
            ],
        }
    }

    #[test]
    fn a_gradient_is_accepted_on_a_shape_and_refused_elsewhere() {
        assert!(check_gradient(None, NodeKind::Text, "n", "in slides").is_ok());
        assert!(check_gradient(Some(two_stop_gradient()), NodeKind::Rectangle, "n", "in slides").is_ok());
        assert!(check_gradient(Some(two_stop_gradient()), NodeKind::Ellipse, "n", "in slides").is_ok());
        assert!(check_gradient(Some(two_stop_gradient()), NodeKind::Path, "n", "in slides").is_ok());
        assert!(check_gradient(Some(two_stop_gradient()), NodeKind::Text, "n", "in slides").is_err());
        assert!(check_gradient(Some(two_stop_gradient()), NodeKind::Line, "n", "in slides").is_err());
    }

    #[test]
    fn a_gradient_needs_two_stops_with_a_valid_position_and_colour() {
        let mut three = two_stop_gradient();
        three.stops.push(designllm_contracts::GradientStop { pos_milli: 500, color: "#00FF00".into() });
        assert!(check_gradient(Some(three), NodeKind::Rectangle, "n", "in slides").is_err());
        let mut far = two_stop_gradient();
        far.stops[1].pos_milli = 1001;
        assert!(check_gradient(Some(far), NodeKind::Rectangle, "n", "in slides").is_err());
        let mut named = two_stop_gradient();
        named.stops[0].color = "red".into();
        assert!(check_gradient(Some(named), NodeKind::Rectangle, "n", "in slides").is_err());
    }

    #[test]
    fn a_gradient_patch_is_still_refused() {
        let patch = StylePatch { gradient: Some(two_stop_gradient()), ..StylePatch::default() };
        assert!(check_patch(&patch, "in slides", None).is_err());
    }
}
