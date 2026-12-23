//! Preserve the full projected reply and all three independent operands.
//! Only the correlation field is selected for the existing key theorem.
use super::super::lean_string;
use hale_model::proof::{DeliveryWord, KeyedLedger};
use std::fmt::Write;

fn operand(word: &DeliveryWord) -> String {
    match word {
        DeliveryWord::Field(name) => format!("(.field {})", lean_string(name)),
        DeliveryWord::Literal(n) => format!("(.literal ({n} : BitVec 64))"),
    }
}

pub(super) fn statement(
    definitions: &mut String,
    ordinal: u32,
    rule: &KeyedLedger,
    key: &str,
) -> (String, String) {
    let fields = rule
        .reply
        .iter()
        .filter(|(name, _)| name.as_str() != key)
        .map(|(name, word)| format!("({}, {})", lean_string(name), operand(word)))
        .collect::<Vec<_>>()
        .join(", ");
    let k = lean_string(key);
    let guard = operand(&rule.guard);
    let reply = operand(&rule.reply[key]);
    let insert = operand(&rule.insert);
    writeln!(
        definitions,
        r#"
def record_handler_{ordinal} : HaleHistory.Keyed.Records.Body :=
  ⟨{k}, {guard}, {reply}, [{fields}], {insert}⟩

theorem records_{ordinal} : HaleHistory.Keyed.Records.Projects record_handler_{ordinal} :=
  HaleHistory.Keyed.Records.projects _ ⟨fun _ => rfl, fun _ => rfl, fun _ => rfl, by decide +kernel⟩"#
    )
    .unwrap();
    let checked = format!("records_{ordinal}.keys");
    match &rule.identity {
        Some(name) => (
            format!(
                "HaleHistory.Keyed.Identified {} HaleHistory.Keyed.direct",
                lean_string(name)
            ),
            format!("HaleHistory.Keyed.identified _ {checked}"),
        ),
        None => (
            "HaleHistory.Keyed.Checked HaleHistory.Keyed.direct".into(),
            checked,
        ),
    }
}
