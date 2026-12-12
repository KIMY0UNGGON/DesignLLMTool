//! Passwords of Office protection edits (sheet and workbook protect, unprotect). A password is used to apply the edit and is not
//! kept: every stored or shown copy of a change set carries `REDACTED_PASSWORD` in its place (receipt hash, activity feed).
use serde_json::Value;

/// Stands in for a password in every stored or shown copy of an operation.
pub const REDACTED_PASSWORD: &str = "[redacted]";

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
    fn redaction_replaces_each_password_text_and_keeps_the_rest_of_the_operation() {
        let mut value = protect("pw123");
        redact_passwords(&mut value);
        assert_eq!(value, protect(REDACTED_PASSWORD));
        assert!(!value.to_string().contains("pw123"));
    }
}
