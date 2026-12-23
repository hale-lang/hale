//! Project a lossless word stream only when every nonterminal is a
//! single word with a tail. Other families retain their length proof.
use super::{Proof, Sort};
use std::fmt::Write;

const SPANS: &str = include_str!("../../../../../../../../lean/Verification/Spans.lean");
const OUTPUT: &str = include_str!("../../../../../../../../lean/Verification/Output.lean");

pub(super) fn emit(out: &mut String, ordinal: u32, p: &Proof<'_>, ns: &str) {
    let Some(c) = &p.capacity else { return };
    let mut cells = c.tails.iter().enumerate().filter_map(|(i, t)| t.map(|_| i));
    let Some(tag) = cells.next() else {
        return;
    };
    let k = c.result;
    // A second constructor would lose its tag. Extra fields would
    // disappear on readback. Terminal constructors are kept intact.
    if cells.next().is_some() || c.tails.len() < 2 {
        return;
    }
    let (pair, rest) = match p.program.families[k].variants[tag].1.as_slice() {
        [Sort::Word, Sort::Data(t)] if *t == k => ("w rest", "_ rest"),
        [Sort::Data(t), Sort::Word] if *t == k => ("rest w", "rest _"),
        _ => return,
    };
    if !out.contains(OUTPUT) {
        out.push_str(SPANS);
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

    let reference = p.spec.1;
    let vars = (0..p.program.functions[reference].inputs.len())
        .map(|i| format!("x{i}"))
        .collect::<Vec<_>>();
    let args = vars.join(" ");
    let tuple = vars.join(", ");
    let root = c.theorem(ordinal);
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
}
