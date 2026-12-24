//! Parts of the JSON Schemas that stand beside the types.

use serde_json::{Value, json};

/// An object with these properties and no others.
pub(crate) fn object(properties: &Value, required: &[&str]) -> Value {
    json!({"type":"object","additionalProperties":false,"required":required,"properties":properties})
}

/// A list. Its members have no text of their own.
pub(crate) fn list(items: &Value, about: &str) -> Value {
    json!({"type":"array","items":items,"description":about})
}

/// A text.
pub(crate) fn text(about: &str) -> Value {
    json!({"type":"string","description":about})
}

/// Texts by name.
pub(crate) fn texts(about: &str) -> Value {
    json!({"type":"object","additionalProperties":{"type":"string"},"description":about})
}

/// Yes or no.
pub(crate) fn flag(about: &str) -> Value {
    json!({"type":"boolean","description":about})
}
