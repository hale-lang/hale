//! An initialized two-word worker can reject immediately or pass
//! a masked input field to a recursive request on the actual tail.
//! Never use the model equation as a linked recursive return.
mod guarded;
mod payload;
use super::*;
use hale_model::proof::{structural::Op, Compare};
use Value::*;

pub(super) const PAYLOAD: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../lean/Verification/StructuralPayload.lean"
));

pub(super) const LIBRARY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../lean/Verification/StructuralPreparation.lean"
));

fn terminal(v: &Value, header: usize) -> Option<usize> {
    match v {
        Construct(k, t, fields) if *k == header && fields.is_empty() => Some(*t),
        _ => None,
    }
}

fn mask(v: &Value) -> bool {
    matches!(v, Binary(Op::BitAnd, x, k) if **x == Slot(3) && matches!(**k, Lit(_)))
}

pub(super) struct Evidence {
    pub worker: usize,
    pub terminal: bool,
    pub complete: bool,
    pub deferred: Option<(usize, bool)>,
}

pub(super) fn emit(
    out: &mut String,
    ir: &Program,
    bytes: &[u8],
    header: &Value,
    pair: &Json,
    root: &str,
) -> Option<Evidence> {
    let Apply(i, args) = header else { return None };
    let [Slot(0), p @ Lit(_), q @ Lit(_)] = args.as_slice() else {
        return None;
    };
    let f = &ir.functions[*i];
    let (
        [Sort::Data(input), Sort::Word, Sort::Word],
        Sort::Data(output),
        Ok(Equations::Cases(arms)),
    ) = (f.inputs.as_slice(), f.result, &f.equations)
    else {
        return None;
    };
    let writer = pair["function"].as_u64()? as usize;
    if ir.functions[writer].inputs != [Sort::Data(*input)] {
        return None;
    }
    let words = format!("{} {}", term(p), term(q));
    // For a spine with a unique end constructor, we can also
    // discharge the self-call when there is no second word.
    let variants = &ir.families[*input].variants;
    let end = if variants.len() == 2 {
        variants
            .iter()
            .position(|(_, fields)| fields.is_empty())
            .and_then(|t| Some((t, terminal(&arms[t], output)?)))
    } else {
        None
    };
    let mut guarded = None;
    let mut callee = String::new();
    let mut fold = None;
    let mut endings = String::new();
    let mut cases = String::new();
    let mut transitions = String::new();
    let mut plans = Vec::new();
    for (tag, arm) in arms.iter().enumerate() {
        let fields = &ir.families[*input].variants[tag].1;
        if fields.is_empty() {
            let k = terminal(arm, output)?;
            writeln!(
                cases,
                "  | c{tag} =>
    exact .returned ⟨{tag},[]⟩ (.word 0) {k} rfl rfl (by decide +kernel) rfl"
            )
            .unwrap();
            if end.is_some() {
                writeln!(endings, "  | c{tag} => exact empty {words}").unwrap();
            }
            continue;
        }
        if fields != &[Sort::Word, Sort::Data(*input)] {
            return None;
        }
        // Specialize only the selected phase. The second phase may
        // use instructions for which we have no return proof yet.
        let Branch(Compare::Eq, phase, active, other) = arm else {
            return None;
        };
        if **phase != [Slot(1), p.clone()] {
            return None;
        }
        let Branch(Compare::Eq, guard, yes, no) = &**active else {
            return None;
        };
        let [field, rhs @ Lit(_)] = &**guard else {
            return None;
        };
        let Apply(next, call) = &**yes else {
            return None;
        };
        let [Slot(4), a @ Lit(_), d] = call.as_slice() else {
            return None;
        };
        if next != i || !mask(field) || !mask(d) {
            return None;
        }
        let k = terminal(no, output)?;
        let test = format!("{} = {}", term(field), term(rhs));
        let reached = replay::reaches(
            &call
                .iter()
                .cloned()
                .map(spine::Reach::Next)
                .collect::<Vec<_>>(),
        );
        let second = (a != p)
            .then(|| guarded::inspect(other, output, d))
            .flatten();
        let (a, d) = (term(a), term(d));
        let site = format!("artifactBytes Selector.entry symbol {words} {tag}");
        let mut stage = |name: &str, read: String, reply: &str| -> Option<()> {
            let slot = plans.len();
            if slot >= machine::STAGES_PER_PROOF {
                return None;
            }
            plans.push(read.clone());
            writeln!(transitions, "theorem {name}{tag} (x3 : BitVec 64) :
    act [x3,0] ({read}) =
      if {test} then some (.resume [{a},{d}] {reply}) else some (.stop ⟨{k},[]⟩) := by
  have hs := congrArg (fun ps : List Plan => ps[{slot}]?.getD .reject) knownStages0
  generalize hm : artifactBytes = b at hs ⊢
  clear hm
  as_aux_lemma =>
    simp only [List.getElem?_cons_zero, List.getElem?_cons_succ, Option.getD_some] at hs
    rw [hs]
    clear hs
    by_cases h : {test} <;>
      simp (config := {{decide := true, ground := true}}) only [act, Plan.eval, HaleTrace.Test.holds,
        HaleTrace.Rel.test, HaleTrace.Term.eval, environment, HaleTrace.mask, BitVec.and_assoc,
        BitVec.and_allOnes, List.getElem?_cons_zero, Option.getD_some, beq_iff_eq,
        List.map_cons, List.map_nil, h, ite_true, ite_false]
    all_goals
      congr 4
      exact Preparation.guardedMask h (by decide) (by decide)").unwrap();
            Some(())
        };
        stage("step", format!("Preparation.read {site}"), "none")?;
        if let Some((t, result)) = end {
            stage(
                "copy",
                format!("Preparation.continued {site} {result}"),
                &format!("(some ⟨{result},[]⟩)"),
            )?;
            if let Some(gate) = second {
                for (name, k) in [("invalid", gate.invalid), ("flagged", gate.flagged)] {
                    stage(
                        name,
                        format!("Preparation.continued {site} {k}"),
                        &format!("(some ⟨{k},[]⟩)"),
                    )?;
                }
                let target = gate.target(ir, bytes, t, output, result);
                guarded = Some((
                    (gate.deferred, target.is_some()),
                    gate.emit(
                        &mut plans,
                        *i,
                        *input,
                        &words,
                        (t, tag, k, result),
                        &a,
                        &test,
                        target.is_some(),
                    ),
                ));
                if let Some(name) = target {
                    fold = payload::emit(
                        ir,
                        *i,
                        gate.deferred,
                        *input,
                        output,
                        (t, tag, result),
                        &a,
                        &words,
                        root,
                        &plans,
                    );
                    writeln!(
                        callee,
                        "def callee : List Nat := {}",
                        lean_list(name.as_bytes())
                    )
                    .unwrap();
                }
            }
            writeln!(endings,"  | c{tag} x3 x4 =>
    by_cases h : {test}
    · simp only [f{i}, h, ite_true, ↓reduceIte]
      cases x4 with
      | c{t} =>
        refine .copy ⟨{tag},[some x3,none]⟩ (.node {t} []) {a} {d} {result} rfl rfl ?_ (empty {a} {d})
        exact (copy{tag} x3).trans (ite_eq_left h)
      | c{tag} _ _ => exact False.elim short
    · simp only [f{i}, h, ite_false, ↓reduceIte]
      refine .stop ⟨{tag},[some x3,none]⟩ (Pair.Input.image x4) {k} rfl ?_
      exact (step{tag} x3).trans (ite_eq_right h)").unwrap();
        }
        writeln!(
            cases,
            "  | c{tag} x3 x4 =>
    by_cases h : {test}
    · refine .requested ⟨{tag},[some x3,none]⟩ x4 {a} {d} rfl rfl rfl ?_ ?_ ?_
      · exact (step{tag} x3).trans (ite_eq_left h)
      · exact .inside (.next (.ret _) (.next (.ret _) (.yes rfl
          (.next (.bind (.ret _) (.bind (.ret _) (.ret _))) (.next (.ret _) (.yes h {reached}))))))
      · simp only [f{i}, h, ite_true, ↓reduceIte]
    · refine .returned ⟨{tag},[some x3,none]⟩ (Pair.Input.image x4) {k} rfl rfl ?_ ?_
      · exact (step{tag} x3).trans (ite_eq_right h)
      · simp only [f{i}, h, ite_false, ↓reduceIte, Delivery.image]"
        )
        .unwrap();
    }
    if plans.is_empty() {
        return None;
    }
    writeln!(
        out,
        "namespace Initial
def symbol : List Nat := {}
{callee}set_option cbv.maxSteps 1000000",
        lean_list(f.name.as_bytes())
    )
    .unwrap();
    machine::known_stages(out, &plans);
    writeln!(
        out,
        "{transitions}
theorem run (x0 : D{input}) :
    Preparation.First artifactBytes Selector.entry symbol Pair.Input.image Delivery.image
      source Request.r{i} f{i} {words} x0 := by
  cases x0 with
{cases}"
    )
    .unwrap();
    if let Some((t, k)) = end {
        writeln!(
            out,
            "theorem empty (p q : BitVec 64) :
    Preparation.Returns artifactBytes Selector.entry symbol p q (.node {t} []) (.node {k} []) :=
  .empty p q {t} {k} rfl (by decide +kernel)
theorem onEnd (x0 : D{input}) :
    Preparation.BeforeSecond (Pair.Input.image x0) →
    Preparation.Returns artifactBytes Selector.entry symbol {words} (Pair.Input.image x0)
      (Delivery.image (f{i} x0 {words})) := by
  intro short
  cases x0 with
{endings}"
        )
        .unwrap();
    }
    let deferred = guarded.map(|(id, proof)| {
        writeln!(out, "{proof}").unwrap();
        id
    });
    if let Some(proof) = &fold {
        writeln!(out, "{proof}").unwrap();
    }
    writeln!(out, "end Initial").unwrap();
    Some(Evidence {
        worker: *i,
        terminal: end.is_some(),
        complete: fold.is_some(),
        deferred,
    })
}
