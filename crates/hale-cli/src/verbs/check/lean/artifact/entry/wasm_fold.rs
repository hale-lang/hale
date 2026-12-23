//! Preserve a read-only recursive computation on a tagged object.
//! Equations and constructor order come from the same structural
//! projection used for the claim. The linked reader determines calls,
//! loads, dispatch and the word returned by each branch.
use super::*;
use hale_model::proof::structural::{Equations, Op, Sort, Value};
use hale_types::proof::{evaluate, Evidence};

pub(super) struct Fold {
    pub(super) ordinal: u32,
    function: usize,
    index: usize,
    symbol: String,
    family: usize,
    variants: Vec<Vec<Sort>>,
    reference: usize,
    member: bool,
    complete: bool,
}

fn supported(v: &Value, index: usize) -> bool {
    match v {
        Value::Slot(_) | Value::Lit(_) => true,
        Value::Binary(Op::Add | Op::Sub | Op::Mul, a, b) => {
            supported(a, index) && supported(b, index)
        }
        Value::Apply(f, args) => *f == index && matches!(args.as_slice(), [Value::Slot(_)]),
        _ => false,
    }
}

pub(super) fn select(
    model: &ApplicationModel,
    table: &ClaimIrTable,
    theorems: &[Theorem],
) -> Vec<Fold> {
    let mut out = Vec::new();
    for t in theorems {
        let Some(row) = table.rows.iter().find(|row| row.ordinal == t.ordinal) else {
            continue;
        };
        let ClaimIr::Proof(q) = &row.law else {
            continue;
        };
        if !matches!(q.predicate, Predicate::Refines(_)) {
            continue;
        }
        let Ok(proofs) = evaluate(table, model, q) else {
            continue;
        };
        let [Evidence::Structural(p)] = proofs.as_slice() else {
            continue;
        };
        let family = &p.program.families[p.family];
        let variants: Vec<_> = family
            .variants
            .iter()
            .map(|(_, fields)| fields.clone())
            .collect();
        if !variants
            .iter()
            .flatten()
            .any(|s| *s == Sort::Data(p.family))
            || variants
                .iter()
                .flatten()
                .any(|s| matches!(s,Sort::Data(k) if *k != p.family))
        {
            continue;
        }
        let select = |id: hale_model::FunctionId, index: usize, member: bool| -> Option<Fold> {
            let f = p.program.functions.get(index)?;
            if f.inputs != [Sort::Data(p.family)] || f.result != Sort::Word {
                return None;
            }
            let Equations::Cases(arms) = f.equations.as_ref().ok()? else {
                return None;
            };
            if !arms.iter().all(|v| supported(v, index)) {
                return None;
            }
            let entity = model.entities.functions.get(id.index())?;
            if entity.kind != FunctionKind::Free || entity.name != f.name {
                return None;
            }
            Some(Fold {
                ordinal: t.ordinal,
                function: id.index(),
                index,
                symbol: f.name.clone(),
                family: p.family,
                variants: variants.clone(),
                reference: p.spec.1,
                member,
                complete: false,
            })
        };
        let mut members = p
            .entries
            .iter()
            .filter_map(|(id, i, _)| select(*id, *i, true))
            .collect::<Vec<_>>();
        if members.len() == p.entries.len() {
            for fold in &mut members {
                fold.complete = true;
            }
        }
        out.extend(members);
        // A specification can be absent from the target. Only attempt
        // its separate entry when the application actually calls it.
        if model
            .relations
            .calls
            .iter()
            .any(|c| c.to == p.spec.0 && c.from != c.to)
        {
            out.extend(select(p.spec.0, p.spec.1, false));
        }
    }
    out
}

fn representation(out: &mut String, k: usize, variants: &[Vec<Sort>], width: usize) {
    writeln!(out, "def rep (m : Mem) : D{k} → W → Prop").unwrap();
    for (tag, slots) in variants.iter().enumerate() {
        let xs = (0..slots.len())
            .map(|i| format!(" x{i}"))
            .collect::<String>();
        writeln!(
            out,
            "  | .c{tag}{xs}, p =>
    let q := m.word p &&& mask 4
    p.toNat + 4 ≤ 2^32 ∧
    q.toNat + {} ≤ 2^32 ∧
    m.word q &&& mask 4 = {tag} ∧",
            4 + 8 * width
        )
        .unwrap();
        let mut fields = Vec::new();
        for (i, sort) in slots.iter().enumerate() {
            let word = format!("m.word (q + {})", 4 + 8 * i);
            fields.push(match sort {
                Sort::Word => format!("{word} = x{i}"),
                Sort::Data(_) => format!("rep m x{i} ({word} &&& mask 4)"),
            });
        }
        if fields.is_empty() {
            fields.push("True".into());
        }
        writeln!(out, "    {}", fields.join(" ∧\n    ")).unwrap();
    }
    writeln!(out, "def cost : D{k} → Nat").unwrap();
    for (tag, slots) in variants.iter().enumerate() {
        let mut xs = String::new();
        let mut sum = "1".to_string();
        for (i, sort) in slots.iter().enumerate() {
            if *sort == Sort::Word {
                xs.push_str(" _");
            } else {
                write!(xs, " x{i}").unwrap();
                write!(sum, " + cost x{i}").unwrap();
            }
        }
        writeln!(out, "  | .c{tag}{xs} => {sum}").unwrap();
    }
}

fn proof(script: &str, width: usize, index: usize) -> String {
    let mut bounds = Vec::new();
    let mut ranges = String::new();
    for i in 0..width {
        let offset = 4 + 8 * i;
        let name = format!("b{offset}");
        writeln!(
            ranges,
            "      have {name} := low (m.word p &&& mask 4) {offset} (by omega)"
        )
        .unwrap();
        bounds.push(name);
    }
    script
        .replace("SOURCE", &format!("f{index}"))
        .replace("RANGES", ranges.trim_end())
        .replace("BOUNDS_CSV", &bounds.join(","))
        .replace("BOUNDS", &bounds.join(" "))
}

pub(super) fn emit(
    folds: &[Fold],
    text: &mut String,
    entries: &mut Vec<serde_json::Value>,
    bindings: &mut Vec<serde_json::Value>,
) {
    if folds.is_empty() {
        return;
    }
    session::events(text);
    for lib in [
        include_str!("../../../../../../../../lean/Verification/Record.lean"),
        include_str!("../../../../../../../../lean/Verification/WasmTrace.lean"),
        include_str!("../../../../../../../../lean/Verification/WasmFold.lean"),
    ] {
        if !text.contains(lib) {
            text.push_str(lib);
        }
    }
    for fold in folds {
        let Fold {
            ordinal: n,
            function: id,
            index: i,
            symbol,
            family,
            variants,
            reference,
            member,
            complete,
        } = fold;
        let ns = format!("WasmFold{n}_{id}");
        let root = format!("fold_{n}_{id}");
        let width = variants.iter().map(Vec::len).max().unwrap();
        let entry = format!("foldEntry artifactBytes {}", lean_list(symbol.as_bytes()));
        let depth = proof(
            include_str!("../../../../../../../../lean/Verification/WasmFoldDepth.lean"),
            width,
            *i,
        );
        let result = proof(
            include_str!("../../../../../../../../lean/Verification/WasmFoldResult.lean"),
            width,
            *i,
        );
        writeln!(
            text,
            "
namespace {ns}
open HaleTrace hiding W
open HaleWasm.Trace HaleIR.Equations{n}
set_option linter.unusedSimpArgs false"
        )
        .unwrap();
        representation(text, *family, variants, width);
        writeln!(
            text,
            "
def entry := {entry}
theorem paths : entry.checked entry.tree := by decide +kernel
theorem depth : ∀ m x p, rep m x p → ∀ depth, cost x < depth → ({entry}).bounded m depth p := by
{depth}
theorem result : ({entry}).refines rep f{i} := by
{result}
end {ns}

open {ns} in
theorem {root}_returns (e : HaleTrace.Env) : ∃ v, entry.tree.value 128 e 0 (fun _ => 8) = some v :=
  entry.returns _ paths e 0 _

open {ns} in
theorem {root}_depth : ∀ m x p, rep m x p → ∀ depth, cost x < depth → entry.bounded m depth p :=
  {ns}.depth

open {ns} in
theorem {root}_value : entry.refines rep HaleIR.Equations{n}.f{i} := {ns}.result"
        )
        .unwrap();
        entries.push(json!({"function":id,"symbol":symbol,"abi":"wasm-structural-word",
            "arity":1,"registers":[1],"pointer_bytes":4,"payload_bytes":4+8*width,
            "execution":format!("{root}_value"),"invocation":format!("{root}_returns"),
            "runtime":{"theorem":format!("{root}_depth")},
            "evidence":"instruction-semantics",
            "requires":"validated Wasm32, defined accesses, readable tagged input throughout, normal arena calls preserving the input, sufficient available stack"}));
        if *member && *complete {
            let label = format!("c_{n}_s{id}_bytes");
            writeln!(
                text,
                "
open {ns} HaleIR.Equations{n} in
theorem {label} : entry.refines rep f{reference} := by
  intro m x p given d v run
  exact ({root}_value m x p given d v run).trans (returns_{i}.at_input x)
"
            )
            .unwrap();
            bindings.push(json!({"ordinal":n,"function":id,"symbol":symbol,"theorem":label,
                "observation":"recursive entry return against the specification on represented inputs"}));
        }
    }
}
