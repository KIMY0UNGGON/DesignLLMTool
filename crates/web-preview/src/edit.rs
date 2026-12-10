//! The page channel of the X6 edit mode. The frames, the messages and the served copy are text and do not depend on the
//! platform, so they are tested everywhere. Only the WebView2 host (`host.rs`, Windows) sends and receives them.
#![cfg_attr(not(windows), allow(dead_code))]

use crate::BoardRevision;
use designllm_contracts::{DltError, DltResult};
use std::path::Path;

/// Prefix of a page message to the host. The runtime posts it followed by one JSON object.
pub const EDIT_MESSAGE_PREFIX: &str = "designllm.edit ";
/// The largest page message the host forwards. The runtime caps the text it sends for one element, so a larger message
/// is not from the runtime.
pub const MAX_EDIT_MESSAGE_BYTES: usize = 64 * 1024;
/// The largest JSON object of a control frame: a selection (its DOM path, tag and id).
const MAX_CONTROL_JSON_BYTES: usize = 4 * 1024;
/// The page runtime. The host adds it to every document of the board before the page's own scripts run (a WebView2
/// document-created script). It is not in the served copy, so the page's content security policy does not apply to it.
pub const EDIT_RUNTIME: &str = include_str!("edit_runtime.js");

/// A control frame the desktop writes to the host, one per line.
#[derive(Debug, PartialEq)]
pub(crate) enum Control {
    /// `load revision\t...`: the revision to show.
    Load(BoardRevision),
    /// `edit mode\ton` or `edit mode\toff`.
    Mode(bool),
    /// `edit restore\t<json object>`: the selection to restore when the next load completes.
    Restore(String),
}

/// The frame that sets edit mode.
pub fn mode_frame(on: bool) -> String {
    format!("edit mode\t{}", if on { "on" } else { "off" })
}

/// The frame that restores a selection after the next load. `json` is one JSON object without control characters.
pub fn restore_frame(json: &str) -> DltResult<String> {
    check_json_object(json)?;
    Ok(format!("edit restore\t{json}"))
}

#[cfg(any(windows, test))]
pub(crate) fn parse_control(line: &str) -> DltResult<Control> {
    if let Some(state) = line.strip_prefix("edit mode\t") {
        return match state {
            "on" => Ok(Control::Mode(true)),
            "off" => Ok(Control::Mode(false)),
            _ => Err(invalid_frame()),
        };
    }
    if let Some(json) = line.strip_prefix("edit restore\t") {
        check_json_object(json)?;
        return Ok(Control::Restore(json.to_owned()));
    }
    BoardRevision::parse(line).map(Control::Load)
}

fn check_json_object(json: &str) -> DltResult<()> {
    if json.len() > MAX_CONTROL_JSON_BYTES || json.chars().any(char::is_control) {
        return Err(invalid_frame());
    }
    match serde_json::from_str::<serde_json::Value>(json) {
        Ok(serde_json::Value::Object(_)) => Ok(()),
        _ => Err(invalid_frame()),
    }
}

fn invalid_frame() -> DltError {
    DltError::invalid("invalid web board control frame")
}

/// The page runtime bound to a per-session capability `nonce` so untrusted page scripts cannot forge edit messages.
#[cfg(any(windows, test))]
pub(crate) fn runtime_script(nonce: &str) -> String {
    debug_assert!(!nonce.is_empty() && !nonce.contains('\'') && !nonce.contains('\\') && !nonce.chars().any(char::is_control));
    EDIT_RUNTIME.replace("__DLT_EDIT_NONCE__", nonce)
}

/// The stdout line for a page message authenticated with the session's `expected_nonce`: `edit\t<json>`.
/// Refuses missing/mismatched nonces, oversized payloads, control characters, and non-object JSON.
#[cfg(any(windows, test))]
pub(crate) fn authenticated_edit_line(message: &str, expected_nonce: &str) -> Option<String> {
    if expected_nonce.is_empty() {
        return None;
    }
    let rest = message.strip_prefix(EDIT_MESSAGE_PREFIX)?;
    let (nonce, payload) = rest.split_once(' ')?;
    if nonce.len() != expected_nonce.len()
        || nonce.bytes().zip(expected_nonce.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) != 0
    {
        return None;
    }
    if payload.len() > MAX_EDIT_MESSAGE_BYTES || payload.chars().any(char::is_control) {
        return None;
    }
    matches!(serde_json::from_str::<serde_json::Value>(payload), Ok(serde_json::Value::Object(_)))
        .then(|| format!("edit\t{payload}"))
}

/// The stdout line for a page message: `edit\t<json>`. None for any other message, and for one with a control character,
/// which the runtime's JSON never has.
#[cfg(any(windows, test))]
#[allow(dead_code)]
pub(crate) fn edit_line(message: &str) -> Option<String> {
    let payload = message.strip_prefix(EDIT_MESSAGE_PREFIX)?;
    (payload.len() <= MAX_EDIT_MESSAGE_BYTES && !payload.chars().any(char::is_control)).then(|| format!("edit\t{payload}"))
}

/// The message that reports the frame the page shows and the edit mode after a load: `{"rev":"<hash>","mode":<bool>}`.
#[cfg(any(windows, test))]
pub(crate) fn state_message(rev: &str, mode: bool) -> String {
    format!("{{\"rev\":\"{rev}\",\"mode\":{mode}}}")
}

/// When edit mode is off, omit `rev` so untrusted page scripts never learn the current revision hash.
#[cfg(any(windows, test))]
pub(crate) fn state_message_for_mode(rev: &str, mode: bool) -> String {
    if mode { state_message(rev, true) } else { mode_message(false) }
}

/// The message that sets edit mode: `{"mode":<bool>}`.
#[cfg(any(windows, test))]
pub(crate) fn mode_message(mode: bool) -> String {
    format!("{{\"mode\":{mode}}}")
}

/// The message that restores a selection: `{"restore":<json object>}`.
#[cfg(any(windows, test))]
pub(crate) fn restore_message(json: &str) -> String {
    format!("{{\"restore\":{json}}}")
}

/// The bytes a file of a board revision is served with. An HTML file (`text/html`, UTF-8, parseable) gets its served copy:
/// each element's start tag carries its source id, and no other byte changes. Every other file, and HTML that cannot be
/// read this way, is served as it is.
pub(crate) fn served_bytes(root: &Path, path: &Path, mime: &str, bytes: Vec<u8>) -> Vec<u8> {
    if mime != "text/html" {
        return bytes;
    }
    let Ok(relative) = path.strip_prefix(root) else { return bytes };
    let relative = relative.to_string_lossy().replace('\\', "/");
    let served = match std::str::from_utf8(&bytes) {
        Ok(text) => designllm_canvas::served_html(&relative, text).ok(),
        Err(_) => None,
    };
    served.map_or(bytes, String::into_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip_and_refuse_anything_else() {
        assert_eq!(parse_control(&mode_frame(true)).unwrap(), Control::Mode(true));
        assert_eq!(parse_control(&mode_frame(false)).unwrap(), Control::Mode(false));
        let restore = "{\"dom\":\"html:0/body:0\",\"tag\":\"p\",\"id\":\"\"}";
        assert_eq!(parse_control(&restore_frame(restore).unwrap()).unwrap(), Control::Restore(restore.into()));
        for bad in [
            "edit mode\tmaybe",
            "edit mode\ton\textra",
            "edit restore\t[1,2]",
            "edit restore\t{\"a\":\"line\nbreak\"}",
            "edit restore\t{\"a\":1}\textra",
            "edit restore\tnot json",
        ] {
            assert!(parse_control(bad).is_err(), "{bad:?}");
        }
        assert!(restore_frame("{\"a\":\"tab\there\"}").is_err());
        assert!(restore_frame(&format!("{{\"a\":\"{}\"}}", "x".repeat(MAX_CONTROL_JSON_BYTES))).is_err());
    }

    #[test]
    fn only_edit_messages_are_forwarded_and_only_as_one_line() {
        assert_eq!(edit_line("designllm.edit {\"kind\":\"deselect\"}").as_deref(), Some("edit\t{\"kind\":\"deselect\"}"));
        assert_eq!(edit_line("designllm.preview.ready"), None);
        assert_eq!(edit_line("designllm.edit {\"a\":\"x\ny\"}"), None);
        let big = format!("designllm.edit {}", "x".repeat(MAX_EDIT_MESSAGE_BYTES + 1));
        assert_eq!(edit_line(&big), None);
    }

    #[test]
    fn host_messages_are_json_objects() {
        let state: serde_json::Value = serde_json::from_str(&state_message(&"a".repeat(64), true)).unwrap();
        assert_eq!(state["mode"], true);
        assert_eq!(state["rev"].as_str().unwrap().len(), 64);
        let restore: serde_json::Value = serde_json::from_str(&restore_message("{\"dom\":\"x\"}")).unwrap();
        assert_eq!(restore["restore"]["dom"], "x");
        assert_eq!(serde_json::from_str::<serde_json::Value>(&mode_message(false)).unwrap()["mode"], false);
    }

    #[test]
    fn served_copy_is_for_html_only_and_keeps_every_other_byte_in_meaning() {
        let root = Path::new("root");
        let html = b"<!doctype html><html><body><p>x</p></body></html>".to_vec();
        let served = served_bytes(root, &root.join("index.html"), "text/html", html.clone());
        let text = String::from_utf8(served).unwrap();
        assert!(text.contains("<p data-dlt-src=\"index.html:"), "{text}");
        assert!(!text.contains("<script"), "the runtime is added by the host, not the file: {text}");
        let css = b"p { color: red; }".to_vec();
        assert_eq!(served_bytes(root, &root.join("a.css"), "text/css", css.clone()), css);
        let outside = Path::new("elsewhere").join("index.html");
        assert_eq!(served_bytes(root, &outside, "text/html", html.clone()), html);
        let bad = vec![0xff, 0xfe, b'<'];
        assert_eq!(served_bytes(root, &root.join("bad.html"), "text/html", bad.clone()), bad);
    }

    #[test]
    fn authenticated_edit_messages_require_matching_session_nonce_and_object_json() {
        let nonce = "0b1c2d3e-4f50-4a6b-8c7d-9e0f1a2b3c4d";
        assert_eq!(
            authenticated_edit_line(&format!("designllm.edit {nonce} {{\"kind\":\"deselect\"}}"), nonce).as_deref(),
            Some("edit\t{\"kind\":\"deselect\"}")
        );
        assert_eq!(authenticated_edit_line("designllm.edit {\"kind\":\"deselect\"}", nonce), None);
        assert_eq!(authenticated_edit_line("designllm.edit wrong-nonce {\"kind\":\"deselect\"}", nonce), None);
        assert_eq!(authenticated_edit_line(&format!("designllm.edit {nonce} [1,2]"), nonce), None);
        assert_eq!(authenticated_edit_line(&format!("designllm.edit {nonce} {{\"a\":\"x\ny\"}}"), nonce), None);
        assert!(runtime_script(nonce).contains(nonce));
        assert!(!runtime_script(nonce).contains("__DLT_EDIT_NONCE__"));
        let off: serde_json::Value = serde_json::from_str(&state_message_for_mode(&"a".repeat(64), false)).unwrap();
        assert_eq!(off["mode"], false);
        assert!(off.get("rev").is_none(), "rev must not be sent while edit mode is off");
        let on: serde_json::Value = serde_json::from_str(&state_message_for_mode(&"a".repeat(64), true)).unwrap();
        assert_eq!(on["mode"], true);
        assert_eq!(on["rev"].as_str().unwrap().len(), 64);
    }

    #[test]
    fn runtime_ignores_synthetic_input_and_page_replaced_builtins() {
        // A page script can dispatch its own events and replace built-ins; the runtime must act only on the user's input and
        // read and send only through the built-ins it captured before the page ran.
        for handler in ["onMove", "onClick", "onDoubleClick", "onKey", "onBlur"] {
            let start = EDIT_RUNTIME.find(&format!("function {handler}(e) {{")).unwrap_or_else(|| panic!("{handler}"));
            let first = EDIT_RUNTIME[start..].lines().nth(1).unwrap();
            assert!(first.contains("if (!e.isTrusted"), "{handler} must refuse synthetic events first: {first}");
        }
        for unsafe_use in ["JSON.stringify", ".getAttribute(", ".hasAttribute(", "e.target", "e.key", "e.ctrlKey", "e.shiftKey"] {
            assert!(!EDIT_RUNTIME.contains(unsafe_use), "{unsafe_use} reads a page-replaceable built-in");
        }
    }

    #[test]
    fn served_copy_uses_forward_slashes_for_nested_files() {
        let root = Path::new("root");
        let path = root.join("docs").join("page.html");
        let served = String::from_utf8(served_bytes(root, &path, "text/html", b"<p>x</p>".to_vec())).unwrap();
        assert!(served.contains("data-dlt-src=\"docs/page.html:"), "{served}");
    }
}
