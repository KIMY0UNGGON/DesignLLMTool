//! Shared 24x24 line content icon SVG sources (`design/icons/content`, single canonical embedding shared by
//! `designllm-canvas` templates and `designllm-desktop-ui` icon picker, `BUILD-03`).

/// Name and SVG source of every content icon, in the order of `design/icons/content/index.json`.
pub const CONTENT_ICONS: &[(&str, &str)] = &[
    ("home", include_str!("../../../design/icons/content/home.svg")),
    ("search", include_str!("../../../design/icons/content/search.svg")),
    ("user", include_str!("../../../design/icons/content/user.svg")),
    ("settings", include_str!("../../../design/icons/content/settings.svg")),
    ("bell", include_str!("../../../design/icons/content/bell.svg")),
    ("heart", include_str!("../../../design/icons/content/heart.svg")),
    ("star", include_str!("../../../design/icons/content/star.svg")),
    ("cart", include_str!("../../../design/icons/content/cart.svg")),
    ("mail", include_str!("../../../design/icons/content/mail.svg")),
    ("phone", include_str!("../../../design/icons/content/phone.svg")),
    ("calendar", include_str!("../../../design/icons/content/calendar.svg")),
    ("clock", include_str!("../../../design/icons/content/clock.svg")),
    ("map-pin", include_str!("../../../design/icons/content/map-pin.svg")),
    ("camera", include_str!("../../../design/icons/content/camera.svg")),
    ("chart", include_str!("../../../design/icons/content/chart.svg")),
    ("file", include_str!("../../../design/icons/content/file.svg")),
    ("folder", include_str!("../../../design/icons/content/folder.svg")),
    ("download", include_str!("../../../design/icons/content/download.svg")),
    ("upload", include_str!("../../../design/icons/content/upload.svg")),
    ("share", include_str!("../../../design/icons/content/share.svg")),
    ("check", include_str!("../../../design/icons/content/check.svg")),
    ("x", include_str!("../../../design/icons/content/x.svg")),
    ("plus", include_str!("../../../design/icons/content/plus.svg")),
    ("minus", include_str!("../../../design/icons/content/minus.svg")),
    ("menu", include_str!("../../../design/icons/content/menu.svg")),
    ("arrow-up", include_str!("../../../design/icons/content/arrow-up.svg")),
    ("arrow-down", include_str!("../../../design/icons/content/arrow-down.svg")),
    ("arrow-left", include_str!("../../../design/icons/content/arrow-left.svg")),
    ("arrow-right", include_str!("../../../design/icons/content/arrow-right.svg")),
    ("chevron-up", include_str!("../../../design/icons/content/chevron-up.svg")),
    ("chevron-down", include_str!("../../../design/icons/content/chevron-down.svg")),
    ("chevron-left", include_str!("../../../design/icons/content/chevron-left.svg")),
    ("chevron-right", include_str!("../../../design/icons/content/chevron-right.svg")),
    ("lock", include_str!("../../../design/icons/content/lock.svg")),
    ("eye", include_str!("../../../design/icons/content/eye.svg")),
    ("edit", include_str!("../../../design/icons/content/edit.svg")),
    ("trash", include_str!("../../../design/icons/content/trash.svg")),
    ("filter", include_str!("../../../design/icons/content/filter.svg")),
    ("sort", include_str!("../../../design/icons/content/sort.svg")),
    ("refresh", include_str!("../../../design/icons/content/refresh.svg")),
    ("info", include_str!("../../../design/icons/content/info.svg")),
    ("warning", include_str!("../../../design/icons/content/warning.svg")),
    ("play", include_str!("../../../design/icons/content/play.svg")),
];

/// Returns the canonical SVG source for `name`, if present.
pub fn source(name: &str) -> Option<&'static str> {
    CONTENT_ICONS.iter().find(|(icon, _)| *icon == name).map(|(_, svg)| *svg)
}
