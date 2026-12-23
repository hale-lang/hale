//! Bind manifest metadata to a proof constant in an emitted package.
//! This detects drift between generated files. Lean checks the proof,
//! while the correspondence of its label to its meaning is up to Hale.
pub(super) mod sampling;
use serde_json::Value;

pub(super) fn sha(data: &[u8]) -> String {
    openssl::sha::sha256(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Label the final row, including optional results and open premises.
/// JSON key order is immaterial. Array order and value types matter.
pub(super) fn label(family: &str, row: &Value) -> String {
    let mut canonical = row.clone();
    canonical.sort_all_objects();
    let bytes = format!("hale:{family}:v1:{canonical}");
    format!("{family}_evidence_{}", sha(bytes.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn labels_preserve_sequence_order_but_ignore_object_order_and_spacing() {
        let row = json!({"draws": 2, "trace": {"status": "conditional", "calls": [1,2]}});
        let reordered = serde_json::from_str(
            r#"{ "trace": {"calls":[1, 2], "status":"conditional"}, "draws":2 }"#,
        )
        .unwrap();
        let original = label("sampling", &row);
        assert_eq!(original, label("sampling", &reordered));
        assert_ne!(original, label("execution", &row));
        let mut reversed = row.clone();
        reversed["trace"]["calls"] = json!([2, 1]);
        assert_ne!(original, label("sampling", &reversed));
    }
}
