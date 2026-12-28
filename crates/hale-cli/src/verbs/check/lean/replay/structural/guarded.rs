//! Recheck the entire conditional result, including branches for which
//! discovery found no common constructor. A mismatching branch must be
//! excluded by a kernel proof about its actual guard.
use super::{literal, modular, sort, term};
use hale_model::proof::Term;
use hale_types::proof::structural::{Comparison, Guarded, Packing, Recovery, WordFact};
use std::fmt::Write;

fn packed(v: &Term, needs_left: &mut bool) -> String {
    use super::super::render_expr;
    match v {
        Term::Lit(0) => "(show HaleIR.Structural.Packed 0#64 0#64 0#64 from ⟨rfl, rfl⟩)".into(),
        Term::Add(x, y) => format!(
            "(sum {} {} (by decide))",
            packed(x, needs_left),
            packed(y, needs_left)
        ),
        Term::Mul(x, y) => match (&**x, &**y) {
            (x, Term::Lit(k)) => {
                format!("(scale {} {})", k.trailing_zeros(), packed(x, needs_left))
            }
            (Term::Lit(k), x) => {
                *needs_left = true;
                format!(
                    "(scaleLeft {} {})",
                    k.trailing_zeros(),
                    packed(x, needs_left)
                )
            }
            _ => unreachable!("checked scale"),
        },
        Term::BitAnd(x, y) => format!(
            "(low {} {})",
            render_expr(x, None, literal),
            render_expr(y, None, literal)
        ),
        _ => unreachable!("checked field sum"),
    }
}

fn field_rules(out: &mut String, name: &str, steps: &[Packing]) -> Vec<(usize, usize, String)> {
    let mut rules = Vec::new();
    for (i, p) in steps.iter().enumerate() {
        let rule = format!("packed_{name}_{i}");
        let args = (0..p.bits.inputs)
            .map(|j| format!("x{j}"))
            .collect::<Vec<_>>()
            .join(" ");
        let lhs = super::super::render_expr(&p.sum, None, literal);
        let rhs = super::super::render_expr(&p.bits.right, None, literal);
        let mut needs_left = false;
        let proof = packed(&p.sum, &mut needs_left);
        let helper = if needs_left {
            "  have scaleLeft {x y m : BitVec 64} (k : Nat) (q : HaleIR.Structural.Packed x y m) :
      HaleIR.Structural.Packed (BitVec.twoPow 64 k * x) (y <<< k) (m <<< k) := by
    rw [BitVec.mul_comm]
    exact scale k q
"
        } else {
            ""
        };
        super::route_rules(
            out,
            &rule,
            std::slice::from_ref(&p.bits),
            "first | exact result | simpa [HaleIR.eval] using result",
        );
        writeln!(
            out,
            "open HaleIR.Structural.Packed in
theorem {rule} ({args} : BitVec 64) : {lhs} = {rhs} := by
{helper}  have h := value {proof}
  exact h.trans (route_{rule}_0 {args})"
        )
        .unwrap();
        rules.push((p.sum.nodes(), p.bits.inputs, rule));
    }
    rules
}

fn render(v: &Term, names: &[usize]) -> String {
    let mapped = v
        .bind(&mut |i| Ok::<_, std::convert::Infallible>(Term::Arg(names[*i])))
        .unwrap();
    super::super::render_expr(&mapped, None, literal)
}

struct Steps<'a> {
    names: &'a [usize],
    args: &'a str,
    residues: Vec<String>,
    facts: Vec<String>,
}

const CHOICES: &str = "↓HaleIR.Bits.Choice.if_eq, ↓HaleIR.Bits.Choice.if_ne, ↓HaleIR.Bits.Choice.if_lt, ↓HaleIR.Bits.Choice.if_le, HaleIR.eval";

impl Steps<'_> {
    fn check(&self, x: &Term, y: &Term) -> String {
        if x == y {
            return "rfl".into();
        }
        let proof = super::super::refinement::bit_equality(self.names.len(), x, y)
            .expect("discovered routing identity");
        // A finite table first substitutes its checked mask. Preserve the
        // source comparison even for choices nested inside arithmetic.
        let reduce = if matches!(x, Term::If(..)) || matches!(y, Term::If(..)) {
            format!("simp only [HaleIR.subst] at h; simp only [{CHOICES}] at h")
        } else {
            "simp only [HaleIR.eval] at h".into()
        };
        format!(
            "(by have h := {proof} (fun i => ([{}] : List (BitVec 64)).get i); {reduce}; exact h)",
            self.args
        )
    }

    fn equal(&mut self, x: &Term, y: &Term) -> String {
        let name = format!("word_{}", self.facts.len());
        let a = render(x, self.names);
        let b = render(y, self.names);
        self.facts
            .push(format!("  have {name} : {a} = {b} := {}", self.check(x, y)));
        name
    }

    fn fact(&mut self, step: &WordFact) {
        use WordFact::*;
        match step {
            Scale(x, k) => {
                let i = self.facts.len();
                let x = render(x, self.names);
                let n = 1u64 << k;
                self.facts.push(format!(
                    "  have word_{i} : {x} * ({n}#64) = {x} <<< ({k} : Nat) := BitVec.mul_twoPow_eq_shiftLeft _ {k}"));
            }
            Reordered(x, y) => {
                let i = self.facts.len();
                let [a, b] = [x, y].map(|v| render(v, self.names));
                self.facts
                    .push(format!("  have word_{i} : {a} = {b} := by ac_rfl"));
            }
            Equal(x, y) => {
                self.equal(x, y);
            }
            Join(x, y, z) | Complement(x, y, z) => {
                let (rule, first, second) = if matches!(step, Join(..)) {
                    (
                        "join",
                        self.check(
                            &Term::BitAnd(x.clone().into(), y.clone().into()),
                            &Term::Lit(0),
                        ),
                        self.check(&Term::BitOr(x.clone().into(), y.clone().into()), z),
                    )
                } else {
                    (
                        "complement",
                        self.check(&Term::BitAnd(x.clone().into(), z.clone().into()), x),
                        self.check(&Term::BitXor(x.clone().into(), z.clone().into()), y),
                    )
                };
                let i = self.facts.len();
                let [a, b, c] = [x, y, z].map(|v| render(v, self.names));
                self.facts.push(format!(
                    "  have word_{i} : {a} + {b} = {c} := HaleIR.Structural.Certified.{rule} {first} {second}"));
            }
        }
    }
}

fn proof(c: &Comparison, steps: &mut Steps<'_>) -> String {
    use Comparison::*;
    match c {
        Same => "(.same _)".into(),
        Impossible => "(.skip _ _)".into(),
        Words => "(.words _ _)".into(),
        Sum(facts) => {
            for fact in facts {
                steps.fact(fact);
            }
            "(.proven (by grind))".into()
        }
        Routed(pair) => format!("(.proven {})", steps.equal(&pair.0, &pair.1)),
        Balanced(facts, a, b) => {
            for fact in facts {
                steps.fact(fact);
            }
            format!(
                "(.aligned (by grind) {} {})",
                proof(a, steps),
                proof(b, steps)
            )
        }
        Aligned(law, a, b) => {
            let i = steps.residues.len();
            steps.residues.push(modular::guard(law));
            format!(
                "(.aligned (by rw [guard_{i}]) {} {})",
                proof(a, steps),
                proof(b, steps)
            )
        }
        Left(a, b) | Right(a, b) | Shared(a, b) | Apply(a, b) => {
            let rule = match c {
                Left(..) => "left",
                Right(..) => "right",
                Shared(..) => "shared",
                _ => "app",
            };
            format!("(.{rule} {} {})", proof(a, steps), proof(b, steps))
        }
    }
}

// Cache only the closed table judgment, in the current package. The
// argument of each application, the reduction back to the original
// terms and the equality of the full branches all stay local.
#[derive(Default)]
pub(super) struct Tables {
    pub(super) modifiers: std::cell::RefCell<Vec<std::ops::Range<usize>>>,
    proofs: std::cell::RefCell<std::collections::HashMap<(i64, Term, Term), usize>>,
}

impl Tables {
    fn prove(&self, out: &mut String, w: &hale_types::proof::bits::Window) -> String {
        use super::super::refinement::word;
        let mut proofs = self.proofs.borrow_mut();
        let next = proofs.len();
        let id = proofs.entry((w.mask, w.left.clone(), w.right.clone())).or_insert_with(|| {
            let start = out.len();
            out.push_str("private ");
            self.modifiers.borrow_mut().push(start..out.len());
            writeln!(
                out,
                "theorem _root_.HaleIR.Bits.tableCheck{next} : HaleIR.Bits.table {} {} (({} : BitVec 64).toNat + 1) = true := by decide +kernel",
                word(&w.left), word(&w.right), w.mask
            ).unwrap();
            next
        });
        format!("HaleIR.Bits.tableCheck{id}")
    }
}

pub(super) fn emit(out: &mut String, name: &str, law: &Guarded) {
    emit_case(out, name, law, None)
}

pub(super) fn emit_case(out: &mut String, name: &str, law: &Guarded, tables: Option<&Tables>) {
    // Constructor fields can carry a whole assembled word through a
    // branch. Expose each choice before asking conversion to check it.
    let staged = matches!(law.recovery, Some(Recovery::Fields(..)));
    emit_with(out, name, law, staged, tables)
}

pub(super) fn emit_with(
    out: &mut String,
    name: &str,
    law: &Guarded,
    staged: bool,
    tables: Option<&Tables>,
) {
    let binders = law
        .slots
        .iter()
        .map(|(i, t)| format!(" (x{i} : {})", sort(*t)))
        .collect::<String>();
    let args = law
        .names
        .iter()
        .map(|i| format!("x{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let verdict = if let Some(w) = &law.range {
        use super::super::refinement::word;
        writeln!(
            out,
            "
open HaleIR in
private theorem {name}_range {{n : Nat}} (source : Expr n .word) (m : BitVec 64)
    (x y : Expr 1 .word)
    (inside : Bits.agrees source (.band source (.lit m)) = true)
    (values : Bits.table x y (m.toNat + 1) = true) (ρ : Inputs n) :
    eval ρ (subst (fun _ => source) x) = eval ρ (subst (fun _ => source) y) := by
  have checked := Bits.masked source m x y values ρ
  rw [eval_subst, eval_subst] at checked ⊢
  simpa only [← Bits.checked inside ρ] using checked"
        )
        .unwrap();
        Some(format!(
            "@{name}_range {} {} ({} : BitVec 64) {} {} (by decide +kernel) (by decide +kernel)",
            law.names.len(),
            word(&w.source),
            w.mask,
            word(&w.left),
            word(&w.right)
        ))
    } else if let Some(tables) = tables {
        super::super::refinement::bit_equality_with(
            law.names.len(),
            &law.indicator,
            &Term::Lit(1),
            |w| tables.prove(out, w),
        )
    } else {
        super::super::refinement::bit_equality(law.names.len(), &law.indicator, &Term::Lit(1))
    };
    let signal = render(&law.indicator, &law.names);
    let mut steps = Steps {
        names: &law.names,
        args: &args,
        residues: vec![],
        facts: vec![],
    };
    let tree = proof(&law.structure, &mut steps);
    let Steps {
        residues, facts, ..
    } = steps;
    let (lhs, rhs) = (term(&law.left), term(&law.right));
    let checked_name = if law.recovery.is_some() {
        format!("{name}_projected")
    } else {
        name.to_string()
    };
    if !residues.is_empty() {
        let ns = format!("{checked_name}_bounds");
        writeln!(
            out,
            "namespace {ns}\n{}\nend {ns}\nopen {ns} in",
            modular::RESIDUE
        )
        .unwrap();
    }
    writeln!(out, "theorem {checked_name}{binders} : {lhs} = {rhs} := by").unwrap();
    for (i, residue) in residues.iter().enumerate() {
        writeln!(out, "  have guard_{i} := {residue}").unwrap();
    }
    for fact in facts {
        writeln!(out, "{fact}").unwrap();
    }
    if let Some(verdict) = verdict {
        // Projected calls can carry large computed word arguments. As
        // in Steps::check, expose choices before reducing arithmetic
        // so conversion need not unfold the entire evaluator at once.
        let rules = if staged {
            CHOICES
        } else {
            "HaleIR.Bits.Choice.if_eq, HaleIR.Bits.Choice.if_ne, HaleIR.Bits.Choice.if_lt, HaleIR.Bits.Choice.if_le"
        };
        writeln!(
            out,
            "  have checked := {verdict} (fun i => ([{args}] : List (BitVec 64)).get i)
  have valid : {signal} = 1#64 := by
    simp only [HaleIR.subst] at checked
    simp only [{rules}] at checked
    exact checked"
        )
        .unwrap();
    } else if !law.offsets.is_empty() {
        use hale_types::proof::structural::Offset;
        let rules = law.offsets.iter().map(|step| match *step {
            Offset::Zero => "HaleIR.Structural.offset_zero".to_owned(),
            Offset::Window { slot, lo, mask, hi } => {
                let x = law.names[slot];
                let width = mask.count_ones();
                format!("HaleIR.Structural.mask_range x{x} {lo}#64 {mask}#64 {hi}#64 {width} (by decide)")
            }
        }).collect::<Vec<_>>().join(", ");
        writeln!(
            out,
            "  have valid : {signal} = 1#64 := by\n    simp only [{rules}] <;> grind"
        )
        .unwrap();
    } else {
        writeln!(
            out,
            "  have valid : {signal} = 1#64 := {}",
            super::super::SOLVE
        )
        .unwrap();
    }
    writeln!(
        out,
        "  apply HaleIR.Structural.Certified.checked valid\n  exact {tree}"
    )
    .unwrap();
    if let Some(recovery) = &law.recovery {
        let (left, right, mut rules) = match recovery {
            Recovery::Fields(left, right, steps) => (left, right, field_rules(out, name, steps)),
            Recovery::Mask(left, right, laws) => (
                left,
                right,
                super::route_rules(
                    out,
                    name,
                    laws,
                    "first | exact result | simpa [HaleIR.eval] using result",
                )
                .into_iter()
                .zip(laws)
                .map(|((nodes, rule), law)| (nodes, law.inputs, rule))
                .collect(),
            ),
        };
        // A general rule can also match a shift or two occurrences of
        // the same argument. Substituting a compound term adds nodes.
        // At equal size, identifying inputs or fixing a literal reduces
        // the number of distinct binders. Separate simp passes enforce
        // this order independently of Lean's discrimination tree.
        rules.sort_by_key(|&(nodes, inputs, _)| (std::cmp::Reverse(nodes), inputs));
        let values = law
            .slots
            .iter()
            .map(|(i, _)| format!(" x{i}"))
            .collect::<String>();
        let (x, y) = (term(left), term(right));
        writeln!(
            out,
            "theorem {name}{binders} : {x} = {y} := by
  have h := {checked_name}{values}"
        )
        .unwrap();
        let mut passes = rules.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)).peekable();
        let mut prefix = "";
        while let Some(group) = passes.next() {
            let names = group
                .iter()
                .map(|(_, _, n)| format!("↓{n}"))
                .collect::<Vec<_>>()
                .join(", ");
            if passes.peek().is_some() {
                // Mask recovery can rewrite the projected side as well.
                writeln!(out, "  {prefix}try simp only [{names}] at h ⊢").unwrap();
                prefix = "all_goals ";
            } else {
                writeln!(out, "  {prefix}simpa only [{names}] using h").unwrap();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Tables, Term};
    use hale_types::proof::bits::Window;

    #[test]
    fn closed_tables_keep_the_mask_and_both_expressions_local_to_the_package() {
        let tables = Tables::default();
        let mut output = String::new();
        let mut w = Window {
            source: Term::Arg(0),
            mask: 3,
            left: Term::Arg(0),
            right: Term::Arg(0),
        };
        let first = tables.prove(&mut output, &w);
        w.source = Term::Arg(2);
        assert_eq!(first, tables.prove(&mut output, &w));
        w.mask = 7;
        let second = tables.prove(&mut output, &w);
        assert_ne!(first, second);
        let add_zero = Term::Add(Box::new(Term::Arg(0)), Box::new(Term::Lit(0)));
        w.left = add_zero.clone();
        assert_ne!(second, tables.prove(&mut output, &w));
        w.left = Term::Arg(0);
        w.right = add_zero;
        assert_ne!(second, tables.prove(&mut output, &w));
        assert_eq!(output.matches("by decide +kernel").count(), 4);
        let mut other = String::new();
        Tables::default().prove(&mut other, &w);
        assert_eq!(other.matches("by decide +kernel").count(), 1);
    }
}
