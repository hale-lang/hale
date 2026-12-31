//! A strict producer can pass the same expansion in two argument slots.
//! Verify the worker once for arbitrary inputs. Neither the two physical
//! calls nor their consumer is inferred from equality of the arguments.
use super::*;
use hale_model::proof::structural::Op;
use spine::Piece;
use Value::*;

const UNROLL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../lean/Verification/StructuralUnroll.lean"
));

pub(super) fn library(out: &mut String) {
    framed::library(out);
    if !out.contains(UNROLL) {
        out.push_str(UNROLL);
    }
}

// The source helper constructs one word and keeps its suffix unchanged.
// A call that reconstructs, drops or transforms that suffix cannot match.
fn push(ir: &Program, helper: usize, output: usize, v: &Value) -> Option<Piece> {
    let Equations::Return(Construct(k, tag, args)) =
        ir.functions[helper].equations.as_ref().ok()?
    else {
        return None;
    };
    let [Binary(Op::BitAnd, x, m), Slot(1)] = args.as_slice() else {
        return None;
    };
    if *k != output || **x != Slot(0) || !matches!(**m, Lit(_)) {
        return None;
    }
    let word = match v {
        Slot(1) => v.clone(),
        Binary(Op::Shr, a, b) if **a == Slot(1) && matches!(**b, Lit(0..=63)) => v.clone(),
        _ => return None,
    };
    Some(Piece::Push(
        *tag,
        Binary(Op::BitAnd, Box::new(word), m.clone()),
    ))
}

pub(super) fn emit(
    out: &mut String,
    ir: &Program,
    bytes: &[u8],
    producer: usize,
    root: &str,
) -> Option<Json> {
    let returned = spine::strict_call(ir, producer, &[])?;
    let left = spine::strict_call(ir, producer, &[0])?;
    let right = spine::strict_call(ir, producer, &[1])?;
    let i = left.function;
    if returned.arguments.len() != 2
        || i != right.function
        || left.arguments != [Slot(0)]
        || right.arguments != left.arguments
    {
        return None;
    }
    let join = returned.function;
    // The final request is reached after both operand evaluations.
    let reached = replay::reaches(&returned.steps);
    let f = &ir.functions[i];
    let ([Sort::Data(k)], Sort::Data(j), Ok(Equations::Cases(arms))) =
        (f.inputs.as_slice(), f.result, &f.equations)
    else {
        return None;
    };
    let copier = copier(ir, j);
    if !candidate(bytes, &f.name)
        || !candidate(bytes, &copier)
        || !ir.families[j]
            .variants
            .iter()
            .all(|(_, fields)| fields.is_empty() || fields == &[Sort::Word, Sort::Data(j)])
    {
        return None;
    }
    let label = format!("{root}_expand");
    let mut cases = String::new();
    let mut actions = String::new();
    let mut plans = Vec::new();
    for (tag, body) in arms.iter().enumerate() {
        let fields = &ir.families[*k].variants[tag].1;
        if fields.is_empty() {
            let Construct(_, t, vs) = body else {
                return None;
            };
            if !vs.is_empty() {
                return None;
            }
            writeln!(
                cases,
                "  | c{tag} =>
    refine .leaf (.leaf (r := ⟨{tag},[]⟩) (s := ⟨{t},[]⟩) rfl ?_ rfl rfl
      (by intro h; cases h) (fun _ => {label}_copy D{j}.c{t}))
    decide +kernel"
            )
            .unwrap();
            continue;
        }
        if fields != &[Sort::Word, Sort::Data(*k)] {
            return None;
        }
        let mut pieces = vec![Piece::Copy];
        let mut tail = body;
        while let Apply(h, a) = tail {
            if *h == i {
                break;
            }
            let [v, rest] = a.as_slice() else { return None };
            if pieces.len() > 32 {
                return None;
            }
            pieces.push(Piece::Copy);
            pieces.push(push(ir, *h, j, v)?);
            tail = rest;
        }
        if pieces.len() < 5 || !matches!(tail,Apply(next,vs) if *next == i && vs == &[Slot(2)]) {
            return None;
        }
        pieces.reverse();
        let chain = framed::chain(&label, j, &pieces, format!("(f{i} x2)"));
        plans.push(format!("readUnroll artifactBytes entry {tag}"));
        framed::action(
            framed::WASM,
            &mut actions,
            &plans,
            plans.len() - 1,
            &format!("step{tag}"),
            " (x1 : BitVec 64)",
            &["x1".into()],
            ".recur []",
            &chain.operations,
        );
        writeln!(
            cases,
            "  | c{tag} x1 x2 ih =>
    refine Unrolls.next rfl (step{tag} x1) ih ?_
{}",
            chain.steps.trim_end().replace("  ", "    ")
        )
        .unwrap();
    }
    if plans.is_empty() {
        return None;
    }
    writeln!(
        out,
        "namespace Pair
def entry : HaleWasm.Heap.Spine.Entry := ⟨{}, {}, {}, {}, 0⟩
set_option cbv.maxSteps 1000000",
        lean_list(f.name.as_bytes()),
        lean_list(copier.as_bytes()),
        layout(ir, *k),
        layout(ir, j)
    )
    .unwrap();
    images(out, ir, *k, j, false);
    copy(&label, out, ir, j);
    machine::known_stages(out, &plans);
    writeln!(
        out,
        "{actions}
open HaleIR.Structural in
theorem run (x : D{k}) : Unrolls artifactBytes entry (Input.image x) (Output.image (f{i} x)) ∧
    f{producer} x = f{join} (f{i} x) (f{i} x) ∧
    Makes source (.call (.r{producer} x)) ⟨_, Request.r{join} (f{i} x) (f{i} x)⟩ := by
  refine ⟨?_, rfl, {reached}⟩
  induction x with
{cases}
end Pair"
    )
    .unwrap();
    Some(json!({"function":i, "symbol":f.name, "copier":copier, "consumer":join}))
}
