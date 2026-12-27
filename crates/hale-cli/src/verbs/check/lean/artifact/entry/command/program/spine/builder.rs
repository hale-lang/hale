//! Match each helper at the word passed by its caller. A retained
//! implementation can specialize a bit that is constant on that range.
//! Both the dispatch and every operation, including nested helpers, have
//! to check for every possible input, with an arbitrary recursive suffix.
use super::*;
use replay::{structural_comparison as comparison, structural_term as term};
use spine::{Choice, Piece, Writer};

const BUILDER: &str =
    include_str!("../../../../../../../../../../../lean/Verification/StructuralBuilder.lean");

pub(super) fn library(text: &mut String) {
    if !text.contains(BUILDER) {
        text.push_str(BUILDER);
    }
}

fn helper(out: &mut String, label: &str, writer: &Writer, k: usize, i: usize) {
    let h = &writer.helpers[i];
    let mut tail = "x1".to_owned();
    let mut pieces = vec![];
    let mut checks = vec![format!("decide ((writerHelper artifactBytes entry names {i}).map (List.map (Piece.atWord x0)) = some (pieces{i} x0))")];
    let mut steps = String::new();
    let count = h
        .pieces
        .iter()
        .filter(|p| matches!(p, Piece::Invoke(..)))
        .count();
    let mut proof = "h".to_owned();
    for piece in &h.pieces {
        match piece {
            Piece::Push(tag, v) => {
                let x = term(v);
                pieces.push(format!(".push {tag} [some {x},none]"));
                writeln!(steps, "  refine Builds.push ?_").unwrap();
                tail = format!("(D{k}.c{tag} {x} {tail})");
            }
            Piece::Copy => {
                pieces.push(".copy".into());
                writeln!(steps, "  refine Builds.copy ({label}_copy {tail}) ?_").unwrap();
            }
            Piece::Invoke(j, v) => {
                let x = term(v);
                pieces.push(format!(".invoke {j} {x}"));
                checks.push(format!("valid{j} {x}"));
                proof.push_str(".2");
                let select = if checks.len() <= count { ".1" } else { "" };
                writeln!(
                    steps,
                    "  refine (build{j} {x} {tail} {proof}{select}).thenBuild ?_"
                )
                .unwrap();
                tail = format!("(f{} {x} {tail})", writer.helpers[*j].function);
            }
        }
    }
    let valid = checks
        .into_iter()
        .rev()
        .reduce(|ys, x| format!("({x} && {ys})"))
        .unwrap();
    writeln!(
        out,
        "def pieces{i} (x0 : BitVec 64) : List (Piece (BitVec 64)) := {}
def valid{i} (x0 : BitVec 64) : Bool := {valid}
theorem build{i} (x0 : BitVec 64) (x1 : D{k}) (h : valid{i} x0 = true) :
    BuildsWith artifactBytes entry names {i} x0 (Output.image x1) (Output.image (f{} x0 x1)) := by
  simp only [valid{i}{}, decide_eq_true_eq] at h
  refine BuildsWith.ofSteps (ts := pieces{i} x0) {} ?_
{steps}  exact Builds.nil",
        lean_list(&pieces),
        h.function,
        if count == 0 { "" } else { ", Bool.and_eq_true" },
        if count == 0 { "h" } else { "h.1" }
    )
    .unwrap();
}

fn result(c: &Choice, valid: bool) -> String {
    match c {
        Choice::Test(op, [a, b], y, n) => format!(
            "(if {} then {} else {})",
            comparison(*op, &term(a), &term(b)),
            result(y, valid),
            result(n, valid)
        ),
        Choice::Call {
            helper,
            word,
            terminal,
        } => {
            if valid {
                format!("(valid{helper} {})", term(word))
            } else {
                let t = terminal.map_or("none".to_owned(), |i| format!("some ({i}#64)"));
                format!("⟨{helper},[some {},{t}]⟩", term(word))
            }
        }
    }
}

fn prove(
    out: &mut String,
    c: &Choice,
    stages: &spine::Composition,
    writer: &Writer,
    label: &str,
    tag: usize,
    indent: &str,
) {
    match c {
        Choice::Test(op, [a, b], y, n) => {
            writeln!(
                out,
                "{indent}by_cases test : {}",
                comparison(*op, &term(a), &term(b))
            )
            .unwrap();
            for (t, step) in [("ite_eq_left", y), ("ite_eq_right", n)] {
                writeln!(out, "{indent}· rw [{t} test] at rd ok ⊢").unwrap();
                prove(
                    out,
                    step,
                    stages,
                    writer,
                    label,
                    tag,
                    &format!("{indent}  "),
                );
            }
        }
        Choice::Call {
            helper,
            word,
            terminal,
        } => {
            let w = term(word);
            let k = stages.middle;
            let f = stages.inner;
            let selected = writer.helpers[*helper].function;
            let (rule, ih, xs) = if let Some(t) = terminal {
                (format!("leaf (t := {t}#64)"), "", format!("D{k}.c{t}"))
            } else {
                ("next (x := x1)".into(), " ih", format!("(f{f} x2)"))
            };
            writeln!(out,"{indent}exact Writes.{rule} (tag := {tag}) (i := {helper}) (w := {w}) rfl rd{ih} (build{helper} {w} {xs} ok) ({label}_copy (f{selected} {w} {xs}))").unwrap();
        }
    }
}

pub(super) fn emit(
    label: &str,
    out: &mut String,
    p: &Program,
    input: usize,
    c: &spine::Composition,
    w: &Writer,
) {
    let names = w
        .helpers
        .iter()
        .map(|h| lean_list(p.functions[h.function].name.as_bytes()))
        .collect::<Vec<_>>();
    writeln!(out, "def names : Names := {}", lean_list(&names)).unwrap();
    for i in 0..w.helpers.len() {
        helper(out, label, w, c.middle, i);
    }
    let f = c.inner;
    writeln!(
        out,
        "theorem _root_.{label}_map (x : D{input}) :
    Writes artifactBytes entry names (Input.image x) (Output.image (f{f} x)) := by
  induction x with"
    )
    .unwrap();
    for (tag, arm) in w.arms.iter().enumerate() {
        let (args, _, _) = inputs(tag, &p.families[input].variants[tag].1);
        let choice = &arm.choice;
        let xs = if arm.window.is_some() { "[x1,0]" } else { "[]" };
        let plan = format!("route artifactBytes entry names {tag}");
        writeln!(
            out,
            "  | c{tag}{args} =>
    have rd : ({plan}).eval {xs} = some {} := by",
            result(choice, false)
        )
        .unwrap();
        if let Some((mask, projected)) = &arm.window {
            writeln!(out,"      exact checked (p := {plan}) {mask} (fun x1 => {}) (by decide +kernel) (by decide +kernel) x1 [0]
    have ok : {} = true := by
      refine onMask {mask} (fun x1 => {}) ?_ x1
      first | decide +kernel | fail \"could not verify the linked writer on its caller's domain\"
    simp only [f{f}]",result(projected,false),result(choice,true),result(projected,true)).unwrap();
        } else {
            writeln!(
                out,
                "      decide +kernel
    have ok : {} = true := by
      first | decide +kernel | fail \"could not verify the linked writer on the terminal input\"",
                result(choice, true)
            )
            .unwrap();
        }
        prove(out, choice, c, w, label, tag, "    ");
    }
}
