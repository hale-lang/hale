//! Delivery has its own linked body. In particular an error can replace
//! a nonempty result and a successful arm must retain its entire suffix.
use super::*;
use Value::*;

pub(super) const LIBRARY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../lean/Verification/StructuralDispatch.lean"
));

pub(super) fn emit(
    out: &mut String,
    ir: &Program,
    bytes: &[u8],
    step: &spine::PrefixStep<'_>,
    label: &str,
    reader: &str,
) -> Option<Json> {
    let i = step.function;
    let f = &ir.functions[i];
    let [Sort::Data(header), Sort::Data(output)] = f.inputs.as_slice() else {
        return None;
    };
    if step.input != 1 || f.result != Sort::Data(*output) || !candidate(bytes, &f.name) {
        return None;
    }
    let Equations::Cases(arms) = f.equations.as_ref().ok()? else {
        return None;
    };
    let mut cases = String::new();
    let mut nested = BTreeSet::new();
    for (tag, arm) in arms.iter().enumerate() {
        let fields = &ir.families[*header].variants[tag].1;
        for field in fields {
            if let Sort::Data(k) = field {
                if k != header {
                    if ir.families[*k]
                        .variants
                        .iter()
                        .any(|(_, fs)| fs.iter().any(|s| matches!(s,Sort::Data(j) if j!=k)))
                    {
                        return None;
                    }
                    nested.insert(*k);
                }
            }
        }
        let (choice, value) = match arm {
            Slot(1) => (".keep".to_owned(), "data".to_owned()),
            Construct(k, t, vs) if k == output && vs.is_empty() => {
                (format!("(.terminal {t})"), format!("D{output}.c{t}"))
            }
            _ => return None,
        };
        let vars = " _".repeat(fields.len());
        writeln!(
            cases,
            "  | c{tag}{vars} =>
    refine Delivers.run {choice} ?_ (copyResult {value})
    decide +kernel"
        )
        .unwrap();
    }
    writeln!(
        out,
        "namespace Delivery
def symbol : List Nat := {}",
        lean_list(f.name.as_bytes())
    )
    .unwrap();
    for k in &nested {
        writeln!(out, "namespace Family{k}").unwrap();
        wasm::family_image(out, ir, *k);
        writeln!(out, "end Family{k}").unwrap();
    }
    wasm::family_image(out, ir, *header);
    writeln!(
        out,
        "
theorem copyResult (x : D{output}) :
    Runs artifactBytes {reader}.entry .copy (Output.image x) (Output.image x) := by
  have h := {label}_copy (lift{output} x)
  rw [sameOutput] at h
  exact h

theorem run (header : D{header}) (data : D{output}) :
    Delivers artifactBytes {reader}.entry symbol (image header)
      (Output.image data) (Output.image (f{i} header data)) := by
  cases header with
{cases}
end Delivery"
    )
    .unwrap();
    Some(json!({"function":i,"symbol":f.name,"nested":nested}))
}
