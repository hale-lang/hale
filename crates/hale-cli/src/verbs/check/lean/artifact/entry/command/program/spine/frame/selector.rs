//! The last preparation call can project a recursive field of the
//! delivery header. The preceding call's return is a separate obligation.
use super::*;
use Value::*;

pub(super) fn emit(
    out: &mut String,
    ir: &Program,
    bytes: &[u8],
    data: &Value,
    delivery: &spine::PrefixStep<'_>,
    root: &str,
) -> Option<Json> {
    let Apply(i, args) = data else { return None };
    let f = &ir.functions[*i];
    let ([Sort::Data(header)], Sort::Data(output), Ok(Equations::Cases(arms))) =
        (f.inputs.as_slice(), f.result, &f.equations)
    else {
        return None;
    };
    // Use the same open header expression and image as delivery.
    if args.as_slice() != &delivery.args[..1]
        || f.inputs[0] != ir.functions[delivery.function].inputs[0]
    {
        return None;
    }
    let copier = copier(ir, output);
    if !candidate(bytes, &copier) {
        return None;
    }
    // Pair.run already requires this output family to be a spine.
    let label = format!("{root}_select");
    let mut cases = String::new();
    let mut projected = false;
    for (tag, arm) in arms.iter().enumerate() {
        let fields = &ir.families[*header].variants[tag].1;
        match arm {
            Construct(k, t, vs) if *k == output && vs.is_empty() => {
                let vars = " _".repeat(fields.len());
                writeln!(
                    cases,
                    "  | c{tag}{vars} =>
    refine Selects.terminal ?_ ({label}_copy D{output}.c{t})
    decide +kernel"
                )
                .unwrap();
            }
            Slot(slot) => {
                let j = slot.checked_sub(f.inputs.len())?;
                if *fields.get(j)? != f.result {
                    return None;
                }
                projected = true;
                let before = " _".repeat(j);
                let after = " _".repeat(fields.len() - j - 1);
                writeln!(
                    cases,
                    "  | c{tag}{before} child{after} =>
    refine Selects.field {j} ?_ ?_ ({label}_copy child)
    · exact congrArg (fun x => some (HaleWasm.Heap.Image.ref x)) (sameChild child)
    · decide +kernel"
                )
                .unwrap();
            }
            _ => return None,
        }
    }
    if !projected {
        return None;
    }
    let image = if *header == output {
        "Delivery.image".to_owned()
    } else {
        format!("Delivery.Family{output}.image")
    };
    writeln!(
        out,
        "namespace Selector
def entry : HaleWasm.Heap.Spine.Entry := ⟨{}, {}, {}, {}, 0⟩
namespace Output
abbrev image := Pair.Input.image
end Output
theorem sameChild (x : D{output}) : {image} x = Pair.Input.image x := by
  induction x <;> simp only [{image}, Pair.Input.image, *]",
        lean_list(f.name.as_bytes()),
        lean_list(copier.as_bytes()),
        layout(ir, *header),
        layout(ir, output)
    )
    .unwrap();
    copy(&label, out, ir, output);
    writeln!(
        out,
        "theorem run (header : D{header}) :
    Selects artifactBytes entry (Delivery.image header) (Pair.Input.image (f{i} header)) := by
  cases header with
{cases}
end Selector"
    )
    .unwrap();
    Some(json!({"function":i,"copier":copier}))
}
