//! Passwords of Office protection edits (sheet and workbook protect, unprotect). A password is used to apply the edit and is not
//! kept: every stored or shown copy of a change set carries `REDACTED_PASSWORD` in its place (receipt hash, activity feed),
//! and a proposal that carries a password is refused, because a pending proposal would keep it until it is applied.
use serde_json::Value;

/// Stands in for a password in every stored or shown copy of an operation.
pub const REDACTED_PASSWORD: &str = "[redacted]";

/// Whether a JSON tree carries a `password` with text in it, at any depth. An empty password means no password.
pub fn carries_password(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.iter().any(|(key, child)| {
            (key.as_str() == "password" && child.as_str().is_some_and(|text| !text.is_empty())) || carries_password(child)
        }),
        Value::Array(items) => items.iter().any(carries_password),
        _ => false,
    }
}

/// Replaces every `password` text in a JSON tree with `REDACTED_PASSWORD`, at any depth.
pub fn redact_passwords(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, child) in map.iter_mut() {
                if key.as_str() == "password" && child.is_string() {
                    *child = Value::String(REDACTED_PASSWORD.to_owned());
                } else {
                    redact_passwords(child);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(redact_passwords),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn protect(password: &str) -> Value {
        json!({"operations": [{"op": "edit_office_object", "object_id": "1", "edit": {"action": "protect_sheet", "password": password}}]})
    }

    #[test]
    fn a_password_is_found_at_any_depth_and_an_empty_one_is_not_a_password() {
        assert!(carries_password(&protect("pw123")));
        assert!(!carries_password(&protect("")));
        let without = json!({"operations": [{"op": "edit_office_object", "object_id": "1", "edit": {"action": "unprotect_sheet"}}]});
        assert!(!carries_password(&without));
    }

    #[test]
    fn redaction_replaces_each_password_text_and_keeps_the_rest_of_the_operation() {
        let mut value = protect("pw123");
        redact_passwords(&mut value);
        assert_eq!(value, protect(REDACTED_PASSWORD));
        assert!(!value.to_string().contains("pw123"));
    }
}
