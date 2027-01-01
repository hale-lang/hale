//! Project a lossless word stream only when every nonterminal is a
//! single word with a tail. Other families retain their length proof.
mod consumption;
mod count;
mod traversal;
mod payload;
mod expansion;
mod prefix;
pub(in crate::verbs::check::lean) use prefix::prefix_lemma;
mod range;
use super::Proof;
use hale_model::proof::structural::ByteOutput;
use std::fmt::Write;

const OUTPUT: &str = include_str!("../../../../../../../../lean/Verification/Output.lean");

pub(super) fn view(out: &mut String, ns: &str, k: usize, cell: &ByteOutput) {
    let tag = cell.tag;
    let (pair, rest) = if cell.tail == 1 {
        ("w rest", "_ rest")
    } else {
        ("rest w", "rest _")
    };
    if !out.contains(OUTPUT) {
        out.push_str(OUTPUT);
    }
    writeln!(
        out,
        "namespace {ns}
def words : D{k} → List (BitVec 64)
  | .c{tag} {pair} => w :: words rest
  | _ => []
def terminal : D{k} → D{k}
  | .c{tag} {rest} => terminal rest
  | x => x
def stream : HaleIR.Structural.Output.View D{k} where
  span := span
  words := words
  terminal := terminal
  cons := fun w rest => .c{tag} {pair}
  length x := by induction x <;> simp [words, span, *]
  ends x := by induction x <;> simp [terminal, span, *]
  recover x := by induction x <;> simp [words, terminal, *]
end {ns}"
    )
    .unwrap();
}

pub(super) fn emit(out: &mut String, ordinal: u32, p: &Proof<'_>, ns: &str) {
    if let Some(m) = &p.payload {
        payload::emit(out, ordinal, p, ns, m);
    }
    if let Some(t) = &p.traversal {
        traversal::emit(out, ordinal, p, ns, t);
    }
    if let Some(m) = &p.map_size {
        count::emit(out, ordinal, p, ns, m);
    }
    if let Some(r) = &p.consumption {
        consumption::emit(out, ordinal, p, ns, r);
    }
    if let Some(w) = &p.expansion {
        expansion::emit(out, ordinal, p, ns, w);
    }
    let Some(c) = &p.capacity else {
        let Some(plan) = &p.bytes else { return };
        // Readers and writers already have a view. A map has
        // only a span, and other streams need both definitions.
        if p.consumption.is_none() && p.expansion.is_none() {
            if p.map_size.is_none() && p.traversal.is_none() {
                let mut tails = vec![None; p.program.families[plan.output].variants.len()];
                tails[plan.cell.tag] = Some(plan.cell.tail);
                writeln!(out, "namespace {ns}").unwrap();
                super::span(out, p, plan.output, &tails, "span");
                writeln!(out, "end {ns}").unwrap();
            }
            view(out, ns, plan.output, &plan.cell);
        }
        range::standalone(out, p, ns, ordinal, plan);
        return;
    };
    let Some(cell) = c.byte_output(p.program) else {
        return;
    };
    if p.delivery.is_empty() {
        view(out, ns, c.result, &cell);
    }
    let reference = p.spec.1;
    let vars = (0..p.program.functions[reference].inputs.len())
        .map(|i| format!("x{i}"))
        .collect::<Vec<_>>();
    let args = vars.join(" ");
    let tuple = vars.join(", ");
    let root = hale_lean::capacity::theorem(c, ordinal);
    let n = c.budget;
    let statement = |i| {
        format!("(∀ {args}, HaleIR.Structural.Output.Provides source (.r{i} {args}) stream (f{reference} {args}) x{n}.toNat)")
    };
    // Follow the same right-associated conjunction as the independent
    // capacity root. Include the reference call itself as the last row.
    let mut goal = statement(reference);
    let last = ".2".repeat(p.entries.len());
    let mut proof = format!("fun {args} => HaleIR.Structural.Output.provides (run_{reference} {args}) rfl ({root}{last} {args})");
    for (pos, (_, i, _)) in p.entries.iter().enumerate().rev() {
        let path = ".2".repeat(pos);
        goal = format!("{} ∧\n  {goal}", statement(*i));
        proof = format!("And.intro (fun {args} => HaleIR.Structural.Output.provides (run_{i} {args}) (returns_{i} ({tuple}) trivial) ({root}{path}.1 {args}))\n  ({proof})");
    }
    writeln!(
        out,
        "open {ns} in\ntheorem {root}_buffer :\n  {goal} :=\n  {proof}"
    )
    .unwrap();
    range::emit(out, p, ns, cell.tail, &root);
}
